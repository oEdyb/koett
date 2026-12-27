use super::*;

#[test]
fn explicit_program_wins_and_a_missing_override_does_not_use_the_sibling() {
    let executable = std::env::current_exe().expect("test executable");
    assert_eq!(
        lookup(Some(executable.clone().into_os_string()), None),
        Some(executable.clone())
    );
    assert_eq!(lookup(Some(OsString::new()), Some(executable)), None);
}

#[test]
fn sibling_lookup_requires_a_file_and_an_engine_path() {
    let directory = std::env::temp_dir().join(format!("koett-window-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory).expect("test directory");
    let engine = directory.join("koett");
    let sibling = directory.join("koett-window");
    assert_eq!(lookup(None, None), None);
    assert_eq!(lookup(None, Some(engine.clone())), None);
    std::fs::create_dir(&sibling).expect("directory is not a program");
    assert_eq!(lookup(None, Some(engine.clone())), None);
    std::fs::remove_dir(&sibling).expect("remove test directory");
    std::fs::write(&sibling, "").expect("test program");
    assert_eq!(lookup(None, Some(engine)), Some(sibling.clone()));
    std::fs::remove_file(sibling).expect("remove test program");
    std::fs::remove_dir(directory).expect("remove test directory");
}

#[test]
fn missing_program_and_forced_gtk_do_not_spawn() {
    let mut state = State::<()>::Ready;
    for availability in [Availability::Missing, Availability::ForcedGtk] {
        assert_eq!(state.transition(Event::Open(availability)), Action::Gtk);
        assert_eq!(state, State::Ready);
    }
}

#[test]
fn an_available_program_starts_and_a_running_window_is_focused() {
    let mut state = State::Ready;
    assert_eq!(
        state.transition(Event::Open(Availability::Available)),
        Action::Spawn
    );
    assert_eq!(state.transition(Event::Started(())), Action::None);
    assert_eq!(state, State::Running(()));
    assert_eq!(
        state.transition(Event::Open(Availability::Available)),
        Action::Focus
    );
    assert_eq!(
        state.transition(Event::Open(Availability::Missing)),
        Action::Focus,
        "removing the binary does not close its existing window"
    );
    assert_eq!(
        state.transition(Event::Open(Availability::ForcedGtk)),
        Action::Gtk
    );
    assert_eq!(state, State::Running(()));
}

#[test]
fn an_early_failure_falls_back_once_and_disables_rune_for_the_session() {
    for lifetime in [Duration::ZERO, STARTUP] {
        let mut state = State::Running(());
        assert_eq!(
            state.transition(Event::Exited {
                success: false,
                lifetime,
            }),
            Action::FallBack(())
        );
        assert_eq!(state, State::Gtk);
        for availability in [Availability::Available, Availability::Missing] {
            assert_eq!(state.transition(Event::Open(availability)), Action::Gtk);
        }
        assert_eq!(
            state.transition(Event::Exited {
                success: false,
                lifetime,
            }),
            Action::None
        );
        assert_eq!(state, State::Gtk);
    }
}

#[test]
fn a_normal_close_or_a_later_failure_allows_another_window() {
    for (success, lifetime) in [
        (true, Duration::ZERO),
        (false, STARTUP + Duration::from_nanos(1)),
    ] {
        let mut state = State::Running(());
        assert_eq!(
            state.transition(Event::Exited { success, lifetime }),
            Action::None
        );
        assert_eq!(state, State::Ready);
        assert_eq!(
            state.transition(Event::Open(Availability::Available)),
            Action::Spawn
        );
    }
}

#[test]
fn every_page_launches_without_arguments_and_with_the_engine_environment() {
    use std::ffi::OsStr;
    let engine = Path::new("/a path/koett");
    for (page, name) in [
        (Page::Today, "today"),
        (Page::Dictation, "dictation"),
        (Page::General, "general"),
        (Page::Words, "words"),
        (Page::Model, "model"),
    ] {
        let command = command(Path::new("/a path/koett-window"), engine, page);
        assert_eq!(command.get_args().count(), 0);
        let environment: std::collections::BTreeMap<_, _> = command.get_envs().collect();
        assert_eq!(
            environment[OsStr::new("KOETT_ENGINE")],
            Some(engine.as_os_str())
        );
        assert_eq!(
            environment[OsStr::new("KOETT_OPEN")],
            Some(OsStr::new(name))
        );
    }
}

#[test]
fn focus_uses_the_main_rune_app_id_and_ignores_other_windows() {
    assert_eq!(
        window_id(br#"[{"id":9,"app_id":"com.olledyberg.KoettPill"},{"id":42,"app_id":"com.olledyberg.KoettWindow"}]"#),
        Some(42)
    );
    for json in [
        b"invalid".as_slice(),
        b"{}",
        b"[]",
        br#"[{"id":1,"app_id":null}]"#,
    ] {
        assert_eq!(window_id(json), None);
    }
}

#[test]
fn subprocesses_verify_fallback_and_reaping_without_opening_windows() {
    use std::os::unix::fs::PermissionsExt;
    let directory = std::env::temp_dir().join(format!("koett-launch-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory).expect("test directory");
    let program = directory.join("window");
    let capture = directory.join("capture");
    let niri = directory.join("niri");
    let focus_log = directory.join("focus");
    std::fs::write(
        &niri,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$KOETT_TEST_NIRI_LOG\"\nif [ \"$2\" = --json ]; then printf '%s\\n' '[{\"id\":42,\"app_id\":\"com.olledyberg.KoettWindow\"}]'; fi\n",
    ).expect("fake compositor command");
    std::fs::set_permissions(&niri, std::fs::Permissions::from_mode(0o755))
        .expect("fake compositor permissions");
    for mode in [
        "missing",
        "forced",
        "spawn-failed",
        "crash",
        "close",
        "focus",
        "reopen",
    ] {
        if mode != "missing" {
            let code = if mode == "close" { 0 } else { 7 };
            let script = format!(
                "#!/bin/sh\nprintf '%s\\n' \"$#\" \"$KOETT_ENGINE\" \"$KOETT_OPEN\" > \"$KOETT_TEST_RUNE_CAPTURE\"\nexit {code}\n"
            );
            let script = if mode == "reopen" {
                r#"#!/bin/sh
[ "$KOETT_REOPEN" = 1 ] || exit 2
IFS= read -r line || exit 3
printf '%s' "$line" > "$KOETT_TEST_RUNE_CAPTURE"
"#
                .to_owned()
            } else if mode == "focus" {
                "#!/bin/sh\nexec /bin/sleep 60\n".to_owned()
            } else {
                script
            };
            std::fs::write(&program, script).expect("test process");
            let permissions = if mode == "spawn-failed" { 0o644 } else { 0o755 };
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(permissions))
                .expect("test permissions");
        }
        let mut probe = Command::new(std::env::current_exe().expect("test executable"));
        probe
            .args([
                "--exact",
                "linux::window::rune_window::tests::isolated_launch_probe",
                "--nocapture",
            ])
            .env("KOETT_WINDOW", &program)
            .env("KOETT_GTK_WINDOW", if mode == "forced" { "1" } else { "0" })
            .env("KOETT_TEST_RUNE_PROBE", mode)
            .env("KOETT_TEST_RUNE_CAPTURE", &capture)
            .env("KOETT_TEST_NIRI_LOG", &focus_log)
            .env("PATH", &directory)
            .env_remove("NIRI_SOCKET");
        if mode == "focus" {
            probe.env("NIRI_SOCKET", "fake-compositor");
        }
        let output = probe.output().expect("isolated test process");
        assert!(
            output.status.success(),
            "{mode}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        if mode == "reopen" {
            let line = std::fs::read_to_string(&capture).unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&line).unwrap(),
                serde_json::json!({"page":"model","token":"launch-token"})
            );
        }
        if matches!(mode, "crash" | "close") {
            let captured = std::fs::read_to_string(&capture).expect("captured launch environment");
            let engine = std::env::current_exe().expect("test executable");
            assert_eq!(captured, format!("0\n{}\nwords\n", engine.display()));
        }
    }
    std::fs::remove_file(program).expect("remove test program");
    std::fs::remove_file(capture).expect("remove captured environment");
    std::fs::remove_file(niri).expect("remove fake compositor");
    std::fs::remove_file(focus_log).expect("remove compositor log");
    std::fs::remove_dir(directory).expect("remove test directory");
}

#[test]
fn isolated_launch_probe() {
    use std::cell::Cell;
    use std::rc::Rc;
    let Ok(mode) = std::env::var("KOETT_TEST_RUNE_PROBE") else {
        return;
    };
    let count = Rc::new(Cell::new(0));
    let fallback = {
        let count = count.clone();
        move || count.set(count.get() + 1)
    };
    let latest = Rc::new(Cell::new(0));
    let opened = open(Page::Words, None, fallback);
    if matches!(mode.as_str(), "missing" | "forced" | "spawn-failed") {
        assert!(!opened);
        assert_eq!(count.get(), 0);
        return;
    }
    assert!(opened);
    let pid = WINDOW.with_borrow(|state| match state {
        State::Running(run) => run.child.id(),
        _ => panic!("the test child must be retained"),
    });
    if mode == "reopen" {
        assert!(open(Page::Model, Some("launch-token"), || panic!(
            "duplicate window"
        )));
    }
    if mode == "focus" {
        let latest_fallback = {
            let latest = latest.clone();
            move || latest.set(latest.get() + 1)
        };
        assert!(open(Page::Model, None, latest_fallback));
        let log = std::env::var_os("KOETT_TEST_NIRI_LOG").expect("compositor log");
        let started = Instant::now();
        loop {
            let said = std::fs::read_to_string(&log).unwrap_or_default();
            if said.lines().count() == 2 {
                assert_eq!(
                    said,
                    "msg --json windows\nmsg action focus-window --id 42\n"
                );
                break;
            }
            assert!(started.elapsed() < STARTUP, "focus command did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        WINDOW.with_borrow_mut(|state| match state {
            State::Running(run) => {
                assert_eq!(run.child.id(), pid, "focusing must not spawn a new window");
                assert_eq!(count.get(), 0);
                assert_eq!(latest.get(), 0);
                run.child.kill().expect("stop test process");
            }
            _ => panic!("the existing test process must still be running"),
        });
    }
    let started = Instant::now();
    while WINDOW.with_borrow(|state| matches!(state, State::Running(_))) {
        assert!(started.elapsed() < STARTUP, "test child did not exit");
        tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    let expected_original = usize::from(mode == "crash");
    let expected_latest = usize::from(mode == "focus");
    assert_eq!(count.get(), expected_original);
    assert_eq!(latest.get(), expected_latest);
    tick();
    assert_eq!(count.get(), expected_original);
    assert_eq!(latest.get(), expected_latest);
    let pid = i32::try_from(pid).expect("Linux child pid");
    // SAFETY: this queries only our already-exited test child, without blocking.
    assert_eq!(
        unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) },
        -1
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
    if !matches!(mode.as_str(), "close" | "reopen") {
        assert!(!open(Page::Today, None, || panic!(
            "fallback must run only once"
        )));
    } else {
        assert!(WINDOW.with_borrow(|state| matches!(state, State::Ready)));
    }
}
