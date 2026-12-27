//! The pill: a small window over everything else that shows what Koett hears and does.
//!
//! It only draws. Koett's engine starts it as `koett-window pill`, writes one JSON line to its
//! standard input whenever the pill should change (`Told`), and reads one line back per press,
//! hover or failure. It never takes the keyboard.

mod art;
mod carry;
mod face;
mod place;
mod told;
mod under;
mod wither;
mod words;

use std::cell::{Cell, RefCell};
use std::io::{BufRead, Write};
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rune::{
    App, AppSpec, Color, Cx, Drag, El, ExclusiveZone, OverlayHandle, OverlayInput, OverlayOptions,
    OverlaySpec, Pixels, Spring, SpringPair, Transition, Tx, Waker, WindowSpec, col, el, icon, row,
    text,
};
use serde_json::json;

use crate::files;
use crate::history::History;
use crate::icons;
use crate::look::color;
use crate::palette::{Moment, lerp};
use crate::scene::Style;
use crate::shell::saved_style;
use crate::terrain::Noise2;
pub use art::Wave;
use art::{Art, Show, Voice};
use carry::{Carry, Ghost};
pub use face::HEIGHT;
use face::{Face, SMALL, WIDTH, body};
use place::{LANE, SURFACE, Screen, Spot, frame, screens};
use told::{Button, Light, Phase, Told};
use under::Under;
use wither::Wither;
use words::Words;

const CHIP: f32 = 36.0;
/// One pixel of mountains, in seconds.
const STEP: f64 = 0.0225;
const LEVELS: usize = 200;
/// The sun's way across the sky while the words are written down.
const CROSSING: f64 = 1.1;
const LEAVING: f64 = 0.28;
const MINUTE: f64 = 20.0;
/// Time between two pictures of words on the move.
const FRAME: f64 = 1.0 / 66.0;
/// Points at the right end kept for the clock.
const CLOCK_ROOM: f32 = 62.0;

struct Pill {
    face: Face,
    handle: Option<OverlayHandle<Pill>>,
    heard: Option<Receiver<Told>>,
    screens: Vec<Screen>,
    spot: Option<Spot>,
    /// The pill's corner inside its window.
    inset: (f32, f32),
    carry: Option<Carry>,
    /// The pill the pointer carries around.
    copy: Option<OverlayHandle<Ghost>>,
    /// Seconds at which an invisible pill's window goes away.
    gone_at: Option<f64>,
    up: bool,
    /// Words have landed since the pill came up.
    landed: bool,
    wither: Option<Wither>,
    /// What the pill came up over.
    under: Option<Receiver<Under>>,
    /// The desktop asks for no animations.
    calm_desktop: Cell<bool>,
    hovered: bool,
    moment: Moment,
    minute_due: f64,
    clock: f64,
    step_due: f64,
    wait_from: f64,
    drift: f32,
    amp: f32,
    level: (f32, f32),
    mine: Vec<f32>,
    theirs: Vec<f32>,
    art: RefCell<Art>,
    postcard_of: String,
    noise: Noise2,
    words: Words,
    words_due: f64,
    /// Whether words show while you talk.
    wordy: bool,
    frozen: bool,
    /// Seconds into a made-up recording, for pictures.
    demo: Option<(f64, Demo)>,
}

impl Pill {
    fn new(all: Vec<Screen>) -> Self {
        Pill {
            face: Face::new(),
            handle: None,
            heard: None,
            screens: all,
            spot: None,
            inset: frame(None, (WIDTH, HEIGHT)).1,
            carry: None,
            copy: None,
            gone_at: None,
            up: false,
            landed: false,
            wither: None,
            under: None,
            calm_desktop: Cell::new(false),
            hovered: false,
            moment: Moment {
                day_of_year: 1,
                minute: 720,
                utc_offset_minutes: 0,
                unix: 0,
            },
            minute_due: 0.0,
            clock: 0.0,
            step_due: 0.0,
            wait_from: 0.0,
            drift: 0.0,
            amp: 0.0,
            level: (0.0, 0.0),
            mine: vec![0.0; LEVELS],
            theirs: vec![0.0; LEVELS],
            art: RefCell::new(Art::new()),
            postcard_of: String::new(),
            noise: Noise2::new(),
            words: Words::new(7),
            words_due: 0.0,
            wordy: true,
            frozen: false,
            demo: None,
        }
    }

