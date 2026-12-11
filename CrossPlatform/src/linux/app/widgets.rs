//! The parts every page is made of: a column, groups of rows, and controls that
//! save the moment they change.
use super::clamp::clamp;
use super::icons::{Icon, icon};
use crate::settings::Settings;
use gtk4::{self as gtk, prelude::*};
use std::rc::Rc;

pub const PAGE_WIDTH: i32 = 640;

pub fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
    if !class.is_empty() {
        label.add_css_class(class);
    }
    label
}

pub fn column(content: &gtk::Box, title: &str) -> gtk::ScrolledWindow {
    content.add_css_class("koett-page");
    content.prepend(&label(title, "koett-page-title"));
    gtk::ScrolledWindow::builder()
        .child(&clamp(content, PAGE_WIDTH))
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .build()
}

pub fn group(page: &gtk::Box, title: &str) -> gtk::Box {
    let group = gtk::Box::new(gtk::Orientation::Vertical, 0);
    group.add_css_class("koett-group");
    if !title.is_empty() {
        group.append(&label(title, "koett-group-title"));
    }
    page.append(&group);
    group
}

pub fn row(group: &gtk::Box, title: &str, control: &impl IsA<gtk::Widget>) -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    line.add_css_class("koett-row");
    let name = label(title, "");
    name.set_hexpand(true);
    name.set_valign(gtk::Align::Center);
    control.set_valign(gtk::Align::Center);
    if control.is_focusable() || !control.is::<gtk::Label>() {
        name.set_mnemonic_widget(Some(control));
    }
    crate::linux::menu::set_accessible_label(control.upcast_ref(), title);
    line.append(&name);
    line.append(control);
    group.append(&line);
    line
}

pub fn icon_button(glyph: Icon, name: &str) -> gtk::Button {
    let button = gtk::Button::new();
    button.set_child(Some(&icon(glyph, 16)));
    button.add_css_class("koett-icon-button");
    button.set_tooltip_text(Some(name));
    button.set_valign(gtk::Align::Center);
    crate::linux::menu::set_accessible_label(button.upcast_ref(), name);
    button
}

/// Writes one change to the settings file and says so on the page if it can't.
#[derive(Clone)]
pub struct Saver {
    pub error: gtk::Label,
    saved: Rc<dyn Fn(&Settings)>,
}

impl Saver {
    pub fn new(page: &gtk::Box, saved: Rc<dyn Fn(&Settings)>) -> Self {
        let error = label("", "error");
        error.set_visible(false);
        error.set_selectable(true);
        error.connect_label_notify(|error| error.set_visible(!error.text().is_empty()));
        page.append(&error);
        Self { error, saved }
    }

    pub fn save(&self, change: impl FnOnce(&mut Settings)) -> bool {
        self.try_save(|settings| {
            change(settings);
            Ok(())
        })
    }

    pub fn try_save(&self, change: impl FnOnce(&mut Settings) -> Result<(), String>) -> bool {
        let result = Settings::edit().and_then(|mut edit| {
            change(&mut edit.settings)?;
            edit.settings.validate_shortcuts()?;
            edit.commit()?;
            Ok(edit.settings.clone())
        });
        match result {
            Ok(settings) => {
                self.error.set_text("");
                (self.saved)(&settings);
                true
            }
            Err(message) => {
                self.error.set_text(&message);
                false
            }
        }
    }

    pub fn switch(
        &self,
        group: &gtk::Box,
        title: &str,
        on: bool,
        change: impl Fn(&mut Settings, bool) + 'static,
    ) -> gtk::Switch {
        let switch = gtk::Switch::new();
        switch.set_active(on);
        switch.set_halign(gtk::Align::End);
        row(group, title, &switch);
        let saver = self.clone();
        switch.connect_active_notify(move |switch| {
            saver.save(|settings| change(settings, switch.is_active()));
        });
        switch
    }

    pub fn choice(
        &self,
        group: &gtk::Box,
        title: &str,
        options: &[(&str, &str)],
        active: &str,
        change: impl Fn(&mut Settings, &str) + 'static,
    ) -> gtk::ComboBoxText {
        let combo = gtk::ComboBoxText::new();
        for (id, name) in options {
            combo.append(Some(id), name);
        }
        combo.set_active_id(Some(active));
        row(group, title, &combo);
        let saver = self.clone();
        combo.connect_changed(move |combo| {
            if let Some(id) = combo.active_id() {
                saver.save(|settings| change(settings, &id));
            }
        });
        combo
    }
}

pub fn disclosure(page: &gtk::Box, title: &str) -> gtk::Box {
    let inner = gtk::Box::new(gtk::Orientation::Vertical, 8);
    inner.add_css_class("koett-disclosure");
    let expander = gtk::Expander::new(Some(title));
    expander.set_child(Some(&inner));
    page.append(&expander);
    inner
}

pub fn copy_button(name: &str, text: &'static str) -> gtk::Button {
    let button = gtk::Button::with_label(name);
    button.set_tooltip_text(Some(text));
    let name = name.to_string();
    button.connect_clicked(move |button| {
        button.clipboard().set_text(text);
        button.set_label("Copied");
        let (button, name) = (button.downgrade(), name.clone());
        gtk::glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
            if let Some(button) = button.upgrade() {
                button.set_label(&name);
            }
        });
    });
    button
}
