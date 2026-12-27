use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::paths;

pub mod audio;
#[path = "history/import.rs"]
mod import;
pub mod recovery;
#[path = "history/store.rs"]
mod store;
pub use recovery::SaveOutcome;
pub use store::{
    HistoryAudio, HistoryCursor, HistoryRecord, HistoryStore, HistorySummary, TranscriptVersion,
};

#[cfg(test)]
#[path = "history/tests.rs"]
mod tests;

static NEXT_FAILED_TRANSCRIPT: AtomicU64 = AtomicU64::new(0);

pub fn append_transcript(model: &str, text: &str) -> Result<(), String> {
    append_transcript_to(
        &paths::history_database()?,
        OffsetDateTime::now_utc(),
        model,
        text,
    )
}

pub fn append_transcript_resilient(model: &str, text: &str) -> Result<SaveOutcome, String> {
    append_transcript_with_raw_resilient(model, text, None)
}

pub fn append_transcript_with_raw_resilient(
    model: &str,
    text: &str,
    raw_text: Option<&str>,
) -> Result<SaveOutcome, String> {
    if text.trim().is_empty() && raw_text.unwrap_or("").trim().is_empty() {
        return Ok(SaveOutcome::default());
    }
    recovery::persist(
        new_record(OffsetDateTime::now_utc(), model, text, raw_text)?,
        true,
    )
}

#[cfg(test)]
fn append_transcript_with_fallback_to(
    primary: &Path,
    fallback_directory: &Path,
    timestamp: OffsetDateTime,
    model: &str,
    text: &str,
) -> Result<Option<PathBuf>, String> {
    append_record_with_fallback_to(
        primary,
        fallback_directory,
        &new_record(timestamp, model, text, None)?,
    )
}

fn append_record_with_fallback_to(
    primary: &Path,
    fallback_directory: &Path,
    record: &HistoryRecord,
) -> Result<Option<PathBuf>, String> {
    if record.text.trim().is_empty() && record.raw_text.as_deref().unwrap_or("").trim().is_empty() {
        return Ok(None);
    }
    match HistoryStore::open(primary).and_then(|store| store.save(record)) {
        Ok(()) => Ok(None),
        Err(primary_error) => {
            let fallback = save_failed_transcript_to(fallback_directory, record)
                .map_err(|fallback_error| format!("the main transcript history failed: {primary_error}; the fallback also failed: {fallback_error}"))?;
            Ok(Some(fallback))
        }
    }
}

pub fn append_question_resilient(model: &str, text: &str) -> Result<Option<PathBuf>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    recovery::question_last(text)?;
    recovery::persist(
        new_record(OffsetDateTime::now_utc(), model, text, None)?,
        false,
    )
    .map(|outcome| outcome.fallback)
}

pub enum MediaRecovery {
    File(PathBuf),
    History,
}
pub fn save_media_recovery_status(model: &str, text: &str) -> Result<MediaRecovery, String> {
    let record = new_record(OffsetDateTime::now_utc(), model, text, None)?;
    match paths::failed_transcripts_directory()
        .and_then(|path| save_failed_transcript_to(&path, &record))
    {
        Ok(path) => Ok(MediaRecovery::File(path)),
        Err(_) => {
            recovery::persist(record, false)?;
            Ok(MediaRecovery::History)
        }
    }
}
pub fn save_media_recovery(model: &str, text: &str) -> Result<PathBuf, String> {
    match save_media_recovery_status(model, text)? {
        MediaRecovery::File(path) => Ok(path),
        MediaRecovery::History => {
            Err("Media transcript saved to History · Media file unavailable".into())
        }
    }
}

fn save_failed_transcript_to(directory: &Path, record: &HistoryRecord) -> Result<PathBuf, String> {
    fs::create_dir_all(directory)
        .map_err(|error| format!("could not create {}: {error}", directory.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("could not protect {}: {error}", directory.display()))?;
    }
    let timestamp =
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(record.created_at_ms) * 1_000_000)
            .map_err(|e| e.to_string())?;
    let entry = transcript_entry(record)?;
    for _ in 0..100 {
        let sequence = NEXT_FAILED_TRANSCRIPT.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(
            "Transcript-{}-{}-{sequence}.md",
            timestamp.unix_timestamp_nanos(),
            std::process::id()
        ));
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(mut file) => {
                file.write_all(entry.as_bytes())
                    .and_then(|_| file.sync_all())
                    .map_err(|error| format!("could not write {}: {error}", path.display()))?;
                #[cfg(unix)]
                fs::File::open(directory)
                    .and_then(|directory| directory.sync_all())
                    .map_err(|error| format!("could not sync {}: {error}", directory.display()))?;
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!("could not create {}: {error}", path.display()));
            }
        }
    }
    Err("could not find a unique failed-transcript filename".to_string())
}

