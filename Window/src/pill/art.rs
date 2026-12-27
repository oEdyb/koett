//! The little landscape inside the pill: the voice as mountains or as bars under an open sky, and the calmer looks.

use crate::paint::{self, Disc, Grid, Ridge};
use crate::palette::{Moment, Palette, Rgb, Weather, lerp, mix, pixel, unpixel};
use crate::scene::Style;
use crate::terrain::{self, Curve, Noise2};
use serde_json::{Map, Value};

pub const SIZE: f32 = 2.0;
pub const HEIGHT: f32 = 48.0;
/// The pill behind everything drawn on it.
pub const BACK: Rgb = [16.0, 13.0, 20.0];
const CALM: Rgb = [34.0, 29.0, 42.0];
const CALM_EDGE: Rgb = [150.0, 134.0, 150.0];
const CALM_THEM: Rgb = [44.0, 46.0, 78.0];
const THEM: Rgb = [92.0, 104.0, 190.0];
const BAR: Rgb = [244.0, 238.0, 232.0];
const BAR_THEM: Rgb = [150.0, 158.0, 255.0];
/// The bright stone that caps each bar, warm for me and cool for them.
const TIP: Rgb = [255.0, 226.0, 160.0];
const TIP_THEM: Rgb = [156.0, 238.0, 255.0];
/// How far a bar's foot takes on the sky's color.
const STEM_SKY: f32 = 0.42;
/// Pixels a loud voice reaches up from the bottom of the pill, leaving the sky above open.
const WAVE: f32 = 16.0;
/// Pixels over which the mountains rise at the left edge and at the clock.
const EDGE: f32 = 14.0;
/// Pixels kept behind the clock, where the newest sound comes in.
pub const CLOCK: usize = 22;
/// The same when it shows hours.
const LONG_CLOCK: usize = 34;

/// How the landscape draws the sound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wave {
    /// The voice raises the nearest mountains, and theirs the ones behind.
    #[default]
    Mountains,
    /// Bars standing on the bottom of the pill.
    Bottom,
    /// The same bars, grown both ways from the middle.
    Centered,
}

impl Wave {
    /// Where window.json keeps it.
    pub const KEY: &str = "pill_waveform";
    pub const ALL: [Wave; 3] = [Wave::Mountains, Wave::Bottom, Wave::Centered];

    pub fn id(self) -> &'static str {
        match self {
            Wave::Mountains => "mountains",
            Wave::Bottom => "bottom",
            Wave::Centered => "centered",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Wave::Mountains => "Mountains",
            Wave::Bottom => "Bottom bars",
            Wave::Centered => "Centered bars",
        }
    }

    /// The saved one; missing or unknown is the mountains.
    pub fn saved(all: &Map<String, Value>) -> Wave {
        let id = all
            .get(Self::KEY)
            .and_then(Value::as_str)
            .unwrap_or_default();
        Self::ALL
            .into_iter()
            .find(|w| w.id().eq_ignore_ascii_case(id))
            .unwrap_or_default()
    }
}

/// Recent audio levels for the recording display.
pub struct Voice<'a> {
    /// Heights 0..1, one per pixel, newest last.
    pub mine: &'a [f32],
    pub theirs: Option<&'a [f32]>,
    pub amp: f32,
}

pub enum Show<'a> {
    Listening(Voice<'a>),
    /// Writing the words down: how far the sun has come, 0..1.
    Writing(f32),
    /// A whole day: every talk's mountain where it happened, and where now is (0..1).
    Still,
    Empty,
}

pub struct Art {
    pub grid: Grid,
    sky: Grid,
    land: Grid,
    noise: Noise2,
    near: Curve,
    far: Curve,
    /// Seconds on the clock of the lights in the sky, when there are any.
    pub lights: Option<f32>,
    pub wave: Wave,
}

impl Art {
    pub fn new() -> Self {
        Art {
            grid: Grid::default(),
            sky: Grid::default(),
            land: Grid::default(),
            noise: Noise2::new(),
            near: Curve::new(44, 70),
            far: Curve::new(21, 40),
            lights: None,
            wave: Wave::Mountains,
        }
    }

    /// `drift` moves the far mountains; `clock` is in seconds.
    pub fn paint(
        &mut self,
        width: f32,
        style: Style,
        moment: Moment,
        show: &Show,
        drift: f32,
        clock: f64,
    ) {
        for g in [&mut self.grid, &mut self.sky, &mut self.land] {
            g.fit(width, HEIGHT, SIZE);
        }
        self.grid.px.fill(pixel(BACK));
        match (show, style) {
            (Show::Empty, _) => {}
            (_, Style::Full) => self.landscape(moment, show, drift, false),
            (_, Style::Calm) => self.calm(show),
            (_, Style::Plain) => self.bars(show, clock),
        }
    }

