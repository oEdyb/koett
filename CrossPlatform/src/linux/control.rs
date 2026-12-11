use super::TrayAction;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc::Sender;
pub(super) fn path() -> Result<std::path::PathBuf, String> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is unavailable")?;
    use std::os::unix::fs::MetadataExt;
    let directory = std::path::PathBuf::from(base);
    let metadata = std::fs::symlink_metadata(&directory).map_err(|e| e.to_string())?;
    let owner = std::fs::metadata("/proc/self")
        .map_err(|e| e.to_string())?
        .uid();
    if !metadata.is_dir() || metadata.uid() != owner || metadata.mode() & 0o077 != 0 {
        return Err("Control requires a private, owned XDG_RUNTIME_DIR".into());
    }
    let display = std::env::var("WAYLAND_DISPLAY")
        .or_else(|_| std::env::var("DISPLAY"))
        .map_err(|_| "Desktop session is unavailable")?;
    let session: String = display
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(32)
        .collect();
    if session.is_empty() {
        return Err("Desktop session identifier is invalid".into());
    }
    Ok(directory.join(format!("koett-{session}-control.sock")))
}
// Allow JSON escaping of the bounded 2 KiB token plus its small envelope.
pub(super) const MAX_REQUEST: usize = 8192;
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
enum ActivationRequest {
    Show { token: String },
    Settings { token: String },
}
fn valid_token(token: &str) -> bool {
    !token.is_empty() && token.len() <= 2048 && !token.chars().any(char::is_control)
}
fn encode(command: &str, token: Option<&str>) -> Result<Vec<u8>, String> {
    let request = match (command, token.filter(|token| valid_token(token))) {
        ("show", Some(token)) => Some(ActivationRequest::Show {
            token: token.into(),
        }),
        ("settings", Some(token)) => Some(ActivationRequest::Settings {
            token: token.into(),
        }),
        _ => None,
    };
    match request {
        Some(request) => serde_json::to_vec(&request).map_err(|e| e.to_string()),
        None => Ok(command.as_bytes().to_vec()),
    }
}
// Only explicit window requests carry activation authority. Bare requests
// remain best-effort: a Wayland compositor may refuse to focus an existing
// window without a fresh token from a launcher or user interaction.
pub fn send(command: &str) -> Result<(), String> {
    let mut stream = UnixStream::connect(path()?).map_err(|e| e.to_string())?;
    let token = if matches!(command, "show" | "settings") {
        startup_token()
    } else {
        None
    };
    let bytes = encode(command, token.as_deref())?;
    stream.write_all(&bytes).map_err(|e| e.to_string())
}
pub(super) fn startup_token() -> Option<String> {
    use gtk4::prelude::DisplayExt;
    if let Ok(token) = std::env::var("XDG_ACTIVATION_TOKEN") {
        return Some(token);
    }
    // GTK >=4.10 caches and unsets startup environment in a constructor,
    // before Rust main. Initialize GTK without creating a window, then read
    // the public display property. No window or activation is needed to retrieve it.
    // https://github.com/GNOME/gtk/blob/4.24.1/gdk/gdk.c
    gtk4::init().ok()?;
    gtk4::gdk::Display::default()?
        .startup_notification_id()
        .map(|id| id.to_string())
}
/// The Mac's `history` and `dictionary` commands. These are bare requests, so a
/// Wayland compositor may refuse to raise a window that is already open.
fn window_request(command: &[u8]) -> Option<&'static str> {
    match command {
        b"history" => Some("@show"),
        b"dictionary" => Some("@words"),
        _ => None,
    }
}

pub(super) fn read_request(stream: &mut UnixStream) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    Read::by_ref(stream)
        .take(MAX_REQUEST as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= MAX_REQUEST).then_some(bytes)
}

