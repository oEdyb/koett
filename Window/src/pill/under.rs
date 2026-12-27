//! What the pill covers: a small picture of that bit of the screen, only ever in memory.

use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};

use crate::palette::Rgb;

/// Points per pixel of the picture.
pub const CELL: f32 = 2.0;

pub struct Under {
    pub w: usize,
    pub h: usize,
    pub px: Vec<Rgb>,
}

impl Under {
    /// A PPM picture, as `grim` writes it.
    pub fn read(ppm: &[u8]) -> Option<Under> {
        let mut words = ppm.splitn(4, |b| b.is_ascii_whitespace());
        if words.next()? != b"P6" {
            return None;
        }
        let mut number = || {
            std::str::from_utf8(words.next()?)
                .ok()?
                .parse::<usize>()
                .ok()
        };
        let (w, h) = (number()?, number()?);
        let rest = words.next()?;
        let rest = rest.strip_prefix(b"255\n")?;
        (rest.len() == w * h * 3).then(|| Under {
            w,
            h,
            px: rest
                .as_chunks::<3>()
                .0
                .iter()
                .map(|c| c.map(f32::from))
                .collect(),
        })
    }

    fn light(&self, x: usize, y: usize) -> f32 {
        let [r, g, b] = self.px[y * self.w + x];
        (0.3 * r + 0.59 * g + 0.11 * b) / 255.0
    }

    /// Something a pixel can land on begins here: the top of a letter, a line, a window's edge.
    pub fn ledge(&self, x: usize, y: usize) -> bool {
        y > 0 && (self.light(x, y) - self.light(x, y - 1)).abs() > 0.13
    }

    pub fn bytes(&self) -> Vec<u8> {
        self.px
            .iter()
            .flat_map(|c| [c[0] as u8, c[1] as u8, c[2] as u8, 255])
            .collect()
    }
}

/// Looks at this part of the screen. A desktop without `grim` shows nothing.
pub fn look(at: (f32, f32), size: (f32, f32)) -> Receiver<Under> {
    let (tell, seen) = channel();
    std::thread::spawn(move || {
        let part = format!("{},{} {}x{}", at.0, at.1, size.0, size.1);
        let scale = (1.0 / CELL).to_string();
        let shot = Command::new("grim")
            .args(["-s", &scale, "-g", &part, "-t", "ppm", "-"])
            .stderr(Stdio::null())
            .output();
        if let Some(under) = shot.ok().and_then(|o| Under::read(&o.stdout)) {
            let _ = tell.send(under);
        }
    });
    seen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_read_and_its_lines_are_ledges() {
        let mut ppm = b"P6\n2 3\n255\n".to_vec();
        ppm.extend([0; 6].iter().chain(&[255; 6]).chain(&[255; 6]));
        let under = Under::read(&ppm).expect("a picture");
        assert_eq!((under.w, under.h), (2, 3));
        assert!(under.ledge(0, 1) && !under.ledge(0, 2) && !under.ledge(0, 0));
    }

    #[test]
    fn a_broken_picture_is_nothing() {
        assert!(Under::read(b"P6\n2 3\n255\nshort").is_none());
    }
}
