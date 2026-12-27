//! Koett's settings files. Unknown keys always survive a save.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

/// Settings the app and this window share.
pub const SETTINGS: &str = "settings.json";
/// What only this window cares about.
pub const WINDOW: &str = "window.json";

fn path(name: &str) -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(config.join("koett").join(name))
}

pub fn load(name: &str) -> Result<Map<String, Value>, String> {
    let path = path(name).ok_or("no home folder")?;
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("cannot read {name}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(format!("cannot read {name}: {e}")),
    }
}

/// Reads the file, lets `change` edit it, and replaces it in one step.
pub fn edit(
    name: &str,
    change: impl FnOnce(&mut Map<String, Value>),
) -> Result<Map<String, Value>, String> {
    let path = path(name).ok_or("no home folder")?;
    let mut all = load(name)?;
    change(&mut all);
    replace(&path, &all).map_err(|e| format!("cannot save {name}: {e}"))?;
    Ok(all)
}

fn replace(path: &Path, all: &Map<String, Value>) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let draft = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create(&draft)?;
    if let Ok(old) = fs::metadata(path) {
        file.set_permissions(old.permissions())?;
    }
    file.write_all(&serde_json::to_vec_pretty(all)?)?;
    file.sync_all()?;
    fs::rename(&draft, path)
}
