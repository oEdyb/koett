//! The pieces every page is built from.

use rune::{
    Color, El, HelpLook, Icon, Spring, TextEdit, TextStyle, Tx, el, icon, row, text, text_input,
};

use crate::State;
use crate::palette::{Palette, Rgb};
use crate::scene::zoom;

/// Room always kept at the window's sides.
pub const EDGE: f32 = 48.0;
/// The widest the page column grows: it fills a big screen without making lines too long to read.
pub const COLUMN: f32 = 880.0;
pub const LABEL: TextStyle = TextStyle::new(15.0, 500.0).lh(20.0);

/// The sentences' type: 17.5 points, larger on a full screen.
pub fn body(k: f32) -> TextStyle {
    TextStyle::new(17.5 * k, 400.0).lh(24.5 * k)
}

/// Text on the rows of a page.
pub fn plain(k: f32) -> TextStyle {
    TextStyle::new(16.0 * k, 400.0).lh(22.0 * k)
}

pub fn type_scale(w: f32, h: f32) -> f32 {
    zoom(w, h).clamp(1.0, 1.25)
}

/// The one column every page and its title stand in, in the middle of the window: (left, width).
pub fn frame(w: f32, h: f32) -> (f32, f32) {
    let width = (w - 2.0 * EDGE)
        .min(COLUMN * type_scale(w, h))
        .max(0.0)
        .floor();
    (((w - width) / 2.0).floor(), width)
}

pub fn color(c: Rgb, a: f32) -> Color {
    let linear = |v: f32| {
        let v = v / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    Color {
        r: linear(c[0]),
        g: linear(c[1]),
        b: linear(c[2]),
        a,
    }
}

/// The colours of one frame, named by what they are for.
#[derive(Clone, Copy)]
pub struct Look {
    pub ink: Color,
    pub big: Color,
    pub top: Color,
    pub pop: Color,
    pub near: Color,
    pub hot: Color,
}

impl Look {
    pub fn new(p: &Palette) -> Self {
        Look {
            ink: color(p.ink.ink, 1.0),
            big: color(p.ink.big, 1.0),
            top: color(p.ink.top, 1.0),
            pop: color(p.ink.pop, 1.0),
            near: color(p.near(), 1.0),
            hot: color(p.ink.hot, 1.0),
        }
    }

    pub fn ink(&self, a: f32) -> Color {
        self.ink.alpha(a)
    }

    pub fn field(&self) -> Color {
        self.ink(0.11)
    }

    pub fn card(&self) -> Color {
        self.ink(0.07)
    }

    /// The little names that come up over icons.
    pub fn tip(&self) -> HelpLook {
        HelpLook::system(true)
            .fill(self.pop)
            .ink(self.ink)
            .ring(1.0, self.ink(0.14))
            .radius(9.0)
            .padding(10.0, 5.0)
            .font(TextStyle::new(13.0, 500.0).lh(18.0))
    }

    pub fn quiet(&self) -> Color {
        self.ink(0.7)
    }
}

pub fn icon_button(
    look: Color,
    hover: Color,
    glyph: &'static Icon,
    name: &'static str,
    size: f32,
) -> El {
    row()
        .key(name)
        .label(name)
        .help(name)
        .size(size, size)
        .radius(13.0)
        .center()
        .focusable(true)
        .hover_fill(hover)
        .press_scale(0.94)
        .child(icon(glyph, 21.0).color(look))
}

pub fn key_cap(look: &Look, name: &str) -> El {
    row()
        .h(34.0)
        .min_w(38.0)
        .px(11.0)
        .radius(10.0)
        .center()
        .fill(look.ink(0.08))
        .border(1.0, look.ink(0.2))
        .child(text(name.to_string()).font(LABEL).color(look.ink))
}

/// "Ctrl+Shift+Space" as keys.
pub fn keys(look: &Look, shortcut: &str) -> El {
    shortcut
        .split('+')
        .filter(|k| !k.is_empty())
        .fold(row().gap(6.0).center_y(), |r, k| r.child(key_cap(look, k)))
}

pub fn pill_button(look: &Look, name: &'static str, strong: bool) -> El {
    let (back, front) = if strong {
        (look.ink, look.near)
    } else {
        (look.ink(0.12), look.ink)
    };
    row()
        .key(name)
        .label(name)
        .h(38.0)
        .px(18.0)
        .gap(8.0)
        .radius(19.0)
        .center()
        .fill(back)
        .press_scale(0.96)
        .focusable(true)
        .child(text(name).font(LABEL).color(front).nowrap())
}

pub fn field(look: &Look, edit: &TextEdit, key: &'static str, name: &'static str) -> El {
    text_input(edit, LABEL.lh(22.0))
        .key(key)
        .label(name)
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(look.ink)
        .placeholder(name, look.quiet())
}

pub fn boxed(look: &Look, field: El) -> El {
    row()
        .h(42.0)
        .px(14.0)
        .radius(13.0)
        .fill(look.field())
        .center_y()
        .grow(1.0)
        .min_w(0.0)
        .child(field)
}

pub fn switch(
    look: &Look,
    name: &'static str,
    on: bool,
    flip: impl Fn(&mut State, bool, &mut Tx) + 'static,
) -> El {
    row()
        .key(name)
        .label(name)
        .role("switch")
        .checked(on)
        .size(46.0, 27.0)
        .radius(13.5)
        .focusable(true)
        .fill(if on { look.hot } else { look.ink(0.24) })
        .child(
            el().pin(Some(if on { 22.0 } else { 3.0 }), Some(3.0), None, None)
                .size(21.0, 21.0)
                .radius(10.5)
                .fill(Color::WHITE)
                .motion(Spring::new(0.2, 0.0)),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| flip(s, !on, tx))
}

/// A few choices side by side; `pick` gets the id of the one pressed.
pub fn choice(
    look: &Look,
    key: &'static str,
    now: &str,
    all: &[(&'static str, &'static str)],
    pick: impl Fn(&mut State, &'static str, &mut Tx) + Clone + 'static,
) -> El {
    all.iter().fold(
        row()
            .key(key)
            .padding(3.0)
            .gap(2.0)
            .radius(13.0)
            .fill(look.ink(0.08)),
        |r, &(id, name)| {
            let on = id == now;
            let pick = pick.clone();
            let option = row()
                .key(format!("{key}/{id}"))
                .label(name)
                .h(32.0)
                .px(13.0)
                .radius(10.0)
                .center()
                .focusable(true)
                .child(
                    text(name)
                        .font(LABEL)
                        .color(if on { look.near } else { look.ink })
                        .nowrap(),
                )
                .on_press(move |s: &mut State, tx: &mut Tx| pick(s, id, tx));
            r.child(if on {
                option.fill(look.ink)
            } else {
                option.hover_fill(look.ink(0.1))
            })
        },
    )
}

/// Room to scroll the last row clear of the Feedback button; Rune's scrolling leaves padding out.
pub fn below_list() -> El {
    el().h(86.0)
}
