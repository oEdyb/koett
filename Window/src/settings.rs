//! The Settings page. Every change is saved the moment it is made.

use rune::{Color, El, ImageFilter, Pixels, ScrollSpec, Tx, col, el, icon, row, text};
use serde_json::Value;

use crate::days::postcard;
use crate::look::{
    LABEL, Look, below_list, choice, frame, keys, pill_button, plain, switch, type_scale,
};
use crate::paint::Grid;
use crate::palette::pixel;
use crate::pill::Wave;
use crate::scene::Style;
use crate::shell::style_name;
use crate::{Setup, State, engine::Ask, icons};

const PAD: f32 = 14.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Look,
    Dictation,
    Model,
    Shortcuts,
    Drawing,
    General,
}

impl Tab {
    const ALL: [(Tab, &'static str); 6] = [
        (Tab::Look, "Look"),
        (Tab::Dictation, "Dictation"),
        (Tab::Model, "Model"),
        (Tab::Shortcuts, "Shortcuts"),
        (Tab::Drawing, "Drawing"),
        (Tab::General, "General"),
    ];
}

/// Everything one drawn control needs.
struct Draw<'a> {
    s: &'a State,
    look: &'a Look,
    k: f32,
    width: f32,
}

pub fn page(s: &State, look: &Look, (w, h): (f32, f32), top: f32) -> El {
    let k = type_scale(w, h);
    let (left, width) = frame(w, h);
    let d = Draw { s, look, k, width };
    let tabs = Tab::ALL
        .iter()
        .filter(|(t, _)| *t != Tab::Model || s.engine.on())
        .fold(row().key("tabs").gap(4.0).ml(-12.0), |r, &(tab, name)| {
            let on = tab == s.tab;
            let b = row()
                .key(name)
                .label(name)
                .role("tab")
                .h(34.0)
                .px(13.0)
                .radius(17.0)
                .center()
                .focusable(true)
                .child(
                    text(name)
                        .font(LABEL)
                        .color(if on { look.ink } else { look.quiet() })
                        .nowrap(),
                )
                .on_press(move |s: &mut State| s.tab = tab);
            r.child(if on {
                b.fill(look.ink(0.14))
            } else {
                b.hover_fill(look.ink(0.07))
            })
        });
    let body = match s.tab {
        Tab::Look => d.look(),
        Tab::Dictation => d.dictation(),
        Tab::Model => d.model(),
        Tab::Shortcuts => d.shortcuts(),
        Tab::Drawing => d.drawing(),
        Tab::General => d.general(),
    };
    let big = rune::TextStyle {
        size: 28.0 * k,
        weight: 600.0,
        ..plain(k)
    };
    let head = match s.setup {
        Setup::Needed => Some(text("Pick a speech model").font(big).color(look.ink)),
        Setup::Ready => Some(
            text(format!("Ready. Press {} to talk.", s.shortcut()))
                .font(big)
                .color(look.ink),
        ),
        _ => None,
    };
    col()
        .key(format!("settings:{:?}", s.tab))
        .w_full()
        .pl(left)
        .pt(PAD)
        .gap(14.0)
        .children(head)
        .child(tabs)
        .child(body)
        .child(below_list())
        .pin(Some(0.0), Some(top), Some(0.0), Some(0.0))
        .scroll(ScrollSpec::default())
        .mask_fade_y(PAD / (h - top).max(PAD), 0.0)
}

