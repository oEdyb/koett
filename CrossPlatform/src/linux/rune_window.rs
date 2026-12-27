//! One main Rune window, with a session-long GTK fallback after an early crash.
use std::cell::RefCell;
use std::ffi::OsString;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const STARTUP: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Page {
    Today,
    Dictation,
    General,
    Words,
    Model,
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Dictation => "dictation",
            Self::General => "general",
            Self::Words => "words",
            Self::Model => "model",
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
enum State<C> {
    Ready,
    Running(C),
    Gtk,
}

enum Event<C> {
    Open(Availability),
    Started(C),
    Exited { success: bool, lifetime: Duration },
}

enum Availability {
    Available,
    Missing,
    ForcedGtk,
}

#[derive(Debug, Eq, PartialEq)]
enum Action<C> {
    Spawn,
    Focus,
    Gtk,
    None,
    FallBack(C),
}

impl<C> State<C> {
    fn transition(&mut self, event: Event<C>) -> Action<C> {
        match event {
            Event::Open(Availability::ForcedGtk) => Action::Gtk,
            Event::Open(available) => match self {
                Self::Gtk => Action::Gtk,
                Self::Running(_) => Action::Focus,
                Self::Ready => match available {
                    Availability::Available => Action::Spawn,
                    _ => Action::Gtk,
                },
            },
            Event::Started(child) => {
                *self = Self::Running(child);
                Action::None
            }
            Event::Exited { success, lifetime } => {
                if !matches!(self, Self::Running(_)) {
                    return Action::None;
                }
                let next = if !success && lifetime <= STARTUP {
                    Self::Gtk
                } else {
                    Self::Ready
                };
                let Self::Running(child) = std::mem::replace(self, next) else {
                    return Action::None;
                };
                if matches!(self, Self::Gtk) {
                    Action::FallBack(child)
                } else {
                    Action::None
                }
            }
        }
    }
}

struct Running {
    child: Child,
    started: Instant,
    fallback: Box<dyn FnOnce()>,
}

thread_local! {
    static WINDOW: RefCell<State<Running>> = const { RefCell::new(State::Ready) };
}

/// Shared with the drawn pill. An explicit override never falls back to a sibling.
pub(crate) fn program() -> Option<PathBuf> {
    lookup(
        std::env::var_os("KOETT_WINDOW"),
        std::env::current_exe().ok(),
    )
}

fn lookup(named: Option<OsString>, engine: Option<PathBuf>) -> Option<PathBuf> {
    named
        .map(PathBuf::from)
        .or_else(|| engine.map(|path| path.with_file_name("koett-window")))
        .filter(|path| path.is_file())
}

fn command(program: &Path, engine: &Path, page: Page) -> Command {
    let mut command = Command::new(program);
    command
        .env("KOETT_ENGINE", engine)
        .env("KOETT_OPEN", page.name())
        .env("KOETT_REOPEN", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// True when Rune handles this request. The callback preserves the exact GTK
/// page and activation token if the new process fails during its first 3 seconds.
pub(super) fn open(page: Page, token: Option<&str>, fallback: impl FnOnce() + 'static) -> bool {
    tick();
    let program = program();
    let available = if std::env::var_os("KOETT_GTK_WINDOW").as_deref() == Some("1".as_ref()) {
        Availability::ForcedGtk
    } else if program.is_some() {
        Availability::Available
    } else {
        Availability::Missing
    };
    match WINDOW.with_borrow_mut(|state| state.transition(Event::Open(available))) {
        Action::Focus => {
            let sent = WINDOW.with_borrow_mut(|state| match state {
                State::Running(run) => {
                    let sent = reopen(&mut run.child, page, token);
                    // A crash during startup must restore the latest requested page.
                    run.fallback = if sent {
                        Box::new(fallback)
                    } else {
                        Box::new(|| {})
                    };
                    sent
                }
                _ => false,
            });
            focus();
            sent
        }
        Action::Spawn => {
            let (Some(program), Ok(engine)) = (program, std::env::current_exe()) else {
                return false;
            };
            let started = Instant::now();
            let mut launch = command(&program, &engine, page);
            if let Some(token) = token.filter(|token| !token.is_empty()) {
                launch.env("XDG_ACTIVATION_TOKEN", token);
            }
            match launch.spawn() {
                Ok(child) => {
                    WINDOW.with_borrow_mut(|state| {
                        state.transition(Event::Started(Running {
                            child,
                            started,
                            fallback: Box::new(fallback),
                        }));
                    });
                    true
                }
                Err(error) => {
                    eprintln!("Rune window could not start, using GTK: {error}");
                    false
                }
            }
        }
        _ => false,
    }
}

/// Called by the engine's existing UI tick, including while its GTK window is hidden.
pub(super) fn tick() {
    let action = WINDOW.with_borrow_mut(|state| {
        let State::Running(run) = state else {
            return Action::None;
        };
        match run.child.try_wait() {
            Ok(Some(status)) => {
                let lifetime = run.started.elapsed();
                state.transition(Event::Exited {
                    success: status.success(),
                    lifetime,
                })
            }
            _ => Action::None,
        }
    });
    if let Action::FallBack(run) = action {
        eprintln!("Rune window failed during startup, using GTK for this session");
        (run.fallback)();
    }
}

/// One atomic line, or let GTK handle the request if Rune stopped reading.
fn reopen(child: &mut Child, page: Page, token: Option<&str>) -> bool {
    let Some(pipe) = child.stdin.as_mut() else {
        return false;
    };
    let fd = pipe.as_raw_fd();
    // SAFETY: this is our live child pipe, borrowed exclusively for the write.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return false;
        }
    }
    let line = format!(
        "{}\n",
        serde_json::json!({"page": page.name(), "token": token})
    );
    line.len() <= libc::PIPE_BUF && pipe.write(line.as_bytes()).ok() == Some(line.len())
}

fn focus() {
    if std::env::var_os("NIRI_SOCKET").is_none() {
        return;
    }
    std::thread::spawn(|| {
        let output = Command::new("niri")
            .args(["msg", "--json", "windows"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let Ok(output) = output else { return };
        if !output.status.success() {
            return;
        }
        if let Some(id) = window_id(&output.stdout) {
            let _ = Command::new("niri")
                .args(["msg", "action", "focus-window", "--id", &id.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    });
}

fn window_id(json: &[u8]) -> Option<u64> {
    let windows: serde_json::Value = serde_json::from_slice(json).ok()?;
    windows
        .as_array()?
        .iter()
        .find(|window| window["app_id"].as_str() == Some("com.olledyberg.KoettWindow"))?["id"]
        .as_u64()
}

#[cfg(test)]
#[path = "rune_window/tests.rs"]
mod tests;