pub fn append_transcript_to(
    path: &Path,
    timestamp: OffsetDateTime,
    model: &str,
    text: &str,
) -> Result<(), String> {
    if text.trim().is_empty() {
        return Ok(());
    }

    HistoryStore::open(path)?.save(&new_record(timestamp, model, text, None)?)
}

fn new_record(
    timestamp: OffsetDateTime,
    model: &str,
    text: &str,
    raw_text: Option<&str>,
) -> Result<HistoryRecord, String> {
    Ok(HistoryRecord {
        id: format!(
            "rust-{}-{}-{}",
            timestamp.unix_timestamp_nanos(),
            std::process::id(),
            NEXT_FAILED_TRANSCRIPT.fetch_add(1, Ordering::Relaxed)
        ),
        created_at_ms: i64::try_from(timestamp.unix_timestamp_nanos() / 1_000_000)
            .map_err(|e| e.to_string())?,
        model: model.to_owned(),
        text: text.to_owned(),
        raw_text: raw_text.map(str::to_owned),
    })
}

fn transcript_entry(record: &HistoryRecord) -> Result<String, String> {
    use base64::prelude::{BASE64_STANDARD, Engine as _};
    let timestamp =
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(record.created_at_ms) * 1_000_000)
            .map_err(|e| e.to_string())?
            .format(&Rfc3339)
            .map_err(|e| e.to_string())?;
    let body = match &record.raw_text {
        Some(raw) => format!(
            "Raw transcript:\n\n{raw}\n\nCleaned transcript:\n\n{}",
            if record.text.is_empty() {
                "(empty)"
            } else {
                &record.text
            }
        ),
        None => record.text.clone(),
    };
    Ok(format!(
        "<!-- koett-transcript:{} -->\n## {timestamp}\n\nModel: {}\n\n{body}\n\n",
        BASE64_STANDARD.encode(record.id.as_bytes()),
        record.model
    ))
}

/// Dictation totals; meeting rows are excluded. Words are space-separated runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct DictationStats {
    pub total: u64,
    pub today: u64,
    pub last_7_days: u64,
    pub total_characters: u64,
    pub median_characters: u64,
    pub total_words: u64,
    pub words_last_7_days: u64,
}

pub struct HistoryFilter<'a> {
    pub contains: Option<&'a str>,
    pub since_ms: Option<i64>,
    pub until_ms: Option<i64>,
    pub limit: usize,
}

const DICTATION: &str = "NOT (id >= 'meeting:' AND id < 'meeting;')";
const WORDS: &str = "CASE WHEN trim(text)='' THEN 0 ELSE length(trim(text))-length(replace(trim(text),' ',''))+1 END";

/// Never creates or migrates the database; a missing file is `None`.
pub fn open_read_only(path: &Path) -> Result<Option<HistoryStore>, String> {
    use rusqlite::{Connection, OpenFlags};
    if !path.exists() {
        return Ok(None);
    }
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    connection
        .busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if !(1..=3).contains(&version) {
        return Err(format!("unsupported history schema version {version}"));
    }
    Ok(Some(HistoryStore { connection }))
}

