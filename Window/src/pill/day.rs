//! A whole day in the pill, for pictures: every talk keeps its mountain where it happened,
//! and older ones sink back into the mist.

use crate::terrain;

/// Seconds the film takes from morning to night.
pub const FILM: f64 = 12.0;
/// The minutes of the day the pill spans, left to right.
const FROM: f32 = 420.0;
const TO: f32 = 1440.0;
/// Minutes a talk takes to rise.
const RISE: f32 = 22.0;
/// Minutes after which a talk starts to settle lower, and how long that takes.
const FRESH: f32 = 60.0;
const SETTLE: f32 = 180.0;

/// When it was said (minute of the day), how wide (pixels), how tall (0..1), and what.
const TALKS: &[(f32, f32, f32, &str)] = &[
    (462.0, 9.0, 0.55, "Good morning what is on the list today"),
    (
        505.0,
        12.0,
        0.8,
        "Can you look at why the build failed last night and fix it",
    ),
    (540.0, 7.0, 0.4, "Thanks"),
    (
        610.0,
        14.0,
        0.9,
        "Write the release notes and keep them short and plain",
    ),
    (655.0, 8.0, 0.5, "Move the button a little to the left"),
    (760.0, 10.0, 0.6, "Lunch at twelve thirty with the team"),
    (
        840.0,
        16.0,
        1.0,
        "Here is the whole plan for the new window and what it has to do first",
    ),
    (872.0, 9.0, 0.7, "No the other one the bigger one"),
    (
        905.0,
        13.0,
        0.85,
        "Find three cabins with a fireplace close to the sea",
    ),
    (960.0, 7.0, 0.45, "Ok ship it"),
    (
        1010.0,
        11.0,
        0.75,
        "Remind me to buy candles before the shops close",
    ),
    (1120.0, 9.0, 0.5, "What should we cook tonight"),
    (
        1235.0,
        12.0,
        0.65,
        "Draft a message about tomorrow",
    ),
    (1330.0, 8.0, 0.4, "Good night"),
];

/// Minute of the day at second `t` of the film.
pub fn minute(t: f64) -> f32 {
    FROM + 25.0 + (t / FILM).clamp(0.0, 1.0) as f32 * (TO - FROM - 45.0)
}

/// The clock the pill shows at second `t`.
pub fn clock(t: f64) -> String {
    let m = minute(t) as u32;
    format!("{:02}:{:02}", m / 60, m % 60)
}

/// One talk: when (minute of the day), how wide (pixels), how tall (0..1), and its shape.
struct Talk {
    start: f32,
    wide: f32,
    tall: f32,
    shape: Vec<f32>,
}

/// The skyline at second `t` over `n` pixels, and where now is (0..1).
pub fn skyline(t: f64, n: usize) -> (Vec<f32>, f32) {
    let m = minute(t);
    let span = n.saturating_sub(super::art::CLOCK) as f32;
    let talks: Vec<Talk> = TALKS.iter().map(|&(start, wide, tall, line)| Talk { start, wide, tall, shape: terrain::ridge(line) }).collect();
    (range(&talks, m, FROM, span, n), at(m, FROM, span) / n as f32)
}

/// Today so far over `n` pixels, from what was said to Koett (minute of the day, words), and
/// where now is (0..1). The day starts at seven, or earlier when the talking did.
pub fn today(said: &[(i32, u32)], now: f32, n: usize) -> (Vec<f32>, f32) {
    let span = n.saturating_sub(super::art::CLOCK) as f32;
    let from = said.first().map_or(FROM, |s| (s.0 as f32 - 20.0).clamp(0.0, FROM));
    let talks: Vec<Talk> = said.iter().map(|&(minute, words)| real(minute, words, "today")).collect();
    (range(&talks, now, from, span, n), at(now, from, span) / n as f32)
}

/// One thing said, as a mountain: longer talks are wider and taller.
fn real(minute: i32, words: u32, day: &str) -> Talk {
    Talk {
        start: minute as f32,
        wide: (3.0 + (words as f32).sqrt() * 1.1).min(14.0),
        tall: (0.3 + 0.7 * (words as f32 / 60.0).min(1.0)).min(1.0),
        shape: terrain::ridge(&format!("{minute} {words} {day}")),
    }
}

/// Pixel of minute `m` over `span` pixels, for a day starting at minute `from`.
fn at(m: f32, from: f32, span: f32) -> f32 {
    (m - from) / (TO - from) * span
}

/// The mountains of every talk said before minute `m`.
fn range(talks: &[Talk], m: f32, from: f32, span: f32, n: usize) -> Vec<f32> {
    let mut heights = vec![0.0; n];
    for talk in talks.iter().filter(|talk| talk.start <= m && talk.start >= from) {
        let grown = ((m - talk.start) / RISE).min(1.0);
        let settled = 1.0 - 0.3 * ((m - talk.start - FRESH) / SETTLE).clamp(0.0, 1.0);
        let (mid, wide, last) = (at(talk.start, from, span), talk.wide, talk.shape.len().saturating_sub(1) as f32);
        let from = (mid - wide).max(0.0) as usize;
        let to = ((mid + wide).ceil() as usize).min(n);
        for (x, h) in heights.iter_mut().enumerate().take(to).skip(from) {
            let u = (x as f32 - (mid - wide)) / (2.0 * wide);
            // A peak with slopes on both sides, never a wall.
            let slope = (u * 2.0).min((1.0 - u) * 2.0).clamp(0.0, 1.0).powf(0.7);
            let v = talk.tall * grown * slope * (0.55 + 0.45 * terrain::sample(&talk.shape, u * last));
            *h = f32::max(*h, v * settled);
        }
    }
    heights
}

/// Every past day as its own skyline, for pictures: `<dir>/<date>.rgba`, and one line per day on
/// standard output: date, label, width and height in pixels.
pub fn strips(dir: &str, width: f32, count: usize) {
    use super::art::{Art, SIZE, Show};
    let days = crate::history::History::open().and_then(|h| h.days()).unwrap_or_default();
    let n = (width / SIZE) as usize;
    for (i, day) in days.iter().take(count).enumerate() {
        let talks: Vec<Talk> = day.talk.iter().map(|&(minute, words)| real(minute, words, &day.date)).collect();
        let heights = range(&talks, TO, FROM, n as f32, n);
        let mut art = Art::new();
        art.lights = Some(i as f32 * 37.0);
        let now = at(day.moment.minute as f32, FROM, n as f32) / n as f32;
        art.paint(width, crate::scene::Style::Full, day.moment, &Show::Day { heights: &heights, now }, 0.0, 0.0);
        if let Err(e) = std::fs::write(format!("{dir}/{}.rgba", day.date), art.grid.bytes()) {
            eprintln!("Koett strips: {e}");
        }
        println!("{} {} {} {}", day.date, day.short(), art.grid.w, art.grid.h);
    }
}
