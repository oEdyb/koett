//! A new install waits here until someone picks which speech model to download.
use super::*;
use crate::model::LocalModel;
use std::sync::Mutex;

pub const CHOOSE: &str = "@choose-model";
static CHOICE: Mutex<Option<LocalModel>> = Mutex::new(None);
static WAITING: AtomicBool = AtomicBool::new(false);

pub fn waiting() -> bool {
    WAITING.load(Ordering::Acquire)
}

pub fn choose(model: LocalModel) {
    if let Ok(mut choice) = CHOICE.lock() {
        *choice = Some(model);
    }
}

/// Only Linux has a screen to choose on; elsewhere the default downloads itself.
pub fn nothing_installed(settings: &Settings) -> bool {
    cfg!(target_os = "linux")
        && settings.model_directory.is_none()
        && LocalModel::ALL
            .iter()
            .all(|model| !model.directory().is_ok_and(|path| path.is_dir()))
}

fn wait(updates: &Sender<EngineUpdate>, shutdown: &AtomicBool) -> Option<LocalModel> {
    WAITING.store(true, Ordering::Release);
    send_status(updates, &AppStatus::Starting);
    let _ = updates.send(EngineUpdate::Notice(CHOOSE.into()));
    let chosen = loop {
        if shutdown.load(Ordering::Acquire) {
            break None;
        }
        if let Some(model) = CHOICE.lock().ok().and_then(|mut choice| choice.take()) {
            break Some(model);
        }
        thread::sleep(Duration::from_millis(100));
    };
    WAITING.store(false, Ordering::Release);
    send_status(updates, &AppStatus::Starting);
    chosen.filter(|_| begin_model_switch(shutdown, &model::SWITCH_CANCELLED))
}

fn remember(model: LocalModel, settings: &mut Settings) -> Result<(), String> {
    settings.selected_model = model;
    Settings::update(|saved| saved.selected_model = model)
}

/// Loads the chosen model, downloading it first if needed. `None` means Koett is quitting.
pub(super) fn prepare(
    settings: &mut Settings,
    updates: &Sender<EngineUpdate>,
    shutdown: &AtomicBool,
) -> Option<Result<(std::path::PathBuf, TranscriptionWorker), String>> {
    loop {
        if nothing_installed(settings) && settings.selected_model == LocalModel::default() {
            let chosen = wait(updates, shutdown)?;
            if let Err(error) = remember(chosen, settings) {
                return Some(Err(error));
            }
        }
        let error = match prepare_engine(
            settings.selected_model,
            settings.model_directory.clone(),
            &settings.dictionary,
            updates,
        ) {
            Ok(prepared) => return Some(Ok(prepared)),
            Err(error) => model::downloads::failed(settings.selected_model, error),
        };
        if shutdown.load(Ordering::Acquire) {
            return None;
        }
        let notice = if nothing_installed(settings) {
            if let Err(error) = remember(LocalModel::default(), settings) {
                return Some(Err(error));
            }
            (!model::SWITCH_CANCELLED.load(Ordering::Acquire))
                .then(|| format!("@model-notice:{error}"))
        } else if settings.model_directory.is_some()
            || settings.selected_model == LocalModel::default()
        {
            return Some(Err(error));
        } else {
            settings.selected_model = LocalModel::default();
            Some(format!(
                "Selected model failed: {error}. Falling back to Parakeet 110M."
            ))
        };
        if let Some(notice) = notice {
            let _ = updates.send(EngineUpdate::Notice(notice));
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) fn test_choice(submit: impl FnOnce()) -> Option<LocalModel> {
    let shutdown = AtomicBool::new(false);
    let (updates, events) = mpsc::channel();
    thread::scope(|scope| {
        let picker = scope.spawn(|| wait(&updates, &shutdown));
        let timeout = Duration::from_secs(3);
        let starting = events.recv_timeout(timeout);
        let prompt = events.recv_timeout(timeout);
        submit();
        if events.recv_timeout(timeout).is_err() {
            shutdown.store(true, Ordering::Release);
        }
        let choice = picker.join().unwrap();
        assert!(matches!(
            starting,
            Ok(EngineUpdate::Status(AppStatus::Starting))
        ));
        assert!(matches!(prompt, Ok(EngineUpdate::Notice(prompt)) if prompt == CHOOSE));
        choice
    })
}