    fn moving(&self) -> bool {
        matches!(self.face.told.phase, Phase::Live | Phase::Wait)
    }

    /// Words are on their way in or out.
    fn spelling(&self) -> bool {
        self.face.worded().is_some() && self.up && self.words.busy()
    }

    fn hear(&mut self, told: Told, t: f64) {
        let before = self.face.clone();
        let (was, old_size) = (before.told.phase, before.size());
        self.face.told = told;
        let now = self.face.told.phase;
        if was == Phase::Live && now != Phase::Live {
            self.keep_picture(before.size().0);
        }
        if now == Phase::Wait && was != Phase::Wait {
            self.wait_from = t;
        }
        if now == Phase::Live && was != Phase::Live {
            self.mine.fill(0.0);
            self.theirs.fill(0.0);
            (self.amp, self.level, self.step_due) = (0.0, (0.0, 0.0), t);
            self.words
                .begin(self.face.size().0, self.face.size().0 - CLOCK_ROOM);
        }
        if was == Phase::Live
            && now == Phase::Live
            && wiped(&before.told.said, &self.face.told.said)
        {
            self.words
                .begin(self.face.size().0, self.face.size().0 - CLOCK_ROOM);
        }
        if now == Phase::Live && self.wordy && before.told.said != self.face.told.said {
            self.words.say(&self.face.told.said);
        }
        if now == Phase::Words && was != Phase::Words {
            let room = self.face.size().0 - 22.0 - 58.0 * self.face.told.inside.len() as f32;
            self.words
                .land(&self.face.told.text, self.face.size().0, room, t);
        }
        match now {
            Phase::Words => self.landed = true,
            Phase::Live | Phase::Wait => self.landed = false,
            _ => {}
        }
        if matches!(now, Phase::Live | Phase::Still) {
            self.face.last_clock.clone_from(&self.face.told.text);
        }
        if now == Phase::Words && self.postcard_of != self.face.told.text {
            self.postcard_of.clone_from(&self.face.told.text);
            let g = art::postcard(&self.face.told.text, self.moment, &self.noise);
            self.face.postcard.set(g.w as u32, g.h as u32, g.bytes());
        }
        let shown = now != Phase::Hidden && !(self.face.told.leaving && !self.hovered);
        if shown && !self.up {
            self.up = true;
            self.wither = None;
            if self.gone_at.take().is_none() {
                self.refresh();
                self.settle();
                self.under = self.window().map(|at| under::look(at, SURFACE));
                if let Some(handle) = &self.handle {
                    handle.show();
                    handle.after_presented(|_, outcome, _| {
                        say(json!({ "shown": outcome.is_presented() }))
                    });
                }
            } else {
                say(json!({ "shown": true }));
            }
        } else if !shown && self.up {
            self.up = false;
            let last = if now == Phase::Hidden {
                before
            } else {
                self.face.clone()
            };
            if self.landed
                && self.carry.is_none()
                && last.style == Style::Full
                && !self.calm_desktop.get()
            {
                self.wither = Some(self.wither_away(last, t));
            }
            self.gone_at = Some(
                t + if self.wither.is_some() {
                    wither::LASTS
                } else {
                    LEAVING
                },
            );
        } else if self.up && old_size != self.face.size() && self.carry.is_none() {
            self.settle();
        }
    }

    /// Remembers what the talking looked like, for the pixels the pill ends as.
    fn keep_picture(&self, width: f32) {
        let mut art = self.art.borrow_mut();
        let voice = Voice {
            mine: &self.mine,
            theirs: None,
            amp: self.amp,
        };
        art.paint_bright(width, self.moment, &Show::Listening(voice), self.drift);
        self.face
            .heard
            .set(art.grid.w as u32, art.grid.h as u32, art.grid.bytes());
    }

