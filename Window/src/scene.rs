//! The picture behind every page: where everything sits, and the two images drawn from it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use rune::{Live, Pixels};

use crate::paint::{self, Disc, Grid, Ridge};
use crate::palette::{Moment, Palette, Weather, lerp, mix, pixel, unpixel};
use crate::picture::{Change, Layer, Picture};
use crate::swell::{Reach, Swell};
use crate::terrain::{self, Noise2};

/// Height kept free under the list for the ground and its buttons.
pub const GROUND: f32 = 88.0;
/// How far past the page's column the pointer still brightens a line's time.
const COLUMN_REACH: f32 = 24.0;
/// Height of the buttons that ride at the cursor.
pub const ACTIONS_H: f32 = 38.0;

/// Sentences standing in the picture behind a page.
pub const BACKDROP: usize = 14;

/// Which picture is behind the page.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Stage {
    #[default]
    Today,
    Past(Moment),
    Page,
}

/// How much of the landscape is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Style {
    #[default]
    Full,
    Calm,
    Plain,
}

/// The level land behind the list.
const PLAIN_KEY: u32 = 9;
/// How dark the level land under the words is, as a distance.
const PLAIN_NEAR: f32 = 0.5;
/// A row this far over the horizon of the list starts to rise whole, and is whole `RISE` further up.
const LIST_TOP: f32 = 40.0;
const RISE: f32 = 60.0;
/// A ridge this low draws nothing.
const HIDDEN: f32 = -99.0;
/// Room kept clear of mountains before the words.
const MARGIN_CLEAR: f32 = 6.0;
/// How far above and below the pointer the land rises with it, and how far to each side, scaled.
const SWELL_TALL: f32 = 46.0;
const SWELL_WIDE: f32 = 130.0;
/// The ranges follow the pointer across by this much of their rise, however far down the page it is.
const SWELL_LEAST: f32 = 0.5;
/// How much higher the mountains at the pointer stand, against their own height: the ranges, kept low enough
/// for the title behind them, and a sentence's own in the margin.
const RANGE_RISE: f32 = 0.42;
const SENTENCE_RISE: f32 = 1.0;
/// How much of that a calm landscape shows.
const SWELL_CALM: f32 = 0.5;
/// The ground at the bottom; it rises only with the voice.
const GROUND_KEY: u32 = 0;
/// How much of the margin its mountains take to dissolve into the level land, and the most they take, scaled.
const MARGIN_SHARE: f32 = 0.4;
const MARGIN_MOST: f32 = 110.0;

/// One line of the list on screen, in content points. Only sentences have a mountain.
struct Row {
    id: String,
    top: f32,
    height: f32,
    ridge: Option<Rc<Mountain>>,
    live: RowLive,
}

struct Mountain {
    seed: u32,
    shape: Vec<f32>,
    columns: RefCell<Rc<[f32]>>,
}

impl Mountain {
    fn new(text: &str) -> Self {
        Mountain {
            seed: terrain::seed(text),
            shape: terrain::ridge(text),
            columns: RefCell::new(Rc::from([])),
        }
    }

    fn columns(&self, n: usize) -> Rc<[f32]> {
        let mut c = self.columns.borrow_mut();
        if c.len() != n {
            *c = terrain::columns(&self.shape, n, self.seed).into();
        }
        c.clone()
    }
}

/// What changes on a row every frame without rebuilding the view.
#[derive(Clone)]
pub struct RowLive {
    pub opacity: Live<f32>,
    pub time: Live<f32>,
}

