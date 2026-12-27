//! The words from "Transcribe a file", which Koett keeps as one file each beside its database.

use std::fs;
use std::path::Path;

use rusqlite::Connection;
use serde::Deserialize;

const FOLDER: &str = "Media Transcripts";

#[derive(Default, Deserialize)]
#[serde(default)]
struct About {
    title: String,
    source: String,
}

/// Puts them beside the spoken sentences: `heard` is everything, whichever way it was heard.
pub fn join(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "PRAGMA temp_store = MEMORY;
         CREATE TEMP TABLE transcribed(id TEXT, created_at_ms INTEGER, title TEXT, text TEXT);
         CREATE TEMP VIEW heard AS
             SELECT id, created_at_ms, '' AS title, text FROM main.transcripts
             UNION ALL SELECT id, created_at_ms, title, text FROM transcribed;",
    )?;
    let mut add = db.prepare("INSERT INTO transcribed VALUES (?1, ?2, ?3, ?4)")?;
    for (name, path) in files() {
        let Some(at) = written_at(&name) else {
            continue;
        };
        let all = fs::read_to_string(path).unwrap_or_default();
        let Some((title, text)) = read(&all) else {
            continue;
        };
        add.execute((name, at, title, text))?;
    }
    Ok(())
}

/// Changes whenever one is added, finished or deleted.
pub fn version() -> (usize, u64) {
    files()
        .filter_map(|(_, path)| fs::metadata(path).ok())
        .fold((0, 0), |(count, bytes), m| (count + 1, bytes + m.len()))
}

fn files() -> impl Iterator<Item = (String, std::path::PathBuf)> {
    let folder = crate::history::data(FOLDER).and_then(|path| fs::read_dir(path).ok());
    folder
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| Some((f.file_name().into_string().ok()?, f.path())))
}

/// "Media-<nanoseconds>-<process>.md" in milliseconds.
fn written_at(name: &str) -> Option<i64> {
    let nanoseconds: i128 = name
        .strip_prefix("Media-")?
        .strip_suffix(".md")?
        .split('-')
        .next()?
        .parse()
        .ok()?;
    i64::try_from(nanoseconds / 1_000_000).ok()
}

fn read(all: &str) -> Option<(String, &str)> {
    let (about, text) = all.split_once("\n\n")?;
    let about: About = serde_json::from_str(about).unwrap_or_default();
    let source = Path::new(&about.source);
    let name = source.is_absolute().then(|| source.file_name()).flatten();
    let text = text.trim();
    (!text.is_empty()).then(|| {
        (
            name.map_or(about.title, |n| n.to_string_lossy().into_owned()),
            text,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_should_name_a_file_by_its_file_and_a_link_by_its_title() {
        let file = "{\"title\":\"talk\",\"source\":\"/home/me/talk.mp3\"}\n\nHello.\n\nAgain.";
        assert_eq!(read(file), Some(("talk.mp3".into(), "Hello.\n\nAgain.")));
        assert_eq!(
            read("{\"title\":\"A talk\",\"source\":\"https://a.b/c\"}\n\nHi"),
            Some(("A talk".into(), "Hi"))
        );
        assert_eq!(read("{\"title\":\"half writ"), None);
    }

    #[test]
    fn written_at_should_read_the_time_in_the_name() {
        assert_eq!(
            written_at("Media-1794065538236714105-520481.md"),
            Some(1_794_065_538_236)
        );
        assert_eq!(written_at("notes.md"), None);
    }
}
