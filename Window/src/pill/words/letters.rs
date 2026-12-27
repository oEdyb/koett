//! Words as a picture the sparks can settle into.

use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, MetadataProvider};
use zeno::{Command, Mask};

use super::{DENSITY, HIGH};

const FONT: &[u8] = include_bytes!("../../../assets/FamiljenGrotesk.ttf");
const SIZE: f32 = 16.0;
/// Where the letters stand, so capitals are in the middle of the pill.
const BASELINE: f32 = 29.5;
/// How far the dark and the light around the letters reach, in pixels.
const SOFT: usize = 5;
/// Points over which words that do not fit fade out.
const FADE: f32 = 30.0;

#[derive(Default)]
pub struct Letters {
    /// Width in pixels.
    w: usize,
    ink: Vec<u8>,
    soft: Vec<u8>,
    /// From where to where the words reach, in points.
    pub from: f32,
    pub to: f32,
}

struct Pen<'a> {
    path: &'a mut Vec<Command>,
    x: f32,
    y: f32,
}

impl Pen<'_> {
    fn at(&self, x: f32, y: f32) -> zeno::Point {
        [self.x + x, self.y - y].into()
    }
}

impl OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.push(Command::MoveTo(self.at(x, y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.path.push(Command::LineTo(self.at(x, y)));
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.path
            .push(Command::QuadTo(self.at(a, b), self.at(x, y)));
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.path.push(Command::CurveTo(
            self.at(a, b),
            self.at(c, d),
            self.at(x, y),
        ));
    }
    fn close(&mut self) {
        self.path.push(Command::Close);
    }
}

impl Letters {
    /// `text` on one line between `from` and `to`, fading out when it is too long.
    pub fn set(text: &str, wide: f32, from: f32, to: f32) -> Self {
        let w = (wide as usize) * DENSITY;
        let mut all = Letters {
            w,
            ink: vec![0; w * HIGH],
            soft: vec![0; w * HIGH],
            from,
            to: from,
        };
        let Ok(font) = FontRef::new(FONT) else {
            return all;
        };
        let place = font.axes().location([("wght", 600.0)]);
        let place = LocationRef::from(&place);
        let size = Size::new(SIZE * DENSITY as f32);
        let (map, widths, outlines) = (
            font.charmap(),
            font.glyph_metrics(size, place),
            font.outline_glyphs(),
        );
        let advance = |c: char| {
            map.map(c)
                .and_then(|g| widths.advance_width(g))
                .unwrap_or(0.0)
                / DENSITY as f32
        };
        let mut path = Vec::new();
        let mut x = from;
        for c in text.chars() {
            if x > to {
                break;
            }
            if let Some(glyph) = map.map(c).and_then(|g| outlines.get(g)) {
                let mut pen = Pen {
                    path: &mut path,
                    x: x * DENSITY as f32,
                    y: BASELINE * DENSITY as f32,
                };
                // A glyph that will not draw is a gap.
                let _ = glyph.draw(DrawSettings::unhinted(size, place), &mut pen);
            }
            x += advance(c);
        }
        all.to = x.min(to);
        Mask::new(&path[..])
            .size(w as u32, HIGH as u32)
            .render_into(&mut all.ink, None);
        if x > to {
            let end = to * DENSITY as f32;
            for (i, ink) in all.ink.iter_mut().enumerate() {
                let room = (end - (i % w) as f32) / (FADE * DENSITY as f32);
                *ink = (f32::from(*ink) * room.clamp(0.0, 1.0)) as u8;
            }
        }
        all.soft = blurred(&all.ink, w);
        all
    }

    /// How much of the square at `x`, `y` is letter, 0..1.
    pub fn ink_in(&self, x: usize, y: usize, side: usize) -> f32 {
        let all =
            (0..side * side).map(|i| f32::from(self.ink[(y + i / side) * self.w + x + i % side]));
        all.sum::<f32>() / (side * side) as f32 / 255.0
    }

    /// Red: the letters. Green: the light around them.
    pub fn picture(&self) -> (u32, u32, Vec<u8>) {
        let bytes = self
            .ink
            .iter()
            .zip(&self.soft)
            .flat_map(|(ink, soft)| [*ink, *soft, 0, 255])
            .collect();
        (self.w as u32, HIGH as u32, bytes)
    }
}

fn blurred(ink: &[u8], w: usize) -> Vec<u8> {
    let mut now = ink.to_vec();
    for _ in 0..2 {
        for (along, across) in [(1, w), (w, 1)] {
            let (len, lines) = if along == 1 { (w, HIGH) } else { (HIGH, w) };
            let from = now.clone();
            for line in 0..lines {
                let at = |i: usize| line * across + i * along;
                let mut sum: u32 = (0..SOFT).map(|i| u32::from(from[at(i)])).sum();
                for i in 0..len {
                    if i + SOFT < len {
                        sum += u32::from(from[at(i + SOFT)]);
                    }
                    if i > SOFT {
                        sum -= u32::from(from[at(i - SOFT - 1)]);
                    }
                    now[at(i)] = (sum / (2 * SOFT as u32 + 1)) as u8;
                }
            }
        }
    }
    now
}
