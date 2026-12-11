//! The window around every page: the landscape, the title, the rail and the buttons on top.

use rune::{Cursor, Cx, El, Icon, ImageFilter, Side, Spring, SpringPair, TextStyle, Transition, Tx, col, el, icon, row, text, text_input};

use crate::history::{MONTHS, WEEKDAYS};
use crate::look::{LABEL, LEFT, Look, boxed, icon_button, pill_button};
use crate::scene::{Style, zoom};
use crate::{Page, Panel, State, days, home, icons, settings, spelling};

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    cx.press_cursor(Cursor::Pointer);
    let (w, h) = cx.window_size();
    let list = matches!(s.page, Page::Today | Page::Past(_));
    if !list {
        spelling::place(s, (w, h));
    }
    let heights = if list { home::place(s, (w, h)) } else { Vec::new() };
    let (look, over, plain) = {
        let mut scene = s.scene.borrow_mut();
        scene.paint();
        (Look::new(&scene.palette()), scene.cursor_in_list(), scene.plain())
    };
    let scene = s.scene.borrow();
    let (sky_w, sky_h) = scene.sky_size();
    let (land_w, land_h) = scene.land_size();

    cx.help_look(look.tip());
    let mut root = el().w_full().h_full().fill(look.near).clip_soft(0.0)
        .on_pointer_move_local(|s: &mut State, p, tx: &mut Tx| {
            let was = s.scene.borrow().cursor_in_list();
            s.scene.borrow_mut().point(p.x, p.y);
            tx.request_poll();
            if was == s.scene.borrow().cursor_in_list() {
                tx.live_only();
            }
        })
        .on_hover_change(|s: &mut State, inside, tx: &mut Tx| {
            if !inside {
                s.scene.borrow_mut().leave();
                tx.request_poll();
            }
        });
    if !plain {
        root = root.child(el().key("sky").pin(Some(0.0), Some(0.0), None, None).size(sky_w, sky_h).pixels(&scene.sky).image_filter(ImageFilter::Nearest));
    }
    root = root.child(
        el().key("title").pin(Some(if plain { LEFT } else { 86.0 }), Some(0.0), None, None).live_offset(&scene.title_at).live_scale(&scene.title_scale).origin(0.0, 0.0)
            .child(title(s, &look, (w, h), plain)),
    );
    if !plain {
        root = root.child(el().key("land").pin(Some(0.0), Some(0.0), None, None).size(land_w, land_h).pixels(&scene.land).image_filter(ImageFilter::Nearest));
    }
    let page = el().key(format!("page:{}", s.page.name())).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).transition(page_change());
    let page = match &s.page {
        Page::Today | Page::Past(_) => home::page(s, &look, (w, h), heights, over, page),
        Page::Days => page.child(days::page(s, &look, (w, h), scene.page_top((w, h)))),
        Page::Words => spelling::page(s, &look, (w, h), scene.page_top((w, h)), over, page),
        Page::Settings => page.child(settings::page(s, &look, (w, h), scene.page_top((w, h)))),
    };
    root = root.child(page).child(rail(s, &look)).child(top(s, &look)).child(feedback(&look));
    match s.panel {
        Some(Panel::Report) => root.child(report_panel(s, &look)),
        Some(Panel::Fix) => root.child(fix_panel(s, &look)),
        None => root,
    }
}

/// The old page leaves at once; the new one rises into place behind it.
fn page_change() -> Transition {
    let mut enter = Transition::opacity().combined(Transition::offset(0.0, 12.0));
    enter.insertion.opacity_window = (0.3, 1.0);
    Transition::asymmetric(enter, Transition::opacity()).springs(SpringPair::new(Spring::new(0.42, 0.0), Spring::new(0.15, 0.0)))
}

