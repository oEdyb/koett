//! Dates the way the history list says them.
use gtk4::{self as gtk, prelude::*};

fn local(ms: i64) -> Option<gtk::glib::DateTime> {
    (ms != 0)
        .then(|| gtk::glib::DateTime::from_unix_local(ms / 1000).ok())
        .flatten()
}

fn shown(ms: i64, format: &str) -> String {
    local(ms)
        .and_then(|date| date.format(format).ok())
        .map_or_else(|| "Unknown date".into(), |text| text.to_string())
}

pub fn timestamp(ms: i64) -> String {
    shown(ms, "%Y-%m-%d %H:%M")
}

pub fn clock(ms: i64) -> String {
    shown(ms, "%H:%M")
}

pub fn day(ms: i64) -> String {
    let ago = local(ms)
        .zip(gtk::glib::DateTime::now_local().ok())
        .map(|(then, now)| {
            let start = |date: &gtk::glib::DateTime| date.ymd();
            if start(&then) == start(&now) {
                Some("Today")
            } else if now
                .add_days(-1)
                .is_ok_and(|day| start(&then) == start(&day))
            {
                Some("Yesterday")
            } else {
                None
            }
        });
    match ago.flatten() {
        Some(name) => name.into(),
        None => shown(ms, "%A, %Y-%m-%d"),
    }
}

pub fn heading(ms: i64) -> String {
    format!("{} {}", day(ms), clock(ms))
}

pub fn day_heading(row: &gtk::ListBoxRow, before: Option<&gtk::ListBoxRow>) {
    let day = row.widget_name();
    if before.is_some_and(|before| before.widget_name() == day) {
        row.set_header(gtk::Widget::NONE);
    } else {
        row.set_header(Some(&super::widgets::label(&day, "koett-day")));
    }
}