pub struct Placed {
    pub id: String,
    pub height: f32,
    pub text: String,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Cursor {
    x: f32,
    y: f32,
    inside: bool,
}

#[derive(Default)]
struct Voice {
    recording: bool,
    pretend: bool,
    level: f32,
    amp: f32,
    levels: Vec<f32>,
    next: f64,
}

pub struct Scene {
    pub sky: Pixels,
    pub land: Pixels,
    pub title_at: Live<[f32; 2]>,
    pub title_scale: Live<f32>,
    size: (f32, f32),
    moment: Moment,
    stage: Stage,
    style: Style,
    light_days: bool,
    last: Option<Picture>,
    change: Option<Change>,
    backdrop: Vec<(u32, Rc<Mountain>)>,
    pub weather: Weather,
    pub pad: f32,
    scroll: f32,
    from_end: f32,
    find: f32,
    pub finding: bool,
    rows: Vec<Row>,
    mountains: HashMap<String, Rc<Mountain>>,
    cursor: Cursor,
    glow: f32,
    swell: Swell,
    /// The system asks for less motion, so the land stays still.
    still: bool,
    voice: Voice,
    clock: f64,
    noise: Noise2,
    sky_grid: Grid,
    land_grid: Grid,
    /// The land as the margin draws it, with every sentence's mountain whole, before it is dissolved into the level land.
    margin_grid: Grid,
    /// The rows of the list in the drawing, by layer key, with how far each has risen into the far range and its height.
    listed: HashMap<u32, (f32, f32)>,
    sky_key: Option<SkyKey>,
    /// Where the words of the list start, in points; the margin's mountains end before them.
    words_at: f32,
}

#[derive(PartialEq)]
struct SkyKey {
    size: (f32, f32),
    palette: Palette,
    disc: Disc,
    horizon: f32,
    clouds: Option<u64>,
}

/// How the picture is scaled for this window: 1 at 1000 x 660, larger on a full screen.
pub fn zoom(w: f32, h: f32) -> f32 {
    (w / 1000.0).min(h / 660.0).clamp(0.85, 1.8)
}

/// Far rows crowd together at the horizon.
fn squeeze(y: f32, z: f32, far: f32) -> f32 {
    if y >= z {
        y
    } else {
        far + (z - far) * ((y - z) / (z - far)).exp()
    }
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

impl Scene {
    pub fn new(moment: Moment) -> Self {
        Self {
            sky: Pixels::new(),
            land: Pixels::new(),
            title_at: Live::new([0.0; 2]),
            title_scale: Live::new(1.0),
            size: (0.0, 0.0),
            moment,
            stage: Stage::Today,
            style: Style::Full,
            light_days: true,
            last: None,
            change: None,
            backdrop: Vec::new(),
            weather: Weather::default(),
            pad: 0.0,
            scroll: 0.0,
            from_end: 0.0,
            find: 0.0,
            finding: false,
            rows: Vec::new(),
            mountains: HashMap::new(),
            cursor: Cursor::default(),
            glow: 0.0,
            swell: Swell::default(),
            still: false,
            voice: Voice {
                levels: vec![0.0; 72],
                ..Voice::default()
            },
            clock: 0.0,
            noise: Noise2::new(),
            sky_grid: Grid::default(),
            land_grid: Grid::default(),
            margin_grid: Grid::default(),
            listed: HashMap::new(),
            sky_key: None,
            words_at: 0.0,
        }
    }

    fn now(&self) -> Moment {
        match self.stage {
            Stage::Past(moment) => moment,
            _ => self.moment,
        }
    }

    pub fn palette(&self) -> Palette {
        let p = self.now().palette(self.light_days);
        if self.style == Style::Full {
            p
        } else {
            p.calm()
        }
    }

    pub fn plain(&self) -> bool {
        self.style == Style::Plain
    }

    /// Changes how the landscape looks; the old picture blends into the new one.
    pub fn set_look(&mut self, style: Style, light_days: bool) {
        if (style, light_days) != (self.style, self.light_days) {
            self.begin_change();
            (self.style, self.light_days) = (style, light_days);
        }
    }

    /// Moves the mountains to another page's picture.
    pub fn show(&mut self, stage: Stage) {
        if stage != self.stage {
            self.begin_change();
            self.stage = stage;
            self.rows.clear();
            self.from_end = 0.0;
        }
    }

    fn begin_change(&mut self) {
        self.change = self.last.take().map(Change::new);
    }

    /// The newest sentences, newest first: the mountains behind the other pages.
    pub fn set_backdrop<'a>(&mut self, newest: impl Iterator<Item = (&'a str, &'a str)>) {
        self.backdrop = newest
            .map(|(id, text)| (terrain::seed(id), self.mountain(id, text)))
            .collect();
    }

    fn mountain(&mut self, id: &str, text: &str) -> Rc<Mountain> {
        if let Some(m) = self.mountains.get(id) {
            return m.clone();
        }
        let m = Rc::new(Mountain::new(text));
        self.mountains.insert(id.to_string(), m.clone());
        m
    }

    pub fn set_moment(&mut self, moment: Moment) {
        self.moment = moment;
    }

    /// Points per pixel of the drawing.
    fn grid_size(&self) -> f32 {
        (3.0 * zoom(self.size.0, self.size.1)).round().max(3.0)
    }

    /// Places the list for a window of `size`.
    pub fn place(&mut self, size: (f32, f32), placed: Vec<Placed>, words_at: f32) {
        self.size = size;
        self.words_at = words_at;
        let s = zoom(size.0, size.1);
        let total: f32 = placed.iter().map(|p| p.height).sum();
        let view = size.1 - GROUND;
        self.pad = if self.plain() {
            120.0
        } else if self.finding {
            172.0 * s
        } else {
            // The list starts where the far mountains end, wherever the squeeze leaves them.
            let steps = (172..284).step_by(2).map(|h| h as f32 * s);
            steps
                .into_iter()
                .find(|h| {
                    let over = ((h + total + 44.0 - view) / 240.0).clamp(0.0, 1.0);
                    h + 4.0 >= (288.0 - 112.0 * over) * s
                })
                .unwrap_or(284.0 * s)
        };
        let mut old: HashMap<String, RowLive> =
            self.rows.drain(..).map(|r| (r.id, r.live)).collect();
        let mut top = self.pad;
        for p in placed {
            let ridge = Some(self.mountain(&p.id, &p.text));
            let live = old.remove(&p.id).unwrap_or_else(|| RowLive {
                opacity: Live::new(1.0),
                time: Live::new(0.6),
            });
            self.rows.push(Row {
                id: p.id,
                top,
                height: p.height,
                ridge,
                live,
            });
            top += p.height;
        }
    }

    /// Sizes the picture for a page that is not a list of sentences.
    pub fn place_page(&mut self, size: (f32, f32)) {
        self.size = size;
        self.rows.clear();
    }

    /// Where a page's content starts.
    pub fn page_top(&self, size: (f32, f32)) -> f32 {
        if self.plain() {
            92.0
        } else {
            196.0 * zoom(size.0, size.1)
        }
    }

    /// The list moved. Runs before the frame that shows it, so the land moves with the text.
    pub fn scrolled(&mut self, offset: f32, max: f32) {
        self.scroll = offset;
        self.from_end = max - offset;
        self.paint();
    }

    /// The pointer moved; the land follows over the next frames.
    pub fn point(&mut self, x: f32, y: f32) {
        self.cursor = Cursor { x, y, inside: true };
    }

    pub fn leave(&mut self) {
        self.cursor.inside = false;
    }

    pub fn swell(&self) -> Swell {
        self.swell
    }

    pub fn keep_still(&mut self, still: bool) {
        self.still = still;
    }

    /// The pointer is over the page's column, where the lines are.
    fn over_column(&self) -> bool {
        let (left, width) = crate::look::frame(self.size.0, self.size.1);
        self.cursor.inside
            && self.cursor.x >= left - COLUMN_REACH
            && self.cursor.x <= left + width + COLUMN_REACH
    }

    /// Each row's live values, in the order placed.
    pub fn live(&self) -> Vec<RowLive> {
        self.rows.iter().map(|r| r.live.clone()).collect()
    }

    /// The app is (or is not) listening, and how loud it is.
    pub fn hear(&mut self, recording: bool, level: f32) {
        self.voice.recording = recording;
        self.voice.level = level;
    }

    /// Listens to a made-up voice, for pictures.
    pub fn pretend_to_listen(&mut self) {
        self.voice.recording = true;
        self.voice.pretend = true;
    }

    pub fn recording(&self) -> bool {
        self.voice.recording
    }

    /// Advances what moves by itself; true while it needs another frame right away.
    pub fn tick(&mut self, clock: f64) -> bool {
        let dt = (clock - self.clock).clamp(0.0, 0.05) as f32;
        self.clock = clock;
        let ease = |v: &mut f32, to: f32, speed: f32| {
            let moving = (to - *v).abs() > 0.004;
            *v = if moving {
                lerp(*v, to, 1.0 - (-dt * speed).exp())
            } else {
                to
            };
            moving
        };
        let lit = if self.over_column() { 1.0 } else { 0.0 };
        let mut moving = ease(&mut self.glow, lit, 14.0);
        let pointer = (self.cursor.inside && !self.still && !self.plain())
            .then_some([self.cursor.x, self.cursor.y]);
        moving |= self.swell.step(pointer, dt);
        moving |= ease(&mut self.find, if self.finding { 1.0 } else { 0.0 }, 10.0);
        moving |= self.speak(clock);
        if let Some(change) = &mut self.change {
            moving = true;
            if change.tick(clock) {
                self.change = None;
            }
        }
        if moving || self.weather.moving() {
            self.paint();
        }
        moving
    }

    /// Moves the voice's mountain; true while it still moves.
    fn speak(&mut self, t: f64) -> bool {
        let v = &mut self.voice;
        let wave = ((t * 5.3).sin() * 0.5 + (t * 13.0).sin() * 0.3 + (t * 1.5).sin() * 0.4) as f32;
        let loud = match (v.recording, v.pretend) {
            (true, true) => (0.35 + wave * 0.6).clamp(0.05, 1.0),
            (true, false) => v.level,
            _ => 0.0,
        };
        v.amp = lerp(v.amp, loud, 0.14);
        if !v.recording && v.amp < 0.01 {
            v.amp = 0.0;
            v.levels.fill(0.0);
            return false;
        }
        if t >= v.next {
            v.next = t + 0.04;
            v.levels.rotate_left(1);
            let n = v.levels.len();
            v.levels[n - 1] = v.levels[n - 2] * 0.45 + loud * 0.55;
        }
        true
    }

    /// Squeeze (0 big sky, 1 small), horizon of the list, and height of the far mountains.
    fn frame(&self) -> (f32, f32, f32) {
        let s = zoom(self.size.0, self.size.1);
        let e = match self.stage {
            Stage::Page => 0.0,
            _ => smooth((self.from_end / 240.0).clamp(0.0, 1.0).max(self.find)),
        };
        (e, lerp(288.0, 186.0, e) * s, lerp(188.0, 104.0, e) * s)
    }

    fn disc(&self, e: f32, far: f32) -> Disc {
        let s = zoom(self.size.0, self.size.1);
        let w = self.size.0;
        let now = self.now();
        let sun = now.sun().elevation;
        let lift = if self.stage == Stage::Page {
            46.0
        } else {
            30.0
        };
        if sun < -5.5 {
            let night = ((now.minute + 720) % 1440) as f32 / 1440.0;
            let k = ((night - 0.15) / 0.7).clamp(0.0, 1.0);
            let up = (88.0 + 26.0 * (k * std::f32::consts::PI).sin()) * s;
            return Disc {
                x: w * lerp(0.7, 0.8, k),
                y: (far - up).max(44.0 * s),
                r: 30.0 * s,
                phase: Some(now.moon()),
            };
        }
        let k = ((now.minute - 480) as f32 / 480.0).clamp(0.0, 1.0);
        Disc {
            x: w * lerp(0.69, 0.8, k),
            y: (far - (lift + sun * 9.0 + self.voice.amp * 6.0) * s).max(lerp(62.0, 52.0, e) * s),
            r: (lerp(48.0, 32.0, e) + self.voice.amp * 4.0) * s,
            phase: None,
        }
    }

    /// Redraws the land, and the sky when it changed.
    pub fn paint(&mut self) {
        let (w, h) = self.size;
        if w < 1.0 || h < 1.0 {
            return;
        }
        let s = zoom(w, h);
        let (e, z, far) = self.frame();
        if self.plain() {
            self.title_at.set([0.0; 2]);
            self.title_scale.set(1.0);
            self.last = None;
            self.place_live(120.0);
            return;
        }
        self.title_at.set([0.0, 9.0 * e]);
        self.title_scale.set(lerp(1.0, 0.42, e));
        let px = self.grid_size();
        self.land_grid.fit(w, h, px);
        let n = self.land_grid.w;

        let first = self
            .rows
            .iter()
            .find(|r| r.ridge.is_some())
            .map(|r| r.top - self.scroll);
        let squeezed = |y: f32| squeeze(y, z, far);
        let horizon = first
            .map_or(far + 46.0, |y| (far + 46.0).max(squeezed(y) + 30.0))
            .round();
        let target = Picture {
            layers: match self.stage {
                Stage::Page => {
                    self.listed.clear();
                    self.page_layers(n, s)
                }
                _ => self.list_layers(n, (e, z, far)),
            },
            palette: self.palette().under(&self.weather, 0.0),
            horizon,
            disc: self.disc(e, far),
        };
        if self.change.is_none()
            && self
                .last
                .as_ref()
                .is_some_and(|l| l.palette.ink.light != target.palette.ink.light)
        {
            self.begin_change();
        }
        let picture = match &self.change {
            Some(change) => change.toward(target, h),
            None => target,
        };
        let p = picture.palette;
        self.paint_sky(&p, picture.horizon, picture.disc, px);
        self.paint_land(&picture);
        if self.style == Style::Full && !matches!(self.stage, Stage::Past(_)) {
            let limit = if self.stage == Stage::Page {
                250.0 * s
            } else {
                z + 60.0
            };
            paint::fall(
                &mut self.land_grid,
                &p,
                &self.weather,
                limit,
                picture.horizon,
                self.clock as f32,
                &self.noise,
            );
        }
        self.land.set(
            self.land_grid.w as u32,
            self.land_grid.h as u32,
            self.land_grid.bytes(),
        );
        self.last = Some(picture);
        self.place_live(z);
    }

    /// The sentences of the list as mountains, nearest first.
    fn list_layers(&mut self, n: usize, (e, z, far): (f32, f32, f32)) -> Vec<Layer> {
        let h = self.size.1;
        let s = zoom(self.size.0, h);
        let speaking = self.voice.recording || self.voice.amp > 0.0;
        let ground = if speaking {
            self.voice_shape(n)
        } else {
            rest(n)
        };
        let mut layers = vec![Layer {
            key: GROUND_KEY,
            y: h - GROUND,
            amp: 74.0,
            shape: ground.into(),
            near: 1.0,
            mist: 1.0,
            hot: if self.voice.recording {
                1.0
            } else {
                self.voice.amp
            },
        }];
        let mut plain_placed = false;
        self.listed.clear();
        for row in self.rows.iter().rev() {
            let y = row.top - self.scroll;
            let Some(mountain) = row.ridge.as_ref().filter(|_| y > -1500.0 && y < h + 60.0) else {
                continue;
            };
            let below = y >= z;
            let q = if below {
                1.0
            } else {
                ((y - z) / (240.0 * s)).exp()
            };
            let depth = ((y - z) / (h - z - 60.0)).clamp(0.0, 1.0);
            // Rows of the list keep the words clear; a row rises whole into the far range.
            let rising = ((z - LIST_TOP - y) / RISE).clamp(0.0, 1.0);
            if rising > 0.0 && !plain_placed {
                layers.push(plain(n, z, s));
                plain_placed = true;
            }
            let key = terrain::seed(&row.id);
            if rising < 1.0 {
                self.listed.insert(key, (rising, row.height));
            }
            layers.push(Layer {
                key,
                y: squeeze(y, z, far) + 8.0,
                amp: lerp(lerp(56.0, 34.0, e), 36.0, q) * s.min(1.35),
                shape: mountain.columns(n),
                near: if below { 0.36 + 0.62 * depth } else { 0.36 * q },
                mist: if below {
                    1.0 - ((y - z) / 120.0).clamp(0.0, 1.0)
                } else {
                    1.0
                },
                hot: 0.0,
            });
        }
        if layers.len() == 1 {
            layers.extend(distant(n).into_iter().enumerate().map(|(i, shape)| {
                let k = i as f32;
                Layer {
                    key: 1 + i as u32,
                    y: z - k * 26.0 * s,
                    amp: (56.0 - k * 8.0) * s,
                    shape: shape.into(),
                    near: 0.5 - k * 0.2,
                    mist: 1.0,
                    hot: 0.0,
                }
            }));
        }
        if !plain_placed {
            layers.push(plain(n, z, s));
        }
        layers
    }

    /// How much of the margin's mountains show at `x` points, 0..1: whole out in the margin, none from just before the words.
    fn margin_at(&self, x: f32) -> f32 {
        let end = self.words_at - MARGIN_CLEAR;
        let width =
            (end * MARGIN_SHARE).clamp(MARGIN_CLEAR, MARGIN_MOST * zoom(self.size.0, self.size.1));
        smooth((end - x) / width)
    }

    /// Each layer's shape with the pointer's rise in it, where it has any. A sentence's mountain in the margin rises
    /// whole while the pointer is on its line; the ranges rise only around the pointer.
    fn raised(&self, picture: &Picture) -> Vec<Rc<[f32]>> {
        let s = zoom(self.size.0, self.size.1);
        let calm = if self.style == Style::Full {
            1.0
        } else {
            SWELL_CALM
        };
        picture
            .layers
            .iter()
            .map(|l| {
                if matches!(l.key, GROUND_KEY | PLAIN_KEY) {
                    return l.shape.clone();
                }
                let (reach, rise) = match self.listed.get(&l.key) {
                    Some((rising, height)) if *rising <= 0.0 => (
                        Reach {
                            band: (l.y, l.y + height),
                            tall: SWELL_TALL * 0.5 * s,
                            wide: f32::INFINITY,
                            least: 0.0,
                        },
                        SENTENCE_RISE,
                    ),
                    _ => (
                        Reach {
                            band: (l.y - l.amp, l.y),
                            tall: SWELL_TALL * s,
                            wide: SWELL_WIDE * s,
                            least: SWELL_LEAST,
                        },
                        RANGE_RISE,
                    ),
                };
                self.swell
                    .raise(&l.shape, self.land_grid.size, l.near, &reach, rise * calm)
                    .map_or_else(|| l.shape.clone(), Into::into)
            })
            .collect()
    }

    /// Draws the land. A list is drawn twice, level under the words and with its sentences' mountains whole,
    /// and the margin's mountains dissolve pixel by pixel into the level land before the words, so no edge shows.
    fn paint_land(&mut self, picture: &Picture) {
        let p = picture.palette;
        let size = self.land_grid.size;
        let weights: Vec<f32> = (0..self.land_grid.w)
            .map(|x| self.margin_at((x as f32 + 0.5) * size))
            .collect();
        let shapes = self.raised(picture);
        let flat: Vec<Option<Rc<[f32]>>> = picture
            .layers
            .iter()
            .zip(&shapes)
            .map(|(l, shape)| {
                self.listed
                    .get(&l.key)
                    .map(|(risen, _)| level(shape, *risen))
            })
            .collect();
        let ridges = |under_words: bool| -> Vec<Ridge> {
            picture
                .layers
                .iter()
                .zip(&shapes)
                .zip(level_shapes(&flat, under_words))
                .map(|((l, whole), level)| Ridge {
                    shape: level.unwrap_or(whole),
                    ..l.ridge()
                })
                .collect()
        };
        paint::land(&mut self.land_grid, &p, &self.weather, &ridges(true));
        if flat.iter().all(Option::is_none) || weights.first().is_none_or(|w| *w <= 0.0) {
            return;
        }
        self.margin_grid.fit(self.size.0, self.size.1, size);
        paint::land(&mut self.margin_grid, &p, &self.weather, &ridges(false));
        let (g, m) = (&mut self.land_grid, &self.margin_grid);
        for y in 0..g.h {
            for (x, w) in weights.iter().enumerate().take_while(|(_, w)| **w > 0.0) {
                let (o, from) = (&mut g.px[y * g.w + x], m.px[y * g.w + x]);
                *o = blend(*o, from, *w, paint::dither(x, y));
            }
        }
    }

    /// The newest sentences as the range behind a page, nearest first.
    fn page_layers(&self, n: usize, s: f32) -> Vec<Layer> {
        let place = |i: usize, count: usize, key: u32, shape: Rc<[f32]>| {
            let d = i as f32 / (count - 1).max(1) as f32;
            let y = lerp(372.0, 172.0, 1.0 - (1.0 - d).powf(2.1));
            let near = (0.02 + (y - 172.0) / 150.0).clamp(0.0, 1.0).powf(0.74);
            Layer {
                key,
                y: y * s,
                amp: lerp(22.0, 40.0, d) * s,
                shape,
                near,
                mist: 1.0,
                hot: 0.0,
            }
        };
        if self.backdrop.is_empty() {
            return distant(n)
                .into_iter()
                .enumerate()
                .map(|(i, shape)| place(i, 3, 1 + i as u32, shape.into()))
                .collect();
        }
        let count = self.backdrop.len();
        self.backdrop
            .iter()
            .enumerate()
            .map(|(i, (key, m))| place(i, count, *key, m.columns(n)))
            .collect()
    }

    fn place_live(&mut self, z: f32) {
        for r in &self.rows {
            let y = r.top - self.scroll;
            r.live.opacity.set(match (self.stage, self.plain()) {
                (Stage::Page, _) => 1.0,
                (_, true) => ((y - 70.0) / 40.0).clamp(0.0, 1.0),
                _ => ((y - (z - 92.0)) / 46.0).clamp(0.0, 1.0),
            });
            let middle = y + r.height / 2.0;
            let off = ((self.cursor.y - middle).abs() - r.height / 2.0 + 12.0) / 24.0;
            r.live
                .time
                .set(lerp(0.62, 1.0, smooth(1.0 - off) * self.glow));
        }
    }

    fn paint_sky(&mut self, p: &Palette, horizon: f32, disc: Disc, px: f32) {
        let cloudy = self.weather.clouds > 0.02 && !matches!(self.stage, Stage::Past(_));
        let key = SkyKey {
            size: self.size,
            palette: *p,
            disc,
            horizon,
            clouds: cloudy.then_some((self.clock * 24.0) as u64),
        };
        if self.sky_key.as_ref() == Some(&key) {
            return;
        }
        self.sky_grid.fit(self.size.0, horizon + 30.0, px);
        let clouds = cloudy.then_some((self.weather.clouds, (self.clock / 52.0) as f32 + 0.4));
        paint::sky(&mut self.sky_grid, p, horizon, disc, clouds, &self.noise);
        self.sky.set(
            self.sky_grid.w as u32,
            self.sky_grid.h as u32,
            self.sky_grid.bytes(),
        );
        self.sky_key = Some(key);
    }

    pub fn sky_size(&self) -> (f32, f32) {
        (
            self.sky_grid.w as f32 * self.sky_grid.size,
            self.sky_grid.h as f32 * self.sky_grid.size,
        )
    }

    pub fn land_size(&self) -> (f32, f32) {
        (
            self.land_grid.w as f32 * self.land_grid.size,
            self.land_grid.h as f32 * self.land_grid.size,
        )
    }

    fn voice_shape(&self, n: usize) -> Vec<f32> {
        let a = &self.voice.levels;
        (0..n)
            .map(|i| {
                let u = i as f32 / (n - 1).max(1) as f32;
                terrain::sample(a, u * (a.len() - 1) as f32)
                    * (u * 12.0).min((1.0 - u) * 26.0 + 0.15).min(1.0)
            })
            .collect()
    }
}

/// The ground when nobody is speaking.
fn rest(n: usize) -> Vec<f32> {
    let c = terrain::Curve::new(77, 9);
    (0..n)
        .map(|i| 0.04 + 0.2 * c.at(i as f32 / n as f32))
        .collect()
}

/// The level land's pixel `level` with `k` (0..1) of the margin's pixel over it: opaque land mixes evenly,
/// so the mountains thin out like mist; against clear sky it is all or nothing, by the `dither` threshold.
fn blend(level: u32, margin: u32, k: f32, dither: f32) -> u32 {
    if k >= 1.0 || level == margin {
        margin
    } else if level >> 24 == 255 && margin >> 24 == 255 {
        pixel(mix(unpixel(level), unpixel(margin), k))
    } else if k > dither {
        margin
    } else {
        level
    }
}

/// A row's mountain where the land under the words lies level: gone while it is a row of the list,
/// standing as far as it has `risen` into the far range.
fn level(shape: &[f32], risen: f32) -> Rc<[f32]> {
    shape
        .iter()
        .map(|v| if risen <= 0.0 { HIDDEN } else { v * risen })
        .collect()
}

/// The shapes to draw in place of each layer's own: the level ones, or none for the margin's whole mountains.
fn level_shapes(shapes: &[Option<Rc<[f32]>>], level: bool) -> Vec<Option<&[f32]>> {
    shapes
        .iter()
        .map(|s| s.as_deref().filter(|_| level))
        .collect()
}

/// Level land under the words of the list, nearer than the far range.
fn plain(n: usize, z: f32, s: f32) -> Layer {
    Layer {
        key: PLAIN_KEY,
        y: z - LIST_TOP + 10.0 * s,
        amp: 10.0 * s,
        shape: rest(n).into(),
        near: PLAIN_NEAR,
        mist: 1.0,
        hot: 0.0,
    }
}

/// Mountains for a day with nothing said yet.
fn distant(n: usize) -> [Vec<f32>; 3] {
    std::array::from_fn(|k| {
        let c = terrain::Curve::new(40 + k as u32, 9);
        (0..n).map(|i| c.at(i as f32 / n as f32)).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(words_at: f32) -> Scene {
        let mut scene = Scene::new(Moment {
            day_of_year: 1,
            minute: 600,
            utc_offset_minutes: 0,
            unix: 0,
        });
        (scene.size, scene.words_at) = ((1000.0, 660.0), words_at);
        scene
    }

    #[test]
    fn the_margin_keeps_its_mountains_and_dissolves_them_before_the_words() {
        let wide = scene(300.0);
        assert_eq!(
            wide.margin_at(20.0),
            1.0,
            "out in the margin the mountains stand whole"
        );
        assert_eq!(
            wide.margin_at(300.0 - MARGIN_CLEAR),
            0.0,
            "nothing reaches the words"
        );
        assert_eq!(wide.margin_at(600.0), 0.0);
        // The fade runs over many pixels, never in one step.
        let steps: Vec<f32> = (0..300).map(|x| wide.margin_at(x as f32)).collect();
        assert!(
            steps.windows(2).all(|w| w[1] <= w[0] && w[0] - w[1] < 0.05),
            "the margin fades gradually"
        );
        assert!(
            steps.iter().filter(|w| **w > 0.0 && **w < 1.0).count() >= 40,
            "over a wide band"
        );
        // A wide screen's fade is wider in points, a small one never fades past its own margin.
        assert!(scene(80.0).margin_at(0.0) > 0.9);
    }

    #[test]
    fn the_margin_thins_out_evenly_over_land_and_never_tints_the_sky() {
        let (dark, light) = (pixel([10.0, 20.0, 40.0]), pixel([30.0, 40.0, 80.0]));
        assert_eq!(blend(dark, light, 0.5, 0.9), pixel([20.0, 30.0, 60.0]));
        assert_eq!(blend(dark, light, 0.0, 0.0), dark);
        assert_eq!(
            blend(0, light, 0.4, 0.5),
            0,
            "sky stays clear under the threshold"
        );
        assert_eq!(blend(0, light, 0.6, 0.5), light);
    }

    #[test]
    fn the_land_under_the_words_lies_level() {
        let shape = [0.2, 0.8, 0.5];
        assert!(
            level(&shape, 0.0).iter().all(|v| *v == HIDDEN),
            "a row of the list has no mountain under the words"
        );
        assert_eq!(
            &*level(&shape, 0.5),
            &[0.1, 0.4, 0.25],
            "a row rising into the far range grows back"
        );
        let shapes = vec![None, Some(level(&shape, 0.0))];
        assert!(
            level_shapes(&shapes, false).iter().all(Option::is_none),
            "the margin draws every mountain whole"
        );
        assert_eq!(level_shapes(&shapes, true)[1].map(<[f32]>::len), Some(3));
    }
}