/// The old name sets behind the mountains and the new one rises.
fn title_change() -> Transition {
    let mut rise = Transition::opacity().combined(Transition::offset(0.0, 96.0));
    rise.insertion.opacity_window = (0.2, 0.9);
    let set = Transition::opacity().combined(Transition::offset(0.0, 84.0));
    Transition::asymmetric(rise, set).springs(SpringPair::new(Spring::new(0.62, 0.0), Spring::new(0.28, 0.0)))
}

fn title(s: &State, look: &Look, (w, h): (f32, f32), plain: bool) -> El {
    let (name, size) = match &s.page {
        Page::Today => (WEEKDAYS[s.now.weekday.min(6)], 140.0),
        Page::Past(day) => (WEEKDAYS[day.weekday], 140.0),
        Page::Days => (s.days.get(s.top_day).map_or("Days", |d| MONTHS[d.month]), 118.0),
        Page::Words => ("Words", 118.0),
        Page::Settings => ("Settings", 118.0),
    };
    let (size, weight, at) = if plain {
        (40.0, 600.0, 24.0)
    } else {
        let full = size * zoom(w, h);
        let style = TextStyle::new(full, 700.0).lh(full).tracking(-0.045 * full);
        let natural = rune::text::measure(name, &[], style, None).0;
        (full * (w * 0.56 / natural.max(1.0)).min(1.0), 700.0, full * 0.02)
    };
    let tracking = if plain { -0.02 } else { -0.045 };
    text(name).key(format!("title:{name}")).font(TextStyle::new(size, weight).lh(size * 1.2).tracking(tracking * size)).color(look.big).nowrap()
        .pin(Some(0.0), Some(at - size * 0.1), None, None)
        .transition(title_change())
}

fn rail(s: &State, look: &Look) -> El {
    const STEP: f32 = 44.0;
    let pages: [(&'static Icon, &'static str, Page); 4] = [
        (&icons::TODAY, "Today", Page::Today),
        (&icons::DAYS, "Days", Page::Days),
        (&icons::WORDS, "Words", Page::Words),
        (&icons::SETTINGS, "Settings", Page::Settings),
    ];
    let current = match s.page {
        Page::Today => 0,
        Page::Days | Page::Past(_) => 1,
        Page::Words => 2,
        Page::Settings => 3,
    };
    let slide = Spring::new(0.38, 0.15);
    let at = STEP * current as f32;
    // The marker carries its own copy of the icons, held still behind it, so each shows on both colours.
    let inked = pages.iter().fold(col().key("inked").pin(Some(0.0), Some(-at), None, None).gap(2.0).motion(slide), |c, (glyph, _, _)| {
        c.child(row().size(42.0, 42.0).center().child(icon(glyph, 21.0).color(look.near)))
    });
    let marker = el().key("marker").pin(Some(6.0), Some(6.0 + at), None, None).size(42.0, 42.0).radius(13.0).clip_rounded(13.0)
        .fill(look.ink).motion(slide).child(inked);
    let rail = col().key("rail").pin(Some(14.0), None, None, Some(20.0)).gap(2.0).padding(6.0).radius(19.0)
        .fill(look.near).border(1.0, look.ink(0.12));
    pages.into_iter().fold(rail, |rail, (glyph, name, page)| {
        rail.child(icon_button(look.ink, look.ink(0.12), glyph, name, 42.0).help_side(Side::Right).on_press(
            move |s: &mut State, tx: &mut Tx| s.go(page.clone(), tx),
        ))
    })
    .child(marker)
}

