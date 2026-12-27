use super::*;
#[test]
fn x11_drawing_retry_restores_the_bundle_even_when_focus_moves() {
    for focus in [Some(7), Some(8)] {
        let mut steps = Vec::new();
        let (outcome, reply) = x11_result(
            "words",
            Some(b"png"),
            |step| {
                match step {
                    X11Step::Drawing(data) => {
                        assert_eq!(data, b"png");
                        steps.push("image");
                    }
                    X11Step::Text(text) => {
                        assert_eq!(text, "words");
                        require_x11_target(Some(7), focus)?;
                        steps.push("text");
                    }
                    X11Step::Restore(text) => {
                        assert_eq!(text, "words");
                        steps.push("bundle");
                    }
                }
                Ok(())
            },
            |text| text == "words",
        );
        if focus == Some(7) {
            assert_eq!(steps, ["image", "text", "bundle"]);
            assert_eq!(outcome, Outcome::Pasted);
            assert_eq!(reply, Ok(()));
        } else {
            assert_eq!(steps, ["image", "bundle"]);
            assert_eq!(
                outcome,
                Outcome::Partial {
                    text_landed: false,
                    other_copied: true
                }
            );
            assert!(reply.unwrap_err().contains("Drawing pasted"));
        }
    }
}

#[test]
fn an_emptied_dictation_delivers_nothing_unless_it_has_an_image() {
    let rules = [crate::replacements::Replacement {
        phrase: "um".into(),
        replacement: String::new(),
    }];
    let emptied = crate::replacements::apply("um", &rules);
    assert!(nothing_to_deliver(&emptied, false));
    assert!(nothing_to_deliver(" \n", false));
    assert!(!nothing_to_deliver(&emptied, true));
    assert!(!nothing_to_deliver("kept", false));
}

#[test]
fn x11_focus_without_a_window_never_passes_the_paste_guard() {
    // None (0) and PointerRoot (1) would match themselves, and the key would go
    // to whichever window is under the pointer at paste time.
    for focus in [0, 1] {
        let seen = recovery::x11_window(focus);
        assert_eq!(seen, None);
        assert!(require_x11_target(seen, seen).is_err());
    }
    let window = recovery::x11_window(42);
    assert_eq!(require_x11_target(window, window), Ok(()));
}

#[test]
fn x11_focus_guard_preserves_clipboard_only_recovery() {
    assert_eq!(require_x11_target(Some(42), Some(42)), Ok(()));
    for (target, focused) in [
        (Some(42), Some(99)),
        (Some(42), None),
        (None, Some(42)),
        (None, None),
    ] {
        let (sender, receiver) = mpsc::channel();
        let tray = TrayUpdates { sender };
        let delivered = require_x11_target(target, focused);
        assert!(delivered.is_err());
        let _ = report_outcome(
            Some(&tray),
            settle_delivery(delivered.clone(), None, |_| false),
        );
        assert!(matches!(
            receiver.try_recv(),
            Ok(TrayMessage::Window(window::Update::DeliveryFailed))
        ));
    }
}

#[test]
fn result_stays_pending_until_typed_delivery_outcome_including_recovery_failure() {
    let (sender, receiver) = mpsc::channel();
    let tray = TrayUpdates { sender };
    cache_completed(Some(&tray), "private fixture");
    assert!(matches!(
        receiver.try_recv(),
        Ok(TrayMessage::Window(window::Update::DeliveryStarted))
    ));
    assert!(matches!(
        receiver.try_recv(),
        Ok(TrayMessage::Window(window::Update::Completed(_)))
    ));
    let _ = report_outcome(
        Some(&tray),
        settle_delivery(Err("target changed".into()).clone(), None, |_| false),
    );
    assert!(matches!(
        receiver.try_recv(),
        Ok(TrayMessage::Window(window::Update::DeliveryFailed))
    ));
}
#[test]
fn a_drawing_that_did_not_paste_is_copied_only_when_the_offer_is_verified() {
    let refused = || Err::<Pasted, String>("focus changed".into());
    let all = || Ok::<Pasted, String>(Pasted::All);
    assert_eq!(settle_bundle(all(), Ok(()), false), Outcome::Pasted);
    assert_eq!(settle_bundle(refused(), Ok(()), true), Outcome::Copied);
    assert_eq!(
        settle_bundle(refused(), Ok(()), false),
        Outcome::Failed("focus changed".into()),
        "offer not read back: the rescue stays"
    );
    assert_eq!(
        settle_bundle(refused(), Err("ownership changed".into()), true),
        Outcome::Failed("focus changed".into())
    );
    assert_eq!(
        settle_bundle(all(), Err("ownership changed".into()), false),
        Outcome::Pasted,
        "everything landed; offering Paste would paste it twice"
    );
}

#[test]
fn a_clipboard_manager_read_before_the_key_is_not_a_paste() {
    let served = std::sync::atomic::AtomicU64::new(0);
    // CopyQ reads each new selection as soon as Koett offers it, before any key.
    served.fetch_add(2, std::sync::atomic::Ordering::Release);
    let mark = ReadMark::now(&served);
    assert!(!mark.read(&served), "reads before the key don't count");
    served.fetch_add(1, std::sync::atomic::Ordering::Release);
    assert!(mark.read(&served), "a read after the key is the paste");
}

#[test]
fn each_half_of_a_drawing_result_is_reported_on_its_own() {
    let failed = || Err::<(), String>("focus changed".into());
    assert_eq!(combine(Ok(()), Ok(())), Ok(Pasted::All));
    assert_eq!(
        combine(failed(), Ok(())),
        Ok(Pasted::TextOnly("focus changed".into()))
    );
    assert_eq!(
        combine(Ok(()), Err("not read".into())),
        Ok(Pasted::DrawingOnly("not read".into())),
        "the drawing landed first and must not be offered again"
    );
    assert_eq!(
        combine(failed(), Err("not read".into())),
        Err("not read".into())
    );
}

