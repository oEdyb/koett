use serde_json::json;
use std::io::{BufRead, Write};
use std::os::{fd::AsRawFd, unix::net::UnixStream};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

struct Watch {
    current: String,
    seconds: f64,
    meeting_processing: bool,
    readers: Vec<UnixStream>,
}
static WATCH: LazyLock<Mutex<Watch>> = LazyLock::new(|| {
    Mutex::new(Watch {
        current: json!({"state":"idle","seconds":0.0,"level":0.0,"mode":"dictation"}).to_string()
            + "\n",
        seconds: 0.0,
        meeting_processing: false,
        readers: Vec::new(),
    })
});

pub(super) fn subscribe(mut stream: UnixStream) {
    if stream.set_nonblocking(true).is_err() {
        return;
    }
    let Ok(mut watch) = WATCH.lock() else { return };
    watch.readers.retain(|reader| {
        let mut fd = libc::pollfd {
            fd: reader.as_raw_fd(),
            events: 0,
            revents: 0,
        };
        (unsafe { libc::poll(&mut fd, 1, 0) }) >= 0
            && fd.revents & (libc::POLLHUP | libc::POLLERR) == 0
    });
    if watch.readers.len() >= 16 {
        return;
    }
    if stream
        .write(watch.current.as_bytes())
        .is_ok_and(|count| count == watch.current.len())
    {
        watch.readers.push(stream);
    }
}

pub(super) fn publish(state: &str, seconds: f64, level: f64, mode: &str) {
    let Ok(mut watch) = WATCH.lock() else { return };
    let seconds = if state == "transcribing" && seconds == 0.0 {
        watch.seconds
    } else {
        seconds
    };
    watch.seconds = seconds;
    let line = json!({"state":state,"seconds":seconds,"level":level.clamp(0.0,1.0),"mode":mode})
        .to_string()
        + "\n";
    if line == watch.current {
        return;
    }
    watch.current.clone_from(&line);
    // A partial write drops this reader too: a JSON line must stay whole.
    watch.readers.retain_mut(|reader| {
        reader
            .write(line.as_bytes())
            .is_ok_and(|count| count == line.len())
    });
}

pub(super) fn meeting(view: &crate::meeting::MeetingView) {
    if let Ok(mut watch) = WATCH.lock() {
        watch.meeting_processing = matches!(
            view,
            crate::meeting::MeetingView::Closing { .. }
                | crate::meeting::MeetingView::Processing { .. }
        );
    }
}

pub(super) fn update(
    state: &str,
    started: Option<Instant>,
    levels: Option<&crate::audio::AudioLevels>,
    meeting: Option<&crate::meeting::MeetingScope>,
    drawn_level: Option<f64>,
) {
    let now = Instant::now();
    let mut mode = "dictation";
    #[cfg(feature = "ask")]
    if crate::assistant::status()["phase"]
        .as_str()
        .is_some_and(|phase| matches!(phase, "Listening…" | "Transcribing…" | "Answering…"))
    {
        mode = "ask";
    }
    let (started, rms) = if let Some(meeting) = meeting {
        mode = "meeting";
        (Some(meeting.zero()), meeting.levels().you.rms(now))
    } else {
        (started, levels.map_or(0.0, |levels| levels.current().0))
    };
    let meeting_processing = WATCH.lock().is_ok_and(|watch| watch.meeting_processing);
    if started.is_none() && meeting_processing && mode == "dictation" {
        mode = "meeting";
    }
    let phase = if started.is_some() {
        "recording"
    } else if state.starts_with("Transcribing") || meeting_processing {
        "transcribing"
    } else {
        "idle"
    };
    publish(
        phase,
        started.map_or(0.0, |started| {
            now.saturating_duration_since(started).as_secs_f64()
        }),
        if phase == "recording" {
            drawn_level.unwrap_or_else(|| super::recording_overlay::timeline::level(rms))
        } else {
            0.0
        },
        mode,
    );
}

pub(super) fn client() -> Result<(), String> {
    let mut stream = UnixStream::connect(super::control::path()?)
        .map_err(|_| "Koett is not running. Launch Koett first")?;
    stream.write_all(b"watch").map_err(|e| e.to_string())?;
    stream
        .shutdown(std::net::Shutdown::Write)
        .map_err(|e| e.to_string())?;
    let mut reader = std::io::BufReader::new(stream);
    let stdout = std::io::stdout();
    let mut stdout = stdout.lock();
    loop {
        let mut fds = [
            libc::pollfd {
                fd: reader.get_ref().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: stdout.as_raw_fd(),
                events: 0,
                revents: 0,
            },
        ];
        // poll reports a closed output pipe even when the idle app sends nothing.
        let timeout = if reader.buffer().is_empty() { 200 } else { 0 };
        if unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) } < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        if fds[1].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Ok(());
        }
        if fds[0].revents == 0 && reader.buffer().is_empty() {
            continue;
        }
        let mut line = String::new();
        if reader.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Ok(());
        }
        if stdout
            .write_all(line.as_bytes())
            .and_then(|()| stdout.flush())
            .is_err()
        {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stalled_subscriber_is_dropped_without_waiting() {
        let (writer, _reader) = UnixStream::pair().unwrap();
        writer.set_nonblocking(true).unwrap();
        let mut watch = WATCH.lock().unwrap();
        watch.readers.clear();
        watch.readers.push(writer);
        drop(watch);
        let started = Instant::now();
        for tick in 0..10000 {
            publish("recording", tick as f64, 0.5, "dictation");
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert!(WATCH.lock().unwrap().readers.is_empty());
        publish("recording", 2.5, 0.6, "dictation");
        publish("transcribing", 0.0, 0.0, "dictation");
        let current: serde_json::Value =
            serde_json::from_str(&WATCH.lock().unwrap().current).unwrap();
        assert_eq!(current["seconds"], 2.5);
        publish("idle", 0.0, 0.0, "dictation");
    }
}
