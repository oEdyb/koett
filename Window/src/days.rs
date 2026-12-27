//! Every past day on a calendar: one faint range a week, rising with how much was said, under big dates and a topic each.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use rune::{Color, Cursor, El, ImageFilter, Pixels, ScrollSpec, TextStyle, Tx, col, el, row, text};

use crate::history::{Day, MONTHS, WEEKDAYS};
use crate::look::{Look, below_list, frame};
use crate::paint::{self, Disc, Grid, Ridge};
use crate::palette::{Moment, Palette, Weather, lerp};
use crate::swell::{Reach, Swell};
use crate::terrain::{self, Noise2};
use crate::{Page, State};

const GAP: f32 = 10.0;
/// A day's height for its width.
const SHAPE: f32 = 0.8;
const HEADING: f32 = 64.0;
/// The weekdays' bar over the calendar; it stays put while the months scroll under it.
const WEEK_H: f32 = 36.0;
const PAD: f32 = 14.0;
/// Where a day's date and topic start inside it.
const INSET: f32 = 10.0;
const DATE: TextStyle = TextStyle::new(24.0, 700.0).lh(28.0);
const TOPIC: TextStyle = TextStyle::new(14.0, 600.0).lh(18.0);
/// Where the date's line starts in a day, and the topic's under it.
const DATE_TOP: f32 = INSET - 3.0;
const TOPIC_TOP: f32 = DATE_TOP + 28.0 + 2.0;
/// Room under the topic before the day's edge, so today's ring never touches it.
const UNDER_TOPIC: f32 = 9.0;
/// The shortest a day can be: its date and topic, with room around them.
const CARD_MIN_H: f32 = TOPIC_TOP + 18.0 + UNDER_TOPIC;
const WEEKDAY: TextStyle = TextStyle::new(15.0, 600.0).lh(20.0);
/// Half-hours in a day.
const SLOTS: usize = 48;
/// How much of a day's height its range may fill.
const RIDGE: f32 = 0.58;
/// The range's peaks stay under the middle of the topic, so the word reads over it.
const RIDGE_UNDER: f32 = TOPIC_TOP + 18.0 * 0.6;
/// The range is a faint layer under the dates.
const RIDGE_ALPHA: u32 = 0x8c;

/// How far outside a day, in days, its range still feels the pointer.
const NEARBY: f32 = 0.6;
/// How much the rest of a week's range bows while one of its days stands up.
const BOW: f32 = 0.35;

/// The week ranges. One is drawn again only when its days, size or colours change, or the pointer moves its land.
#[derive(Default)]
pub struct Cards {
    weeks: RefCell<HashMap<String, Week>>,
    swell: Cell<Swell>,
    /// How far the calendar is scrolled, in points.
    scroll: Cell<f32>,
}

struct Week {
    key: WeekKey,
    /// Its height per column, 0..1, with nothing risen.
    shape: Vec<f32>,
    grid: Grid,
    pixels: Pixels,
    /// Its top left corner in the window when nothing is scrolled, and a day's size.
    at: (f32, f32),
    card: (f32, f32),
    drawn: Drawn,
}

#[derive(Clone, Copy, PartialEq)]
enum Drawn {
    No,
    Flat,
    Risen,
}

#[derive(Clone, PartialEq)]
struct WeekKey {
    said: Vec<(u32, u32)>,
    most: u32,
    size: (u32, u32, u32),
    palette: Palette,
}

/// One month on the calendar: where it starts in the page, and which of its dates were talked on.
struct Month {
    top: f32,
    first: usize,
    year: i32,
    /// Empty places before the 1st, Monday first.
    lead: usize,
    /// The last date shown: today in this month, else the month's end.
    last: u32,
    /// The day talked on at each date, by date.
    on: HashMap<u32, usize>,
}

impl Month {
    fn weeks(&self) -> usize {
        (self.lead + self.last as usize).div_ceil(7)
    }

    /// The date at a place of a week, if the month has one there.
    fn date(&self, week: usize, place: usize) -> Option<u32> {
        let date = (week * 7 + place) as i64 - self.lead as i64 + 1;
        u32::try_from(date)
            .ok()
            .filter(|d| (1..=self.last).contains(d))
    }
}

