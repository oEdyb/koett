//! Only a first download needs a persistent progress pill and a shortcut lesson.
use crate::{settings::RecordingMode, shortcut::Shortcut};

#[derive(PartialEq, Eq)]
pub(super) enum Setup {
    Starting,
    Downloading,
    Interrupted,
    AwaitingShortcut,
    Ready,
}

impl Setup {
    pub(super) fn ready(
        &mut self,
        shortcut: Option<Shortcut>,
        mode: RecordingMode,
    ) -> Option<String> {
        match self {
            Self::Starting => {
                *self = Self::Ready;
                None
            }
            Self::Downloading | Self::AwaitingShortcut => {
                let Some(shortcut) = shortcut else {
                    if *self == Self::AwaitingShortcut {
                        return None;
                    }
                    *self = Self::AwaitingShortcut;
                    return Some("Choose a dictation shortcut".into());
                };
                let keys = shortcut.to_string().replace("Super+", "Win+");
                *self = Self::Ready;
                Some(match mode {
                    RecordingMode::Hold => format!("Hold {keys} to dictate"),
                    RecordingMode::Toggle => format!("{keys} to start and stop"),
                })
            }
            _ => None,
        }
    }
}

#[cfg(target_os = "windows")]
use super::*;

#[cfg(target_os = "windows")]
impl WindowsApp {
    pub(super) fn processing_request(&mut self, message: u32, value: usize) {
        use desktop::processing;
        if message == WM_CANCEL_SETUP {
            if processing::busy() {
                crate::model::SWITCH_CANCELLED.store(true, Ordering::Release);
                crate::formatting::CANCELLED.store(true, Ordering::Release);
            }
            return;
        }
        let retry = message == WM_CHANGE_MODEL && self.setup == Setup::Interrupted;
        if (!retry && self.status != AppStatus::Ready) || self.capture_pending || processing::busy()
        {
            if message == WM_CHANGE_MODEL {
                processing::model_message(
                    "Stop recording or finish setup before changing models".into(),
                );
            } else {
                processing::formatting_status(
                    "Stop recording or finish setup before changing formatting".into(),
                );
            }
            return;
        }
        let Some(engine) = &self.engine else {
            return;
        };
        if message == WM_CHANGE_MODEL {
            if let Some(model) = crate::model::LocalModel::ALL.get(value).copied() {
                processing::model_status("Switching model…".into(), true);
                if engine
                    .commands
                    .send(EngineCommand::SwitchModel(model))
                    .is_err()
                {
                    processing::model_status("Dictation engine is unavailable".into(), false);
                } else if retry {
                    self.setup = Setup::Downloading;
                    self.show_setup("Preparing model download…");
                }
            }
        } else if let Some(formatting) = processing::decode_formatting(value) {
            processing::formatting_status(if formatting.enabled {
                "Preparing S1-mini…".into()
            } else {
                "Raw dictation".into()
            });
            processing::formatting_busy(true);
            if engine
                .commands
                .send(EngineCommand::Formatting(formatting))
                .is_err()
            {
                processing::formatting_status("Dictation engine is unavailable".into());
                processing::formatting_busy(false);
            }
        }
    }

    pub(super) fn show_setup(&mut self, text: &str) {
        desktop::processing::model_status(text.into(), true);
        self.pill_state
            .setup_progress(text, self.clock.elapsed().as_millis() as u64);
    }

    pub(super) fn first_use_guidance(&mut self) {
        if let Some(text) = self
            .setup
            .ready(self.registered_shortcut, self.settings.recording_mode)
        {
            self.pill_state.set(
                pill_state::Phase::Guidance(text),
                self.clock.elapsed().as_millis() as u64,
            );
        }
    }

    pub(super) fn setup_failed(&mut self, error: String) {
        self.setup = Setup::Interrupted;
        self.update_tray();
        let reason = error.lines().next().unwrap_or("Model setup failed");
        desktop::processing::model_status(
            format!("Choose Switch model to retry or select another model.\n{reason}"),
            false,
        );
        self.pill_state.set(
            pill_state::Phase::Error {
                message: "Setup stopped · Switch model to retry".into(),
                rescue: false,
            },
            self.clock.elapsed().as_millis() as u64,
        );
        self.update_overlay();
        desktop::processing::open(self.hwnd);
        model_failure::present(&error);
    }

    pub(super) fn model_progress(&mut self, progress: crate::model::ModelProgress) {
        use crate::model::ModelProgress;
        let text = match progress {
            ModelProgress::Repairing => "Repairing model cache".to_string(),
            ModelProgress::Downloading { received, total } => {
                format!("Downloading model — {}%", received * 100 / total)
            }
            ModelProgress::Installing => "Installing model".to_string(),
            ModelProgress::Ready => "Loading model".to_string(),
        };
        if self.setup == Setup::Starting
            && matches!(
                progress,
                ModelProgress::Downloading { .. } | ModelProgress::Repairing
            )
        {
            self.setup = Setup::Downloading;
        }
        if self.setup == Setup::Downloading {
            self.pill_state
                .setup_progress(&text, self.clock.elapsed().as_millis() as u64);
        }
        desktop::processing::model_status(text.clone(), true);
        set_wide_array(&mut self.tray.szTip, &format!("Koett — {text}"));
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.tray) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guidance_waits_for_a_working_shortcut_and_only_shows_once() {
        let keys = Some("Ctrl+Alt+K".parse().unwrap());
        let mut setup = Setup::Downloading;
        assert_eq!(
            setup.ready(None, RecordingMode::Hold).as_deref(),
            Some("Choose a dictation shortcut")
        );
        assert_eq!(setup.ready(None, RecordingMode::Hold), None);
        assert_eq!(
            setup.ready(keys, RecordingMode::Hold).as_deref(),
            Some("Hold Ctrl+Alt+K to dictate")
        );
        assert_eq!(setup.ready(keys, RecordingMode::Hold), None);
        assert_eq!(Setup::Starting.ready(keys, RecordingMode::Toggle), None);
        assert_eq!(
            Setup::Downloading
                .ready(keys, RecordingMode::Toggle)
                .as_deref(),
            Some("Ctrl+Alt+K to start and stop")
        );
    }
}
