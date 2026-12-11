//! The little landscape inside the pill: the voice as mountains, the sun, and the calmer looks.

use crate::paint::{self, Disc, Grid, Ridge};
use crate::palette::{Moment, Palette, Rgb, Weather, lerp, mix, pixel, unpixel};
use crate::scene::Style;
use crate::terrain::{self, Curve, Noise2};

pub const SIZE: f32 = 2.0;
pub const HEIGHT: f32 = 48.0;
/// The pill behind everything drawn on it.
pub const BACK: Rgb = [16.0, 13.0, 20.0];
const CALM: Rgb = [34.0, 29.0, 42.0];
const CALM_EDGE: Rgb = [150.0, 134.0, 150.0];
const THEM: Rgb = [92.0, 104.0, 190.0];
const CALM_THEM: Rgb = [44.0, 46.0, 78.0];
const BAR: Rgb = [244.0, 238.0, 232.0];
const BAR_THEM: Rgb = [150.0, 158.0, 255.0];
/// Pixels over which the mountains rise at the left edge and at the clock.
const EDGE: f32 = 14.0;
/// Pixels kept behind the clock, where the newest sound comes in.
pub const CLOCK: usize = 22;
/// The same when it shows hours.
const LONG_CLOCK: usize = 34;

/// What the mountains show.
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
    Day { heights: &'a [f32], now: f32 },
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
    /// Today so far as mountains behind the voice, and where now is (0..1).
    pub today: Option<(Vec<f32>, f32)>,
    edges: Vec<(u32, u32)>,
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
            today: None,
            edges: Vec::new(),
        }
    }

    /// `drift` moves the far mountains; `clock` is in seconds.
    pub fn paint(&mut self, width: f32, style: Style, moment: Moment, show: &Show, drift: f32, clock: f64) {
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
        let sky = Palette { sky: std::array::from_fn(|i| if bright { p.sky[i] } else { mix(p.sky[i], BACK, DIM[i]) }), glow: if self.lights.is_some() { 0.0 } else { p.glow * 0.4 }, ..p };
        let (n, width) = (self.grid.w, self.grid.w as f32 * SIZE);
        let today = self.today.as_ref().map(|(h, now)| (fit(h, n), ((now * n as f32) as usize).min(n.saturating_sub(1))));
        let (amp, mine, theirs) = match (show, &today) {
            // The voice is today's newest mountain, rising where now is.
            (Show::Listening(v), Some((day, now))) => (v.amp, with_voice(day, v.mine, *now), v.theirs.map(|t| heights(t, n))),
            (Show::Still | Show::Writing(_), Some((day, _))) => (0.0, day.clone(), None),
            (Show::Listening(v), None) => (v.amp, heights(v.mine, n), v.theirs.map(|t| heights(t, n))),
            (Show::Day { heights, .. }, _) => (0.4, fit(heights, n), None),
            _ => (0.0, vec![0.2; n], None),
        };
        let (x, y) = match show {
            Show::Writing(k) => (lerp(-12.0, width - 44.0, *k), 30.0 - (k * std::f32::consts::PI).sin() * 14.0),
            // The sun stands over now, as high as it really is.
            Show::Day { now, .. } => (now * width, if night { 16.0 } else { (34.0 - moment.sun().elevation * 0.45).clamp(9.0, 36.0) }),
            _ if theirs.is_some() => (150.0, if night { 18.0 } else { 27.0 }),
            _ if today.is_some() => (today.as_ref().map_or(0.0, |t| t.1 as f32) * SIZE, if night { 18.0 } else { 27.0 }),
            _ => (192.0, if night { 18.0 } else { 27.0 }),
        };
        let disc = Disc { x, y: y - amp * 3.0, r: if night { 9.0 } else { 11.0 }, phase: night.then(|| moment.moon()) };
        paint::sky(&mut self.sky, &sky, 44.0, disc, None, &self.noise);
        if let Some(t) = self.lights {
            paint::lights(&mut self.sky, &p, disc, &mine, theirs.as_deref(), t, &self.noise);
        }

        let along = |c: &Curve, scale: f32, speed: f32| -> Vec<f32> {
            (0..n).map(|i| c.at((i as f32 / n as f32 * scale + drift * speed) % 1.0)).collect()
        };
        let middle = theirs.clone().unwrap_or_else(|| along(&self.near, 0.25, 1.4));
        let back = along(&self.far, 0.16, 0.5);
        let day = matches!(show, Show::Day { .. });
        let listening = matches!(show, Show::Listening(_) | Show::Day { .. }) || today.is_some();
        let halo = if self.lights.is_some() { 0 } else { 10 };
        let ridge = |y, amp, shape, near, hot, rock| Ridge { y, amp, shape, near, mist: 1.0, hot, halo, rock };
        let ridges = [
            ridge(49.0, if listening { 35.0 } else { 3.0 }, &mine[..], 1.0, if listening { 0.3 } else { 0.0 }, Some(if bright { p.ground[0] } else { BACK })),
            ridge(
                47.0,
                if theirs.is_some() { 33.0 } else if day || today.is_some() { 7.0 } else { 15.0 },
                &middle[..],
                if theirs.is_some() { 0.1 } else { 0.6 },
                0.0,
                theirs.is_some().then_some(THEM),
            ),
            ridge(46.0, 24.0, &back[..], 0.25, 0.0, None),
        ];
        let land = Palette { mist: mix(p.mist, BACK, 0.5), ..p };
        paint::land(&mut self.land, &land, &Weather::default(), &ridges, &mut self.edges);
        for ((to, sky), land) in self.grid.px.iter_mut().zip(&self.sky.px).zip(&self.land.px) {
            *to = match land >> 24 {
                0 => *sky,
                255 => *land,
                a => pixel(mix(unpixel(*sky), unpixel(*land), a as f32 / 255.0)),
            };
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
                    if theirs > mine { (theirs, BAR_THEM) } else { (mine, BAR) }
                }
                Show::Writing(_) => (0.06 + 0.1 * (x as f32 * 0.12 - (clock * 9.0 % 1000.0) as f32).sin().max(0.0), BAR),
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
    if n as f32 * SIZE > super::face::WIDTH { LONG_CLOCK } else { CLOCK }
}