    /// The landscape in full light, as if nothing had to be read on it.
    pub fn paint_bright(&mut self, width: f32, moment: Moment, show: &Show, drift: f32) {
        self.paint(width, Style::Plain, moment, &Show::Empty, 0.0, 0.0);
        self.landscape(moment, show, drift, true);
    }

    fn landscape(&mut self, moment: Moment, show: &Show, drift: f32, bright: bool) {
        const DIM: [f32; 4] = [0.8, 0.62, 0.42, 0.28];
        let p = moment.palette(false);
        let night = moment.sun().elevation < -5.5;
        let sky = Palette {
            sky: std::array::from_fn(|i| {
                if bright {
                    p.sky[i]
                } else {
                    mix(p.sky[i], BACK, DIM[i])
                }
            }),
            glow: if self.lights.is_some() {
                0.0
            } else {
                p.glow * 0.4
            },
            ..p
        };
        let (n, width) = (self.grid.w, self.grid.w as f32 * SIZE);
        let (amp, mine, theirs) = match show {
            Show::Listening(v) => (v.amp, heights(v.mine, n), v.theirs.map(|t| heights(t, n))),
            _ => (0.0, vec![0.2; n], None),
        };
        let (x, y) = match show {
            Show::Writing(k) => (
                lerp(-12.0, width - 44.0, *k),
                30.0 - (k * std::f32::consts::PI).sin() * 14.0,
            ),
            _ if theirs.is_some() => (150.0, if night { 18.0 } else { 27.0 }),
            _ => (192.0, if night { 18.0 } else { 27.0 }),
        };
        let disc = Disc {
            x,
            y: y - amp * 3.0,
            r: if night { 9.0 } else { 11.0 },
            phase: night.then(|| moment.moon()),
        };
        paint::sky(&mut self.sky, &sky, 44.0, disc, None, &self.noise);
        if let Some(t) = self.lights {
            paint::lights(
                &mut self.sky,
                &p,
                disc,
                &mine,
                theirs.as_deref(),
                t,
                &self.noise,
            );
        }

        let along = |c: &Curve, scale: f32, speed: f32| -> Vec<f32> {
            (0..n)
                .map(|i| c.at((i as f32 / n as f32 * scale + drift * speed) % 1.0))
                .collect()
        };
        // Mountains raise the land with the voices; bars are drawn over it on their own, so the land stays calm behind them.
        let listening = matches!(show, Show::Listening(_));
        let mountains = self.wave == Wave::Mountains;
        let voiced = listening && mountains;
        let them = theirs.as_ref().filter(|_| mountains);
        let floor = vec![0.2; n];
        let middle = them
            .cloned()
            .unwrap_or_else(|| along(&self.near, 0.25, 1.4));
        let back = along(&self.far, 0.16, 0.5);
        let halo = if self.lights.is_some() { 0 } else { 10 };
        let ridge = |y, amp, shape, near, hot, rock| Ridge {
            y,
            amp,
            shape,
            near,
            mist: 1.0,
            hot,
            halo,
            rock,
        };
        let ridges = [
            ridge(
                49.0,
                if voiced { 35.0 } else { 3.0 },
                if voiced { &mine[..] } else { &floor[..] },
                1.0,
                if voiced { 0.3 } else { 0.0 },
                Some(if bright { p.ground[0] } else { BACK }),
            ),
            ridge(
                47.0,
                if them.is_some() { 33.0 } else { 15.0 },
                &middle[..],
                if them.is_some() { 0.1 } else { 0.6 },
                0.0,
                them.is_some().then_some(THEM),
            ),
            ridge(46.0, 24.0, &back[..], 0.25, 0.0, None),
        ];
        let land = Palette {
            mist: mix(p.mist, BACK, 0.5),
            ..p
        };
        paint::land(&mut self.land, &land, &Weather::default(), &ridges);
        for ((to, sky), land) in self.grid.px.iter_mut().zip(&self.sky.px).zip(&self.land.px) {
            *to = match land >> 24 {
                0 => *sky,
                255 => *land,
                a => pixel(mix(unpixel(*sky), unpixel(*land), a as f32 / 255.0)),
            };
        }
        if listening && !mountains {
            self.stand(
                &mine,
                theirs.as_deref(),
                p.sky[1],
                self.wave == Wave::Centered,
            );
        }
    }

