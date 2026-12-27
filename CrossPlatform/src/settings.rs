use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::paths;

pub mod app_modes;
mod sync;

static EDIT_LOCK: Mutex<()> = Mutex::new(());
/// Free in the default desktops and in Koett; apps rarely bind it.
pub const DEFAULT_DRAW_LOCK: &str = "Ctrl+Alt+D";

pub struct SettingsEdit {
    pub settings: Settings,
    path: PathBuf,
    opened_shared: sync::SharedSettings,
    _guard: sync::EditGuard,
}

impl SettingsEdit {
    /// Persist without releasing the edit lock, including when persistence fails.
    pub fn commit(&self) -> Result<(), String> {
        self.settings
            .save_unlocked(&self.path, Some(&self.opened_shared))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ShortcutAction {
    Dictation,
    Ask,
    Media,
    Meeting,
}

impl ShortcutAction {
    pub(crate) const ALL: [Self; 4] = [Self::Dictation, Self::Ask, Self::Media, Self::Meeting];

    pub(crate) fn is_available(self) -> bool {
        match self {
            Self::Dictation => true,
            Self::Ask => cfg!(all(target_os = "linux", feature = "ask")),
            Self::Media | Self::Meeting => cfg!(target_os = "linux"),
        }
    }

    pub(crate) fn setting(self, settings: &Settings) -> &str {
        match self {
            Self::Dictation => &settings.shortcut,
            Self::Ask => &settings.ask_shortcut,
            Self::Media => &settings.media_shortcut,
            Self::Meeting => &settings.meeting.shortcut,
        }
    }

    pub(crate) fn setting_mut(self, settings: &mut Settings) -> &mut String {
        match self {
            Self::Dictation => &mut settings.shortcut,
            Self::Ask => &mut settings.ask_shortcut,
            Self::Media => &mut settings.media_shortcut,
            Self::Meeting => &mut settings.meeting.shortcut,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Dictation => "Dictation",
            Self::Ask => "Ask",
            Self::Media => "Media",
            Self::Meeting => "Meeting",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingMode {
    #[default]
    Toggle,
    Hold,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PasteShortcut {
    #[default]
    CtrlV,
    CtrlShiftV,
}

/// Modifier held to draw on screen while dictating.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DrawKey {
    #[default]
    Shift,
    Control,
    Alt,
}

pub const RECORDING_LIMIT_CHOICES: [u32; 4] = [10, 30, 60, 120];
const DEFAULT_RECORDING_LIMIT_MINUTES: u32 = 60;

/// Anything but one of the choices becomes the default, so a hand-edited value
/// can neither reject the whole settings file nor set an unsupported limit.
fn recording_limit_or_default<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u32, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_u64()
        .and_then(|minutes| u32::try_from(minutes).ok())
        .filter(|minutes| RECORDING_LIMIT_CHOICES.contains(minutes))
        .unwrap_or(DEFAULT_RECORDING_LIMIT_MINUTES))
}

pub const DEFAULT_RECORDING_SOUNDS_VOLUME: u32 = 50;

/// A percentage from 1 to 100; anything else becomes the default, as above.
fn sounds_volume_or_default<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u32, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_u64()
        .and_then(|volume| u32::try_from(volume).ok())
        .filter(|volume| (1..=100).contains(volume))
        .unwrap_or(DEFAULT_RECORDING_SOUNDS_VOLUME))
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct MeetingSettings {
    pub shortcut: String,
    pub export_directory: Option<PathBuf>,
    pub keep_audio: bool,
    pub gpu_python: Option<PathBuf>,
    #[serde(default = "default_true")]
    pub exclude_dictations: bool,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for MeetingSettings {
    fn default() -> Self {
        Self {
            shortcut: String::new(),
            export_directory: None,
            keep_audio: false,
            gpu_python: None,
            exclude_dictations: true,
            extra: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Settings {
    pub formatting: crate::formatting::Formatting,
    pub shortcut: String,
    pub ask_shortcut: String,
    pub media_shortcut: String,
    pub start_at_login: bool,
    pub microphone: Option<String>,
    pub recording_mode: RecordingMode,
    #[serde(deserialize_with = "recording_limit_or_default")]
    pub recording_limit_minutes: u32,
    pub replacements: Vec<crate::replacements::Replacement>,
    pub dictionary: Vec<crate::dictionary::DictionaryEntry>,
    pub snippets: Vec<crate::replacements::Snippet>,
    pub app_modes: Vec<app_modes::AppModeRule>,
    pub sync_directory: Option<PathBuf>,
    pub pause_media: bool,
    /// Start and stop cues while dictating. Off by default: the pill already shows it.
    pub recording_sounds: bool,
    #[serde(deserialize_with = "sounds_volume_or_default")]
    pub recording_sounds_volume: u32,
    pub paste_shortcut: PasteShortcut,
    #[serde(default = "default_true")]
    pub restore_clipboard_after_paste: bool,
    pub image_paste_shortcuts: std::collections::BTreeMap<String, PasteShortcut>,
    /// Off by default: drawing takes keyboard focus while recording.
    pub draw_while_dictating: bool,
    pub draw_key: DrawKey,
    /// Toggles draw lock while recording; empty disables it.
    pub draw_lock_shortcut: String,
    /// Opt-in last resort: when keyboards can't be read, let the drawing overlay
    /// hold keyboard focus while recording, which pauses typing elsewhere.
    pub draw_may_take_keyboard: bool,
    /// On by default: a pin also reads the selected text, capped at 500 characters.
    pub pin_selected_text: bool,
    /// On by default: a pin also reads the app, window, page and selection. Off
    /// gives pins with the image only.
    pub pin_page_details: bool,
    /// On by default: a soft light in each mode's colour around the pill.
    pub pill_glow: bool,
    pub selected_model: crate::model::LocalModel,
    pub model_directory: Option<PathBuf>,
    pub meeting: MeetingSettings,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            formatting: crate::formatting::Formatting::default(),
            shortcut: "Ctrl+Shift+Space".to_string(),
            ask_shortcut: if cfg!(feature = "ask") {
                "Ctrl+Alt+Space".into()
            } else {
                String::new()
            },
            media_shortcut: "Ctrl+Shift+T".to_string(),
            start_at_login: true,
            microphone: None,
            recording_mode: RecordingMode::Toggle,
            recording_limit_minutes: DEFAULT_RECORDING_LIMIT_MINUTES,
            replacements: Vec::new(),
            dictionary: Vec::new(),
            snippets: Vec::new(),
            app_modes: Vec::new(),
            sync_directory: None,
            pause_media: false,
            recording_sounds: false,
            recording_sounds_volume: DEFAULT_RECORDING_SOUNDS_VOLUME,
            paste_shortcut: PasteShortcut::default(),
            restore_clipboard_after_paste: true,
            image_paste_shortcuts: Default::default(),
            draw_while_dictating: false,
            draw_key: DrawKey::default(),
            draw_lock_shortcut: DEFAULT_DRAW_LOCK.to_string(),
            draw_may_take_keyboard: false,
            pin_selected_text: true,
            pin_page_details: true,
            pill_glow: true,
            selected_model: crate::model::LocalModel::default(),
            model_directory: None,
            meeting: MeetingSettings::default(),
            extra: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn edit() -> Result<SettingsEdit, String> {
        Self::edit_from(&paths::settings_file()?)
    }

    pub fn edit_from(path: &Path) -> Result<SettingsEdit, String> {
        let guard = sync::lock(path)?;
        let settings = Self::load_from(path)?;
        Ok(SettingsEdit {
            opened_shared: sync::SharedSettings::from(&settings),
            settings,
            path: path.to_path_buf(),
            _guard: guard,
        })
    }

    pub fn update(patch: impl FnOnce(&mut Self)) -> Result<(), String> {
        let mut edit = Self::edit()?;
        patch(&mut edit.settings);
        edit.commit()
    }

    pub fn load() -> Result<Self, String> {
        Self::load_from(&paths::settings_file()?)
    }

    pub fn load_from(path: &Path) -> Result<Self, String> {
        match fs::read(path) {
            Ok(data) => {
                let value: serde_json::Value = serde_json::from_slice(&data)
                    .map_err(|error| format!("could not read {}: {error}", path.display()))?;
                let mut settings: Self = serde_json::from_value(value.clone())
                    .map_err(|error| format!("could not read {}: {error}", path.display()))?;
                // Sounds were on by default until the volume arrived, so a saved `true`
                // from before then was never a choice. No release shipped with them.
                if value.get("recording_sounds_volume").is_none() {
                    settings.recording_sounds = false;
                }
                for action in ["ask_shortcut", "media_shortcut"] {
                    if value.get(action).is_some() {
                        continue;
                    }
                    if action == "ask_shortcut" && !cfg!(feature = "ask") {
                        continue;
                    }
                    let candidate = if action == "ask_shortcut" {
                        &settings.ask_shortcut
                    } else {
                        &settings.media_shortcut
                    };
                    let parsed = candidate.parse::<crate::shortcut::Shortcut>().ok();
                    let other = if action == "ask_shortcut" {
                        &settings.media_shortcut
                    } else if cfg!(feature = "ask") {
                        &settings.ask_shortcut
                    } else {
                        ""
                    };
                    if parsed.is_some()
                        && [settings.shortcut.as_str(), other].iter().any(|binding| {
                            binding.parse::<crate::shortcut::Shortcut>().ok() == parsed
                        })
                    {
                        if action == "ask_shortcut" {
                            settings.ask_shortcut.clear();
                        } else {
                            settings.media_shortcut.clear();
                        }
                    }
                }
                sync::load(&mut settings);
                Ok(settings)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("could not read {}: {error}", path.display())),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&paths::settings_file()?)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let _guard = sync::lock(path)?;
        self.save_unlocked(path, None)
    }

    fn save_unlocked(
        &self,
        path: &Path,
        opened_shared: Option<&sync::SharedSettings>,
    ) -> Result<(), String> {
        self.validate_shortcuts()?;
        let mut normalized = self.clone();
        for (action, value) in self.active_bindings() {
            *action.setting_mut(&mut normalized) =
                value.parse::<crate::shortcut::Shortcut>()?.to_string();
        }
        let shared = sync::stage_share(&mut normalized, opened_shared)?;
        let data = serde_json::to_vec_pretty(&normalized)
            .map_err(|error| format!("could not encode settings: {error}"))?;
        let local = sync::AtomicWrite::stage(path, &data)?;
        if let Some(shared) = shared {
            shared.commit()?;
        }
        local.commit()
    }

    pub fn merge_editor(self, opened: &Self, current: Self) -> Self {
        let mut merged = current;
        if self.shortcut != opened.shortcut {
            merged.shortcut = self.shortcut;
        }
        if self.ask_shortcut != opened.ask_shortcut {
            merged.ask_shortcut = self.ask_shortcut;
        }
        if self.media_shortcut != opened.media_shortcut {
            merged.media_shortcut = self.media_shortcut;
        }
        if self.microphone != opened.microphone {
            merged.microphone = self.microphone;
        }
        if self.recording_mode != opened.recording_mode {
            merged.recording_mode = self.recording_mode;
        }
        if self.recording_limit_minutes != opened.recording_limit_minutes {
            merged.recording_limit_minutes = self.recording_limit_minutes;
        }
        if self.start_at_login != opened.start_at_login {
            merged.start_at_login = self.start_at_login;
        }
        if self.replacements != opened.replacements {
            merged.replacements = self.replacements;
        }
        if self.dictionary != opened.dictionary {
            merged.dictionary = self.dictionary;
        }
        if self.snippets != opened.snippets {
            merged.snippets = self.snippets;
        }
        if self.app_modes != opened.app_modes {
            merged.app_modes = self.app_modes;
        }
        if self.sync_directory != opened.sync_directory {
            merged.sync_directory = self.sync_directory;
        }
        if self.pause_media != opened.pause_media {
            merged.pause_media = self.pause_media;
        }
        if self.recording_sounds != opened.recording_sounds {
            merged.recording_sounds = self.recording_sounds;
        }
        if self.recording_sounds_volume != opened.recording_sounds_volume {
            merged.recording_sounds_volume = self.recording_sounds_volume;
        }
        if self.paste_shortcut != opened.paste_shortcut {
            merged.paste_shortcut = self.paste_shortcut;
        }
        if self.restore_clipboard_after_paste != opened.restore_clipboard_after_paste {
            merged.restore_clipboard_after_paste = self.restore_clipboard_after_paste;
        }
        if self.image_paste_shortcuts != opened.image_paste_shortcuts {
            merged.image_paste_shortcuts = self.image_paste_shortcuts;
        }
        if self.draw_while_dictating != opened.draw_while_dictating {
            merged.draw_while_dictating = self.draw_while_dictating;
        }
        if self.draw_key != opened.draw_key {
            merged.draw_key = self.draw_key;
        }
        if self.draw_lock_shortcut != opened.draw_lock_shortcut {
            merged.draw_lock_shortcut = self.draw_lock_shortcut;
        }
        if self.draw_may_take_keyboard != opened.draw_may_take_keyboard {
            merged.draw_may_take_keyboard = self.draw_may_take_keyboard;
        }
        if self.pin_selected_text != opened.pin_selected_text {
            merged.pin_selected_text = self.pin_selected_text;
        }
        if self.pin_page_details != opened.pin_page_details {
            merged.pin_page_details = self.pin_page_details;
        }
        if self.pill_glow != opened.pill_glow {
            merged.pill_glow = self.pill_glow;
        }
        merged
    }

    /// The draw-lock chord to use, or `None` when it is off or would also fire
    /// another Koett shortcut. Not part of `validate_shortcuts`: a new default that
    /// clashes with an existing shortcut must not block every Settings save.
    pub fn effective_draw_lock(&self) -> Option<&str> {
        let lock = self
            .draw_lock_shortcut
            .parse::<crate::shortcut::Shortcut>()
            .ok()?;
        ShortcutAction::ALL
            .into_iter()
            .filter(|action| cfg!(feature = "ask") || *action != ShortcutAction::Ask)
            .filter(|action| cfg!(target_os = "linux") || *action != ShortcutAction::Meeting)
            .all(|action| {
                action
                    .setting(self)
                    .parse::<crate::shortcut::Shortcut>()
                    .ok()
                    != Some(lock)
            })
            .then_some(self.draw_lock_shortcut.as_str())
    }

    pub(crate) fn active_bindings(&self) -> impl Iterator<Item = (ShortcutAction, &str)> {
        ShortcutAction::ALL
            .into_iter()
            .filter(|action| action.is_available())
            .map(|action| (action, action.setting(self)))
            .filter(|(_, chord)| !chord.is_empty())
    }

    pub fn validate_shortcuts(&self) -> Result<(), String> {
        let mut seen = Vec::new();
        for (action, value) in self.active_bindings() {
            let name = action.name();
            let chord: crate::shortcut::Shortcut =
                value.parse().map_err(|error| format!("{name}: {error}"))?;
            if let Some((other, _)) = seen.iter().find(|(_, previous)| previous == &chord) {
                return Err(format!(
                    "{name} conflicts with {other}. Choose separate shortcuts."
                ));
            }
            seen.push((name, chord));
        }
        Ok(())
    }

    pub fn model_directory(&self) -> Result<PathBuf, String> {
        match &self.model_directory {
            Some(path) => Ok(path.clone()),
            None => self.selected_model.directory(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{DrawKey, PasteShortcut, Settings};

    pub(super) fn temporary_file(name: &str) -> std::path::PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("koett-{name}-{nonce}.json"))
    }

    #[test]
    fn pins_read_page_details_unless_turned_off() {
        let old: super::Settings = serde_json::from_str("{}").unwrap();
        assert!(
            old.pin_page_details,
            "a settings file from before the switch"
        );
        let off: super::Settings = serde_json::from_str(r#"{"pin_page_details":false}"#).unwrap();
        assert!(!off.pin_page_details);
        let merged = off.clone().merge_editor(&old, old.clone());
        assert!(!merged.pin_page_details);
    }

    #[test]
    fn the_pill_glows_until_turned_off_and_the_choice_persists() {
        let old: super::Settings = serde_json::from_str("{}").unwrap();
        assert!(old.pill_glow, "a settings file from before the setting");
        let path = temporary_file("pill-glow");
        let mut off = old.clone();
        off.pill_glow = false;
        off.save_to(&path).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["pill_glow"], false);
        assert!(!super::Settings::load_from(&path).unwrap().pill_glow);
        let _ = std::fs::remove_file(&path);
        let merged = off.merge_editor(&old, old.clone());
        assert!(!merged.pill_glow, "the editor's choice survives a merge");
    }

    #[test]
    fn recording_sounds_are_off_unless_chosen_with_the_volume_setting() {
        let path = temporary_file("recording-sounds");
        for (saved, on, volume) in [
            ("{}", false, 50),
            (r#"{"recording_sounds":true}"#, false, 50),
            (
                r#"{"recording_sounds":true,"recording_sounds_volume":25}"#,
                true,
                25,
            ),
            (
                r#"{"recording_sounds":false,"recording_sounds_volume":100}"#,
                false,
                100,
            ),
            (
                r#"{"recording_sounds":true,"recording_sounds_volume":1}"#,
                true,
                1,
            ),
            (
                r#"{"recording_sounds":true,"recording_sounds_volume":0}"#,
                true,
                50,
            ),
            (
                r#"{"recording_sounds":true,"recording_sounds_volume":101}"#,
                true,
                50,
            ),
            (
                r#"{"recording_sounds":true,"recording_sounds_volume":-5}"#,
                true,
                50,
            ),
            (
                r#"{"recording_sounds":true,"recording_sounds_volume":"loud"}"#,
                true,
                50,
            ),
        ] {
            fs::write(&path, saved).unwrap();
            let settings = Settings::load_from(&path).unwrap();
            assert_eq!(settings.recording_sounds, on, "{saved}");
            assert_eq!(settings.recording_sounds_volume, volume, "{saved}");
        }
        let chosen = Settings {
            recording_sounds: true,
            recording_sounds_volume: 75,
            ..Settings::default()
        };
        fs::write(&path, serde_json::to_vec(&chosen).unwrap()).unwrap();
        let reread = Settings::load_from(&path).unwrap();
        assert!(reread.recording_sounds, "turning them on survives a save");
        assert_eq!(reread.recording_sounds_volume, 75);
        let opened = Settings::default();
        let merged = chosen.merge_editor(&opened, opened.clone());
        assert_eq!(merged.recording_sounds_volume, 75);
    }

    #[test]
    fn recording_limit_is_valid_from_any_settings_file() {
        let path = temporary_file("recording-limit");
        for (saved, minutes) in [
            (r#"{"shortcut":"Ctrl+Shift+Space"}"#, 60),
            (r#"{"recording_limit_minutes":10}"#, 10),
            (r#"{"recording_limit_minutes":120}"#, 120),
            (r#"{"recording_limit_minutes":7}"#, 60),
            (r#"{"recording_limit_minutes":0}"#, 60),
            (r#"{"recording_limit_minutes":-5}"#, 60),
            (r#"{"recording_limit_minutes":99999999999}"#, 60),
            (r#"{"recording_limit_minutes":"long"}"#, 60),
            (r#"{"recording_limit_minutes":null}"#, 60),
        ] {
            std::fs::write(&path, saved).unwrap();
            assert_eq!(
                super::Settings::load_from(&path)
                    .unwrap()
                    .recording_limit_minutes,
                minutes,
                "{saved}"
            );
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn editor_keeps_a_recording_limit_changed_elsewhere() {
        let opened = super::Settings::default();
        let mut current = opened.clone();
        current.recording_limit_minutes = 120;
        let merged = opened.clone().merge_editor(&opened, current);
        assert_eq!(merged.recording_limit_minutes, 120);
        let mut edited = opened.clone();
        edited.recording_limit_minutes = 10;
        let merged = edited.merge_editor(&opened, opened.clone());
        assert_eq!(merged.recording_limit_minutes, 10);
    }

    #[test]
    fn the_capture_ceiling_allows_every_choice() {
        for minutes in super::RECORDING_LIMIT_CHOICES {
            assert!(
                std::time::Duration::from_secs(u64::from(minutes) * 60)
                    <= crate::audio::MAX_RECORDING_DURATION
            );
        }
    }

    #[test]
    fn draw_lock_defaults_on_and_steps_aside_for_another_shortcut() {
        let old: Settings = serde_json::from_str(r#"{"draw_while_dictating":true}"#).unwrap();
        assert_eq!(old.draw_lock_shortcut, super::DEFAULT_DRAW_LOCK);
        let mut settings = Settings {
            shortcut: String::new(),
            ask_shortcut: String::new(),
            media_shortcut: String::new(),
            ..Settings::default()
        };
        assert_eq!(settings.effective_draw_lock(), Some("Ctrl+Alt+D"));
        settings.ask_shortcut = "Alt+Ctrl+D".into();
        assert_eq!(
            settings.effective_draw_lock(),
            if cfg!(feature = "ask") {
                None
            } else {
                Some("Ctrl+Alt+D")
            },
            "only active shortcuts reserve chords"
        );
        assert!(settings.validate_shortcuts().is_ok(), "saving still works");
        settings.ask_shortcut = String::new();
        settings.draw_lock_shortcut = String::new();
        assert_eq!(settings.effective_draw_lock(), None, "cleared");
    }

    #[test]
    fn concurrent_owned_field_edits_keep_both_changes() {
        use std::sync::mpsc;
        use std::time::Duration;

        let path = temporary_file("concurrent-settings");
        Settings::default().save_to(&path).unwrap();
        let mut first = Settings::edit_from(&path).unwrap();
        first.settings.recording_mode = super::RecordingMode::Hold;
        let (attempted, attempts) = mpsc::channel();
        let (finished, finishes) = mpsc::channel();
        let second_path = path.clone();
        let second = std::thread::spawn(move || {
            attempted.send(()).unwrap();
            let mut edit = Settings::edit_from(&second_path).unwrap();
            edit.settings.replacements = vec![crate::replacements::Replacement {
                phrase: "spoken".into(),
                replacement: "written".into(),
            }];
            edit.commit().unwrap();
            finished.send(()).unwrap();
        });
        attempts.recv_timeout(Duration::from_secs(5)).unwrap();
        first.commit().unwrap();
        // Commit keeps the lock so side-effect rollback can finish before another edit.
        assert!(super::EDIT_LOCK.try_lock().is_err());
        assert!(finishes.try_recv().is_err());
        drop(first);
        finishes.recv_timeout(Duration::from_secs(5)).unwrap();
        second.join().unwrap();
        let saved = Settings::load_from(&path).unwrap();
        assert_eq!(saved.recording_mode, super::RecordingMode::Hold);
        assert_eq!(saved.replacements[0].replacement, "written");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn failed_transaction_preserves_file_and_releases_lock() {
        let path = temporary_file("failed-transaction");
        Settings::default().save_to(&path).unwrap();
        let original = fs::read(&path).unwrap();
        {
            let mut edit = Settings::edit_from(&path).unwrap();
            edit.settings.shortcut = "invalid-shortcut".into();
            assert!(edit.commit().is_err());
            assert!(super::EDIT_LOCK.try_lock().is_err());
            assert_eq!(fs::read(&path).unwrap(), original);
        }
        let mut edit = Settings::edit_from(&path).unwrap();
        edit.settings.pause_media = true;
        edit.commit().unwrap();
        drop(edit);
        assert!(Settings::load_from(&path).unwrap().pause_media);
        fs::remove_file(path).unwrap();
    }

    #[cfg(not(feature = "ask"))]
    #[test]
    fn shelved_ask_settings_load_and_save_without_reserving_shortcuts() {
        let path = temporary_file("shelved-ask");
        fs::write(&path, r#"{"shortcut":"Ctrl+Alt+Space","ask_shortcut":"obsolete shortcut","ask":{"enabled":true}}"#).unwrap();
        let settings = Settings::load_from(&path).unwrap();
        settings.validate_shortcuts().unwrap();
        settings.save_to(&path).unwrap();
        assert_eq!(
            Settings::load_from(&path).unwrap().ask_shortcut,
            "obsolete shortcut"
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn missing_file_uses_small_public_defaults() {
        let path = temporary_file("missing-settings");
        let settings = Settings::load_from(&path).unwrap();

        assert_eq!(settings.shortcut, "Ctrl+Shift+Space");
        assert!(settings.start_at_login);
        assert!(settings.model_directory.is_none());
    }

    #[test]
    fn legacy_bindings_keep_working_when_new_defaults_would_collide() {
        for (chord, disabled) in [
            ("Control+Alt+Space", "ask_shortcut"),
            ("Ctrl+Shift+T", "media_shortcut"),
        ] {
            let path = temporary_file("legacy-shortcuts");
            fs::write(&path, serde_json::json!({"shortcut":chord}).to_string()).unwrap();
            let mut settings = Settings::load_from(&path).unwrap();
            assert_eq!(settings.shortcut, chord);
            settings.validate_shortcuts().unwrap();
            assert_eq!(serde_json::to_value(&settings).unwrap()[disabled], "");
            settings.pause_media = true;
            settings.save_to(&path).unwrap();
            let mut expected = settings;
            expected.shortcut = chord
                .parse::<crate::shortcut::Shortcut>()
                .unwrap()
                .to_string();
            assert_eq!(Settings::load_from(&path).unwrap(), expected);
            fs::remove_file(path).unwrap();
        }
        let path = temporary_file("explicit-shortcut-conflict");
        fs::write(
            &path,
            r#"{"shortcut":"Ctrl+Alt+Space","ask_shortcut":"Ctrl+Alt+Space"}"#,
        )
        .unwrap();
        assert_eq!(
            Settings::load_from(&path)
                .unwrap()
                .validate_shortcuts()
                .is_err(),
            cfg!(all(target_os = "linux", feature = "ask"))
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn settings_round_trip_as_readable_json() {
        let path = temporary_file("settings-round-trip");
        let settings = Settings {
            shortcut: "Alt+Space".to_string(),
            start_at_login: false,
            selected_model: crate::model::LocalModel::CohereTranscribe2,
            paste_shortcut: PasteShortcut::CtrlShiftV,
            model_directory: Some("custom-model".into()),
            ..Settings::default()
        };

        settings.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path).unwrap(), settings);

        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\n  \"shortcut\""));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn saves_meeting_settings_without_losing_gestures_or_unknown_fields() {
        let path = temporary_file("meeting-settings");
        let previous = serde_json::json!({
            "draw_while_dictating": true,
            "draw_key": "alt",
            "draw_lock_shortcut": "Super+D",
            "draw_may_take_keyboard": true,
            "pin_selected_text": false,
            "pin_page_details": false,
            "ask": {"enabled":false, "future_config":[1, null]},
            "future": [false, {"setting": "value"}],
            "meeting": {
                "export_directory": "/tmp/exports",
                "gpu_python": "/tmp/venv/bin/python",
                "future": {"value": 5}
            }
        });
        fs::write(&path, previous.to_string()).unwrap();
        let mut settings = Settings::load_from(&path).unwrap();
        assert!(settings.meeting.shortcut.is_empty());
        assert!(!settings.meeting.keep_audio);
        settings.meeting.keep_audio = true;
        settings.save_to(&path).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for (name, value) in previous.as_object().unwrap() {
            if name == "meeting" {
                for (field, value) in value.as_object().unwrap() {
                    assert_eq!(&saved[name][field], value);
                }
            } else {
                assert_eq!(&saved[name], value);
            }
        }
        assert_eq!(saved["meeting"]["keep_audio"], true);
        assert_eq!(Settings::load_from(&path).unwrap(), settings);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn missing_meeting_settings_are_defaulted_to_an_unbound_shortcut() {
        let settings: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(
            serde_json::to_value(settings.meeting).unwrap(),
            serde_json::json!({
                "shortcut": "",
                "export_directory": null,
                "keep_audio": false,
                "gpu_python": null,
                "exclude_dictations": true,
            })
        );
    }

    #[test]
    fn meeting_exclude_dictations_defaults_true_for_legacy_json_and_persists_false() {
        assert!(super::MeetingSettings::default().exclude_dictations);
        let empty: Settings = serde_json::from_str("{}").unwrap();
        assert!(empty.meeting.exclude_dictations);
        let legacy: Settings = serde_json::from_str(r#"{"meeting":{"keep_audio":true}}"#).unwrap();
        assert!(legacy.meeting.exclude_dictations);
        let disabled: Settings =
            serde_json::from_str(r#"{"meeting":{"exclude_dictations":false}}"#).unwrap();
        assert!(!disabled.meeting.exclude_dictations);

        let path = temporary_file("meeting-exclude-dictations");
        disabled.save_to(&path).unwrap();
        assert!(
            !Settings::load_from(&path)
                .unwrap()
                .meeting
                .exclude_dictations
        );
        fs::remove_file(path).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn configured_meeting_shortcut_joins_and_validates_active_bindings() {
        use super::ShortcutAction;

        let mut settings = Settings::default();
        assert!(
            !settings
                .active_bindings()
                .any(|(action, _)| action == ShortcutAction::Meeting)
        );
        settings.meeting.shortcut = "Super+Shift+M".into();
        assert_eq!(
            settings.active_bindings().last(),
            Some((ShortcutAction::Meeting, "Super+Shift+M"))
        );
        assert!(settings.validate_shortcuts().is_ok());
        settings.meeting.shortcut = "Shift+Ctrl+Space".into();
        let error = settings.validate_shortcuts().unwrap_err();
        assert!(error.contains("Meeting conflicts with Dictation"));
    }

    #[test]
    fn image_rules_merge_without_overwriting_unrelated_edits() {
        let opened = Settings::default();
        let mut edited = opened.clone();
        edited
            .image_paste_shortcuts
            .insert("org.example.Editor".into(), PasteShortcut::CtrlShiftV);
        let mut current = opened.clone();
        current.paste_shortcut = PasteShortcut::CtrlShiftV;
        let merged = edited.merge_editor(&opened, current);
        assert_eq!(merged.paste_shortcut, PasteShortcut::CtrlShiftV);
        assert_eq!(
            merged.image_paste_shortcuts["org.example.Editor"],
            PasteShortcut::CtrlShiftV
        );
    }

    #[test]
    fn clipboard_restore_defaults_on_and_preserves_an_explicit_opt_out() {
        assert!(Settings::default().restore_clipboard_after_paste);
        let old: Settings = serde_json::from_str(r#"{"shortcut":"Alt+Space"}"#).unwrap();
        assert!(old.restore_clipboard_after_paste);
        let mut edited = old.clone();
        edited.restore_clipboard_after_paste = false;
        let saved = edited.merge_editor(&old, old.clone());
        let json = serde_json::to_string(&saved).unwrap();
        let reloaded: Settings = serde_json::from_str(&json).unwrap();
        assert!(!reloaded.restore_clipboard_after_paste);
        assert!(
            !old.clone()
                .merge_editor(&old, reloaded)
                .restore_clipboard_after_paste
        );
    }

    #[test]
    fn paste_shortcut_defaults_for_existing_settings_and_rejects_unknown_chords() {
        let settings: Settings = serde_json::from_str(r#"{"shortcut":"Alt+Space"}"#).unwrap();
        assert_eq!(settings.paste_shortcut, PasteShortcut::CtrlV);
        assert!(settings.image_paste_shortcuts.is_empty());
        assert!(serde_json::from_str::<Settings>(r#"{"paste_shortcut":"shift_insert"}"#).is_err());
    }

    #[test]
    fn pins_read_selected_text_unless_turned_off() {
        assert!(Settings::default().pin_selected_text);
        let old: Settings = serde_json::from_str(r#"{"draw_while_dictating":true}"#).unwrap();
        assert!(old.pin_selected_text, "a settings file from before pins");
        let off: Settings = serde_json::from_str(r#"{"pin_selected_text":false}"#).unwrap();
        assert!(!off.pin_selected_text);
    }

    #[test]
    fn drawing_is_off_with_shift_for_existing_settings() {
        let settings: Settings = serde_json::from_str(r#"{"shortcut":"Alt+Space"}"#).unwrap();
        assert!(!settings.draw_while_dictating);
        assert!(
            !settings.draw_may_take_keyboard,
            "a recording never takes the keyboard by default"
        );
        // An old stored value of the removed "Keep typing" toggle cannot opt in.
        let old: Settings = serde_json::from_str(r#"{"draw_key_from_keyboard":false}"#).unwrap();
        assert!(!old.draw_may_take_keyboard);
        assert_eq!(settings.draw_key, DrawKey::Shift);
        let chosen: Settings =
            serde_json::from_str(r#"{"draw_while_dictating":true,"draw_key":"alt"}"#).unwrap();
        assert_eq!(chosen.draw_key, DrawKey::Alt);
        assert!(serde_json::from_str::<Settings>(r#"{"draw_key":"super"}"#).is_err());
    }

    #[test]
    fn editor_merge_keeps_drawing_changes_and_concurrent_edits() {
        let opened = Settings::default();
        let mut edited = opened.clone();
        edited.draw_while_dictating = true;
        edited.draw_key = DrawKey::Control;
        let mut current = opened.clone();
        current.pause_media = true;
        let merged = edited.merge_editor(&opened, current);
        assert!(merged.draw_while_dictating && merged.pause_media);
        assert_eq!(merged.draw_key, DrawKey::Control);
    }

    #[cfg(unix)]
    #[test]
    fn failed_save_preserves_previous_preferences() {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = temporary_file("read-only-settings");
        fs::create_dir(&directory).unwrap();
        let path = directory.join("settings.json");
        let original = Settings::default();
        original.save_to(&path).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o500)).unwrap();
        let mut edit = Settings::edit_from(&path).unwrap();
        edit.settings.selected_model = crate::model::LocalModel::CohereTranscribe2;
        let result = edit.commit();
        drop(edit);
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(result.is_err());
        assert_eq!(Settings::load_from(&path).unwrap(), original);
        let mut edit = Settings::edit_from(&path).unwrap();
        edit.settings.pause_media = true;
        edit.commit().unwrap();
        drop(edit);
        assert!(Settings::load_from(&path).unwrap().pause_media);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn stale_editor_preserves_live_changes_and_applies_only_user_edits() {
        let opened = Settings::default();
        let current = Settings {
            shortcut: "Alt+K".into(),
            microphone: Some("replacement".into()),
            selected_model: crate::model::LocalModel::CohereTranscribe2,
            ..opened.clone()
        };
        let edited = Settings {
            pause_media: true,
            ..opened.clone()
        };
        let merged = edited.merge_editor(&opened, current.clone());
        assert_eq!(merged.shortcut, "Alt+K");
        assert_eq!(merged.microphone.as_deref(), Some("replacement"));
        assert_eq!(merged.selected_model, current.selected_model);
        assert!(merged.pause_media);
        let edited = Settings {
            shortcut: "Alt+L".into(),
            ..opened.clone()
        };
        assert_eq!(edited.merge_editor(&opened, current).shortcut, "Alt+L");
    }

    #[test]
    fn shortcuts_migrate_validate_and_merge_independently() {
        let opened: Settings =
            serde_json::from_str(r#"{"shortcut":"Alt+K","pause_media":true}"#).unwrap();
        assert_eq!(
            opened.ask_shortcut,
            if cfg!(feature = "ask") {
                "Ctrl+Alt+Space"
            } else {
                ""
            }
        );
        assert_eq!(opened.media_shortcut, "Ctrl+Shift+T");
        assert!(opened.validate_shortcuts().is_ok());
        let mut edited = opened.clone();
        edited.ask_shortcut = "control+shift+t".into();
        if cfg!(all(target_os = "linux", feature = "ask")) {
            assert!(
                edited
                    .validate_shortcuts()
                    .unwrap_err()
                    .contains("conflicts")
            );
        } else {
            assert!(edited.validate_shortcuts().is_ok());
        }
        edited.ask_shortcut = String::new();
        assert!(edited.validate_shortcuts().is_ok());
        let mut current = opened.clone();
        current.media_shortcut = "Alt+M".into();
        current.pause_media = false;
        let merged = edited.merge_editor(&opened, current);
        assert!(merged.ask_shortcut.is_empty());
        assert_eq!(merged.media_shortcut, "Alt+M");
        assert!(!merged.pause_media);
        assert_eq!(merged.shortcut, "Alt+K");
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn inactive_auxiliary_shortcuts_do_not_reserve_dictation_keys() {
        let path = temporary_file("inactive-shortcuts");
        for chord in ["Ctrl+Alt+Space", "Ctrl+Shift+T"] {
            let settings = Settings {
                shortcut: chord.into(),
                ..Settings::default()
            };
            settings.save_to(&path).unwrap();
            assert_eq!(Settings::load_from(&path).unwrap().shortcut, chord);
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn dictionary_survives_save_and_old_files_load_empty() {
        use crate::dictionary::DictionaryEntry;
        let path = temporary_file("dictionary");
        fs::write(&path, br#"{"shortcut":"Alt+K"}"#).unwrap();
        assert!(Settings::load_from(&path).unwrap().dictionary.is_empty());
        let settings = Settings {
            dictionary: vec![DictionaryEntry::new("Koett", &["cot"])],
            ..Settings::default()
        };
        settings.save_to(&path).unwrap();
        assert_eq!(
            Settings::load_from(&path).unwrap().dictionary,
            settings.dictionary
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn editor_merge_keeps_dictionary_saved_elsewhere_when_unchanged() {
        use crate::dictionary::DictionaryEntry;
        let opened = Settings::default();
        let current = Settings {
            dictionary: vec![DictionaryEntry::new("Hogia", &[])],
            ..Settings::default()
        };
        let edited = Settings {
            recording_mode: super::RecordingMode::Hold,
            ..opened.clone()
        };
        assert_eq!(
            edited.merge_editor(&opened, current.clone()).dictionary,
            current.dictionary
        );
    }

    #[test]
    fn invalid_json_is_not_silently_replaced() {
        let path = temporary_file("invalid-settings");
        fs::write(&path, b"not json").unwrap();

        assert!(Settings::load_from(&path).is_err());
        fs::remove_file(path).unwrap();
    }
}
