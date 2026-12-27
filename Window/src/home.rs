//! One day's sentences standing in the landscape.

use rune::text::measure_lines;
use rune::{Cursor, El, ScrollSpec, TextStyle, Tx, col, el, icon, row, text};

use crate::history::Sentence;
use crate::look::{LABEL, Look, body, frame, icon_button, keys, pill_button, type_scale};
use crate::scene::{ACTIONS_H, GROUND, Placed};
use crate::{Page, State, icons};

const TIME_W: f32 = 46.0;
const GAP: f32 = 18.0;
/// How far a row's light reaches past its words.
const HALO: f32 = 14.0;
const ROW_PAD: f32 = 18.0;
const LINES: usize = 3;
/// Longest text one row lays out; the rest is a copy away.
const ROW_CHARS: usize = 6000;

/// Room the buttons of a row take: Copy, and Retry/Undo/Fix/Delete while the app runs.
fn actions_width(s: &State) -> f32 {
    let count = if !s.engine.on() {
        1.0
    } else if s.shown.iter().any(|r| r.version_count > 1) {
        5.0
    } else if s.shown.iter().any(|r| r.has_audio) {
        4.0
    } else {
        3.0
    };
    ACTIONS_H * count
}

/// The time, the words and the row's buttons, filling the page column.
fn text_width(s: &State, w: f32, h: f32) -> f32 {
    let k = type_scale(w, h);
    (frame(w, h).1 - TIME_W * k - 2.0 * GAP - actions_width(s))
        .min(660.0 * k)
        .max(200.0)
}

/// Gives every sentence its place in the picture; returns their heights.
pub fn place(s: &State, (w, h): (f32, f32)) -> Vec<f32> {
    let body = body(type_scale(w, h));
    let text_w = text_width(s, w, h);
    let placed: Vec<Placed> = s
        .shown
        .iter()
        .map(|r| {
            let lines = measure_lines(clip(&r.text), body, Some(text_w))
                .len()
                .max(1);
            let lines = if s.open.as_deref() == Some(r.id.as_str()) {
                lines
            } else {
                lines.min(LINES)
            };
            Placed {
                id: r.id.clone(),
                height: (lines + usize::from(!r.title.is_empty())) as f32 * body.line_px()
                    + 2.0 * ROW_PAD,
                text: r.text.clone(),
            }
        })
        .collect();
    let heights = placed.iter().map(|p| p.height).collect();
    let words_at = frame(w, h).0 + TIME_W * type_scale(w, h) + GAP;
    s.scene.borrow_mut().place((w, h), placed, words_at);
    heights
}

pub fn page(s: &State, look: &Look, (w, h): (f32, f32), heights: Vec<f32>, page: El) -> El {
    let scene = s.scene.borrow();
    let k = type_scale(w, h);
    let left = frame(w, h).0;
    let (text_w, time_w, body) = (text_width(s, w, h), TIME_W * k, body(k));
    let row_w = time_w + text_w + 2.0 * GAP + actions_width(s) + 2.0 * HALO;
    let mut list = col()
        .key(format!("list:{}", s.page.name()))
        .w_full()
        .child(el().h(scene.pad));
    for ((r, live), height) in s.shown.iter().zip(scene.live()).zip(heights) {
        let open = s.open.as_deref() == Some(r.id.as_str());
        let id = r.id.clone();
        let mut words = text(clip(&r.text))
            .font(body)
            .color(look.ink)
            .w(text_w)
            .wrap();
        if !open {
            words = words.max_lines(LINES);
        }
        if !r.title.is_empty() {
            let title = text(r.title.clone())
                .font(TextStyle::new(17.5 * k, 600.0).lh(body.line_px()))
                .color(look.ink)
                .w(text_w)
                .max_lines(1);
            words = col().child(title).child(words);
        }
        // The light behind the row under the pointer says which one its buttons act on.
        let light = el()
            .pin(Some(0.0), Some(5.0), Some(0.0), Some(5.0))
            .radius(16.0)
            .fill(rune::Color::TRANSPARENT)
            .group_fill(look.ink(0.07));
        list = list.child(
            row()
                .key(r.id.clone())
                .h(height)
                .w(row_w)
                .ml(left - HALO)
                .px(HALO)
                .pt(ROW_PAD)
                .gap(GAP)
                .hover_group()
                .live_opacity(&live.opacity)
                .child(light)
                .child(
                    text(r.when.clone())
                        .font(
                            TextStyle::new(14.0 * k, 400.0)
                                .lh(26.5 * k)
                                .features("'tnum' 1"),
                        )
                        .color(look.ink)
                        .w(time_w)
                        .nowrap()
                        .live_opacity(&live.time),
                )
                .child(words)
                .child(
                    actions(s, look, r)
                        .self_start()
                        .mt((body.line_px() - ACTIONS_H) / 2.0),
                )
                .cursor(Cursor::Default)
                .on_press(move |s: &mut State| s.open = if open { None } else { Some(id.clone()) }),
        );
    }
    if s.shown.is_empty() && s.finding {
        list = list.child(
            text("Nothing found")
                .font(body)
                .color(look.ink)
                .pl(left)
                .pt(ROW_PAD),
        );
    }
    let follow = s.scene.clone();
    let list = list
        .child(el().h(44.0))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(GROUND))
        .scroll(ScrollSpec::stick_bottom())
        .mask_fade_y(0.0, 26.0 / (h - GROUND))
        .on_scroll_offset(move |at| follow.borrow_mut().scrolled(at.offset[1], at.max[1]));
    page.child(list).child(ground(s, look, (w, h)))
}

