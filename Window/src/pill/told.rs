//! What the engine tells the pill to show.

use serde::Deserialize;

use crate::palette::Rgb;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Hidden,
    /// Listening, with a clock.
    Live,
    /// Writing the words down.
    Wait,
    /// A meeting is being saved.
    Still,
    /// What was said.
    Words,
    /// A short message.
    Note,
    /// Something went wrong.
    Problem,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Light {
    #[default]
    Calm,
    Dictation,
    Ask,
    Media,
    Drawing,
    Meeting,
    MeetingDrawing,
    Confirm,
    Issue,
}

impl Light {
    pub fn colour(self) -> Rgb {
        match self {
            Light::Calm => [255.0; 3],
            Light::Dictation => [255.0, 125.0, 102.0],
            Light::Ask => [200.0, 120.0, 255.0],
            Light::Media => [86.0, 214.0, 150.0],
            Light::Drawing | Light::MeetingDrawing => [255.0, 79.0, 66.0],
            Light::Meeting | Light::Confirm => [140.0, 148.0, 255.0],
            Light::Issue => [255.0, 178.0, 56.0],
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Button {
    pub id: String,
    pub label: String,
    /// Shown only while the pointer is over the pill.
    pub hover: bool,
    /// Not ready to be pressed yet.
    pub waiting: bool,
    pub strong: bool,
}

/// The engine's word on what to show.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct Told {
    pub phase: Phase,
    pub text: String,
    /// What was said before the last breath.
    pub said: String,
    pub level: f32,
    /// The other side of a meeting.
    pub them: Option<f32>,
    /// How much is written down, 0..1.
    pub progress: Option<f32>,
    pub light: Light,
    pub glow: bool,
    /// On its way out, unless the pointer comes back.
    pub leaving: bool,
    pub notice: Option<String>,
    /// Buttons over the pill.
    pub lane: Vec<Button>,
    /// Buttons inside the pill.
    pub inside: Vec<Button>,
}

impl Default for Told {
    fn default() -> Self {
        Told {
            phase: Phase::Hidden,
            text: String::new(),
            said: String::new(),
            level: 0.0,
            them: None,
            progress: None,
            light: Light::Calm,
            glow: true,
            leaving: false,
            notice: None,
            lane: Vec::new(),
            inside: Vec::new(),
        }
    }
}
