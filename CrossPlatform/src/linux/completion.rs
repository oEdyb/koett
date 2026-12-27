use super::completed_text::completed_text;
use super::sketch::Keyframe;
use crate::annotation::TimedWord;
use crate::history::SaveOutcome;
use crate::settings::Settings;

/// A finished dictation after replacements, snippets and sketches, before delivery.
/// The settings warning rides along on both arms, so it shows even for silence.
#[derive(Debug, PartialEq)]
pub(super) enum PreparedCompletion {
    Silent {
        settings_warning: Option<String>,
    },
    Ready {
        text: String,
        /// What history keeps as the original, only when it differs from `text`.
        raw: Option<String>,
        sheet: Option<Vec<u8>>,
        settings_warning: Option<String>,
    },
}

/// History's original is the spoken text when sketches annotated it, otherwise the
/// engine's unformatted text (or the formatted one when there was none).
pub(super) fn prepare_completion(
    formatted: &str,
    original: Option<&str>,
    words: &[TimedWord],
    sketches: &[Keyframe],
    loaded: Result<Settings, String>,
    last_known: &Settings,
) -> PreparedCompletion {
    let (spoken, settings_warning) = completed_text(formatted, loaded, last_known);
    let (text, sheet) = super::sketch_delivery(&spoken, words, sketches);
    if super::nothing_to_deliver(&text, sheet.is_some()) {
        return PreparedCompletion::Silent { settings_warning };
    }
    let raw = if sheet.is_some() {
        spoken
    } else {
        original.unwrap_or(formatted).to_owned()
    };
    PreparedCompletion::Ready {
        raw: (text != raw).then_some(raw),
        text,
        sheet,
        settings_warning,
    }
}

/// The tray status after saving a dictation. A failed `last` copy is an error, since
/// Copy last transcript would then miss it; a fallback file alone is only a notice.
pub(super) fn save_completion_status(saved: Result<SaveOutcome, String>) -> String {
    saved
        .and_then(|outcome| {
            let last_failed = outcome.last_warning.is_some();
            let message =
                outcome.warning_with_fallback(|path| format!("Saved recovery: {}", path.display()));
            match message {
                Some(warning) if last_failed => Err(warning),
                Some(notice) => Ok(format!("@notice:{notice}")),
                None => Ok("@refresh".into()),
            }
        })
        .unwrap_or_else(|error| format!("@error:{error}. Use Copy last transcript"))
}

/// Shows the settings notice, drops silence, and caches text about to be delivered.
pub(super) fn begin_completion(
    tray: Option<&super::TrayUpdates>,
    session: u64,
    prepared: PreparedCompletion,
) -> Option<(String, Option<String>, Option<Vec<u8>>)> {
    let (PreparedCompletion::Silent { settings_warning }
    | PreparedCompletion::Ready {
        settings_warning, ..
    }) = &prepared;
    if let Some(warning) = settings_warning {
        super::update_tray_status(tray, &format!("@notice:{warning}"));
    }
    match prepared {
        PreparedCompletion::Silent { .. } => {
            crate::transcription::recovery::transcript_dropped(session, "no speech heard");
            super::update_tray_status(tray, "@silence");
            None
        }
        PreparedCompletion::Ready {
            text, raw, sheet, ..
        } => {
            super::feedback::remember_sketch(&text, sheet.as_deref());
            super::cache_completed(tray, &text);
            Some((text, raw, sheet))
        }
    }
}