pub fn listen(sender: Sender<TrayAction>, ui: Sender<super::window::Update>) -> Result<(), String> {
    let path = path()?;
    // The lifetime lock is already held. Only remove our stale socket, never arbitrary files.
    if let Ok(metadata) = std::fs::symlink_metadata(&path) {
        use std::os::unix::fs::FileTypeExt;
        if !metadata.file_type().is_socket() {
            return Err("Control path is not a socket".into());
        }
        std::fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    let listener = UnixListener::bind(&path).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        for connection in listener.incoming() {
            let Ok(mut stream) = connection else {
                break;
            };
            // Filesystem mode and the private, per-user runtime directory authenticate peers.
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(200)));
            let Some(bytes) = read_request(&mut stream) else {
                continue;
            };
            if bytes == b"watch" {
                super::engine_watch::subscribe(stream);
                continue;
            }
            if let Some(args) = bytes.strip_prefix(super::engine_commands::ROUTE) {
                super::engine_commands::serve(&mut stream, args, &sender, &ui);
                continue;
            }
            if let Some(arguments) = bytes.strip_prefix(super::meeting_control::ROUTE) {
                super::meeting_control::serve(&mut stream, arguments, &sender);
                continue;
            }
            if let Ok(request) = serde_json::from_slice::<ActivationRequest>(&bytes) {
                let update = match request {
                    ActivationRequest::Show { token } if valid_token(&token) => {
                        super::window::Update::Show(token)
                    }
                    ActivationRequest::Settings { token } if valid_token(&token) => {
                        super::window::Update::Settings(token)
                    }
                    _ => continue,
                };
                if ui.send(update).is_err() {
                    break;
                }
                continue;
            }
            if bytes.as_slice() == b"status" {
                let (tx, rx) = std::sync::mpsc::channel();
                let _ = ui.send(super::window::Update::RecordingStatus(tx));
                let value = rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or_else(|_| serde_json::json!({"ok":false,"error":{"code":"ui_unavailable","message":"No response from Koett; retry"}}));
                let _ = stream.write_all(value.to_string().as_bytes());
                continue;
            }
            if let Ok(command) = std::str::from_utf8(&bytes)
                && let Some(value) = super::updates::control(command)
            {
                let _ = stream.write_all(value.to_string().as_bytes());
                continue;
            }
            if let Some(window) = window_request(&bytes) {
                let _ = ui.send(super::window::Update::Status(window.into()));
                let _ = stream.write_all(b"{\"ok\":true,\"status\":\"window_requested\"}");
                continue;
            }
            if matches!(
                bytes.as_slice(),
                b"drawing-status" | b"undo-drawing" | b"undo" | b"draw-lock"
            ) {
                let (tx, rx) = std::sync::mpsc::channel();
                let expires = std::time::Instant::now() + std::time::Duration::from_secs(2);
                let _ = ui.send(super::window::Update::DrawingCommand(
                    match bytes.as_slice() {
                        b"undo-drawing" | b"undo" => super::window::DrawingRequest::Undo,
                        b"draw-lock" => super::window::DrawingRequest::ToggleLock,
                        _ => super::window::DrawingRequest::Status,
                    },
                    tx,
                    expires,
                ));
                let value = rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap_or_else(|_| serde_json::json!({"ok":false,"error":{"code":"ui_unavailable","message":"No drawing response; inspect drawing-status before retrying"}}));
                let _ = stream.write_all(value.to_string().as_bytes());
                continue;
            }
            if bytes == b"permissions-status" {
                let _ = stream.write_all(super::permissions_view::status().to_string().as_bytes());
                continue;
            }
            if bytes == b"permissions" {
                let _ = ui.send(super::window::Update::Status("@permissions".into()));
                let _ = stream.write_all(b"{\"ok\":true}");
                continue;
            }
            if bytes == b"paste-last" {
                let value = super::recovery::request_paste(&sender);
                let _ = stream.write_all(value.to_string().as_bytes());
                continue;
            }
            if let Ok(command) = std::str::from_utf8(&bytes)
                && matches!(
                    command,
                    "copy-last"
                        | "copy-unsaved"
                        | "retry-unsaved"
                        | "recovery-status"
                        | "media-transcripts"
                        | "failed-transcripts"
                        | "failed-recordings"
                )
            {
                let value = match super::recovery::operation(command) {
                    Ok(value) => {
                        if command == "retry-unsaved" {
                            let _ = ui.send(super::window::Update::Status("@refresh".into()));
                            let _ = ui.send(super::window::Update::Status(
                                "@notice:Unsaved transcripts saved".into(),
                            ));
                        }
                        value
                    }
                    Err(error) => {
                        let _ = ui.send(super::window::Update::Status(format!("@error:{error}")));
                        serde_json::json!({"ok":false,"error":{"code":"recovery_operation_failed","message":error,"retryable":true}})
                    }
                };
                let _ = stream.write_all(value.to_string().as_bytes());
                continue;
            }
            if let Ok(command) = std::str::from_utf8(&bytes)
                && (command.starts_with("menu-") || command == "media-current")
            {
                let value = super::menu_preferences::request(&sender, command.into());
                let _ = stream.write_all(value.to_string().as_bytes());
                continue;
            }
            if bytes == b"paste-target-status" {
                let focused = super::output::focused_identity();
                let value = serde_json::json!({"ok":true,"available":focused.is_some(),"backend":if focused.is_none() {"unavailable"} else if std::env::var_os("NIRI_SOCKET").is_some() {"niri"} else if super::gnome_focus::desktop() {"gnome"} else {"kwin"},"app_id":focused.map(|(_, app)| app)});
                let _ = stream.write_all(value.to_string().as_bytes());
                continue;
            }
            if bytes == b"shortcuts-status" {
                let value = super::SHORTCUT_STATUS
                    .read()
                    .map(|v| v.clone())
                    .unwrap_or(serde_json::Value::Null);
                let _ = stream.write_all(value.to_string().as_bytes());
                continue;
            }
            if bytes == b"shortcuts-edit" {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())
                    .and_then(|runtime| runtime.block_on(super::configure_shortcut()));
                let value = match result {
                    Ok(()) => serde_json::json!({"ok":true,"status":"editing_requested"}),
                    Err(error) => {
                        serde_json::json!({"ok":false,"error":{"code":"shortcut_edit_unavailable","message":error,"fix":"Open Settings > Shortcuts, or configure shortcuts in desktop settings."}})
                    }
                };
                let _ = stream.write_all(value.to_string().as_bytes());
                continue;
            }
            if bytes == b"quit" {
                let result = if super::quit_busy() {
                    Err("Finish recording or processing before quitting".into())
                } else {
                    crate::history::recovery::retry()
                };
                let _ = sender.send(TrayAction::Quit);
                let value = match result {
                    Ok(()) => {
                        serde_json::json!({"ok":true,"status":"quit_requested","processing_guard":"controller checks before exit"})
                    }
                    Err(error) => {
                        serde_json::json!({"ok":false,"error":{"code":"unsaved_transcripts","message":error,"retryable":true}})
                    }
                };
                let _ = stream.write_all(value.to_string().as_bytes());
                continue;
            }
            if bytes == b"media-status" || bytes == b"media-copy" {
                let (tx, rx) = std::sync::mpsc::channel();
                let _ = ui.send(super::window::Update::MediaCommand(
                    bytes == b"media-copy",
                    tx,
                ));
                let value = rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or_else(|_| serde_json::json!({"ok":false,"error":{"code":"ui_unavailable","message":"Retry when Koett is ready"}}));
                let _ = stream.write_all(value.to_string().as_bytes());
                continue;
            }
            #[cfg(feature = "ask")]
            if bytes == b"ask-status" {
                let _ = stream.write_all(crate::assistant::status().to_string().as_bytes());
                continue;
            }
            // Debug builds only: lets the private lab show sketch bands before
            // the draw mode exists. Release builds ignore this command.
            #[cfg(debug_assertions)]
            if let Some(event) = std::str::from_utf8(&bytes)
                .ok()
                .and_then(|value| value.trim().strip_prefix("sketch-debug "))
                .and_then(debug_sketch)
            {
                crate::sketch::publish(event);
                continue;
            }
            let Some(action) = tray_action(std::str::from_utf8(&bytes).unwrap_or("")) else {
                continue;
            };
            if sender.send(action).is_err() {
                break;
            }
        }
    });
    Ok(())
}

