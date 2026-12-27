use super::*;
use std::time::Duration;
fn sample(id: Option<u32>, modifiers: Option<u8>) -> Sample {
    Sample {
        focused: id,
        own_window: false,
        modifiers,
    }
}
#[test]
fn gnome_requires_fresh_released_modifiers_before_posting() {
    for modifiers in [None, Some(1)] {
        let sample = gnome_paste_sample(Some((74, "editor".into(), modifiers)), false);
        assert_eq!(
            post_refusal(Some(74), sample),
            Some("modifiers_held_before_post")
        );
    }
    let released = gnome_paste_sample(Some((74, "editor".into(), Some(0))), false);
    assert_eq!(post_refusal(Some(74), released), None);
    let changed = gnome_paste_sample(Some((75, "editor".into(), Some(0))), false);
    assert!(post_refusal(Some(74), changed).is_some());
    assert!(post_refusal(Some(74), gnome_paste_sample(None, false)).is_some());
}

#[test]
fn stop_modifiers_release_after_the_old_timeout_then_paste_once() {
    for modifier in [1, 2, 4] {
        let mut gate = PasteGate::new(Some(74));
        assert_eq!(
            gate.observe(sample(Some(74), Some(modifier)), Duration::ZERO),
            Decision::Wait("modifiers_held")
        );
        assert_eq!(
            gate.observe(
                sample(Some(74), Some(modifier)),
                Duration::from_millis(1100)
            ),
            Decision::Wait("modifiers_held")
        );
        assert!(Duration::from_millis(1250) < PASTE_WAIT);
        assert_eq!(
            gate.observe(sample(Some(74), Some(0)), Duration::from_millis(1250)),
            Decision::Wait("settling")
        );
        assert_eq!(
            gate.observe(sample(Some(74), Some(0)), Duration::from_millis(1300)),
            Decision::Post
        );
        assert_eq!(
            post_refusal(Some(74), sample(Some(74), Some(modifier))),
            Some("modifiers_held_before_post")
        );
        assert_eq!(
            post_refusal(Some(74), sample(Some(75), Some(0))),
            Some("focus_changed_before_post")
        );
    }
}
#[test]
fn focus_and_modifiers_are_checked_again_after_keyboard_setup() {
    assert_eq!(post_refusal(Some(42), sample(Some(42), Some(0))), None);
    assert_eq!(post_refusal(Some(42), sample(Some(42), None)), None);
    assert_eq!(
        post_refusal(Some(42), sample(Some(43), Some(0))),
        Some("focus_changed_before_post")
    );
    for mask in [1, 2, 4, 8] {
        assert_eq!(
            post_refusal(Some(42), sample(Some(42), Some(mask))),
            Some("modifiers_held_before_post")
        );
    }
}
#[test]
fn missing_focus_during_overlay_release_waits_then_posts_to_original_window() {
    let mut gate = PasteGate::new(Some(42));
    assert_eq!(
        gate.observe(sample(None, Some(0)), Duration::ZERO),
        Decision::Wait("focus_unavailable")
    );
    assert_eq!(
        gate.observe(sample(Some(42), Some(0)), Duration::from_millis(40)),
        Decision::Wait("settling")
    );
    assert_eq!(
        gate.observe(sample(Some(42), Some(0)), Duration::from_millis(80)),
        Decision::Post
    );
}
#[test]
fn transient_koett_focus_never_becomes_the_paste_target() {
    let mut gate = PasteGate::new(Some(42));
    let mut own = sample(None, Some(0));
    own.own_window = true;
    assert_eq!(
        gate.observe(own, Duration::ZERO),
        Decision::Wait("koett_active")
    );
    assert_eq!(
        gate.observe(sample(Some(42), Some(0)), Duration::from_millis(30)),
        Decision::Wait("settling")
    );
    assert_eq!(
        gate.observe(sample(Some(42), Some(0)), Duration::from_millis(60)),
        Decision::Post
    );
}
#[test]
fn different_window_or_remapped_id_is_never_guessed_safe() {
    let mut gate = PasteGate::new(Some(42));
    assert_eq!(
        gate.observe(sample(Some(43), Some(0)), Duration::ZERO),
        Decision::Refuse("focus_changed")
    );
    let mut missing = PasteGate::new(None);
    assert_eq!(
        missing.observe(sample(Some(42), Some(0)), Duration::ZERO),
        Decision::Refuse("target_missing")
    );
}
#[test]
fn each_held_modifier_waits_for_a_clean_stable_release() {
    for held in [1, 2, 4, 8, 15] {
        let mut gate = PasteGate::new(Some(42));
        assert_eq!(
            gate.observe(sample(Some(42), Some(held)), Duration::ZERO),
            Decision::Wait("modifiers_held")
        );
        assert_eq!(
            gate.observe(sample(Some(42), Some(0)), Duration::from_millis(50)),
            Decision::Wait("settling")
        );
        assert_eq!(
            gate.observe(sample(Some(42), Some(0)), Duration::from_millis(80)),
            Decision::Post
        );
    }
}
#[test]
fn drawing_retry_never_rebinds_text_after_the_image() {
    let target = retry_target(None, true, || Some(7));
    let mut image = PasteGate::new(target);
    image.observe(sample(Some(7), None), Duration::ZERO);
    assert_eq!(
        image.observe(sample(Some(7), None), Duration::from_millis(50)),
        Decision::Post
    );
    let mut text = PasteGate::new(target);
    assert_eq!(
        text.observe(sample(Some(8), None), Duration::ZERO),
        Decision::Refuse("focus_changed")
    );
    for missing in [None, Some(PASTE_NOW)] {
        assert_eq!(retry_target(None, true, || missing), None);
    }
    assert_eq!(retry_target(Some(Some(PASTE_NOW)), true, || panic!()), None);
    for queued in [Some(7), None] {
        assert_eq!(retry_target(Some(queued), true, || panic!()), queued);
    }
    assert_eq!(retry_target(None, false, || panic!()), Some(PASTE_NOW));
}

