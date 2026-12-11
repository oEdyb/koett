use super::super::widgets::{Saver, group, row};
use crate::linux;
use crate::settings::{PasteShortcut, RecordingMode, Settings};
use gtk4::{self as gtk, prelude::*};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

pub fn build(page: &gtk::Box, saver: &Saver, settings: &Settings) {
    microphone(&group(page, ""), saver, settings);
    let recording = group(page, "Recording");
    saver.choice(
        &recording,
        "Shortcut",
        &[
            ("toggle", "Press to start and stop"),
            ("hold", "Hold while speaking"),
        ],
        if settings.recording_mode == RecordingMode::Hold {
            "hold"
        } else {
            "toggle"
        },
        |settings, id| {
            settings.recording_mode = if id == "hold" {
                RecordingMode::Hold
            } else {
                RecordingMode::Toggle
            };
        },
    );
    let limits: Vec<_> = crate::settings::RECORDING_LIMIT_CHOICES
        .iter()
        .map(|minutes| (minutes.to_string(), format!("{minutes} minutes")))
        .collect();
    let limits: Vec<_> = limits
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    saver.choice(
        &recording,
        "Stop after",
        &limits,
        &settings.recording_limit_minutes.to_string(),
        |settings, id| {
            if let Ok(minutes) = id.parse() {
                settings.recording_limit_minutes = minutes;
            }
        },
    );
    saver.choice(
        &recording,
        "Paste with",
        &[("ctrl_v", "Ctrl+V"), ("ctrl_shift_v", "Ctrl+Shift+V")],
        match settings.paste_shortcut {
            PasteShortcut::CtrlV => "ctrl_v",
            PasteShortcut::CtrlShiftV => "ctrl_shift_v",
        },
        |settings, id| {
            settings.paste_shortcut = if id == "ctrl_shift_v" {
                PasteShortcut::CtrlShiftV
            } else {
                PasteShortcut::CtrlV
            };
        },
    );
    saver.switch(
        &recording,
        "Pause music and video",
        settings.pause_media,
        |settings, on| settings.pause_media = on,
    );
    let cues = group(page, "Pill and sounds");
    saver.switch(
        &cues,
        "Glow around the pill",
        settings.pill_glow,
        |settings, on| settings.pill_glow = on,
    );
    let sounds = saver.switch(
        &cues,
        "Start and stop sounds",
        settings.recording_sounds,
        |settings, on| settings.recording_sounds = on,
    );
    let volume = volume(&cues, saver, settings);
    sounds
        .bind_property("active", &volume, "visible")
        .sync_create()
        .build();
}

fn volume(group: &gtk::Box, saver: &Saver, settings: &Settings) -> gtk::Box {
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 5.0, 100.0, 5.0);
    scale.set_size_request(200, -1);
    scale.set_value(f64::from(settings.recording_sounds_volume));
    let line = row(group, "Volume", &scale);
    let saver = saver.clone();
    // Plays and saves once the slider settles, so dragging doesn't stack up a burst of tones.
    let timer = Rc::new(RefCell::new(None::<gtk::glib::SourceId>));
    scale.connect_value_changed(move |scale| {
        if let Some(previous) = timer.borrow_mut().take() {
            previous.remove();
        }
        let volume = scale.value().round() as u32;
        let saver = saver.clone();
        let cleared = timer.clone();
        let source = gtk::glib::timeout_add_local_once(Duration::from_millis(200), move || {
            cleared.borrow_mut().take();
            saver.save(|settings| settings.recording_sounds_volume = volume);
            // A sample mustn't end up in a recording.
            if !linux::QUIT_BUSY.load(std::sync::atomic::Ordering::Acquire) {
                linux::sounds::play(linux::sounds::Cue::Start, volume);
            }
        });
        timer.borrow_mut().replace(source);
    });
    line
}

pub fn microphone(group: &gtk::Box, saver: &Saver, settings: &Settings) {
    let input = gtk::ComboBoxText::new();
    for cell in input.cells() {
        if let Ok(text) = cell.downcast::<gtk::CellRendererText>() {
            text.set_ellipsize(gtk::pango::EllipsizeMode::End);
            text.set_max_width_chars(32);
        }
    }
    input.append(Some(""), "System default");
    input.set_active_id(Some(""));
    if let Some(name) = &settings.microphone {
        input.append(Some(name), name);
        input.set_active_id(Some(name));
    }
    input.set_tooltip_text(input.active_text().as_deref());
    row(group, "Microphone", &input);
    list_devices(&input, settings.microphone.clone());
    input.connect_changed({
        let saver = saver.clone();
        let last = RefCell::new(settings.microphone.clone());
        move |input| {
            input.set_tooltip_text(input.active_text().as_deref());
            let Some(id) = input.active_id() else { return };
            let chosen = Some(id.to_string()).filter(|id| !id.is_empty());
            if *last.borrow() != chosen {
                saver.save(|settings| settings.microphone.clone_from(&chosen));
                *last.borrow_mut() = chosen;
            }
        }
    });
    linux::input_preview::attach(&input, group);
}

fn list_devices(input: &gtk::ComboBoxText, saved: Option<String>) {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(crate::audio::input_devices());
    });
    let input = input.downgrade();
    gtk::glib::timeout_add_local(Duration::from_millis(50), move || {
        let Some(input) = input.upgrade() else {
            return gtk::glib::ControlFlow::Break;
        };
        match receiver.try_recv() {
            Ok(Ok(devices)) => {
                // Listing must not overwrite a choice the user made meanwhile.
                let active = input.active_id();
                if saved
                    .as_ref()
                    .is_some_and(|saved| devices.iter().any(|device| &device.id == saved))
                {
                    input.remove(1);
                }
                for device in devices {
                    input.append(Some(&device.id), &device.label);
                }
                input.set_active_id(active.as_deref());
            }
            Ok(Err(error)) => {
                input.set_tooltip_text(Some(&format!("Could not list microphones: {error}")));
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                return gtk::glib::ControlFlow::Continue;
            }
            Err(_) => {}
        }
        gtk::glib::ControlFlow::Break
    });
}
