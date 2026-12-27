//! Restarts Koett after an update and proves the new version came up. This runs from
//! the version being replaced, which stays on disk, so a release that dies at startup
//! can't take its own recovery with it.
use super::{go_back, launch, load_state, save_state};
use std::path::Path;
use std::time::{Duration, Instant};

/// Long enough for a model to load from a slow disk.
const COME_UP_LIMIT: Duration = Duration::from_secs(180);
/// A process that dies right after saying it's ready didn't come up.
const STAY_UP: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(200);
const OLD_PROCESS_LIMIT: Duration = Duration::from_secs(60);

/// `kill -0` calls a zombie alive, and a parent that doesn't reap leaves one.
fn process_gone(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/status")).map_or(true, |status| {
        status
            .lines()
            .find_map(|line| line.strip_prefix("State:"))
            .is_some_and(|state| state.trim_start().starts_with('Z'))
    })
}

/// True once `healthy` has held for `stay_up` with the process alive.
fn came_up(
    mut alive: impl FnMut() -> bool,
    mut healthy: impl FnMut() -> bool,
    limit: Duration,
    stay_up: Duration,
    poll: Duration,
) -> bool {
    let started = Instant::now();
    let mut since = None::<Instant>;
    let mut last = Instant::now();
    while started.elapsed() < limit {
        let running = alive();
        // Another instance may have won the launch race. It must pass the same
        // observation period, even when our child has already exited.
        if healthy() {
            if last.elapsed() > super::UI_FRESHNESS {
                since = None;
            }
            last = Instant::now();
            if since.get_or_insert_with(Instant::now).elapsed() >= stay_up {
                return true;
            }
        } else if !running {
            return false;
        } else {
            since = None;
        }
        std::thread::sleep(poll);
    }
    false
}

fn reports_started(build: u64) -> Option<bool> {
    super::super::control::request("update-status")
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .filter(|status| status["build"] == build)
        .and_then(|status| status["started"].as_bool())
}

/// `koett update-watch PID PREFIX BUILD FROM MODE`. Build 0 only restarts, for a rollback.
pub fn run(arguments: &[String]) -> Result<(), String> {
    let [pid, prefix, build, from, mode] = arguments else {
        return Err("usage: koett update-watch PID PREFIX BUILD FROM MODE".into());
    };
    let pid: u32 = pid.parse().map_err(|_| "Bad process id".to_string())?;
    let build: u64 = build.parse().map_err(|_| "Bad build".to_string())?;
    let prefix = Path::new(prefix);
    let waited = Instant::now();
    while !process_gone(pid) {
        if waited.elapsed() > OLD_PROCESS_LIMIT {
            return Err("Koett did not quit".into());
        }
        std::thread::sleep(POLL);
    }
    let expected = super::launcher_version(prefix);
    let mut child = launch(prefix, mode);
    if build == 0 {
        return child.map(drop);
    }
    if let Ok(child) = &mut child {
        loop {
            let confirmed = came_up(
                || matches!(child.try_wait(), Ok(None)),
                || reports_started(build) == Some(true),
                COME_UP_LIMIT,
                STAY_UP,
                POLL,
            );
            if confirmed {
                return Ok(());
            }
            if super::launcher_version(prefix) != expected {
                return Err("The launcher changed while Koett was starting".into());
            }
            if child
                .try_wait()
                .map_err(|error| error.to_string())?
                .is_some()
            {
                break;
            }
            // A missing socket does not prove startup stalled before capture.
            // Never force-kill a child whose recording state is unknown.
            // Let the child check for recordings atomically before exiting.
            // If busy or newly responsive, give it another observation window.
            let reply = super::super::control::request(&format!(
                "update-stop-stalled {} {build}",
                child.id()
            ));
            if let Some(value) = reply
                .ok()
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                && matches!(value["error"]["code"].as_str(), Some("busy" | "responsive"))
            {
                continue;
            }
            let sent = Instant::now();
            while child
                .try_wait()
                .map_err(|error| error.to_string())?
                .is_none()
            {
                if sent.elapsed() >= STAY_UP {
                    return Err("Koett is still running; leaving the update in place".into());
                }
                std::thread::sleep(POLL);
            }
            break;
        }
    }
    if super::launcher_version(prefix) != expected {
        return Err("The launcher changed while Koett was starting".into());
    }
    let mut state = load_state();
    state.failed = Some(format!(
        "Koett went back to the previous version because build {build} didn't start"
    ));
    let _ = save_state(&state);
    go_back(prefix, from, build)?;
    launch(prefix, mode).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const LIMIT: Duration = Duration::from_millis(200);
    const STAY: Duration = Duration::from_millis(30);
    const POLL: Duration = Duration::from_millis(5);

    #[test]
    fn a_process_that_stays_up_healthy_counts() {
        assert!(came_up(|| true, || true, LIMIT, STAY, POLL));
    }

    #[test]
    fn one_ready_reply_followed_by_a_frozen_window_is_not_enough() {
        let mut ready = true;
        assert!(!came_up(
            || true,
            || std::mem::take(&mut ready),
            LIMIT,
            STAY,
            POLL
        ));
    }

    #[test]
    fn a_crash_counts_as_not_up() {
        assert!(!came_up(|| false, || false, LIMIT, STAY, POLL));
    }

    #[test]
    fn a_hang_runs_out_of_time() {
        assert!(!came_up(|| true, || false, LIMIT, STAY, POLL));
    }

    #[test]
    fn dying_right_after_saying_ready_counts_as_not_up() {
        let asks = Cell::new(0);
        let alive = || {
            asks.set(asks.get() + 1);
            asks.get() < 3
        };
        // Once it's gone, nothing answers.
        let healthy = || asks.get() < 3;
        assert!(!came_up(alive, healthy, LIMIT, STAY, POLL));
    }

    #[test]
    fn another_healthy_instance_is_fine() {
        assert!(came_up(|| false, || true, LIMIT, STAY, POLL));
    }

    #[test]
    fn this_process_is_not_gone_and_a_missing_one_is() {
        assert!(!process_gone(std::process::id()));
        assert!(process_gone(u32::MAX));
    }
}
