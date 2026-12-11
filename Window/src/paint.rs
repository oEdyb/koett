//! Pixel drawing: sky, mountains, weather and the cursor's light, on a coarse grid.

use crate::palette::{Palette, Rgb, Weather, hot, lerp, mix, pixel, unpixel};
use crate::terrain::Noise2;

const BAYER: [f32; 16] = {
    let m = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let mut out = [0.0; 16];
    let mut i = 0;
    while i < 16 {
        out[i] = (m[i] as f32 + 0.5) / 16.0;
        i += 1;
    }
    out
};

pub fn dither(x: usize, y: usize) -> f32 {
    BAYER[(y & 3) * 4 + (x & 3)]
}

/// A grid of opaque-or-clear pixels, each `size` points square.
#[derive(Default)]
pub struct Grid {
    pub w: usize,
    pub h: usize,
    pub size: f32,
    pub px: Vec<u32>,
}

impl Grid {
    pub fn fit(&mut self, width: f32, height: f32, size: f32) {
        let (w, h) = ((width / size).ceil() as usize, (height / size).ceil() as usize);
        if (w, h, size) != (self.w, self.h, self.size) {
            *self = Grid { w, h, size, px: vec![0; w * h] };
        }
    }

    pub fn bytes(&self) -> Vec<u8> {
        self.px.iter().flat_map(|p| p.to_le_bytes()).collect()
    }
}

/// The sun, or the moon when it has a phase (0 new, 0.5 full).
#[derive(Clone, Copy, PartialEq)]
pub struct Disc {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    pub phase: Option<f32>,
}

impl Disc {
    fn lit(&self, dx: f32, dy: f32, r: f32) -> bool {
        let Some(phase) = self.phase else { return true };
        let w = (r * r - dy * dy).max(0.0).sqrt();
        let c = (phase * std::f32::consts::TAU).cos();
        let edge = c.signum() * c.abs().min(0.66) * w;
        if phase < 0.5 { dx > edge } else { dx < -edge }
    }
}

const BANDS: usize = 15;

pub fn sky(g: &mut Grid, p: &Palette, horizon: f32, disc: Disc, clouds: Option<(f32, f32)>, noise: &Noise2) {
    let shades: [Rgb; BANDS + 1] = std::array::from_fn(|i| {
        let k = i as f32 / 5.0;
        let j = (k as usize).min(2);
        mix(p.sky[j], p.sky[j + 1], k - j as f32)
    });
    let table = |f: &dyn Fn(Rgb) -> Rgb| -> [u32; BANDS + 1] { std::array::from_fn(|i| pixel(f(shades[i]))) };
    let base = table(&|c| c);
    let glow = table(&|c| mix(c, p.sun, 0.3));
    let bright = table(&|c| mix(c, p.sun, 0.6));
    let cloud_lit = table(&|c| mix(c, p.mist, 0.58));
    let cloud_dark = table(&|c| mix(mix(c, p.mist, 0.3), p.ground[0], 0.28));
    let sun = pixel(p.sun);
    let light = p.glow * if disc.phase.is_some() { 0.55 } else { 1.0 };
    let reach = if disc.phase.is_some() { 1.5 } else { 2.6 };
    let (h, sx, sy, sr) = (horizon / g.size, disc.x / g.size, disc.y / g.size, disc.r / g.size);
    let scale = 3.0 / g.size;
    for y in 0..g.h {
        let down = y as f32 / h;
        let dy = y as f32 - sy;
        for x in 0..g.w {
            let th = dither(x, y);
            let i = ((down.min(1.0) * BANDS as f32 + th * 0.98) as usize).min(BANDS);
            let dx = x as f32 - sx;
            let d = dx.hypot(dy);
            let mut v = base[i];
            if d < sr {
                v = if disc.lit(dx, dy, sr) { sun } else { pixel(mix(shades[((down * BANDS as f32) as usize).min(BANDS)], p.sun, 0.14)) };
            } else {
                let k = light * (1.0 - (d - sr) / (sr * reach));
                if k > 0.0 {
                    if k * k * 0.8 > th {
                        v = bright[i];
                    } else if k > th * 1.25 {
                        v = glow[i];
                    }
                }
                if p.stars > 0.0 && down < 0.8 && d > sr * 1.6 {
                    let n = (x as f64 * 127.1 + y as f64 * 311.7).sin() * 43758.5453;
                    let f = (n - n.floor()) as f32;
                    if f > 1.0 - 0.0035 * p.stars {
                        let s = (0.35 + 0.6 * ((f - 0.9965) / 0.0035)) * p.stars.min(1.0);
                        v = pixel(mix(shades[i], [255.0; 3], s.max(0.0)));
                    }
                }
            }
            if let Some((cover, t)) = clouds
                && down < 1.0
            {
                let (nx, ny) = (x as f32 * 0.017 / scale + t, y as f32 * 0.06 / scale);
                let at = |oy: f32| noise.at(nx, ny - oy) * 0.64 + noise.at(nx * 2.6 + 9.0, (ny - oy) * 2.3) * 0.36;
                let q = at(0.0);
                let k = (q - lerp(0.86, 0.28, cover)) * 4.2 * (1.1 - 0.75 * down);
                if k > th {
                    v = if at(0.22) < q - 0.02 { cloud_lit[i] } else { cloud_dark[i] };
                }
            }
            g.px[y * g.w + x] = v;
        }
    }
}

