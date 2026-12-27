use super::TrayAction;
use crate::{history::recovery, paths};
use gtk4::{self as gtk, prelude::*};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;

/// All Paste actions use controller delivery; `operation` only copies.
pub fn presses_paste(command: &str) -> bool {
    command == "paste-last"
}

pub fn last_text() -> Result<String, String> {
    recovery::last().ok_or_else(|| "Last Transcript is unavailable".to_string())
}

#[cfg(test)]
#[test]
fn paste_last_presses_paste_and_copy_last_does_not() {
    assert!(presses_paste("paste-last"));
    assert!(!presses_paste("copy-last"));
}

fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
}

pub fn copy_text(text: &str) -> Result<(), String> {
    let (program, args): (&str, &[&str]) = if wayland() {
        ("wl-copy", &["--type", "text/plain;charset=utf-8"])
    } else {
        ("xclip", &["-selection", "clipboard"])
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    child
        .stdin
        .take()
        .ok_or("Clipboard input unavailable")?
        .write_all(text.as_bytes())
        .map_err(|e| e.to_string())?;
    if !child.wait().map_err(|e| e.to_string())?.success() {
        return Err("Clipboard write failed".into());
    }
    Ok(())
}

/// The clipboard's text, or None if it can't be read within two seconds. An owner that
/// never answers would otherwise hold the result back.
fn clipboard_text() -> Option<String> {
    if wayland() {
        read_clipboard(
            "wl-paste",
            &["--no-newline", "--type", "text/plain;charset=utf-8"],
        )
    } else {
        read_clipboard(
            "xclip",
            &["-selection", "clipboard", "-o", "-t", "UTF8_STRING"],
        )
    }
}

/// The types the clipboard's current owner offers.
fn clipboard_types() -> Option<String> {
    if wayland() {
        read_clipboard("wl-paste", &["--list-types"])
    } else {
        read_clipboard("xclip", &["-selection", "clipboard", "-o", "-t", "TARGETS"])
    }
}

fn read_clipboard(program: &str, args: &[&str]) -> Option<String> {
    String::from_utf8(super::clipboard_owner::read_command(program, args)?).ok()
}

/// Whether `text` is on the clipboard, copying it if it isn't. Checked by reading it
/// back, so a copy that silently went nowhere doesn't count.
pub fn ensure_copied(text: &str) -> bool {
    let holds = || clipboard_text().is_some_and(|held| held.trim_end() == text.trim_end());
    holds() || (copy_text(text).is_ok() && holds())
}

/// Whether a drawing result that didn't paste is on the clipboard: the image and its
/// exact text, read back from whoever owns the clipboard now. Never copies anything,
/// since a text-only copy would replace the image.
pub fn bundle_on_clipboard(text: &str) -> bool {
    clipboard_types().is_some_and(|types| types.lines().any(|t| t.trim() == "image/png"))
        && clipboard_text().is_some_and(|held| held.trim_end() == text.trim_end())
}

pub fn operation(command: &str) -> Result<serde_json::Value, String> {
    match command {
        "recovery-status" => {
            return Ok(
                serde_json::json!({"ok":true,"unsaved_count":recovery::pending_count(),"last_available":recovery::last().is_some(),"last_source":recovery::last_source()}),
            );
        }
        "retry-unsaved" => recovery::retry()?,
        "copy-last" | "copy-unsaved" => {
            let text = if command == "copy-unsaved" {
                recovery::unsaved()?
            } else {
                recovery::last().ok_or("Last Transcript is unavailable")?
            };
            copy_text(&text)?;
        }
        "media-transcripts" | "failed-transcripts" | "failed-recordings" => {
            let path = match command {
                "media-transcripts" => paths::media_transcripts_directory()?,
                "failed-transcripts" => paths::failed_transcripts_directory()?,
                _ => paths::failed_recordings_directory()?,
            };
            std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
            use gtk4::gio::prelude::FileExt as _;
            let uri = gtk4::gio::File::for_path(path).uri();
            gtk4::gio::AppInfo::launch_default_for_uri(&uri, None::<&gtk4::gio::AppLaunchContext>)
                .map_err(|error| format!("Cannot open transcript folder: {error}"))?;
        }
        _ => return Err("Unknown recovery operation".into()),
    }
    Ok(serde_json::json!({"ok":true,"unsaved_count":recovery::pending_count()}))
}

/// A queued click or CLI request keeps even a missing target. Only CLI callers
/// wait for a receipt and have a dispatch deadline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PasteRequest {
    Pill(Option<u32>),
    Cli {
        target: Option<u32>,
        expires: std::time::Instant,
        reply: super::menu_preferences::Reply,
    },
}
impl PasteRequest {
    pub fn target(&self) -> Option<u32> {
        match self {
            Self::Pill(target) | Self::Cli { target, .. } => *target,
        }
    }
    pub fn expired(&self) -> bool {
        matches!(self, Self::Cli { expires, .. } if std::time::Instant::now() >= *expires)
    }
    pub fn finish(self, result: Result<(), String>) {
        let Self::Cli { reply, .. } = self else {
            return;
        };
        let value = match result {
            Ok(()) => {
                serde_json::json!({"ok":true,"status":"paste_posted","receipt":"key_posted_only"})
            }
            Err(message) => paste_error(&message),
        };
        let _ = reply.0.send(value);
    }
}
fn paste_error(message: &str) -> serde_json::Value {
    serde_json::json!({"ok":false,"error":{"code":"recovery_operation_failed","message":message,"retryable":true}})
}
pub(super) fn request_paste(
    sender: &std::sync::mpsc::Sender<super::TrayAction>,
) -> serde_json::Value {
    let target = capture_target();
    let (tx, rx) = std::sync::mpsc::channel();
    let request = PasteRequest::Cli {
        target,
        expires: std::time::Instant::now() + std::time::Duration::from_secs(3),
        reply: super::menu_preferences::Reply(std::sync::Arc::new(tx)),
    };
    if sender
        .send(super::TrayAction::RecoveryPaste(request))
        .is_err()
    {
        return paste_error("Koett is stopping");
    }
    rx.recv_timeout(std::time::Duration::from_secs(9))
        .unwrap_or_else(|_| paste_error("No paste response; inspect the target before retrying"))
}
pub(super) fn pill_paste(capture: impl FnOnce() -> Option<u32>) -> TrayAction {
    TrayAction::RecoveryPaste(PasteRequest::Pill(capture()))
}