    /// The look and the time of day, read again whenever the pill comes up.
    fn refresh(&mut self) {
        let chosen = files::load(files::WINDOW).unwrap_or_default();
        self.face.style = saved_style(&chosen, "pill");
        self.art.borrow_mut().wave = Wave::saved(&chosen);
        self.wordy = chosen
            .get("pill_words")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let sky = chosen
            .get("pill_sky")
            .and_then(|v| v.as_bool())
            .unwrap_or(true)
            || self.demo.is_some();
        self.face.sky = sky.then(|| self.words.looks.clone());
        self.spot = Spot::saved(&self.screens, self.face.size());
        self.minute_due = if self.demo.is_some() { f64::MAX } else { 0.0 };
    }

    /// Shows words while you talk, or no longer does.
    fn toggle_words(&mut self) {
        if self.face.told.phase != Phase::Live || self.face.worded().is_none() {
            return;
        }
        self.wordy = !self.wordy;
        match self.wordy {
            true => self.words.say(&self.face.told.said),
            false => self.words.hush(self.clock),
        }
        let wordy = self.wordy;
        if let Err(e) = files::edit(files::WINDOW, |all| {
            all.insert("pill_words".into(), wordy.into());
        }) {
            eprintln!("Koett pill: {e}");
        }
    }

    /// Puts the window where the pill belongs.
    fn settle(&mut self) {
        let (placement, inset) = frame(self.spot.as_ref(), self.face.size());
        self.inset = inset;
        if let Some(handle) = &self.handle {
            if let Some(id) = self.spot.as_ref().and_then(|s| s.screen.id.clone()) {
                handle.set_display(rune::DisplayTarget::Id(id));
            }
            handle.set_placement(Some(placement));
        }
    }

    /// Where the window is, over all screens. Unknown when the desktop chose the screen.
    fn window(&self) -> Option<(f32, f32)> {
        let one = || {
            Some(Spot::resting(
                self.screens.first().filter(|_| self.screens.len() == 1)?,
                self.face.size(),
            ))
        };
        let spot = self.spot.clone().or_else(one)?;
        Some((
            spot.screen.origin.0 + spot.at.0 - self.inset.0,
            spot.screen.origin.1 + spot.at.1 - self.inset.1,
        ))
    }

    fn wither_away(&mut self, last: Face, t: f64) -> Wither {
        let before = self.under.take().and_then(|seen| seen.try_recv().ok());
        let at = self.window();
        let now = match at {
            Some(at) => under::look(at, SURFACE),
            None => std::sync::mpsc::channel().1,
        };
        let floor = self
            .spot
            .as_ref()
            .is_none_or(|s| s.at.1 - self.inset.1 + SURFACE.1 >= s.screen.size.1);
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        Wither::new(last, self.inset, t, before, now, floor, seed)
    }

