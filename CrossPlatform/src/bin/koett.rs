#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
fn main() {
    if koett_engine::audio::windows_capture::helper_requested() {
        std::process::exit(match koett_engine::audio::windows_capture::helper() {
            Ok(()) => 0,
            Err(_) => 1,
        });
    }
    if koett_engine::windows::clipboard_restore::helper_requested() {
        std::process::exit(match koett_engine::windows::clipboard_restore::helper() {
            Ok(()) => 0,
            Err(_) => 1,
        });
    }
    if std::env::args()
        .nth(1)
        .is_some_and(|s| s == "ask" || s.starts_with("ask-"))
    {
        eprintln!("Ask is not available in this build");
        std::process::exit(1);
    }
    if let Err(error) = koett_engine::windows::run() {
        koett_engine::windows::show_fatal_error(&error);
    }
}

#[cfg(target_os = "linux")]
fn main() {
    if let Err(error) = koett_engine::linux::run() {
        if std::env::args().nth(1).is_some_and(|s| {
            s.starts_with("menu-")
                || s.starts_with("permissions")
                || s.starts_with("ask")
                || matches!(
                    s.as_str(),
                    "copy-last"
                        | "paste-last"
                        | "copy-unsaved"
                        | "retry-unsaved"
                        | "recovery-status"
                        | "media-transcripts"
                        | "failed-transcripts"
                        | "failed-recordings"
                        | "quit"
                        | "media"
                        | "transcribe-url"
                        | "transcribe-file"
                )
        }) {
            println!(
                "{}",
                serde_json::json!({"ok": false, "error": {"code": if std::env::args().nth(1).is_some_and(|s| s.starts_with("ask")) { "ask_operation_failed" } else if std::env::args().nth(1).is_some_and(|s| s.starts_with("menu-")) { "menu_operation_failed" } else { "recovery_operation_failed" }, "message": error, "retryable": true}})
            );
            std::process::exit(1);
        }
        koett_engine::linux::show_fatal_error(&error);
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn main() {
    eprintln!("The Koett desktop shell supports Windows and Linux.");
}