struct Grids {
    card: (f32, f32),
    months: Vec<Month>,
}

fn days_in(year: i32, month: usize) -> u32 {
    match month {
        1 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        1 => 28,
        3 | 5 | 8 | 10 => 30,
        _ => 31,
    }
}

/// The days (newest first) as calendar months, newest month first.
fn grids(days: &[Day], today: &str, (w, h): (f32, f32)) -> Grids {
    let width = frame(w, h).1;
    let card_w = ((width - 6.0 * GAP) / 7.0).floor().max(1.0);
    let card = (card_w, (card_w * SHAPE).round().max(CARD_MIN_H));
    let mut months: Vec<Month> = Vec::new();
    let mut top = 0.0;
    for (i, day) in days.iter().enumerate() {
        let same = months
            .last()
            .is_some_and(|m| days[m.first].date[..7] == day.date[..7]);
        if !same {
            if let Some(m) = months.last() {
                top += m.weeks() as f32 * (card.1 + GAP) + HEADING;
            }
            let year = day.date[..4].parse().unwrap_or(2000);
            let first_weekday = (day.weekday as i32 - (day.day as i32 - 1)).rem_euclid(7) as usize;
            let end = days_in(year, day.month);
            let last = if today.get(..7) == Some(&day.date[..7]) {
                today[8..].parse().unwrap_or(end).max(day.day)
            } else {
                end
            };
            months.push(Month {
                top,
                first: i,
                year,
                lead: (first_weekday + 6) % 7,
                last: last.min(end),
                on: HashMap::new(),
            });
        }
        if let Some(m) = months.last_mut() {
            m.on.insert(day.day, i);
        }
    }
    Grids { card, months }
}

/// About how many words were said on a day.
fn said(day: &Day) -> u32 {
    day.talk.iter().map(|(_, words)| *words).sum()
}

pub fn page(s: &State, look: &Look, size: (f32, f32), top: f32) -> El {
    let grids = grids(&s.days, &s.now.date, size);
    let (card_w, card_h) = grids.card;
    let (left, width) = frame(size.0, size.1);
    let this_year = s
        .now
        .date
        .get(..4)
        .and_then(|y| y.parse().ok())
        .unwrap_or(0);
    let most = s.days.iter().map(said).max().unwrap_or(1).max(1);
    let land = {
        let scene = s.scene.borrow();
        (!scene.plain()).then(|| scene.palette())
    };
    let pixel = (3.0 * crate::scene::zoom(size.0, size.1)).round().max(3.0);
    s.cards.swell.set(s.scene.borrow().swell());
    let mut page = col().key("days").w_full().pl(left).pt(PAD);
    for (n, month) in grids.months.iter().enumerate() {
        if n > 0 {
            let name = MONTHS[s.days[month.first].month];
            let name = if month.year == this_year {
                name.to_string()
            } else {
                format!("{name} {}", month.year)
            };
            page = page.child(
                row()
                    .h(HEADING)
                    .pb(10.0)
                    .items_end()
                    .child(text(name).font(TextStyle::new(24.0, 600.0)).color(look.ink)),
            );
        }
        for week in 0..month.weeks() {
            let cells: [Option<(u32, Option<usize>)>; 7] = std::array::from_fn(|place| {
                month
                    .date(week, place)
                    .map(|d| (d, month.on.get(&d).copied()))
            });
            let line = cells.iter().fold(row().gap(GAP), |r, cell| {
                r.child(match *cell {
                    Some((_, Some(i))) => card(s, look, i, (card_w, card_h)),
                    Some((date, None)) => quiet_day(look, date, (card_w, card_h)),
                    None => el().size(card_w, card_h),
                })
            });
            let mut band = el()
                .key(format!("week:{}:{week}", &s.days[month.first].date[..7]))
                .size(width, card_h)
                .mb(GAP);
            if let Some(p) = &land {
                let days: [Option<Option<&Day>>; 7] =
                    cells.map(|c| c.map(|(_, i)| i.map(|i| &s.days[i])));
                let key = format!("{}:{week}", &s.days[month.first].date[..7]);
                let picture = s.cards.week(
                    &key,
                    &days,
                    most,
                    p,
                    (card_w, card_h, pixel),
                    (
                        left,
                        top + WEEK_H + PAD + month.top + week as f32 * (card_h + GAP),
                    ),
                );
                band = band.child(
                    el().pin(Some(0.0), Some(0.0), None, None)
                        .size(width, card_h)
                        .pixels(&picture)
                        .image_filter(ImageFilter::Nearest),
                );
            }
            page = page.child(band.child(line.pin(Some(0.0), Some(0.0), None, None)));
        }
    }
    let starts: Vec<(f32, usize)> = grids.months.iter().map(|m| (m.top, m.first)).collect();
    let (at_top, cards) = (s.days_at.clone(), s.cards.clone());
    let list = page
        .child(below_list())
        .pin(Some(0.0), Some(top + WEEK_H), Some(0.0), Some(0.0))
        .scroll(ScrollSpec::default())
        .mask_fade_y(PAD / (size.1 - top - WEEK_H).max(PAD), 0.0)
        .on_scroll_offset(move |at| {
            cards.scrolled(at.offset[1]);
            let seen = at.offset[1] + card_h * 0.5;
            at_top.set(
                starts
                    .iter()
                    .rev()
                    .find(|(y, _)| *y <= seen)
                    .map_or(0, |(_, first)| *first),
            );
        });
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .child(list)
        .child(weekdays(look, left, top, card_w))
}

