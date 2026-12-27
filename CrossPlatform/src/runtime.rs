use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::audio::{AudioLevels, AudioRecording, MicrophoneRecorder};
use crate::model::{self, ModelProgress};
use crate::settings::Settings;
use crate::state::AppStatus;
use crate::transcription::{
    BackgroundSession, CohereTranscriber, ParakeetTranscriber, Transcript, TranscriptionWorker,
    recovery::{self, SpooledAudio},
};

#[cfg(target_os = "linux")]
use crate::meeting::{MeetingCall, MeetingController, MeetingEvent, MeetingUpdate};

mod dictation_text;
pub mod first_model;
#[cfg(all(target_os = "linux", feature = "ask"))]
use ask::{Ask, Route, answer_question, ask_cancelled_notice, begin_ask, route, send_ask};
use dictation_text::prepare_dictation_text;

#[cfg_attr(not(target_os = "linux"), derive(Clone))]
pub enum EngineCommand {
    #[cfg(target_os = "linux")]
    #[allow(private_interfaces)]
    Meeting(MeetingCall),
    #[cfg(target_os = "linux")]
    #[allow(private_interfaces)]
    MeetingEvent(MeetingEvent),
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    Media(String),
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    CancelMedia,
    #[cfg(target_os = "linux")]
    Ask,
    #[cfg(target_os = "linux")]
    CancelAsk,
    #[cfg(target_os = "linux")]
    AskStart,
    #[cfg(target_os = "linux")]
    AskStop,
    Toggle,
    Start,
    Stop,
    /// Discards the active dictation: no transcription, paste or history.
    Cancel,
    SwitchModel(model::LocalModel),
    Formatting(crate::formatting::Formatting),
    Quit,
}

#[cfg(target_os = "linux")]
impl EngineCommand {
    pub(crate) fn conflicts_with_meeting(&self) -> bool {
        matches!(self, Self::SwitchModel(_) | Self::Media(_))
    }
}

impl From<crate::state::RecordingIntent> for EngineCommand {
    fn from(intent: crate::state::RecordingIntent) -> Self {
        match intent {
            crate::state::RecordingIntent::Start => Self::Start,
            crate::state::RecordingIntent::Stop => Self::Stop,
            crate::state::RecordingIntent::Toggle => Self::Toggle,
        }
    }
}

pub enum EngineUpdate {
    #[cfg(target_os = "linux")]
    #[allow(private_interfaces)]
    Meeting(MeetingUpdate),
    #[cfg(target_os = "linux")]
    Ask(serde_json::Value),
    #[cfg(target_os = "linux")]
    PrepareAsk(Sender<()>),
    #[cfg(target_os = "windows")]
    /// Startup is waiting for SwitchModel or Quit. No worker can record yet.
    /// A failed switch with a live worker instead sends a notice and returns to Ready.
    ModelSetupFailed(String),
    ActiveModel(String),
    Status(AppStatus),
    Notice(String),
    FormattingBusy(bool),
    RecordingStarted(AudioLevels),
    ModelProgress(ModelProgress),
    TranscriptReady {
        model: String,
        transcript: Transcript,
        /// The dictation this belongs to; see [`DictationSessions`].
        session: u64,
    },
}

/// Numbers each dictation so a Cancel can invalidate it immediately, from any
/// thread, even while the engine is still blocked decoding it after Stop.
#[derive(Default)]
pub struct DictationSessions {
    current: AtomicU64,
    cancelled: AtomicU64,
    #[cfg(target_os = "linux")]
    delivering: AtomicU64,
}

