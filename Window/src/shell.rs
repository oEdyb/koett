//! The window around every page: the landscape, the title, the page switcher and the buttons on top.

use rune::{
    Cursor, Cx, El, Icon, ImageFilter, Side, Spring, SpringPair, TextStyle, Transition, Tx, col,
    el, icon, row, text, text_input,
};

use crate::history::{MONTHS, WEEKDAYS};
use crate::look::{LABEL, Look, boxed, frame, icon_button, pill_button};
use crate::scene::{Style, zoom};
use crate::{Page, Panel, State, days, home, icons, settings, spelling};

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    cx.press_cursor(Cursor::Pointer);
    let (w, h) = cx.window_size();
    let list = matches!(s.page, Page::Today | Page::Past(_));
    if !list {
        spelling::place(s, (w, h));
    }
    let heights = if list {
        home::place(s, (w, h))
    } else {
        Vec::new()
    };
    let (look, plain) = {
        let mut scene = s.scene.borrow_mut();
        scene.keep_still(cx.system_reduced_motion());
        scene.paint();
        (Look::new(&scene.palette()), scene.plain())
    };
    let scene = s.scene.borrow();
    let (sky_w, sky_h) = scene.sky_size();
    let (land_w, land_h) = scene.land_size();

    cx.help_look(look.tip());
    let mut root = el()
        .w_full()
        .h_full()
        .fill(look.near)
        .clip_soft(0.0)
        .on_pointer_move_local(|s: &mut State, p, tx: &mut Tx| {
            s.scene.borrow_mut().point(p.x, p.y);
            tx.request_poll();
            tx.live_only();
        })
        .on_hover_change(|s: &mut State, inside, tx: &mut Tx| {
            if !inside {
                s.scene.borrow_mut().leave();
                tx.request_poll();
            }
        });
    if !plain {
        root = root.child(
            el().key("sky")
                .pin(Some(0.0), Some(0.0), None, None)
                .size(sky_w, sky_h)
                .pixels(&scene.sky)
                .image_filter(ImageFilter::Nearest),
        );
    }
    root = root.child(
        el().key("title")
            .pin(Some(frame(w, h).0), Some(0.0), None, None)
            .live_offset(&scene.title_at)
            .live_scale(&scene.title_scale)
            .origin(0.0, 0.0)
            .child(title(s, &look, (w, h), plain)),
    );
    if !plain {
        root = root.child(
            el().key("land")
                .pin(Some(0.0), Some(0.0), None, None)
                .size(land_w, land_h)
                .pixels(&scene.land)
                .image_filter(ImageFilter::Nearest),
        );
    }
    let page = el()
        .key(format!("page:{}", s.page.name()))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .transition(page_change());
    let page = match &s.page {
        Page::Today | Page::Past(_) => home::page(s, &look, (w, h), heights, page),
        Page::Days => page.child(days::page(s, &look, (w, h), scene.page_top((w, h)))),
        Page::Words => spelling::page(s, &look, (w, h), scene.page_top((w, h)), page),
        Page::Settings => page.child(settings::page(s, &look, (w, h), scene.page_top((w, h)))),
    };
    root = root
        .child(page)
        .child(switcher(s, &look, (w, h)))
        .child(top(s, &look));
    match s.panel {
        Some(Panel::Report) => root.child(report_panel(s, &look)),
        Some(Panel::Fix) => root.child(fix_panel(s, &look)),
        Some(Panel::Retry) => root.child(retry_panel(s, &look)),
        None => root,
    }
}

/// The old page leaves at once; the new one rises into place behind it.
fn page_change() -> Transition {
    let mut enter = Transition::opacity().combined(Transition::offset(0.0, 12.0));
    enter.insertion.opacity_window = (0.3, 1.0);
    Transition::asymmetric(enter, Transition::opacity()).springs(SpringPair::new(
        Spring::new(0.42, 0.0),
        Spring::new(0.15, 0.0),
    ))
}