/// The fire-and-forget commands the socket acts on. The command line checks the same
/// table, so a command the app would ignore fails loudly instead of exiting 0.
pub(super) fn tray_action(command: &str) -> Option<TrayAction> {
    Some(match command.trim() {
        value if value.starts_with("media ") => {
            let source = &value[6..];
            crate::media_transcription::validate_source(source).ok()?;
            TrayAction::Media(source.into())
        }
        #[cfg(feature = "ask")]
        "ask" => TrayAction::Ask,
        #[cfg(feature = "ask")]
        "ask-start" => TrayAction::AskStart,
        #[cfg(feature = "ask")]
        "ask-stop" => TrayAction::AskStop,
        #[cfg(feature = "ask")]
        "ask-cancel" => TrayAction::CancelAsk,
        "cancel-media" => TrayAction::CancelMedia,
        "media-current" => TrayAction::OpenMedia,
        "start" => TrayAction::Start,
        "stop" => TrayAction::Stop,
        "toggle" => TrayAction::Toggle,
        "cancel" => TrayAction::Cancel,
        "show" => TrayAction::OpenTranscripts,
        "settings" => TrayAction::OpenSettings,
        "quit" => TrayAction::Quit,
        _ => return None,
    })
}

/// `INDEX START_MS END_MS|now live|done`
#[cfg(debug_assertions)]
fn debug_sketch(value: &str) -> Option<crate::sketch::SketchEvent> {
    let parts: Vec<_> = value.split_whitespace().collect();
    let [index, start, end, state] = parts.as_slice() else {
        return None;
    };
    let end = if *end == "now" {
        crate::sketch::elapsed_ms()?
    } else {
        end.parse().ok()?
    };
    Some(crate::sketch::SketchEvent {
        index: index.parse().ok()?,
        start_ms: start.parse().ok()?,
        end_ms: end,
        live: match *state {
            "live" => true,
            "done" => false,
            _ => return None,
        },
    })
}

