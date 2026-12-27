use super::*;

const KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
const FEED_URL: Option<&str> = Some("https://example.com/feed.json");

#[test]
fn a_build_without_all_three_settings_is_inert() {
    assert!(parse_config(None, None, None, false).is_none());
    assert!(parse_config(FEED_URL, None, Some("3"), false).is_none());
    assert!(parse_config(FEED_URL, Some(KEY), None, false).is_none());
    assert!(parse_config(None, Some(KEY), Some("3"), false).is_none());
    assert!(parse_config(FEED_URL, Some(KEY), Some("3"), false).is_some());
}

#[test]
fn bad_settings_are_inert_too() {
    assert!(parse_config(FEED_URL, Some("short"), Some("3"), false).is_none());
    assert!(parse_config(FEED_URL, Some(KEY), Some("0"), false).is_none());
    assert!(parse_config(FEED_URL, Some(KEY), Some("x"), false).is_none());
    let lab = Some("http://127.0.0.1:9/feed.json");
    assert!(parse_config(lab, Some(KEY), Some("3"), false).is_none());
    assert!(parse_config(lab, Some(KEY), Some("3"), true).is_some());
    assert!(parse_config(Some("http://example.com/f"), Some(KEY), Some("3"), true).is_none());
}

#[test]
fn only_an_installed_version_tree_can_be_replaced() {
    assert_eq!(
        install_location(Path::new(
            "/home/a/.local/lib/koett/versions/abc/libexec/koett"
        )),
        Some((PathBuf::from("/home/a/.local"), "abc".to_owned()))
    );
    for path in [
        "/home/a/dev/koett/target/release/koett",
        "/usr/bin/koett",
        // Where the .deb, .rpm and Arch packages put it.
        "/usr/lib/koett/libexec/koett",
        "/lib/koett/versions/abc/koett",
    ] {
        assert_eq!(install_location(Path::new(path)), None, "{path}");
    }
}

#[test]
fn only_a_newer_build_that_was_not_rolled_back_is_offered() {
    let feed = |build| Feed {
        schema: 1,
        version: "1".into(),
        build,
        expires: 0,
        arch: "x".into(),
        url: "u".into(),
        length: 1,
        sha256: String::new(),
        signature: String::new(),
    };
    assert!(offered(&feed(8), 7, 0));
    assert!(!offered(&feed(7), 7, 0));
    assert!(!offered(&feed(6), 7, 0));
    assert!(!offered(&feed(8), 7, 8));
    assert!(offered(&feed(9), 7, 8));
}

#[test]
fn old_versions_go_except_the_two_newest_and_any_in_use() {
    let ids = |list: &[&str]| list.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
    assert!(removable(&ids(&["a", "b"]), &[]).is_empty());
    assert_eq!(removable(&ids(&["a", "b", "c"]), &[]), ["a"]);
    assert!(removable(&ids(&["a", "b", "c"]), &["a"]).is_empty());
}

#[test]
fn the_replaced_version_leaves_the_next_ones_paths() {
    let root = Path::new("/p/lib/koett/versions/old");
    let list = std::ffi::OsStr::new("/p/lib/koett/versions/old/runtime/bin:/usr/bin:/bin");
    assert_eq!(without_root(list, root).unwrap(), "/usr/bin:/bin");
    let only = std::ffi::OsStr::new("/p/lib/koett/versions/old/runtime/gtk/share");
    assert_eq!(without_root(only, root), None);
    // A sibling whose name merely starts the same stays.
    let sibling = std::ffi::OsStr::new("/p/lib/koett/versions/older/bin");
    assert_eq!(without_root(sibling, root).unwrap(), sibling);
}

