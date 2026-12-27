//! The sentences Koett has heard, read from its database. Never written.

use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

use rusqlite::{Connection, OpenFlags, Row};
use serde::Deserialize;

use crate::palette::Moment;
use crate::transcribed;

#[derive(Clone, Debug, PartialEq)]
pub struct Sentence {
    pub id: String,
    pub when: String,
    /// The file it was heard in; empty for what was said to Koett.
    pub title: String,
    pub text: String,
    pub has_audio: bool,
    pub version_count: usize,
}

pub struct History {
    db: Connection,
    fixes: Vec<Fix>,
    has_audio_table: bool,
    has_versions_table: bool,
}

/// A sentence put right with "Fix a word"; the database keeps what was first heard.
#[derive(Deserialize)]
struct Fix {
    id: String,
    corrected: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Fixes {
    entries: Vec<Fix>,
}

pub fn data(name: &str) -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"));
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(home)?;
    Some(data.join("koett").join(name))
}

/// When a sentence was last put right.
pub fn corrected_at() -> Option<SystemTime> {
    fs::metadata(data(FIXES)?).and_then(|m| m.modified()).ok()
}

fn fixes() -> Vec<Fix> {
    let Some(bytes) = data(FIXES).and_then(|path| fs::read(path).ok()) else {
        return Vec::new();
    };
    let fixes: Fixes = serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        eprintln!("Koett: cannot read {FIXES}: {e}");
        Fixes::default()
    });
    fixes.entries
}

#[derive(Clone, Debug, PartialEq)]
pub struct Now {
    pub weekday: usize,
    pub date: String,
    pub moment: Moment,
}

/// One past day, told by the sentences said on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Day {
    pub date: String,
    pub weekday: usize,
    pub month: usize,
    pub day: u32,
    /// The minute in the middle of that day's talking; its sky is the day's sky.
    pub moment: Moment,
    pub count: usize,
    /// When something was said (minute of the day), and about how many words.
    pub talk: Vec<(i32, u32)>,
    /// The words that set this day apart.
    pub about: String,
    /// The last sentences said, oldest first.
    pub last: Vec<(String, String)>,
}

impl Day {
    /// "Fri 11"
    pub fn short(&self) -> String {
        format!("{} {}", &WEEKDAYS[self.weekday][..3], self.day)
    }

    /// "11 December"
    pub fn long(&self) -> String {
        format!("{} {}", self.day, MONTHS[self.month])
    }
}

pub const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
pub const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

const FIXES: &str = "Corrections.json";
const SEARCH_LIMIT: i64 = 80;
/// Sentences one postcard draws as mountains.
pub const DAY_RIDGES: usize = 11;
const RIDGE_CHARS: usize = 600;

impl History {
    pub fn open() -> rusqlite::Result<Self> {
        let path = data("History.sqlite3").unwrap_or_default();
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(std::time::Duration::from_millis(500))?;
        Self::from_connection(db, fixes())
    }

    fn from_connection(db: Connection, fixes: Vec<Fix>) -> rusqlite::Result<Self> {
        transcribed::join(&db)?;
        let has_audio_table = has_table(&db, "transcript_audio");
        let has_versions_table = has_table(&db, "transcript_versions");
        Ok(Self {
            db,
            fixes,
            has_audio_table,
            has_versions_table,
        })
    }

    /// Changes whenever another process saves or deletes a sentence.
    pub fn version(&self) -> rusqlite::Result<i64> {
        self.db.query_row("PRAGMA data_version", [], |r| r.get(0))
    }

    pub fn day(&self, date: &str) -> rusqlite::Result<Vec<Sentence>> {
        let mut q = self.db.prepare_cached(
            "SELECT id, strftime('%H:%M', created_at_ms / 1000, 'unixepoch', 'localtime'), title, text
             FROM heard
             WHERE created_at_ms >= strftime('%s', ?1, 'utc') * 1000
               AND created_at_ms < strftime('%s', ?1, '+1 day', 'utc') * 1000
             ORDER BY created_at_ms, id",
        )?;
        self.fixed(q.query_map([date], sentence)?)
    }

