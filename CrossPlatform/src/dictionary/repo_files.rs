use std::borrow::Cow;
use std::collections::{HashMap, hash_map::Entry};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CACHE_TTL: Duration = Duration::from_secs(30);
const BARE_EXTENSIONS: &[&str] = &[
    "cpp", "css", "csv", "html", "js", "json", "jsx", "md", "py", "rs", "sql", "toml", "ts", "tsx",
    "xml", "yaml", "yml",
];

static CACHE: Mutex<Option<CachedRepo>> = Mutex::new(None);

struct CachedRepo {
    root: PathBuf,
    loaded_at: Instant,
    index: Arc<FileIndex>,
}

/// Turn unique file references in dictation into Git's repository-relative paths.
/// The caller supplies the Git worktree root. Other directories have no matches.
pub fn tag<'a>(repo_root: &Path, text: &'a str) -> io::Result<Cow<'a, str>> {
    if text.trim().is_empty() || !repo_root.join(".git").try_exists()? {
        return Ok(Cow::Borrowed(text));
    }
    let root = repo_root.canonicalize()?;
    let cached = CACHE
        .lock()
        .map_err(|error| io::Error::other(error.to_string()))?
        .as_ref()
        .filter(|repo| repo.root == root && repo.loaded_at.elapsed() < CACHE_TTL)
        .map(|repo| Arc::clone(&repo.index));
    if let Some(index) = cached {
        return Ok(index.tag(text));
    }

    let index = Arc::new(FileIndex::load(&root)?);
    *CACHE
        .lock()
        .map_err(|error| io::Error::other(error.to_string()))? = Some(CachedRepo {
        root,
        loaded_at: Instant::now(),
        index: Arc::clone(&index),
    });
    Ok(index.tag(text))
}

#[derive(Default)]
struct FileIndex {
    paths: Vec<String>,
    aliases: HashMap<Vec<String>, Option<usize>>,
    max_alias_words: usize,
}

impl FileIndex {
    fn load(root: &Path) -> io::Result<Self> {
        let output = Command::new("git")
            .current_dir(root)
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_INDEX_FILE")
            .args([
                "--git-dir=.git",
                "--work-tree=.",
                "-c",
                "core.fsmonitor=false",
                "ls-files",
                "--deduplicate",
                "-z",
            ])
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other(format!(
                "git ls-files in {} failed ({}): {}",
                root.display(),
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        let paths = std::str::from_utf8(&output.stdout).map_err(io::Error::other)?;
        Ok(Self::from_paths(paths.split_terminator('\0')))
    }

    fn from_paths<'a>(paths: impl IntoIterator<Item = &'a str>) -> Self {
        let mut index = Self::default();
        for path in paths {
            let (directories, name) = path.rsplit_once('/').unwrap_or(("", path));
            let id = index.paths.len();
            index.paths.push(path.to_owned());
            if !directories.is_empty() {
                index.insert(id, words(path));
            }
            let Some((stem, extension)) = name.rsplit_once('.') else {
                continue;
            };
            if stem.is_empty() || extension.is_empty() {
                continue;
            }

            let parent = directories.rsplit('/').next().unwrap_or_default();
            let parent_words = spoken_words(parent);
            let extension = extension.to_lowercase();
            let written = words(name);
            index.insert_with_parent(id, &parent_words, written);

            let natural = spoken_words(stem);
            if natural.is_empty() {
                continue;
            }
            for mut stem_words in [words(stem), natural] {
                if BARE_EXTENSIONS.contains(&extension.as_str()) {
                    let mut bare = stem_words.clone();
                    bare.push(extension.clone());
                    index.insert_with_parent(id, &parent_words, bare);
                }
                stem_words.extend([String::from("dot"), extension.clone()]);
                index.insert_with_parent(id, &parent_words, stem_words);
            }
        }
        index
    }

    fn insert_with_parent(&mut self, id: usize, parent: &[String], alias: Vec<String>) {
        if !parent.is_empty() {
            let mut qualified = parent.to_vec();
            qualified.extend_from_slice(&alias);
            self.insert(id, qualified);
        }
        self.insert(id, alias);
    }

    fn insert(&mut self, id: usize, key: Vec<String>) {
        self.max_alias_words = self.max_alias_words.max(key.len());
        match self.aliases.entry(key) {
            Entry::Vacant(alias) => {
                alias.insert(Some(id));
            }
            Entry::Occupied(mut alias) if *alias.get() != Some(id) => {
                alias.insert(None);
            }
            Entry::Occupied(_) => {}
        }
    }

    fn tag<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let mut spans = Vec::new();
        let mut keys = Vec::new();
        let mut offset = 0;
        for chunk in text.split_inclusive(char::is_whitespace) {
            let start = offset;
            offset += chunk.len();
            let word = chunk.trim_end();
            if word.is_empty() {
                continue;
            }
            let inner = word.trim_start_matches(['"', '\'', '`', '(', '[', '{', '<', '“', '‘']);
            let start = start + word.len() - inner.len();
            let inner = inner.trim_end_matches([
                '"', '\'', '`', ')', ']', '}', '>', '”', '’', ',', '.', ':', ';', '!', '?',
            ]);
            spans.push(start..start + inner.len());
            keys.push(inner.to_lowercase());
        }

        let mut output = String::new();
        let mut copied = 0;
        let mut first = 0;
        while first < keys.len() {
            let mut end = first + 1;
            while end < keys.len()
                && end - first < self.max_alias_words
                && text[spans[end - 1].end..spans[end].start]
                    .chars()
                    .all(|ch| matches!(ch, ' ' | '\t'))
            {
                end += 1;
            }
            let found = (first + 1..=end)
                .rev()
                .find_map(|end| self.aliases.get(&keys[first..end]).map(|id| (end, *id)));
            let Some((end, id)) = found else {
                first += 1;
                continue;
            };
            let start = spans[first].start;
            first = end;
            let Some(id) = id else {
                continue;
            };
            let end = spans[end - 1].end;
            let path = &self.paths[id];
            if text[start..end] != *path {
                output.push_str(&text[copied..start]);
                output.push_str(path);
                copied = end;
            }
        }
        if copied == 0 {
            Cow::Borrowed(text)
        } else {
            output.push_str(&text[copied..]);
            Cow::Owned(output)
        }
    }
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_lowercase).collect()
}

