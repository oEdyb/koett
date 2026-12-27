//! The pill's ending once words have landed: it breaks up into its own pixels, never twice the
//! same way. They keep the colours the pill had, and answer to what is on the screen under them.

use std::sync::OnceLock;
use std::sync::mpsc::Receiver;

use rune::{El, ElementShader, Live, Pixels, ShaderSpec, Tx, el};
use serde_json::json;

use super::face::{Face, HEIGHT, body};
use super::place::SURFACE;
use super::under::{CELL, Under};
use super::{Pill, say};
use crate::terrain::{Noise2, Rng};

/// From the first pixel let go to the last one gone.
pub const LASTS: f64 = 1.25;
/// The wind crosses the pill in this time.
const SWEEP: f32 = 0.52;
/// A pixel glows this long before it lets go.
const BURN: f32 = 0.08;
/// How long the look at the screen may take.
const PATIENCE: f64 = 0.06;
const STEP: f32 = 1.0 / 120.0;
const W: usize = (SURFACE.0 / CELL) as usize;
const H: usize = (SURFACE.1 / CELL) as usize;
/// Fewer ledges than this and there is nothing to land on.
const LEDGES: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// Blown off to the side.
    Wind,
    /// Up, like sparks.
    Rise,
    /// Down, onto what is there.
    Sand,
}

/// Where the wind starts.
#[derive(Clone, Copy, Debug)]
enum Front {
    Right,
    Left,
    Middle,
    Ends,
    Everywhere,
}

struct Grain {
    home: (u8, u8),
    /// In cells and cells a second.
    at: (f32, f32),
    speed: (f32, f32),
    loose_at: f32,
    life: f32,
    luck: f32,
    landed: bool,
}

pub struct Wither {
    face: Face,
    corner: (f32, f32),
    asked: f64,
    /// The screen before the pill came up, and now.
    before: Option<Under>,
    now: Receiver<Under>,
    /// The window stands on the bottom of the screen.
    floor: bool,
    rng: Rng,
    started: Option<f64>,
    done: f32,
    way: Way,
    wind: (f32, f32),
    grains: Vec<Grain>,
    solid: Vec<bool>,
    gust: Noise2,
    cells: Pixels,
    under: Pixels,
    shadow: Live<f32>,
}

pub fn shader() -> &'static ShaderSpec {
    static SPEC: OnceLock<ShaderSpec> = OnceLock::new();
    SPEC.get_or_init(|| ShaderSpec::new(include_str!("wither.wgsl")))
}

impl Wither {
    pub fn new(
        face: Face,
        corner: (f32, f32),
        t: f64,
        before: Option<Under>,
        now: Receiver<Under>,
        floor: bool,
        seed: u32,
    ) -> Self {
        let mut all = Wither {
            face,
            corner,
            asked: t,
            before,
            now,
            floor,
            rng: Rng::new(seed),
            started: None,
            done: 0.0,
            way: Way::Wind,
            wind: (0.0, 0.0),
            grains: Vec::new(),
            solid: vec![false; W * H],
            gust: Noise2::new(),
            cells: Pixels::new(),
            under: Pixels::new(),
            shadow: Live::new(1.0),
        };
        all.under.set(1, 1, vec![0; 4]);
        all.fill();
        all.draw();
        all
    }

    /// Every cell of the pill as a grain that has not moved.
    fn fill(&mut self) {
        let (w, h) = (self.face.size().0, HEIGHT);
        let r = h / 2.0;
        for (j, i) in (0..H).flat_map(|j| (0..W).map(move |i| (j, i))) {
            let (x, y) = (
                (i as f32 + 0.5) * CELL - self.corner.0,
                (j as f32 + 0.5) * CELL - self.corner.1,
            );
            if (x - x.clamp(r, w - r)).hypot(y - r) <= r {
                let luck = self.rng.next();
                let at = (i as f32 + 0.5, j as f32 + 0.5);
                self.grains.push(Grain {
                    home: (i as u8, j as u8),
                    at,
                    speed: (0.0, 0.0),
                    loose_at: f32::MAX,
                    life: 1.0,
                    luck,
                    landed: false,
                });
            }
        }
    }

    fn pick<T: Copy>(&mut self, all: &[T]) -> T {
        all[((self.rng.next() * all.len() as f32) as usize).min(all.len() - 1)]
    }

