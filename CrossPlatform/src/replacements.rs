use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const MAX_SNIPPET_BYTES: u64 = 64 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Replacement {
    pub phrase: String,
    pub replacement: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "SnippetFields")]
pub struct Snippet {
    pub phrase: String,
    pub match_case: bool,
    #[serde(flatten)]
    pub expansion: SnippetExpansion,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum SnippetExpansion {
    File { file_path: PathBuf },
    Text { replacement: String },
}

#[derive(Deserialize)]
struct SnippetFields {
    phrase: String,
    #[serde(default)]
    match_case: bool,
    replacement: Option<String>,
    file_path: Option<PathBuf>,
}

impl TryFrom<SnippetFields> for Snippet {
    type Error = &'static str;

    fn try_from(fields: SnippetFields) -> Result<Self, Self::Error> {
        let expansion = match (fields.replacement, fields.file_path) {
            (Some(replacement), None) => SnippetExpansion::Text { replacement },
            (None, Some(file_path)) => SnippetExpansion::File { file_path },
            _ => return Err("a snippet needs exactly one of replacement or file_path"),
        };
        Ok(Self {
            phrase: fields.phrase,
            match_case: fields.match_case,
            expansion,
        })
    }
}

pub fn apply(text: &str, rules: &[Replacement]) -> String {
    apply_with_snippets(text, rules, &[], |_, _| {})
}

/// Matches the longest original phrase at each position. Equal matches use
/// replacement order followed by snippet order. Inserted text is never scanned.
pub fn apply_with_snippets(
    text: &str,
    replacements: &[Replacement],
    snippets: &[Snippet],
    mut on_file_error: impl FnMut(&Path, &io::Error),
) -> String {
    if replacements.is_empty() && snippets.is_empty() {
        return text.to_owned();
    }

    let rules = replacements
        .iter()
        .map(|rule| (rule.phrase.as_str(), true, rule.replacement.as_str(), None))
        .chain(snippets.iter().map(|snippet| {
            let (replacement, path) = match &snippet.expansion {
                SnippetExpansion::File { file_path } => ("", Some(file_path.as_path())),
                SnippetExpansion::Text { replacement } => (replacement.as_str(), None),
            };
            (
                snippet.phrase.as_str(),
                snippet.match_case,
                replacement,
                path,
            )
        }));
    let mut output = String::with_capacity(text.len());
    let mut offset = 0;
    while let Some(ch) = text[offset..].chars().next() {
        let matched = rules
            .clone()
            .enumerate()
            .filter_map(|(index, (phrase, match_case, replacement, path))| {
                let end = match_end(text, offset, phrase, match_case)?;
                Some((end, std::cmp::Reverse(index), replacement, path))
            })
            .max_by_key(|&(end, index, _, _)| (end, index));
        match matched {
            Some((end, _, _, Some(path))) => {
                match read_snippet_file(path) {
                    Ok(expansion) => output.push_str(&expansion),
                    Err(error) => {
                        output.push_str(&text[offset..end]);
                        on_file_error(path, &error);
                    }
                }
                offset = end;
            }
            Some((end, _, replacement, None)) => {
                output.push_str(replacement);
                offset = end;
            }
            None => {
                output.push(ch);
                offset += ch.len_utf8();
            }
        }
    }
    output
}

fn match_end(text: &str, start: usize, phrase: &str, match_case: bool) -> Option<usize> {
    let first = phrase.chars().next()?;
    if word(first) && text[..start].chars().next_back().is_some_and(word) {
        return None;
    }

    let rest = &text[start..];
    let mut chars = rest.chars();
    let remaining = if match_case {
        rest.strip_prefix(phrase)?
    } else {
        for expected in phrase.chars() {
            if !chars.next()?.to_lowercase().eq(expected.to_lowercase()) {
                return None;
            }
        }
        chars.as_str()
    };
    if phrase.chars().next_back().is_some_and(word) && remaining.chars().next().is_some_and(word) {
        return None;
    }
    Some(text.len() - remaining.len())
}

fn word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ('\u{0300}'..='\u{036f}').contains(&ch)
}

