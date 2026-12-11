//! A past day as a picture of itself, morning on the left: the sky its hours had, mountains where
//! the talking was, and higher land the more was said.

use crate::history::Day;
use crate::paint::{self, Disc, Grid, Ridge};
use crate::palette::{Moment, Palette, Weather, lerp, mix, pixel, unpixel};
use crate::terrain::{self, Curve, Noise2};

/// The height the drawing is measured in.
const TALL: f32 = 136.0;
const SLOTS: usize = 144;
/// Different skies side by side.
const SKIES: usize = 32;
/// How many skies on each side soften one.
const SOFT: usize = 3;
/// Even a short day is this many slots wide.
const SHORTEST: usize = 24;
const WATER: f32 = 100.0;
/// How far down the sun is when it is night.
const DARK: f32 = -5.5;
const AURORA: [[f32; 3]; 2] = [[74.0, 222.0, 160.0], [140.0, 110.0, 230.0]];

/// How a day's talking spread over the card.
struct Spread {
    /// The minute each column stands for.
    minutes: Vec<i32>,
    /// How much was said then, 0..1.
    heights: Vec<f32>,
    /// The share said between midnight and five.
    late: f32,
}

impl Spread {
    fn new(day: &Day, n: usize) -> Spread {
        let mut slots = [0.0f32; SLOTS];
        let (mut total, mut late) = (0.0, 0.0);
        for &(minute, words) in &day.talk {
            slots[(minute.max(0) as usize / 10).min(SLOTS - 1)] += words as f32;
            total += words as f32;
            late += if minute < 300 { words as f32 } else { 0.0 };
        }
        let first = slots.iter().position(|v| *v > 0.0).unwrap_or(60).saturating_sub(3);
        let last = (slots.iter().rposition(|v| *v > 0.0).unwrap_or(90) + 4).min(SLOTS);
        let spare = SHORTEST.saturating_sub(last - first).div_ceil(2);
        let (first, last) = (first.saturating_sub(spare), (last + spare).min(SLOTS));
        let near = |i: usize| -> f32 {
            (0..SLOTS).map(|j| slots[j] * (-((i as f32 - j as f32) / 2.2).powi(2)).exp()).sum()
        };
        let soft: Vec<f32> = (first..last).map(near).collect();
        let top = soft.iter().copied().fold(1.0, f32::max);
        // Half by the clock, half by what was said: long silences shrink.
        let clock = 1.0 / soft.len() as f32;
        let sum: f32 = soft.iter().sum::<f32>().max(1.0);
        let mut passed = vec![0.0];
        for v in &soft {
            passed.push(passed[passed.len() - 1] + 0.5 * clock + 0.5 * v / sum);
        }
        let end = passed[passed.len() - 1];
        let (mut minutes, mut heights) = (Vec::with_capacity(n), Vec::with_capacity(n));
        for x in 0..n {
            let want = x as f32 / n as f32 * end;
            let i = passed.iter().rposition(|p| *p <= want).unwrap_or(0).min(soft.len() - 1);
            let part = ((want - passed[i]) / (passed[i + 1] - passed[i]).max(1e-6)).clamp(0.0, 1.0);
            minutes.push((((first + i) as f32 + part) * 10.0) as i32);
            heights.push((terrain::sample(&soft, i as f32 + part) / top).powf(0.75));
        }
        Spread { minutes, heights, late: late / f32::max(total, 1.0) }
    }
}