fn clip(text: &str) -> &str {
    text.char_indices()
        .nth(ROW_CHARS)
        .map_or(text, |(i, _)| &text[..i])
}

/// A row's own buttons, shown while the pointer or the keyboard is on it.
fn actions(s: &State, look: &Look, sentence: &Sentence) -> El {
    let id = sentence.id.as_str();
    let button = |glyph, name| icon_button(look.ink, look.ink(0.12), glyph, name, ACTIONS_H);
    let copy = if s.copied.as_deref() == Some(id) {
        &icons::DONE
    } else {
        &icons::COPY
    };
    let (copied, fixed, deleted) = (id.to_string(), id.to_string(), id.to_string());
    let mut row = row()
        .key(format!("actions:{id}"))
        .radius(13.0)
        .fill(look.pop)
        .border(1.0, look.ink(0.14))
        .shadow(4.0, 14.0, rune::Color::BLACK.alpha(0.25))
        .group_opacity(0.0, 1.0)
        .child(
            button(copy, "Copy").on_press(move |s: &mut State, tx: &mut Tx| s.copy(&copied, tx)),
        );
    if !s.engine.on() {
        return row;
    }
    if sentence.has_audio || sentence.version_count > 1 {
        let retried = id.to_string();
        row = row.child(
            button(&icons::RETRY, "Retry")
                .on_press(move |s: &mut State, tx: &mut Tx| s.begin_retry(&retried, tx)),
        );
    }
    if sentence.version_count > 1 {
        let undone = id.to_string();
        row = row.child(
            button(&icons::UNDO, "Undo")
                .on_press(move |s: &mut State, _: &mut Tx| s.restore_version(&undone, None)),
        );
    }
    row.child(
        button(&icons::FIX, "Fix a word")
            .on_press(move |s: &mut State, tx: &mut Tx| s.begin_fix(&fixed, tx)),
    )
    .child(
        button(&icons::DELETE, "Delete")
            .on_press(move |s: &mut State, tx: &mut Tx| s.delete(&deleted, tx)),
    )
}

/// The bar at the bottom: how to talk, or what is happening now.
fn ground(s: &State, look: &Look, (w, h): (f32, f32)) -> El {
    let (left, width) = frame(w, h);
    let bar = row()
        .key("ground")
        .pin(
            Some(left),
            None,
            Some((w - left - width).max(24.0)),
            Some(20.0),
        )
        .h(56.0)
        .gap(6.0)
        .center_y();
    let line = |t: String| {
        text(t)
            .font(TextStyle::new(17.0, 400.0).features("'tnum' 1"))
            .color(look.ink)
            .nowrap()
    };
    if let Some(note) = &s.note {
        let bar = bar.child(line(note.text.clone()));
        return if note.deleted.is_some() {
            bar.child(el().w(8.0))
                .child(pill_button(look, "Undo", false).on_press(State::undo))
        } else {
            bar
        };
    }
    if let Page::Past(day) = &s.page {
        return if s.finding {
            bar
        } else {
            bar.child(line(day.long()))
        };
    }
    if s.scene.borrow().recording() {
        let at = s.seconds;
        return bar
            .justify_end()
            .child(line(format!("{}:{:02}", at / 60, at % 60)).mr(8.0))
            .child(
                icon_button(look.ink, look.ink(0.12), &icons::CLOSE, "Cancel", 42.0)
                    .on_press(|s: &mut State| s.engine.ask(crate::engine::Ask::Cancel)),
            )
            .child(
                pill_button(look, "Stop", true)
                    .fill(look.hot)
                    .on_press(|s: &mut State| s.engine.ask(crate::engine::Ask::Stop)),
            );
    }
    let talk = row()
        .key("talk")
        .label("Talk")
        .gap(6.0)
        .center_y()
        .child(keys(look, &s.shortcut()))
        .child(line("to talk".into()).ml(8.0));
    let talk = if s.engine.on() {
        talk.focusable(true)
            .on_press(|s: &mut State| s.engine.ask(crate::engine::Ask::Start))
    } else {
        talk
    };
    let bar = bar.child(talk).child(el().grow(1.0));
    if w < 820.0 || !s.engine.on() {
        return bar;
    }
    let file = row()
        .key("file")
        .label("Transcribe a file")
        .h(38.0)
        .px(18.0)
        .gap(8.0)
        .radius(19.0)
        .center()
        .fill(look.pop)
        .press_scale(0.96)
        .focusable(true)
        .child(icon(&icons::FILE, 20.0).color(look.ink))
        .child(text("Transcribe a file").font(LABEL).color(look.ink))
        .on_press(|s: &mut State, tx: &mut Tx| s.pick_file(tx));
    bar.child(file)
}
