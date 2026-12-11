use super::super::capture::key_row;
use super::super::widgets::{Saver, copy_button, disclosure, group, label, row};
use crate::linux;
use crate::settings::{DrawKey, Settings};
use gtk4::{self as gtk, prelude::*};

const PAGE_LINK_SETUP: &str = "mkdir -p ~/.config/environment.d && echo ACCESSIBILITY_ENABLED=1 > ~/.config/environment.d/koett-page-links.conf && echo --force-renderer-accessibility >> ~/.config/chrome-flags.conf";

pub fn build(page: &gtk::Box, saver: &Saver, settings: &Settings) {
    let first = group(page, "");
    let draw = saver.switch(
        &first,
        "Draw while dictating",
        settings.draw_while_dictating,
        |settings, on| settings.draw_while_dictating = on,
    );
    let options = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page.append(&options);
    draw.bind_property("active", &options, "visible")
        .sync_create()
        .build();
    keys(&first, &draw, saver, settings);
    keyboard(&group(&options, "Keyboard access"), saver, settings);
    let pins = group(&options, "Pins");
    saver.switch(
        &pins,
        "Add the app and page name",
        settings.pin_page_details,
        |settings, on| settings.pin_page_details = on,
    );
    saver.switch(
        &pins,
        "Add the selected text",
        settings.pin_selected_text,
        |settings, on| settings.pin_selected_text = on,
    );
    let links = copy_button("Copy setup command", PAGE_LINK_SETUP);
    row(&pins, "Links and selected text in Chrome", &links);
    let check = gtk::Button::with_label("Check");
    let result = label("", "koett-quiet");
    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    controls.append(&result);
    controls.append(&check);
    row(
        &group(&options, "Screen capture"),
        "Take a picture of the screen",
        &controls,
    );
    check.connect_clicked(move |check| {
        linux::permissions_view::check_capture(check, &result);
    });
    paste_keys(
        &disclosure(&options, "Paste pictures with other keys"),
        saver,
        settings,
    );
}

fn keys(group: &gtk::Box, draw: &gtk::Switch, saver: &Saver, settings: &Settings) {
    let options = gtk::Box::new(gtk::Orientation::Vertical, 0);
    group.append(&options);
    draw.bind_property("active", &options, "visible")
        .sync_create()
        .build();
    saver.choice(
        &options,
        "Hold to draw",
        &[("shift", "Shift"), ("control", "Ctrl"), ("alt", "Alt")],
        match settings.draw_key {
            DrawKey::Shift => "shift",
            DrawKey::Control => "control",
            DrawKey::Alt => "alt",
        },
        |settings, id| {
            settings.draw_key = match id {
                "control" => DrawKey::Control,
                "alt" => DrawKey::Alt,
                _ => DrawKey::Shift,
            };
        },
    );
    let lock = saver.clone();
    key_row(
        &options,
        "Keep drawing on",
        &settings.draw_lock_shortcut,
        crate::settings::DEFAULT_DRAW_LOCK,
        false,
        move |value| {
            lock.try_save(|settings| {
                settings.draw_lock_shortcut = value.to_string();
                if !value.is_empty()
                    && (linux::sketch::keys::LockChord::parse(value).is_none()
                        || settings.effective_draw_lock().is_none())
                {
                    return Err(format!("{value} is already used. Choose other keys."));
                }
                Ok(())
            })
        },
    );
}

fn keyboard(group: &gtk::Box, saver: &Saver, settings: &Settings) {
    use linux::sketch::keys::{Access, Keyboards, SETUP_COMMAND};
    group.append(&label(
        "Typing keeps working while you record. To see the draw key, Koett checks physical keyboards for Shift, Ctrl, Alt, Super, the key that keeps drawing on and whether another key is down, only while a drawing dictation records. It never reads typed text.",
        "koett-prose",
    ));
    let (state, ready) = match Keyboards::open() {
        Ok(keyboards) if keyboards.unreadable() > 0 => (
            format!("{} keyboards can't be read", keyboards.unreadable()),
            false,
        ),
        Ok(_) => ("On".to_string(), true),
        Err(Access::Denied) => ("Off".to_string(), false),
        Err(Access::NoKeyboards) => ("No keyboard found".to_string(), false),
    };
    row(group, "Read the keyboard", &label(&state, "koett-quiet"));
    if ready {
        return;
    }
    group.append(&label(
        "Drawing needs a one-time setup. Run the command in a terminal, then log out and back in. It gives your user read-only access to keyboards, which other apps you run could also use.",
        "koett-prose",
    ));
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    actions.add_css_class("koett-actions");
    actions.append(&copy_button("Copy setup command", SETUP_COMMAND));
    group.append(&actions);
    saver.switch(
        group,
        "Draw without setup, typing pauses while recording",
        settings.draw_may_take_keyboard,
        |settings, on| settings.draw_may_take_keyboard = on,
    );
}

fn paste_keys(inner: &gtk::Box, saver: &Saver, settings: &Settings) {
    let rules = gtk::TextView::new();
    rules.set_monospace(true);
    rules.set_size_request(-1, 90);
    rules.add_css_class("koett-field");
    rules
        .buffer()
        .set_text(&linux::image_paste::format(&settings.image_paste_shortcuts));
    let name = "One app per line: app ID = Ctrl+V or Ctrl+Shift+V";
    linux::menu::set_accessible_label(rules.upcast_ref(), name);
    inner.append(&label(name, "koett-quiet"));
    inner.append(&rules);
    let focus = gtk::EventControllerFocus::new();
    focus.connect_leave({
        let (rules, saver) = (rules.downgrade(), saver.clone());
        move |_| {
            let Some(buffer) = rules.upgrade().map(|rules| rules.buffer()) else {
                return;
            };
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
            saver.try_save(|settings| {
                settings.image_paste_shortcuts = linux::image_paste::parse(&text)?;
                Ok(())
            });
        }
    });
    rules.add_controller(focus);
}
