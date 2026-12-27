//! The Words page: what Koett should always spell his way.

use rune::{Cursor, El, ScrollSpec, Tx, col, el, row, text};

use crate::look::{
    Look, below_list, boxed, field, frame, icon_button, pill_button, plain, type_scale,
};
use crate::scene::ACTIONS_H;
use crate::{State, icons};

const ROW_H: f32 = 46.0;
const FORM_H: f32 = 42.0;
const PAD: f32 = 14.0;
/// Room inside the surface around its rows.
const INSET: f32 = 8.0;
const GAP: f32 = 8.0;

/// The width of the word column and of the column at the end, for a surface `width` wide.
fn columns(width: f32, k: f32) -> (f32, f32) {
    let end = 84.0;
    let room = width - 2.0 * INSET - 2.0 * GAP - end;
    (
        (room * 0.36)
            .clamp(150.0 * k, 280.0 * k)
            .min(room * 0.5)
            .floor(),
        end,
    )
}

/// Sizes the picture behind a page that is not a list of sentences.
pub fn place(s: &State, size: (f32, f32)) {
    s.scene.borrow_mut().place_page(size);
}

pub fn page(s: &State, look: &Look, (w, h): (f32, f32), top: f32, page: El) -> El {
    let k = type_scale(w, h);
    let (left, width) = frame(w, h);
    let term = field(look, &s.word_term, "word-term", "Word")
        .on_edit(|s: &mut State| &mut s.word_term)
        .on_submit(State::save_word);
    let heard = field(look, &s.word_heard, "word-heard", "Koett hears")
        .on_edit(|s: &mut State| &mut s.word_heard)
        .on_submit(State::save_word);
    let save = if s.editing.is_some() { "Save" } else { "Add" };
    // A word and what Koett hears stand close, the fields right over their columns, all on one surface as in Settings.
    let (term_w, end_w) = columns(width, k);
    let form = row()
        .w_full()
        .h(FORM_H + 2.0 * INSET)
        .px(INSET)
        .gap(GAP)
        .center_y()
        .on_escape(|s: &mut State, _: &mut Tx| s.stop_editing())
        .child(row().w(term_w).child(boxed(look, term)))
        .child(boxed(look, heard))
        .child(
            pill_button(look, save, true)
                .w(end_w)
                .h(FORM_H)
                .radius(FORM_H / 2.0)
                .on_press(State::save_word),
        );
    let mut surface = col()
        .key("words")
        .w(width)
        .radius(18.0)
        .clip_rounded(18.0)
        .fill(look.card())
        .child(form);
    for word in &s.words {
        let (picked, gone) = (word.clone(), word.term.clone());
        let editing = s.editing.as_deref() == Some(word.term.as_str());
        let remove = icon_button(look.ink, look.ink(0.12), &icons::CLOSE, "Remove", ACTIONS_H)
            .group_opacity(0.0, 1.0)
            .on_press(move |s: &mut State| s.remove_word(&gone));
        let heard = if word.heard.is_empty() {
            text("–").font(plain(k)).color(look.ink(0.3))
        } else {
            text(word.heard.clone())
                .font(plain(k))
                .color(look.quiet())
                .truncate()
        };
        surface = surface
            .child(el().h(1.0).mx(INSET + 14.0).fill(look.ink(0.08)))
            .child(
                row()
                    .key(format!("word:{}", word.term))
                    .label(if word.heard.is_empty() {
                        word.term.clone()
                    } else {
                        format!("{}, heard as {}", word.term, word.heard)
                    })
                    .w_full()
                    .h(ROW_H * k)
                    .px(INSET)
                    .gap(GAP)
                    .center_y()
                    .cursor(Cursor::Pointer)
                    .focusable(true)
                    .hover_group()
                    .fill(if editing {
                        look.ink(0.08)
                    } else {
                        rune::Color::TRANSPARENT
                    })
                    .hover_fill(look.ink(0.05))
                    .child(
                        text(word.term.clone())
                            .font(rune::TextStyle {
                                weight: 600.0,
                                ..plain(k)
                            })
                            .color(look.ink)
                            .w(term_w)
                            .pl(14.0)
                            .truncate(),
                    )
                    .child(row().grow(1.0).min_w(0.0).pl(14.0).child(heard))
                    .child(row().w(end_w).justify_end().child(remove))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.edit_word(&picked, tx)),
            );
    }
    let list = col().w_full().pl(left).pt(PAD).child(surface);
    let follow = s.scene.clone();
    let list = list
        .child(below_list())
        .pin(Some(0.0), Some(top), Some(0.0), Some(0.0))
        .scroll(ScrollSpec::default())
        .mask_fade_y(PAD / (h - top), 0.0)
        .on_scroll_offset(move |at| follow.borrow_mut().scrolled(at.offset[1], at.max[1]));
    page.child(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_and_what_koett_hears_stand_close_and_fit() {
        for (width, k) in [(544.0, 1.0), (880.0, 1.0), (1100.0, 1.25)] {
            let (term, end) = columns(width, k);
            let heard = width - 2.0 * INSET - 2.0 * GAP - term - end;
            assert!(
                term >= 100.0 && heard >= term * 0.9,
                "{width}: {term} {heard}"
            );
            assert!(
                term <= 280.0 * k,
                "{width}: the word column stays short so pairs read across"
            );
        }
    }
}