    fn step(&mut self) {
        let live = self.face.told.phase == Phase::Live;
        let target = if live {
            (self.face.told.level, self.face.told.them.unwrap_or(0.0))
        } else {
            (0.0, 0.0)
        };
        // Slower down than up, so a mountain has a slope on both sides and never ends in a wall.
        let towards = |from: f32, to: f32| lerp(from, to, if to > from { 0.3 } else { 0.11 });
        self.level = (
            towards(self.level.0, target.0),
            towards(self.level.1, target.1),
        );
        for (levels, v) in [
            (&mut self.mine, self.level.0),
            (&mut self.theirs, self.level.1),
        ] {
            levels.remove(0);
            levels.push(v.clamp(0.0, 1.0));
        }
        let loud = if live {
            0.35 + 0.65 * target.0.max(target.1).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.amp += (loud - self.amp) * 0.19;
        self.drift += (STEP as f32) * (0.042 + 0.132 * self.amp);
    }

    /// Moves on to second `t`; true when the picture has to be drawn again.
    fn tick(&mut self, t: f64) -> bool {
        self.clock = t;
        if !self.frozen && t >= self.minute_due {
            self.minute_due = t + MINUTE;
            if let Ok(now) = History::now() {
                self.moment = now.moment;
            }
        }
        if self.spelling() && t >= self.words_due {
            self.words_due = t + FRAME;
            self.words.calm = self.calm_desktop.get();
            self.words.run(t);
        }
        if !self.moving() {
            self.step_due = t;
            return false;
        }
        let mut moved = false;
        // A pill that was asleep catches up by at most a moment.
        self.step_due = self.step_due.max(t - 0.25);
        while self.step_due <= t {
            self.step();
            self.step_due += STEP;
            moved = true;
        }
        moved
    }

    fn draw(&self) {
        if self.wither.is_some() {
            return;
        }
        let moment = self.moment;
        let show = match self.face.told.phase {
            Phase::Live => Show::Listening(Voice {
                mine: &self.mine,
                theirs: self.face.told.them.map(|_| self.theirs.as_slice()),
                amp: self.amp,
            }),
            Phase::Wait => {
                let t = self.clock - self.wait_from;
                Show::Writing(
                    self.face
                        .told
                        .progress
                        .unwrap_or(((t / CROSSING) % 1.0) as f32),
                )
            }
            Phase::Still => Show::Still,
            // The last words stand in its sky.
            Phase::Words if self.face.worded().is_some() => Show::Still,
            _ => Show::Empty,
        };
        let mut art = self.art.borrow_mut();
        art.lights = self.face.worded().map(|_| {
            if self.calm_desktop.get() {
                0.0
            } else {
                (self.clock % 3600.0) as f32
            }
        });
        art.paint(
            self.face.size().0,
            self.face.style,
            moment,
            &show,
            self.drift,
            self.clock,
        );
        self.face
            .pixels
            .set(art.grid.w as u32, art.grid.h as u32, art.grid.bytes());
        let a = self.amp;
        let strength = match (self.face.told.glow, self.face.style) {
            (false, _) | (_, Style::Plain) => 0.0,
            (_, Style::Calm) => 0.08 + 0.12 * a,
            _ => 0.26 + 0.26 * a,
        };
        self.face.glow.set(color(self.face.lit(), strength));
    }
}

/// Tells the engine something.
fn say(what: serde_json::Value) {
    let mut out = std::io::stdout().lock();
    if writeln!(out, "{what}").and_then(|()| out.flush()).is_err() {
        std::process::exit(0);
    }
}

fn poll(s: &mut Pill, t: f64, tx: &mut Tx) -> bool {
    let mut rebuild = false;
    let withering = s.wither.is_some();
    if s.handle.is_none() {
        tx.wake_after(Duration::from_millis(5));
        return false;
    }
    let mut t = t;
    if let Some((at, demo)) = s.demo {
        t = at + 1.0 / 60.0;
        s.demo = Some((t, demo));
        tx.wake_after(Duration::from_millis(1));
        let told = demo(t);
        rebuild |= Told {
            level: s.face.told.level,
            ..told.clone()
        } != s.face.told;
        s.hear(told, t);
    }
    while let Some(told) = s.heard.as_ref().and_then(|h| h.try_recv().ok()) {
        let same = Told {
            level: s.face.told.level,
            them: s.face.told.them,
            ..told.clone()
        } == s.face.told;
        rebuild |= !same;
        s.hear(told, t);
    }
    if s.gone_at.is_some_and(|at| t >= at && !s.frozen) {
        s.gone_at = None;
        rebuild |= s.wither.take().is_some();
        if std::mem::take(&mut s.hovered) {
            say(json!({ "hover": false }));
        }
        s.put_down();
        if let Some(handle) = &s.handle {
            handle.hide();
            say(json!({ "shown": false }));
        }
    }
    if s.tick(t) || rebuild {
        s.draw();
    }
    if rebuild && s.carry.as_ref().is_some_and(Carry::moved) {
        s.follow();
    }
    let (landing, landed) = s.land();
    if landed {
        rebuild = true;
        tx.instant();
    }
    if let Some(wither) = s.wither.as_mut().filter(|_| !s.frozen) {
        wither.tick(t);
    }
    if withering != s.wither.is_some() {
        tx.instant();
    }
    let wait = match s.gone_at {
        Some(_) if s.wither.is_some() => Some(0.001),
        Some(at) => Some((at - t).max(0.0)),
        None => [
            s.spelling().then_some(s.words_due),
            (s.up && s.moving()).then_some(s.step_due),
        ]
        .into_iter()
        .flatten()
        .reduce(f64::min)
        .map(|at| (at - t).max(0.001)),
    };
    let wait = wait.map(Duration::from_secs_f64);
    if let Some(wait) = [wait, landing].into_iter().flatten().min() {
        tx.wake_after(wait);
    }
    rebuild
}

fn view(s: &Pill, cx: &mut Cx<Pill>) -> El {
    s.calm_desktop.set(cx.system_reduced_motion());
    let root = el().w_full().h_full();
    if let Some(wither) = &s.wither {
        return root.child(wither.view(s.face.told.phase != Phase::Hidden));
    }
    if !s.up {
        return root;
    }
    let (pw, ph) = s.face.size();
    let (x, y) = s.inset;
    let above = y >= LANE;
    let lane_at = if above { y - LANE } else { y + ph };
    let mut all = el()
        .key("all")
        .pin(Some(x), Some(y.min(lane_at)), None, None)
        .size(pw, ph + LANE)
        .on_hover_change(|s: &mut Pill, inside, _: &mut Tx| {
            if s.hovered != inside {
                s.hovered = inside;
                say(json!({ "hover": inside }));
            }
        })
        .transition(comes_and_goes())
        .child(
            body::<Pill>(&s.face)
                .on_drag(|s: &mut Pill, d: &mut Drag, tx: &mut Tx| s.drag(d, tx))
                .pin(Some(0.0), Some(if above { LANE } else { 0.0 }), None, None),
        );
    if s.carry.as_ref().is_some_and(Carry::hides_the_pill) {
        all = all.opacity(0.0);
    }
    if !s.carry.as_ref().is_some_and(Carry::moved) {
        all = all.child(
            lane(s, above)
                .pin(Some(0.0), Some(if above { 0.0 } else { ph }), None, None)
                .size(pw, LANE),
        );
    }
    root.child(all)
}

fn comes_and_goes() -> Transition {
    let rise = Transition::opacity()
        .combined(Transition::offset(0.0, 16.0))
        .combined(Transition::scale(0.94));
    rise.springs(SpringPair::new(
        Spring::new(0.35, 0.18),
        Spring::new(0.22, 0.0),
    ))
}

/// The row over the pill: what is wrong on the left, buttons on the right.
fn lane(s: &Pill, above: bool) -> El {
    let solid = color([38.0, 40.0, 46.0], 1.0);
    let chips: Vec<&Button> = s
        .face
        .told
        .lane
        .iter()
        .filter(|b| !b.hover || s.hovered)
        .collect();
    let mut lane = col()
        .key("lane")
        .child(el().h(if above { LANE - CHIP - 8.0 } else { 8.0 }));
    if !chips.is_empty() {
        lane = lane.hit();
    }
    let mut line = row().w_full().h(CHIP).gap(6.0).center_y();
    if let Some(notice) = &s.face.told.notice {
        line = line.child(
            row()
                .h(30.0)
                .px(14.0)
                .radius(15.0)
                .center()
                .fill(solid)
                .min_w(0.0)
                .child(
                    text(notice.clone())
                        .font(SMALL)
                        .color(Color::WHITE)
                        .truncate(),
                ),
        );
    }
    line = line.child(el().grow(1.0));
    for b in chips {
        let id = b.id.clone();
        let ready = !b.waiting;
        // A press begun before it was ready dies with the key it began on.
        let mut chip = row()
            .key(format!("{}:{ready}", b.id))
            .label(b.label.clone())
            .h(CHIP)
            .radius(CHIP / 2.0)
            .center()
            .hit()
            .press_scale(0.95)
            .on_press(move |_: &mut Pill, _: &mut Tx| {
                if ready {
                    say(json!({ "press": id }));
                }
            });
        if b.hover {
            chip = chip.transition(Transition::opacity());
        }
        let (fill, ink) = if b.strong {
            (Color::WHITE, solid)
        } else {
            (solid, Color::WHITE)
        };
        let chip = chip.fill(fill).opacity(if ready { 1.0 } else { 0.5 });
        line = line.child(if b.id == "cancel" {
            chip.w(CHIP).child(icon(&icons::CLOSE, 18.0).color(ink))
        } else {
            chip.px(16.0)
                .child(text(b.label.clone()).font(SMALL).color(ink).nowrap())
        });
    }
    lane.child(line)
}

fn listen(s: &mut Pill, wake: Waker) {
    // Short, so the engine notices when this window no longer keeps up.
    let (tell, heard) = sync_channel(8);
    s.heard = Some(heard);
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            match serde_json::from_str::<Told>(&line) {
                Ok(told) => {
                    // Awake before a full channel can hold this up.
                    wake();
                    if tell.send(told).is_err() {
                        break;
                    }
                    wake();
                }
                Err(e) => eprintln!("Koett pill: {e}"),
            }
        }
        // The engine is gone, and the pill with it.
        std::process::exit(0);
    });
    say(json!({ "ready": true }));
}

