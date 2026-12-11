use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::dictionary::DictionaryEntry;
use crate::replacements::{Replacement, Snippet, SnippetExpansion};

use super::{EDIT_LOCK, Settings, app_modes::AppModeRule};

const SHARED_FILE: &str = "koett-shared.json";
const MAX_SHARED_BYTES: u64 = 4 * 1024 * 1024;

/// One edit at a time, in this process and in the `koett` commands beside it.
pub(super) struct EditGuard {
    _file: Option<File>,
    _process: MutexGuard<'static, ()>,
}

pub(super) fn lock(settings: &Path) -> Result<EditGuard, String> {
    let process = EDIT_LOCK.lock().map_err(|error| error.to_string())?;
    // A folder that cannot hold a lock still gets the process lock.
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(settings.with_extension("lock"))
        .ok()
        .filter(|file| file.lock().is_ok());
    Ok(EditGuard {
        _file: file,
        _process: process,
    })
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct SharedSettings {
    dictionary: Vec<DictionaryEntry>,
    #[serde(default)]
    replacements: Vec<Replacement>,
    #[serde(default)]
    snippets: Vec<Snippet>,
    app_modes: Vec<AppModeRule>,
}

fn is_inline_snippet(snippet: &Snippet) -> bool {
    matches!(snippet.expansion, SnippetExpansion::Text { .. })
}

impl From<&Settings> for SharedSettings {
    fn from(settings: &Settings) -> Self {
        Self {
            dictionary: settings.dictionary.clone(),
            replacements: settings.replacements.clone(),
            snippets: settings
                .snippets
                .iter()
                .filter(|snippet| is_inline_snippet(snippet))
                .cloned()
                .collect(),
            app_modes: settings.app_modes.clone(),
        }
    }
}

impl SharedSettings {
    fn read(path: &Path) -> Result<Option<Self>, String> {
        let read = || -> io::Result<Option<Self>> {
            let metadata = match fs::metadata(path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error),
            };
            if !metadata.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "expected a file",
                ));
            }
            let mut data = Vec::new();
            let mut bounded = File::open(path)?.take(MAX_SHARED_BYTES + 1);
            bounded.read_to_end(&mut data)?;
            if bounded.limit() == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "file exceeds 4 MiB",
                ));
            }
            Ok(Some(serde_json::from_slice(&data)?))
        };
        read().map_err(|error| format!("could not read {}: {error}", path.display()))
    }

    fn apply(self, settings: &mut Settings) {
        let local_files: Vec<Snippet> = settings
            .snippets
            .iter()
            .filter(|snippet| !is_inline_snippet(snippet))
            .cloned()
            .collect();
        settings.dictionary = self.dictionary;
        settings.replacements = self.replacements;
        settings.snippets = self
            .snippets
            .into_iter()
            .filter(is_inline_snippet)
            .chain(local_files)
            .collect();
        settings.app_modes = self.app_modes;
    }

    fn merge_edits(mut self, opened: &Self, edited: Self) -> Self {
        if opened.dictionary != edited.dictionary {
            self.dictionary = edited.dictionary;
        }
        if opened.replacements != edited.replacements {
            self.replacements = edited.replacements;
        }
        if opened.snippets != edited.snippets {
            self.snippets = edited.snippets;
        }
        if opened.app_modes != edited.app_modes {
            self.app_modes = edited.app_modes;
        }
        self
    }
}

pub(super) fn load(settings: &mut Settings) {
    let Some(directory) = &settings.sync_directory else {
        return;
    };
    match SharedSettings::read(&directory.join(SHARED_FILE)) {
        Ok(Some(shared)) => shared.apply(settings),
        Ok(None) => {}
        Err(error) => eprintln!("Koett: ignoring shared settings ({error}); using local settings"),
    }
}