/// Monday to Sunday over the columns, whole names where they fit.
fn weekdays(look: &Look, left: f32, top: f32, card_w: f32) -> El {
    let whole = WEEKDAYS
        .iter()
        .all(|name| rune::text::measure(name, &[], WEEKDAY, None).0 + 2.0 * INSET <= card_w);
    let names = WEEKDAYS
        .iter()
        .cycle()
        .skip(1)
        .take(7)
        .fold(row().gap(GAP), |r, name| {
            let name = if whole { *name } else { &name[..3] };
            r.child(
                text(name)
                    .font(WEEKDAY)
                    .color(look.ink(0.92))
                    .w(card_w)
                    .pl(INSET)
                    .nowrap(),
            )
        });
    row()
        .key("weekdays")
        .pin(Some(left - 4.0), Some(top), None, None)
        .h(WEEK_H - 6.0)
        .px(4.0)
        .radius((WEEK_H - 6.0) / 2.0)
        .center_y()
        .fill(look.near.alpha(0.9))
        .border(1.0, look.ink(0.1))
        .child(names)
}

/// A date nothing was said on: only its number, faint.
fn quiet_day(look: &Look, date: u32, (w, h): (f32, f32)) -> El {
    el().size(w, h).child(
        text(date.to_string())
            .font(DATE.features("'tnum' 1"))
            .color(look.ink(0.34))
            .pin(Some(INSET), Some(DATE_TOP), None, None),
    )
}

/// The first of the day's topics that fits whole, so no word is cut.
fn topic(about: &str, room: f32) -> Option<&str> {
    about
        .split(", ")
        .map(str::trim)
        .find(|word| !word.is_empty() && rune::text::measure(word, &[], TOPIC, None).0 <= room)
}

fn card(s: &State, look: &Look, i: usize, (w, h): (f32, f32)) -> El {
    let day = &s.days[i];
    let today = day.date == s.now.date;
    let open = day.clone();
    let name = format!("{} {}", WEEKDAYS[day.weekday], day.long());
    let label = if day.about.is_empty() {
        name
    } else {
        format!("{name}, {}", day.about)
    };
    let mut card = el()
        .key(format!("day:{}", day.date))
        .label(label)
        .size(w, h)
        .radius(14.0)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .press_scale(0.97)
        .hover_group()
        .child(
            text(day.day.to_string())
                .font(DATE.features("'tnum' 1"))
                .color(look.ink)
                .nowrap()
                .pin(Some(INSET), Some(DATE_TOP), None, None),
        );
    if let Some(word) = topic(&day.about, w - 2.0 * INSET) {
        card = card.child(
            text(word.to_string())
                .font(TOPIC)
                .color(look.ink(0.88))
                .nowrap()
                .pin(Some(INSET), Some(TOPIC_TOP), None, None),
        );
    }
    if !day.about.is_empty() {
        card = card.help(day.about.clone());
    }
    let ring = if today {
        look.ink(0.8)
    } else {
        Color::TRANSPARENT
    };
    card.child(
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .radius(14.0)
            .border(2.0, ring)
            .group_border(look.ink(0.6)),
    )
    .on_press(move |s: &mut State, tx: &mut Tx| {
        s.go(
            if today {
                Page::Today
            } else {
                Page::Past(open.clone())
            },
            tx,
        )
    })
}