#[test]
fn explicit_recovery_binds_once_and_unavailable_keyboard_access_is_not_a_new_permission_gate() {
    let mut gate = PasteGate::new(Some(PASTE_NOW));
    assert_eq!(
        gate.observe(sample(Some(7), None), Duration::ZERO),
        Decision::Wait("settling")
    );
    assert_eq!(
        gate.observe(sample(Some(8), None), Duration::from_millis(50)),
        Decision::Refuse("focus_changed")
    );
    let mut gate = PasteGate::new(Some(7));
    gate.observe(sample(Some(7), None), Duration::ZERO);
    assert_eq!(
        gate.observe(sample(Some(7), None), Duration::from_millis(50)),
        Decision::Post
    );
}
#[test]
fn capture_uses_underlying_workspace_only_for_our_active_keyboard_layer() {
    assert_eq!(captured_target(None, false, false, Some(42)), None);
    assert_eq!(captured_target(None, false, true, Some(42)), Some(42));
    assert_eq!(captured_target(Some(7), false, true, Some(42)), Some(7));
    assert_eq!(captured_target(None, true, true, Some(42)), None);
    assert_eq!(
        workspace_target(
            &serde_json::json!([{ "is_focused":false,"active_window_id":7},{"is_focused":true,"active_window_id":42}])
        ),
        Some(42)
    );
    assert_eq!(
        workspace_target(&serde_json::json!([{ "is_focused":true,"active_window_id":null}])),
        None
    );
}
#[test]
fn a_stuck_niri_query_is_killed_and_reaped() {
    let child = Command::new("python3")
        .args(["-c", "import time; time.sleep(2)"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    let start = std::time::Instant::now();
    assert!(bounded_json(child, Duration::from_millis(30)).is_none());
    assert!(start.elapsed() < Duration::from_millis(500));
    assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
}
#[test]
fn metadata_log_is_private_bounded_and_rotates() {
    use std::os::unix::fs::PermissionsExt;
    let root = directories::BaseDirs::new()
        .unwrap()
        .cache_dir()
        .join(format!("koett-log-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let line =
        "delivery_step kind=text bytes=37 reason=focus_changed expected=Some(42) observed=Some(43)";
    write_delivery_metadata(&root, line).unwrap();
    assert_eq!(
        std::fs::metadata(root.join("delivery.log"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(&root).unwrap().permissions().mode() & 0o777,
        0o700
    );
    std::fs::write(root.join("delivery.log"), vec![b'x'; 256 * 1024 + 1]).unwrap();
    write_delivery_metadata(&root, line).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("delivery.log")).unwrap(),
        format!("{line}\n")
    );
    assert!(root.join("delivery.previous.log").exists());
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn drawing_settle_keeps_clipboard_hold_inside_one_short_budget() {
    assert!(AFTER_IMAGE_READ >= Duration::from_millis(100));
    assert!(AFTER_IMAGE_READ < DRAWING_SETTLE);
    assert!(DRAWING_SETTLE <= Duration::from_millis(300));
}