#[cfg(feature = "ask")]
pub fn ask_status() -> Result<String, String> {
    let mut stream = UnixStream::connect(path()?).map_err(|_| "Koett is not running")?;
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .map_err(|_| "Cannot set Ask status deadline")?;
    stream
        .write_all(b"ask-status")
        .map_err(|_| "Cannot request Ask status")?;
    stream
        .shutdown(std::net::Shutdown::Write)
        .map_err(|_| "Cannot finish Ask status request")?;
    let mut value = String::new();
    stream
        .take(8192)
        .read_to_string(&mut value)
        .map_err(|_| "Cannot read Ask status")?;
    Ok(value)
}

pub fn request(command: &str) -> Result<String, String> {
    let mut stream = UnixStream::connect(path()?).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(command.as_bytes())
        .map_err(|e| e.to_string())?;
    stream
        .shutdown(std::net::Shutdown::Write)
        .map_err(|e| e.to_string())?;
    let mut response = String::new();
    stream
        .take(65536)
        .read_to_string(&mut response)
        .map_err(|e| e.to_string())?;
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_and_the_socket_share_one_command_table() {
        for known in [
            "start", "stop", "toggle", "cancel", "show", "settings", "quit",
        ] {
            assert!(super::tray_action(known).is_some(), "{known}");
        }
        for removed in ["pause", "resume", "", "media not-a-source"] {
            assert!(super::tray_action(removed).is_none(), "{removed}");
        }
    }

    #[test]
    fn history_and_dictionary_open_their_windows_and_nothing_else_does() {
        assert_eq!(window_request(b"history"), Some("@show"));
        assert_eq!(window_request(b"dictionary"), Some("@words"));
        assert_eq!(window_request(b"undo"), None);
        assert_eq!(window_request(b"history "), None);
    }

    #[test]
    fn recording_commands_keep_legacy_wire_bytes_with_activation_environment() {
        for command in ["start", "stop", "toggle", "quit"] {
            assert_eq!(
                encode(command, Some("fresh-token")).unwrap(),
                command.as_bytes()
            );
        }
        for command in ["show", "settings"] {
            assert_eq!(encode(command, None).unwrap(), command.as_bytes());
        }
    }

    #[test]
    fn activation_is_forwarded_only_for_window_requests_and_validated() {
        let token = "a-long-compositor-activation-token".repeat(8);
        for command in ["show", "settings"] {
            let bytes = encode(command, Some(&token)).unwrap();
            let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(value["command"], command);
            assert_eq!(value["token"], token);
            for invalid in ["", "bad\0token", "bad\ntoken", &"x".repeat(2049)] {
                assert_eq!(encode(command, Some(invalid)).unwrap(), command.as_bytes());
            }
        }
        assert!(
            serde_json::from_slice::<ActivationRequest>(br#"{"command":"start","token":"token"}"#)
                .is_err()
        );
    }

    #[test]
    fn socket_reads_complete_fragmented_tokens_and_bounds_input() {
        let payload = encode("settings", Some(&"token".repeat(50))).unwrap();
        let (mut reader, mut writer) = UnixStream::pair().unwrap();
        let expected = payload.clone();
        let write = std::thread::spawn(move || {
            for fragment in payload.chunks(7) {
                writer.write_all(fragment).unwrap();
            }
        });
        assert_eq!(read_request(&mut reader).unwrap(), expected);
        write.join().unwrap();
        let (mut reader, mut writer) = UnixStream::pair().unwrap();
        writer.write_all(&vec![b'x'; MAX_REQUEST + 1]).unwrap();
        drop(writer);
        assert!(read_request(&mut reader).is_none());
    }
}