/// The old name sets behind the mountains and the new one rises.
fn title_change() -> Transition {
    let mut rise = Transition::opacity().combined(Transition::offset(0.0, 96.0));
    rise.insertion.opacity_window = (0.2, 0.9);
    let set = Transition::opacity().combined(Transition::offset(0.0, 84.0));
    Transition::asymmetric(rise, set).springs(SpringPair::new(
        Spring::new(0.62, 0.0),
        Spring::new(0.28, 0.0),
    ))
}

fn title(s: &State, look: &Look, (w, h): (f32, f32), plain: bool) -> El {
    // A search spans every day, so the day's name would mislead; it sets while the search is open and rises when it closes.
    if s.finding && matches!(s.page, Page::Today | Page::Past(_)) {
        return el();
    }
    let (name, size) = match &s.page {
        Page::Today => (WEEKDAYS[s.now.weekday.min(6)], 140.0),
        Page::Past(day) => (WEEKDAYS[day.weekday], 140.0),
        Page::Days => (
            s.days.get(s.top_day).map_or("Days", |d| MONTHS[d.month]),
            118.0,
        ),
        Page::Words => ("Words", 118.0),
        Page::Settings => ("Settings", 118.0),
    };
    // The name keeps clear of the page switcher beside it.
    let room = (nav(s, (w, h)).left - 28.0 - frame(w, h).0)
        .min(w * 0.6)
        .max(120.0);
    let (size, weight, at) = if plain {
        (40.0, 600.0, 24.0)
    } else {
        let full = size * zoom(w, h);
        let style = TextStyle::new(full, 700.0).lh(full).tracking(-0.045 * full);
        let natural = rune::text::measure(name, &[], style, None).0;
        (
            full * (room / natural.max(1.0)).min(1.0),
            700.0,
            full * 0.02,
        )
    };
    let tracking = if plain { -0.02 } else { -0.045 };
    text(name)
        .key(format!("title:{name}"))
        .font(
            TextStyle::new(size, weight)
                .lh(size * 1.2)
                .tracking(tracking * size),
        )
        .color(look.big)
        .nowrap()
        .pin(Some(0.0), Some(at - size * 0.1), None, None)
        .transition(title_change())
}

const PAGES: [(&Icon, &str); 4] = [
    (&icons::TODAY, "Today"),
    (&icons::DAYS, "Days"),
    (&icons::WORDS, "Words"),
    (&icons::SETTINGS, "Settings"),
];
/// Distance of the top bar from the window's edge.
const BAR: f32 = 12.0;
const ITEM_H: f32 = 36.0;
const NAV_PAD: f32 = 4.0;
const NAV_GAP: f32 = 2.0;
/// Narrower than this, the switcher shows icons instead of names.
const NAMED: f32 = 820.0;

/// Where the page switcher stands and how wide each of its pages is.
struct Nav {
    left: f32,
    widths: [f32; 4],
    named: bool,
}

impl Nav {
    fn at(&self, i: usize) -> f32 {
        self.widths[..i].iter().map(|w| w + NAV_GAP).sum()
    }

    fn width(&self) -> f32 {
        self.at(3) + self.widths[3] + 2.0 * NAV_PAD
    }
}

/// The switcher ends where the column ends, short of the buttons in the corner.
fn nav(s: &State, (w, h): (f32, f32)) -> Nav {
    let named = w >= NAMED;
    let widths = PAGES.map(|(_, name)| {
        if named {
            (rune::text::measure(name, &[], LABEL, None).0 + 30.0).ceil()
        } else {
            ITEM_H + 4.0
        }
    });
    // Room for Search, Feedback and Close on every page, so the switcher stays put; an open search takes more.
    let corner = if s.finding {
        14.0 + 220.0 + 42.0 + 2.0
    } else {
        42.0 + 2.0
    } + 2.0 * (42.0 + 2.0);
    let (left, width) = frame(w, h);
    let end = (left + width).min(w - BAR - corner - 10.0);
    let mut nav = Nav {
        left: 0.0,
        widths,
        named,
    };
    nav.left = (end - nav.width()).max(BAR);
    nav
}

fn current(page: &Page) -> usize {
    match page {
        Page::Today => 0,
        Page::Days | Page::Past(_) => 1,
        Page::Words => 2,
        Page::Settings => 3,
    }
}

fn target(i: usize) -> Page {
    [Page::Today, Page::Days, Page::Words, Page::Settings][i].clone()
}