impl DictationSessions {
    fn begin(&self) -> u64 {
        self.current.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub fn current(&self) -> u64 {
        self.current.load(Ordering::Acquire)
    }

    /// Marks the latest dictation cancelled; its transcript must not be
    /// pasted or saved, wherever it is in the pipeline.
    pub fn cancel_current(&self) {
        self.cancelled.store(self.current(), Ordering::Release);
    }

    pub fn is_cancelled(&self, session: u64) -> bool {
        session != 0 && self.cancelled.load(Ordering::Acquire) == session
    }
}

pub struct EngineHandle {
    pub commands: Sender<EngineCommand>,
    pub updates: Receiver<EngineUpdate>,
    cancelled: Arc<AtomicBool>,
    ask_cancelled: Arc<AtomicBool>,
    sessions: Arc<DictationSessions>,
    worker: Option<JoinHandle<()>>,
}

impl EngineHandle {
    fn new(commands: Sender<EngineCommand>, updates: Receiver<EngineUpdate>) -> Self {
        Self {
            commands,
            updates,
            cancelled: Arc::default(),
            ask_cancelled: Arc::default(),
            sessions: Arc::default(),
            worker: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn controlled() -> (Self, Receiver<EngineCommand>, Sender<EngineUpdate>) {
        let (commands, received) = mpsc::channel();
        let (updates, incoming) = mpsc::channel();
        (Self::new(commands, incoming), received, updates)
    }

    /// Invalidates the active dictation at once, before the queued Cancel
    /// command reaches a worker that may be busy finishing a Stop.
    pub fn cancel_dictation(&self) {
        eprintln!("Koett: dictation cancelled");
        self.sessions.cancel_current();
    }

    pub fn dictation_cancelled(&self, session: u64) -> bool {
        self.sessions.is_cancelled(session)
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn begin_test_session(&self) -> u64 {
        self.sessions.begin()
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn finish_delivery(&self, session: u64) {
        let _ = self.sessions.delivering.compare_exchange(
            session,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn delivery_pending(&self) -> bool {
        self.sessions.delivering.load(Ordering::Acquire) != 0
    }

    pub fn cancel_ask(&self) {
        self.ask_cancelled.store(true, Ordering::Release);
    }
    pub fn stop(mut self) {
        self.cancel_ask();
        self.cancelled.store(true, Ordering::Release);
        crate::formatting::CANCELLED.store(true, Ordering::Release);
        model::SWITCH_CANCELLED.store(true, Ordering::Release);
        let _ = self.commands.send(EngineCommand::Quit);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for EngineHandle {
    fn drop(&mut self) {
        if self.worker.is_some() {
            let _ = self.commands.send(EngineCommand::Quit);
        }
    }
}

enum CaptureSource {
    Microphone,
    #[cfg(target_os = "windows")]
    WavFixture {
        path: std::path::PathBuf,
        fail_asr: bool,
    },
}

#[cfg(target_os = "windows")]
pub(crate) fn start_wav_lab(
    settings: Settings,
    path: std::path::PathBuf,
    fail_asr: bool,
) -> EngineHandle {
    start_source(settings, CaptureSource::WavFixture { path, fail_asr })
}

pub fn start(settings: Settings) -> EngineHandle {
    crate::transcription::recovery_repair::spawn();
    start_source(settings, CaptureSource::Microphone)
}

fn start_source(settings: Settings, source: CaptureSource) -> EngineHandle {
    let (commands, receive) = mpsc::channel();
    let (updates, incoming) = mpsc::channel();
    let mut handle = EngineHandle::new(commands, incoming);
    model::SWITCH_CANCELLED.store(false, Ordering::Release);
    let inbox = CommandInbox {
        receive,
        #[cfg(target_os = "linux")]
        post: handle.commands.clone(),
    };
    let (cancelled, ask_cancelled, sessions) = (
        handle.cancelled.clone(),
        handle.ask_cancelled.clone(),
        handle.sessions.clone(),
    );
    handle.worker = Some(thread::spawn(move || {
        run(
            settings,
            inbox,
            updates,
            cancelled,
            ask_cancelled,
            sessions,
            source,
        )
    }));
    handle
}

struct CommandInbox {
    receive: Receiver<EngineCommand>,
    #[cfg(target_os = "linux")]
    post: Sender<EngineCommand>,
}

fn run(
    mut settings: Settings,
    inbox: CommandInbox,
    updates: Sender<EngineUpdate>,
    cancelled: Arc<AtomicBool>,
    ask_cancelled: Arc<AtomicBool>,
    sessions: Arc<DictationSessions>,
    source: CaptureSource,
) {
    #[cfg(not(all(target_os = "linux", feature = "ask")))]
    let _ = ask_cancelled;
    let commands = inbox.receive;
    #[cfg(target_os = "linux")]
    let mut meetings =
        MeetingController::new(inbox.post, updates.clone(), &crate::linux::MEETING_ACTIVITY);
    let mut status = AppStatus::Starting;
    send_status(&updates, &status);

    if cancelled.load(Ordering::Acquire) {
        return;
    }
    // Startup owns the command receiver until a model has actually loaded.
    let Some((model_directory, mut transcription)) =
        first_model::start(&mut settings, &updates, &cancelled, &commands)
    else {
        return;
    };
    let mut model = model_name(&model_directory);
    if cancelled.load(Ordering::Acquire) {
        return;
    }
    let mut dictionary = DictionarySync {
        entries: settings.dictionary.clone(),
        checked: Instant::now(),
    };

    let _ = updates.send(EngineUpdate::ActiveModel(model.clone()));
    set_status(&updates, &mut status, AppStatus::Ready);

    #[cfg(target_os = "linux")]
    use crate::linux::media::MediaController;
    #[cfg(target_os = "windows")]
    use crate::windows::media_control::MediaController;
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let media = match MediaController::new() {
        Ok(media) => Some(media),
        Err(error) => {
            let _ = updates.send(EngineUpdate::Notice(format!(
                "Media control unavailable: {error}"
            )));
            None
        }
    };
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let resume_media = || {
        if let Some(media) = &media {
            media_notice(&updates, media.resume());
        }
    };
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let resume_media = || {};
    let mut cleaner = None;
    let mut preparation = None;
    if dictation_text::needs_formatting(&settings) {
        preparation = Some(start_formatting(settings.formatting, updates.clone()));
    }
    let mut recording: Option<Recording> = None;
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let mut media_job: Option<MediaJob> = None;
    #[cfg(all(target_os = "linux", feature = "ask"))]
    let mut ask = Ask::Idle;
    loop {
        #[cfg(target_os = "linux")]
        meetings.check_sources(std::time::Instant::now());
        #[cfg(all(target_os = "linux", feature = "ask"))]
        ask.pump(&updates, ask_cancelled.load(Ordering::Acquire));
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        if let Some(job) = media_job.take() {
            media_job = job.poll(&transcription, &updates);
            if media_job.is_none() {
                set_status(&updates, &mut status, AppStatus::Ready);
            }
        }
        if status == AppStatus::Ready
            && let Some((receiver, _)) = &preparation
            && let Ok(result) = receiver.try_recv()
        {
            let (_, worker) = preparation.take().expect("pending preparation");
            let notice = match result {
                Ok((mut candidate, formatting)) => {
                    // Dropping the cleaner joins its worker.
                    candidate.supervisor = Some(worker);
                    if crate::formatting::CANCELLED.load(Ordering::Acquire) {
                        "S1-mini setup cancelled".into()
                    } else {
                        match Settings::update(|current| current.formatting = formatting) {
                            Ok(()) => {
                                cleaner = Some(candidate);
                                settings.formatting = formatting;
                                "S1-mini ready".into()
                            }
                            Err(error) => error,
                        }
                    }
                }
                Err(error) => {
                    let _ = worker.join();
                    format!("Raw active: {error}")
                }
            };
            let _ = updates.send(EngineUpdate::Notice(notice));
            let _ = updates.send(EngineUpdate::FormattingBusy(false));
            send_status(&updates, &status);
        }
        #[cfg(all(target_os = "linux", feature = "ask"))]
        let capture_start = ask.poll_capture(&updates);
        #[cfg(not(all(target_os = "linux", feature = "ask")))]
        let capture_start = false;
        let command = if capture_start {
            EngineCommand::Start
        } else if let Some(active) = &mut recording {
            match commands.recv_timeout(active.wait()) {
                Ok(command) => command,
                // Pausing doesn't wake this wait, so look again before acting: paused
                // time doesn't count toward the limit.
                Err(RecvTimeoutError::Timeout) if !active.wait().is_zero() => continue,
                Err(RecvTimeoutError::Timeout) if !active.warned => {
                    active.warned = true;
                    let _ = updates.send(EngineUpdate::Notice(LIMIT_WARNING.to_string()));
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => recording_limit_reached(&updates, active.limit),
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match commands.recv_timeout(Duration::from_millis(50)) {
                Ok(command) => command,
                Err(RecvTimeoutError::Timeout) => {
                    dictionary.sync(&transcription);
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        };
        #[cfg(target_os = "linux")]
        let command = match command {
            EngineCommand::Meeting(call) => {
                #[cfg(feature = "ask")]
                let ask_idle = matches!(ask, Ask::Idle);
                #[cfg(not(feature = "ask"))]
                let ask_idle = true;
                let free = ask_idle
                    && status == AppStatus::Ready
                    && media_job.is_none()
                    && preparation.is_none()
                    && sessions.delivering.load(Ordering::Acquire) == 0;
                meetings.dispatch(call, free, &settings);
                continue;
            }
            EngineCommand::MeetingEvent(event) => {
                meetings.receive(event, std::time::Instant::now());
                continue;
            }
            command if meetings.reserves_engine() && command.conflicts_with_meeting() => {
                let _ = updates.send(EngineUpdate::Meeting(MeetingUpdate::Issue(
                    crate::linux::MEETING_BUSY_MESSAGE.into(),
                )));
                if status == AppStatus::Ready {
                    send_status(&updates, &status);
                }
                continue;
            }
            command => command,
        };
        #[cfg(all(target_os = "linux", feature = "ask"))]
        let command = match route(command, &status, ask.phase()) {
            Route::Ignore => continue,
            Route::BeginAsk => {
                begin_ask(&mut ask, &ask_cancelled, &updates);
                continue;
            }
            Route::EndAsk { cancel, then_start } => {
                if cancel {
                    ask_cancelled.store(true, Ordering::Release);
                }
                if ask.take_question().is_some()
                    && let Some(active) = recording.take()
                {
                    meetings.end_dictation(Instant::now());
                    active.discard(if cancel {
                        "question cancelled"
                    } else {
                        "question dropped"
                    });
                    resume_media();
                    set_status(&updates, &mut status, AppStatus::Ready);
                }
                ask = Ask::Idle;
                send_ask(&updates, ask_cancelled_notice());
                if !then_start {
                    continue;
                }
                EngineCommand::Start
            }
            Route::Run(command, effect) => {
                ask.apply(effect, &updates);
                command
            }
        };
        match command {
            #[cfg(target_os = "linux")]
            EngineCommand::Meeting(_)
            | EngineCommand::MeetingEvent(_)
            | EngineCommand::Ask
            | EngineCommand::CancelAsk
            | EngineCommand::AskStart
            | EngineCommand::AskStop => continue,
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            EngineCommand::Media(source) => {
                if status != AppStatus::Ready || preparation.is_some() {
                    #[cfg(target_os = "windows")]
                    let _ = updates.send(EngineUpdate::Notice(
                        "@media-rejected:Koett is busy; try again when ready".into(),
                    ));
                    continue;
                }
                let progress_updates = updates.clone();
                match crate::media_transcription::Fetch::start(source, move |phase| {
                    let _ = progress_updates.send(EngineUpdate::Notice(phase.into()));
                }) {
                    Ok(fetch) => {
                        media_job = Some(MediaJob::Fetching(fetch));
                        set_status(&updates, &mut status, AppStatus::Transcribing);
                    }
                    Err(error) => {
                        let _ = updates.send(EngineUpdate::Notice(error));
                        #[cfg(target_os = "windows")]
                        send_status(&updates, &status);
                    }
                }
            }
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            EngineCommand::CancelMedia => {
                if let Some(job) = &media_job {
                    job.cancelled().store(true, Ordering::Release);
                }
            }
            EngineCommand::Quit => break,
            EngineCommand::Formatting(formatting) if status == AppStatus::Ready => {
                if preparation.is_some() {
                    continue;
                }
                if formatting.enabled && cleaner.is_none() {
                    preparation = Some(start_formatting(formatting, updates.clone()));
                } else {
                    match Settings::update(|current| current.formatting = formatting) {
                        Ok(()) => {
                            settings.formatting = formatting;
                            if !dictation_text::needs_formatting(&settings) {
                                cleaner = None;
                            }
                        }
                        Err(error) => {
                            let _ = updates.send(EngineUpdate::Notice(format!(
                                "S1-mini settings were not saved: {error}"
                            )));
                        }
                    }
                    let _ = updates.send(EngineUpdate::FormattingBusy(false));
                    send_status(&updates, &status);
                }
            }
            EngineCommand::Formatting(_) => {
                let _ = updates.send(EngineUpdate::Notice(
                    "Stop recording before changing formatting".into(),
                ));
            }

            EngineCommand::SwitchModel(selection) if status == AppStatus::Ready => {
                if !begin_model_switch(&cancelled, &model::SWITCH_CANCELLED) {
                    break;
                }
                set_status(&updates, &mut status, AppStatus::Starting);
                let failure = match prepare_engine(selection, None, &dictionary.entries, &updates) {
                    Ok((_, worker)) if model::SWITCH_CANCELLED.load(Ordering::Acquire) => {
                        worker.stop();
                        None
                    }
                    Ok((directory, worker)) => match Settings::update(|current| {
                        current.selected_model = selection;
                        current.model_directory = None;
                    }) {
                        Ok(()) => {
                            std::mem::replace(&mut transcription, worker).stop();
                            model = model_name(&directory);
                            let _ = updates.send(EngineUpdate::ActiveModel(model.clone()));
                            None
                        }
                        Err(error) => {
                            worker.stop();
                            Some(error)
                        }
                    },
                    Err(error) => Some(model::downloads::failed(selection, error)),
                };
                if let Some(error) = failure {
                    let _ = updates.send(EngineUpdate::Notice(format!("@model-notice:{error}")));
                }
                set_status(&updates, &mut status, AppStatus::Ready);
            }
            EngineCommand::SwitchModel(_) => {
                let _ = updates.send(EngineUpdate::Notice(
                    "@model-notice:Stop recording before changing models".into(),
                ));
            }
            EngineCommand::Toggle | EngineCommand::Start if status == AppStatus::Ready => {
                #[cfg(target_os = "windows")]
                send_status(&updates, &AppStatus::Starting);
                match Settings::load() {
                    Ok(current) => settings = current,
                    Err(error) => {
                        let _ = updates.send(EngineUpdate::Notice(format!(
                            "Settings unavailable; using last valid input settings: {error}"
                        )));
                    }
                }
                // An app-mode rule added since launch may need S1-mini; start it the same
                // non-blocking way launch does.
                if dictation_text::needs_formatting(&settings)
                    && cleaner.is_none()
                    && preparation.is_none()
                {
                    preparation = Some(start_formatting(settings.formatting, updates.clone()));
                }
                let input_resolution = match &source {
                    CaptureSource::Microphone => {
                        crate::audio::resolve_recording_input(settings.microphone.as_deref())
                    }
                    #[cfg(target_os = "windows")]
                    CaptureSource::WavFixture { .. } => Ok(settings.microphone.clone()),
                };
                let mut input_notice = None;
                if let Ok(replacement) = &input_resolution
                    && replacement != &settings.microphone
                {
                    let previous = std::mem::replace(&mut settings.microphone, replacement.clone());
                    let saved = Settings::update(|latest| {
                        if latest.microphone == previous {
                            latest.microphone = replacement.clone();
                        }
                    });
                    input_notice = Some(match saved {
                        Ok(()) => "Selected microphone unavailable; replacement input saved".into(),
                        Err(error) => format!(
                            "Selected microphone unavailable; using replacement input for this recording. Could not save: {error}"
                        ),
                    });
                }
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                if input_resolution.is_ok()
                    && settings.pause_media
                    && let Some(media) = &media
                {
                    media_notice(&updates, media.pause());
                }
                #[cfg(all(target_os = "linux", feature = "ask"))]
                let offline = matches!(ask, Ask::Listening { .. });
                #[cfg(not(all(target_os = "linux", feature = "ask")))]
                let offline = false;
                let limit = Duration::from_secs(u64::from(settings.recording_limit_minutes) * 60);
                match input_resolution
                    .and_then(|_| match &source {
                        CaptureSource::Microphone => {
                            MicrophoneRecorder::start_streaming_with_device(
                                settings.microphone.as_deref(),
                            )
                        }
                        #[cfg(target_os = "windows")]
                        CaptureSource::WavFixture { path, .. } => {
                            crate::audio::windows_capture::start_wav_proxy(path)
                        }
                    })
                    .and_then(|started| Recording::start(started, &transcription, offline, limit))
                {
                    Ok(active) => {
                        sessions.begin();
                        let levels = active.levels.clone();
                        recording = Some(active);
                        #[cfg(target_os = "linux")]
                        meetings.begin_dictation(Instant::now());
                        set_status(&updates, &mut status, AppStatus::Recording);
                        let _ = updates.send(EngineUpdate::RecordingStarted(levels));
                    }
                    Err(error) => {
                        #[cfg(all(target_os = "linux", feature = "ask"))]
                        if ask.take_question().is_some() {
                            send_ask(&updates, serde_json::json!({"error": error}));
                        }
                        resume_media();
                        recover_from_error(&updates, &mut status, error);
                    }
                }
                if let Some(notice) = input_notice {
                    let _ = updates.send(EngineUpdate::Notice(notice));
                }
            }
            EngineCommand::Toggle | EngineCommand::Stop if status == AppStatus::Recording => {
                let Some(active) = recording.take() else {
                    continue;
                };
                #[cfg(target_os = "linux")]
                meetings.end_dictation(Instant::now());
                set_status(&updates, &mut status, AppStatus::Transcribing);

                #[cfg(all(target_os = "linux", feature = "ask"))]
                if matches!(ask, Ask::Listening { .. }) {
                    send_ask(
                        &updates,
                        serde_json::json!({"phase": "Transcribing locally…"}),
                    );
                }
                let (audio, audio_file, session) = active.finish();
                resume_media();
                let result = audio.and_then(|(audio, warning)| {
                    #[cfg(target_os = "windows")]
                    if matches!(&source, CaptureSource::WavFixture { fail_asr: true, .. }) {
                        drop(session);
                        transcription.stop_for_windows_lab();
                        return transcription.transcribe(audio);
                    }
                    if let Some(warning) = warning {
                        let _ = updates.send(EngineUpdate::Notice(warning));
                        drop(session);
                        transcription.transcribe(audio)
                    } else {
                        transcription.finish(session, audio)
                    }
                });
                match result {
                    Ok(mut transcript) => {
                        #[cfg(all(target_os = "linux", feature = "ask"))]
                        if let Some(asked) = ask.take_question() {
                            let heard = (transcript.text, audio_file);
                            ask = answer_question(heard, asked, &model, &ask_cancelled, &updates);
                            set_status(&updates, &mut status, AppStatus::Ready);
                            continue;
                        }
                        let session = sessions.current();
                        if sessions.is_cancelled(session) {
                            keep_audio(audio_file, "cancelled");
                            let _ =
                                updates.send(EngineUpdate::Notice("Dictation cancelled".into()));
                            set_status(&updates, &mut status, AppStatus::Ready);
                            continue;
                        }
                        let spelling = Settings::load()
                            .map(|saved| saved.dictionary)
                            .unwrap_or_else(|_| dictionary.entries.clone());
                        let mode = dictation_text::app_mode(&settings);
                        if let Some(notice) = dictation_text::language_notice(&settings, &mode) {
                            let _ = updates.send(EngineUpdate::Notice(notice));
                        }
                        let prepared =
                            prepare_dictation_text(&mut transcript, &spelling, &mode, |text| {
                                cleaner
                                    .as_mut()
                                    .filter(|_| mode.formatting.enabled && !text.is_empty())
                                    .map(|active| active.clean(text, mode.formatting))
                            });
                        if let Err(error) = prepared {
                            let _ =
                                updates.send(EngineUpdate::Notice(format!("Raw active: {error}")));
                            if cleaner.as_ref().is_some_and(|active| active.stalled()) {
                                cleaner = None;
                            }
                        }
                        match audio_file {
                            Some(file) if transcript.text.trim().is_empty() => {
                                file.keep("no speech heard")
                            }
                            Some(file) => file.await_history(session),
                            None => {}
                        }
                        #[cfg(target_os = "linux")]
                        sessions.delivering.store(session, Ordering::Release);
                        let _ = updates.send(EngineUpdate::TranscriptReady {
                            model: model.clone(),
                            transcript,
                            session,
                        });
                        set_status(&updates, &mut status, AppStatus::Ready);
                    }
                    Err(error) => {
                        keep_audio(audio_file, "transcription failed");
                        #[cfg(all(target_os = "linux", feature = "ask"))]
                        if ask.take_question().is_some() {
                            send_ask(&updates, serde_json::json!({"error": error}));
                        }
                        recover_from_error(&updates, &mut status, error);
                    }
                }
            }
            EngineCommand::Cancel if status == AppStatus::Recording => {
                sessions.cancel_current();
                if let Some(active) = recording.take() {
                    #[cfg(target_os = "linux")]
                    meetings.end_dictation(Instant::now());
                    active.discard("cancelled");
                }
                #[cfg(all(target_os = "linux", feature = "ask"))]
                if ask.take_question().is_some() {
                    send_ask(&updates, ask_cancelled_notice());
                }
                resume_media();
                set_status(&updates, &mut status, AppStatus::Ready);
                let _ = updates.send(EngineUpdate::Notice("Dictation cancelled".into()));
            }
            // A Cancel that queued behind Stop was already applied through
            // `EngineHandle::cancel_dictation`; nothing is left to stop.
            EngineCommand::Toggle
            | EngineCommand::Start
            | EngineCommand::Stop
            | EngineCommand::Cancel => {}
        }
    }
    if let Some(active) = recording.take() {
        #[cfg(target_os = "linux")]
        meetings.end_dictation(Instant::now());
        active.discard("Koett quit while recording");
    }
    #[cfg(target_os = "linux")]
    meetings.shutdown();
    crate::formatting::CANCELLED.store(true, Ordering::Release);
    if let Some((receiver, worker)) = preparation {
        drop(receiver);
        let _ = worker.join();
    }
    drop(cleaner);
    resume_media();
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    drop(media_job);
    transcription.stop();
}

type FormattingPreparation = (
    Receiver<Result<(crate::formatting::Cleaner, crate::formatting::Formatting), String>>,
    JoinHandle<()>,
);
fn start_formatting(
    formatting: crate::formatting::Formatting,
    updates: Sender<EngineUpdate>,
) -> FormattingPreparation {
    crate::formatting::CANCELLED.store(false, Ordering::Release);
    let _ = updates.send(EngineUpdate::FormattingBusy(true));
    let (sender, receiver) = mpsc::channel();
    let worker = thread::spawn(move || {
        let result = crate::formatting::Cleaner::prepare(|message| {
            let _ = updates.send(EngineUpdate::Notice(message));
        });
        match result {
            Ok(mut cleaner) => {
                let (keepalive, lifetime) = mpsc::channel();
                cleaner.keepalive = Some(keepalive);
                let _ = sender.send(Ok((cleaner, formatting)));
                let _ = lifetime.recv();
            }
            Err(error) => {
                let _ = sender.send(Err(error));
            }
        }
    });
    (receiver, worker)
}

/// Downloads the model if needed and loads it; `directory` overrides the download.
/// Cancelled through `model::SWITCH_CANCELLED`.
fn prepare_engine(
    selection: model::LocalModel,
    directory: Option<std::path::PathBuf>,
    dictionary: &[crate::dictionary::DictionaryEntry],
    updates: &Sender<EngineUpdate>,
) -> Result<(std::path::PathBuf, TranscriptionWorker), String> {
    let ensure = |selection| {
        model::ensure_model(selection, &model::SWITCH_CANCELLED, |progress| {
            let _ = updates.send(EngineUpdate::ModelProgress(progress));
        })
    };
    let directory = match directory {
        Some(path) => path,
        None => ensure(selection)?,
    };
    let worker = load_worker(&directory, selection, dictionary, ensure);
    #[cfg(target_os = "windows")]
    let worker = worker.map_err(|error| {
        model::report_model_result(selection, Err(error), &model::SWITCH_CANCELLED).unwrap_err()
    });
    Ok((directory, worker?))
}

fn load_worker(
    directory: &Path,
    selection: model::LocalModel,
    dictionary: &[crate::dictionary::DictionaryEntry],
    ensure: impl Fn(model::LocalModel) -> Result<std::path::PathBuf, String>,
) -> Result<TranscriptionWorker, String> {
    if selection == model::LocalModel::Nemotron {
        if !cfg!(any(target_os = "linux", target_os = "windows")) {
            return Err(
                "Nemotron streaming is currently supported on Linux and Windows only".into(),
            );
        }
        let nemotron = crate::transcription::NemotronTranscriber::load(directory)?;
        let backup = ensure(model::LocalModel::Compact)?;
        TranscriptionWorker::start_with_nemotron(
            ParakeetTranscriber::load_with_dictionary(&backup, 2, dictionary)?,
            Some(nemotron),
        )
    } else if selection.is_cohere() {
        TranscriptionWorker::start(CohereTranscriber::load(directory, 4)?)
    } else {
        TranscriptionWorker::start(ParakeetTranscriber::load_with_dictionary(
            directory, 2, dictionary,
        )?)
    }
}

struct DictionarySync {
    entries: Vec<crate::dictionary::DictionaryEntry>,
    checked: Instant,
}

impl DictionarySync {
    fn sync(&mut self, worker: &TranscriptionWorker) {
        if self.checked.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.checked = Instant::now();
        if let Ok(saved) = Settings::load()
            && saved.dictionary != self.entries
        {
            self.entries = saved.dictionary;
            worker.set_dictionary(self.entries.clone());
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub const MEDIA_ERROR: &str = "@media-error:";

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn media_notice(updates: &Sender<EngineUpdate>, result: Result<(), String>) {
    if let Err(error) = result {
        let _ = updates.send(EngineUpdate::Notice(format!("Media control: {error}")));
    }
}

fn recover_from_error(updates: &Sender<EngineUpdate>, status: &mut AppStatus, error: String) {
    send_error(updates, error);
    *status = AppStatus::Ready;
    #[cfg(target_os = "windows")]
    send_status(updates, status);
}

pub const LIMIT_WARNING: &str = "1 minute left";
const LIMIT_WARNING_BEFORE: Duration = Duration::from_secs(60);
const PAUSE_POLL: Duration = Duration::from_millis(250);

pub fn is_limit_notice(text: &str) -> bool {
    text.starts_with("Stopped at the ") && text.ends_with("-minute limit")
}

/// How long the recording loop may wait; zero means the next limit step is due.
/// Paused recordings keep polling and never come due.
fn limit_wait(started: Instant, levels: &AudioLevels, limit: Duration, warned: bool) -> Duration {
    if levels.paused() {
        return PAUSE_POLL;
    }
    let recorded = started.elapsed().saturating_sub(levels.paused_time());
    until_next_limit_step(limit, recorded, warned)
}

/// How long to wait for a command before the warning, then before the stop.
fn until_next_limit_step(limit: Duration, elapsed: Duration, warned: bool) -> Duration {
    if warned {
        limit
    } else {
        limit.saturating_sub(LIMIT_WARNING_BEFORE)
    }
    .saturating_sub(elapsed)
}

fn recording_limit_reached(updates: &Sender<EngineUpdate>, limit: Duration) -> EngineCommand {
    if std::env::var_os("KOETT_CAPTURE_TIMINGS").is_some()
        && let Ok(elapsed) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
    {
        eprintln!("capture_limit_stop_unix_ns={}", elapsed.as_nanos());
    }
    let notice = format!("Stopped at the {}-minute limit", limit.as_secs() / 60);
    let _ = updates.send(EngineUpdate::Notice(notice));
    EngineCommand::Toggle
}

fn keep_audio(audio: Option<SpooledAudio>, reason: &str) {
    if let Some(audio) = audio {
        audio.keep(reason);
    }
}

fn send_status(updates: &Sender<EngineUpdate>, status: &AppStatus) {
    let _ = updates.send(EngineUpdate::Status(status.clone()));
}

fn set_status(updates: &Sender<EngineUpdate>, status: &mut AppStatus, next: AppStatus) {
    *status = next;
    send_status(updates, status);
}

fn send_error(updates: &Sender<EngineUpdate>, error: String) {
    let _ = updates.send(EngineUpdate::Status(AppStatus::Error(error)));
}

fn begin_model_switch(shutdown: &AtomicBool, setup_cancelled: &AtomicBool) -> bool {
    if shutdown.load(Ordering::Acquire) {
        return false;
    }
    setup_cancelled.store(false, Ordering::Release);
    if shutdown.load(Ordering::Acquire) {
        setup_cancelled.store(true, Ordering::Release);
        return false;
    }
    true
}

fn model_name(directory: &Path) -> String {
    directory
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("local-model")
        .to_string()
}

type CapturedAudio = Result<(AudioRecording, Option<String>), String>;

/// The dictation or question being captured. Exists exactly while recording.
struct Recording {
    recorder: MicrophoneRecorder,
    /// The live recording's copy on disk; see `transcription::recovery`.
    spool: Option<recovery::Spool>,
    session: BackgroundSession,
    levels: AudioLevels,
    started: Instant,
    limit: Duration,
    warned: bool,
}

impl Recording {
    fn start(
        (recorder, chunks): (MicrophoneRecorder, Receiver<Vec<f32>>),
        transcription: &TranscriptionWorker,
        offline: bool,
        limit: Duration,
    ) -> Result<Self, String> {
        let rate = recorder.sample_rate();
        let (spool, chunks) = recovery::spool(rate, chunks);
        let session = if offline {
            transcription.record_offline(rate, chunks)
        } else {
            transcription.record(rate, chunks)
        };
        match session {
            Ok(session) => Ok(Self {
                levels: recorder.levels(),
                recorder,
                spool,
                session,
                started: Instant::now(),
                limit,
                warned: false,
            }),
            Err(error) => {
                drop(recorder);
                keep_audio(
                    spool.and_then(recovery::Spool::finish),
                    "recording failed to start",
                );
                Err(error)
            }
        }
    }

    /// How long the loop may wait for a command; zero means the next limit step is due.
    fn wait(&self) -> Duration {
        limit_wait(self.started, &self.levels, self.limit, self.warned)
    }

    /// Stops capture: the audio, its copy on disk and the live transcription.
    fn finish(self) -> (CapturedAudio, Option<SpooledAudio>, BackgroundSession) {
        let audio = self.recorder.finish_with_warning();
        let spool = self.spool.and_then(recovery::Spool::finish);
        (audio, spool, self.session)
    }

    /// Drops the recording and keeps its audio on disk for recovery.
    fn discard(self, reason: &str) {
        drop(self.recorder);
        keep_audio(self.spool.and_then(recovery::Spool::finish), reason);
        drop(self.session);
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
enum MediaJob {
    Fetching(crate::media_transcription::Fetch),
    /// Keeps the fetch, whose drop cancels the job, and the download, which holds the audio.
    Transcribing(
        crate::media_transcription::Fetch,
        crate::media_transcription::Download,
        Receiver<Result<String, String>>,
    ),
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
impl MediaJob {
    fn cancelled(&self) -> &AtomicBool {
        match self {
            Self::Fetching(fetch) | Self::Transcribing(fetch, ..) => &fetch.cancelled,
        }
    }

    /// Moves the job on; `None` once it ended and said how.
    fn poll(self, worker: &TranscriptionWorker, updates: &Sender<EngineUpdate>) -> Option<Self> {
        let (fetch, failure) = match self {
            Self::Fetching(fetch) => match fetch.reply.try_recv() {
                Err(_) => return Some(Self::Fetching(fetch)),
                Ok(Ok(audio)) => {
                    let _ = updates.send(EngineUpdate::Notice("Transcribing locally…".into()));
                    match worker.media_request(audio.pcm.clone(), fetch.cancelled.clone()) {
                        Ok(reply) => return Some(Self::Transcribing(fetch, audio, reply)),
                        Err(error) => (fetch, error),
                    }
                }
                Ok(Err(error)) => (fetch, error),
            },
            Self::Transcribing(fetch, audio, reply) => match reply.try_recv() {
                Err(_) => return Some(Self::Transcribing(fetch, audio, reply)),
                Ok(Ok(text)) => {
                    save_media(&audio, worker.media_model(), &text, updates);
                    let _ = updates.send(EngineUpdate::Notice(format!("@media-result:{text}")));
                    return None;
                }
                Ok(Err(error)) => (fetch, error),
            },
        };
        // A failed job says so on the pill; cancelling it was the user's own doing.
        let notice = if fetch.cancelled.load(Ordering::Acquire) {
            failure
        } else {
            format!("{MEDIA_ERROR}{failure}")
        };
        let _ = updates.send(EngineUpdate::Notice(notice));
        None
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn save_media(
    audio: &crate::media_transcription::Download,
    model: &str,
    text: &str,
    updates: &Sender<EngineUpdate>,
) {
    let notice = match crate::media_transcription::save(&audio.title, &audio.source, model, text) {
        Ok(path)
            if path.parent().and_then(Path::file_name)
                == Some(std::ffi::OsStr::new("Failed Transcripts")) =>
        {
            "Media saved in transcript recovery".into()
        }
        #[cfg(target_os = "windows")]
        Ok(path) if crate::paths::history_database().as_ref() == Ok(&path) => {
            "Media saved in History · Media file unavailable".into()
        }
        Ok(_) => return,
        Err(error) => format!("Media storage failed: {error}. Copy the result before quitting"),
    };
    let _ = updates.send(EngineUpdate::Notice(notice));
}

#[cfg(all(target_os = "linux", feature = "ask"))]
mod ask {
    use super::*;

    /// Where Ask is. Speech, when configured, lives as long as the Ask that prepared it.
    pub(super) enum Ask {
        Idle,
        Capturing {
            capture: crate::assistant::screen::Capture,
            speech: Option<crate::assistant::speech::Speech>,
        },
        /// The question is being recorded against this screenshot.
        Listening {
            image: Vec<u8>,
            speech: Option<crate::assistant::speech::Speech>,
        },
        /// Stays after the answer finished so its speech can play out.
        Answering {
            answer: crate::assistant::Answer,
            speech: Option<crate::assistant::speech::Speech>,
        },
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum AskPhase {
        Idle,
        Capturing,
        Listening,
        Answering,
    }

    pub(super) enum Route {
        Ignore,
        BeginAsk,
        /// Ends Ask; discards a question being recorded. `then_start` begins a dictation.
        EndAsk {
            cancel: bool,
            then_start: bool,
        },
        Run(EngineCommand, AskEffect),
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum AskEffect {
        Keep,
        /// Stops speech and any screen capture.
        Silence,
        /// Also ends a shown answer.
        End,
    }

    /// Decides what a command means for Ask, before anything runs.
    pub(super) fn route(command: EngineCommand, status: &AppStatus, ask: AskPhase) -> Route {
        use EngineCommand as C;
        let question = *status == AppStatus::Recording && ask == AskPhase::Listening;
        match command {
            C::Ask | C::AskStop if question => Route::Run(C::Stop, AskEffect::Keep),
            C::Ask | C::AskStart if *status == AppStatus::Ready && ask != AskPhase::Capturing => {
                Route::BeginAsk
            }
            C::Ask | C::AskStart | C::AskStop => Route::Ignore,
            C::CancelAsk => Route::EndAsk {
                cancel: true,
                then_start: false,
            },
            C::Start | C::Toggle | C::Stop if question => Route::EndAsk {
                cancel: false,
                then_start: !matches!(command, C::Stop),
            },
            C::Stop => Route::Run(command, AskEffect::Keep),
            C::Start | C::Toggle if ask == AskPhase::Listening => {
                Route::Run(command, AskEffect::Keep)
            }
            C::Start | C::Toggle | C::Media(_) => Route::Run(command, AskEffect::End),
            command => Route::Run(command, AskEffect::Silence),
        }
    }

    impl Ask {
        pub(super) fn phase(&self) -> AskPhase {
            match self {
                Self::Idle => AskPhase::Idle,
                Self::Capturing { .. } => AskPhase::Capturing,
                Self::Listening { .. } => AskPhase::Listening,
                Self::Answering { .. } => AskPhase::Answering,
            }
        }

        fn mute(&mut self) {
            if let Self::Capturing { speech, .. }
            | Self::Listening { speech, .. }
            | Self::Answering { speech, .. } = self
            {
                *speech = None;
            }
        }

        pub(super) fn apply(&mut self, effect: AskEffect, updates: &Sender<EngineUpdate>) {
            match (effect, &*self) {
                (AskEffect::Keep, _) => {}
                (AskEffect::End, Self::Answering { .. }) => {
                    send_ask(updates, ask_cancelled_notice());
                    *self = Self::Idle;
                }
                (_, Self::Capturing { .. }) => *self = Self::Idle,
                _ => self.mute(),
            }
        }

        /// Ends Listening and hands back its screenshot and speech.
        pub(super) fn take_question(
            &mut self,
        ) -> Option<(Vec<u8>, Option<crate::assistant::speech::Speech>)> {
            match std::mem::replace(self, Self::Idle) {
                Self::Listening { image, speech } => Some((image, speech)),
                other => {
                    *self = other;
                    None
                }
            }
        }

        /// Forwards speech notices and answer text.
        pub(super) fn pump(&mut self, updates: &Sender<EngineUpdate>, cancelled: bool) {
            if let Self::Listening {
                speech: Some(active),
                ..
            }
            | Self::Answering {
                speech: Some(active),
                ..
            } = self
            {
                for notice in active.notices.try_iter() {
                    send_ask(updates, serde_json::json!({"speech_notice": notice}));
                }
            }
            if cancelled {
                self.mute();
            }
            let Self::Answering { answer, speech } = self else {
                return;
            };
            for event in answer.updates.try_iter() {
                let value = match event {
                    crate::assistant::Update::Delta(text) => {
                        if let Some(active) = speech {
                            active.append(&text);
                        }
                        serde_json::json!({"delta": text})
                    }
                    crate::assistant::Update::Finished(Ok(())) => {
                        if let Some(active) = speech {
                            active.finish();
                        }
                        serde_json::json!({"phase": "Done"})
                    }
                    crate::assistant::Update::Finished(Err(error)) => {
                        *speech = None;
                        serde_json::json!({"error": error})
                    }
                };
                send_ask(updates, value);
            }
        }

        /// True when the screenshot arrived and the question's recording should start.
        pub(super) fn poll_capture(&mut self, updates: &Sender<EngineUpdate>) -> bool {
            let Self::Capturing { capture, speech } = self else {
                return false;
            };
            let Ok(result) = capture.result.try_recv() else {
                return false;
            };
            let speech = speech.take();
            match result {
                Ok(image) => {
                    *self = Self::Listening { image, speech };
                    send_ask(
                        updates,
                        serde_json::json!({"reset": true, "phase": "Listening…", "screen": true}),
                    );
                    true
                }
                Err(error) => {
                    *self = Self::Idle;
                    send_ask(
                        updates,
                        serde_json::json!({"error": error, "screen": false}),
                    );
                    false
                }
            }
        }
    }

    pub(super) fn begin_ask(ask: &mut Ask, cancelled: &AtomicBool, updates: &Sender<EngineUpdate>) {
        *ask = Ask::Idle;
        cancelled.store(false, Ordering::Release);
        let prepared = crate::assistant::Configuration::load().and_then(|config| {
            config.validate()?;
            if !config.enabled {
                return Err("Enable Ask in provider configuration first".into());
            }
            let (hidden, ready) = mpsc::channel();
            let _ = updates.send(EngineUpdate::PrepareAsk(hidden));
            match ready.recv_timeout(Duration::from_secs(2)) {
                Ok(()) if !cancelled.load(Ordering::Acquire) => Ok(()),
                _ => Err("Could not prepare screen capture; try Ask again".into()),
            }
        });
        if let Err(error) = prepared {
            send_ask(updates, serde_json::json!({"error": error}));
            return;
        }
        let capture = crate::assistant::screen::Capture::default();
        let speech = match crate::assistant::speech::Configuration::load() {
            Ok(config) => crate::assistant::speech::Speech::prepare(config),
            Err(error) => {
                send_ask(updates, serde_json::json!({"speech_notice": error}));
                None
            }
        };
        *ask = Ask::Capturing { capture, speech };
    }

    /// Saves the heard question and starts its answer.
    pub(super) fn answer_question(
        (question, audio_file): (String, Option<SpooledAudio>),
        (image, speech): (Vec<u8>, Option<crate::assistant::speech::Speech>),
        model: &str,
        cancelled: &Arc<AtomicBool>,
        updates: &Sender<EngineUpdate>,
    ) -> Ask {
        let storage = crate::history::append_question_resilient(model, &question);
        match audio_file {
            Some(file) if question.trim().is_empty() => file.keep("no question heard"),
            Some(file) if storage.is_ok() => file.discard(),
            Some(file) => file.keep("question unsaved"),
            None => {}
        }
        let warning = match storage {
            Ok(None) => None,
            Ok(Some(_)) => Some("Question saved in recovery".to_string()),
            Err(error) => Some(error),
        };
        let stopped = cancelled.load(Ordering::Acquire);
        let phase = if stopped { "Cancelled" } else { "Answering…" };
        send_ask(
            updates,
            serde_json::json!({"question": question, "warning": warning, "phase": phase}),
        );
        if stopped {
            return Ask::Idle;
        }
        if question.trim().is_empty() {
            send_ask(
                updates,
                serde_json::json!({"error": "No question heard; try Ask again"}),
            );
            return Ask::Idle;
        }
        match crate::assistant::Configuration::load() {
            Ok(config) => Ask::Answering {
                answer: crate::assistant::Answer::start(question, image, config, cancelled.clone()),
                speech,
            },
            Err(error) => {
                send_ask(updates, serde_json::json!({"error": error}));
                Ask::Idle
            }
        }
    }

    pub(super) fn send_ask(updates: &Sender<EngineUpdate>, value: serde_json::Value) {
        let _ = updates.send(EngineUpdate::Ask(value));
    }

    pub(super) fn ask_cancelled_notice() -> serde_json::Value {
        serde_json::json!({"phase": "Cancelled", "speech_notice": ""})
    }
    #[cfg(test)]
    mod tests {
        use super::{AskPhase as P, Route, route};
        use crate::runtime::EngineCommand as C;
        use crate::state::AppStatus::{Ready, Recording};

        fn show(route: Route) -> String {
            match route {
                Route::Ignore => "ignore".into(),
                Route::BeginAsk => "begin".into(),
                Route::EndAsk { cancel, then_start } => format!("end {cancel} {then_start}"),
                Route::Run(command, effect) => {
                    let name = match command {
                        C::Stop => "Stop",
                        C::Start => "Start",
                        C::Toggle => "Toggle",
                        C::Media(_) => "Media",
                        C::Cancel => "Cancel",
                        C::Quit => "Quit",
                        _ => "other",
                    };
                    format!("{name} {effect:?}")
                }
            }
        }

        #[test]
        fn commands_route_by_engine_and_ask_phase() {
            let cases = [
                (Recording, P::Listening, C::Ask, "Stop Keep"),
                (Recording, P::Listening, C::AskStop, "Stop Keep"),
                (Ready, P::Idle, C::AskStart, "begin"),
                (Ready, P::Answering, C::Ask, "begin"),
                (Ready, P::Capturing, C::Ask, "ignore"),
                (Recording, P::Idle, C::Ask, "ignore"),
                (Ready, P::Idle, C::AskStop, "ignore"),
                (Recording, P::Listening, C::CancelAsk, "end true false"),
                (Recording, P::Listening, C::Stop, "end false false"),
                (Recording, P::Listening, C::Toggle, "end false true"),
                (Ready, P::Listening, C::Start, "Start Keep"),
                (Ready, P::Answering, C::Toggle, "Toggle End"),
                (Ready, P::Answering, C::Stop, "Stop Keep"),
                (Ready, P::Answering, C::Media(String::new()), "Media End"),
                (Ready, P::Capturing, C::Cancel, "Cancel Silence"),
                (Ready, P::Idle, C::Quit, "Quit Silence"),
            ];
            for (status, phase, command, expected) in cases {
                let routed = show(route(command, &status, phase));
                assert_eq!(routed, expected, "{status:?} {phase:?}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[test]
    fn capture_error_reports_error_then_ready_to_the_desktop() {
        let (send, receive) = mpsc::channel();
        let mut status = AppStatus::Recording;
        recover_from_error(&send, &mut status, "Device removed".into());
        assert!(matches!(
            receive.recv().unwrap(),
            EngineUpdate::Status(AppStatus::Error(_))
        ));
        assert!(matches!(
            receive.recv().unwrap(),
            EngineUpdate::Status(AppStatus::Ready)
        ));
        assert_eq!(status, AppStatus::Ready);
    }
    #[test]
    fn recording_limit_stops_the_recording_and_says_why() {
        let (updates, received) = mpsc::channel();
        assert!(matches!(
            recording_limit_reached(&updates, Duration::from_secs(60 * 60)),
            EngineCommand::Toggle
        ));
        assert!(matches!(
            received.try_recv(),
            Ok(EngineUpdate::Notice(message))
                if message == "Stopped at the 60-minute limit"
                    && is_limit_notice(&message)
        ));
        assert!(!is_limit_notice(LIMIT_WARNING));
    }

    #[test]
    fn paused_time_does_not_count_toward_the_limit() {
        let levels = AudioLevels::new();
        let limit = Duration::from_secs(60 * 60);
        let started = Instant::now() - Duration::from_secs(59 * 60 + 1);
        assert!(limit_wait(started, &levels, limit, false).is_zero());
        levels.set_paused(true);
        assert_eq!(limit_wait(started, &levels, limit, false), PAUSE_POLL);
        std::thread::sleep(Duration::from_millis(30));
        levels.set_paused(false);
        assert!(levels.paused_time() >= Duration::from_millis(30));
    }

    #[test]
    fn the_warning_comes_a_minute_before_the_stop() {
        let limit = Duration::from_secs(60 * 60);
        let wait = |elapsed, warned| {
            until_next_limit_step(limit, Duration::from_secs(elapsed), warned).as_secs()
        };
        assert_eq!(wait(0, false), 59 * 60);
        assert_eq!(wait(11 * 60, false), 48 * 60);
        assert_eq!(wait(59 * 60, false), 0);
        assert_eq!(wait(59 * 60, true), 60);
        assert_eq!(wait(60 * 60, true), 0);
        assert_eq!(wait(61 * 60, true), 0);
    }

    #[test]
    fn shutdown_cannot_be_reset_by_queued_model_setup() {
        let shutdown = AtomicBool::new(true);
        let setup = AtomicBool::new(true);
        assert!(!begin_model_switch(&shutdown, &setup));
        assert!(setup.load(Ordering::Acquire));
        shutdown.store(false, Ordering::Release);
        assert!(begin_model_switch(&shutdown, &setup));
        assert!(!setup.load(Ordering::Acquire));
    }

    #[test]
    fn model_name_uses_the_model_folder() {
        assert_eq!(
            model_name(Path::new("models/parakeet-110m")),
            "parakeet-110m"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dictation_and_ask_commands_do_not_conflict_with_meetings() {
        for allowed in [
            EngineCommand::Start,
            EngineCommand::Stop,
            EngineCommand::Toggle,
            EngineCommand::Cancel,
            EngineCommand::Ask,
            EngineCommand::CancelAsk,
            EngineCommand::AskStart,
            EngineCommand::AskStop,
            EngineCommand::Formatting(crate::formatting::Formatting::default()),
            EngineCommand::CancelMedia,
            EngineCommand::Quit,
            EngineCommand::Meeting(MeetingCall::desktop(
                crate::meeting::MeetingRequest::Shortcut,
            )),
        ] {
            assert!(!allowed.conflicts_with_meeting());
        }
        assert!(EngineCommand::SwitchModel(model::LocalModel::Compact).conflicts_with_meeting());
        assert!(EngineCommand::Media("https://example.com".into()).conflicts_with_meeting());
    }
}