#[test]
fn a_hung_step_is_stopped() {
    let started = std::time::Instant::now();
    let status = bounded(Duration::from_secs(1), "sleep")
        .arg("30")
        .status()
        .unwrap();
    assert!(!status.success());
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_folder_this_user_cannot_write_is_not_replaceable() {
    assert!(writable(&std::env::temp_dir()));
    assert!(!writable(Path::new("/no/such/folder")));
}

#[test]
fn a_failed_install_never_offers_a_rollback_to_itself() {
    let state = State {
        previous: Some("running".into()),
        ..State::default()
    };
    assert_eq!(rollback_target(&state, "running"), None);
    assert_eq!(rollback_target(&state, "newer").as_deref(), Some("running"));
    assert_eq!(rollback_target(&State::default(), "running"), None);
}

#[test]
fn a_missing_folder_counts_if_a_parent_can_hold_it() {
    let folder = std::env::temp_dir().join("koett-no-such/share/applications");
    assert!(creatable(&folder));
    assert!(!creatable(Path::new("/proc/koett-no-such/share")));
}

#[test]
fn a_refused_quit_stops_the_watcher() {
    let mut sleeper = std::process::Command::new("sleep");
    let watcher = sleeper.arg("30").spawn().unwrap();
    let pid = watcher.id();
    quit_was_refused(watcher, Duration::from_millis(1));
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
}

#[test]
fn a_stalled_window_cannot_end_a_recording_or_meeting() {
    use super::super::{MEETING_ACTIVITY, MeetingActivity, QUIT_BUSY, runtime_test_guard};
    let _guard = runtime_test_guard();
    let previous = ENGINE_READY.swap(true, Ordering::Relaxed);
    let tick = |at| *LAST_READY_TICK.lock().unwrap() = at;
    set_ui_state(false, false);
    assert_eq!(control("update-status").unwrap()["started"], true);
    assert!(!can_stop_stalled());
    tick(Some(Instant::now() - UI_FRESHNESS));
    assert_eq!(control("update-status").unwrap()["started"], false);
    QUIT_BUSY.store(true, Ordering::Release);
    let stop = format!(
        "update-stop-stalled {} {}",
        std::process::id(),
        current_build()
    );
    assert_eq!(control(&stop).unwrap()["error"]["code"], "busy");
    QUIT_BUSY.store(false, Ordering::Release);
    MEETING_ACTIVITY.store(MeetingActivity::Processing as u8, Ordering::Release);
    assert!(!can_stop_stalled());
    MEETING_ACTIVITY.store(MeetingActivity::Idle as u8, Ordering::Release);
    assert!(can_stop_stalled());
    tick(None);
    ENGINE_READY.store(previous, Ordering::Relaxed);
}

#[test]
fn a_failed_reservation_leaves_the_app_free() {
    let _guard = super::super::runtime_test_guard();
    super::super::QUIT_BUSY.store(true, Ordering::SeqCst);
    assert!(!reserve());
    assert!(admit().is_some());
    super::super::QUIT_BUSY.store(false, Ordering::SeqCst);
}
#[test]
fn updater_cannot_reserve_during_meeting_processing() {
    use super::super::{MEETING_ACTIVITY, MeetingActivity, meeting_reserved, runtime_test_guard};
    let _guard = runtime_test_guard();
    assert!(idle());

    MEETING_ACTIVITY.store(MeetingActivity::Processing as u8, Ordering::Release);
    let reserved = reserve();
    let dictation_reserved = meeting_reserved();
    MEETING_ACTIVITY.store(MeetingActivity::Idle as u8, Ordering::Release);
    RESERVED.store(false, Ordering::SeqCst);

    assert!(!reserved);
    assert!(!dictation_reserved);
    assert!(idle());
}

#[test]
fn rejected_input_during_startup_does_not_prevent_rollback() {
    use super::super::{QUIT_BUSY, runtime_test_guard};
    let _guard = runtime_test_guard();
    let ready = ENGINE_READY.swap(false, Ordering::Relaxed);
    let work = ADMITTED_WORK.swap(false, Ordering::Relaxed);
    QUIT_BUSY.store(true, Ordering::Release);
    drop(admit().expect("gate open"));
    assert!(can_stop_stalled());
    let _gate = admit().expect("gate open");
    accepting_work();
    assert!(!can_stop_stalled());
    QUIT_BUSY.store(false, Ordering::Release);
    ENGINE_READY.store(ready, Ordering::Relaxed);
    ADMITTED_WORK.store(work, Ordering::Relaxed);
}