    /// Chooses how it goes this time.
    fn start(&mut self, screen: Option<Under>) {
        let ledges = screen.map_or(0, |screen| self.learn(screen));
        let drop = self.floor || ledges > LEDGES;
        let mut ways = vec![Way::Wind, Way::Wind, Way::Rise];
        if drop {
            ways.extend([Way::Sand; 3]);
        }
        if ledges > LEDGES * 6 {
            ways.extend([Way::Sand; 3]);
        }
        self.way = self.pick(&ways);
        let front = match self.way {
            Way::Wind => self.pick(&[Front::Right, Front::Right, Front::Left]),
            _ => self.pick(&[
                Front::Right,
                Front::Left,
                Front::Middle,
                Front::Ends,
                Front::Everywhere,
            ]),
        };
        let side = match front {
            Front::Left => -1.0,
            Front::Right => 1.0,
            _ => self.pick(&[-1.0, 1.0]),
        };
        let hard = 0.7 + 0.6 * self.rng.next();
        self.wind = match self.way {
            Way::Wind => (side * 95.0 * hard, -24.0 - 34.0 * self.rng.next()),
            Way::Rise => (side * 18.0 * hard, -95.0 * hard),
            Way::Sand => (side * 9.0 * hard, 0.0),
        };
        let seed = self.rng.next() * 50.0;
        let (w, left) = (self.face.size().0 / CELL, self.corner.0 / CELL);
        for g in &mut self.grains {
            let along = ((g.at.0 - left) / w).clamp(0.0, 1.0);
            let reached = match front {
                Front::Right => 1.0 - along,
                Front::Left => along,
                Front::Middle => (along * 2.0 - 1.0).abs(),
                Front::Ends => 1.0 - (along * 2.0 - 1.0).abs(),
                Front::Everywhere => self.gust.at(g.at.0 * 0.06 + seed, g.at.1 * 0.12 + seed),
            };
            let ragged = self.gust.at(g.at.0 * 0.09 + seed, g.at.1 * 0.22 + seed);
            g.loose_at = BURN + SWEEP * reached + 0.14 * ragged + 0.06 * self.rng.next();
            g.life = match self.way {
                Way::Sand => 0.42 + 0.2 * self.rng.next(),
                _ => 0.24 + 0.26 * self.rng.next(),
            };
            let kick = (self.rng.next() - 0.5, self.rng.next() - 0.5);
            g.speed = match self.way {
                Way::Sand => (kick.0 * 26.0, -8.0 * self.rng.next()),
                _ => (kick.0 * 16.0, kick.1 * 16.0),
            };
        }
    }

    /// Takes in the screen: its colours, and what can be landed on. Returns how much there is.
    fn learn(&mut self, mut screen: Under) -> usize {
        if (screen.w, screen.h) != (W, H) {
            return 0;
        }
        let (left, top) = (
            (self.corner.0 / CELL) as usize,
            (self.corner.1 / CELL) as usize,
        );
        let (right, bottom) = (
            left + (self.face.size().0 / CELL) as usize,
            top + (HEIGHT / CELL) as usize,
        );
        let before = self.before.take().filter(|b| (b.w, b.h) == (W, H));
        let mut count = 0;
        // The pill is in the way of its own picture.
        for (y, x) in (top.saturating_sub(1)..(bottom + 2).min(H))
            .flat_map(|y| (left.saturating_sub(1)..(right + 2).min(W)).map(move |x| (y, x)))
        {
            screen.px[y * W + x] = before.as_ref().map_or([0.0; 3], |b| b.px[y * W + x]);
        }
        for (y, x) in (0..H).flat_map(|y| (0..W).map(move |x| (y, x))) {
            let covered = (top.saturating_sub(2)..bottom + 3).contains(&y)
                && (left.saturating_sub(2)..right + 3).contains(&x);
            self.solid[y * W + x] = match &before {
                Some(b) if covered => b.ledge(x, y),
                None if covered => false,
                _ => screen.ledge(x, y),
            };
            count += usize::from(self.solid[y * W + x] && y > top && (left..right).contains(&x));
        }
        self.under.set(W as u32, H as u32, screen.bytes());
        count
    }

    pub fn tick(&mut self, t: f64) {
        let started = match self.started {
            Some(at) => at,
            None => {
                let screen = self.now.try_recv().ok();
                if screen.is_none() && t - self.asked < PATIENCE {
                    return;
                }
                self.start(screen);
                self.started = Some(t);
                t
            }
        };
        self.run((t - started) as f32);
    }

    fn run(&mut self, age: f32) {
        while self.done < age {
            self.step();
        }
        self.shadow.set((1.0 - age / (SWEEP * 0.9)).clamp(0.0, 1.0));
        self.draw();
    }