/// Somebody talking, as this many heights.
fn talk(count: usize) -> Vec<f32> {
    let shape =
        crate::terrain::ridge("This is how the pill looks while you talk to it, with a few words");
    (0..count)
        .map(|i| crate::terrain::sample(&shape, 20.0 + i as f32 / count as f32 * 58.0) * 0.9)
        .collect()
}

/// The pill's picture in one look, drawing the sound as `wave`.
pub fn preview(style: Style, wave: Wave, moment: Moment, width: f32) -> Pixels {
    let mine = talk((width / art::SIZE) as usize - art::CLOCK);
    let mut art = Art::new();
    art.wave = wave;
    art.paint(
        width,
        style,
        moment,
        &Show::Listening(Voice {
            mine: &mine,
            theirs: None,
            amp: 0.5,
        }),
        0.0,
        0.0,
    );
    let pixels = Pixels::new();
    pixels.set(art.grid.w as u32, art.grid.h as u32, art.grid.bytes());
    pixels
}

/// A pill at sunset with something in it, for pictures.
fn pose(s: &mut Pill, minute: i32, told: Told) {
    s.frozen = true;
    if let Ok(now) = History::now() {
        s.moment = Moment {
            minute,
            ..now.moment
        };
    }
    s.hear(told, 0.0);
    if s.face.told.phase == Phase::Live {
        s.mine = talk(LEVELS);
        s.theirs = s
            .mine
            .iter()
            .cycle()
            .skip(93)
            .take(LEVELS)
            .copied()
            .collect();
        s.amp = 0.6;
        // Nothing new is heard.
        s.step_due = 1e6;
    }
    s.draw();
}

