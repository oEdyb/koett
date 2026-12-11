use crate::replacements::apply_with_snippets;
use crate::settings::Settings;

/// Runtime has restored dictionary spelling around cleanup; literal rules and snippets
/// run last. Returns the text plus a notice when settings or a snippet file failed.
pub(super) fn completed_text(
    raw: &str,
    loaded: Result<Settings, String>,
    last_known: &Settings,
) -> (String, Option<String>) {
    let (settings, mut warnings) = match &loaded {
        Ok(settings) => (settings, Vec::new()),
        Err(error) => (
            last_known,
            vec![format!(
                "Settings unavailable; using last valid replacements: {error}"
            )],
        ),
    };
    let text = apply_with_snippets(
        raw,
        &settings.replacements,
        &settings.snippets,
        |path, error| {
            warnings.push(format!(
                "Snippet file {} unreadable: {error}",
                path.display()
            ))
        },
    );
    (text, (!warnings.is_empty()).then(|| warnings.join("; ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replacements::{Snippet, SnippetExpansion};

    #[test]
    fn corrupt_settings_preserve_raw_text_and_warn() {
        let raw = "Keep Unicode: åäö 日本語";
        let (text, warning) = completed_text(raw, Err("invalid JSON".into()), &Settings::default());
        assert_eq!(text, raw);
        assert!(warning.unwrap().contains("invalid JSON"));
    }

    #[test]
    fn snippets_expand_and_missing_files_warn() {
        let settings = Settings {
            snippets: vec![
                Snippet {
                    phrase: "my sig".into(),
                    match_case: false,
                    expansion: SnippetExpansion::Text {
                        replacement: "Best, Olle".into(),
                    },
                },
                Snippet {
                    phrase: "the brief".into(),
                    match_case: false,
                    expansion: SnippetExpansion::File {
                        file_path: "/nonexistent/koett-snippet.md".into(),
                    },
                },
            ],
            ..Settings::default()
        };
        let (text, warning) =
            completed_text("my sig and the brief", Ok(settings), &Settings::default());
        assert!(text.contains("Best, Olle"), "{text}");
        assert!(warning.unwrap().contains("koett-snippet.md"));
    }
}
