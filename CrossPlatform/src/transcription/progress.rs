use std::sync::atomic::{AtomicU32, Ordering};

static DECODED: AtomicU32 = AtomicU32::new(0);
static PLANNED: AtomicU32 = AtomicU32::new(0);

/// Decode units (VAD segments, or one whole short recording) finished and
/// planned for the dictation being finalized. `planned` stays 0 until the
/// final count is known, so callers never show an invented fraction.
pub fn decode_progress() -> (u32, u32) {
    (
        DECODED.load(Ordering::Acquire),
        PLANNED.load(Ordering::Acquire),
    )
}

pub(super) fn progress_reset() {
    PLANNED.store(0, Ordering::Release);
    DECODED.store(0, Ordering::Release);
    hear("");
}

static HEARD: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub(super) fn hear(phrase: &str) {
    let mut heard = HEARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    heard.clear();
    heard.push_str(phrase.trim());
}

/// The last phrase heard at a pause in the recording being made, or "".
pub fn heard() -> String {
    HEARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

pub(super) fn progress_plan(remaining: usize) {
    let remaining = u32::try_from(remaining).unwrap_or(u32::MAX);
    PLANNED.store(
        DECODED.load(Ordering::Acquire).saturating_add(remaining),
        Ordering::Release,
    );
}

pub(super) fn progress_step() {
    DECODED.fetch_add(1, Ordering::AcqRel);
}