pub(super) fn capture_target() -> Option<u32> {
    if wayland() {
        return super::output::capture_target();
    }
    if super::output::WINDOW_ACTIVE.load(std::sync::atomic::Ordering::Acquire) {
        return None;
    }
    use x11rb::protocol::xproto::ConnectionExt;
    let (connection, _) = x11rb::connect(None).ok()?;
    let focus = connection.get_input_focus().ok()?.reply().ok()?.focus;
    x11_window(focus)
}

/// X11 reports no focus as 0 (None) or 1 (PointerRoot); neither is a window.
pub(super) fn x11_window(focus: u32) -> Option<u32> {
    (focus > 1).then_some(focus)
}

pub fn ask_before_quitting(window: &gtk::ApplicationWindow, actions: &Sender<TrayAction>) {
    let dialog = gtk::MessageDialog::builder().transient_for(window).modal(true).text("Unsaved transcripts remain in memory").secondary_text("Saving failed. Retry Save or Copy Unsaved before quitting. Quit Anyway discards these records.").build();
    dialog.add_button("Keep open", gtk::ResponseType::Cancel);
    dialog.add_button("Copy Unsaved", gtk::ResponseType::Other(1));
    dialog.add_button("Retry Save", gtk::ResponseType::Other(2));
    dialog.add_button("Quit Anyway", gtk::ResponseType::Other(3));
    dialog.connect_response({
        let actions = actions.clone();
        move |dialog, response| {
            let action = match response {
                gtk::ResponseType::Other(1) => Some(TrayAction::Recovery("copy-unsaved".into())),
                gtk::ResponseType::Other(2) => Some(TrayAction::Recovery("retry-unsaved".into())),
                gtk::ResponseType::Other(3) => Some(TrayAction::QuitAnyway),
                _ => None,
            };
            if let Some(action) = action {
                let _ = actions.send(action);
            }
            dialog.close();
        }
    });
    dialog.present();
}

#[cfg(test)]
mod paste_tests {
    use super::*;
    #[test]
    fn queued_paste_retains_target_and_claims_only_key_posting() {
        let (tx, rx) = std::sync::mpsc::channel();
        let request = PasteRequest::Cli {
            target: Some(42),
            expires: std::time::Instant::now() + std::time::Duration::from_secs(3),
            reply: super::super::menu_preferences::Reply(std::sync::Arc::new(tx)),
        };
        assert!(!request.expired());
        assert_eq!(request.target(), Some(42));
        request.finish(Ok(()));
        let value = rx.recv().unwrap();
        assert_eq!(value["status"], "paste_posted");
        assert_eq!(value["receipt"], "key_posted_only");
    }
    #[test]
    fn expired_and_failed_pastes_return_actionable_errors() {
        let (tx, rx) = std::sync::mpsc::channel();
        let request = PasteRequest::Cli {
            target: None,
            expires: std::time::Instant::now(),
            reply: super::super::menu_preferences::Reply(std::sync::Arc::new(tx)),
        };
        assert!(request.expired());
        request.finish(Err("Copied · paste into your target application".into()));
        let value = rx.recv().unwrap();
        assert_eq!(value["ok"], false);
        assert_eq!(
            value["error"]["message"],
            "Copied · paste into your target application"
        );
    }
}