pub(super) fn finish_completion(
    tray: Option<&super::TrayUpdates>,
    model: &str,
    text: &str,
    raw: Option<&str>,
    session: u64,
    outcome: super::Outcome,
) {
    let delivered = super::report_outcome(tray, outcome);
    let saved =
        crate::history::append_transcript_with_raw_resilient(model, text, raw).inspect(|outcome| {
            crate::transcription::recovery::transcript_saved_for_record(
                session,
                outcome.record_id.as_deref(),
            )
        });
    if let Err(error) = delivered {
        super::update_tray_status(tray, &format!("@error:{error}"));
    }
    super::update_tray_status(tray, &save_completion_status(saved));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replacements::Replacement;
    use std::path::PathBuf;

    fn replacing(phrase: &str, replacement: &str) -> Settings {
        Settings {
            replacements: vec![Replacement {
                phrase: phrase.into(),
                replacement: replacement.into(),
            }],
            ..Settings::default()
        }
    }

    fn ready(text: &str, raw: Option<&str>) -> PreparedCompletion {
        PreparedCompletion::Ready {
            text: text.into(),
            raw: raw.map(Into::into),
            sheet: None,
            settings_warning: None,
        }
    }

    #[test]
    fn history_keeps_the_original_only_when_the_pasted_text_differs() {
        let cases = [
            (
                "plain",
                "hello",
                None,
                Settings::default(),
                ready("hello", None),
            ),
            (
                "formatted",
                "Hello.",
                Some("hello"),
                Settings::default(),
                ready("Hello.", Some("hello")),
            ),
            (
                "replacement changed it",
                "foo",
                None,
                replacing("foo", "bar"),
                ready("bar", Some("foo")),
            ),
            (
                "emptied by a replacement",
                "um",
                Some("um"),
                replacing("um", ""),
                PreparedCompletion::Silent {
                    settings_warning: None,
                },
            ),
        ];
        for (name, formatted, original, settings, expected) in cases {
            let prepared = prepare_completion(
                formatted,
                original,
                &[],
                &[],
                Ok(settings),
                &Settings::default(),
            );
            assert_eq!(prepared, expected, "{name}");
        }
    }

    #[test]
    fn a_sketched_dictation_keeps_the_spoken_text_as_its_original() {
        use base64::Engine;
        let png = base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAABQAAAAUCAIAAAAC64paAAAALElEQVR4nGP8//8/A7mAiWydDKOaSQZMpGtBgFHNJAImUjUgg1HNJAKKAgwAnKADJa4TmNgAAAAASUVORK5CYII=").unwrap();
        let sketches = [Keyframe {
            order: 1,
            start: 0.0,
            png,
            context: None,
        }];
        let prepared = prepare_completion(
            "foo",
            Some("um foo"),
            &[],
            &sketches,
            Ok(replacing("foo", "bar")),
            &Settings::default(),
        );
        let PreparedCompletion::Ready {
            text, raw, sheet, ..
        } = prepared
        else {
            panic!("a drawing is never silence");
        };
        assert!(sheet.is_some());
        assert_ne!(text, "bar", "the text is annotated");
        assert_eq!(
            raw.as_deref(),
            Some("bar"),
            "spoken, not the engine's original"
        );
    }

    #[test]
    fn unreadable_settings_warn_even_when_nothing_is_delivered() {
        let prepared = prepare_completion(
            " ",
            None,
            &[],
            &[],
            Err("bad JSON".into()),
            &Settings::default(),
        );
        let PreparedCompletion::Silent {
            settings_warning: Some(warning),
        } = prepared
        else {
            panic!("expected a silent completion with a warning");
        };
        assert!(warning.contains("bad JSON"));
    }

    #[test]
    fn each_save_result_maps_to_one_status() {
        let saved = |fallback: Option<&str>, last_warning: Option<&str>| {
            Ok(SaveOutcome {
                fallback: fallback.map(PathBuf::from),
                last_warning: last_warning.map(Into::into),
                record_id: None,
            })
        };
        let cases = [
            (saved(None, None), "@refresh"),
            (
                saved(Some("/tmp/fallback.jsonl"), None),
                "@notice:Saved recovery: /tmp/fallback.jsonl",
            ),
            (
                saved(None, Some("last copy failed")),
                "@error:last copy failed. Use Copy last transcript",
            ),
            (
                Err("history and fallback failed".into()),
                "@error:history and fallback failed. Use Copy last transcript",
            ),
        ];
        for (saved, expected) in cases {
            assert_eq!(save_completion_status(saved), expected);
        }
    }
}