/// How much was said through a day, by the half hour, 0..1 of its own busiest time.
fn hours(day: &Day) -> [f32; SLOTS] {
    let mut slots = [0.0f32; SLOTS];
    for &(minute, words) in &day.talk {
        slots[(minute.max(0) as usize / 30).min(SLOTS - 1)] += words as f32;
    }
    let soft: [f32; SLOTS] = std::array::from_fn(|i| {
        (0..SLOTS)
            .map(|j| slots[j] * (-((i as f32 - j as f32) / 3.2).powi(2)).exp())
            .sum()
    });
    let top = soft.iter().copied().fold(0.0, f32::max).max(1e-6);
    soft.map(|v| v / top)
}

/// The height of a week's range over `n` columns of `px` points, 0..1, or below 0 where no date is.
/// Each date runs from midnight on its left to midnight on its right; the range rises with what was said then.
fn week_heights(
    days: &[Option<Option<&Day>>; 7],
    most: u32,
    (card_w, px): (f32, f32),
    n: usize,
) -> Vec<f32> {
    let span = card_w + GAP;
    let shapes: Vec<Option<(f32, [f32; SLOTS])>> = days
        .iter()
        .map(|d| {
            d.flatten().map(|day| {
                (
                    (said(day) as f32 / most as f32).sqrt().max(0.15),
                    hours(day),
                )
            })
        })
        .collect();
    let here = |x: f32| -> Option<f32> {
        let place = ((x / span) as usize).min(6);
        let u = ((x - place as f32 * span) / card_w).min(1.0);
        days[place]?;
        Some(shapes[place].as_ref().map_or(0.0, |(tall, h)| {
            tall * terrain::sample(h, u * (SLOTS - 1) as f32).powf(0.55)
        }))
    };
    let raw: Vec<Option<f32>> = (0..n).map(|x| here((x as f32 + 0.5) * px)).collect();
    // Gaps between dates join their neighbours, so the week reads as one range.
    let reach = ((GAP * 1.6) / px).ceil() as i64;
    (0..n as i64)
        .map(|x| {
            if raw[x as usize].is_none()
                && (x - reach..=x + reach).all(|j| raw.get(j as usize).is_none_or(Option::is_none))
            {
                return -1.0;
            }
            let (mut sum, mut weight) = (0.0, 0.0);
            for j in x - reach..=x + reach {
                if let Some(Some(v)) = raw.get(j as usize) {
                    let k = (-((j - x) as f32 / (reach as f32 * 0.6)).powi(2)).exp();
                    sum += v * k;
                    weight += k;
                }
            }
            if weight > 0.0 {
                0.06 + 0.94 * sum / weight
            } else {
                0.06
            }
        })
        .collect()
}

/// How tall a week's range may stand in a day `card_h` high.
fn ridge_height(card_h: f32) -> f32 {
    (card_h * RIDGE).min(card_h - RIDGE_UNDER).max(0.0)
}

/// A week's height `v` (0..1) while the pointer is on it, `near` (0..1) to the pointer: there busy hours climb,
/// silent ones stay low and nothing climbs past 1, so the topics stay as clear as before; the rest bows.
fn pointed(v: f32, near: f32) -> f32 {
    if (0.0..1.0).contains(&v) {
        lerp(v * (1.0 - BOW), v * (2.0 - v), near)
    } else {
        v
    }
}