    /// Every sentence holding `words`, from any day, oldest first.
    pub fn search(&self, words: &str, today: &str) -> rusqlite::Result<Vec<Sentence>> {
        let mut q = self.db.prepare_cached(
            "SELECT id,
                    CASE WHEN date(created_at_ms / 1000, 'unixepoch', 'localtime') = ?3
                         THEN strftime('%H:%M', created_at_ms / 1000, 'unixepoch', 'localtime')
                         ELSE date(created_at_ms / 1000, 'unixepoch', 'localtime') END,
                    title, text
             FROM heard
             WHERE CASE WHEN id IN (SELECT value FROM json_each(?4)) THEN id IN (SELECT value FROM json_each(?5))
                   ELSE instr(lower(text), lower(?1)) > 0 END
                OR instr(lower(title), lower(?1)) > 0
             ORDER BY created_at_ms DESC, id DESC LIMIT ?2",
        )?;
        let ids = |fixes: &mut dyn Iterator<Item = &Fix>| {
            serde_json::json!(fixes.map(|f| f.id.as_str()).collect::<Vec<_>>()).to_string()
        };
        let wanted = words.to_lowercase();
        let all = ids(&mut self.fixes.iter());
        let holding = ids(&mut self
            .fixes
            .iter()
            .filter(|f| f.corrected.to_lowercase().contains(&wanted)));
        let mut found =
            self.fixed(q.query_map((words, SEARCH_LIMIT, today, all, holding), sentence)?)?;
        found.iter_mut().for_each(|s| s.when = short_date(&s.when));
        found.reverse();
        Ok(found)
    }

    /// The newest `count` sentences from any day, newest first.
    pub fn newest(&self, count: usize) -> rusqlite::Result<Vec<Sentence>> {
        let mut q = self.db.prepare_cached(
            "SELECT id, '', title, text FROM heard ORDER BY created_at_ms DESC, id DESC LIMIT ?1",
        )?;
        self.fixed(q.query_map([count as i64], sentence)?)
    }

    /// The sentences as they read once put right, with audio/version metadata.
    fn fixed(
        &self,
        rows: impl Iterator<Item = rusqlite::Result<Sentence>>,
    ) -> rusqlite::Result<Vec<Sentence>> {
        rows.map(|row| {
            let mut row = row?;
            if let Some(fix) = self.fixes.iter().find(|f| f.id == row.id) {
                row.text.clone_from(&fix.corrected);
            }
            if self.has_audio_table {
                row.has_audio = self
                    .db
                    .prepare_cached(
                        "SELECT EXISTS(SELECT 1 FROM main.transcript_audio WHERE transcript_id = ?1)",
                    )?
                    .query_row([&row.id], |r| r.get::<_, i64>(0))
                    .unwrap_or(0)
                    != 0;
            }
            if self.has_versions_table {
                row.version_count = self
                    .db
                    .prepare_cached(
                        "SELECT count(*) FROM main.transcript_versions WHERE transcript_id = ?1",
                    )?
                    .query_row([&row.id], |r| r.get::<_, i64>(0))
                    .unwrap_or(0)
                    .max(0) as usize;
            }
            Ok(row)
        })
        .collect()
    }

    /// Every day with something said on it, newest first.
    pub fn days(&self) -> rusqlite::Result<Vec<Day>> {
        let mut q = self.db.prepare_cached(
            "SELECT date(t, 'unixepoch', 'localtime') AS d,
                    CAST(strftime('%w', t, 'unixepoch', 'localtime') AS INTEGER),
                    CAST(strftime('%j', t, 'unixepoch', 'localtime') AS INTEGER),
                    CAST(strftime('%H', t, 'unixepoch', 'localtime') * 60 + strftime('%M', t, 'unixepoch', 'localtime') AS INTEGER),
                    CAST((strftime('%s', t, 'unixepoch', 'localtime') - t) / 60 AS INTEGER),
                    t, id, substr(text, 1, ?1), length(text) / 6 + 1
             FROM (SELECT created_at_ms / 1000 AS t, id, text FROM heard)
             ORDER BY t, id",
        )?;
        let mut days: Vec<(Day, Vec<Moment>)> = Vec::new();
        let mut rows = q.query([RIDGE_CHARS as i64])?;
        while let Some(r) = rows.next()? {
            let date: String = r.get(0)?;
            if days.last().is_none_or(|(d, _)| d.date != date) {
                let number = |i: usize| {
                    date.split('-')
                        .nth(i)
                        .and_then(|v| v.parse::<u32>().ok())
                        .unwrap_or(1)
                };
                days.push((
                    Day {
                        weekday: r.get::<_, i64>(1)?.clamp(0, 6) as usize,
                        month: (number(1).clamp(1, 12) - 1) as usize,
                        day: number(2),
                        moment: Moment {
                            day_of_year: 1,
                            minute: 0,
                            utc_offset_minutes: 0,
                            unix: 0,
                        },
                        count: 0,
                        talk: Vec::new(),
                        about: String::new(),
                        last: Vec::new(),
                        date,
                    },
                    Vec::new(),
                ));
            }
            let Some((day, moments)) = days.last_mut() else {
                continue;
            };
            moments.push(Moment {
                day_of_year: r.get(2)?,
                minute: r.get(3)?,
                utc_offset_minutes: r.get(4)?,
                unix: r.get(5)?,
            });
            day.count += 1;
            day.talk.push((r.get(3)?, r.get(8)?));
            if day.last.len() == DAY_RIDGES {
                day.last.remove(0);
            }
            day.last.push((r.get(6)?, r.get(7)?));
        }
        Ok(days
            .into_iter()
            .rev()
            .map(|(day, moments)| Day {
                moment: moments[moments.len() / 2],
                ..day
            })
            .collect())
    }

