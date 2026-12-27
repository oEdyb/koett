//! Only terminals that decline the PNG get a local attachment path.
use std::{
    fs::{self, DirBuilder, OpenOptions, Permissions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const MAX_BYTES: u64 = 100_000_000;

pub(super) fn is_terminal_app_id(app: &str) -> bool {
    let lower = app.to_ascii_lowercase();
    let app = lower.strip_suffix(".desktop").unwrap_or(&lower);
    matches!(
        app,
        "alacritty"
            | "kitty"
            | "wezterm"
            | "ghostty"
            | "foot"
            | "gnome-terminal"
            | "org.gnome.terminal"
            | "org.gnome.console"
            | "kgx"
            | "konsole"
            | "xfce4-terminal"
            | "tilix"
            | "terminator"
            | "xterm"
            | "urxvt"
            | "rxvt"
            | "rio"
            | "warp"
            | "tabby"
            | "hyper"
            | "sakura"
            | "lxterminal"
            | "mate-terminal"
            | "qterminal"
            | "yakuake"
            | "guake"
            | "ptyxis"
            | "blackbox"
            | "contour"
            | "st"
            | "st-256color"
            | "com.mitchellh.ghostty"
            | "org.wezfurlong.wezterm"
            | "org.kde.konsole"
            | "org.kde.yakuake"
            | "org.gnome.ptyxis"
            | "com.gexperts.tilix"
            | "org.contourterminal.contour"
            | "com.raggesilver.blackbox"
            | "com.system76.cosmicterm"
            | "dev.warp.warp"
            | "com.rioterm.rio"
    )
}

pub(super) fn attach_if_unread(
    posted: bool,
    read_started: bool,
    target: impl FnOnce() -> Option<String>,
    save: impl FnOnce() -> io::Result<PathBuf>,
    text: &str,
) -> Option<(PathBuf, String)> {
    if !posted || read_started || !is_terminal_app_id(&target()?) {
        return None;
    }
    match save() {
        Ok(path) => {
            let attached = format!("[Attached sketch: {}]\n\n{text}", path.display());
            Some((path, attached))
        }
        Err(error) => {
            eprintln!("Koett: could not save terminal attachment: {error}");
            None
        }
    }
}

pub(super) fn save_png_for_terminal(png: &[u8]) -> io::Result<PathBuf> {
    let dirs = directories::BaseDirs::new().ok_or_else(|| io::Error::other("No data directory"))?;
    save_in(
        &dirs.data_dir().join("koett/sketch-pastes"),
        png,
        SystemTime::now(),
    )
}

fn save_in(dir: &Path, png: &[u8], now: SystemTime) -> io::Result<PathBuf> {
    if png.len() as u64 > MAX_BYTES {
        return Err(io::Error::other(
            "Sketch exceeds the attachment cache limit",
        ));
    }
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    if !dir.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("Invalid sketch directory"));
    }
    fs::set_permissions(dir, Permissions::from_mode(0o700))?;
    let timestamp = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let path = dir.join(format!("{timestamp}-{}.png", uuid::Uuid::new_v4()));
    if path.to_str().is_none_or(|name| name.contains(['\n', '\r'])) {
        return Err(io::Error::other("Invalid attachment path"));
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    if let Err(error) = file
        .write_all(png)
        .and_then(|_| prune(dir, &path, now, MAX_BYTES - png.len() as u64))
    {
        let _ = fs::remove_file(&path);
        return Err(error);
    }
    Ok(path)
}

fn prune(dir: &Path, keep: &Path, now: SystemTime, budget: u64) -> io::Result<()> {
    let mut entries = Vec::new();
    let mut total = 0u64;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path == keep
            || path.extension().is_none_or(|ext| ext != "png")
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        let meta = entry.metadata()?;
        let modified = meta.modified()?;
        total = total.saturating_add(meta.len());
        entries.push((modified, path, meta.len()));
    }
    entries.sort_unstable();
    for (modified, path, size) in entries {
        if total <= budget && now.duration_since(modified).unwrap_or_default() <= MAX_AGE {
            break;
        }
        fs::remove_file(path)?;
        total -= size;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_terminal_ids_match() {
        for app in [
            "KITTY",
            "org.GNOME.Terminal",
            "com.mitchellh.ghostty",
            "org.kde.konsole.desktop",
            "st",
            "st-256color",
            "org.wezfurlong.wezterm",
            "foot",
        ] {
            assert!(is_terminal_app_id(app), "{app}");
        }
        for app in [
            "",
            "org.example.Editor",
            "org.mozilla.firefox",
            "kitty-editor",
            "ghostty.preview",
            "Postman",
            "org.example.st",
        ] {
            assert!(!is_terminal_app_id(app), "{app}");
        }
    }

    #[test]
    fn refusing_the_image_chord_never_saves_a_terminal_attachment() {
        let posted = false;
        let read_started = false;
        assert_eq!(
            attach_if_unread(
                posted,
                read_started,
                || Some("kitty".into()),
                || panic!("refused before posting"),
                "words",
            ),
            None
        );
    }

    #[test]
    fn only_a_saved_unread_terminal_drawing_changes_the_paste() {
        let kitty = || Some("kitty".to_owned());
        let never = || panic!("must not save a file");
        assert_eq!(attach_if_unread(true, true, kitty, never, "words"), None);
        assert_eq!(
            attach_if_unread(true, false, || Some("editor".into()), never, "words"),
            None
        );
        assert_eq!(attach_if_unread(true, false, || None, never, "words"), None);
        assert_eq!(
            attach_if_unread(
                true,
                false,
                kitty,
                || Err(io::Error::other("disk full")),
                "words"
            ),
            None
        );
        let (path, text) = attach_if_unread(
            true,
            false,
            kitty,
            || Ok("/private/sketch.png".into()),
            "words",
        )
        .unwrap();
        assert_eq!(path, Path::new("/private/sketch.png"));
        assert_eq!(text, "[Attached sketch: /private/sketch.png]\n\nwords");
    }

    #[test]
    fn terminal_attachment_only_lands_and_survives_with_its_text() {
        use super::super::{Pasted, combine_with_fallback};

        let dir = std::env::temp_dir().join(format!("koett-sketch-{}", uuid::Uuid::new_v4()));
        for delivered in [Err("focus changed".to_owned()), Ok(())] {
            let (path, _) = attach_if_unread(
                true,
                false,
                || Some("kitty".into()),
                || save_in(&dir, b"sketch", SystemTime::now()),
                "words",
            )
            .unwrap();
            assert!(path.is_file());
            let pasted = combine_with_fallback(
                Err("unread drawing".into()),
                delivered.clone(),
                Some(path.clone()),
            );
            assert_eq!(path.exists(), delivered.is_ok());
            assert_eq!(pasted, delivered.map(|()| Pasted::All));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn private_unique_attachments_expire_and_oldest_goes_first_under_pressure() {
        let dir = std::env::temp_dir().join(format!("koett-sketch-{}", uuid::Uuid::new_v4()));
        let now = SystemTime::now();
        let old = save_in(&dir, b"old", now).unwrap();
        let recent = save_in(&dir, b"recent", now).unwrap();
        assert_ne!(old, recent);
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(old.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read(&recent).unwrap(), b"recent");
        let name = recent.file_stem().unwrap().to_str().unwrap();
        let (timestamp, id) = name.split_once('-').unwrap();
        assert_eq!(
            timestamp.parse::<u128>().unwrap(),
            now.duration_since(UNIX_EPOCH).unwrap().as_millis()
        );
        uuid::Uuid::parse_str(id).unwrap();
        let age = |path: &Path, duration| {
            fs::File::open(path)
                .unwrap()
                .set_modified(now - duration)
                .unwrap();
        };
        age(&old, MAX_AGE + Duration::from_secs(1));
        age(&recent, Duration::from_secs(60));
        let newest = save_in(&dir, b"new", now).unwrap();
        assert!(!old.exists());
        assert!(recent.exists());
        let keep = save_in(&dir, b"keep", now).unwrap();
        prune(&dir, &keep, now, 3).unwrap();
        assert!(!recent.exists());
        assert!(newest.exists() && keep.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
