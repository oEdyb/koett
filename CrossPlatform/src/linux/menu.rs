use gtk4::{self as gtk, glib::translate::ToGlibPtr, prelude::*};

// Present in GTK 4.6; gtk-rs 0.11 gates its Accessible wrappers on 4.10.
// https://gitlab.gnome.org/GNOME/gtk/-/blob/4.6.9/gtk/gtkaccessible.h
unsafe extern "C" {
    fn gtk_accessible_reset_relation(
        accessible: *mut gtk::ffi::GtkAccessible,
        relation: gtk::ffi::GtkAccessibleRelation,
    );
    fn gtk_accessible_update_property_value(
        accessible: *mut gtk::ffi::GtkAccessible,
        count: i32,
        properties: *mut gtk::ffi::GtkAccessibleProperty,
        values: *const gtk::glib::gobject_ffi::GValue,
    );
}

pub(super) struct RecordingAction {
    pub label: &'static str,
    pub enabled: bool,
}

pub(super) fn recording_action(status: &str) -> RecordingAction {
    let (label, enabled) = if status.starts_with("Recording") {
        ("Stop", true)
    } else if status == "Ready" {
        ("Record", true)
    } else if status.starts_with("Error:") {
        ("Retry", true)
    } else if status.starts_with("Transcribing") {
        ("Transcribing…", false)
    } else {
        ("Starting…", false)
    };
    RecordingAction { label, enabled }
}

pub(super) fn is_control_message(message: &str) -> bool {
    message.starts_with('@')
}

#[cfg_attr(not(feature = "ask"), allow(clippy::single_element_loop))]
pub(super) fn button() -> gtk::MenuButton {
    let model = gtk::gio::Menu::new();
    for items in [
        #[cfg(feature = "ask")]
        &[("Ask", "app.ask"), ("Cancel ask", "app.cancel-ask")][..],
        &[
            ("Transcribe a file or link…", "app.media-manual"),
            ("Copy last transcript", "app.copy-last"),
            ("Paste last transcript", "app.paste-last"),
        ][..],
    ] {
        model.append_section(None, &menu(items));
    }
    let more = gtk::gio::Menu::new();
    more.append_submenu(
        Some("Recovery"),
        &menu(&[
            ("Copy unsaved transcripts", "app.copy-unsaved"),
            ("Save them again", "app.retry-unsaved"),
            ("Recovery status", "app.recovery-status"),
            ("Media transcripts…", "app.media-transcripts"),
            ("Failed transcripts…", "app.failed-transcripts"),
            ("Failed recordings…", "app.failed-recordings"),
        ]),
    );
    model.append_section(None, &more);
    model.append_section(None, &menu(&[("Quit Koett", "app.quit")]));
    let button = gtk::MenuButton::builder().menu_model(&model).build();
    button.set_child(Some(&super::app::icons::icon(
        super::app::icons::Icon::More,
        18,
    )));
    button.add_css_class("koett-plain");
    button.set_tooltip_text(Some("Menu"));
    set_accessible_label(button.upcast_ref(), "Menu");
    if let Some(popover) = button.popover() {
        popover.set_halign(gtk::Align::End);
        popover.set_property("has-arrow", false);
        popover.connect_map(|popover| {
            let popover = popover.downgrade();
            gtk::glib::idle_add_local_once(move || {
                if let Some(popover) = popover.upgrade() {
                    name_menu_items(popover.upcast_ref());
                }
            });
        });
    }
    button
}

fn menu(items: &[(&str, &str)]) -> gtk::gio::Menu {
    let menu = gtk::gio::Menu::new();
    for (label, action) in items {
        menu.append(Some(label), Some(action));
    }
    menu
}

fn name_menu_items(widget: &gtk::Widget) {
    if widget.property::<gtk::AccessibleRole>("accessible-role") == gtk::AccessibleRole::MenuItem
        && let Some(label) = menu_label(widget)
    {
        set_accessible_label(widget, &label);
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        name_menu_items(&widget);
        child = widget.next_sibling();
    }
}

pub(super) fn set_accessible_label(widget: &gtk::Widget, label: &str) {
    let mut property = gtk::ffi::GTK_ACCESSIBLE_PROPERTY_LABEL;
    let value = label.to_value();
    unsafe {
        gtk_accessible_reset_relation(
            widget.as_ptr().cast(),
            gtk::ffi::GTK_ACCESSIBLE_RELATION_LABELLED_BY,
        );
        gtk_accessible_update_property_value(
            widget.as_ptr().cast(),
            1,
            &raw mut property,
            value.to_glib_none().0,
        );
    }
}

fn menu_label(widget: &gtk::Widget) -> Option<gtk::glib::GString> {
    if let Some(label) = widget.downcast_ref::<gtk::Label>() {
        return Some(label.label());
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if let Some(label) = menu_label(&widget) {
            return Some(label);
        }
        child = widget.next_sibling();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_actions_match_phase_and_block_busy_capture() {
        for (status, label, enabled) in [
            ("Ready", "Record", true),
            ("Recording…", "Stop", true),
            ("Error: microphone unavailable", "Retry", true),
            ("Starting…", "Starting…", false),
            ("Downloading model… 40%", "Starting…", false),
            ("Loading model…", "Starting…", false),
            ("Transcribing…", "Transcribing…", false),
        ] {
            let action = recording_action(status);
            assert_eq!((action.label, action.enabled), (label, enabled), "{status}");
        }
    }
}