/// The pages by name, at the top; a dark mark slides to the one open.
fn switcher(s: &State, look: &Look, size: (f32, f32)) -> El {
    let nav = nav(s, size);
    let now = current(&s.page);
    let slide = Spring::new(0.38, 0.15);
    let face = |i: usize, ink: rune::Color| {
        let (glyph, name) = PAGES[i];
        let face = row().w(nav.widths[i]).h(ITEM_H).center();
        if nav.named {
            face.child(text(name).font(LABEL).color(ink).nowrap())
        } else {
            face.child(icon(glyph, 20.0).color(ink))
        }
    };
    let at = nav.at(now);
    // The mark carries its own copy of the names, held still behind it, so each reads on both colours.
    let inked = (0..4).fold(
        row()
            .key("inked")
            .pin(Some(-at), Some(0.0), None, None)
            .gap(NAV_GAP)
            .motion(slide),
        |r, i| r.child(face(i, look.near)),
    );
    let mark = el()
        .key("mark")
        .pin(Some(NAV_PAD + at), Some(NAV_PAD), None, None)
        .size(nav.widths[now], ITEM_H)
        .radius(ITEM_H / 2.0)
        .clip_rounded(ITEM_H / 2.0)
        .fill(look.ink)
        .motion(slide)
        .child(inked);
    let bar = row()
        .key("nav")
        .label("Pages")
        .pin(Some(nav.left), Some(BAR - 1.0), None, None)
        .gap(NAV_GAP)
        .padding(NAV_PAD)
        .radius(ITEM_H / 2.0 + NAV_PAD)
        .fill(look.near)
        .border(1.0, look.ink(0.12));
    (0..4)
        .fold(bar, |bar, i| {
            let (_, name) = PAGES[i];
            let mut item = face(i, look.ink)
                .key(format!("nav:{name}"))
                .label(name)
                .role("tab")
                .checked(i == now)
                .radius(ITEM_H / 2.0)
                .focusable(true)
                .hover_fill(look.ink(0.1))
                .press_scale(0.96)
                .on_press(move |s: &mut State, tx: &mut Tx| s.go(target(i), tx));
            if !nav.named {
                item = item.help(name).help_side(Side::Bottom);
            }
            bar.child(item)
        })
        .child(mark)
}

fn top(s: &State, look: &Look) -> El {
    let bar = row()
        .key("top")
        .pin(None, Some(BAR), Some(BAR), None)
        .gap(2.0)
        .center_y();
    let hover = look.top.alpha(0.14);
    let find = match (&s.page, s.finding) {
        (Page::Today | Page::Past(_), true) => row()
            .h(42.0)
            .pl(14.0)
            .radius(13.0)
            .fill(look.pop)
            .center_y()
            .child(
                text_input(&s.query, LABEL.lh(22.0))
                    .key("query")
                    .label("Search")
                    .single_line()
                    .w(220.0)
                    .color(look.ink)
                    .placeholder("Search", look.quiet())
                    .on_edit(|s: &mut State| &mut s.query)
                    .on_input_change(|s: &mut State, _| s.search())
                    .on_escape(|s: &mut State, _: &mut Tx| s.find(false)),
            )
            .child(
                icon_button(
                    look.ink,
                    look.ink(0.12),
                    &icons::CLOSE,
                    "Close search",
                    42.0,
                )
                .on_press(|s: &mut State| s.find(false)),
            ),
        (Page::Today | Page::Past(_), false) => {
            icon_button(look.top, hover, &icons::FIND, "Search", 42.0).on_press(
                |s: &mut State, tx: &mut Tx| {
                    s.find(true);
                    tx.focus_when_shown("query", false);
                },
            )
        }
        _ => el(),
    };
    // Feedback rides with the corner buttons, so it never covers a page's own buttons as they scroll by.
    let feedback = icon_button(look.top, hover, &icons::FEEDBACK, "Feedback", 42.0).on_press(
        |s: &mut State, tx: &mut Tx| {
            s.panel = if s.panel == Some(Panel::Report) {
                None
            } else {
                Some(Panel::Report)
            };
            tx.focus_when_shown("report-text", false);
        },
    );
    bar.child(find).child(feedback).child(
        icon_button(look.top, hover, &icons::CLOSE, "Close", 42.0)
            .on_press(|_: &mut State, tx: &mut Tx| tx.close_window()),
    )
}

