#[path = "windows/clipboard_restore.rs"]
mod clipboard_restore;
#[path = "windows/meter.rs"]
mod meter;
#[path = "windows/paste_timing.rs"]
mod paste_timing;
// Pure pill state; its drawing and accessibility callers only build on Windows.
#[allow(dead_code)]
#[path = "windows/pill_state.rs"]
mod pill_state;
#[path = "windows/pin_policy.rs"]
mod pin_policy;
#[allow(dead_code)]
#[path = "windows/setup.rs"]
mod setup;

#[test]
fn plain_text_restore_needs_a_target_read_after_the_paste_chord() {
    use clipboard_restore::{TextDecision::*, text_decision};
    use std::time::{Duration, Instant};
    let ms = Duration::from_millis;
    let sync = Instant::now();
    let posted = sync + ms(400);
    let decide = |read, elapsed| text_decision(posted, read, posted + ms(elapsed), true);

    assert_eq!(decide(None, 1499), Wait);
    assert_eq!(decide(Some(sync), 1499), Wait);
    assert_eq!(decide(Some(posted), 0), Schedule);
    assert_eq!(decide(Some(posted + ms(1499)), 1520), Schedule);
    assert_eq!(decide(None, 1500), KeepTranscript);
    assert_eq!(decide(Some(sync), 1500), KeepTranscript);
    assert_eq!(decide(Some(posted + ms(1501)), 1520), KeepTranscript);
}

#[test]
fn newer_clipboard_copy_wins_even_with_a_paste_receipt() {
    use clipboard_restore::{TextDecision::ChangedExternally, text_decision};
    use std::time::{Duration, Instant};
    let posted = Instant::now();
    for read in [None, Some(posted)] {
        assert_eq!(
            text_decision(posted, read, posted + Duration::from_secs(2), false),
            ChangedExternally
        );
    }
}

#[test]
fn a_clipboard_conflict_never_triggers_a_recovery_copy() {
    use clipboard_restore::{CLIPBOARD_CHANGED, should_recover};
    assert!(!should_recover(Some(CLIPBOARD_CHANGED)));
    assert!(!should_recover(None));
    assert!(should_recover(Some(
        "Focus changed; drawing was not pasted"
    )));
}