/// Lights in the sky, brighter over the mountains that are louder: northern lights at night,
/// clouds lit by the sun in the day, and the light around the sun or moon itself.
/// `mine` and `theirs` hold a loudness (0..1) per column.
pub fn lights(g: &mut Grid, p: &Palette, disc: Disc, mine: &[f32], theirs: Option<&[f32]>, t: f32, noise: &Noise2) {
    const SOFT: usize = 7;
    let night = p.stars.clamp(0.0, 1.0);
    // By way of violet: straight from the sun's colours to green is grey.
    let turn = |sun: Rgb, night_light: Rgb| match night * 2.0 {
        k if k < 1.0 => mix(sun, [176.0, 92.0, 214.0], k),
        k => mix([176.0, 92.0, 214.0], night_light, k - 1.0),
    };
    let low = turn(p.sky[3], [64.0, 236.0, 168.0]);
    let high = turn(mix(p.sky[2], p.sky[1], 0.4), [142.0, 92.0, 244.0]);
    // Pale colours need less of them to be as bright.
    let pale = low.into_iter().fold(255.0, f32::min) / 255.0;
    let gain = 1.0 - 0.62 * pale;
    let (w, h) = (g.w, g.h);
    let (sx, sy, sr) = (disc.x / g.size, disc.y / g.size, disc.r / g.size);
    let mut add = |x: usize, y: usize, c: Rgb, k: f32| {
        let o = &mut g.px[y * w + x];
        let under = unpixel(*o);
        *o = pixel(std::array::from_fn(|i| 255.0 - (255.0 - under[i]) * (1.0 - (k * c[i] / 255.0).min(1.0))));
    };
    let (reach, shine) = if disc.phase.is_some() { (sr * 2.2, 0.22) } else { (sr * 3.0, 0.5) };
    for (y, x) in (0..h).flat_map(|y| (0..w).map(move |x| (y, x))) {
        let far = (x as f32 - sx).hypot(y as f32 - sy);
        if far >= sr && far < sr + reach {
            add(x, y, p.sun, shine * (1.0 - (far - sr) / reach).powi(2));
        }
    }
    let loud = |x: usize| mine[x].max(theirs.map_or(0.0, |t| t[x]));
    for x in 0..w {
        let (from, to) = (x.saturating_sub(SOFT), (x + SOFT + 1).min(w));
        let e = (from..to).map(loud).sum::<f32>() / (to - from) as f32;
        let u = x as f32;
        for ribbon in 0..2 {
            let r = ribbon as f32;
            let base = 8.5 + 3.0 * r + 3.4 * (u * 0.043 + t * 0.55 + r * 2.4).sin() + 1.8 * (u * 0.105 - t * 0.8 + r).sin();
            let ray = noise.at(u * 0.21 + t * 0.7 + r * 31.0, t * 0.35) * 0.75 + noise.at(u * 0.05 - t * 0.2, 9.0 + r) * 0.6;
            let strong = gain * (0.28 + 1.25 * e) * ray * (1.0 - 0.25 * r);
            let tall = 3.0 + 7.0 * e + 2.0 * ray;
            for y in 0..h {
                let up = base - y as f32;
                let k = strong * if up < 0.0 { (up * 0.9).exp() } else { (-up / tall).exp() };
                let c = mix(low, high, (up / (tall * 1.1)).clamp(0.0, 1.0));
                add(x, y, c, k);
            }
        }
    }
}