fn panel(look: &Look, key: &'static str, name: &'static str) -> El {
    col()
        .key(key)
        .pin(None, None, Some(24.0), Some(88.0))
        .w(330.0)
        .padding(18.0)
        .gap(12.0)
        .radius(18.0)
        .fill(look.pop)
        .shadow(16.0, 50.0, rune::Color::BLACK.alpha(0.5))
        .transition(Transition::opacity().combined(Transition::offset(0.0, 8.0)))
        .on_escape(State::close_panel)
        .child(
            text(name)
                .font(TextStyle::new(17.0, 600.0).lh(24.0))
                .color(look.ink),
        )
}

fn report_panel(s: &State, look: &Look) -> El {
    let words = text_input(&s.report, LABEL.lh(22.0))
        .key("report-text")
        .label("What should be better?")
        .w_full()
        .h_full()
        .color(look.ink)
        .on_edit(|s: &mut State| &mut s.report);
    panel(look, "report-panel", "What should be better?")
        .pin(None, Some(BAR + 42.0 + 10.0), Some(BAR), None)
        .child(
            el().h(92.0)
                .w_full()
                .padding(11.0)
                .radius(12.0)
                .fill(look.field())
                .clip_rounded(12.0)
                .child(words),
        )
        .child(
            row()
                .justify_end()
                .child(pill_button(look, "Post on GitHub", true).on_press(State::post_report)),
        )
}

fn fix_panel(s: &State, look: &Look) -> El {
    let heard = crate::look::field(look, &s.fix_heard, "fix-heard", "Koett heard")
        .on_edit(|s: &mut State| &mut s.fix_heard)
        .on_submit(|s: &mut State, tx: &mut Tx| s.fix(tx));
    let said = crate::look::field(look, &s.fix_said, "fix-said", "You said")
        .on_edit(|s: &mut State| &mut s.fix_said)
        .on_submit(|s: &mut State, tx: &mut Tx| s.fix(tx));
    let save = if s.fix_sure { "Fix anyway" } else { "Fix" };
    let mut p = panel(look, "fix-panel", "Fix a word")
        .child(row().w_full().child(boxed(look, heard)))
        .child(row().w_full().child(boxed(look, said)));
    if let Some(problem) = &s.fix_problem {
        p = p.child(
            text(problem.clone())
                .font(LABEL)
                .color(look.hot)
                .wrap()
                .w_full(),
        );
    }
    p.child(
        row()
            .justify_end()
            .child(pill_button(look, save, true).on_press(State::fix)),
    )
}

