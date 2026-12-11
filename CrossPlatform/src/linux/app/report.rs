//! The floating feedback button: a short message that becomes a GitHub issue.
use super::icons::{Icon, icon};
use super::widgets::label;
use crate::settings::Settings;
use gtk4::{self as gtk, prelude::*};

pub const REPOSITORY: &str = "https://github.com/oEdyb/koett";
const NEW_ISSUE: &str = "https://github.com/oEdyb/koett/issues/new";
const TITLE_LIMIT: usize = 80;

pub fn button() -> gtk::MenuButton {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let text = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .build();
    text.add_css_class("koett-field");
    text.set_size_request(320, -1);
    crate::linux::menu::set_accessible_label(text.upcast_ref(), "Feedback");
    let scroll = gtk::ScrolledWindow::builder()
        .child(&text)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(130)
        .build();
    let heading = label("What should be better?", "koett-strong");
    let error = label("", "error");
    error.set_visible(false);
    let post = gtk::Button::with_label("Post on GitHub");
    post.add_css_class("koett-primary");
    post.set_halign(gtk::Align::End);
    post.set_sensitive(false);
    body.append(&heading);
    body.append(&scroll);
    body.append(&error);
    body.append(&post);
    let popover = gtk::Popover::new();
    popover.add_css_class("koett-feedback-panel");
    popover.set_child(Some(&body));
    popover.set_position(gtk::PositionType::Top);
    popover.set_halign(gtk::Align::End);
    popover.set_has_arrow(false);
    popover.set_offset(0, -8);
    let button = gtk::MenuButton::new();
    button.add_css_class("koett-feedback");
    button.set_child(Some(&icon(Icon::Bug, 26)));
    button.set_popover(Some(&popover));
    button.set_halign(gtk::Align::End);
    button.set_valign(gtk::Align::End);
    button.set_tooltip_text(Some("Feedback"));
    crate::linux::menu::set_accessible_label(button.upcast_ref(), "Feedback");
    popover.connect_map({
        let text = text.clone();
        move |_| {
            text.grab_focus();
        }
    });
    text.buffer().connect_changed({
        let post = post.clone();
        move |buffer| post.set_sensitive(!content(buffer).trim().is_empty())
    });
    post.connect_clicked(move |_| {
        let link = match issue(&content(&text.buffer()), &about()) {
            Ok(link) => link,
            Err(message) => {
                error.set_text(&message);
                error.set_visible(true);
                return;
            }
        };
        let (error, popover) = (error.clone(), popover.clone());
        let buffer = text.buffer();
        gtk::gio::AppInfo::launch_default_for_uri_async(
            &link,
            gtk::gio::AppLaunchContext::NONE,
            gtk::gio::Cancellable::NONE,
            move |opened| match opened {
                Ok(()) => {
                    error.set_visible(false);
                    buffer.set_text("");
                    popover.popdown();
                }
                Err(problem) => {
                    error.set_text(&format!("Could not open your browser: {problem}"));
                    error.set_visible(true);
                }
            },
        );
    });
    button
}

fn content(buffer: &gtk::TextBuffer) -> String {
    buffer
        .text(&buffer.start_iter(), &buffer.end_iter(), false)
        .to_string()
}

/// What we need to reproduce a problem. Never anything the user said or recorded.
fn about() -> String {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "unknown desktop".into());
    let session = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        "Wayland"
    } else {
        "X11"
    };
    let model = Settings::load()
        .map(|settings| settings.selected_model.id())
        .unwrap_or("unknown model");
    format!(
        "Koett {} on {desktop}, {session}, {model}",
        env!("CARGO_PKG_VERSION")
    )
}

fn issue(text: &str, about: &str) -> Result<String, String> {
    let text = text.trim();
    let first = text.lines().next().unwrap_or_default();
    let mut title: String = first.chars().take(TITLE_LIMIT).collect();
    if title.len() < first.len() {
        title.push('…');
    }
    url::Url::parse_with_params(
        NEW_ISSUE,
        [
            ("title", title.as_str()),
            ("body", &format!("{text}\n\n{about}")),
        ],
    )
    .map(String::from)
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_carries_the_whole_message_and_a_short_title() {
        let long = "å".repeat(200);
        let link = url::Url::parse(&issue(&format!("{long}\nmore"), "Koett 1").unwrap()).unwrap();
        let fields: std::collections::HashMap<_, _> = link.query_pairs().into_owned().collect();
        assert_eq!(fields["title"].chars().count(), TITLE_LIMIT + 1);
        assert_eq!(fields["body"], format!("{long}\nmore\n\nKoett 1"));
        assert!(link.as_str().starts_with(NEW_ISSUE));
    }
}
