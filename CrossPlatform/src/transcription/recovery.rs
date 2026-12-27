use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::audio::AudioRecording;

static NEXT: AtomicU64 = AtomicU64::new(0);

pub(super) fn retain(audio: &AudioRecording) -> Result<PathBuf, String> {
    retain_in(audio, &crate::paths::failed_recordings_directory()?)
}

/// A new private `recording-<pid>-<n>.wav` that never overwrites an older one.
fn create(directory: &Path) -> Result<(PathBuf, File), String> {
    fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    for _ in 0..1000 {
        let path = directory.join(format!(
            "recording-{}-{}.wav",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("Could not allocate recovery recording".into())
}

pub(super) fn write_header(file: &mut impl Write, rate: u32, samples: u64) -> std::io::Result<()> {
    let size = u32::try_from(samples * 2).unwrap_or(u32::MAX - 36);
    file.write_all(b"RIFF")?;
    file.write_all(&(size + 36).to_le_bytes())?;
    file.write_all(b"WAVEfmt \x10\0\0\0\x01\0\x01\0")?;
    file.write_all(&rate.to_le_bytes())?;
    file.write_all(&(rate * 2).to_le_bytes())?;
    file.write_all(b"\x02\0\x10\0data")?;
    file.write_all(&size.to_le_bytes())
}

fn write_samples(file: &mut impl Write, samples: &[f32]) -> std::io::Result<()> {
    for sample in samples {
        file.write_all(&((sample.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())?;
    }
    Ok(())
}

fn retain_in(audio: &AudioRecording, directory: &Path) -> Result<PathBuf, String> {
    let (path, file) = create(directory)?;
    let mut file = BufWriter::with_capacity(64 * 1024, file);
    let rate = u32::try_from(audio.sample_rate).map_err(|e| e.to_string())?;
    let result = (|| -> std::io::Result<()> {
        write_header(&mut file, rate, audio.samples.len() as u64)?;
        write_samples(&mut file, &audio.samples)?;
        file.flush()?;
        file.get_ref().sync_all()
    })();
    result.map_err(|e| format!("Could not preserve audio at {}: {e}", path.display()))?;
    Ok(path)
}

/// Copies a live recording to a WAV in Failed Recordings while it is being
/// recorded, so a cancel, failure or crash never loses the audio.
pub struct Spool {
    path: PathBuf,
    sample_rate: i32,
    writer: JoinHandle<u64>,
}

/// A finished spooled recording. Drop it only through [`SpooledAudio::keep`],
/// [`SpooledAudio::discard`] or [`SpooledAudio::await_history`].
pub struct SpooledAudio {
    path: PathBuf,
    duration: Duration,
}

/// Starts spooling `chunks` to disk and returns the same chunks, forwarded
/// only after they were written, for the live transcriber. If no file can be
/// made, says so on stderr and hands the chunks back untouched.
pub fn spool(sample_rate: i32, chunks: Receiver<Vec<f32>>) -> (Option<Spool>, Receiver<Vec<f32>>) {
    match crate::paths::failed_recordings_directory() {
        Ok(directory) => spool_in(&directory, sample_rate, chunks),
        Err(error) => {
            eprintln!("Koett: recording is not copied to disk: {error}");
            (None, chunks)
        }
    }
}

fn spool_in(
    directory: &Path,
    sample_rate: i32,
    chunks: Receiver<Vec<f32>>,
) -> (Option<Spool>, Receiver<Vec<f32>>) {
    let created = u32::try_from(sample_rate)
        .ok()
        .filter(|rate| *rate > 0)
        .ok_or_else(|| "audio sample rate must be positive".to_string())
        .and_then(|rate| Ok((rate, create(directory)?)));
    let (rate, (path, file)) = match created {
        Ok(created) => created,
        Err(error) => {
            eprintln!("Koett: recording is not copied to disk: {error}");
            return (None, chunks);
        }
    };
    let (forward, forwarded) = mpsc::channel();
    let shown = path.clone();
    let writer = std::thread::spawn(move || {
        let mut file = Some(BufWriter::with_capacity(64 * 1024, file));
        let mut written = 0_u64;
        let mut unsynced = 0_u64;
        let fail = |file: &mut Option<BufWriter<File>>, error: std::io::Error| {
            eprintln!(
                "Koett: could not spool audio to {}: {error}",
                shown.display()
            );
            *file = None;
        };
        if let Some(out) = &mut file
            && let Err(error) = write_header(out, rate, 0)
        {
            fail(&mut file, error);
        }
        for chunk in chunks {
            if let Some(out) = &mut file {
                match write_samples(out, &chunk) {
                    Ok(()) => {
                        written += chunk.len() as u64;
                        unsynced += chunk.len() as u64;
                    }
                    Err(error) => fail(&mut file, error),
                }
            }
            // About once a second the header is patched so the file on disk
            // is a playable WAV even if Koett dies mid-recording.
            if unsynced >= u64::from(rate)
                && let Some(out) = &mut file
            {
                unsynced = 0;
                if let Err(error) = patch(out, rate, written) {
                    fail(&mut file, error);
                }
            }
            let _ = forward.send(chunk);
        }
        drop(forward);
        if let Some(out) = &mut file
            && let Err(error) = patch(out, rate, written).and_then(|()| out.get_ref().sync_all())
        {
            fail(&mut file, error);
        }
        written
    });
    (
        Some(Spool {
            path,
            sample_rate,
            writer,
        }),
        forwarded,
    )
}

fn patch(file: &mut BufWriter<File>, rate: u32, samples: u64) -> std::io::Result<()> {
    file.flush()?;
    let file = file.get_mut();
    file.seek(SeekFrom::Start(0))?;
    write_header(file, rate, samples)?;
    file.seek(SeekFrom::End(0))?;
    Ok(())
}

impl Spool {
    /// Waits for the last chunk to reach disk. Call after the recorder stopped,
    /// or this blocks until it does. An empty recording leaves no file.
    pub fn finish(self) -> Option<SpooledAudio> {
        let samples = self.writer.join().unwrap_or_else(|_| {
            eprintln!("Koett: audio spool stopped unexpectedly");
            1
        });
        if samples == 0 {
            let _ = fs::remove_file(&self.path);
            return None;
        }
        Some(SpooledAudio {
            path: self.path,
            duration: Duration::from_secs_f64(samples as f64 / f64::from(self.sample_rate)),
        })
    }
}

/// Spooled recordings whose transcript is on its way to history, by session.
static AWAITING: Mutex<Vec<(u64, PathBuf)>> = Mutex::new(Vec::new());
const AWAITING_LIMIT: usize = 16;

impl SpooledAudio {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Leaves the recording in Failed Recordings and says so once on stderr.
    pub fn keep(self, reason: &str) {
        eprintln!(
            "Koett: kept recording {} ({:.1}s): {reason}",
            self.path.display(),
            self.duration.as_secs_f64()
        );
    }

    /// Deletes the recording; only once what it said is safely stored.
    pub fn discard(self) {
        let _ = fs::remove_file(&self.path);
    }

    /// Keeps the recording until [`transcript_saved`] confirms `session`
    /// reached history. Unconfirmed recordings stay in Failed Recordings.
    pub fn await_history(self, session: u64) {
        let mut awaiting = AWAITING.lock().unwrap_or_else(|e| e.into_inner());
        awaiting.push((session, self.path));
        if awaiting.len() > AWAITING_LIMIT {
            let (_, path) = awaiting.remove(0);
            eprintln!(
                "Koett: kept recording {}: transcript was never confirmed saved",
                path.display()
            );
        }
    }
}

fn take_awaiting(session: u64) -> Option<PathBuf> {
    let mut awaiting = AWAITING.lock().unwrap_or_else(|e| e.into_inner());
    awaiting
        .iter()
        .position(|(waiting, _)| *waiting == session)
        .map(|index| awaiting.remove(index).1)
}

/// The transcript of dictation `session` is in history: its recording can go.
pub fn transcript_saved(session: u64) {
    transcript_saved_for_record(session, None);
}

/// The transcript of dictation `session` is in history: archive its recording
/// for retranscription when `record_id` is present, or remove the temp file.
pub fn transcript_saved_for_record(session: u64, record_id: Option<&str>) {
    let Some(path) = take_awaiting(session) else {
        return;
    };
    if let Some(id) = record_id {
        if let Err(error) = crate::history::audio::archive_spooled(&path, id) {
            eprintln!(
                "Koett: could not archive audio for {id} ({}): {error}",
                path.display()
            );
            let _ = fs::remove_file(&path);
        }
    } else {
        let _ = fs::remove_file(&path);
    }
}

/// The transcript of dictation `session` will never be saved: keep its audio.
pub fn transcript_dropped(session: u64, reason: &str) {
    if let Some(path) = take_awaiting(session) {
        eprintln!("Koett: kept recording {}: {reason}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_audio_is_readable_private_and_collision_safe() {
        let directory =
            std::env::temp_dir().join(format!("koett-nemotron-recovery-{}", std::process::id()));
        let audio = AudioRecording::new(48000, vec![0.25; 4800]).unwrap();
        let first = retain_in(&audio, &directory).unwrap();
        let second = retain_in(&audio, &directory).unwrap();
        assert_ne!(first, second);
        let restored = AudioRecording::read_wav(&first).unwrap();
        assert_eq!(restored.sample_rate, 48000);
        assert_eq!(restored.samples.len(), audio.samples.len());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&first).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        fs::remove_dir_all(directory).unwrap();
    }

    fn directory(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("koett-spool-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        directory
    }

    #[test]
    fn audio_reaches_disk_while_still_recording() {
        let directory = directory("live");
        let (sender, chunks) = mpsc::channel();
        let (spool, forwarded) = spool_in(&directory, 16000, chunks);
        let spool = spool.unwrap();
        for _ in 0..11 {
            sender.send(vec![0.5; 1600]).unwrap();
        }
        for _ in 0..11 {
            assert_eq!(forwarded.recv().unwrap().len(), 1600);
        }
        let live = AudioRecording::read_wav(&spool.path).unwrap();
        assert!(live.samples.len() >= 16000, "{}", live.samples.len());
        drop(sender);
        spool.finish().unwrap().discard();
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn cancelled_recording_stays_on_disk_whole() {
        let directory = directory("cancel");
        let (sender, chunks) = mpsc::channel();
        let (spool, _forwarded) = spool_in(&directory, 48000, chunks);
        let spool = spool.unwrap();
        sender.send(vec![0.25; 4800]).unwrap();
        sender.send(vec![-0.25; 2400]).unwrap();
        drop(sender);
        let audio = spool.finish().unwrap();
        let path = audio.path().to_path_buf();
        audio.keep("cancelled");
        let kept = AudioRecording::read_wav(&path).unwrap();
        assert_eq!(kept.sample_rate, 48000);
        assert_eq!(kept.samples.len(), 7200);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn silent_spool_leaves_no_file() {
        let directory = directory("empty");
        let (sender, chunks) = mpsc::channel::<Vec<f32>>();
        let (spool, _forwarded) = spool_in(&directory, 16000, chunks);
        let spool = spool.unwrap();
        drop(sender);
        assert!(spool.finish().is_none());
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn saved_transcript_deletes_only_its_own_recording() {
        let directory = directory("saved");
        let mut paths = Vec::new();
        for session in [u64::MAX - 1, u64::MAX] {
            let (sender, chunks) = mpsc::channel();
            let (spool, _forwarded) = spool_in(&directory, 16000, chunks);
            let spool = spool.unwrap();
            sender.send(vec![0.1; 160]).unwrap();
            drop(sender);
            let audio = spool.finish().unwrap();
            paths.push(audio.path().to_path_buf());
            audio.await_history(session);
        }
        transcript_saved(u64::MAX);
        assert!(paths[0].exists());
        assert!(!paths[1].exists());
        transcript_saved(u64::MAX - 1);
        assert!(!paths[0].exists());
        fs::remove_dir_all(directory).unwrap();
    }
}
