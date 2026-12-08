//! What a dictation's text becomes before delivery: dictionary spelling,
//! optional cleanup, written model versions, and repo file paths.

mod version_norm;

use std::path::{Path, PathBuf};

use crate::dictionary::{DictionaryEntry, repo_files};
use crate::settings::Settings;
use crate::settings::app_modes::{CodeTagging, ResolvedAppMode};
use crate::transcription::Transcript;
use crate::transcription::language_route::{ModelRoute, route_model};

/// True when either global cleanup or an app-mode rule asks for formatting.
pub(super) fn needs_formatting(settings: &Settings) -> bool {
    settings.formatting.enabled
        || settings
            .app_modes
            .iter()
            .any(|rule| rule.formatting_enabled == Some(true))
}

/// The mode for the focused app. Asks the desktop only when rules exist.
pub(super) fn app_mode(settings: &Settings) -> ResolvedAppMode {
    if settings.app_modes.is_empty() {
        return settings.resolve_for_app(None, None);
    }
    #[cfg(target_os = "linux")]
    let (app_id, title) = focused_app_and_title();
    #[cfg(not(target_os = "linux"))]
    let (app_id, title) = (None::<String>, None::<String>);
    settings.resolve_for_app(app_id.as_deref(), title.as_deref())
}

#[cfg(target_os = "linux")]
fn focused_app_and_title() -> (Option<String>, Option<String>) {
    if std::env::var_os("NIRI_SOCKET").is_some() {
        let Some(value) = crate::linux::output::niri_json("focused-window") else {
            return (None, None);
        };
        if value["pid"].as_u64() == Some(u64::from(std::process::id()))
            || value["app_id"]
                .as_str()
                .is_some_and(|id| id == crate::linux::APP_ID)
        {
            return (None, None);
        }
        return (
            value["app_id"].as_str().map(ToOwned::to_owned),
            value["title"].as_str().map(ToOwned::to_owned),
        );
    }
    let app_id = crate::linux::output::focused_identity().map(|(_, app_id)| app_id);
    (app_id, None)
}

/// Said when the app wants a language the loaded model cannot hear. The model
/// is never swapped for one dictation.
pub(super) fn language_notice(settings: &Settings, mode: &ResolvedAppMode) -> Option<String> {
    match route_model(settings.selected_model, mode.language?) {
        ModelRoute::Rerouted { to, .. } => {
            let name = to.label().split(" · ").next().unwrap_or(to.label());
            Some(format!("Swedish here needs {name}"))
        }
        ModelRoute::Selected(_) => None,
    }
}

/// Follows the saved dictionary while idle, so Settings edits bias the next dictation.
pub(super) fn prepare_dictation_text(
    transcript: &mut Transcript,
    entries: &[DictionaryEntry],
    mode: &ResolvedAppMode,
    cleanup: impl FnOnce(&str) -> Option<Result<String, String>>,
) -> Result<(), String> {
    if transcript.text.trim().is_empty() {
        return Ok(());
    }
    let before = transcript.text.clone();
    let spelled = crate::dictionary::apply(&before, entries);
    let (text, result, cleaned) = match cleanup(&spelled) {
        Some(Ok(text)) => (crate::dictionary::apply(&text, entries), Ok(()), true),
        Some(Err(error)) => (spelled, Err(error), false),
        None => (spelled, Ok(()), false),
    };
    let text = tag_files(version_norm::normalize_versions(&text), mode);
    if transcript.raw.is_none() && (text != before || cleaned) {
        transcript.raw = Some(before);
    }
    transcript.text = text;
    result
}

/// Spoken file names become repo paths when the app mode asks for it.
fn tag_files(text: String, mode: &ResolvedAppMode) -> String {
    if mode.code_tagging != CodeTagging::Enabled {
        return text;
    }
    let Some(root) = mode.repo.clone().or_else(git_root_above_cwd) else {
        return text;
    };
    let tagged = repo_files::tag(&root, &text).map(std::borrow::Cow::into_owned);
    tagged.unwrap_or_else(|error| {
        eprintln!("Koett: file tagging skipped in {}: {error}", root.display());
        text
    })
}

