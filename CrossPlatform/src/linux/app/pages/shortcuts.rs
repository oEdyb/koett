use super::super::capture::key_row;
use super::super::widgets::{Saver, copy_button, group, label, row};
use crate::linux;
use crate::settings::{Settings, ShortcutAction};
use gtk4::{self as gtk, prelude::*};
use std::time::Duration;

const ACTIONS: &[(ShortcutAction, &str, &str, &str)] = &[
    (
        ShortcutAction::Dictation,
        "Dictate",
        linux::SHORTCUT_ID,
        "Ctrl+Shift+Space",
    ),
    #[cfg(feature = "ask")]
    (
        ShortcutAction::Ask,
        "Ask about the screen",
        "ask",
        "Ctrl+Alt+Space",
    ),
    (
        ShortcutAction::Media,
        "Transcribe a file or link",
        "media",
        "Ctrl+Shift+T",
    ),
];

pub fn build(page: &gtk::Box, saver: &Saver, settings: &Settings) {
    rows(&group(page, ""), saver, settings, ACTIONS.len());
}

/// The first `count` shortcuts, set wherever this desktop lets them be set.
pub fn rows(group: &gtk::Box, saver: &Saver, settings: &Settings, count: usize) {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        portal(group, settings, count);
    } else {
        for (action, title, _, default) in &ACTIONS[..count] {
            let (action, value) = (*action, action.setting(settings).to_string());
            let saver = saver.clone();
            key_row(group, title, &value, default, true, move |value| {
                saver.save(|settings| *action.setting_mut(settings) = value.to_string())
            });
        }
        let problem = label("", "error");
        group.append(&problem);
        poll(&problem.clone(), move |status| {
            let message = status["error"]["message"].as_str().unwrap_or_default();
            problem.set_text(message);
            problem.set_visible(status["ok"] == false && !message.is_empty());
        });
    }
}

fn poll(anchor: &impl IsA<gtk::Widget>, show: impl Fn(&serde_json::Value) + 'static) {
    let refresh = move || {
        if let Ok(status) = linux::SHORTCUT_STATUS.read() {
            show(&status);
        }
    };
    refresh();
    let anchor = anchor.as_ref().downgrade();
    gtk::glib::timeout_add_local(Duration::from_millis(250), move || {
        if anchor.upgrade().is_none() {
            return gtk::glib::ControlFlow::Break;
        }
        refresh();
        gtk::glib::ControlFlow::Continue
    });
}

/// Wayland: the desktop owns shortcuts. Either it offers them to apps, or they
/// are one line in its own settings.
fn portal(group: &gtk::Box, settings: &Settings, count: usize) {
    let offered = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let mut labels = Vec::new();
    for (action, title, id, _) in &ACTIONS[..count] {
        let keys = label("", "koett-quiet");
        row(&offered, title, &keys);
        labels.push((*id, keys, !action.setting(settings).is_empty()));
    }
    let change = gtk::Button::with_label("Change shortcuts…");
    change.set_halign(gtk::Align::Start);
    let problem = label("", "error");
    problem.set_visible(false);
    change.connect_clicked({
        let problem = problem.clone();
        move |_| reconfigure(&problem)
    });
    let actions = gtk::Box::new(gtk::Orientation::Vertical, 8);
    actions.add_css_class("koett-actions");
    actions.append(&change);
    actions.append(&problem);
    offered.append(&actions);
    let missing = own_desktop();
    group.append(&offered);
    group.append(&missing);
    poll(group, move |status| {
        let works = status["error"]["code"] != "shortcut_session_failed";
        offered.set_visible(works);
        missing.set_visible(!works);
        change.set_visible(status["editing_supported"] == true);
        for (id, keys, wanted) in &labels {
            let assigned = status["triggers"][*id]
                .as_str()
                .filter(|keys| !keys.trim().is_empty());
            keys.set_text(if *wanted {
                assigned.unwrap_or("Not set")
            } else {
                "Off"
            });
        }
    });
}