/// One mountain range. `shape` holds a height (0..1) per pixel column.
pub struct Ridge<'a> {
    pub y: f32,
    pub amp: f32,
    pub shape: &'a [f32],
    /// 0 at the horizon, 1 nearest.
    pub near: f32,
    pub mist: f32,
    pub hot: f32,
    /// How many pixels over its skyline that glow reaches.
    pub halo: usize,
    /// Its own colour, instead of the one its distance gives it.
    pub rock: Option<Rgb>,
}

/// The light the cursor carries, in points. Its centre is the cursor itself, never eased.
#[derive(Clone, Copy)]
pub struct Lantern {
    pub x: f32,
    pub y: f32,
    pub rx: f32,
    pub ry: f32,
    pub strength: f32,
    /// Below this height there is text, so the light gets weaker.
    pub text_from: f32,
}

struct Shades {
    flat: [u32; 7],
    lit: [u32; 7],
    dark: [u32; 7],
    snow: u32,
    snow_dark: u32,
    snow_depth: f32,
    shade: f32,
    mist_height: f32,
}

impl Shades {
    fn new(r: &Ridge, p: &Palette, w: &Weather) -> Self {
        let base = r.rock.unwrap_or_else(|| p.ground_at(r.near));
        let near = r.near.clamp(0.0, 1.0);
        let far = 1.0 - near;
        let high = 1.0 - (r.near / 0.42).clamp(0.0, 1.0);
        let mist = (lerp(0.8, 0.0, (r.near / 0.5).clamp(0.0, 1.0)) * r.mist * (1.0 + 0.9 * w.fog) + 0.25 * w.fog * high).min(0.97);
        let table = |f: &dyn Fn(Rgb) -> Rgb| -> [u32; 7] {
            std::array::from_fn(|i| pixel(f(mix(base, p.mist, mist * (i as f32 / 5.0).min(1.0)))))
        };
        let light = p.ink.light;
        let dark = if light { 0.0 } else { 0.16 + 0.2 * far };
        let snow = |c: Rgb, sky: f32, rock: f32| pixel(mix(mix(c, p.sky[1], sky), base, rock));
        Shades {
            flat: table(&|c| c),
            lit: table(&|c| mix(c, p.sun, 0.07 + 0.15 * far)),
            dark: table(&|c| mix(c, p.ground[3], dark)),
            snow: snow([240.0, 246.0, 253.0], if light { 0.06 } else { 0.36 }, 0.12),
            snow_dark: snow([200.0, 214.0, 236.0], if light { 0.2 } else { 0.5 }, 0.2),
            snow_depth: w.snow * high,
            shade: lerp(1.0, 0.0, ((r.near - 0.2) / 0.45).clamp(0.0, 1.0)),
            mist_height: lerp(64.0, 30.0, near),
        }
    }
}