impl Week {
    fn new(
        key: WeekKey,
        name: &str,
        days: &[Option<Option<&Day>>; 7],
        (card_w, card_h, px): (f32, f32, f32),
    ) -> Self {
        let mut grid = Grid::default();
        grid.fit(7.0 * card_w + 6.0 * GAP, card_h, px);
        let heights = week_heights(days, key.most, (card_w, px), grid.w);
        let seed = terrain::seed(name);
        let (fine, coarse) = (
            terrain::Curve::new(seed, grid.w / 4 + 1),
            terrain::Curve::new(seed.wrapping_add(9), grid.w / 12 + 1),
        );
        let shape = heights
            .iter()
            .enumerate()
            .map(|(x, v)| {
                let u = x as f32 / grid.w as f32;
                if *v < 0.0 {
                    -4.0
                } else {
                    v * (0.84 + 0.16 * fine.at(u)) + 0.05 * coarse.at(u)
                }
            })
            .collect();
        Week {
            key,
            shape,
            grid,
            pixels: Pixels::new(),
            at: (0.0, 0.0),
            card: (card_w, card_h),
            drawn: Drawn::No,
        }
    }

    fn draw(&mut self, swell: &Swell, scroll: f32) {
        let (w, h) = self.card;
        let top = self.at.1 - scroll;
        let reach = Reach {
            band: (top, top + h),
            tall: h * NEARBY,
            wide: w * NEARBY,
            least: 0.0,
        };
        let k = swell.strength(1.0, &reach);
        if k <= 0.0 && self.drawn == Drawn::Flat {
            return;
        }
        let px = self.grid.size;
        let shape: Vec<f32> = self
            .shape
            .iter()
            .enumerate()
            .map(|(x, v)| {
                lerp(
                    *v,
                    pointed(
                        *v,
                        swell.across(1.0, &reach, self.at.0 + (x as f32 + 0.5) * px),
                    ),
                    k,
                )
            })
            .collect();
        let ridge = Ridge {
            y: self.grid.h as f32 * px,
            amp: ridge_height(h),
            shape: &shape,
            near: 0.3,
            mist: 1.0,
            hot: 0.0,
            halo: 0,
            rock: None,
        };
        paint::land(
            &mut self.grid,
            &self.key.palette,
            &Weather::default(),
            &[ridge],
        );
        for v in self.grid.px.iter_mut().filter(|v| **v != 0) {
            *v = *v & 0x00ff_ffff | RIDGE_ALPHA << 24;
        }
        self.pixels
            .set(self.grid.w as u32, self.grid.h as u32, self.grid.bytes());
        self.drawn = if k > 0.0 { Drawn::Risen } else { Drawn::Flat };
    }
}

impl Cards {
    /// The picture of the week called `name`, whose corner is `at` when nothing is scrolled.
    fn week(
        &self,
        name: &str,
        days: &[Option<Option<&Day>>; 7],
        most: u32,
        p: &Palette,
        (card_w, card_h, px): (f32, f32, f32),
        at: (f32, f32),
    ) -> Pixels {
        let key = WeekKey {
            said: days
                .iter()
                .map(|d| {
                    d.flatten()
                        .map_or((0, 0), |day| (day.count as u32, said(day)))
                })
                .collect(),
            most,
            size: (card_w as u32, card_h as u32, px as u32),
            palette: *p,
        };
        let mut all = self.weeks.borrow_mut();
        if all.get(name).is_none_or(|week| week.key != key) {
            all.insert(
                name.to_string(),
                Week::new(key, name, days, (card_w, card_h, px)),
            );
        }
        let Some(week) = all.get_mut(name) else {
            return Pixels::new();
        };
        week.at = at;
        week.draw(&self.swell.get(), self.scroll.get());
        week.pixels.clone()
    }

    /// The pointer moved the land.
    pub fn follow(&self, swell: Swell) {
        if swell != self.swell.replace(swell) {
            self.draw();
        }
    }

    /// The calendar moved under the pointer.
    pub fn scrolled(&self, to: f32) {
        if to != self.scroll.replace(to) {
            self.draw();
        }
    }

    fn draw(&self) {
        for week in self.weeks.borrow_mut().values_mut() {
            week.draw(&self.swell.get(), self.scroll.get());
        }
    }
}

