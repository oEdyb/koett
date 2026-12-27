use crate::paths;
#[cfg(target_os = "linux")]
use rusqlite::OpenFlags;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fs::{self, OpenOptions},
    path::Path,
    time::Duration,
};
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct HistoryRecord {
    pub id: String,
    pub created_at_ms: i64,
    pub model: String,
    pub text: String,
    pub raw_text: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct HistoryAudio {
    pub transcript_id: String,
    pub audio_path: String,
    pub duration_ms: i64,
    pub byte_size: i64,
    pub created_at_ms: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct TranscriptVersion {
    pub id: i64,
    pub transcript_id: String,
    pub model: String,
    pub text: String,
    pub raw_text: Option<String>,
    pub asr_ms: i64,
    pub created_at_ms: i64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistorySummary {
    pub id: String,
    pub created_at_ms: i64,
    pub model: String,
    pub preview: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryCursor {
    pub created_at_ms: i64,
    pub id: String,
}
pub struct HistoryStore {
    pub(super) connection: Connection,
}
pub(super) fn error(error: impl std::fmt::Display) -> String {
    error.to_string()
}
impl HistoryStore {
    #[cfg(target_os = "linux")]
    pub(crate) fn open_read_only(path: &Path) -> Result<Option<Self>, String> {
        match fs::metadata(path) {
            Ok(_) => {}
            Err(issue) if issue.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(issue) => return Err(error(issue)),
        }
        let connection =
            Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(error)?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(error)?;
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(error)?;
        if version > 3 {
            return Err(format!("unsupported history schema version {version}"));
        }
        Ok(Some(Self { connection }))
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
            && !parent.exists()
        {
            fs::create_dir_all(parent).map_err(error)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).map_err(error)?;
            }
        }
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(path).map_err(error)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(error)?;
        }
        drop(file);
        let connection = Connection::open(path).map_err(error)?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(error)?;
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(error)?;
        if version > 3 {
            return Err(format!("unsupported history schema version {version}"));
        }
        connection.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; PRAGMA temp_store=MEMORY; PRAGMA cache_size=-4096;").map_err(error)?;
        if version < 3 {
            let transaction = connection.unchecked_transaction().map_err(error)?;
            transaction
                .execute_batch(include_str!(
                    "../../../Sources/Koett/Resources/History/schema.sql"
                ))
                .map_err(error)?;
            if version == 1 {
                // Earlier schemas did not track provenance. Existing rows may be
                // native recordings, so preserve them rather than infer ownership.
                transaction.execute("INSERT INTO history_native_records(transcript_id) SELECT id FROM transcripts WHERE true ON CONFLICT DO NOTHING", []).map_err(error)?;
            }
            transaction.commit().map_err(error)?;
        }
        Ok(Self { connection })
    }
    /// Opens SQLite only; never reads or hashes the legacy archive.
    pub fn open_default() -> Result<Self, String> {
        Self::open(paths::history_database()?)
    }
    /// Call once on a background startup worker, independently of page/get requests.
    pub fn import_default_legacy(&self) -> Result<usize, String> {
        let legacy = paths::history_file()?;
        match std::fs::metadata(&legacy) {
            Ok(_) => self.import_legacy(legacy),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(error.to_string()),
        }
    }
    pub fn save(&self, record: &HistoryRecord) -> Result<(), String> {
        if record.text.trim().is_empty()
            && record.raw_text.as_deref().unwrap_or("").trim().is_empty()
        {
            return Ok(());
        }
        if record.id.is_empty() {
            return Err("history ID cannot be empty".into());
        }
        let transaction = self.connection.unchecked_transaction().map_err(error)?;
        self.insert_record(record)?;
        transaction.execute("INSERT INTO history_native_records(transcript_id) VALUES (?1) ON CONFLICT DO NOTHING", [&record.id]).map_err(error)?;
        transaction.commit().map_err(error)
    }
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn replace_meeting(&self, record: &HistoryRecord) -> Result<bool, String> {
        record
            .id
            .strip_prefix("meeting:")
            .filter(|suffix| !suffix.is_empty())
            .ok_or("History replacement requires a meeting ID")?;
        self.connection.execute(
            "UPDATE transcripts SET created_at_ms=?2,model=?3,text=?4,raw_text=?5 WHERE id=?1 AND id >= 'meeting:' AND id < 'meeting;'",
            params![record.id, record.created_at_ms, record.model, record.text, record.raw_text],
        ).map(|updated| updated == 1).map_err(error)
    }

    pub(super) fn insert_record(&self, record: &HistoryRecord) -> Result<(), String> {
        let inserted = self.connection.execute("INSERT INTO transcripts(id,created_at_ms,model,text,raw_text) VALUES (?1,?2,?3,?4,?5) ON CONFLICT(id) DO NOTHING", params![record.id,record.created_at_ms,record.model,record.text,record.raw_text]).map_err(error)?;
        if inserted == 0 && self.get(&record.id)?.as_ref() != Some(record) {
            return Err(format!("conflicting history ID: {}", record.id));
        }
        Ok(())
    }
    pub fn delete(&self, id: &str) -> Result<bool, String> {
        self.delete_with_audio_dir(id, paths::history_audio_directory().ok().as_deref())
    }

    pub(crate) fn delete_with_audio_dir(
        &self,
        id: &str,
        audio_dir: Option<&Path>,
    ) -> Result<bool, String> {
        let transaction = self.connection.unchecked_transaction().map_err(error)?;
        let audio_path: Option<String> = transaction
            .query_row(
                "SELECT audio_path FROM transcript_audio WHERE transcript_id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()
            .map_err(error)?;
        let deleted = transaction
            .execute("DELETE FROM transcripts WHERE id=?1", [id])
            .map_err(error)?;
        transaction
            .execute(
                "DELETE FROM history_native_records WHERE transcript_id=?1",
                [id],
            )
            .map_err(error)?;
        transaction
            .execute(
                "DELETE FROM history_import_records WHERE transcript_id=?1",
                [id],
            )
            .map_err(error)?;
        transaction
            .execute(
                "DELETE FROM transcript_versions WHERE transcript_id=?1",
                [id],
            )
            .map_err(error)?;
        transaction
            .execute("DELETE FROM transcript_audio WHERE transcript_id=?1", [id])
            .map_err(error)?;
        transaction.commit().map_err(error)?;
        if let Some(audio_path) = audio_path
            && let Some(directory) = audio_dir
        {
            super::audio::remove_if_inside(Path::new(&audio_path), directory);
        }
        Ok(deleted == 1)
    }

    pub fn attach_audio(&self, audio: &HistoryAudio) -> Result<(), String> {
        if audio.transcript_id.is_empty() || audio.audio_path.is_empty() {
            return Err("audio transcript ID and path cannot be empty".into());
        }
        self.connection
            .execute(
                "INSERT INTO transcript_audio(transcript_id, audio_path, duration_ms, byte_size, created_at_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(transcript_id) DO UPDATE SET \
                   audio_path = excluded.audio_path, \
                   duration_ms = excluded.duration_ms, \
                   byte_size = excluded.byte_size, \
                   created_at_ms = excluded.created_at_ms",
                params![
                    audio.transcript_id,
                    audio.audio_path,
                    audio.duration_ms,
                    audio.byte_size,
                    audio.created_at_ms,
                ],
            )
            .map_err(error)?;
        Ok(())
    }

    pub fn audio(&self, transcript_id: &str) -> Result<Option<HistoryAudio>, String> {
        self.connection
            .query_row(
                "SELECT transcript_id, audio_path, duration_ms, byte_size, created_at_ms \
                 FROM transcript_audio WHERE transcript_id=?1",
                [transcript_id],
                |row| {
                    Ok(HistoryAudio {
                        transcript_id: row.get(0)?,
                        audio_path: row.get(1)?,
                        duration_ms: row.get(2)?,
                        byte_size: row.get(3)?,
                        created_at_ms: row.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(error)
    }

    pub fn remove_audio(&self, transcript_id: &str) -> Result<Option<String>, String> {
        let transaction = self.connection.unchecked_transaction().map_err(error)?;
        let existing: Option<String> = transaction
            .query_row(
                "SELECT audio_path FROM transcript_audio WHERE transcript_id=?1",
                [transcript_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(error)?;
        if existing.is_some() {
            transaction
                .execute(
                    "DELETE FROM transcript_audio WHERE transcript_id=?1",
                    [transcript_id],
                )
                .map_err(error)?;
        }
        transaction.commit().map_err(error)?;
        Ok(existing)
    }

    pub fn prune_audio(
        &self,
        max_age_ms: i64,
        max_bytes: i64,
        now_ms: i64,
    ) -> Result<Vec<String>, String> {
        let cutoff = now_ms.saturating_sub(max_age_ms.max(0));
        let transaction = self.connection.unchecked_transaction().map_err(error)?;
        let entries: Vec<(String, String, i64, i64)> = {
            let mut statement = transaction
                .prepare(
                    "SELECT transcript_id, audio_path, byte_size, created_at_ms \
                     FROM transcript_audio ORDER BY created_at_ms ASC, transcript_id ASC",
                )
                .map_err(error)?;
            statement
                .query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })
                .map_err(error)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(error)?
        };

        let mut removed_ids = Vec::new();
        let mut removed_paths = Vec::new();
        let mut kept = Vec::new();
        let mut total_bytes: i64 = 0;
        for (transcript_id, audio_path, byte_size, created_at_ms) in entries {
            if max_age_ms >= 0 && created_at_ms < cutoff {
                removed_ids.push(transcript_id);
                removed_paths.push(audio_path);
            } else {
                total_bytes = total_bytes.saturating_add(byte_size.max(0));
                kept.push((transcript_id, audio_path, byte_size.max(0)));
            }
        }
        if max_bytes >= 0 && total_bytes > max_bytes {
            for (transcript_id, audio_path, byte_size) in kept {
                if total_bytes <= max_bytes {
                    break;
                }
                total_bytes = total_bytes.saturating_sub(byte_size);
                removed_ids.push(transcript_id);
                removed_paths.push(audio_path);
            }
        }
        for transcript_id in &removed_ids {
            transaction
                .execute(
                    "DELETE FROM transcript_audio WHERE transcript_id=?1",
                    [transcript_id],
                )
                .map_err(error)?;
        }
        transaction.commit().map_err(error)?;
        Ok(removed_paths)
    }

    pub fn versions(&self, transcript_id: &str) -> Result<Vec<TranscriptVersion>, String> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT id, transcript_id, model, text, raw_text, asr_ms, created_at_ms \
                 FROM transcript_versions WHERE transcript_id=?1 ORDER BY id DESC",
            )
            .map_err(error)?;
        statement
            .query_map([transcript_id], |row| {
                Ok(TranscriptVersion {
                    id: row.get(0)?,
                    transcript_id: row.get(1)?,
                    model: row.get(2)?,
                    text: row.get(3)?,
                    raw_text: row.get(4)?,
                    asr_ms: row.get(5)?,
                    created_at_ms: row.get(6)?,
                })
            })
            .map_err(error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(error)
    }

    pub fn record_retranscription(
        &self,
        transcript_id: &str,
        model: &str,
        text: &str,
        raw_text: Option<&str>,
        asr_ms: i64,
        now_ms: i64,
    ) -> Result<TranscriptVersion, String> {
        if text.trim().is_empty() && raw_text.unwrap_or("").trim().is_empty() {
            return Err("retranscription text cannot be empty".into());
        }
        let transaction = self.connection.unchecked_transaction().map_err(error)?;
        let original: HistoryRecord = transaction
            .query_row(
                "SELECT id, created_at_ms, model, text, raw_text FROM transcripts WHERE id=?1",
                [transcript_id],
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
            .optional()
            .map_err(error)?
            .ok_or_else(|| "Sentence not found".to_string())?;
        let existing_versions: i64 = transaction
            .query_row(
                "SELECT count(*) FROM transcript_versions WHERE transcript_id=?1",
                [transcript_id],
                |row| row.get(0),
            )
            .map_err(error)?;
        if existing_versions == 0 {
            transaction
                .execute(
                    "INSERT INTO transcript_versions(transcript_id, model, text, raw_text, asr_ms, created_at_ms) \
                     VALUES (?1, ?2, ?3, ?4, 0, ?5)",
                    params![
                        original.id,
                        original.model,
                        original.text,
                        original.raw_text,
                        original.created_at_ms,
                    ],
                )
                .map_err(error)?;
        }
        transaction
            .execute(
                "INSERT INTO transcript_versions(transcript_id, model, text, raw_text, asr_ms, created_at_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![transcript_id, model, text, raw_text, asr_ms, now_ms],
            )
            .map_err(error)?;
        let id = transaction.last_insert_rowid();
        transaction
            .execute(
                "UPDATE transcripts SET model=?2, text=?3, raw_text=?4 WHERE id=?1",
                params![transcript_id, model, text, raw_text],
            )
            .map_err(error)?;
        transaction.commit().map_err(error)?;
        Ok(TranscriptVersion {
            id,
            transcript_id: transcript_id.to_owned(),
            model: model.to_owned(),
            text: text.to_owned(),
            raw_text: raw_text.map(str::to_owned),
            asr_ms,
            created_at_ms: now_ms,
        })
    }

    pub fn restore_version(
        &self,
        transcript_id: &str,
        version_id: Option<i64>,
    ) -> Result<HistoryRecord, String> {
        let transaction = self.connection.unchecked_transaction().map_err(error)?;
        let current: HistoryRecord = transaction
            .query_row(
                "SELECT id, created_at_ms, model, text, raw_text FROM transcripts WHERE id=?1",
                [transcript_id],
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
            .optional()
            .map_err(error)?
            .ok_or_else(|| "Sentence not found".to_string())?;

        let target = match version_id {
            Some(vid) => transaction
                .query_row(
                    "SELECT id, transcript_id, model, text, raw_text, asr_ms, created_at_ms \
                     FROM transcript_versions WHERE id=?1 AND transcript_id=?2",
                    params![vid, transcript_id],
                    |row| {
                        Ok(TranscriptVersion {
                            id: row.get(0)?,
                            transcript_id: row.get(1)?,
                            model: row.get(2)?,
                            text: row.get(3)?,
                            raw_text: row.get(4)?,
                            asr_ms: row.get(5)?,
                            created_at_ms: row.get(6)?,
                        })
                    },
                )
                .optional()
                .map_err(error)?
                .ok_or_else(|| "Transcript version not found".to_string())?,
            None => {
                let versions: Vec<TranscriptVersion> = {
                    let mut statement = transaction
                        .prepare(
                            "SELECT id, transcript_id, model, text, raw_text, asr_ms, created_at_ms \
                             FROM transcript_versions WHERE transcript_id=?1 ORDER BY id DESC",
                        )
                        .map_err(error)?;
                    statement
                        .query_map([transcript_id], |row| {
                            Ok(TranscriptVersion {
                                id: row.get(0)?,
                                transcript_id: row.get(1)?,
                                model: row.get(2)?,
                                text: row.get(3)?,
                                raw_text: row.get(4)?,
                                asr_ms: row.get(5)?,
                                created_at_ms: row.get(6)?,
                            })
                        })
                        .map_err(error)?
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(error)?
                };
                versions
                    .iter()
                    .find(|version| {
                        version.model != current.model
                            || version.text != current.text
                            || version.raw_text != current.raw_text
                    })
                    .or_else(|| versions.get(1))
                    .cloned()
                    .ok_or_else(|| "No previous version to restore".to_string())?
            }
        };

        transaction
            .execute(
                "UPDATE transcripts SET model=?2, text=?3, raw_text=?4 WHERE id=?1",
                params![transcript_id, target.model, target.text, target.raw_text],
            )
            .map_err(error)?;
        transaction.commit().map_err(error)?;
        Ok(HistoryRecord {
            id: current.id,
            created_at_ms: current.created_at_ms,
            model: target.model,
            text: target.text,
            raw_text: target.raw_text,
        })
    }
    pub fn get(&self, id: &str) -> Result<Option<HistoryRecord>, String> {
        self.connection
            .query_row(
                "SELECT id,created_at_ms,model,text,raw_text FROM transcripts WHERE id=?1",
                [id],
                |r| {
                    Ok(HistoryRecord {
                        id: r.get(0)?,
                        created_at_ms: r.get(1)?,
                        model: r.get(2)?,
                        text: r.get(3)?,
                        raw_text: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(error)
    }
    pub fn page(
        &self,
        query: &str,
        before: Option<&HistoryCursor>,
        limit: usize,
        id_prefix: Option<&str>,
    ) -> Result<Vec<HistorySummary>, String> {
        let terms: Vec<_> = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .map(|s| format!("\"{s}\""))
            .collect();
        if !query.trim().is_empty() && terms.is_empty() {
            return Ok(Vec::new());
        }
        let search = terms.join(" AND ");
        let source = if search.is_empty() {
            "transcripts t"
        } else {
            "transcripts t JOIN transcripts_fts f ON f.rowid=t.rowid"
        };
        let search_clause = if search.is_empty() {
            "?1=''"
        } else {
            "transcripts_fts MATCH ?1"
        };
        let (id_clause, preview) = if id_prefix == Some("meeting:") {
            let preview = if search.is_empty() {
                "substr(t.text,1,240)"
            } else {
                "substr(snippet(transcripts_fts, 0, '', '', ' … ', 24),1,240)"
            };
            (
                "t.id >= 'meeting:' AND t.id < 'meeting;' AND ?5='meeting:'",
                preview,
            )
        } else {
            (
                "(?5 IS NULL OR substr(t.id,1,length(?5))=?5)",
                "substr(t.text,1,240)",
            )
        };
        let sql = format!(
            "SELECT t.id,t.created_at_ms,t.model,{preview} FROM {source} WHERE {search_clause} AND {id_clause} AND (?2 IS NULL OR (t.created_at_ms,t.id)<(?2,?3)) ORDER BY t.created_at_ms DESC,t.id DESC LIMIT ?4"
        );
        let mut statement = self.connection.prepare(&sql).map_err(error)?;
        statement
            .query_map(
                params![
                    search,
                    before.map(|c| c.created_at_ms),
                    before.map(|c| &c.id),
                    i64::try_from(if id_prefix == Some("meeting:") {
                        limit
                    } else {
                        limit.min(50)
                    })
                    .unwrap_or(i64::MAX),
                    id_prefix
                ],
                |r| {
                    Ok(HistorySummary {
                        id: r.get(0)?,
                        created_at_ms: r.get(1)?,
                        model: r.get(2)?,
                        preview: r.get(3)?,
                    })
                },
            )
            .map_err(error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(error)
    }
}

#[cfg(test)]
mod deletion_tests {
    use super::*;
    #[test]
    fn deleting_one_sentence_updates_search_and_preserves_its_neighbor() {
        let store = HistoryStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        store
            .connection
            .execute_batch(include_str!(
                "../../../Sources/Koett/Resources/History/schema.sql"
            ))
            .unwrap();
        for id in ["one", "two"] {
            store
                .save(&HistoryRecord {
                    id: id.into(),
                    created_at_ms: 1,
                    model: "test".into(),
                    text: "searchable sentence".into(),
                    raw_text: Some("raw searchable".into()),
                })
                .unwrap();
        }
        assert_eq!(store.page("searchable", None, 10, None).unwrap().len(), 2);
        assert!(store.delete("one").unwrap());
        assert!(!store.delete("one").unwrap());
        assert!(store.get("one").unwrap().is_none());
        assert_eq!(
            store.page("searchable", None, 10, None).unwrap()[0].id,
            "two"
        );
        assert_eq!(store.page("raw", None, 10, None).unwrap().len(), 1);
    }
}