impl Draw<'_> {
    fn get(&self, key: &str) -> &Value {
        self.s.settings.get(key).unwrap_or(&Value::Null)
    }

    fn card(&self, rows: Vec<El>) -> El {
        rows.into_iter().fold(
            col()
                .w(self.width)
                .radius(18.0)
                .clip_rounded(18.0)
                .fill(self.look.card()),
            El::child,
        )
    }

    fn row(&self, name: &str, control: El) -> El {
        row()
            .w_full()
            .min_h(56.0)
            .px(18.0)
            .py(8.0)
            .gap(16.0)
            .center_y()
            .justify_between()
            .child(
                text(name.to_string())
                    .font(plain(self.k))
                    .color(self.look.ink),
            )
            .child(control)
    }

    /// A switch on a setting that counts as `unset` until saved.
    fn switch(&self, name: &'static str, key: &'static str, unset: bool) -> El {
        let on = self.get(key).as_bool().unwrap_or(unset);
        self.row(
            name,
            switch(self.look, name, on, move |s, on, _| s.set(key, on.into())),
        )
    }

    fn choice(
        &self,
        name: &str,
        key: &'static str,
        unset: &str,
        all: &[(&'static str, &'static str)],
    ) -> El {
        let now = match self.get(key) {
            Value::String(v) => v.clone(),
            Value::Number(v) => v.to_string(),
            _ => unset.to_string(),
        };
        let number = self.get(key).is_number() || unset.parse::<i64>().is_ok();
        self.row(
            name,
            choice(self.look, key, &now, all, move |s, id, _| {
                let value = if number {
                    id.parse::<i64>().map_or(Value::Null, Value::from)
                } else {
                    id.into()
                };
                s.set(key, value);
            }),
        )
    }

    fn look(&self) -> El {
        let light = switch(
            self.look,
            "Light in the daytime",
            self.s.prefs.light_days,
            |s, on, tx| s.set_look(s.prefs.style, on, tx),
        );
        let styles =
            [Style::Full, Style::Calm, Style::Plain].map(|style| (style, style_name(style)));
        let window = self.looks(
            "Window",
            self.s.prefs.style,
            &styles,
            0.0,
            |style, w| {
                el().size(w, 112.0 * self.k)
                    .pixels(&self.preview(style, w))
                    .image_filter(ImageFilter::Nearest)
            },
            |s, style, tx| s.set_look(style, s.prefs.light_days, tx),
        );
        let pill = self.looks(
            "Pill",
            self.s.prefs.pill,
            &styles,
            150.0,
            |style, w| self.pill_preview(style, self.s.prefs.wave, w),
            |s, style, _| s.set_pill(style),
        );
        // Only the full landscape draws the sound in more than one way.
        let waves = (self.s.prefs.pill == Style::Full).then(|| {
            let all = Wave::ALL.map(|wave| (wave, wave.name()));
            self.looks(
                "Waveform",
                self.s.prefs.wave,
                &all,
                150.0,
                |wave, w| self.pill_preview(Style::Full, wave, w),
                |s, wave, _| s.set_wave(wave),
            )
        });
        col()
            .gap(14.0)
            .child(window)
            .child(self.card(vec![self.row("Light in the daytime", light)]))
            .child(pill.mt(10.0))
            .children(waves)
    }

    /// A few looks of one thing, as pictures at least this wide to choose from.
    fn looks<T: Copy + PartialEq + 'static>(
        &self,
        what: &'static str,
        now: T,
        all: &[(T, &'static str)],
        least: f32,
        picture: impl Fn(T, f32) -> El,
        pick: impl Fn(&mut State, T, &mut Tx) + Copy + 'static,
    ) -> El {
        let gap = 12.0;
        let third = (self.width - 2.0 * gap) / 3.0;
        let stacked = third < least;
        let w = if stacked { self.width } else { third };
        let cards = all.iter().fold(
            if stacked { col() } else { row() }.gap(gap),
            |r, &(style, name)| {
                let on = now == style;
                r.child(
                    if stacked { row().center_y() } else { col() }
                        .key(format!("{what}:{name}"))
                        .label(format!("{what} {name}"))
                        .w(w)
                        .radius(16.0)
                        .clip_rounded(16.0)
                        .fill(self.look.card())
                        .focusable(true)
                        .press_scale(0.98)
                        .child(picture(style, if stacked { 0.7 * w } else { w }))
                        .child(
                            row()
                                .px(14.0)
                                .py(10.0)
                                .child(text(name).font(LABEL).color(self.look.ink)),
                        )
                        .child(
                            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                                .radius(16.0)
                                .border(
                                    if on { 3.0 } else { 1.0 },
                                    self.look.ink(if on { 1.0 } else { 0.14 }),
                                ),
                        )
                        .on_press(move |s: &mut State, tx: &mut Tx| pick(s, style, tx)),
                )
            },
        );
        col()
            .gap(10.0)
            .child(text(what).font(LABEL).color(self.look.quiet()))
            .child(cards)
    }

    fn pill_preview(&self, style: Style, wave: Wave, w: f32) -> El {
        let size = ((w - 24.0) / 2.0).floor() * 2.0;
        let pixels = crate::pill::preview(style, wave, self.s.now.moment, size);
        let height = crate::pill::HEIGHT;
        let clock = text("0:12").font(LABEL).color(Color::WHITE);
        row().size(w, height + 26.0).center().child(
            el().size(size, height)
                .clip_rounded(height / 2.0)
                .child(
                    el().pin(Some(0.0), Some(0.0), None, None)
                        .size(size, height)
                        .pixels(&pixels)
                        .image_filter(ImageFilter::Nearest),
                )
                .child(
                    row()
                        .pin(Some(0.0), Some(0.0), None, None)
                        .size(size, height)
                        .center_y()
                        .justify_end()
                        .pr(15.0)
                        .child(clock),
                ),
        )
    }

    fn preview(&self, style: Style, w: f32) -> Pixels {
        let moment = self.s.now.moment;
        let p = moment.palette(self.s.prefs.light_days);
        let p = if style == Style::Full { p } else { p.calm() };
        let h = 112.0 * self.k;
        let mut grid = Grid::default();
        if style == Style::Plain {
            grid.fit(w, h, 2.0);
            grid.px.fill(pixel(p.near()));
        } else {
            let texts: Vec<&str> = self
                .s
                .newest
                .iter()
                .rev()
                .map(|x| x.text.as_str())
                .collect();
            postcard(&mut grid, &texts, &p, moment, (w, h), &self.s.noise);
        }
        let pixels = Pixels::new();
        pixels.set(grid.w as u32, grid.h as u32, grid.bytes());
        pixels
    }

    fn dictation(&self) -> El {
        let microphone = self
            .s
            .mics
            .iter()
            .find(|m| Some(m.0.as_str()) == self.get("microphone").as_str())
            .map(|m| m.1.as_str());
        let microphone = microphone
            .or(self.get("microphone").as_str())
            .unwrap_or("System default")
            .to_string();
        let mut source = self.row(
            "Microphone",
            text(microphone)
                .font(plain(self.k))
                .color(self.look.quiet())
                .truncate(),
        );
        if self.s.engine.on() {
            source = source
                .key("microphone")
                .label("Microphone")
                .focusable(true)
                .on_press(|s: &mut State| s.mic_open = !s.mic_open);
        }
        let mut source = vec![source];
        if self.s.mic_open {
            let all = std::iter::once((Value::Null, "System default")).chain(
                self.s
                    .mics
                    .iter()
                    .map(|m| (Value::from(m.0.as_str()), m.1.as_str())),
            );
            source.extend(all.enumerate().map(|(i, (id, name))| {
                row()
                    .key(format!("mic:{i}"))
                    .label(name.to_string())
                    .w_full()
                    .h(40.0)
                    .px(34.0)
                    .center_y()
                    .focusable(true)
                    .hover_fill(self.look.ink(0.07))
                    .child(
                        text(name.to_string())
                            .font(plain(self.k))
                            .color(if id == *self.get("microphone") {
                                self.look.hot
                            } else {
                                self.look.ink
                            })
                            .truncate(),
                    )
                    .on_press(move |s: &mut State| {
                        s.set("microphone", id.clone());
                        s.mic_open = false;
                    })
            }));
        }
        let mut sounds = vec![self.switch("Start and stop sounds", "recording_sounds", false)];
        if self.get("recording_sounds") == true {
            sounds.push(self.choice(
                "Volume",
                "recording_sounds_volume",
                "50",
                &[("25", "25"), ("50", "50"), ("75", "75"), ("100", "100")],
            ));
        }
        col()
            .gap(12.0)
            .child(self.card(source))
            .child(self.card(vec![
                self.choice(
                    "Stop after",
                    "recording_limit_minutes",
                    "60",
                    &[
                        ("10", "10 min"),
                        ("30", "30 min"),
                        ("60", "60 min"),
                        ("120", "120 min"),
                    ],
                ),
                self.choice(
                    "Paste with",
                    "paste_shortcut",
                    "ctrl_v",
                    &[("ctrl_v", "Ctrl+V"), ("ctrl_shift_v", "Ctrl+Shift+V")],
                ),
                self.switch("Pause music and video", "pause_media", false),
            ]))
            .child(self.card(sounds))
    }

    fn model(&self) -> El {
        if self.s.model_failures >= crate::MODEL_ATTEMPTS {
            let retry =
                pill_button(self.look, "Retry", false).on_press(|s: &mut State| s.retry_models());
            return self.card(vec![self.row("Couldn’t load speech models", retry)]);
        }
        if self.s.models.is_empty() {
            return text("Loading speech models…")
                .font(plain(self.k))
                .color(self.look.ink);
        }
        let busy =
            self.s.switching.is_some() || self.s.models.iter().any(|m| !m["downloading"].is_null());
        self.s
            .models
            .iter()
            .fold(col().w(self.width).gap(4.0), |c, m| {
                let id = m["id"].as_str().unwrap_or_default();
                let (name, logo) = match id {
                    "cohere_transcribe_2" => ("Cohere", &icons::COHERE),
                    "cohere_transcribe_2_nano" => ("Cohere Nano", &icons::COHERE),
                    "parakeet_v3" => ("Parakeet", &icons::NVIDIA),
                    "compact" => ("Parakeet small", &icons::NVIDIA),
                    "nemotron" => ("Nemotron", &icons::NVIDIA),
                    _ => (m["name"].as_str().unwrap_or(id), &icons::WORDS),
                };
                let speaks = match m["languages"].as_array().map_or(0, Vec::len) {
                    1 => "English".to_string(),
                    n => format!("{n} languages"),
                };
                let about = format!("{speaks}, {}", size(m["size"].as_f64().unwrap_or(0.0)));
                let selected = m["selected"] == true;
                let ask = |label, what: Ask| {
                    pill_button(self.look, label, false)
                        .on_press(move |s: &mut State| s.engine.ask(what.clone()))
                };
                let end = match (m["downloading"].as_f64(), selected, m["downloaded"] == true) {
                    (Some(part), _, _) => row()
                        .gap(10.0)
                        .center_y()
                        .child(
                            text(format!("{:.0}%", part * 100.0))
                                .font(LABEL)
                                .color(self.look.ink),
                        )
                        .child(ask("Cancel", Ask::CancelModel(id.into()))),
                    (None, false, _)
                        if self.s.switching.as_ref().is_some_and(|(to, _)| to == id) =>
                    {
                        row().child(text("Starting").font(LABEL).color(self.look.quiet()))
                    }
                    (None, false, _) if busy => row(),
                    (None, true, _) => row().child(text("In use").font(LABEL).color(self.look.ink)),
                    (None, false, true) => ask("Use", Ask::UseModel(id.into())),
                    (None, false, false) => {
                        let id = id.to_string();
                        pill_button(self.look, "Download", false).on_press(move |s: &mut State| {
                            s.engine.ask(s.setup.download(id.clone()))
                        })
                    }
                };
                let words =
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(
                            row()
                                .gap(8.0)
                                .center_y()
                                .child(
                                    text(name.to_string())
                                        .font(rune::TextStyle {
                                            weight: 600.0,
                                            ..plain(self.k)
                                        })
                                        .color(self.look.ink),
                                )
                                .children((m["recommended"] == true).then(|| {
                                    text("Recommended").font(LABEL).color(self.look.quiet())
                                })),
                        )
                        .child(match m["error"].as_str().filter(|_| !selected) {
                            Some(error) => text(problem(error))
                                .w_full()
                                .font(LABEL)
                                .color(self.look.hot),
                            None => text(about).font(LABEL).color(self.look.quiet()),
                        });
                let line = row()
                    .key(id.to_string())
                    .w_full()
                    .min_h(66.0)
                    .px(16.0)
                    .py(11.0)
                    .gap(15.0)
                    .radius(18.0)
                    .center_y()
                    .child(
                        row()
                            .size(42.0, 42.0)
                            .radius(13.0)
                            .fill(rune::Color::WHITE)
                            .center()
                            .child(icon(logo, 25.0).color(rune::Color::BLACK)),
                    )
                    .child(words)
                    .child(end);
                c.child(if selected {
                    line.fill(self.look.ink(0.11))
                } else {
                    line
                })
            })
    }

    fn shortcuts(&self) -> El {
        let mut all = vec![self.row("Talk", keys(self.look, &self.s.shortcut()))];
        if let Some(k) = self
            .get("media_shortcut")
            .as_str()
            .filter(|k| !k.is_empty())
        {
            all.push(self.row("Transcribe a file or link", keys(self.look, k)));
        }
        col()
            .gap(12.0)
            .child(self.card(all))
            .child(self.card(vec![self.choice(
                "When you press it",
                "recording_mode",
                "toggle",
                &[
                    ("toggle", "Press to start and stop"),
                    ("hold", "Hold while speaking"),
                ],
            )]))
    }

    fn drawing(&self) -> El {
        let mut first = vec![self.switch("Draw while dictating", "draw_while_dictating", false)];
        if self.get("draw_while_dictating") == true {
            first.push(self.choice(
                "Hold to draw",
                "draw_key",
                "shift",
                &[("shift", "Shift"), ("control", "Ctrl"), ("alt", "Alt")],
            ));
            if let Some(k) = self
                .get("draw_lock_shortcut")
                .as_str()
                .filter(|k| !k.is_empty())
            {
                first.push(self.row("Keep drawing on", keys(self.look, k)));
            }
        }
        col()
            .gap(12.0)
            .child(self.card(first))
            .child(self.card(vec![
                self.switch("Add the app and page name", "pin_page_details", true),
                self.switch("Add the selected text", "pin_selected_text", true),
            ]))
    }

    fn general(&self) -> El {
        let version = text(env!("CARGO_PKG_VERSION"))
            .font(plain(self.k))
            .color(self.look.quiet());
        self.card(vec![
            self.switch("Start at login", "start_at_login", true),
            self.row("Version", version),
        ])
    }
}