fn top(s: &State, look: &Look) -> El {
    let bar = row().key("top").pin(None, Some(12.0), Some(12.0), None).gap(2.0).center_y();
    let hover = look.top.alpha(0.14);
    let find = match (&s.page, s.finding) {
        (Page::Today | Page::Past(_), true) => row().h(42.0).pl(14.0).radius(13.0).fill(look.pop).center_y()
            .child(
                text_input(&s.query, LABEL.lh(22.0)).key("query").label("Search").single_line().w(220.0)
                    .color(look.ink).placeholder("Search", look.quiet())
                    .on_edit(|s: &mut State| &mut s.query)
                    .on_input_change(|s: &mut State, _| s.search())
                    .on_escape(|s: &mut State, _: &mut Tx| s.find(false)),
            )
            .child(icon_button(look.ink, look.ink(0.12), &icons::CLOSE, "Close search", 42.0).on_press(|s: &mut State| s.find(false))),
        (Page::Today | Page::Past(_), false) => icon_button(look.top, hover, &icons::FIND, "Search", 42.0).on_press(|s: &mut State, tx: &mut Tx| {
            s.find(true);
            tx.focus_when_shown("query", false);
        }),
        _ => el(),
    };
    bar.child(find).child(icon_button(look.top, hover, &icons::CLOSE, "Close", 42.0).on_press(|_: &mut State, tx: &mut Tx| tx.close_window()))
}

/// Width kept clear at the bottom right for the feedback button.
pub const FEEDBACK: f32 = 132.0;

fn feedback(look: &Look) -> El {
    pill_button(look, "Feedback", false).fill(look.pop).pin(None, None, Some(24.0), Some(29.0))
        .on_press(|s: &mut State, tx: &mut Tx| {
            s.panel = if s.panel == Some(Panel::Report) { None } else { Some(Panel::Report) };
            tx.focus_when_shown("report-text", false);
        })
}

fn panel(look: &Look, key: &'static str, name: &'static str) -> El {
    col().key(key).pin(None, None, Some(24.0), Some(88.0)).w(330.0).padding(18.0).gap(12.0).radius(18.0).fill(look.pop)
        .shadow(16.0, 50.0, rune::Color::BLACK.alpha(0.5))
        .transition(Transition::opacity().combined(Transition::offset(0.0, 8.0)))
        .on_escape(State::close_panel)
        .child(text(name).font(TextStyle::new(17.0, 600.0).lh(24.0)).color(look.ink))
}

fn report_panel(s: &State, look: &Look) -> El {
    let words = text_input(&s.report, LABEL.lh(22.0)).key("report-text").label("What should be better?").w_full().h_full()
        .color(look.ink).on_edit(|s: &mut State| &mut s.report);
    panel(look, "report-panel", "What should be better?")
        .child(el().h(92.0).w_full().padding(11.0).radius(12.0).fill(look.field()).clip_rounded(12.0).child(words))
        .child(row().justify_end().child(pill_button(look, "Post on GitHub", true).on_press(State::post_report)))
}

fn fix_panel(s: &State, look: &Look) -> El {
    let heard = crate::look::field(look, &s.fix_heard, "fix-heard", "Koett heard").on_edit(|s: &mut State| &mut s.fix_heard)
        .on_submit(|s: &mut State, tx: &mut Tx| s.fix(tx));
    let said = crate::look::field(look, &s.fix_said, "fix-said", "You said").on_edit(|s: &mut State| &mut s.fix_said)
        .on_submit(|s: &mut State, tx: &mut Tx| s.fix(tx));
    let save = if s.fix_sure { "Fix anyway" } else { "Fix" };
    let mut p = panel(look, "fix-panel", "Fix a word")
        .child(row().w_full().child(boxed(look, heard)))
        .child(row().w_full().child(boxed(look, said)));
    if let Some(problem) = &s.fix_problem {
        p = p.child(text(problem.clone()).font(LABEL).color(look.hot).wrap().w_full());
    }
    p.child(row().justify_end().child(pill_button(look, save, true).on_press(State::fix)))
}

/// The look saved under `key`, or the full one.
pub fn saved_style(all: &serde_json::Map<String, serde_json::Value>, key: &str) -> Style {
    let name = all.get(key).and_then(|v| v.as_str()).unwrap_or_default();
    [Style::Calm, Style::Plain].into_iter().find(|s| style_name(*s).eq_ignore_ascii_case(name)).unwrap_or(Style::Full)
}

pub fn style_name(style: Style) -> &'static str {
    match style {
        Style::Full => "Full",
        Style::Calm => "Calm",
        Style::Plain => "Plain",
    }
}
