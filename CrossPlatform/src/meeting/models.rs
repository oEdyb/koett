//! The speech model every meeting can fall back to, and how far a job has come.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use super::{Channel, Offset};
use crate::model::{LocalModel, ModelProgress, ensure_model};

static STOPPED: AtomicBool = AtomicBool::new(false);
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
/// Percent, plus `DOWNLOADING` while the model downloads.
static PROGRESS: AtomicU32 = AtomicU32::new(0);
const DOWNLOADING: u32 = 1_000;

/// Fetches what is missing while the meeting records, which never waits for it.
pub(super) fn download_in_background() {
    std::thread::spawn(|| {
        super::job::run_in_background();
        if let Err(error) = prepare(&STOPPED) {
            eprintln!("Meeting speech model is not ready: {error}");
        }
    });
}

/// Lets a job that waits for the background download end with the app.
pub(super) fn stop() {
    STOPPED.store(true, Ordering::Release);
}

pub(super) fn prepare(cancelled: &AtomicBool) -> Result<PathBuf, String> {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    ensure_model(LocalModel::ParakeetV3, cancelled, |progress| {
        if let ModelProgress::Downloading { received, total } = progress {
            report(received, total, DOWNLOADING);
        }
    })
}

/// One track is transcribed after the other, each up to the meeting's end.
pub(super) fn transcribed(channel: Channel, until: Offset, end: Offset) {
    let before = if channel == Channel::Other { end.0 } else { 0 };
    report(before + until.0.min(end.0), end.0 * 2, 0);
}

fn report(done: u64, total: u64, step: u32) {
    let percent = done.saturating_mul(100) / total.max(1);
    let percent = u32::try_from(percent).unwrap_or(100).min(100);
    PROGRESS.store(step + percent, Ordering::Release);
}

pub(crate) fn progress() -> String {
    match PROGRESS.load(Ordering::Acquire) {
        value if value >= DOWNLOADING => {
            format!("Downloading the speech model… {}%", value - DOWNLOADING)
        }
        value => format!("Transcribing… {value}%"),
    }
}
