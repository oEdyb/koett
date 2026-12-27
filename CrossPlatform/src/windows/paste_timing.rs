use std::time::{Duration, Instant};

const SETTLE: Duration = Duration::from_millis(250);

pub(super) fn is_clipboard_syncing_process(exe_name: &str) -> bool {
    [
        "vmware-view.exe",
        "omnissa-view.exe",
        "mstsc.exe",
        "msrdc.exe",
        "parsec.exe",
        "wfica32.exe",
    ]
    .iter()
    .any(|name| exe_name.eq_ignore_ascii_case(name))
}

pub(super) fn pre_paste_delay(exe_name: Option<&str>) -> Duration {
    if exe_name.is_some_and(is_clipboard_syncing_process) {
        Duration::from_millis(400)
    } else {
        Duration::ZERO
    }
}

pub(super) fn restore_delay(exe_name: Option<&str>) -> Duration {
    if exe_name.is_some_and(is_clipboard_syncing_process) {
        Duration::from_secs(3)
    } else {
        Duration::from_millis(500)
    }
}

pub(super) fn drawing_settle(exe_name: Option<&str>) -> Duration {
    if exe_name.is_some_and(is_clipboard_syncing_process) {
        Duration::from_secs(1)
    } else {
        SETTLE
    }
}

pub(super) fn text_ready(started: Instant, target_read: Option<Instant>, now: Instant) -> bool {
    match target_read {
        Some(at) => now.saturating_duration_since(at.max(started)) >= Duration::from_millis(200),
        None => now.saturating_duration_since(started) >= Duration::from_millis(1500),
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum DrawingStage {
    Waiting,
    Ready,
    Unconfirmed,
}

/// Let the target finish attaching the image before posting text. A late anonymous
/// read (e.g. Chromium) gets the same gap even across the 1.5 s confirmation deadline.
pub(super) fn drawing_stage(
    started: Instant,
    target_read: Option<Instant>,
    any_read: Option<Instant>,
    now: Instant,
    settle: Duration,
) -> DrawingStage {
    let settled = |at: Instant| now.saturating_duration_since(at.max(started)) >= settle;
    match target_read {
        Some(at) if settled(at) => DrawingStage::Ready,
        Some(_) => DrawingStage::Waiting,
        None if now.saturating_duration_since(started) < Duration::from_millis(1500) => {
            DrawingStage::Waiting
        }
        None if any_read.is_some_and(|at| !settled(at)) => DrawingStage::Waiting,
        None => DrawingStage::Unconfirmed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_clients_get_time_to_sync_before_paste_and_restore() {
        let ms = Duration::from_millis;
        for exe in [
            "VMware-View.exe",
            "Omnissa-View.EXE",
            "mstsc.exe",
            "MSRDC.EXE",
            "parsec.exe",
            "WFICA32.exe",
        ] {
            assert!(is_clipboard_syncing_process(exe));
            assert_eq!(pre_paste_delay(Some(exe)), ms(400));
            assert_eq!(restore_delay(Some(exe)), ms(3000));
            assert_eq!(drawing_settle(Some(exe)), ms(1000));
        }
        for exe in [
            None,
            Some(""),
            Some("notmstsc.exe"),
            Some("parsec.exe.bak"),
            Some("Code.exe"),
        ] {
            assert_eq!(pre_paste_delay(exe), ms(0));
            assert_eq!(restore_delay(exe), ms(500));
            assert_eq!(drawing_settle(exe), ms(250));
        }
    }

    #[test]
    fn remote_drawing_keeps_the_full_second() {
        let start = Instant::now();
        let settle = drawing_settle(Some("mstsc.exe"));
        let stage = |ms| {
            drawing_stage(
                start,
                Some(start),
                None,
                start + Duration::from_millis(ms),
                settle,
            )
        };
        assert_eq!(stage(999), DrawingStage::Waiting);
        assert_eq!(stage(1000), DrawingStage::Ready);
    }

    #[test]
    fn the_text_follows_250_ms_after_the_drawing_is_read() {
        let start = Instant::now();
        let late = start + Duration::from_millis(1490);
        let ms = |n| Duration::from_millis(n);
        assert_eq!(
            drawing_stage(start, Some(late), Some(late), late + ms(249), SETTLE),
            DrawingStage::Waiting,
            "the target may still be attaching the drawing"
        );
        assert_eq!(
            drawing_stage(start, Some(late), Some(late), late + ms(250), SETTLE),
            DrawingStage::Ready
        );
        assert_eq!(
            drawing_stage(start, None, None, start + ms(1499), SETTLE),
            DrawingStage::Waiting
        );
        assert_eq!(
            drawing_stage(start, None, None, start + ms(1500), SETTLE),
            DrawingStage::Unconfirmed
        );
        assert_eq!(
            drawing_stage(late, Some(start), Some(start), late + ms(249), SETTLE),
            DrawingStage::Waiting
        );
    }

    #[test]
    fn a_read_that_started_late_still_gets_its_settle() {
        let start = Instant::now();
        let ms = |n| Duration::from_millis(n);
        let slow = start + ms(1400);
        assert_eq!(
            drawing_stage(start, None, Some(slow), start + ms(1500), SETTLE),
            DrawingStage::Waiting,
            "an anonymous read at 1.4 s may still be attaching at 1.5 s"
        );
        assert_eq!(
            drawing_stage(start, None, Some(slow), slow + ms(250), SETTLE),
            DrawingStage::Unconfirmed
        );
        assert_eq!(
            drawing_stage(start, None, Some(start + ms(5)), start + ms(1500), SETTLE),
            DrawingStage::Unconfirmed,
            "a clipboard manager's read at the offer adds no wait"
        );
    }
    #[test]
    fn target_read_keeps_the_processing_gap_and_unknown_reader_keeps_its_bound() {
        let start = Instant::now();
        let read = start + Duration::from_millis(20);
        assert!(!text_ready(
            start,
            Some(read),
            read + Duration::from_millis(199)
        ));
        assert!(text_ready(
            start,
            Some(read),
            read + Duration::from_millis(200)
        ));
        assert!(!text_ready(
            start,
            None,
            start + Duration::from_millis(1499)
        ));
        assert!(text_ready(start, None, start + Duration::from_millis(1500)));
        assert!(!text_ready(start, Some(read), start));
        assert!(!text_ready(
            read,
            Some(start),
            read + Duration::from_millis(199)
        ));
        assert!(text_ready(
            read,
            Some(start),
            read + Duration::from_millis(200)
        ));
        let late = start + Duration::from_millis(1490);
        assert!(!text_ready(
            start,
            Some(late),
            start + Duration::from_millis(1500)
        ));
        assert!(text_ready(
            start,
            Some(late),
            late + Duration::from_millis(200)
        ));
    }
}
