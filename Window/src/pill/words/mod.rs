//! What you say, in the pill's sky: at every breath sparks fly up and settle into your words.

mod letters;

use std::collections::VecDeque;
use std::sync::OnceLock;

use rune::{El, ElementShader, Live, Pixels, ShaderSpec};

use super::art::SIZE;
use super::face::HEIGHT;
use crate::palette::{hot, lerp, mix};
use crate::terrain::Rng;
use letters::Letters;

/// Pixels of the letters per point.
const DENSITY: usize = 2;
const HIGH: usize = HEIGHT as usize * DENSITY;
/// Pixels of the letters per pixel of the landscape.
const CELL: usize = SIZE as usize * DENSITY;
const ROWS: usize = HIGH / CELL;
/// Where words begin, in points.
const START: f32 = 22.0;
/// Letters on one line.
const LINE: usize = 25;

/// How long the first letter is ahead of the last.
const SWEEP: f32 = 0.34;
/// How many of the letters' pixels have a spark of their own.
const SPARKS: f32 = 0.18;
/// How long a spark flies, and how long it glows where it landed.
const FLIGHT: f32 = 0.5;
const COOLING: f32 = 0.3;
const FORMING: f32 = 0.95;
const HELD: f32 = 1.35;
/// With more words waiting.
const HURRIED: f32 = 0.6;
const LOOSENING: f32 = 0.9;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Saying {
    Nothing,
    /// Since when, in seconds.
    Words(f64),
    /// The last words: they stay.
    Last(f64),
    Loosening(f64),
}

/// A pixel of the landscape that has some of a letter in it.
struct Cell {
    at: (usize, usize),
    /// Where its spark comes from, in pixels; only a pixel with much letter in it has one.
    from: Option<(f32, f32)>,
    /// How far along the words it is, 0..1.
    along: f32,
    luck: f32,
}

/// What a view needs to draw the words.
#[derive(Clone)]
pub struct Looks {
    letters: Pixels,
    sparks: Pixels,
    /// How much of the letters shows.
    landed: Pixels,
    /// How much the landscape makes way.
    dim: Live<f32>,
}

pub struct Words {
    pub looks: Looks,
    /// The desktop asks for no animations: nothing flies.
    pub calm: bool,
    rng: Rng,
    saying: Saying,
    waiting: VecDeque<String>,
    cells: Vec<Cell>,
    wide: usize,
    /// Where words end while you talk, in points.
    end: f32,
    size: f32,
}

pub fn shader() -> &'static ShaderSpec {
    static SPEC: OnceLock<ShaderSpec> = OnceLock::new();
    SPEC.get_or_init(|| ShaderSpec::new(include_str!("words.wgsl")))
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Looks {
    /// `landscape`, `wide` points wide, with the words over it.
    pub fn over(&self, landscape: El, wide: f32) -> El {
        let words = ElementShader::new(shader())
            .live_f32(&self.dim)
            .uniform_vec4([wide, HEIGHT, SIZE, 0.0])
            .texture(&self.letters)
            .texture(&self.sparks)
            .texture(&self.landed);
        landscape.shader(words)
    }
}

impl Words {
    pub fn new(seed: u32) -> Self {
        let empty = || {
            let p = Pixels::new();
            p.set(1, 1, vec![0, 0, 0, 255]);
            p
        };
        Words {
            looks: Looks {
                letters: empty(),
                sparks: empty(),
                landed: empty(),
                dim: Live::new(0.0),
            },
            calm: false,
            rng: Rng::new(seed),
            saying: Saying::Nothing,
            waiting: VecDeque::new(),
            cells: Vec::new(),
            wide: 0,
            end: 0.0,
            size: 0.0,
        }
    }

    /// No words, in a pill this wide with words up to `end`.
    pub fn begin(&mut self, size: f32, end: f32) {
        (self.size, self.end) = (size, end);
        self.saying = Saying::Nothing;
        self.waiting.clear();
        self.cells.clear();
        self.draw(0.0);
    }

    pub fn busy(&self) -> bool {
        self.saying != Saying::Nothing || !self.waiting.is_empty()
    }