fn spoken_words(text: &str) -> Vec<String> {
    text.split(|ch: char| ch.is_whitespace() || matches!(ch, '-' | '_' | '.'))
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index() -> FileIndex {
        FileIndex::from_paths([
            "CrossPlatform/src/dictionary/mod.rs",
            "CrossPlatform/src/assistant/mod.rs",
            "CrossPlatform/src/runtime.rs",
            "CrossPlatform/src/transcription/cohere.rs",
            "docs/feature-parity.md",
            "fixtures/settings.json",
            "fixtures/runtime.error",
        ])
    }

    #[test]
    fn exact_names_and_paths() {
        assert_eq!(
            index().tag("Open (Cohere.rs), docs/feature-parity.md, and settings.json."),
            "Open (CrossPlatform/src/transcription/cohere.rs), docs/feature-parity.md, and fixtures/settings.json."
        );
    }

    #[test]
    fn spoken_names_with_or_without_dot() {
        assert_eq!(
            index().tag("Compare runtime rs, cohere dot rs, and settings dot json."),
            "Compare CrossPlatform/src/runtime.rs, CrossPlatform/src/transcription/cohere.rs, and fixtures/settings.json."
        );
    }

    #[test]
    fn spoken_multiword_stem() {
        assert_eq!(
            index().tag("Read feature parity dot md."),
            "Read docs/feature-parity.md."
        );
    }

    #[test]
    fn ambiguous_basename_stays_as_spoken() {
        assert_eq!(
            index().tag("Use mod dot rs, mod rs, or mod.rs."),
            "Use mod dot rs, mod rs, or mod.rs."
        );
        let index = FileIndex::from_paths(["mod.rs", "dictionary/mod.rs"]);
        assert_eq!(index.tag("mod.rs"), "mod.rs");
        assert_eq!(index.tag("mod dot rs"), "mod dot rs");
    }

    #[test]
    fn parent_or_full_path_resolves_ambiguous_names() {
        assert_eq!(
            index().tag("Use dictionary mod dot rs and assistant mod.rs."),
            "Use CrossPlatform/src/dictionary/mod.rs and CrossPlatform/src/assistant/mod.rs."
        );
        assert!(matches!(
            index().tag("CrossPlatform/src/dictionary/mod.rs"),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn normal_text_and_unknown_paths_stay_unchanged() {
        let text = "I have a runtime error. Check runtime, rs. Ignore other/cohere.rs and cohere.\nDot rs is separate.";
        assert!(matches!(index().tag(text), Cow::Borrowed(_)));
    }

    #[test]
    fn non_repository_directory_leaves_text_unchanged() {
        let subdirectory = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        assert!(matches!(
            tag(&subdirectory, "cohere dot rs"),
            Ok(Cow::Borrowed("cohere dot rs"))
        ));
    }
}