fn live(light: Light) -> Told {
    Told {
        phase: Phase::Live,
        text: "0:12".into(),
        level: 0.5,
        light,
        ..Told::default()
    }
}

fn chip(id: &str, label: &str) -> Button {
    Button {
        id: id.into(),
        label: label.into(),
        ..Button::default()
    }
}

fn voice(x: f32) -> f32 {
    0.12 + 0.8 * (x * 11.0).sin().abs() * (0.45 + 0.55 * (x * 2.3 + 0.6).sin().abs())
}

/// A recording that ends in `then` after two seconds, for pictures.
fn cut(t: f64, then: Told) -> Told {
    if t < 2.0 {
        Told {
            level: voice(t as f32),
            ..live(Light::Dictation)
        }
    } else {
        then
    }
}

/// Two people taking turns until it has been an hour.
fn meeting(t: f64) -> Told {
    let x = t as f32;
    let (mine, theirs) = if x % 2.4 < 1.2 {
        (voice(x), 0.03)
    } else {
        (0.03, voice(x))
    };
    let text = if x < 4.0 { "59:59" } else { "1:00:00" };
    Told {
        level: mine,
        them: Some(theirs),
        text: text.into(),
        ..live(Light::Meeting)
    }
}

/// Somebody saying two things, for pictures.
fn demo(t: f64) -> Told {
    let x = t as f32;
    let talking = (0.3..2.5).contains(&x) || (3.1..5.3).contains(&x);
    let level = if talking { voice(x) } else { 0.03 };
    let said = [
        (5.6, "before the shops close"),
        (2.8, "Remind me to buy candles"),
    ]
    .into_iter()
    .find(|s| x > s.0)
    .map_or("", |s| s.1);
    let words = Told {
        phase: Phase::Words,
        text: "Remind me to buy candles before the shops close".into(),
        inside: vec![chip("copy", "Copy")],
        ..Told::default()
    };
    match x {
        ..7.4 => Told {
            level,
            said: said.into(),
            text: format!("0:{:02}", t as u32),
            ..live(Light::Dictation)
        },
        ..8.0 => Told {
            phase: Phase::Wait,
            light: Light::Dictation,
            ..Told::default()
        },
        ..10.2 => words,
        _ => Told::default(),
    }
}