    /// Shows these words as soon as the ones before them have been read.
    pub fn say(&mut self, text: &str) {
        let mut line = String::new();
        for word in text.split_whitespace() {
            if !line.is_empty() && line.chars().count() + word.chars().count() >= LINE {
                self.waiting.push_back(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        if !line.is_empty() {
            self.waiting.push_back(line);
        }
        // Behind by more than two lines is no longer what was just said.
        while self.waiting.len() > 3 {
            self.waiting.pop_front();
        }
    }

    /// Stops showing words.
    pub fn hush(&mut self, t: f64) {
        self.waiting.clear();
        if let Saying::Words(_) = self.saying {
            self.saying = Saying::Loosening(t);
        }
    }

    /// Everything that was said, for good.
    pub fn land(&mut self, text: &str, size: f32, end: f32, t: f64) {
        self.waiting.clear();
        self.size = size;
        self.saying = Saying::Last(t);
        self.set(text, end);
    }

    fn set(&mut self, text: &str, end: f32) {
        let letters = Letters::set(text, self.size, START, end);
        let (w, h, bytes) = letters.picture();
        self.looks.letters.set(w, h, bytes);
        self.wide = w as usize / CELL;
        let reach = (letters.to - letters.from).max(1.0);
        self.cells.clear();
        for (y, x) in (0..ROWS).flat_map(|y| (0..self.wide).map(move |x| (y, x))) {
            let ink = letters.ink_in(x * CELL, y * CELL, CELL);
            if ink <= 0.0 {
                continue;
            }
            let along = ((x as f32 * SIZE - letters.from) / reach).clamp(0.0, 1.0);
            let mut luck = || self.rng.next();
            // Off the mountains below, a little ahead of where they drift to.
            let from = (ink > 0.45 && luck() < SPARKS).then(|| {
                (
                    x as f32 + 4.0 + 22.0 * luck(),
                    ROWS as f32 * (0.45 + 0.5 * luck()),
                )
            });
            self.cells.push(Cell {
                at: (x, y),
                from,
                along,
                luck: luck(),
            });
        }
    }

    /// Moves on to second `t`.
    pub fn run(&mut self, t: f64) {
        match self.saying {
            Saying::Nothing => {
                if let Some(line) = self.waiting.pop_front() {
                    self.set(&line, self.end);
                    self.saying = Saying::Words(t);
                }
            }
            Saying::Words(since) => {
                let held = if self.waiting.is_empty() {
                    HELD
                } else {
                    HURRIED
                };
                if t - since > f64::from(FORMING + held) {
                    self.saying = Saying::Loosening(t);
                }
            }
            Saying::Loosening(since) if t - since > f64::from(LOOSENING) => {
                self.saying = Saying::Nothing;
                self.cells.clear();
            }
            _ => {}
        }
        self.draw(t);
    }

    fn draw(&self, t: f64) {
        let (wide, high) = (self.wide.max(1), ROWS);
        let mut sparks = vec![[0.0f32; 3]; wide * high];
        let mut landed = vec![0.0f32; wide * high];
        let mut put = |x: f32, y: f32, light: f32| {
            if x >= 0.0 && y >= 0.0 && (x as usize) < wide && (y as usize) < high {
                let c = mix(hot(x / wide as f32), [255.0; 3], light * 0.55);
                let to = &mut sparks[y as usize * wide + x as usize];
                for (to, v) in to.iter_mut().zip(c) {
                    *to = to.max(v * light);
                }
            }
        };
        let dim = match self.saying {
            Saying::Nothing => 0.0,
            Saying::Words(at) | Saying::Last(at) => {
                let age = (t - at) as f32;
                let sweep = if matches!(self.saying, Saying::Last(_)) {
                    SWEEP * 0.55
                } else {
                    SWEEP
                };
                for cell in &self.cells {
                    let (x, y) = (cell.at.0 as f32 + 0.5, cell.at.1 as f32 + 0.5);
                    let k = (age - cell.along * sweep - cell.luck * 0.14) / FLIGHT;
                    let cooled = (k - 1.0) * FLIGHT / COOLING;
                    landed[cell.at.1 * wide + cell.at.0] = smooth(0.0, 0.5, cooled);
                    let Some(from) = cell.from.filter(|_| !self.calm && k > 0.0 && cooled < 1.0)
                    else {
                        continue;
                    };
                    if k >= 1.0 {
                        put(x, y, 1.0 - cooled);
                        continue;
                    }
                    let near = 1.0 - (1.0 - k).powi(3);
                    let swing = (k * std::f32::consts::PI).sin() * (cell.luck - 0.5) * 9.0;
                    put(
                        lerp(from.0, x, near),
                        lerp(from.1, y, near) - swing.abs(),
                        smooth(0.0, 0.3, k) * (0.45 + 0.55 * k),
                    );
                }
                smooth(0.0, 0.35, age)
            }
            Saying::Loosening(at) => {
                let age = (t - at) as f32;
                for cell in &self.cells {
                    let go = age - cell.along * SWEEP * 0.8 - cell.luck * 0.2;
                    landed[cell.at.1 * wide + cell.at.0] = 1.0 - smooth(0.0, 0.16, go);
                }
                1.0 - smooth(0.2, LOOSENING, age)
            }
        };
        let bytes = sparks
            .iter()
            .flat_map(|c| [c[0] as u8, c[1] as u8, c[2] as u8, 255])
            .collect();
        self.looks.sparks.set(wide as u32, high as u32, bytes);
        let bytes = landed
            .iter()
            .flat_map(|v| [(v * 255.0) as u8, 0, 0, 255])
            .collect();
        self.looks.landed.set(wide as u32, high as u32, bytes);
        self.looks.dim.set(dim);
    }
}
