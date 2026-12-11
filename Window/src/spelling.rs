//! The Words page: what Koett should always spell his way.

use rune::{Cursor, El, ScrollSpec, Transition, Tx, col, el, row, text};

use crate::look::{COLUMN, LEFT, Look, RIGHT, below_list, boxed, field, icon_button, pill_button, plain, type_scale};
use crate::scene::ACTIONS_H;
use crate::{Page, State, icons};

const ROW_H: f32 = 46.0;
const FORM_H: f32 = 42.0;
const PAD: f32 = 14.0;

fn column(w: f32, k: f32) -> f32 {
    (w - LEFT - RIGHT - 60.0).min(COLUMN * k)
}

/// Tells the picture where the words stand, so the button at the cursor knows which one it is on.
pub fn place(s: &State, (w, h): (f32, f32)) {
    let k = type_scale(w, h);
    let mut scene = s.scene.borrow_mut();
    let top = scene.page_top((w, h)) + PAD + FORM_H + PAD;
    let words: &[_] = if s.page == Page::Words { &s.words } else { &[] };
    let row_h = ROW_H * k;
    scene.place_page((w, h), words.iter().enumerate().map(|(i, word)| (word.term.clone(), top + i as f32 * row_h, row_h)));
}

pub fn page(s: &State, look: &Look, (w, h): (f32, f32), top: f32, over: bool, page: El) -> El {
    let k = type_scale(w, h);
    let width = column(w, k);
    let term = field(look, &s.word_term, "word-term", "Word").on_edit(|s: &mut State| &mut s.word_term).on_submit(State::save_word);
    let heard = field(look, &s.word_heard, "word-heard", "Koett hears").on_edit(|s: &mut State| &mut s.word_heard).on_submit(State::save_word);
    let save = if s.editing.is_some() { "Save" } else { "Add" };
    let form = row().w(width).h(FORM_H).gap(8.0).center_y()
        .on_escape(|s: &mut State, _: &mut Tx| s.stop_editing())
        .child(boxed(look, term))
        .child(boxed(look, heard))
        .child(pill_button(look, save, true).h(FORM_H).radius(FORM_H / 2.0).on_press(State::save_word));
    let mut list = col().key("words").w_full().pl(LEFT).pt(PAD).child(form).child(el().h(PAD));
    for word in &s.words {
        let picked = word.clone();
        let half = (width - 8.0 - 72.0) / 2.0;
        list = list.child(
            row().key(format!("word:{}", word.term)).w(width).h(ROW_H * k).center_y().gap(8.0).cursor(Cursor::Pointer)
                .child(text(word.term.clone()).font(rune::TextStyle { weight: 600.0, ..plain(k) }).color(look.ink).w(half).pl(14.0).truncate())
                .child(text(word.heard.clone()).font(plain(k)).color(look.quiet()).w(half).pl(14.0).truncate())
                .on_press(move |s: &mut State, tx: &mut Tx| s.edit_word(&picked, tx)),
        );
    }
    let follow = s.scene.clone();
    let list = list
        .child(below_list())
        .pin(Some(0.0), Some(top), Some(0.0), Some(0.0))
        .scroll(ScrollSpec::default())
        .mask_fade_y(PAD / (h - top), 0.0)
        .on_scroll_offset(move |at| follow.borrow_mut().scrolled(at.offset[1], at.max[1]));
    let page = page.child(list);
    if !over {
        return page;
    }
    let remove = icon_button(look.ink, look.ink(0.12), &icons::CLOSE, "Remove", ACTIONS_H).on_press(State::remove_word);
    page.child(
        row().key("remove").radius(13.0).fill(look.pop).transition(Transition::opacity()).child(remove)
            .pin(Some(LEFT + width + 12.0), Some(0.0), None, None).live_offset(&s.scene.borrow().actions_at),
    )
}