/// The height a postcard's drawing is measured in.
const CARD_H: f32 = 136.0;
/// How much of a sentence's mountain a postcard has room for; more reads as trees.
const CARD_POINTS: usize = 64;

/// Draws `texts` (oldest first) as a small landscape filling `size`.
pub fn postcard(
    grid: &mut Grid,
    texts: &[&str],
    p: &Palette,
    moment: Moment,
    (w, h): (f32, f32),
    noise: &Noise2,
) {
    let s = h / CARD_H;
    grid.fit(w, h, (2.0 * s).round().max(2.0));
    let sun = moment.sun().elevation;
    let x = w * (0.48 + 0.37 * (moment.day_of_year * 37 % 10) as f32 / 10.0);
    let disc = if sun < -5.5 {
        Disc {
            x,
            y: 34.0 * s,
            r: 9.0 * s,
            phase: Some(moment.moon()),
        }
    } else {
        Disc {
            x,
            y: lerp(66.0, 26.0, ((sun + 5.5) / 20.0).clamp(0.0, 1.0)) * s,
            r: 14.0 * s,
            phase: None,
        }
    };
    paint::sky(grid, p, 78.0 * s, disc, None, noise);
    let mut land = Grid::default();
    land.fit(w, h, grid.size);
    let count = texts.len();
    let shapes: Vec<Vec<f32>> = texts
        .iter()
        .rev()
        .map(|t| {
            terrain::columns(
                &terrain::ridge(t)[..CARD_POINTS],
                grid.w,
                terrain::seed(t).wrapping_add(3),
            )
        })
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
    paint::land(&mut land, p, &Weather::default(), &ridges);
    for (to, from) in grid.px.iter_mut().zip(&land.px) {
        if *from != 0 {
            *to = *from;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(date: &str, weekday: usize) -> Day {
        let n = |i: usize| {
            date.split('-')
                .nth(i)
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(1)
        };
        Day {
            date: date.into(),
            weekday,
            month: n(1) as usize - 1,
            day: n(2),
            moment: Moment {
                day_of_year: 1,
                minute: 0,
                utc_offset_minutes: 0,
                unix: 0,
            },
            count: 1,
            talk: Vec::new(),
            about: String::new(),
            last: Vec::new(),
        }
    }

    #[test]
    fn months_sit_on_a_monday_first_calendar_up_to_today() {
        // Saturday 12 December 2026 and Tuesday 3 November 2026, newest first.
        let days = [
            day("2026-12-12", 6),
            day("2026-12-01", 2),
            day("2026-11-03", 2),
        ];
        let g = grids(&days, "2026-12-12", (1000.0, 660.0));
        let (dec, nov) = (&g.months[0], &g.months[1]);
        assert_eq!(
            (dec.lead, dec.last, dec.weeks(), dec.on[&1], dec.on[&12]),
            (1, 12, 2, 1, 0)
        );
        // 1 November 2026 is a Sunday; a past month runs to its end.
        assert_eq!((nov.lead, nov.last, nov.weeks(), nov.first), (6, 30, 6, 2));
        assert!(nov.top > dec.top);
        assert_eq!(
            (
                days_in(2024, 1),
                days_in(2026, 1),
                days_in(2100, 1),
                days_in(2026, 10)
            ),
            (29, 28, 28, 30)
        );
    }

    #[test]
    fn the_topic_clears_the_ring_and_stands_over_the_range_at_every_size() {
        assert_eq!(
            (DATE.line_px(), TOPIC.line_px()),
            (28.0, 18.0),
            "the layout constants follow the type"
        );
        for size in [
            (640.0, 480.0),
            (820.0, 550.0),
            (1000.0, 660.0),
            (1440.0, 880.0),
            (2544.0, 1384.0),
        ] {
            let (_, h) = grids(&[day("2026-12-12", 6)], "2026-12-12", size).card;
            let room = h - (TOPIC_TOP + TOPIC.line_px());
            assert!(room >= UNDER_TOPIC, "{size:?}: {room} under the topic");
            // The ring is 2 points inside the edge; the word keeps clear of it.
            assert!(room - 2.0 >= 6.0, "{size:?}");
            assert!(
                h - ridge_height(h) >= TOPIC_TOP + TOPIC.line_px() * 0.5,
                "{size:?}: the range rises over the topic"
            );
        }
    }

    #[test]
    fn the_day_under_the_pointer_stands_up_and_never_over_its_topic() {
        for i in 0..=100 {
            let v = i as f32 / 100.0;
            assert!(pointed(v, 1.0) >= v && pointed(v, 1.0) <= 1.0, "{v}");
            assert!(pointed(v, 0.0) <= v, "{v}: the rest bows");
        }
        assert!(
            pointed(0.5, 1.0) > 0.7 && pointed(0.06, 1.0) < 0.13,
            "busy hours climb, silent ones stay low"
        );
        assert_eq!(pointed(-4.0, 1.0), -4.0, "no land grows where no date is");
    }

    #[test]
    fn a_week_rises_under_the_pointer_wherever_it_is_scrolled_and_settles_as_it_was() {
        let talked = |date: &str| Day {
            talk: vec![(600, 300), (900, 200)],
            ..day(date, 2)
        };
        let (a, b) = (talked("2026-12-01"), talked("2026-12-03"));
        let days: [Option<Option<&Day>>; 7] = [
            None,
            Some(Some(&a)),
            Some(None),
            Some(Some(&b)),
            None,
            None,
            None,
        ];
        let palette = day("2026-12-01", 2).moment.palette(false);
        let cards = Cards::default();
        cards.week(
            "2026-12:0",
            &days,
            1000,
            &palette,
            (100.0, 90.0, 2.0),
            (0.0, 600.0),
        );
        let land = || cards.weeks.borrow()["2026-12:0"].grid.px.clone();
        let flat = land();
        let mut swell = Swell::default();
        (0..300).for_each(|_| {
            swell.step(Some([160.0, 245.0]), 1.0 / 60.0);
        });
        cards.follow(swell);
        assert!(land() == flat, "the pointer is far above it");
        cards.scrolled(400.0);
        assert!(land() != flat, "scrolled under the pointer it rises");
        (0..300).for_each(|_| {
            swell.step(None, 1.0 / 60.0);
        });
        cards.follow(swell);
        assert!(land() == flat, "it settles exactly as it was");
    }

    #[test]
    fn a_week_is_one_range_that_rises_with_what_was_said() {
        let talked = |date: &str, words: u32| Day {
            talk: vec![(600, words), (630, words)],
            ..day(date, 2)
        };
        let (big, small) = (talked("2026-12-01", 900), talked("2026-12-02", 40));
        // Monday is before the 1st; Tuesday was busy, Wednesday a little, Thursday silent, the rest not yet shown.
        let week: [Option<Option<&Day>>; 7] = [
            None,
            Some(Some(&big)),
            Some(Some(&small)),
            Some(None),
            None,
            None,
            None,
        ];
        let (card_w, px) = (100.0, 2.0);
        let n = ((7.0 * card_w + 6.0 * GAP) / px).ceil() as usize;
        let v = week_heights(&week, 1800, (card_w, px), n);
        let span = |place: usize| {
            let from = ((place as f32 * (card_w + GAP)) / px) as usize;
            &v[from..from + (card_w / px) as usize]
        };
        let peak = |place: usize| span(place).iter().copied().fold(f32::MIN, f32::max);
        assert!(
            span(0)[..10].iter().all(|h| *h < 0.0),
            "no land before the 1st"
        );
        assert!(
            span(5).iter().all(|h| *h < 0.0),
            "no land after the last date shown"
        );
        assert!(
            peak(1) > peak(2) && peak(2) > peak(3),
            "{} {} {}",
            peak(1),
            peak(2),
            peak(3)
        );
        assert!(
            span(3).iter().all(|h| (0.0..0.2).contains(h)),
            "a silent date is low ground"
        );
        // The gaps between dates carry land, so the week reads as one range.
        let gap = ((card_w + GAP / 2.0 + (card_w + GAP)) / px) as usize;
        assert!(v[gap] >= 0.0);
    }
}