/// `rank` is how much was said that day among all days, 0..1.
pub fn draw(grid: &mut Grid, day: &Day, rank: f32, light: bool, (w, h): (f32, f32), noise: &Noise2) {
    let s = h / TALL;
    grid.fit(w, h, (2.0 * s).round().max(2.0));
    let (n, rows) = (grid.w, grid.h);
    let spread = Spread::new(day, n);
    let at = |x: usize| Moment { minute: spread.minutes[x], ..day.moment };
    let sun_at = |x: usize| at(x).sun().elevation;
    let dark: Vec<bool> = (0..n).map(|x| sun_at(x) < DARK).collect();
    let disc_x = |night: bool| -> Option<usize> {
        let run: Vec<usize> = (0..n).filter(|&x| dark[x] == night).collect();
        if run.len() * 5 < n {
            return None;
        }
        // The sun where it stood highest, the moon in the longest stretch of night.
        if !night {
            return run.into_iter().max_by(|a, b| sun_at(*a).total_cmp(&sun_at(*b)));
        }
        let mut best = (0, 0);
        let mut from = None;
        for x in 0..=n {
            match (from, x < n && dark[x]) {
                (None, true) => from = Some(x),
                (Some(a), false) => {
                    if x - a > best.1 - best.0 {
                        best = (a, x);
                    }
                    from = None;
                }
                _ => {}
            }
        }
        Some(usize::midpoint(best.0, best.1))
    };
    let size = grid.size;
    let place = |x: usize| (x as f32 * size).clamp(w * 0.3, w - 26.0 * s);
    let off = Disc { x: -999.0, y: 0.0, r: 1.0, phase: None };
    let sun = disc_x(false).map_or(off, |x| Disc { x: place(x), y: lerp(64.0, 30.0, ((sun_at(x) + 2.0) / 22.0).clamp(0.0, 1.0)) * s, r: 13.0 * s, phase: None });
    let moon = disc_x(true).map_or(off, |x| Disc { x: place(x), y: 38.0 * s, r: 9.0 * s, phase: Some(day.moment.moon()) });

    let calm = rank < 0.25;
    let ground = if calm { WATER } else { 112.0 };
    let tall = lerp(26.0, 66.0, rank);
    let seed = terrain::seed(&day.date);
    let rough = |shape: &[f32], k: u32| terrain::columns(shape, n, seed.wrapping_add(k));
    let (peaks, teeth) = (Curve::new(seed, 11), Curve::new(seed.wrapping_add(5), 27));
    let craggy: Vec<f32> = spread.heights.iter().enumerate().map(|(x, v)| {
        let u = x as f32 / n as f32;
        let edge = |c: &Curve| 1.0 - (c.at(u) * 2.0 - 1.0).abs();
        (v * (0.5 + 0.42 * edge(&peaks) + 0.2 * edge(&teeth))).min(1.0)
    }).collect();
    let main = rough(&craggy, 3);
    let hills: Vec<Vec<f32>> = day.last.iter().rev().take(if calm { 0 } else { 4 }).enumerate()
        .map(|(i, (_, t))| rough(&terrain::ridge(t)[..64], 20 + i as u32)).collect();
    let far = rough(&terrain::ridge(&day.date), 7);
    let mut ridges: Vec<Ridge> = hills.iter().enumerate().map(|(i, shape)| {
        let d = i as f32 / 4.0;
        Ridge { y: lerp(150.0, 116.0, d) * s, amp: 20.0 * s, shape, near: lerp(1.0, 0.5, d), mist: 1.0, hot: 0.0, halo: 0, rock: None }
    }).collect();
    ridges.push(Ridge { y: ground * s, amp: tall * s, shape: &main, near: 0.24, mist: 1.0, hot: 0.0, halo: 0, rock: None });
    ridges.push(Ridge { y: 98.0 * s, amp: lerp(16.0, 30.0, rank) * s, shape: &far, near: 0.02, mist: 1.0, hot: 0.0, halo: 0, rock: None });
    let weather = Weather { snow: ((rank - 0.72) / 0.2).clamp(0.0, 1.0), ..Weather::default() };

    let palettes: Vec<(Palette, bool)> = (0..SKIES).map(|k| {
        let x = (k * 2 + 1) * n / (SKIES * 2);
        let p = at(x).palette(light);
        // The land stays dark, so the words on it can be read.
        (Palette { ground: at(x).palette(false).ground, ..p }, dark[x])
    }).collect();
    let palettes: Vec<(Palette, bool)> = (0..SKIES).map(|k| {
        let around = &palettes[k.saturating_sub(SOFT)..(k + SOFT + 1).min(SKIES)];
        let start = around[0].0;
        let mean = around.iter().enumerate().skip(1).fold(start, |sum, (i, (p, _))| sum.mixed(p, 1.0 / (i + 1) as f32));
        (Palette { ink: palettes[k].0.ink, ..mean }, palettes[k].1)
    }).collect();
    let (mut sky, mut land) = (Grid::default(), Grid::default());
    sky.fit(w, h, size);
    land.fit(w, h, size);
    for (k, (p, night)) in palettes.iter().enumerate() {
        paint::sky(&mut sky, p, 84.0 * s, if *night { moon } else { sun }, None, noise);
        if *night && spread.late > 0.2 {
            aurora(&mut sky, spread.late, seed, noise);
        }
        paint::land(&mut land, p, &weather, &ridges, &mut Vec::new());
        for (y, x) in (0..rows).flat_map(|y| (0..n).map(move |x| (y, x))) {
            let turn = (x as f32 / n as f32 * SKIES as f32 + paint::dither(x, y) - 0.5).clamp(0.0, SKIES as f32 - 1.0);
            if turn as usize == k {
                let i = y * n + x;
                grid.px[i] = if land.px[i] != 0 { land.px[i] } else { sky.px[i] };
            }
        }
    }
    if calm {
        water(grid, (WATER * s / size) as usize);
    }
}

/// Northern lights, for those still up.
fn aurora(sky: &mut Grid, late: f32, seed: u32, noise: &Noise2) {
    let reach = sky.h as f32 * 0.5;
    let shift = (seed % 64) as f32;
    for x in 0..sky.w {
        let u = x as f32 / sky.w as f32;
        let foot = reach * (0.62 + 0.4 * noise.at(u * 5.0 + shift, 1.5));
        let bright = (noise.at(u * 16.0 + shift, 7.5) * 1.3 - 0.2).clamp(0.0, 1.0) * (0.5 + late);
        for y in 0..(foot as usize).min(sky.h) {
            let up = 1.0 - y as f32 / foot;
            let k = bright * (1.0 - up) * 0.95;
            if k > paint::dither(x, y) {
                let o = &mut sky.px[y * sky.w + x];
                *o = pixel(mix(unpixel(*o), mix(AURORA[0], AURORA[1], up), 0.62));
            }
        }
    }
}

/// A lake from row `top` down, holding what stands over it.
fn water(g: &mut Grid, top: usize) {
    for y in top..g.h {
        let deep = (y - top) as f32 / (g.h - top) as f32;
        let from = top.saturating_sub(1 + (y - top) * 3 / 2);
        for x in 0..g.w {
            let ripple = ((y * 7 + x / 5) % 11 == 0) as usize * 2 + (y % 3 == 0) as usize;
            let seen = unpixel(g.px[from * g.w + (x + ripple).min(g.w - 1)]);
            let streak = (x / 7 + y * 5) % 13 == 0 && y % 2 == 0;
            let c = mix(seen, [10.0, 14.0, 34.0], 0.3 + 0.35 * deep);
            g.px[y * g.w + x] = pixel(if streak { mix(c, [255.0; 3], 0.16) } else { c });
        }
    }
}