#[test]
fn a_half_that_landed_is_never_offered_for_pasting_again() {
    let text_only = || Ok::<Pasted, String>(Pasted::TextOnly("focus changed".into()));
    let drawing_only = || Ok::<Pasted, String>(Pasted::DrawingOnly("not read".into()));
    assert_eq!(
        settle_bundle(text_only(), Ok(()), true),
        Outcome::Partial {
            text_landed: true,
            other_copied: true
        }
    );
    assert_eq!(
        settle_bundle(drawing_only(), Ok(()), true),
        Outcome::Partial {
            text_landed: false,
            other_copied: true
        }
    );
    for offered in [Ok(()), Err("ownership changed".into())] {
        assert_eq!(
            settle_bundle(drawing_only(), offered, false),
            Outcome::Partial {
                text_landed: false,
                other_copied: false
            }
        );
    }
    let (sender, receiver) = mpsc::channel();
    let tray = TrayUpdates { sender };
    let shown = report_outcome(
        Some(&tray),
        Outcome::Partial {
            text_landed: false,
            other_copied: true,
        },
    );
    assert_eq!(shown, Ok(()), "no error row over the result");
    assert!(matches!(
        receiver.try_recv(),
        Ok(TrayMessage::Window(window::Update::Partial {
            text_landed: false,
            other_copied: true
        }))
    ));
}

#[test]
fn a_paste_that_failed_but_copied_says_so_once_and_shows_no_error() {
    let (sender, receiver) = mpsc::channel();
    let tray = TrayUpdates { sender };
    let outcome = settle_delivery(Err("target changed".into()), Some("hello"), |text| {
        assert_eq!(text, "hello");
        true
    });
    assert_eq!(outcome, Outcome::Copied);
    assert_eq!(report_outcome(Some(&tray), outcome), Ok(()));
    assert!(matches!(
        receiver.try_recv(),
        Ok(TrayMessage::Window(window::Update::Copied))
    ));
    assert!(
        receiver.try_recv().is_err(),
        "nothing else, so the pill says it once"
    );
}

#[test]
fn only_a_clipboard_that_failed_too_keeps_the_sticky_rescue() {
    let (sender, receiver) = mpsc::channel();
    let tray = TrayUpdates { sender };
    let outcome = settle_delivery(Err("target changed".into()), Some("hello"), |_| false);
    assert_eq!(
        report_outcome(Some(&tray), outcome),
        Err("target changed".into())
    );
    assert!(matches!(
        receiver.try_recv(),
        Ok(TrayMessage::Window(window::Update::DeliveryFailed))
    ));
}

#[test]
fn an_image_result_keeps_the_rescue_and_a_paste_never_checks_the_clipboard() {
    let image = settle_delivery(Err("not pasted".into()), None, |_| unreachable!());
    assert_eq!(image, Outcome::Failed("not pasted".into()));
    let pasted = settle_delivery(Ok(()), Some("hello"), |_| unreachable!());
    assert_eq!(pasted, Outcome::Pasted);
}

#[test]
fn delivery_recovery_is_typed_and_independent_of_storage() {
    let (sender, receiver) = mpsc::channel();
    let tray = TrayUpdates { sender };
    let _ = report_outcome(
        Some(&tray),
        settle_delivery(Ok(()).clone(), None, |_| false),
    );
    assert!(matches!(
        receiver.try_recv(),
        Ok(TrayMessage::Window(window::Update::Delivered))
    ));
    let _ = report_outcome(
        Some(&tray),
        settle_delivery(
            Err("guarded clipboard-only result".into()).clone(),
            None,
            |_| false,
        ),
    );
    assert!(matches!(
        receiver.try_recv().unwrap(),
        TrayMessage::Window(window::Update::DeliveryFailed)
    ));
    let status = completion::save_completion_status(Err("storage failed".into()));
    assert_eq!(status, "@error:storage failed. Use Copy last transcript");
    assert!(receiver.try_recv().is_err());
}

#[test]
fn completed_text_remains_copyable_when_delivery_and_storage_fail() {
    let (sender, receiver) = mpsc::channel();
    let tray = TrayUpdates { sender };
    cache_completed(Some(&tray), "Recover this exact result");
    let status = completion::save_completion_status(Err("history and fallback failed".into()));
    assert!(status.starts_with("@error:history and fallback failed"));
    assert!(matches!(
        receiver.recv().unwrap(),
        TrayMessage::Window(window::Update::DeliveryStarted)
    ));
    assert!(
        matches!(receiver.recv().unwrap(), TrayMessage::Window(window::Update::Completed(text)) if text == "Recover this exact result")
    );
}

#[test]
fn queued_pill_paste_never_adopts_the_window_focused_at_dispatch() {
    let _guard = runtime_test_guard();
    let (engine, _received, _updates) = EngineHandle::controlled();
    let mut app = LinuxEngine::new(engine);
    for clicked in [Some(42), None] {
        let action = recovery::pill_paste(|| clicked);
        let DispatchControl::PasteLast(Some(request)) = app.dispatch(action, None, || Some(99))
        else {
            panic!("pill lost the click target before delivery");
        };
        assert_eq!(request.target(), clicked);
        assert!(require_x11_target(request.target(), Some(99)).is_err());
        for drawing in [false, true] {
            assert_eq!(
                output::retry_target(Some(request.target()), drawing, || Some(99)),
                clicked
            );
        }
    }
}
