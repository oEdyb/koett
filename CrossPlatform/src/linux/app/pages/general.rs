use super::super::widgets::{Saver, group, row};
use super::super::report;
use crate::linux;
use crate::settings::Settings;
use gtk4::{self as gtk, prelude::*};

pub fn build(page: &gtk::Box, saver: &Saver, settings: &Settings) {
    let group = group(page, "");
    start_at_login(&group, saver, settings);
    let source = gtk::Button::with_label("GitHub");
    source.connect_clicked(|source| {
        let window = source.root().and_downcast::<gtk::Window>();
        gtk::show_uri(window.as_ref(), report::REPOSITORY, gtk::gdk::CURRENT_TIME);
    });
    let version = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    if linux::updates::enabled() {
        let check = gtk::Button::with_label("Check for updates");
        check.set_action_name(Some("app.check-updates"));
        version.append(&check);
    }
    version.append(&source);
    row(
        &group,
        concat!("Koett ", env!("CARGO_PKG_VERSION")),
        &version,
    );
}

pub fn start_at_login(group: &gtk::Box, saver: &Saver, settings: &Settings) {
    let switch = gtk::Switch::new();
    switch.set_active(settings.start_at_login);
    row(group, "Start at login", &switch);
    let saver = saver.clone();
    switch.connect_active_notify(move |switch| {
        let on = switch.is_active();
        saver.try_save(|settings| {
            linux::set_start_at_login(on)?;
            settings.start_at_login = on;
            Ok(())
        });
    });
}