    /// The louder speaker sets the color. Each bar fades toward the sky color at its base,
    /// or, `centered`, at the middle of the pill it grows both ways from.
    fn stand(&mut self, mine: &[f32], theirs: Option<&[f32]>, sky: Rgb, centered: bool) {
        let (n, rows) = (self.grid.w, self.grid.h);
        let half = rows / 2;
        for x in (1..n).step_by(3) {
            let them = theirs.map_or(0.0, |t| t[x]);
            let (v, c, tip) = if them > mine[x] {
                (them, BAR_THEM, TIP_THEM)
            } else {
                (mine[x], BAR, TIP)
            };
            // Silence, and the faded ends of the pill, get no bar; anything else at least a dot.
            if v <= 0.0 {
                continue;
            }
            // The rows the bar covers, top..end.
            let (top, end) = if centered {
                let reach = ((v * WAVE / 2.0).round() as usize).clamp(1, half - 2);
                (half - reach, half + reach)
            } else {
                (
                    rows - ((v * WAVE).round() as usize).clamp(1, rows - 2),
                    rows,
                )
            };
            // Shade the pixels around the bar where what is behind is bright, so it stays apart from sky and sun.
            let mut shade = |x: usize, y: usize| {
                let i = y * n + x;
                let rgb = unpixel(self.grid.px[i]);
                let light = (rgb[0] * 0.3 + rgb[1] * 0.59 + rgb[2] * 0.11) / 255.0;
                let k = ((light - 0.35) / 0.4).clamp(0.0, 1.0) * 0.6;
                if k > 0.0 {
                    self.grid.px[i] = pixel(mix(rgb, BACK, k));
                }
            };
            shade(x, top - 1);
            if end < rows {
                shade(x, end);
            }
            for y in top - 1..(end + 1).min(rows) {
                shade(x - 1, y);
                if x + 1 < n {
                    shade(x + 1, y);
                }
            }
            let foot = mix(c, sky, STEM_SKY);
            let tall = if centered {
                (end - top) as f32 / 2.0
            } else {
                (end - top) as f32
            };
            for y in top..end {
                let from_tip = if centered {
                    (y - top).min(end - 1 - y)
                } else {
                    y - top
                };
                self.grid.px[y * n + x] = pixel(if from_tip == 0 {
                    tip
                } else {
                    mix(c, foot, from_tip as f32 / tall)
                });
            }
        }
    }

    fn calm(&mut self, show: &Show) {
        let (n, rows) = (self.grid.w, self.grid.h);
        let edge = pixel(CALM_EDGE);
        let mut hill = |shape: &[f32], amp: f32, rock: Rgb| {
            for (x, v) in shape.iter().enumerate() {
                let top = ((49.0 - amp * v) / SIZE).clamp(0.0, rows as f32) as usize;
                for y in top..rows {
                    self.grid.px[y * n + x] = pixel(rock);
                }
            }
        };
        match show {
            Show::Listening(v) => {
                if let Some(theirs) = v.theirs {
                    hill(&heights(theirs, n), 32.0, CALM_THEM);
                }
                hill(&heights(v.mine, n), 34.0, CALM);
                let back = pixel(BACK);
                for x in 0..n {
                    if let Some(y) = (0..rows).find(|y| self.grid.px[y * n + x] != back) {
                        self.grid.px[y * n + x] = edge;
                    }
                }
            }
            _ => hill(&vec![0.2; n], 3.0, CALM),
        }
        if let Show::Writing(k) = show {
            let from = (k * (n as f32 - 30.0)) as usize + 8;
            for x in from..(from + 12).min(n) {
                self.grid.px[20 * n + x] = edge;
            }
        }
    }

    fn bars(&mut self, show: &Show, clock: f64) {
        let (n, middle) = (self.grid.w, self.grid.h / 2);
        for x in (9..n.saturating_sub(36)).step_by(2) {
            let (v, c) = match show {
                Show::Listening(voice) => {
                    let mine = voice.mine[column(voice.mine, x, n)];
                    let theirs = voice.theirs.map_or(0.0, |t| t[column(t, x, n)]);
                    if theirs > mine {
                        (theirs, BAR_THEM)
                    } else {
                        (mine, BAR)
                    }
                }
                Show::Writing(_) => (
                    0.06 + 0.1
                        * (x as f32 * 0.12 - (clock * 9.0 % 1000.0) as f32)
                            .sin()
                            .max(0.0),
                    BAR,
                ),
                _ => (0.06, BAR),
            };
            let h = ((v * 9.0).round() as usize).clamp(1, middle);
            for y in middle - h..middle + h {
                self.grid.px[y * n + x] = pixel(c);
            }
        }
    }
}