/// Lights and words in the sky while `demo` plays, for pictures.
fn film(s: &mut Pill, demo: Demo) {
    let minute = std::env::var("KOETT_PILL_MINUTE")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(1150);
    pose(s, minute, Told::default());
    s.demo = Some((0.0, demo));
    s.frozen = false;
    s.minute_due = f64::MAX;
}

type Demo = fn(f64) -> Told;
type Scenes = &'static [(&'static str, fn(&mut Pill))];

const SCENES: Scenes = &[
    ("sky", |s| film(s, demo)),
    ("sky-meeting", |s| film(s, meeting)),
    ("sky-drawing", |s| {
        film(s, |t| Told {
            level: voice(t as f32),
            ..live(Light::Drawing)
        })
    }),
    ("sky-long", |s| {
        film(s, |t| {
            cut(
                t,
                Told {
                    phase: Phase::Wait,
                    light: Light::Dictation,
                    ..Told::default()
                },
            )
        })
    }),
    ("sky-short", |s| {
        film(s, |t| {
            cut(
                t,
                Told {
                    phase: Phase::Words,
                    text: "Ok".into(),
                    inside: vec![chip("copy", "Copy")],
                    ..Told::default()
                },
            )
        })
    }),
    ("sky-note", |s| {
        film(s, |t| {
            cut(
                t,
                Told {
                    phase: Phase::Note,
                    text: "Copied to clipboard".into(),
                    ..Told::default()
                },
            )
        })
    }),
    ("sky-problem", |s| {
        film(s, |t| {
            cut(
                t,
                Told {
                    phase: Phase::Problem,
                    text: "Not pasted · saved".into(),
                    inside: vec![chip("paste", "Paste"), chip("copy", "Copy")],
                    ..Told::default()
                },
            )
        })
    }),
    ("dusk", |s| pose(s, 915, live(Light::Dictation))),
    ("night", |s| pose(s, 1300, live(Light::Dictation))),
    ("day", |s| pose(s, 740, live(Light::Dictation))),
    ("calm", |s| {
        s.face.style = Style::Calm;
        pose(s, 915, live(Light::Dictation));
        s.face.style = Style::Calm;
        s.draw();
    }),
    ("plain", |s| {
        pose(s, 915, live(Light::Dictation));
        s.face.style = Style::Plain;
        s.draw();
    }),
    ("drawing", |s| pose(s, 915, live(Light::Drawing))),
    ("meeting", |s| {
        pose(
            s,
            915,
            Told {
                them: Some(0.4),
                text: "1:02:33".into(),
                lane: vec![chip("stop", "Stop")],
                ..live(Light::Meeting)
            },
        )
    }),
    ("wait", |s| {
        pose(
            s,
            915,
            Told {
                phase: Phase::Wait,
                progress: Some(0.4),
                text: String::new(),
                ..live(Light::Dictation)
            },
        );
        s.face.last_clock = "0:12".into();
    }),
    ("words", |s| {
        pose(
            s,
            915,
            Told {
                phase: Phase::Words,
                text: "Can you move the button to the left of the search field".into(),
                inside: vec![chip("copy", "Copy")],
                ..Told::default()
            },
        )
    }),
    ("note", |s| {
        pose(
            s,
            915,
            Told {
                phase: Phase::Note,
                text: "Copied to clipboard".into(),
                ..Told::default()
            },
        )
    }),
    ("problem", |s| {
        pose(
            s,
            915,
            Told {
                phase: Phase::Problem,
                text: "Not pasted · saved".into(),
                inside: vec![chip("paste", "Paste"), chip("copy", "Copy")],
                ..Told::default()
            },
        )
    }),
    ("wither", |s| {
        let minute = std::env::var("KOETT_PILL_MINUTE")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(915);
        pose(s, minute, live(Light::Dictation));
        pose(
            s,
            minute,
            Told {
                phase: Phase::Words,
                text: "Can you move the button to the left of the search field".into(),
                inside: vec![chip("copy", "Copy")],
                ..Told::default()
            },
        );
        let last = s.face.clone();
        s.hear(Told::default(), 0.0);
        let set = |name: &str| std::env::var(name).ok();
        let read = |name: &str| set(name).and_then(|f| Under::read(&std::fs::read(f).ok()?));
        let (tell, now) = std::sync::mpsc::channel();
        if let Some(under) = read("KOETT_PILL_UNDER") {
            let _ = tell.send(under);
        }
        drop(tell);
        let seed = set("KOETT_PILL_SEED")
            .and_then(|n| n.parse().ok())
            .unwrap_or(1);
        let mut wither = Wither::new(
            last,
            s.inset,
            0.0,
            read("KOETT_PILL_UNDER"),
            now,
            true,
            seed,
        );
        wither.pose(
            set("KOETT_PILL_AGE")
                .and_then(|n| n.parse().ok())
                .unwrap_or(0.3),
            set("KOETT_PILL_WAY").as_deref(),
        );
        s.wither = Some(wither);
    }),
    ("hover", |s| {
        pose(
            s,
            915,
            Told {
                lane: vec![chip("cancel", "Cancel")],
                notice: Some("Microphone is very quiet".into()),
                ..live(Light::Dictation)
            },
        )
    }),
];