/// Draws `ridges` (nearest first) and clears everything above them.
/// `edges` collects where each ridge's skyline shows, for the lights.
pub fn land(g: &mut Grid, p: &Palette, w: &Weather, ridges: &[Ridge], edges: &mut Vec<(u32, u32)>) {
    edges.clear();
    let size = g.size;
    let shades: Vec<Shades> = ridges.iter().map(|r| Shades::new(r, p, w)).collect();
    let mut glowing = Vec::new();
    for x in 0..g.w {
        let mut floor = g.h;
        for (r, s) in ridges.iter().zip(&shades) {
            let top = ((r.y - r.amp * r.shape[x]) / size).floor().max(0.0) as usize;
            if top >= floor {
                continue;
            }
            let slope = (r.shape[(x + 2).min(g.w - 1)] - r.shape[x.saturating_sub(2)]) * r.amp / size * 0.34;
            for y in top..floor {
                let d = (y - top) as f32 * size;
                let th = dither(x, y);
                let i = (((d / s.mist_height).min(1.0) * 5.0 + th) as usize).min(6);
                let f = (1.0 - d / 46.0) * s.shade;
                let mut v = s.flat[i];
                if f > 0.0 {
                    if -slope * f > th {
                        v = s.dark[i];
                    } else if slope * f > th || (d < size && r.near < 0.9) {
                        v = s.lit[i];
                    }
                }
                if s.snow_depth > 0.02 && d < s.snow_depth * (2.0 + 20.0 * r.shape[x] * r.shape[x]) * (0.5 + th) {
                    v = if -slope > 0.25 { s.snow_dark } else { s.snow };
                }
                g.px[y * g.w + x] = v;
            }
            if r.hot > 0.02 {
                // A skyline that lies on the bottom has nothing to glow.
                let high = (g.h.saturating_sub(top + 1) as f32 / 4.0).min(1.0);
                glowing.push((x, top, r.hot * high, r.halo));
            }
            edges.push((x as u32, top as u32));
            floor = top;
        }
        for y in 0..floor {
            g.px[y * g.w + x] = 0;
        }
    }
    for (x, top, k, halo) in glowing {
        glow_edge(g, x, top, k, halo);
    }
}

/// Lights the skyline at column `x` in the voice colours, with a dithered halo above it.
fn glow_edge(g: &mut Grid, x: usize, top: usize, k: f32, halo: usize) {
    let c = hot(x as f32 / g.w as f32);
    for y in top..(top + 2).min(g.h) {
        let o = &mut g.px[y * g.w + x];
        *o = pixel(mix(unpixel(*o), c, (k * 1.15).min(1.0)));
    }
    for d in 1..=halo.min(top) {
        let y = top - d;
        if k * 0.75 * (1.0 - d as f32 / (halo + 1) as f32).powf(1.6) > dither(x, y) {
            let o = &mut g.px[y * g.w + x];
            *o = if *o >> 24 < 255 { pixel(c) & 0xff_ffff | 0x9c00_0000 } else { pixel(c) };
        }
    }
}

/// Lights the land around the cursor: rock warms, skylines inside catch the voice colours.
pub fn lantern(g: &mut Grid, p: &Palette, l: &Lantern, edges: &[(u32, u32)]) {
    if l.strength < 0.01 {
        return;
    }
    let size = g.size;
    let text = |y: f32| lerp(1.0, 0.42, ((y - l.text_from) / 90.0).clamp(0.0, 1.0));
    let reach = |x: usize, y: usize| {
        let (dx, dy) = ((x as f32 + 0.5) * size - l.x, (y as f32 + 0.5) * size - l.y);
        let d = (dx / l.rx).powi(2) + (dy / l.ry).powi(2);
        if d >= 1.0 { 0.0 } else { (1.0 - d) * l.strength }
    };
    let span = |c: f32, r: f32, max: usize| {
        let a = ((c - r) / size).floor().max(0.0) as usize;
        let b = ((c + r) / size).ceil().max(0.0) as usize;
        a.min(max)..b.min(max)
    };
    let tint = mix(p.sun, hot(l.x / (g.w as f32 * size)), 0.4);
    for y in span(l.y, l.ry, g.h) {
        let soft = text(y as f32 * size);
        for x in span(l.x, l.rx, g.w) {
            let k = reach(x, y) * soft;
            let o = &mut g.px[y * g.w + x];
            if k <= 0.0 || *o >> 24 < 255 {
                continue;
            }
            let step = (k * 4.0 + dither(x, y)).floor() / 4.0;
            if step > 0.0 {
                *o = pixel(mix(unpixel(*o), tint, step * 0.34));
            }
        }
    }
    for &(x, y) in edges {
        let k = reach(x as usize, y as usize);
        if k > 0.04 {
            let at = y as f32 * size;
            // Far skylines stand close together, so each takes less light.
            let far = lerp(0.3, 1.0, ((at - l.text_from + 110.0) / 90.0).clamp(0.0, 1.0));
            let strength = (k * 1.2).min(1.0) * lerp(0.55, 1.0, text(at)) * far;
            glow_edge(g, x as usize, y as usize, strength, 4);
        }
    }
}

