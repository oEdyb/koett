//! How the pill looks.

use rune::{Color, El, ImageFilter, Live, Pixels, TextStyle, Tx, el, row, text};
use serde_json::json;

use super::art;
use super::say;
use super::told::{Light, Phase, Told};
use super::words::Looks;
use crate::look::color;
use crate::palette::Rgb;
use crate::scene::Style;

pub const HEIGHT: f32 = art::HEIGHT;
pub const WIDTH: f32 = 300.0;
/// A clock with hours needs a wider pill.
pub const WIDE: f32 = 332.0;

const CLOCK: TextStyle = TextStyle::new(15.0, 600.0).lh(20.0).features("tnum");
pub const SMALL: TextStyle = TextStyle::new(13.0, 500.0).lh(18.0);

/// Everything a drawn pill is made of. A clone shares the moving picture.
#[derive(Clone)]
pub struct Face {
    pub told: Told,
    pub style: Style,
    pub last_clock: String,
    pub pixels: Pixels,
    /// What it showed as the talking stopped, in full light.
    pub heard: Pixels,
    pub postcard: Pixels,
    pub glow: Live<Color>,
    /// The words in the sky.
    pub sky: Option<Looks>,
}

impl Face {
    pub fn new() -> Self {
        Face {
            told: Told::default(),
            style: Style::Full,
            last_clock: String::new(),
            pixels: Pixels::new(),
            heard: Pixels::new(),
            postcard: Pixels::new(),
            glow: Live::new(Color::TRANSPARENT),
            sky: None,
        }
    }

    pub fn size(&self) -> (f32, f32) {
        let hours = self.told.phase != Phase::Words && self.told.text.matches(':').count() > 1;
        (if hours { WIDE } else { WIDTH }, HEIGHT)
    }

    /// The words in the sky, when this is the look for them.
    pub fn worded(&self) -> Option<&Looks> {
        self.sky.as_ref().filter(|_| self.style == Style::Full)
    }

    pub fn lit(&self) -> Rgb {
        match self.told.phase {
            Phase::Problem => Light::Issue.colour(),
            Phase::Live => self.told.light.colour(),
            Phase::Wait if self.told.light != Light::Dictation => self.told.light.colour(),
            _ => Light::Calm.colour(),
        }
    }
}

/// The pill itself, without what the pointer can do to it.
pub fn body<S: 'static>(s: &Face) -> El {
    let pw = s.size().0;
    let lit = s.lit();
    let drawing = matches!(s.told.light, Light::Drawing | Light::MeetingDrawing)
        && s.told.phase == Phase::Live;
    let (ring, edge) = match (s.told.glow, s.style) {
        _ if drawing => (2.0, color(lit, 1.0)),
        (false, _) | (_, Style::Plain) => (1.0, Color::WHITE.alpha(0.12)),
        (_, Style::Calm) => (1.0, color(lit, 0.2)),
        _ => (
            1.0,
            color(
                lit,
                if s.lit() == Light::Calm.colour() {
                    0.2
                } else {
                    0.34
                },
            ),
        ),
    };
    let back = color(art::BACK, 1.0);
    let picture = el()
        .pin(Some(0.0), Some(0.0), None, None)
        .size(pw, HEIGHT)
        .clip_rounded(HEIGHT / 2.0)
        .child(
            el().pin(Some(0.0), Some(0.0), None, None)
                .size(pw, HEIGHT)
                .pixels(&s.pixels)
                .image_filter(ImageFilter::Nearest),
        )
        .child(
            el().pin(Some(0.0), Some(0.0), None, None)
                .size(pw, HEIGHT)
                .linear_gradient(
                    std::f32::consts::FRAC_PI_2,
                    [
                        (0.0, back.alpha(0.0)),
                        (0.66, back.alpha(0.0)),
                        (0.84, back.alpha(0.9)),
                        (1.0, back.alpha(0.9)),
                    ],
                ),
        );
    let picture = match s.worded() {
        Some(words) => words.over(picture, pw),
        None => picture,
    };
    el().key("pill")
        .label("Koett")
        .hit()
        .size(pw, HEIGHT)
        .radius(HEIGHT / 2.0)
        .fill(back)
        .shadow(1.0, 30.0, Color::TRANSPARENT)
        .live_shadow(&s.glow)
        .shadow(6.0, 24.0, Color::BLACK.alpha(0.62))
        .child(picture)
        .child(words::<S>(s))
        // Over the picture, so the mountains never cover it.
        .child(
            el().pin(Some(0.0), Some(0.0), None, None)
                .size(pw, HEIGHT)
                .radius(HEIGHT / 2.0)
                .border(ring, edge),
        )
}

fn words<S: 'static>(s: &Face) -> El {
    let said = s.told.text.clone();
    let white = Color::WHITE;
    let line = row()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center_y();
    let clock = |t: String, a: f32| text(t).font(CLOCK).color(white.alpha(a)).nowrap();
    match s.told.phase {
        Phase::Live => line.justify_end().pr(17.0).child(clock(said, 1.0)),
        Phase::Still => line.justify_end().pr(17.0).child(clock(said, 0.6)),
        Phase::Wait if said.is_empty() || said.ends_with('%') => {
            let shown = if said.is_empty() {
                s.last_clock.clone()
            } else {
                said
            };
            line.justify_end().pr(17.0).child(clock(shown, 0.8))
        }
        Phase::Wait => line.center().child(clock(said, 1.0)),
        Phase::Words if s.worded().is_some() => line.justify_end().pr(10.0).child(buttons::<S>(s)),
        Phase::Words => line
            .pl(9.0)
            .pr(10.0)
            .gap(11.0)
            .child(
                el().size(30.0, 30.0).clip_rounded(15.0).child(
                    el().size(30.0, 30.0)
                        .pixels(&s.postcard)
                        .image_filter(ImageFilter::Nearest),
                ),
            )
            .child(
                text(said)
                    .font(CLOCK)
                    .color(white)
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(buttons::<S>(s)),
        Phase::Note | Phase::Problem if s.told.inside.is_empty() => line
            .center()
            .px(16.0)
            .child(text(said).font(CLOCK).color(white).truncate()),
        Phase::Note | Phase::Problem => line
            .pl(20.0)
            .pr(10.0)
            .gap(10.0)
            .child(
                text(said)
                    .font(CLOCK)
                    .color(white)
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(buttons::<S>(s)),
        Phase::Hidden => line,
    }
}

fn buttons<S: 'static>(s: &Face) -> El {
    s.told.inside.iter().fold(row().gap(6.0), |r, b| {
        let id = b.id.clone();
        r.child(
            row()
                .key(b.id.clone())
                .label(b.label.clone())
                .h(28.0)
                .px(12.0)
                .radius(14.0)
                .center()
                .hit()
                .fill(Color::WHITE.alpha(0.13))
                .hover_fill(Color::WHITE.alpha(0.22))
                .press_scale(0.96)
                .child(
                    text(b.label.clone())
                        .font(SMALL)
                        .color(Color::WHITE)
                        .nowrap(),
                )
                .on_press(move |_: &mut S, _: &mut Tx| say(json!({ "press": id }))),
        )
    })
}
