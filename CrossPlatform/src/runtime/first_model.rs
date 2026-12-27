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

/// Keep startup recovery separate from switches that already have a working model.
pub(super) fn start(
    settings: &mut Settings,
    updates: &Sender<EngineUpdate>,
    cancelled: &AtomicBool,
    commands: &Receiver<EngineCommand>,
) -> Option<(std::path::PathBuf, TranscriptionWorker)> {
    let prepared = prepare(settings, updates, cancelled)?;
    #[cfg(not(target_os = "windows"))]
    {
        let _ = commands;
        prepared.map_err(|error| send_error(updates, error)).ok()
    }
    #[cfg(target_os = "windows")]
    retry_setup(
        prepared,
        commands,
        cancelled,
        &model::SWITCH_CANCELLED,
        |error| updates.send(EngineUpdate::ModelSetupFailed(error)).is_ok(),
        |selection| {
            send_status(updates, &AppStatus::Starting);
            let (directory, worker) =
                prepare_engine(selection, None, &settings.dictionary, updates)
                    .map_err(|error| model::downloads::failed(selection, error))?;
            let worker =
                accept_loaded(worker, &model::SWITCH_CANCELLED, TranscriptionWorker::stop)?;
            if let Err(error) = Settings::update(|saved| {
                saved.selected_model = selection;
                saved.model_directory = None;
            }) {
                worker.stop();
                return Err(error);
            }
            settings.selected_model = selection;
            settings.model_directory = None;
            Ok((directory, worker))
        },
    )
}

/// Cancellation can arrive while a native worker is loading, after the last
/// cancellable file read. Stop it before publishing Ready or saving a retry.
#[cfg(any(target_os = "windows", test))]
fn accept_loaded<T>(worker: T, cancelled: &AtomicBool, stop: impl FnOnce(T)) -> Result<T, String> {
    if cancelled.load(Ordering::Acquire) {
        stop(worker);
        Err("Model setup cancelled".into())
    } else {
        Ok(worker)
    }
}

// A directory alone doesn't prove there's a usable worker. In particular,
// Nemotron may be on disk while its required Compact backup is still missing.
fn choose_after_failure(settings: &Settings, empty: bool, cancelled: bool) -> bool {
    cfg!(target_os = "linux")
        && settings.model_directory.is_none()
        && (empty || cancelled || settings.selected_model == LocalModel::default())
}

/// Loads the chosen model, downloading it first if needed. `None` means Koett is quitting.
fn prepare(
    settings: &mut Settings,
    updates: &Sender<EngineUpdate>,
    shutdown: &AtomicBool,
) -> Option<Result<(std::path::PathBuf, TranscriptionWorker), String>> {
    let mut choosing =
        nothing_installed(settings) && settings.selected_model == LocalModel::default();
    loop {
        if choosing {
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
            Ok((directory, worker)) => {
                #[cfg(target_os = "windows")]
                let worker = match accept_loaded(
                    worker,
                    &model::SWITCH_CANCELLED,
                    TranscriptionWorker::stop,
                ) {
                    Ok(worker) => worker,
                    Err(error) => return Some(Err(error)),
                };
                return Some(Ok((directory, worker)));
            }
            Err(error) => model::downloads::failed(settings.selected_model, error),
        };
        if shutdown.load(Ordering::Acquire) {
            return None;
        }
        let cancelled = model::SWITCH_CANCELLED.load(Ordering::Acquire);
        choosing = choose_after_failure(settings, nothing_installed(settings), cancelled);
        let notice = if choosing {
            if let Err(error) = remember(LocalModel::default(), settings) {
                return Some(Err(error));
            }
            (!cancelled).then(|| format!("@model-notice:{error}"))
        } else if cancelled
            || settings.model_directory.is_some()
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

/// Before a worker exists, only a new model choice or Quit can make progress.
/// Never replay a recording request that arrived during failed setup.
#[cfg(any(target_os = "windows", test))]
fn retry_setup<T>(
    mut result: Result<T, String>,
    commands: &Receiver<EngineCommand>,
    shutdown: &AtomicBool,
    cancelled: &AtomicBool,
    mut failed: impl FnMut(String) -> bool,
    mut prepare: impl FnMut(LocalModel) -> Result<T, String>,
) -> Option<T> {
    while let Err(error) = result {
        if shutdown.load(Ordering::Acquire) || !failed(error) {
            return None;
        }
        let selection = loop {
            match commands.recv().ok()? {
                EngineCommand::Quit => return None,
                EngineCommand::SwitchModel(model) => break model,
                _ => continue,
            }
        };
        if !begin_model_switch(shutdown, cancelled) {
            return None;
        }
        result = prepare(selection);
    }
    result.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_native_load_stops_worker_before_it_can_be_used() {
        let mut stopped = None;
        let worker = accept_loaded(7, &AtomicBool::new(true), |id| stopped = Some(id));
        assert!(worker.is_err());
        assert_eq!(stopped, Some(7));
        assert_eq!(
            accept_loaded(8, &AtomicBool::new(false), |_| panic!("unexpected stop")),
            Ok(8)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn partial_nemotron_install_offers_choice_after_compact_fails() {
        let mut settings = Settings {
            selected_model: LocalModel::Nemotron,
            ..Settings::default()
        };
        assert!(!choose_after_failure(&settings, false, false));
        assert!(choose_after_failure(&settings, false, true));
        settings.selected_model = LocalModel::Compact;
        assert!(choose_after_failure(&settings, false, false));
        settings.model_directory = Some("custom".into());
        assert!(!choose_after_failure(&settings, false, false));
    }

    #[test]
    fn interrupted_setup_can_retry_then_choose_another_model() {
        let (send, commands) = mpsc::channel();
        let cancelled = AtomicBool::new(true);
        let mut errors = Vec::new();
        let ready = retry_setup(
            Err("cancelled".into()),
            &commands,
            &AtomicBool::new(false),
            &cancelled,
            |error| {
                errors.push(error);
                send.send(EngineCommand::Start).unwrap();
                let next = if errors.len() == 1 {
                    LocalModel::Compact
                } else {
                    LocalModel::ParakeetV3
                };
                send.send(EngineCommand::SwitchModel(next)).is_ok()
            },
            |selection| {
                assert!(!cancelled.load(Ordering::Acquire));
                if selection == LocalModel::Compact {
                    Err("offline".into())
                } else {
                    Ok(selection)
                }
            },
        );
        assert_eq!(ready, Some(LocalModel::ParakeetV3));
        assert_eq!(errors, ["cancelled", "offline"]);
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn quit_during_failed_setup_never_starts_another_download() {
        let (send, commands) = mpsc::channel();
        send.send(EngineCommand::Quit).unwrap();
        assert_eq!(
            retry_setup::<()>(
                Err("offline".into()),
                &commands,
                &AtomicBool::new(false),
                &AtomicBool::new(false),
                |_| true,
                |_| panic!("unexpected download")
            ),
            None
        );
    }
}
