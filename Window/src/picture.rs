//! One drawn picture as numbers, so a page change can move every mountain from where it was.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::paint::{Disc, Ridge};
use crate::palette::{Palette, lerp};

/// One mountain. The same `key` in two pictures is the same mountain.
#[derive(Clone)]
pub struct Layer {
    pub key: u32,
    pub y: f32,
    pub amp: f32,
    pub shape: Rc<[f32]>,
    pub near: f32,
    pub mist: f32,
    pub hot: f32,
}

impl Layer {
    pub fn ridge(&self) -> Ridge<'_> {
        Ridge {
            y: self.y,
            amp: self.amp,
            shape: &self.shape,
            near: self.near,
            mist: self.mist,
            hot: self.hot,
            halo: 10,
            rock: None,
        }
    }
}

/// `layers` run nearest first.
pub struct Picture {
    pub layers: Vec<Layer>,
    pub palette: Palette,
    pub horizon: f32,
    pub disc: Disc,
}

const MOVE: f64 = 0.72;
const BLEND: f64 = 0.62;
/// Mountains nearer than this rise from and sink below the window; the rest meet the horizon.
const FOREGROUND: f32 = 0.6;

/// A picture on its way to the next one.
pub struct Change {
    from: Picture,
    start: Option<f64>,
    at: f64,
}

impl Change {
    pub fn new(from: Picture) -> Self {
        Change {
            from,
            start: None,
            at: 0.0,
        }
    }

    /// Advances to `clock`; true once it has arrived.
    pub fn tick(&mut self, clock: f64) -> bool {
        self.at = clock - *self.start.get_or_insert(clock);
        self.at >= MOVE
    }

    fn eased(&self, length: f64) -> f32 {
        let left = (1.0 - self.at / length).clamp(0.0, 1.0) as f32;
        1.0 - left.powf(3.2)
    }

    pub fn toward(&self, mut to: Picture, height: f32) -> Picture {
        let k = self.eased(MOVE);
        let from = &self.from;
        let before: HashMap<u32, &Layer> = from.layers.iter().map(|l| (l.key, l)).collect();
        let mut kept = HashSet::new();
        for l in &mut to.layers {
            kept.insert(l.key);
            match before.get(&l.key) {
                Some(b) => {
                    l.y = lerp(b.y, l.y, k);
                    l.amp = lerp(b.amp, l.amp, k);
                    l.near = lerp(b.near, l.near, k);
                    l.mist = lerp(b.mist, l.mist, k);
                }
                None => {
                    if l.near > FOREGROUND {
                        l.y = lerp(height, l.y, k);
                    }
                    l.amp *= k;
                }
            }
        }
        to.horizon = lerp(from.horizon, to.horizon, k).round();
        for b in from.layers.iter().filter(|b| !kept.contains(&b.key)) {
            if b.shape.len() != to.layers.first().map_or(0, |l| l.shape.len()) {
                continue;
            }
            let end = if b.near > FOREGROUND {
                height + 20.0
            } else {
                to.horizon
            };
            to.layers.push(Layer {
                y: lerp(b.y, end, k),
                amp: b.amp * (1.0 - k),
                ..b.clone()
            });
        }
        to.layers.sort_by(|a, b| b.y.total_cmp(&a.y));
        to.palette = from.palette.mixed(&to.palette, self.eased(BLEND));
        to.disc.x = lerp(from.disc.x, to.disc.x, k);
        to.disc.y = lerp(from.disc.y, to.disc.y, k);
        to.disc.r = lerp(from.disc.r, to.disc.r, k);
        to
    }
}
