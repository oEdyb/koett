use super::{LocalModel, ModelProgress};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

static CANCELLED: AtomicBool = AtomicBool::new(false);
static ACTIVE: Mutex<Option<(LocalModel, f64)>> = Mutex::new(None);
static FAILED: Mutex<Option<(LocalModel, String)>> = Mutex::new(None);
pub(super) const STOPPED: &str = "model setup cancelled";

pub(super) struct Download;
impl Drop for Download {
    fn drop(&mut self) {
        if let Ok(mut active) = ACTIVE.lock() {
            *active = None;
        }
    }
}

pub(super) fn reserve(model: LocalModel) -> Result<Download, String> {
    let mut active = ACTIVE.lock().map_err(|e| e.to_string())?;
    if active.is_some() {
        return Err("Another speech model is being downloaded".into());
    }
    CANCELLED.store(false, Ordering::Release);
    *active = Some((model, 0.0));
    Ok(Download)
}

fn update(model: LocalModel, progress: ModelProgress) {
    if let ModelProgress::Downloading { received, total } = progress
        && let Ok(mut active) = ACTIVE.lock()
        && let Some((_, fraction)) = active.as_mut().filter(|(id, _)| *id == model)
    {
        *fraction = (received as f64 / total.max(1) as f64).clamp(0.0, 1.0);
    }
}

#[cfg(any(test, target_os = "linux"))]
pub(crate) fn progress(model: LocalModel) -> Option<f64> {
    ACTIVE.lock().ok().and_then(|active| {
        active
            .filter(|(id, _)| *id == model)
            .map(|(_, fraction)| fraction)
    })
}

pub(super) fn tracked(
    model: LocalModel,
    mut progress: impl FnMut(ModelProgress),
) -> impl FnMut(ModelProgress) {
    move |value| {
        update(model, value);
        progress(value);
    }
}

/// Keeps why a model could not be fetched or started, for `models` to show.
pub(crate) fn failed(model: LocalModel, error: String) -> String {
    if error != STOPPED
        && let Ok(mut failed) = FAILED.lock()
    {
        *failed = Some((model, error.clone()));
    }
    error
}

#[cfg(any(test, target_os = "linux"))]
pub(crate) fn forget_failure() {
    if let Ok(mut failed) = FAILED.lock() {
        *failed = None;
    }
}

#[cfg(any(test, target_os = "linux"))]
pub(crate) fn failure(model: LocalModel) -> Option<String> {
    FAILED.lock().ok().and_then(|failed| {
        failed
            .as_ref()
            .filter(|(id, _)| *id == model)
            .map(|(_, error)| error.clone())
    })
}

#[cfg(target_os = "linux")]
pub(crate) fn start(model: LocalModel) -> Result<(), String> {
    let guard = reserve(model)?;
    std::thread::Builder::new()
        .name("model-download".into())
        .spawn(move || {
            let result = super::ensure_selected_model_inner(model, &CANCELLED, Some(guard), |_| ());
            if let Err(error) = result {
                eprintln!("Speech model download: {}", failed(model, error));
            }
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// For the steps of the one running download. Checking files already on disk must not
/// use it: a cancelled check would count them as broken.
pub(super) fn check(cancelled: &AtomicBool) -> Result<(), String> {
    if CANCELLED.load(Ordering::Acquire) {
        return Err(STOPPED.into());
    }
    super::check_cancelled(cancelled)
}

#[cfg(any(test, target_os = "linux"))]
pub(crate) fn cancel(model: LocalModel) -> Result<(), String> {
    let active = ACTIVE.lock().map_err(|e| e.to_string())?;
    if active.as_ref().is_none_or(|(id, _)| *id != model) {
        return Err("This speech model is not being downloaded".into());
    }
    CANCELLED.store(true, Ordering::Release);
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) fn details(model: LocalModel) -> Result<(u64, bool), String> {
    let manifest = model.manifest()?;
    let bytes = manifest
        .artifacts
        .iter()
        .map(|artifact| artifact.bytes)
        .sum();
    let directory = model.directory()?;
    let present = |files: &[super::manifest::ModelFile]| {
        files.iter().all(|file| {
            std::fs::metadata(directory.join(&file.path))
                .is_ok_and(|metadata| metadata.is_file() && metadata.len() == file.bytes)
        })
    };
    let downloaded = present(&manifest.files)
        || super::compat::legacy(&manifest).is_some_and(|legacy| present(&legacy.files));
    Ok((bytes, downloaded))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn progress_and_cancellation_belong_to_the_requested_model() {
        let guard = reserve(LocalModel::Nemotron).unwrap();
        assert!(reserve(LocalModel::Compact).is_err());
        assert!(cancel(LocalModel::Compact).is_err());
        update(
            LocalModel::Nemotron,
            ModelProgress::Downloading {
                received: 5,
                total: 10,
            },
        );
        assert_eq!(progress(LocalModel::Nemotron), Some(0.5));
        assert_eq!(progress(LocalModel::Compact), None);
        assert!(!CANCELLED.load(Ordering::Acquire));
        drop(guard);
        assert_eq!(progress(LocalModel::Nemotron), None);

        failed(LocalModel::Nemotron, STOPPED.into());
        assert_eq!(failure(LocalModel::Nemotron), None);
        failed(LocalModel::Nemotron, "no internet".into());
        assert_eq!(failure(LocalModel::Compact), None);
        assert_eq!(
            failure(LocalModel::Nemotron).as_deref(),
            Some("no internet")
        );
        forget_failure();
        assert_eq!(failure(LocalModel::Nemotron), None);
    }
}