fn read_snippet_file(path: &Path) -> io::Result<String> {
    fn check_file(metadata: fs::Metadata) -> io::Result<()> {
        if !metadata.is_file() || metadata.len() > MAX_SNIPPET_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a regular file of at most 64 KiB",
            ));
        }
        Ok(())
    }

    check_file(fs::metadata(path)?)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    check_file(file.metadata()?)?;
    let mut bytes = Vec::new();
    let mut bounded = file.take(MAX_SNIPPET_BYTES + 1);
    bounded.read_to_end(&mut bytes)?;
    if bounded.limit() == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "snippet grew beyond 64 KiB",
        ));
    }
    String::from_utf8(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rule(a: &str, b: &str) -> Replacement {
        Replacement {
            phrase: a.into(),
            replacement: b.into(),
        }
    }

    #[test]
    fn longest_original_phrase_wins_without_cascades() {
        assert_eq!(
            apply(
                "New York York",
                &[
                    rule("New", "old"),
                    rule("New York", "York"),
                    rule("York", "Y")
                ]
            ),
            "York Y"
        );
    }

    #[test]
    fn legacy_json_keeps_case_and_word_boundaries() {
        let rule = serde_json::from_str(r#"{"phrase":"ö","replacement":"YES"}"#).unwrap();
        assert_eq!(apply("ö öl Ö ö_ ö\u{301}", &[rule]), "YES öl Ö ö_ ö\u{301}");
    }

    #[test]
    fn equal_phrases_use_first_rule() {
        assert_eq!(apply("a", &[rule("a", "1"), rule("a", "2")]), "1");
    }

    #[test]
    fn spoken_snippets_can_match_case_and_expand_across_lines() {
        let snippets = serde_json::from_str::<Vec<Snippet>>(
            r#"[
                {"phrase":"säg hej","replacement":"HEJ\nthere"},
                {"phrase":"Hej","replacement":"Hello","match_case":true}
            ]"#,
        )
        .unwrap();
        let failures = |_: &Path, _: &io::Error| panic!("inline snippet read a file");
        assert_eq!(
            apply_with_snippets(
                "SÄG HEJ, Hej hej HEJ, säg hejsan.",
                &[rule("HEJ", "Hi")],
                &snippets,
                failures
            ),
            "HEJ\nthere, Hello hej Hi, säg hejsan."
        );
    }

    #[test]
    fn snippet_configuration_requires_one_expansion_source() {
        for invalid in [
            r#"{"phrase":"hello"}"#,
            r#"{"phrase":"hello","replacement":"hi","file_path":"hello.txt"}"#,
        ] {
            assert!(serde_json::from_str::<Snippet>(invalid).is_err());
        }
    }

    #[test]
    fn file_expansion_preserves_input_when_the_file_cannot_be_read() {
        let path = std::env::temp_dir().join(format!(
            "koett-snippet-{}-{}.md",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let snippet = serde_json::from_value::<Snippet>(serde_json::json!({
            "phrase": "diverge prompt",
            "file_path": path,
        }))
        .unwrap();
        let mut errors = Vec::new();
        let mut expand = || {
            apply_with_snippets(
                "Diverge Prompt.",
                &[],
                std::slice::from_ref(&snippet),
                |failed, error| {
                    assert_eq!(failed, path);
                    errors.push(error.kind());
                },
            )
        };
        fs::write(&path, "First line\nSecond line\n").unwrap();
        assert_eq!(expand(), "First line\nSecond line\n.");
        fs::write(&path, vec![b'a'; 64 * 1024 + 1]).unwrap();
        assert_eq!(expand(), "Diverge Prompt.");
        fs::write(&path, [0xff]).unwrap();
        assert_eq!(expand(), "Diverge Prompt.");
        fs::remove_file(&path).unwrap();
        assert_eq!(expand(), "Diverge Prompt.");
        assert_eq!(
            errors,
            [
                io::ErrorKind::InvalidData,
                io::ErrorKind::InvalidData,
                io::ErrorKind::NotFound
            ]
        );
    }
}
