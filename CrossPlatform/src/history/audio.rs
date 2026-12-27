use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use time::OffsetDateTime;

use crate::audio::AudioRecording;
use crate::history::{HistoryAudio, HistoryStore};
use crate::paths;

/// Rolling retention window for archived dictation audio (7 days).
pub const DEFAULT_MAX_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// Rolling storage budget for archived dictation audio (500 MiB).
pub const DEFAULT_MAX_BYTES: i64 = 500 * 1024 * 1024;

/// Moves a finished spooled WAV into Koett's rolling `Audio History` archive,
/// links it to `transcript_id`, and prunes clips beyond the age or byte cap.
pub fn archive_spooled(spooled_path: &Path, transcript_id: &str) -> Result<HistoryAudio, String> {
    let audio_dir = paths::history_audio_directory()?;
    let store = HistoryStore::open_default()?;
    let now_ms = OffsetDateTime::now_utc()
        .unix_timestamp_nanos()
        .div_euclid(1_000_000) as i64;
    archive_spooled_in(
        spooled_path,
        transcript_id,
        &audio_dir,
        &store,
        DEFAULT_MAX_AGE_MS,
        DEFAULT_MAX_BYTES,
        now_ms,
    )
}

pub fn archive_spooled_in(
    spooled_path: &Path,
    transcript_id: &str,
    audio_dir: &Path,
    store: &HistoryStore,
    max_age_ms: i64,
    max_bytes: i64,
    now_ms: i64,
) -> Result<HistoryAudio, String> {
    if transcript_id.is_empty() {
        return Err("transcript ID cannot be empty".into());
    }
    fs::create_dir_all(audio_dir)
        .map_err(|error| format!("could not create {}: {error}", audio_dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(audio_dir, fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("could not protect {}: {error}", audio_dir.display()))?;
    }

    let destination = audio_dir.join(safe_wav_name(transcript_id));
    move_wav(spooled_path, &destination)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&destination, fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("could not protect {}: {error}", destination.display()))?;
    }

    let byte_size = fs::metadata(&destination)
        .map_err(|error| format!("could not stat {}: {error}", destination.display()))?
        .len();
    let duration_ms = wav_duration_ms(&destination);
    let audio_path = destination
        .to_str()
        .ok_or_else(|| format!("path is not valid UTF-8: {}", destination.display()))?
        .to_owned();
    let audio = HistoryAudio {
        transcript_id: transcript_id.to_owned(),
        audio_path,
        duration_ms,
        byte_size: i64::try_from(byte_size).unwrap_or(i64::MAX),
        created_at_ms: now_ms,
    };
    if let Err(error) = store.attach_audio(&audio) {
        let _ = fs::remove_file(&destination);
        return Err(error);
    }

    if let Ok(expired) = store.prune_audio(max_age_ms, max_bytes, now_ms) {
        for expired_path in expired {
            remove_if_inside(Path::new(&expired_path), audio_dir);
        }
    }
    Ok(audio)
}

fn safe_wav_name(transcript_id: &str) -> String {
    let mut safe: String = transcript_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if safe.is_empty() || safe.starts_with('.') {
        safe.insert(0, '_');
    }
    safe.push_str(".wav");
    safe
}

fn move_wav(source: &Path, destination: &Path) -> Result<(), String> {
    match fs::rename(source, destination) {
        Ok(()) => Ok(()),
        Err(rename_error) => {
            fs::copy(source, destination).map_err(|copy_error| {
                format!(
                    "could not move {} to {}: {rename_error}; copy failed: {copy_error}",
                    source.display(),
                    destination.display()
                )
            })?;
            let _ = fs::remove_file(source);
            Ok(())
        }
    }
}

fn wav_duration_ms(path: &Path) -> i64 {
    if let Some(ms) = wav_header_duration_ms(path) {
        return ms;
    }
    AudioRecording::read_wav(path)
        .map(|audio| i64::try_from(audio.duration().as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn wav_header_duration_ms(path: &Path) -> Option<i64> {
    let mut file = fs::File::open(path).ok()?;
    let mut header = [0_u8; 12];
    file.read_exact(&mut header).ok()?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return None;
    }
    let mut byte_rate: Option<u32> = None;
    let mut data_bytes: Option<u32> = None;
    let mut chunk_head = [0_u8; 8];
    for _ in 0..32 {
        if file.read_exact(&mut chunk_head).is_err() {
            break;
        }
        let id = &chunk_head[0..4];
        let size = u32::from_le_bytes(chunk_head[4..8].try_into().ok()?);
        if id == b"fmt " && size >= 16 {
            let mut fmt = [0_u8; 16];
            file.read_exact(&mut fmt).ok()?;
            byte_rate = Some(u32::from_le_bytes(fmt[8..12].try_into().ok()?));
            let skip = u64::from(size - 16) + u64::from(size & 1);
            if skip > 0 {
                std::io::copy(&mut file.by_ref().take(skip), &mut std::io::sink()).ok()?;
            }
        } else if id == b"data" {
            data_bytes = Some(size);
            break;
        } else {
            let skip = u64::from(size) + u64::from(size & 1);
            std::io::copy(&mut file.by_ref().take(skip), &mut std::io::sink()).ok()?;
        }
    }
    let byte_rate = u64::from(byte_rate?);
    if byte_rate == 0 {
        return None;
    }
    let data_bytes = u64::from(data_bytes?);
    let ms = data_bytes.saturating_mul(1000) / byte_rate;
    i64::try_from(ms).ok()
}

pub(super) fn remove_if_inside(path: &Path, directory: &Path) {
    if is_within_directory(path, directory) && path.is_file() {
        let _ = fs::remove_file(path);
    }
}

fn is_within_directory(path: &Path, directory: &Path) -> bool {
    let normalized_dir = fs::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf());
    let normalized_path: PathBuf = match fs::canonicalize(path) {
        Ok(canonical) => canonical,
        Err(_) => {
            if path
                .components()
                .any(|component| matches!(component, std::path::Component::ParentDir))
            {
                return false;
            }
            path.to_path_buf()
        }
    };
    normalized_path.starts_with(&normalized_dir) && normalized_path != normalized_dir
}