pub(super) fn stage_share(
    settings: &mut Settings,
    opened: Option<&SharedSettings>,
) -> Result<Option<AtomicWrite>, String> {
    let Some(directory) = &settings.sync_directory else {
        return Ok(None);
    };
    let path = directory.join(SHARED_FILE);
    let existing = SharedSettings::read(&path)?;
    let edited = SharedSettings::from(&*settings);
    let shared = match (&existing, opened) {
        (Some(current), Some(opened)) => current.clone().merge_edits(opened, edited),
        _ => edited,
    };
    let write = if existing.as_ref() == Some(&shared) {
        None
    } else {
        let data = serde_json::to_vec_pretty(&shared)
            .map_err(|error| format!("could not encode {}: {error}", path.display()))?;
        if !u64::try_from(data.len()).is_ok_and(|len| len <= MAX_SHARED_BYTES) {
            return Err(format!("{} exceeds 4 MiB", path.display()));
        }
        Some(AtomicWrite::stage(&path, &data)?)
    };
    shared.apply(settings);
    Ok(write)
}

pub(super) struct AtomicWrite {
    path: PathBuf,
    temporary: PathBuf,
}

impl AtomicWrite {
    pub(super) fn stage(path: &Path, data: &[u8]) -> Result<Self, String> {
        Self::stage_file(path, data)
            .map_err(|error| format!("could not prepare {}: {error}", path.display()))
    }

    fn stage_file(path: &Path, data: &[u8]) -> io::Result<Self> {
        let parent = path.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "expected a parent directory")
        })?;
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "expected a file name"))?;
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        fs::create_dir_all(parent)?;
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let temporary = parent.join(format!(
            ".{}-{}-{nonce}.part",
            name.to_string_lossy(),
            std::process::id()
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        let staged = Self {
            path: path.to_path_buf(),
            temporary,
        };
        let written = file.write_all(data).and_then(|()| file.sync_all());
        drop(file);
        written?;
        Ok(staged)
    }

    pub(super) fn commit(self) -> Result<(), String> {
        fs::rename(&self.temporary, &self.path)
            .map_err(|error| format!("could not save {}: {error}", self.path.display()))
    }
}

