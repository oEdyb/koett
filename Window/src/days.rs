//! Every past day as a postcard of its own sentences.

use std::cell::RefCell;
use std::collections::HashMap;

use rune::{Cursor, El, ImageFilter, Pixels, ScrollSpec, TextStyle, Tx, col, el, row, text};

use crate::daycard;
use crate::history::{Day, MONTHS};
use crate::look::{LEFT, Look, RIGHT, below_list, color, type_scale};
use crate::paint::{self, Disc, Grid, Ridge};
use crate::palette::{Moment, Palette, Rgb, Weather, lerp};
use crate::terrain::{self, Noise2};
use crate::{Page, State};

const SMALL: TextStyle = TextStyle::new(13.0, 500.0).lh(18.0);
const GAP: f32 = 14.0;
const CARD_W: f32 = 180.0;
const CARD_H: f32 = 136.0;
const HEADING: f32 = 64.0;
const PAD: f32 = 14.0;
/// How much of a sentence's mountain a postcard has room for; more reads as trees.
const CARD_POINTS: usize = 64;

/// Finished postcards; a day is drawn once per size.
#[derive(Default)]
pub struct Cards(RefCell<HashMap<String, (CardKey, Pixels)>>);

#[derive(Clone, Copy, PartialEq)]
struct CardKey {
    width: usize,
    count: usize,
    rank: u8,
    light: bool,
}

/// One month's postcards: where it starts in the page, and its days.
struct Month {
    top: f32,
    first: usize,
    days: Vec<usize>,
}

struct Grids {
    across: usize,
    card: (f32, f32),
    months: Vec<Month>,
}

fn grids(days: &[Day], (w, h): (f32, f32)) -> Grids {
    let k = type_scale(w, h);
    let room = w - LEFT - RIGHT;
    let across = (((room + GAP) / (CARD_W * k + GAP)) as usize).max(1);
    let card = (((room - GAP * (across - 1) as f32) / across as f32).floor(), CARD_H * k);
    let mut months: Vec<Month> = Vec::new();
    let mut top = 0.0;
    for (i, day) in days.iter().enumerate() {
        let same = months.last().is_some_and(|m| days[m.first].date[..7] == day.date[..7]);
        if !same {
            if let Some(m) = months.last() {
                top += HEADING + m.days.len().div_ceil(across) as f32 * (card.1 + GAP);
            }
            months.push(Month { top, first: i, days: Vec::new() });
        }
        if let Some(m) = months.last_mut() {
            m.days.push(i);
        }
    }
    Grids { across, card, months }
}

pub fn page(s: &State, look: &Look, size: (f32, f32), top: f32) -> El {
    let grids = grids(&s.days, size);
    let (card_w, card_h) = grids.card;
    let mut page = col().key("days").w_full().pl(LEFT).pt(PAD);
    for (n, month) in grids.months.iter().enumerate() {
        if n > 0 {
            let name = MONTHS[s.days[month.first].month];
            page = page.child(row().h(HEADING).pb(12.0).items_end().child(text(name).font(TextStyle::new(24.0, 600.0)).color(look.ink)));
        }
        for line in month.days.chunks(grids.across) {
            let cards = line.iter().fold(row().gap(GAP).pb(GAP), |r, &i| r.child(card(s, look, i, (card_w, card_h))));
            page = page.child(cards);
        }
    }
    let starts: Vec<(f32, usize)> = grids.months.iter().map(|m| (m.top, m.first)).collect();
    let at_top = s.days_at.clone();
    page.child(below_list())
        .pin(Some(0.0), Some(top), Some(0.0), Some(0.0))
        .scroll(ScrollSpec::default())
        .mask_fade_y(PAD / (size.1 - top), 0.0)
        .on_scroll_offset(move |at| {
            let seen = at.offset[1] + card_h * 0.5;
            at_top.set(starts.iter().rev().find(|(y, _)| *y <= seen).map_or(0, |(_, first)| *first));
        })
}