    fn step(&mut self) {
        self.done += STEP;
        let now = self.done;
        let pull = if self.way == Way::Sand { 190.0 } else { 0.0 };
        for g in &mut self.grains {
            let age = now - g.loose_at;
            if !(0.0..g.life).contains(&age) {
                if g.landed && age >= g.life {
                    g.landed = false;
                    self.solid[g.at.1 as usize * W + g.at.0 as usize] = false;
                }
                continue;
            }
            if g.landed {
                continue;
            }
            let swirl = self.gust.at(g.at.0 * 0.07 + now * 5.0, g.at.1 * 0.1) - 0.5;
            let lift = self
                .gust
                .at(g.at.0 * 0.06 + 31.0, g.at.1 * 0.09 + now * 4.0)
                - 0.5;
            let follow = STEP * 7.0;
            g.speed.0 += (self.wind.0 * (0.5 + g.luck) + swirl * 50.0 - g.speed.0) * follow;
            if self.way == Way::Sand {
                g.speed.1 += pull * STEP;
            } else {
                g.speed.1 += (self.wind.1 * (0.3 + g.luck) + lift * 60.0 - g.speed.1) * follow;
            }
            let next = (g.at.0 + g.speed.0 * STEP, g.at.1 + g.speed.1 * STEP);
            let (x, y) = (next.0 as usize, next.1 as usize);
            if next.0 < 0.0 || next.1 < 0.0 || x >= W || y >= H {
                if self.floor && y >= H && self.way == Way::Sand && x < W {
                    g.landed = true;
                } else {
                    g.life = age;
                }
                continue;
            }
            // Falling a whole cell onto something; what it starts in lets it through.
            if self.way == Way::Sand
                && y > g.at.1 as usize
                && g.at.1 as usize > g.home.1 as usize
                && self.solid[y * W + x]
            {
                g.landed = true;
                g.life = g.life.max(age + 0.3);
                self.solid[g.at.1 as usize * W + g.at.0 as usize] = true;
                continue;
            }
            g.at = next;
        }
    }

    fn draw(&self) {
        let mut out = vec![[0u8, 0, 0, 255]; W * H];
        for g in &self.grains {
            let age = self.done - g.loose_at;
            let how = if age < -BURN {
                255
            } else if age < 0.0 {
                240 + ((1.0 + age / BURN) * 14.0) as u8
            } else if age < g.life {
                let k = age / g.life;
                let solid = if g.landed || self.way == Way::Sand {
                    ((1.0 - k) * 2.0).min(1.0)
                } else {
                    1.0 - k
                };
                ((solid * 14.0).ceil() as u8).clamp(1, 14) << 4 | (g.luck * 15.0) as u8
            } else {
                continue;
            };
            let to = &mut out[g.at.1 as usize * W + g.at.0 as usize];
            if how >= to[2] {
                *to = [g.home.0, g.home.1, how, 255];
            }
        }
        self.cells
            .set(W as u32, H as u32, out.as_flattened().to_vec());
    }

    /// `back` is whether the pointer may still bring the pill back.
    pub fn view(&self, back: bool) -> El {
        let (w, h) = (self.face.size().0, HEIGHT);
        let (x, y) = self.corner;
        let broken = ElementShader::new(shader())
            .live_f32(&self.shadow)
            .uniform_vec4([x, y, w, h])
            .texture(&self.cells)
            .texture(&self.under)
            .texture(&self.face.heard)
            .hide_while_compiling();
        let mut all = el().key("wither").w_full().h_full().child(
            el().size(SURFACE.0, SURFACE.1)
                .inert()
                .shader(broken)
                .child(body::<Pill>(&self.face).pin(Some(x), Some(y), None, None)),
        );
        if back {
            all = all.child(
                el().pin(Some(x), Some(y), None, None)
                    .size(w, h)
                    .hit()
                    .on_hover_change(|s: &mut Pill, inside, _: &mut Tx| {
                        if s.hovered != inside {
                            s.hovered = inside;
                            say(json!({ "hover": inside }));
                        }
                    }),
            );
        }
        all
    }

    /// For pictures: this far into it.
    pub fn pose(&mut self, age: f32, way: Option<&str>) {
        let screen = self.now.recv().ok();
        self.start(screen);
        for (name, wanted) in [
            ("wind", Way::Wind),
            ("rise", Way::Rise),
            ("sand", Way::Sand),
        ] {
            while way == Some(name) && self.way != wanted {
                self.start(None);
            }
        }
        self.run(age);
    }
}