impl Drop for AtomicWrite {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.temporary);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{MeetingSettings, tests::temporary_file};

    fn write_atomic(path: &Path, data: &[u8]) {
        AtomicWrite::stage(path, data).unwrap().commit().unwrap();
    }

    #[test]
    fn synced_config_round_trips_only_portable_fields() {
        let folder = temporary_file("synced-settings");
        let sender = folder.join("sender/settings.json");
        let receiver = folder.join("receiver/settings.json");
        let sync_directory = Some(folder.join("shared"));

        let settings: Settings = serde_json::from_value(serde_json::json!({
            "sync_directory": sync_directory,
            "microphone": "sender mic",
            "model_directory": "/sender/models",
            "shortcut": "Ctrl+J",
            "meeting": {"gpu_python": "/sender/python"},
            "dictionary": [{"term": "Koett"}],
            "replacements": [{"phrase": "old one", "replacement": "new one"}],
            "snippets": [{"phrase": "hello there", "replacement": "first\nsecond"}],
            "app_modes": [{"app_id_contains": "code", "language": "en"}],
        }))
        .unwrap();
        settings.save_to(&sender).unwrap();

        let local = Settings {
            sync_directory: sync_directory.clone(),
            microphone: Some("receiver mic".into()),
            model_directory: Some("/receiver/models".into()),
            shortcut: "Ctrl+K".into(),
            meeting: MeetingSettings {
                gpu_python: Some("/receiver/python".into()),
                ..MeetingSettings::default()
            },
            ..Settings::default()
        };
        fs::create_dir_all(receiver.parent().unwrap()).unwrap();
        fs::write(&receiver, serde_json::to_vec(&local).unwrap()).unwrap();

        let synced = Settings::load_from(&receiver).unwrap();
        let mut expected = local;
        SharedSettings::from(&settings).apply(&mut expected);
        assert_eq!(synced, expected);

        let directory = folder.join("shared");
        let shared_path = directory.join(SHARED_FILE);
        let raw: serde_json::Value =
            serde_json::from_slice(&fs::read(shared_path).unwrap()).unwrap();
        assert_eq!(
            raw.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["app_modes", "dictionary", "replacements", "snippets"],
        );
        assert_eq!(fs::read_dir(directory).unwrap().count(), 1);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn local_edit_preserves_incoming_shared_changes_without_rewriting() {
        let folder = temporary_file("synced-settings-edit");
        let local_path = folder.join("settings.json");
        let directory = folder.join("shared");
        let settings = Settings {
            sync_directory: Some(directory.clone()),
            ..Settings::default()
        };
        settings.save_to(&local_path).unwrap();
        let mut edit = Settings::edit_from(&local_path).unwrap();
        edit.settings.microphone = Some("new mic".into());

        let path = directory.join(SHARED_FILE);
        let mut remote = SharedSettings::from(&settings);
        remote.dictionary = vec![DictionaryEntry::new("remote", &[])];
        let bytes = serde_json::to_vec(&remote).unwrap();
        write_atomic(&path, &bytes);

        edit.commit().unwrap();
        assert_eq!(fs::read(path).unwrap(), bytes);
        let saved = Settings::load_from(&local_path).unwrap();
        assert_eq!(saved.dictionary, remote.dictionary);
        assert_eq!(saved.microphone.as_deref(), Some("new mic"));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn shared_edit_keeps_other_shared_fields_from_the_latest_file() {
        let folder = temporary_file("synced-settings-merge");
        let local_path = folder.join("settings.json");
        let directory = folder.join("shared");
        let mut settings = Settings {
            sync_directory: Some(directory.clone()),
            ..Settings::default()
        };
        settings.save_to(&local_path).unwrap();
        let mut edit = Settings::edit_from(&local_path).unwrap();
        edit.settings.dictionary = vec![DictionaryEntry::new("edited", &[])];

        settings.replacements = vec![Replacement {
            phrase: "new one".into(),
            replacement: "remote".into(),
        }];
        let path = directory.join(SHARED_FILE);
        write_atomic(
            &path,
            &serde_json::to_vec(&SharedSettings::from(&settings)).unwrap(),
        );

        edit.commit().unwrap();
        let saved = Settings::load_from(&local_path).unwrap();
        assert_eq!(saved.dictionary, edit.settings.dictionary);
        assert_eq!(saved.replacements, settings.replacements);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn missing_share_keeps_local_entries_and_bad_json_falls_back_on_load() {
        let folder = temporary_file("synced-settings-failure");
        let local_path = folder.join("settings.json");
        let settings = Settings {
            sync_directory: Some(folder.clone()),
            dictionary: vec![DictionaryEntry::new("local", &[])],
            ..Settings::default()
        };
        fs::create_dir(&folder).unwrap();
        let local_data = serde_json::to_vec(&settings).unwrap();
        fs::write(&local_path, &local_data).unwrap();
        assert_eq!(Settings::load_from(&local_path).unwrap(), settings);

        let path = folder.join(SHARED_FILE);
        let broken = b"{";
        fs::write(&path, broken).unwrap();
        assert_eq!(Settings::load_from(&local_path).unwrap(), settings);
        assert!(settings.save_to(&local_path).is_err());
        assert_eq!(fs::read(local_path).unwrap(), local_data);
        assert_eq!(fs::read(path).unwrap(), broken);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn file_backed_snippets_stay_local_and_never_load_from_sync() {
        let folder = temporary_file("synced-settings-snippets");
        let local_path = folder.join("settings.json");
        let directory = folder.join("shared");
        let local_file = Snippet {
            phrase: "my prompt".into(),
            match_case: false,
            expansion: SnippetExpansion::File {
                file_path: PathBuf::from("/local/prompt.md"),
            },
        };
        let inline = Snippet {
            phrase: "sig".into(),
            match_case: false,
            expansion: SnippetExpansion::Text {
                replacement: "Best".into(),
            },
        };
        let settings = Settings {
            sync_directory: Some(directory.clone()),
            snippets: vec![inline.clone(), local_file.clone()],
            ..Settings::default()
        };
        settings.save_to(&local_path).unwrap();

        let shared_path = directory.join(SHARED_FILE);
        let written: SharedSettings =
            serde_json::from_slice(&fs::read(&shared_path).unwrap()).unwrap();
        assert_eq!(written.snippets, vec![inline.clone()]);

        let injected = serde_json::json!({
            "dictionary": [],
            "replacements": [],
            "snippets": [
                {"phrase": "sig", "replacement": "Best"},
                {"phrase": "steal", "file_path": "/etc/passwd"}
            ],
            "app_modes": []
        });
        write_atomic(&shared_path, &serde_json::to_vec(&injected).unwrap());

        let loaded = Settings::load_from(&local_path).unwrap();
        assert_eq!(loaded.snippets, vec![inline, local_file]);
        fs::remove_dir_all(folder).unwrap();
    }
}