fn git_root_above_cwd() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    cwd.ancestors()
        .find(|directory| directory.join(".git").exists())
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::settings::app_modes::PreferredLanguage;

    fn transcript(text: &str) -> Transcript {
        Transcript {
            raw: None,
            text: text.into(),
            words: vec![],
            audio_duration: Duration::ZERO,
            transcription: Duration::ZERO,
        }
    }

    fn mode() -> ResolvedAppMode {
        Settings::default().resolve_for_app(None, None)
    }

    fn fluid_audio() -> [DictionaryEntry; 1] {
        [DictionaryEntry::new("FluidAudio", &["fuid audio"])]
    }

    #[test]
    fn empty_asr_never_reaches_cleanup_or_changes_raw_recovery() {
        for empty in ["", " \n\t", "\u{2003}"] {
            let mut text = transcript(empty);
            text.raw = Some(empty.into());
            prepare_dictation_text(&mut text, &[], &mode(), |_| {
                panic!("empty ASR reached cleanup")
            })
            .unwrap();
            assert_eq!(text.text, empty);
            assert_eq!(text.raw.as_deref(), Some(empty));
        }
    }

    #[test]
    fn cleanup_sees_spelled_text_and_output_is_spelled_again() {
        let mut text = transcript("Use fuid audio");
        prepare_dictation_text(&mut text, &fluid_audio(), &mode(), |input| {
            assert_eq!(input, "Use FluidAudio");
            Some(Ok("Use fuid audio!".into()))
        })
        .unwrap();
        assert_eq!(text.text, "Use FluidAudio!");
        assert_eq!(text.raw.as_deref(), Some("Use fuid audio"));
    }

    #[test]
    fn cleanup_failure_retains_spelled_raw_and_original_recovery_text() {
        let mut text = transcript("Use fuid audio");
        let failed = |_: &str| Some(Err("timeout".into()));
        assert!(prepare_dictation_text(&mut text, &fluid_audio(), &mode(), failed).is_err());
        assert_eq!(text.text, "Use FluidAudio");
        assert_eq!(text.raw.as_deref(), Some("Use fuid audio"));
    }

    #[test]
    fn prepare_dictation_writes_versions_and_tags_files_only_when_enabled() {
        let spoken = "Ask Opus five point five about runtime dot rs";
        let mut text = transcript(spoken);
        prepare_dictation_text(&mut text, &[], &mode(), |_| None).unwrap();
        assert_eq!(text.text, "Ask Opus 5.5 about runtime dot rs");
        assert_eq!(text.raw.as_deref(), Some(spoken));

        let mut tagging = mode();
        tagging.code_tagging = CodeTagging::Enabled;
        tagging.repo = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .map(Path::to_path_buf);
        let mut text = transcript(spoken);
        prepare_dictation_text(&mut text, &[], &tagging, |_| None).unwrap();
        assert_eq!(text.text, "Ask Opus 5.5 about CrossPlatform/src/runtime.rs");
    }

    #[test]
    fn swedish_app_mode_names_the_model_instead_of_switching() {
        let mut settings = Settings::default();
        let mut swedish = mode();
        swedish.language = Some(PreferredLanguage::Sv);
        settings.selected_model = crate::model::LocalModel::CohereTranscribe2;
        assert_eq!(
            language_notice(&settings, &swedish).as_deref(),
            Some("Swedish here needs Parakeet v3 600M")
        );
        settings.selected_model = crate::model::LocalModel::ParakeetV3;
        assert_eq!(language_notice(&settings, &swedish), None);
        assert_eq!(language_notice(&settings, &mode()), None);
    }

    #[test]
    fn needs_formatting_tracks_global_or_app_mode_rules() {
        let mut settings = Settings::default();
        settings.formatting.enabled = false;
        assert!(!needs_formatting(&settings));
        settings
            .app_modes
            .push(crate::settings::app_modes::AppModeRule {
                app_id_contains: Some("mail".into()),
                formatting_enabled: Some(true),
                ..Default::default()
            });
        assert!(needs_formatting(&settings));
    }
}
