use super::*;
use std::os::unix::fs::PermissionsExt;

/// A pill that runs these lines of shell.
fn drawn(lines: &str) -> Drawn {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let program = std::env::temp_dir().join(format!(
        "koett-pill-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&program, format!("#!/bin/sh\nrm -- \"$0\"\n{lines}\n")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    Drawn {
        program: Some(program),
        ..Drawn::default()
    }
}

fn live(text: &str) -> Told {
    Told {
        phase: Look::Live,
        text: text.into(),
        ..Told::hidden()
    }
}

/// Ticks until `done`, as the engine does; false after two seconds.
fn tick(drawn: &Drawn, told: &Told, done: impl Fn(&Drawn) -> bool) -> bool {
    (0..200).any(|_| {
        drawn.listen();
        drawn.show(told.clone());
        std::thread::sleep(Duration::from_millis(10));
        done(drawn)
    })
}

fn ready(drawn: &Drawn) -> bool {
    drawn.running.borrow().as_ref().is_some_and(|run| run.ready)
}

#[test]
fn a_ready_pill_takes_over_at_the_next_showing_and_hands_back_when_it_ends() {
    let drawn = drawn(r#"echo '{"ready":true}'; read line; read line; exit 0"#);
    assert!(!drawn.show(live("0:00")), "not ready: the plain pill shows");
    assert!(tick(&drawn, &live("0:00"), ready));
    assert!(
        !drawn.show(live("0:01")),
        "never in the middle of a showing"
    );
    drawn.show(Told::hidden());
    assert!(drawn.show(live("0:00")));
    drawn.show(live("0:01"));
    assert!(tick(&drawn, &live("0:01"), |drawn| !drawn.driving()));
    drawn.listen();
    assert!(!drawn.show(live("0:02")), "waits before it tries again");
}

#[test]
fn a_pill_that_never_appears_hands_back() {
    let drawn = drawn(r#"echo '{"ready":true}'; cat > /dev/null"#);
    assert!(tick(&drawn, &Told::hidden(), ready));
    assert!(drawn.show(live("0:00")));
    assert!(tick(&drawn, &live("0:00"), |drawn| !drawn.driving()));
}

#[test]
fn a_pill_that_never_leaves_is_ended() {
    let drawn = drawn(r#"echo '{"ready":true}'; echo '{"shown":true}'; cat > /dev/null"#);
    assert!(tick(&drawn, &Told::hidden(), ready));
    assert!(tick(&drawn, &live("0:00"), |drawn| {
        drawn
            .running
            .borrow()
            .as_ref()
            .is_some_and(|run| run.on_screen)
    }));
    assert!(tick(&drawn, &Told::hidden(), |drawn| drawn
        .running
        .borrow()
        .is_none()));
}

#[test]
fn a_press_before_the_pill_ended_still_counts() {
    let drawn = drawn(r#"echo '{"ready":true}'; read a; echo '{"press":"stop"}'; exit 0"#);
    assert!(tick(&drawn, &Told::hidden(), ready));
    let (lane, _) = buttons(Phase::Meeting, false, false);
    drawn.show(Told {
        lane,
        ..live("0:00")
    });
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(drawn.listen().len(), 1);
}

#[test]
fn a_pill_that_stops_reading_never_blocks() {
    let drawn = drawn(r#"echo '{"ready":true}'; echo '{"shown":true}'; sleep 60"#);
    assert!(tick(&drawn, &Told::hidden(), ready));
    let begun = Instant::now();
    assert!((0..500).any(|n| !drawn.show(live(&n.to_string()))));
    assert!(begun.elapsed() < Duration::from_secs(1));
}

#[test]
fn a_press_counts_only_on_a_button_still_there() {
    let press = r#"echo '{"ready":true}'; read a; echo '{"press":"cancel"}'; echo '{"press":"stop"}'; sleep 60"#;
    let drawn = drawn(press);
    assert!(tick(&drawn, &Told::hidden(), ready));
    let (lane, _) = buttons(Phase::Recording, false, false);
    drawn.show(Told {
        lane,
        ..live("0:00")
    });
    std::thread::sleep(Duration::from_millis(200));
    let pressed: Vec<String> = drawn
        .listen()
        .into_iter()
        .filter_map(|said| match said {
            Said::Press(id) => Some(id),
            _ => None,
        })
        .collect();
    assert_eq!(pressed, ["cancel"]);
}

#[test]
fn a_confirmation_can_only_be_continued_until_it_is_armed() {
    let waiting = |armed| {
        buttons(Phase::MeetingConfirm, false, armed)
            .0
            .iter()
            .map(|button| button.waiting)
            .collect::<Vec<_>>()
    };
    assert_eq!(waiting(false), [true, true, false]);
    assert_eq!(waiting(true), [false, false, false]);
}

#[test]
fn every_row_has_its_look() {
    for (phase, noted, failed, text, expected) in [
        (Phase::Done, false, false, "Hello", Look::Words),
        (Phase::Done, true, false, COPIED, Look::Note),
        (Phase::Done, false, true, "Copy failed", Look::Problem),
        (
            Phase::Message,
            false,
            false,
            "Microphone couldn't start",
            Look::Problem,
        ),
        (
            Phase::Message,
            false,
            false,
            "Display changed · redraw unfinished items",
            Look::Note,
        ),
        (Phase::MeetingSaving, false, false, "1:02", Look::Still),
    ] {
        assert_eq!(look(phase, noted, failed, text), expected, "{text}");
    }
}
