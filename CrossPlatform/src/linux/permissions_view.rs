use gtk4::{self as gtk, prelude::*};
use std::time::Duration;

static CAPTURE_CHECK: std::sync::RwLock<&str> = std::sync::RwLock::new("not_checked");

pub fn status() -> serde_json::Value {
    let keyboard = match super::sketch::keys::Keyboards::open() {
        Ok(keys) if keys.unreadable() == 0 => "available",
        Ok(_) => "partial",
        Err(super::sketch::keys::Access::Denied) => "permission_required",
        Err(_) => "no_keyboard",
    };
    let shortcuts = super::SHORTCUT_STATUS
        .read()
        .map(|value| value.clone())
        .unwrap_or_default();
    let onboarding = match pending() {
        Ok(true) => "pending",
        Ok(false) => "seen",
        Err(_) => "unavailable",
    };
    serde_json::json!({"ok":true,"onboarding":onboarding,"keyboard":keyboard,"shortcuts":shortcuts,"microphone":"check_in_audio_preview","screen":"explicit_capture_check_required","last_capture_check":CAPTURE_CHECK.read().map(|v| *v).unwrap_or("unknown")})
}

fn marker() -> Result<std::path::PathBuf, String> {
    Ok(crate::paths::settings_file()?.with_file_name("permissions-seen"))
}

fn pending_at(path: &std::path::Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(false),
        Ok(_) => Err("Setup status is not a regular file".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error.to_string()),
    }
}

pub fn pending() -> Result<bool, String> {
    pending_at(&marker()?)
}

fn remember_at(path: &std::path::Path) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let parent = path
        .parent()
        .ok_or("Permissions status directory unavailable")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            pending_at(path).map(|_| ())
        }
        Err(error) => Err(error.to_string()),
    }
}

/// The first-run setup is finished; never show it again.
pub fn remember() -> Result<(), String> {
    remember_at(&marker()?)
}

pub fn check_capture(button: &gtk::Button, result: &gtk::Label) {
    if super::QUIT_BUSY.load(std::sync::atomic::Ordering::Acquire) {
        result.set_text("Finish recording first");
        return;
    }
    let Some(target) = whole_desktop(button) else {
        result.set_text("No display available");
        return;
    };
    let (send, receive) = std::sync::mpsc::channel();
    button.set_sensitive(false);
    result.set_text("Checking…");
    std::thread::spawn(move || {
        let _ = send.send(super::sketch::capture::capture(&target).map(|_| ()));
    });
    let (button, label) = (button.downgrade(), result.downgrade());
    gtk::glib::timeout_add_local(Duration::from_millis(50), move || {
        let (Some(button), Some(label)) = (button.upgrade(), label.upgrade()) else {
            return gtk::glib::ControlFlow::Break;
        };
        let outcome = match receive.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => return gtk::glib::ControlFlow::Continue,
            Ok(outcome) => outcome,
            Err(error) => Err(error.to_string()),
        };
        if let Ok(mut state) = CAPTURE_CHECK.write() {
            *state = if outcome.is_ok() {
                "available"
            } else {
                "failed"
            };
        }
        button.set_sensitive(true);
        label.set_text(&match outcome {
            Ok(()) => "Works".to_string(),
            Err(error) => error,
        });
        gtk::glib::ControlFlow::Break
    });
}

fn whole_desktop(widget: &gtk::Button) -> Option<super::sketch::capture::Target> {
    let monitors: Vec<_> = WidgetExt::display(widget)
        .monitors()
        .iter::<gtk::gdk::Monitor>()
        .filter_map(Result::ok)
        .collect();
    let first = monitors.first()?;
    let rect = first.geometry();
    let all = monitors
        .iter()
        .fold(rect, |all, monitor| all.union(&monitor.geometry()));
    Some(super::sketch::capture::Target {
        connector: first.connector().map(|name| name.to_string()),
        monitor: (rect.x(), rect.y(), rect.width(), rect.height()),
        desktop: (all.x(), all.y(), all.width(), all.height()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn viewing_is_remembered_without_changing_settings_or_claiming_grants() {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("permissions-onboarding-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let marker = directory.join("permissions-seen");
        let settings = directory.join("settings.json");
        std::fs::write(&settings, b"existing preferences").unwrap();
        assert!(pending_at(&marker).unwrap());
        remember_at(&marker).unwrap();
        assert!(!pending_at(&marker).unwrap());
        assert_eq!(
            std::fs::metadata(&marker).unwrap().permissions().mode() & 0o777,
            0o600
        );
        remember_at(&marker).unwrap();
        assert_eq!(std::fs::read(&settings).unwrap(), b"existing preferences");
        // A file where a directory is expected must stay a visible failure.
        let blocked = settings.join("permissions-seen");
        assert!(pending_at(&blocked).is_err());
        assert!(remember_at(&blocked).is_err());
        std::fs::remove_file(&marker).unwrap();
        std::fs::create_dir(&marker).unwrap();
        assert!(pending_at(&marker).is_err());
        assert!(remember_at(&marker).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
