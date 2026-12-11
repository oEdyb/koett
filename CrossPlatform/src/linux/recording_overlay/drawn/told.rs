//! What the engine and the drawn pill say to each other, a JSON line at a time.
use super::super::stage::Light;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Look {
    Hidden,
    Live,
    Wait,
    Still,
    Words,
    Note,
    Problem,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub(super) struct Button {
    pub(super) id: &'static str,
    pub(super) label: &'static str,
    pub(super) hover: bool,
    pub(super) waiting: bool,
    pub(super) strong: bool,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct Told {
    pub(super) phase: Look,
    pub(super) text: String,
    /// The last phrase heard at a pause while recording.
    pub(super) said: String,
    pub(super) level: f64,
    pub(super) them: Option<f64>,
    pub(super) progress: Option<f64>,
    pub(super) light: &'static str,
    pub(super) glow: bool,
    pub(super) leaving: bool,
    pub(super) notice: Option<String>,
    pub(super) lane: Vec<Button>,
    pub(super) inside: Vec<Button>,
}

impl Told {
    pub(super) fn hidden() -> Self {
        Self {
            phase: Look::Hidden,
            text: String::new(),
            said: String::new(),
            level: 0.0,
            them: None,
            progress: None,
            light: Light::Calm.name(),
            glow: true,
            leaving: false,
            notice: None,
            lane: Vec::new(),
            inside: Vec::new(),
        }
    }
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Said {
    Ready(bool),
    Shown(bool),
    Hover(bool),
    Press(String),
    Moved(bool),
    Failed(bool),
}