impl HistoryStore {
    pub fn dictation_stats(&self) -> Result<DictationStats, String> {
        let now = OffsetDateTime::now_utc();
        self.dictation_stats_at(
            now.to_offset(time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC)),
        )
    }

    pub fn dictation_stats_at(&self, now: OffsetDateTime) -> Result<DictationStats, String> {
        let midnight = now.replace_time(time::Time::MIDNIGHT);
        let millis = |at: OffsetDateTime| (at.unix_timestamp_nanos() / 1_000_000) as i64;
        let today = millis(midnight);
        let week = millis(midnight - time::Duration::days(6));
        let sql = format!(
            "SELECT count(*), coalesce(sum(created_at_ms >= ?1),0), coalesce(sum(created_at_ms >= ?2),0), \
             coalesce(sum(length(text)),0), coalesce(sum({WORDS}),0), \
             coalesce(sum(CASE WHEN created_at_ms >= ?2 THEN {WORDS} ELSE 0 END),0) \
             FROM transcripts WHERE {DICTATION}"
        );
        let mut stats = self
            .connection
            .query_row(&sql, rusqlite::params![today, week], |row| {
                Ok(DictationStats {
                    total: row.get::<_, i64>(0)? as u64,
                    today: row.get::<_, i64>(1)? as u64,
                    last_7_days: row.get::<_, i64>(2)? as u64,
                    total_characters: row.get::<_, i64>(3)? as u64,
                    total_words: row.get::<_, i64>(4)? as u64,
                    words_last_7_days: row.get::<_, i64>(5)? as u64,
                    median_characters: 0,
                })
            })
            .map_err(|e| e.to_string())?;
        if stats.total > 0 {
            stats.median_characters = self
                .connection
                .query_row(
                    &format!("SELECT length(text) FROM transcripts WHERE {DICTATION} ORDER BY length(text) LIMIT 1 OFFSET ?1"),
                    [((stats.total - 1) / 2) as i64],
                    |row| row.get::<_, i64>(0),
                )
                .map_err(|e| e.to_string())? as u64;
        }
        Ok(stats)
    }

    /// Newest first; `contains` is a case-insensitive substring of the text.
    pub fn find(&self, filter: &HistoryFilter) -> Result<Vec<HistoryRecord>, String> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT id,created_at_ms,model,text,raw_text FROM transcripts \
                 WHERE (?1 IS NULL OR instr(lower(text), lower(?1)) > 0) \
                 AND (?2 IS NULL OR created_at_ms >= ?2) AND (?3 IS NULL OR created_at_ms < ?3) \
                 ORDER BY created_at_ms DESC, id DESC LIMIT ?4",
            )
            .map_err(|e| e.to_string())?;
        statement
            .query_map(
                rusqlite::params![
                    filter.contains.filter(|text| !text.is_empty()),
                    filter.since_ms,
                    filter.until_ms,
                    filter.limit as i64
                ],
                |row| {
                    Ok(HistoryRecord {
                        id: row.get(0)?,
                        created_at_ms: row.get(1)?,
                        model: row.get(2)?,
                        text: row.get(3)?,
                        raw_text: row.get(4)?,
                    })
                },
            )
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod stats_tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn history_stats_count_dictations_by_day_and_skip_meetings() {
        let directory =
            std::env::temp_dir().join(format!("koett-history-stats-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let path = directory.join("History.sqlite3");
        let now = datetime!(2026-12-09 15:00 UTC);
        let store = HistoryStore::open(&path).unwrap();
        let save = |id: &str, at: OffsetDateTime, text: &str| {
            store
                .save(&HistoryRecord {
                    id: id.into(),
                    created_at_ms: (at.unix_timestamp_nanos() / 1_000_000) as i64,
                    model: "cohere".into(),
                    text: text.into(),
                    raw_text: None,
                })
                .unwrap()
        };
        save("a", now - time::Duration::hours(1), "hello there world");
        save("b", now - time::Duration::days(2), "one two");
        save("c", now - time::Duration::days(30), "old note here now");
        save(
            "meeting:x",
            now,
            "a very long meeting transcript that must not count",
        );
        drop(store);

        let store = open_read_only(&path).unwrap().unwrap();
        let stats = store.dictation_stats_at(now).unwrap();
        assert_eq!(
            stats,
            DictationStats {
                total: 3,
                today: 1,
                last_7_days: 2,
                total_characters: 17 + 7 + 17,
                median_characters: 17,
                total_words: 3 + 2 + 4,
                words_last_7_days: 5,
            }
        );
        let found = store
            .find(&HistoryFilter {
                contains: Some("TWO"),
                since_ms: None,
                until_ms: None,
                limit: 5,
            })
            .unwrap();
        assert_eq!(
            found.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["b"]
        );
        assert!(
            open_read_only(&directory.join("missing.sqlite3"))
                .unwrap()
                .is_none()
        );
        drop(store);
        fs::remove_dir_all(directory).unwrap();
    }
}
