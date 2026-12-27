//! Ridges: how a sentence becomes a mountain, and the noise that draws them.

use crate::palette::lerp;

/// Loudness points kept per sentence.
pub const POINTS: usize = 160;

pub struct Rng(u32);

impl Rng {
    pub fn new(seed: u32) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x6D2B_79F5);
        let s = self.0;
        let mut t = (s ^ s >> 15).wrapping_mul(1 | s);
        t = t.wrapping_add((t ^ t >> 7).wrapping_mul(61 | t)) ^ t;
        (t ^ t >> 14) as f32 / 4_294_967_296.0
    }
}

pub fn seed(text: &str) -> u32 {
    text.chars().fold(2_166_136_261, |a, c| {
        (a ^ c as u32).wrapping_mul(16_777_619)
    })
}

/// Smooth random curve over 0..1 with `n` bumps.
pub struct Curve(Vec<f32>);

impl Curve {
    pub fn new(seed: u32, n: usize) -> Self {
        let mut rng = Rng::new(seed);
        Self((0..n + 2).map(|_| rng.next()).collect())
    }

    pub fn at(&self, u: f32) -> f32 {
        let x = u.max(0.0) * (self.0.len() - 2) as f32;
        let last = self.0.len() - 1;
        let i = (x as usize).min(last);
        let f = x.fract();
        lerp(
            self.0[i],
            self.0[(i + 1).min(last)],
            f * f * (3.0 - 2.0 * f),
        )
    }
}

pub fn sample(a: &[f32], x: f32) -> f32 {
    let i = (x as usize).min(a.len() - 1);
    lerp(a[i], a[(i + 1).min(a.len() - 1)], x - i as f32)
}

/// The shape of a sentence: words are peaks, pauses are passes.
pub fn ridge(text: &str) -> Vec<f32> {
    const WORDS: usize = 90;
    let id = seed(text);
    let mut rng = Rng::new(id);
    let mut a: Vec<f32> = Vec::new();
    for word in text.split_whitespace().take(WORDS) {
        let loud = 0.35 + 0.65 * rng.next();
        let n = 2 + word.chars().count().min(14).div_ceil(2);
        a.extend((0..n).map(|i| {
            loud * (0.35 + 0.65 * (std::f32::consts::PI * (i as f32 + 0.5) / n as f32).sin())
        }));
        let pause = if word.contains(['.', ',', '?', '!']) {
            4
        } else {
            1
        };
        a.extend(std::iter::repeat_n(0.04, pause));
    }
    if a.is_empty() {
        return vec![0.04; POINTS];
    }
    let step = (a.len() - 1) as f32 / (POINTS - 1) as f32;
    let mut o: Vec<f32> = (0..POINTS).map(|i| sample(&a, i as f32 * step)).collect();
    for _ in 0..5 {
        o = (0..POINTS)
            .map(|i| (o[i.saturating_sub(1)] + o[i] * 1.4 + o[(i + 1).min(POINTS - 1)]) / 3.4)
            .collect();
    }
    let swell = Curve::new(id.wrapping_add(1), 4);
    for (i, v) in o.iter_mut().enumerate() {
        *v *= 0.4 + 0.9 * swell.at(i as f32 / POINTS as f32);
    }
    let top = o.iter().copied().fold(f32::MIN, f32::max).max(0.01);
    o.iter_mut().for_each(|v| *v /= top);
    o
}

/// A ridge drawn over `n` pixel columns, roughened so it reads as rock.
pub fn columns(ridge: &[f32], n: usize, seed: u32) -> Vec<f32> {
    let fine = Curve::new(seed, (n as f32 / 5.0).round().max(1.0) as usize);
    let coarse = Curve::new(
        seed.wrapping_add(9),
        (n as f32 / 14.0).round().max(1.0) as usize,
    );
    let step = (ridge.len() - 1) as f32 / n.max(2).saturating_sub(1) as f32;
    (0..n)
        .map(|i| {
            let u = i as f32 / n as f32;
            sample(ridge, i as f32 * step) * (0.82 + 0.1 * fine.at(u)) + 0.16 * coarse.at(u)
        })
        .collect()
}

/// Tiling 2D value noise, for clouds and fog.
pub struct Noise2(Vec<f32>);

impl Noise2 {
    pub fn new() -> Self {
        let mut q: u32 = 4242;
        Self(
            (0..4096)
                .map(|_| {
                    q = q.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    q as f32 / 4_294_967_296.0
                })
                .collect(),
        )
    }

    pub fn at(&self, x: f32, y: f32) -> f32 {
        let (i, j) = (x.floor(), y.floor());
        let (a, b) = (x - i, y - j);
        let (u, v) = (a * a * (3.0 - 2.0 * a), b * b * (3.0 - 2.0 * b));
        let g = |p: f32, q: f32| self.0[((q as i32 & 63) << 6) as usize + (p as i32 & 63) as usize];
        lerp(
            lerp(g(i, j), g(i + 1.0, j), u),
            lerp(g(i, j + 1.0), g(i + 1.0, j + 1.0), u),
            v,
        )
    }
}