fn hash(i: f32) -> f32 {
    let v = (i as f64 * 12.9898).sin() * 43758.5453;
    (v - v.floor()) as f32
}

/// Rain, snow and fog down to `limit`, at second `t`.
pub fn fall(g: &mut Grid, p: &Palette, w: &Weather, limit: f32, horizon: f32, t: f32, noise: &Noise2) {
    if !w.falling() {
        return;
    }
    let bottom = g.h.min((limit / g.size) as usize);
    let (cols, rows) = (g.w as f32, bottom as f32);
    let area = (cols * rows / (318.0 * 115.0)).clamp(0.6, 3.0);
    let mut put = |x: f32, y: f32, c: Rgb, a: f32| {
        let (x, y) = (x.floor(), y.floor());
        if x < 0.0 || y < 0.0 || x >= cols || y >= rows {
            return;
        }
        let a = a * ((rows - y) / 24.0).clamp(0.0, 1.0);
        let o = &mut g.px[y as usize * g.w + x as usize];
        *o = if *o >> 24 < 200 {
            pixel(c) & 0xff_ffff | ((a * 255.0) as u32) << 24
        } else {
            pixel(mix(unpixel(*o), c, a))
        };
    };
    if w.fog > 0.02 {
        let from = ((horizon - 50.0) / g.size).floor();
        let to = ((horizon + 64.0) / g.size).floor();
        for y in from.max(0.0) as usize..(to as usize).min(bottom) {
            let bell = (std::f32::consts::PI * (y as f32 - from) / (to - from)).sin();
            for x in 0..g.w {
                let d = w.fog * bell * (noise.at(x as f32 * 0.013 + t * 0.11, y as f32 * 0.1) * 1.5 - 0.35);
                if d > dither(x, y) {
                    put(x as f32, y as f32, p.mist, 0.8);
                }
            }
        }
    }
    let drop = mix(p.sky[3], [255.0; 3], 0.4);
    for i in 0..(w.rain * 150.0 * area) as usize {
        let i = i as f32;
        let y = (hash(i + 0.3) * 999.0 + t * (95.0 + 60.0 * hash(i))).rem_euclid(rows + 12.0) - 4.0;
        let x = (hash(i + 0.7) * 999.0 * area - y * 0.28).rem_euclid(cols);
        for k in 0..4 {
            let k = k as f32;
            put(x + k * 0.28, y - k, drop, 0.5 - 0.09 * k);
        }
    }
    let flake = if p.ink.light { [255.0; 3] } else { [236.0, 243.0, 255.0] };
    for n in 0..(w.snow * 170.0 * area) as usize {
        let i = n as f32;
        let z = 0.35 + 0.65 * hash(i + 0.9);
        let y = (hash(i + 0.3) * 999.0 + t * (6.0 + 13.0 * z)).rem_euclid(rows + 4.0) - 2.0;
        let x = (hash(i + 0.7) * 999.0 * area + t * (2.0 + 3.0 * z) + (t * 0.8 + i).sin() * 3.0).rem_euclid(cols);
        put(x, y, flake, 0.35 + 0.6 * z);
        if n % 9 == 0 {
            put(x + 1.0, y, flake, 0.8);
        }
    }
}
