//! The picture behind every page: where everything sits, and the two images drawn from it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use rune::{Live, Pixels};

use crate::paint::{self, Disc, Grid, Lantern, Ridge};
use crate::palette::{Moment, Palette, Weather, lerp};
use crate::picture::{Change, Layer, Picture};
use crate::terrain::{self, Noise2};

/// Height kept free under the list for the ground and its buttons.
pub const GROUND: f32 = 88.0;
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
        Mountain { seed: terrain::seed(text), shape: terrain::ridge(text), columns: RefCell::new(Rc::from([])) }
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
    pub actions_at: Live<[f32; 2]>,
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
    voice: Voice,
    clock: f64,
    noise: Noise2,
    sky_grid: Grid,
    land_grid: Grid,
    edges: Vec<(u32, u32)>,
    sky_key: Option<SkyKey>,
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
    if y >= z { y } else { far + (z - far) * ((y - z) / (z - far)).exp() }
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
            actions_at: Live::new([0.0; 2]),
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
            voice: Voice { levels: vec![0.0; 72], ..Voice::default() },
            clock: 0.0,
            noise: Noise2::new(),
            sky_grid: Grid::default(),
            land_grid: Grid::default(),
            edges: Vec::new(),
            sky_key: None,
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
        if self.style == Style::Full { p } else { p.calm() }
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
        self.backdrop = newest.map(|(id, text)| (terrain::seed(id), self.mountain(id, text))).collect();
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
    pub fn place(&mut self, size: (f32, f32), placed: Vec<Placed>) {
        self.size = size;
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
        let mut old: HashMap<String, RowLive> = self.rows.drain(..).map(|r| (r.id, r.live)).collect();
        let mut top = self.pad;
        for p in placed {
            let ridge = Some(self.mountain(&p.id, &p.text));
            let live = old
                .remove(&p.id)
                .unwrap_or_else(|| RowLive { opacity: Live::new(1.0), time: Live::new(0.6) });
            self.rows.push(Row { id: p.id, top, height: p.height, ridge, live });
            top += p.height;
        }
    }

    /// Places a page's lines (id, top, height), so the buttons at the cursor know which one they act on.
    pub fn place_page(&mut self, size: (f32, f32), lines: impl Iterator<Item = (String, f32, f32)>) {
        self.size = size;
        self.rows = lines
            .map(|(id, top, height)| Row { id, top, height, ridge: None, live: RowLive { opacity: Live::new(1.0), time: Live::new(1.0) } })
            .collect();
    }

    /// Where a page's content starts.
    pub fn page_top(&self, size: (f32, f32)) -> f32 {
        if self.plain() { 92.0 } else { 196.0 * zoom(size.0, size.1) }
    }

    /// The list moved. Runs before the frame that shows it, so the land moves with the text.
    pub fn scrolled(&mut self, offset: f32, max: f32) {
        self.scroll = offset;
        self.from_end = max - offset;
        self.paint();
    }

    pub fn point(&mut self, x: f32, y: f32) {
        self.cursor = Cursor { x, y, inside: true };
        self.paint();
    }

    pub fn leave(&mut self) {
        self.cursor.inside = false;
    }

    pub fn cursor_in_list(&self) -> bool {
        self.cursor.inside && self.target().is_some()
    }

    /// The sentence at the cursor's height.
    pub fn target(&self) -> Option<&str> {
        let y = self.cursor.y + self.scroll;
        let seen = self.cursor.y > self.horizon_text() && self.cursor.y < self.size.1 - GROUND;
        let row = self.rows.iter().find(|r| y >= r.top && y < r.top + r.height)?;
        seen.then_some(row.id.as_str())
    }

    /// Where rows have faded out into the mountains.
    fn horizon_text(&self) -> f32 {
        match self.stage {
            Stage::Page => self.page_top(self.size),
            _ if self.plain() => 80.0,
            _ => self.frame().1 - 70.0,
        }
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
            *v = if moving { lerp(*v, to, 1.0 - (-dt * speed).exp()) } else { to };
            moving
        };
        let mut moving = ease(&mut self.glow, if self.cursor.inside { 1.0 } else { 0.0 }, 14.0);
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
        let lift = if self.stage == Stage::Page { 46.0 } else { 30.0 };
        if sun < -5.5 {
            let night = ((now.minute + 720) % 1440) as f32 / 1440.0;
            let k = ((night - 0.15) / 0.7).clamp(0.0, 1.0);
            let up = (88.0 + 26.0 * (k * std::f32::consts::PI).sin()) * s;
            return Disc { x: w * lerp(0.7, 0.8, k), y: (far - up).max(44.0 * s), r: 30.0 * s, phase: Some(now.moon()) };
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

        let first = self.rows.iter().find(|r| r.ridge.is_some()).map(|r| r.top - self.scroll);
        let squeezed = |y: f32| squeeze(y, z, far);
        let horizon = first.map_or(far + 46.0, |y| (far + 46.0).max(squeezed(y) + 30.0)).round();
        let target = Picture {
            layers: match self.stage {
                Stage::Page => self.page_layers(n, s),
                _ => self.list_layers(n, (e, z, far)),
            },
            palette: self.palette().under(&self.weather, 0.0),
            horizon,
            disc: self.disc(e, far),
        };
        if self.change.is_none()
            && self.last.as_ref().is_some_and(|l| l.palette.ink.light != target.palette.ink.light)
        {
            self.begin_change();
        }
        let picture = match &self.change {
            Some(change) => change.toward(target, h),
            None => target,
        };
        let p = picture.palette;
        self.paint_sky(&p, picture.horizon, picture.disc, px);
        let ridges: Vec<Ridge> = picture.layers.iter().map(Layer::ridge).collect();
        paint::land(&mut self.land_grid, &p, &self.weather, &ridges, &mut self.edges);
        drop(ridges);
        let text_from = if self.stage == Stage::Page { self.page_top((w, h)) - 90.0 } else { z - 20.0 };
        paint::lantern(
            &mut self.land_grid,
            &p,
            &Lantern {
                x: self.cursor.x,
                y: self.cursor.y,
                rx: 150.0 * s.min(1.35),
                ry: 96.0 * s.min(1.35),
                strength: self.glow * if self.style == Style::Full && self.stage != Stage::Page { 1.0 } else { 0.2 },
                text_from,
            },
            &self.edges,
        );
        if self.style == Style::Full && !matches!(self.stage, Stage::Past(_)) {
            let limit = if self.stage == Stage::Page { 250.0 * s } else { z + 60.0 };
            paint::fall(&mut self.land_grid, &p, &self.weather, limit, picture.horizon, self.clock as f32, &self.noise);
        }
        self.land.set(self.land_grid.w as u32, self.land_grid.h as u32, self.land_grid.bytes());
        self.last = Some(picture);
        self.place_live(z);
    }

    /// The sentences of the list as mountains, nearest first.
    fn list_layers(&self, n: usize, (e, z, far): (f32, f32, f32)) -> Vec<Layer> {
        let h = self.size.1;
        let s = zoom(self.size.0, h);
        let speaking = self.voice.recording || self.voice.amp > 0.0;
        let ground = if speaking { self.voice_shape(n) } else { rest(n) };
        let mut layers = vec![Layer {
            key: 0,
            y: h - GROUND,
            amp: 74.0,
            shape: ground.into(),
            near: 1.0,
            mist: 1.0,
            hot: if self.voice.recording { 1.0 } else { self.voice.amp },
        }];
        for row in self.rows.iter().rev() {
            let y = row.top - self.scroll;
            let Some(mountain) = row.ridge.as_ref().filter(|_| y > -1500.0 && y < h + 60.0) else { continue };
            let below = y >= z;
            let q = if below { 1.0 } else { ((y - z) / (240.0 * s)).exp() };
            let depth = ((y - z) / (h - z - 60.0)).clamp(0.0, 1.0);
            layers.push(Layer {
                key: terrain::seed(&row.id),
                y: squeeze(y, z, far) + 8.0,
                amp: lerp(lerp(56.0, 34.0, e), 36.0, q) * s.min(1.35),
                shape: mountain.columns(n),
                near: if below { 0.36 + 0.62 * depth } else { 0.36 * q },
                mist: if below { 1.0 - ((y - z) / 120.0).clamp(0.0, 1.0) } else { 1.0 },
                hot: 0.0,
            });
        }
        if layers.len() == 1 {
            layers.extend(distant(n).into_iter().enumerate().map(|(i, shape)| {
                let k = i as f32;
                Layer { key: 1 + i as u32, y: z - k * 26.0 * s, amp: (56.0 - k * 8.0) * s, shape: shape.into(), near: 0.5 - k * 0.2, mist: 1.0, hot: 0.0 }
            }));
        }
        layers
    }

    /// The newest sentences as the range behind a page, nearest first.
    fn page_layers(&self, n: usize, s: f32) -> Vec<Layer> {
        let place = |i: usize, count: usize, key: u32, shape: Rc<[f32]>| {
            let d = i as f32 / (count - 1).max(1) as f32;
            let y = lerp(372.0, 172.0, 1.0 - (1.0 - d).powf(2.1));
            let near = (0.02 + (y - 172.0) / 150.0).clamp(0.0, 1.0).powf(0.74);
            Layer { key, y: y * s, amp: lerp(22.0, 40.0, d) * s, shape, near, mist: 1.0, hot: 0.0 }
        };
        if self.backdrop.is_empty() {
            return distant(n).into_iter().enumerate().map(|(i, shape)| place(i, 3, 1 + i as u32, shape.into())).collect();
        }
        let count = self.backdrop.len();
        self.backdrop.iter().enumerate().map(|(i, (key, m))| place(i, count, *key, m.columns(n))).collect()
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
            r.live.time.set(lerp(0.62, 1.0, smooth(1.0 - off) * self.glow));
        }
        let top = self.horizon_text();
        let bottom = (self.size.1 - GROUND - ACTIONS_H).max(top);
        self.actions_at.set([0.0, (self.cursor.y - ACTIONS_H / 2.0).clamp(top, bottom)]);
    }

    fn paint_sky(&mut self, p: &Palette, horizon: f32, disc: Disc, px: f32) {
        let cloudy = self.weather.clouds > 0.02 && !matches!(self.stage, Stage::Past(_));
        let key = SkyKey { size: self.size, palette: *p, disc, horizon, clouds: cloudy.then_some((self.clock * 24.0) as u64) };
        if self.sky_key.as_ref() == Some(&key) {
            return;
        }
        self.sky_grid.fit(self.size.0, horizon + 30.0, px);
        let clouds = cloudy.then_some((self.weather.clouds, (self.clock / 52.0) as f32 + 0.4));
        paint::sky(&mut self.sky_grid, p, horizon, disc, clouds, &self.noise);
        self.sky.set(self.sky_grid.w as u32, self.sky_grid.h as u32, self.sky_grid.bytes());
        self.sky_key = Some(key);
    }

    pub fn sky_size(&self) -> (f32, f32) {
        (self.sky_grid.w as f32 * self.sky_grid.size, self.sky_grid.h as f32 * self.sky_grid.size)
    }

    pub fn land_size(&self) -> (f32, f32) {
        (self.land_grid.w as f32 * self.land_grid.size, self.land_grid.h as f32 * self.land_grid.size)
    }

    fn voice_shape(&self, n: usize) -> Vec<f32> {
        let a = &self.voice.levels;
        (0..n)
            .map(|i| {
                let u = i as f32 / (n - 1).max(1) as f32;
                terrain::sample(a, u * (a.len() - 1) as f32) * (u * 12.0).min((1.0 - u) * 26.0 + 0.15).min(1.0)
            })
            .collect()
    }
}

/// The ground when nobody is speaking.
fn rest(n: usize) -> Vec<f32> {
    let c = terrain::Curve::new(77, 9);
    (0..n).map(|i| 0.04 + 0.2 * c.at(i as f32 / n as f32)).collect()
}

/// Mountains for a day with nothing said yet.
fn distant(n: usize) -> [Vec<f32>; 3] {
    std::array::from_fn(|k| {
        let c = terrain::Curve::new(40 + k as u32, 9);
        (0..n).map(|i| c.at(i as f32 / n as f32)).collect()
    })
}
