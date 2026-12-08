//! Startup repair for recordings a crash left behind.
//!
//! `recovery::Spool` patches its WAV header about once a second, so a crash
//! can leave up to a second of audio past the sizes the header claims. This
//! rewrites those sizes from the bytes on disk so the whole recording plays.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use super::recovery::write_header;

const HEADER_BYTES: u64 = 44;

/// Best effort, off the caller's thread: repairs every recording in
/// Failed Recordings that another (dead) Koett process left behind.
pub fn spawn() {
    std::thread::spawn(|| {
        let repaired = crate::paths::failed_recordings_directory()
            .and_then(|directory| repair_orphans(&directory, std::process::id()));
        match repaired {
            Ok(paths) => {
                for path in paths {
                    eprintln!("Koett: repaired interrupted recording {}", path.display());
                }
            }
            Err(error) => eprintln!("Koett: could not check interrupted recordings: {error}"),
        }
    });
}

/// Rewrites stale headers of `recording-<pid>-<n>.wav` files whose pid is not
/// `own_pid`. Returns the files it changed.
pub fn repair_orphans(directory: &Path, own_pid: u32) -> Result<Vec<PathBuf>, String> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let own = format!("recording-{own_pid}-");
    let mut repaired = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !name.starts_with("recording-") || !name.ends_with(".wav") || name.starts_with(&own) {
            continue;
        }
        match repair(&path) {
            Ok(true) => repaired.push(path),
            Ok(false) => {}
            Err(error) => eprintln!("Koett: could not repair {}: {error}", path.display()),
        }
    }
    Ok(repaired)
}

/// `true` when the header was rewritten. Never truncates or removes audio.
fn repair(path: &Path) -> io::Result<bool> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let length = file.metadata()?.len();
    if length <= HEADER_BYTES {
        return Ok(false);
    }
    let mut header = [0_u8; HEADER_BYTES as usize];
    file.read_exact(&mut header)?;
    if &header[..4] != b"RIFF" || &header[8..12] != b"WAVE" || &header[36..40] != b"data" {
        return Ok(false);
    }
    let rate = u32::from_le_bytes([header[24], header[25], header[26], header[27]]);
    let claimed = u32::from_le_bytes([header[40], header[41], header[42], header[43]]);
    let samples = (length - HEADER_BYTES) / 2;
    if rate == 0 || u64::from(claimed) == samples * 2 {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(0))?;
    write_header(&mut file, rate, samples)?;
    file.sync_all()?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn directory(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "koett-recovery-repair-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    /// A spool as a crash leaves it: header claims `claimed`, disk holds `actual`.
    fn crashed(path: &Path, claimed: u64, actual: u64) {
        let mut file = fs::File::create(path).unwrap();
        write_header(&mut file, 16_000, claimed).unwrap();
        for n in 0..actual {
            file.write_all(&(n as i16).to_le_bytes()).unwrap();
        }
    }

    fn claimed_samples(path: &Path) -> u64 {
        let bytes = fs::read(path).unwrap();
        u64::from(u32::from_le_bytes([
            bytes[40], bytes[41], bytes[42], bytes[43],
        ])) / 2
    }

    #[test]
    fn crashed_recording_header_covers_every_sample() {
        let directory = directory("crashed");
        let path = directory.join("recording-1-0.wav");
        crashed(&path, 16_000, 23_456);
        let repaired = repair_orphans(&directory, 2).unwrap();
        assert_eq!(repaired, vec![path.clone()]);
        assert_eq!(claimed_samples(&path), 23_456);
        assert_eq!(
            fs::metadata(&path).unwrap().len(),
            HEADER_BYTES + 23_456 * 2
        );
        let bytes = fs::read(&path).unwrap();
        assert_eq!(&bytes[24..28], &16_000_u32.to_le_bytes());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn own_and_healthy_and_foreign_files_are_left_alone() {
        let directory = directory("alone");
        let own = directory.join("recording-7-0.wav");
        let healthy = directory.join("recording-1-0.wav");
        let foreign = directory.join("notes.wav");
        crashed(&own, 0, 100);
        crashed(&healthy, 100, 100);
        crashed(&foreign, 0, 100);
        assert!(repair_orphans(&directory, 7).unwrap().is_empty());
        assert_eq!(claimed_samples(&own), 0);
        assert_eq!(claimed_samples(&foreign), 0);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn missing_directory_is_not_an_error() {
        let missing = std::env::temp_dir().join("koett-recovery-repair-missing-never-made");
        assert!(repair_orphans(&missing, 1).unwrap().is_empty());
    }
}