/// What went wrong with a model, in a few plain words. The engine's own message
/// can hold private paths and runs long, so it stays in the CLI and logs.
fn problem(error: &str) -> &'static str {
    let lower = error.to_lowercase();
    let has = |all: &[&str]| all.iter().any(|x| lower.contains(x));
    if has(&[
        "no space left",
        "not enough space",
        "disk full",
        "(os error 28)",
    ]) {
        "Your disk is full"
    } else if has(&[
        "permission denied",
        "access is denied",
        "read-only file system",
        "(os error 13)",
        "(os error 30)",
    ]) {
        "Koett can't save models here. Check folder permissions"
    } else if error.starts_with("could not download")
        || error.starts_with("could not read the model download")
    {
        "The download failed. Check your internet"
    } else {
        "The download failed. Try again"
    }
}

/// "528 MB" or "2.4 GB"
fn size(bytes: f64) -> String {
    let mb = bytes / 1e6;
    if mb < 1000.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{:.1} GB", mb / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::problem;

    #[test]
    fn model_errors_are_short_and_never_show_paths() {
        let long = format!(
            "could not create model install folder /home/someone/{}/models: Permission denied (os error 13)",
            "long-directory-for-a-model-download/".repeat(4)
        );
        let cases = [
            (
                long.as_str(),
                "Koett can't save models here. Check folder permissions",
            ),
            (
                "could not create model install folder C:\\Users\\a\\Koett: Access is denied. (os error 5)",
                "Koett can't save models here. Check folder permissions",
            ),
            (
                "could not write /a/b: No space left on device (os error 28)",
                "Your disk is full",
            ),
            (
                "could not download the Koett speech model: io: dns",
                "The download failed. Check your internet",
            ),
            (
                "could not read the model download: connection reset",
                "The download failed. Check your internet",
            ),
            (
                "checksum mismatch for /home/someone/.local/share/koett/models/x.tar",
                "The download failed. Try again",
            ),
        ];
        for (error, want) in cases {
            let shown = problem(error);
            assert_eq!(shown, want, "{error}");
            assert!(
                !shown.contains('/') && !shown.contains('\\') && shown.len() <= 60,
                "{shown}"
            );
        }
    }
}