    pub fn now() -> rusqlite::Result<Now> {
        let db = Connection::open_in_memory()?;
        db.query_row(
            "SELECT strftime('%w','now','localtime'), date('now','localtime'), strftime('%j','now','localtime'),
                    strftime('%H','now','localtime') * 60 + strftime('%M','now','localtime'),
                    (strftime('%s','now','localtime') - strftime('%s','now')) / 60, strftime('%s','now')",
            [],
            |r| {
                let int = |i: usize| r.get::<_, String>(i).map(|s| s.parse::<i64>().unwrap_or(0));
                Ok(Now {
                    weekday: int(0)? as usize,
                    date: r.get(1)?,
                    moment: Moment {
                        day_of_year: int(2)? as i32,
                        minute: r.get(3)?,
                        utc_offset_minutes: r.get(4)?,
                        unix: int(5)?,
                    },
                })
            },
        )
    }
}

fn has_table(db: &Connection, name: &str) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0)
        != 0
}

fn sentence(r: &Row) -> rusqlite::Result<Sentence> {
    Ok(Sentence {
        id: r.get(0)?,
        when: r.get(1)?,
        title: r.get(2)?,
        text: r.get(3)?,
        has_audio: false,
        version_count: 0,
    })
}

/// "2026-12-09" as "9 Dec"; a time of day stays as it is.
fn short_date(when: &str) -> String {
    let mut parts = when.split('-');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(_), Some(month), Some(day)) => {
            let name = month
                .parse::<usize>()
                .ok()
                .and_then(|m| MONTHS.get(m.wrapping_sub(1)));
            format!(
                "{} {}",
                day.trim_start_matches('0'),
                name.map_or("", |n| &n[..3])
            )
        }
        _ => when.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_date_should_name_the_month_and_keep_times() {
        assert_eq!(
            (short_date("2026-12-09"), short_date("14:05")),
            ("9 Dec".into(), "14:05".into())
        );
    }

    #[test]
    fn older_databases_without_audio_or_version_tables_still_load() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE transcripts (
                id TEXT PRIMARY KEY NOT NULL,
                created_at_ms INTEGER NOT NULL,
                model TEXT NOT NULL,
                text TEXT NOT NULL,
                raw_text TEXT
            );
            INSERT INTO transcripts VALUES ('s1', 1700000000000, 'parakeet', 'hello world', NULL);",
        )
        .unwrap();
        let history = History::from_connection(db, Vec::new()).unwrap();
        history.db.execute("DELETE FROM transcribed", []).unwrap();
        let rows = history.newest(5).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "s1");
        assert!(!rows[0].has_audio);
        assert_eq!(rows[0].version_count, 0);
    }

    #[test]
    fn v3_databases_report_has_audio_and_version_counts() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE transcripts (
                id TEXT PRIMARY KEY NOT NULL,
                created_at_ms INTEGER NOT NULL,
                model TEXT NOT NULL,
                text TEXT NOT NULL,
                raw_text TEXT
            );
            CREATE TABLE transcript_audio (
                transcript_id TEXT PRIMARY KEY NOT NULL,
                audio_path TEXT NOT NULL,
                duration_ms INTEGER NOT NULL DEFAULT 0,
                byte_size INTEGER NOT NULL DEFAULT 0,
                created_at_ms INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE transcript_versions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                transcript_id TEXT NOT NULL,
                model TEXT NOT NULL,
                text TEXT NOT NULL,
                raw_text TEXT,
                asr_ms INTEGER NOT NULL DEFAULT 0,
                created_at_ms INTEGER NOT NULL
            );
            INSERT INTO transcripts VALUES ('s1', 1700000000000, 'cohere', 'updated', NULL);
            INSERT INTO transcripts VALUES ('s2', 1700000001000, 'parakeet', 'plain', NULL);
            INSERT INTO transcript_audio VALUES ('s1', '/tmp/s1.wav', 1000, 32044, 1700000000000);
            INSERT INTO transcript_versions(transcript_id, model, text, raw_text, asr_ms, created_at_ms)
                VALUES ('s1', 'parakeet', 'original', NULL, 0, 1700000000000),
                       ('s1', 'cohere', 'updated', NULL, 320, 1700000005000);",
        )
        .unwrap();
        let history = History::from_connection(db, Vec::new()).unwrap();
        history.db.execute("DELETE FROM transcribed", []).unwrap();
        let rows = history.newest(5).unwrap();
        let s2 = rows.iter().find(|r| r.id == "s2").unwrap();
        let s1 = rows.iter().find(|r| r.id == "s1").unwrap();
        assert!(!s2.has_audio);
        assert_eq!(s2.version_count, 0);
        assert!(s1.has_audio);
        assert_eq!(s1.version_count, 2);
    }
}