fn retry_panel(s: &State, look: &Look) -> El {
    let small = TextStyle::new(13.0, 400.0).lh(18.0);
    let strong_small = TextStyle::new(13.0, 600.0).lh(18.0);
    let mut p = panel(look, "retry-panel", "Retry").w(390.0);

    if s.retry.loading {
        return p.child(text("Loading versions…").font(LABEL).color(look.quiet()));
    }

    if s.retry.busy {
        p = p.child(text("Retranscribing…").font(LABEL).color(look.quiet()));
    }

    if s.retry.has_audio {
        let installed: Vec<_> = s.retry.models.iter().filter(|m| m.installed).collect();
        if !installed.is_empty() {
            let mut list = col().w_full().gap(6.0);
            for chunk in installed.chunks(2) {
                let mut line = row().w_full().gap(6.0);
                for model in chunk {
                    let is_current = model.id == s.retry.current_model
                        || (!model.model_name.is_empty()
                            && model.model_name == s.retry.current_model);
                    let short = model
                        .label
                        .split(" · ")
                        .next()
                        .unwrap_or(&model.label)
                        .to_string();
                    let model_id = model.id.clone();
                    let (back, front) = if is_current {
                        (look.ink, look.near)
                    } else {
                        (look.ink(0.12), look.ink)
                    };
                    let btn = row()
                        .key(format!("retry-model:{}", model.id))
                        .label(short.clone())
                        .grow(1.0)
                        .min_w(0.0)
                        .h(34.0)
                        .px(12.0)
                        .radius(12.0)
                        .center()
                        .fill(back)
                        .press_scale(0.96)
                        .focusable(true)
                        .child(text(short).font(small).color(front).max_lines(1))
                        .on_press(move |s: &mut State, _: &mut Tx| {
                            s.retranscribe(Some(model_id.clone()), false);
                        });
                    line = line.child(btn);
                }
                list = list.child(line);
            }
            p = p.child(list);
        }
    }

    let reformat = pill_button(look, "Re-apply words", false)
        .on_press(|s: &mut State, _: &mut Tx| s.retranscribe(None, true));
    let close = pill_button(look, "Done", false).on_press(State::close_panel);
    p = p.child(
        row()
            .w_full()
            .gap(8.0)
            .child(reformat)
            .child(el().grow(1.0))
            .child(close),
    );

    if let Some(problem) = &s.retry.problem {
        p = p.child(
            text(problem.clone())
                .font(LABEL)
                .color(look.hot)
                .wrap()
                .w_full(),
        );
    }

    if s.retry.versions.len() >= 2 {
        let previous = s
            .retry
            .versions
            .iter()
            .find(|v| v.model != s.retry.current_model || v.text != s.retry.current_text)
            .unwrap_or(&s.retry.versions[1]);
        let diff = crate::word_diff(&previous.text, &s.retry.current_text);
        p = p.child(
            el().w_full()
                .padding(10.0)
                .radius(10.0)
                .fill(look.field())
                .child(
                    text(diff)
                        .font(small)
                        .color(look.ink)
                        .wrap()
                        .w_full()
                        .max_lines(2),
                ),
        );
    }

    if !s.retry.versions.is_empty() {
        let mut versions = col().w_full().gap(6.0);
        for version in s.retry.versions.iter().take(6) {
            let is_current =
                version.model == s.retry.current_model && version.text == s.retry.current_text;
            let model_name = s
                .retry
                .models
                .iter()
                .find(|m| m.id == version.model || m.model_name == version.model)
                .and_then(|m| m.label.split(" · ").next())
                .unwrap_or(&version.model);
            let meta = if is_current {
                if version.asr_ms > 0 {
                    format!("{model_name} · {} ms · current", version.asr_ms)
                } else {
                    format!("{model_name} · current")
                }
            } else if version.asr_ms > 0 {
                format!("{model_name} · {} ms", version.asr_ms)
            } else {
                model_name.to_string()
            };
            let preview: String = version.text.chars().take(120).collect();
            let id = s.retry.id.clone();
            let vid = version.id;
            let mut item = col()
                .key(format!("retry-version:{vid}"))
                .w_full()
                .padding(10.0)
                .gap(2.0)
                .radius(12.0)
                .fill(if is_current {
                    look.ink(0.14)
                } else {
                    look.field()
                })
                .child(
                    text(meta)
                        .font(if is_current { strong_small } else { small })
                        .color(if is_current { look.ink } else { look.quiet() })
                        .max_lines(1),
                )
                .child(
                    text(preview)
                        .font(small)
                        .color(look.ink)
                        .w_full()
                        .max_lines(1),
                );
            if !is_current {
                item = item
                    .focusable(true)
                    .hover_fill(look.ink(0.12))
                    .press_scale(0.98)
                    .on_press(move |s: &mut State, _: &mut Tx| s.restore_version(&id, Some(vid)));
            }
            versions = versions.child(item);
        }
        p = p.child(versions);
    }

    p
}

/// The look saved under `key`, or the full one.
pub fn saved_style(all: &serde_json::Map<String, serde_json::Value>, key: &str) -> Style {
    let name = all.get(key).and_then(|v| v.as_str()).unwrap_or_default();
    [Style::Calm, Style::Plain]
        .into_iter()
        .find(|s| style_name(*s).eq_ignore_ascii_case(name))
        .unwrap_or(Style::Full)
}

pub fn style_name(style: Style) -> &'static str {
    match style {
        Style::Full => "Full",
        Style::Calm => "Calm",
        Style::Plain => "Plain",
    }
}