/// Where in the recorded heights pixel `x` of `n` looks.
fn column(levels: &[f32], x: usize, n: usize) -> usize {
    (levels.len() + x).saturating_sub(n - clock(n)).min(levels.len() - 1)
}

/// Pixels of voice drawn before now.
const VOICE: usize = 36;

/// Today's mountains with the voice rising at pixel `now`, newest sound at now. The older
/// mountains open a valley there, so the voice always shows and is never hidden behind them.
fn with_voice(day: &[f32], voice: &[f32], now: usize) -> Vec<f32> {
    let mut all = day.to_vec();
    let valley = |far: f32| 0.15 + 0.85 * (far / VOICE as f32).clamp(0.0, 1.0).powi(2);
    for (x, h) in all.iter_mut().enumerate() {
        *h *= valley((x as f32 - now as f32).abs());
    }
    for back in 0..VOICE.min(now + 1).min(voice.len()) {
        // Fades in from the older side, so it never starts with a wall.
        let fade = ((VOICE - back) as f32 / EDGE).min(1.0);
        let x = now - back;
        all[x] = all[x].max(voice[voice.len() - 1 - back] * fade);
    }
    // And slopes down after now.
    let newest = voice.last().copied().unwrap_or(0.0);
    for ahead in 1..EDGE as usize {
        if let Some(h) = all.get_mut(now + ahead) {
            *h = h.max(newest * (1.0 - ahead as f32 / EDGE));
        }
    }
    all
}

/// `levels` stretched over `n` pixels.
fn fit(levels: &[f32], n: usize) -> Vec<f32> {
    (0..n).map(|x| levels.get(x * levels.len() / n.max(1)).copied().unwrap_or(0.0)).collect()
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
    paint::sky(&mut grid, &p, 26.0, Disc { x: 20.0, y: 10.0, r: 4.0, phase: None }, None, noise);
    let seed = terrain::seed(text);
    let shape = terrain::columns(&terrain::ridge(text), grid.w, seed);
    let back = terrain::columns(&terrain::ridge(text), grid.w, seed.wrapping_add(3));
    let ridge = |y, amp, shape, near| Ridge { y, amp, shape, near, mist: 1.0, hot: 0.0, halo: 0, rock: None };
    paint::land(&mut land, &p, &Weather::default(), &[ridge(32.0, 18.0, &shape, 1.0), ridge(26.0, 12.0, &back, 0.35)], &mut Vec::new());
    for (to, from) in grid.px.iter_mut().zip(&land.px) {
        if *from != 0 {
            *to = *from;
        }
    }
    grid
}