fn reconfigure(problem: &gtk::Label) {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| error.to_string())
            .and_then(|runtime| runtime.block_on(linux::configure_shortcut()));
        let _ = sender.send(result);
    });
    let problem = problem.downgrade();
    gtk::glib::timeout_add_local(Duration::from_millis(100), move || {
        let Some(problem) = problem.upgrade() else {
            return gtk::glib::ControlFlow::Break;
        };
        match receiver.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => return gtk::glib::ControlFlow::Continue,
            Ok(Err(error)) => {
                problem.set_text(&error);
                problem.set_visible(true);
            }
            _ => problem.set_visible(false),
        }
        gtk::glib::ControlFlow::Break
    });
}

struct Desktop {
    name: &'static str,
    file: &'static str,
    place: &'static str,
    line: &'static str,
}

const NIRI: Desktop = Desktop {
    name: "niri",
    file: "niri/config.kdl",
    place: "~/.config/niri/config.kdl, inside binds { }",
    line: "Ctrl+Shift+Space { spawn \"koett\" \"toggle\"; }",
};
const SWAY: Desktop = Desktop {
    name: "Sway",
    file: "sway/config",
    place: "~/.config/sway/config",
    line: "bindsym Ctrl+Shift+space exec koett toggle",
};
const HYPRLAND: Desktop = Desktop {
    name: "Hyprland",
    file: "hypr/hyprland.conf",
    place: "~/.config/hypr/hyprland.conf",
    line: "bind = CTRL SHIFT, SPACE, exec, koett toggle",
};

fn this_desktop() -> Option<&'static Desktop> {
    let running = |name| std::env::var_os(name).is_some();
    if running("NIRI_SOCKET") {
        Some(&NIRI)
    } else if running("SWAYSOCK") {
        Some(&SWAY)
    } else if running("HYPRLAND_INSTANCE_SIGNATURE") {
        Some(&HYPRLAND)
    } else {
        None
    }
}

/// Whether a config line starts Koett already.
fn binds_koett(config: &str) -> bool {
    config.lines().map(str::trim).any(|line| {
        !line.starts_with("//")
            && !line.starts_with('#')
            && line.contains("koett")
            && (line.contains("toggle") || line.contains("start"))
    })
}

/// Whether the desktop's own config already starts Koett on a key.
pub fn bound() -> bool {
    this_desktop().is_some_and(|desktop| {
        directories::BaseDirs::new()
            .and_then(|dirs| std::fs::read_to_string(dirs.config_dir().join(desktop.file)).ok())
            .is_some_and(|config| binds_koett(&config))
    })
}

fn own_desktop() -> gtk::Box {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.add_css_class("koett-actions");
    let desktop = this_desktop();
    let (say, line) = match desktop {
        Some(desktop) if bound() => {
            let keys = label(
                &format!("Set in your {} config", desktop.name),
                "koett-quiet",
            );
            row(&content, "Dictate", &keys);
            return content;
        }
        Some(desktop) => (format!("Add this line to {}", desktop.place), desktop.line),
        None => (
            "Add a shortcut in your desktop's keyboard settings that runs this command".to_string(),
            "koett toggle",
        ),
    };
    content.append(&label(&say, ""));
    let code = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    code.add_css_class("koett-code");
    let text = label(line, "");
    text.set_selectable(true);
    text.set_hexpand(true);
    code.append(&text);
    let copy = copy_button("Copy", line);
    copy.set_valign(gtk::Align::Center);
    code.append(&copy);
    content.append(&code);
    content
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_live_config_line_counts_as_bound() {
        for desktop in [&NIRI, &SWAY, &HYPRLAND] {
            assert!(binds_koett(desktop.line));
        }
        assert!(!binds_koett("// Mod+Z { spawn \"koett\" \"toggle\"; }"));
        assert!(!binds_koett("exec koett --background"));
    }
}