fn card(s: &State, look: &Look, i: usize, (w, h): (f32, f32)) -> El {
    let day = &s.days[i];
    let today = day.date == s.now.date;
    let light = s.prefs.light_days;
    let picture = s.cards.picture(day, rank(&s.days, day), (w, h), light, &s.noise);
    let [r, g, b] = first_sky(day, light);
    let bright = 0.3 * r + 0.59 * g + 0.11 * b > 130.0;
    let ink = if bright { color([20.0, 32.0, 42.0], 1.0) } else { rune::Color::WHITE };
    let open = day.clone();
    el().key(format!("day:{}", day.date)).label(day.long()).size(w, h).clip_rounded(14.0).focusable(true).cursor(Cursor::Pointer).press_scale(0.97).hover_group()
        .child(el().pin(Some(0.0), Some(0.0), None, None).size(w, h).pixels(&picture).image_filter(ImageFilter::Nearest))
        .child(text(day.short()).font(TextStyle::new(17.0, 600.0)).color(ink).pin(Some(13.0), Some(9.0), None, None))
        .child(text(day.about.clone()).font(SMALL).color(rune::Color::WHITE.alpha(0.88)).truncate().max_w(w - 26.0).pin(Some(13.0), None, None, Some(10.0)))
        .child(el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).radius(14.0).border(2.0, rune::Color::TRANSPARENT).group_border(look.ink))
        .on_press(move |s: &mut State, tx: &mut Tx| s.go(if today { Page::Today } else { Page::Past(open.clone()) }, tx))
}

/// How much was said on this day among all days, 0..1.
fn rank(all: &[Day], day: &Day) -> f32 {
    let said = |d: &Day| d.talk.iter().map(|(_, words)| *words).sum::<u32>();
    let less = all.iter().filter(|d| said(d) < said(day)).count();
    if all.len() < 2 { 0.5 } else { less as f32 / (all.len() - 1) as f32 }
}

/// The sky behind the day's name.
fn first_sky(day: &Day, light: bool) -> Rgb {
    let minute = day.talk.first().map_or(day.moment.minute, |(minute, _)| *minute);
    Moment { minute, ..day.moment }.palette(light).sky[0]
}

impl Cards {
    fn picture(&self, day: &Day, rank: f32, (w, h): (f32, f32), light: bool, noise: &Noise2) -> Pixels {
        let key = CardKey { width: w as usize, count: day.count, rank: (rank * 20.0) as u8, light };
        let mut all = self.0.borrow_mut();
        if let Some((k, p)) = all.get(&day.date)
            && *k == key
        {
            return p.clone();
        }
        let pixels = Pixels::new();
        let mut grid = Grid::default();
        daycard::draw(&mut grid, day, rank, light, (w, h), noise);
        pixels.set(grid.w as u32, grid.h as u32, grid.bytes());
        all.insert(day.date.clone(), (key, pixels.clone()));
        pixels
    }
}

/// Draws `texts` (oldest first) as a small landscape filling `size`.
pub fn postcard(grid: &mut Grid, texts: &[&str], p: &Palette, moment: Moment, (w, h): (f32, f32), noise: &Noise2) {
    let s = h / CARD_H;
    grid.fit(w, h, (2.0 * s).round().max(2.0));
    let sun = moment.sun().elevation;
    let x = w * (0.48 + 0.37 * (moment.day_of_year * 37 % 10) as f32 / 10.0);
    let disc = if sun < -5.5 {
        Disc { x, y: 34.0 * s, r: 9.0 * s, phase: Some(moment.moon()) }
    } else {
        Disc { x, y: lerp(66.0, 26.0, ((sun + 5.5) / 20.0).clamp(0.0, 1.0)) * s, r: 14.0 * s, phase: None }
    };
    paint::sky(grid, p, 78.0 * s, disc, None, noise);
    let mut land = Grid::default();
    land.fit(w, h, grid.size);
    let count = texts.len();
    let shapes: Vec<Vec<f32>> = texts
        .iter()
        .rev()
        .map(|t| terrain::columns(&terrain::ridge(t)[..CARD_POINTS], grid.w, terrain::seed(t).wrapping_add(3)))
        .collect();
    let ridges: Vec<Ridge> = shapes
        .iter()
        .enumerate()
        .map(|(i, shape)| {
            let d = (i as f32 / 6.0f32.max(count as f32 - 1.0)).min(1.0);
            Ridge {
                y: lerp(150.0, 84.0, d.powf(0.55)) * s,
                amp: lerp(20.0, 34.0, d) * s,
                shape,
                near: lerp(1.0, 0.02, d.powf(0.6)),
                mist: 1.0,
                hot: 0.0,
                halo: 10,
                rock: None,
            }
        })
        .collect();
    paint::land(&mut land, p, &Weather::default(), &ridges, &mut Vec::new());
    for (to, from) in grid.px.iter_mut().zip(&land.px) {
        if *from != 0 {
            *to = *from;
        }
    }
}