pub fn run(args: Vec<String>) {
    rune::run_windows(move |displays| {
        let all = screens(displays);
        let spec = AppSpec::<()> {
            fonts: &[include_bytes!("../../assets/FamiljenGrotesk.ttf")],
            families: ("Familjen Grotesk", "Familjen Grotesk"),
            ..AppSpec::new("Koett pill host", (10.0, 10.0), || (), |_, _| el())
        };
        let mut app = App::new(spec).windowless().args(args);
        let options = OverlayOptions {
            input: OverlayInput::Regions,
            prewarm: true,
            ..OverlayOptions::default()
        };
        let overlay = OverlaySpec::new("koett-pill", SURFACE, view)
            .options(options)
            .exclusive_zone(ExclusiveZone::Ignore)
            .animate_reveal()
            .prewarm_shaders([wither::shader().clone(), words::shader().clone()])
            .setup(listen)
            .poll(poll)
            .on_availability(|_: &mut Pill, now, _: &mut Tx| {
                if now == rune::Availability::Unavailable {
                    say(json!({ "failed": true }));
                    std::process::exit(1);
                }
            });
        let mut pill = Pill::new(all);
        let posed = std::env::var("KOETT_PILL_SCENE")
            .ok()
            .and_then(|name| SCENES.iter().find(|(n, _)| *n == name));
        if let Some((_, pose)) = posed {
            pose(&mut pill);
        }
        let handle = app.overlay(overlay, pill);
        let (copy, ghost) = carry::ghost();
        let copy = app.overlay(copy, ghost);
        if posed.is_some() {
            handle.show();
        }
        let own = handle.clone();
        handle.update(move |s, _| (s.handle, s.copy) = (Some(own), Some(copy)));
        vec![WindowSpec::from_app("host", app)]
    });
}

/// What was said went blank mid-talk, so the words on show are stale.
fn wiped(before: &str, now: &str) -> bool {
    !before.trim().is_empty() && now.trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_after_words_clears_them() {
        assert!(wiped("Remind me to buy candles", ""));
        assert!(!wiped("", ""));
        assert!(!wiped("Remind me", "Remind me to buy"));
        let mut words = Words::new(7);
        words.begin(300.0, 240.0);
        words.say("Remind me to buy candles before the shops close and then call home");
        assert!(words.busy());
        words.begin(300.0, 240.0);
        assert!(!words.busy());
    }
}
