//! A row that takes a key combination.
use super::icons::Icon;
use super::widgets::{icon_button, label, row};
use crate::linux;
use gtk4::{self as gtk, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

struct Keys {
    button: gtk::Button,
    clear: gtk::Button,
    reset: gtk::Button,
    value: RefCell<String>,
    default: &'static str,
    /// Also listens through the desktop, for keys another app already holds.
    global: bool,
    capturing: Cell<Option<u64>>,
    apply: Box<dyn Fn(&str) -> bool>,
    error: gtk::Label,
}

impl Keys {
    fn show(&self) {
        let value = self.value.borrow();
        self.button
            .set_label(if value.is_empty() { "Not set" } else { &value });
        self.clear.set_visible(!value.is_empty());
        self.reset.set_visible(*value != self.default);
    }

    fn finish(&self, value: Option<&str>) {
        if self.capturing.take().is_some() && self.global {
            linux::end_shortcut_capture();
        }
        self.error.set_visible(false);
        if let Some(value) = value
            && (self.apply)(value)
        {
            *self.value.borrow_mut() = value.to_string();
        }
        self.show();
    }

    fn start(self: &Rc<Self>) {
        let mut generation = 0;
        if self.global {
            let (number, receiver) = match linux::begin_shortcut_capture() {
                Ok(started) => started,
                Err(error) => return self.fail(&error),
            };
            generation = number;
            let keys = Rc::downgrade(self);
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
                let Some(keys) = keys.upgrade() else {
                    return gtk::glib::ControlFlow::Break;
                };
                if keys.capturing.get() != Some(generation) {
                    return gtk::glib::ControlFlow::Break;
                }
                if linux::SHORTCUT_CAPTURE_GENERATION.load(std::sync::atomic::Ordering::Acquire)
                    != generation
                {
                    keys.capturing.set(None);
                    keys.show();
                    return gtk::glib::ControlFlow::Break;
                }
                match receiver.try_recv() {
                    Ok(value) => keys.finish(Some(&value)),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => keys.finish(None),
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        return gtk::glib::ControlFlow::Continue;
                    }
                }
                gtk::glib::ControlFlow::Break
            });
        }
        self.capturing.set(Some(generation));
        self.error.set_visible(false);
        self.button.set_label("Press the keys…");
        self.button.grab_focus();
    }

    fn fail(&self, message: &str) {
        self.finish(None);
        self.error.set_text(message);
        self.error.set_visible(true);
    }

    fn pressed(
        &self,
        key: gtk::gdk::Key,
        modifiers: gtk::gdk::ModifierType,
    ) -> gtk::glib::Propagation {
        if self.capturing.get().is_none() {
            return gtk::glib::Propagation::Proceed;
        }
        let name = key.name().unwrap_or_default();
        if key == gtk::gdk::Key::Escape {
            self.finish(None);
        } else if !["Control", "Shift", "Alt", "Super", "Meta", "ISO_Level3"]
            .iter()
            .any(|modifier| name.starts_with(modifier))
        {
            match chord(key, modifiers) {
                Ok(value) => self.finish(Some(&value.to_string())),
                Err(error) => self.fail(&error),
            }
        }
        gtk::glib::Propagation::Stop
    }
}

pub fn key_row(
    group: &gtk::Box,
    title: &str,
    value: &str,
    default: &'static str,
    global: bool,
    apply: impl Fn(&str) -> bool + 'static,
) {
    let button = gtk::Button::with_label("");
    button.add_css_class("koett-keys");
    let clear = icon_button(Icon::Close, &format!("Clear {title}"));
    let reset = gtk::Button::with_label("Reset");
    reset.set_tooltip_text(Some(default));
    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    controls.append(&reset);
    controls.append(&clear);
    controls.append(&button);
    row(group, title, &controls);
    let error = label("", "error");
    error.set_visible(false);
    group.append(&error);
    let keys = Rc::new(Keys {
        button: button.clone(),
        clear: clear.clone(),
        reset: reset.clone(),
        value: RefCell::new(value.to_string()),
        default,
        global,
        capturing: Cell::new(None),
        apply: Box::new(apply),
        error,
    });
    keys.show();
    let name = format!("{title}, press to change");
    linux::menu::set_accessible_label(button.upcast_ref(), &name);
    button.connect_clicked({
        let keys = keys.clone();
        move |_| keys.start()
    });
    clear.connect_clicked({
        let keys = keys.clone();
        move |_| keys.finish(Some(""))
    });
    reset.connect_clicked({
        let keys = keys.clone();
        move |_| keys.finish(Some(keys.default))
    });
    let pressed = gtk::EventControllerKey::new();
    pressed.set_propagation_phase(gtk::PropagationPhase::Capture);
    pressed.connect_key_pressed({
        let keys = keys.clone();
        move |_, key, _, modifiers| keys.pressed(key, modifiers)
    });
    button.add_controller(pressed);
    let focus = gtk::EventControllerFocus::new();
    focus.connect_leave({
        let keys = keys.clone();
        move |_| {
            if keys.capturing.get().is_some() {
                keys.finish(None);
            }
        }
    });
    button.add_controller(focus);
    button.connect_unmap(move |_| {
        if keys.capturing.get().is_some() {
            keys.finish(None);
        }
    });
}

fn chord(
    key: gtk::gdk::Key,
    modifiers: gtk::gdk::ModifierType,
) -> Result<crate::shortcut::Shortcut, String> {
    let mut parts = Vec::new();
    for (mask, name) in [
        (gtk::gdk::ModifierType::CONTROL_MASK, "Ctrl"),
        (gtk::gdk::ModifierType::ALT_MASK, "Alt"),
        (gtk::gdk::ModifierType::SHIFT_MASK, "Shift"),
        (gtk::gdk::ModifierType::SUPER_MASK, "Super"),
    ] {
        if modifiers.contains(mask) {
            parts.push(name.to_string());
        }
    }
    parts.push(key.name().ok_or("Unsupported key")?.to_string());
    parts.join("+").parse()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captured_chords_follow_the_shortcut_contract() {
        let both = gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::ALT_MASK;
        assert_eq!(
            chord(gtk::gdk::Key::space, both).unwrap().to_string(),
            "Ctrl+Alt+Space"
        );
        assert!(chord(gtk::gdk::Key::a, gtk::gdk::ModifierType::empty()).is_err());
    }
}