/// Pixels kept behind the clock in a pill `n` pixels wide.
fn clock(n: usize) -> usize {
    if n as f32 * SIZE > super::face::WIDTH {
        LONG_CLOCK
    } else {
        CLOCK
    }
}

/// Where in the recorded heights pixel `x` of `n` looks.
fn column(levels: &[f32], x: usize, n: usize) -> usize {
    (levels.len() + x)
        .saturating_sub(n - clock(n))
        .min(levels.len() - 1)
}

fn heights(levels: &[f32], n: usize) -> Vec<f32> {
    (0..n)
        .map(|x| {
            let newest = (n - clock(n)) as f32 - x as f32;
            levels[column(levels, x, n)] * (x as f32 / EDGE).min(newest / EDGE).clamp(0.0, 1.0)
        })
        .collect()
}

/// A sentence as its own small postcard.
pub fn postcard(text: &str, moment: Moment, noise: &Noise2) -> Grid {
    const POINTS: f32 = 30.0;
    let p = moment.palette(false);
    let (mut grid, mut land) = (Grid::default(), Grid::default());
    grid.fit(POINTS, POINTS, SIZE);
    land.fit(POINTS, POINTS, SIZE);
    paint::sky(
        &mut grid,
        &p,
        26.0,
        Disc {
            x: 20.0,
            y: 10.0,
            r: 4.0,
            phase: None,
        },
        None,
        noise,
    );
    let seed = terrain::seed(text);
    let shape = terrain::columns(&terrain::ridge(text), grid.w, seed);
    let back = terrain::columns(&terrain::ridge(text), grid.w, seed.wrapping_add(3));
    let ridge = |y, amp, shape, near| Ridge {
        y,
        amp,
        shape,
        near,
        mist: 1.0,
        hot: 0.0,
        halo: 0,
        rock: None,
    };
    paint::land(
        &mut land,
        &p,
        &Weather::default(),
        &[
            ridge(32.0, 18.0, &shape, 1.0),
            ridge(26.0, 12.0, &back, 0.35),
        ],
    );
    for (to, from) in grid.px.iter_mut().zip(&land.px) {
        if *from != 0 {
            *to = *from;
        }
    }
    grid
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: f32 = 320.0;

    fn saved(json: &str) -> Wave {
        Wave::saved(&serde_json::from_str(json).unwrap())
    }

    #[test]
    fn waveform_reads_its_saved_name_and_falls_back_to_mountains() {
        assert_eq!(saved("{}"), Wave::Mountains);
        assert_eq!(saved(r#"{"pill_waveform": "mountains"}"#), Wave::Mountains);
        assert_eq!(saved(r#"{"pill_waveform": "bottom"}"#), Wave::Bottom);
        assert_eq!(
            saved(r#"{"pill_waveform": "Centered", "pill": "full"}"#),
            Wave::Centered
        );
        assert_eq!(saved(r#"{"pill_waveform": "zigzag"}"#), Wave::Mountains);
        assert_eq!(saved(r#"{"pill_waveform": 2}"#), Wave::Mountains);
        assert_eq!(saved(r#"{"pill_waveform": null}"#), Wave::Mountains);
        for wave in Wave::ALL {
            assert_eq!(
                saved(&format!(r#"{{"pill_waveform": "{}"}}"#, wave.id())),
                wave
            );
        }
    }

    /// One frame of the full pill at dusk.
    fn frame(wave: Wave, mine: &[f32], theirs: Option<&[f32]>) -> Grid {
        let mut art = Art::new();
        art.wave = wave;
        let moment = Moment {
            day_of_year: 172,
            minute: 915,
            utc_offset_minutes: 0,
            unix: 0,
        };
        art.paint(
            WIDTH,
            Style::Full,
            moment,
            &Show::Listening(Voice {
                mine,
                theirs,
                amp: 0.4,
            }),
            0.0,
            0.0,
        );
        art.grid
    }

    fn n() -> usize {
        (WIDTH / SIZE) as usize
    }

    /// Talk that rises and falls, loud only where `loud` says.
    fn talk(loud: impl Fn(usize) -> bool) -> Vec<f32> {
        (0..n())
            .map(|x| {
                if loud(x) {
                    0.35 + 0.6 * (x as f32 * 0.37).sin().abs()
                } else {
                    0.0
                }
            })
            .collect()
    }

    /// The rows of column `x` that hold a bar's tip of this color.
    fn tips(g: &Grid, x: usize, tip: Rgb) -> Vec<usize> {
        (0..g.h)
            .filter(|y| g.px[y * g.w + x] == pixel(tip))
            .collect()
    }

    fn count(g: &Grid, tip: Rgb) -> usize {
        g.px.iter().filter(|p| **p == pixel(tip)).count()
    }

    #[test]
    fn quiet_draws_no_bars_and_calm_land() {
        let silence = vec![0.0; n()];
        for wave in [Wave::Bottom, Wave::Centered] {
            let quiet = frame(wave, &silence, Some(&silence));
            assert_eq!(count(&quiet, TIP) + count(&quiet, TIP_THEM), 0, "{wave:?}");
            // With nothing to draw, every waveform of bars shows the same calm land.
            assert!(
                quiet.px == frame(Wave::Bottom, &silence, Some(&silence)).px,
                "{wave:?}"
            );
        }
        let mountains = frame(Wave::Mountains, &silence, None);
        assert_eq!(count(&mountains, TIP), 0);
    }

    #[test]
    fn speech_draws_each_waveform_its_own_way() {
        let silence = vec![0.0; n()];
        let speech = talk(|_| true);
        // Mountains: the voice lifts the land into the sky; no bars.
        let (still, loud) = (
            frame(Wave::Mountains, &silence, None),
            frame(Wave::Mountains, &speech, None),
        );
        let top = |g: &Grid| g.px[..g.w * g.h / 2].to_vec();
        let lifted = top(&still)
            .iter()
            .zip(top(&loud))
            .filter(|(a, b)| **a != *b)
            .count();
        assert!(lifted > n(), "mountains barely moved: {lifted}");
        assert_eq!(count(&loud, TIP), 0);

        let bottom = frame(Wave::Bottom, &speech, None);
        let centered = frame(Wave::Centered, &speech, None);
        let quiet = frame(Wave::Bottom, &silence, None);
        let (rows, half) = (bottom.h, bottom.h / 2);
        let mut bars = 0;
        for x in 0..n() {
            match (
                tips(&bottom, x, TIP).as_slice(),
                tips(&centered, x, TIP).as_slice(),
            ) {
                ([], []) => {}
                // One tip on a bar standing on the bottom; two, mirrored about the middle.
                (&[b], &[c0, c1]) => {
                    bars += 1;
                    assert!(b >= rows - WAVE as usize, "bottom tip at {b}");
                    assert_eq!(c0 + c1, 2 * half - 1, "centered tips {c0} and {c1} at {x}");
                    assert!(c0 >= 2 && c0 < half);
                    for y in b + 1..rows {
                        assert_ne!(
                            bottom.px[y * n() + x],
                            quiet.px[y * n() + x],
                            "empty stem at {x},{y}"
                        );
                    }
                }
                other => panic!("column {x}: {other:?}"),
            }
        }
        assert!(bars > n() / 4, "only {bars} bars");
        // The sky keeps its top rows, and the clock its corner.
        for g in [&bottom, &centered] {
            assert!(g.px[..g.w] == quiet.px[..g.w], "sky covered");
            for y in 0..rows {
                let corner = y * n() + n() - clock(n()) + 1..(y + 1) * n();
                assert!(
                    g.px[corner.clone()] == quiet.px[corner],
                    "clock covered in row {y}"
                );
            }
        }
    }

    #[test]
    fn meetings_keep_both_sides_apart() {
        let half = n() / 2;
        let mine = talk(|x| x < half);
        let theirs = talk(|x| x >= half);
        let side = |g: &Grid, tip: Rgb, range: std::ops::Range<usize>| {
            range.map(|x| tips(g, x, tip).len()).sum::<usize>()
        };
        // The newest sound comes in at the clock, so level `i` shows at pixel `i - clock`.
        let split = half - clock(n());
        for wave in [Wave::Bottom, Wave::Centered] {
            let g = frame(wave, &mine, Some(&theirs));
            assert!(
                side(&g, TIP, 0..split) > 0 && side(&g, TIP_THEM, 0..split) == 0,
                "{wave:?}: my half"
            );
            assert!(
                side(&g, TIP_THEM, split..n()) > 0 && side(&g, TIP, split..n()) == 0,
                "{wave:?}: their half"
            );
        }
        // Mountains: their voice raises its own blue range behind mine.
        let blue = |g: &Grid| {
            g.px.iter()
                .map(|p| unpixel(*p))
                .filter(|c| c[2] > c[0] + 40.0 && c[2] > 120.0)
                .count()
        };
        let alone = frame(Wave::Mountains, &mine, None);
        let meeting = frame(Wave::Mountains, &mine, Some(&theirs));
        assert!(
            blue(&meeting) > blue(&alone) + n(),
            "{} vs {}",
            blue(&meeting),
            blue(&alone)
        );
        assert_eq!(count(&meeting, TIP_THEM), 0);
    }
}
