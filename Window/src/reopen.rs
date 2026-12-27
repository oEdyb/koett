//! Reuse the running window when the launcher or tray asks to open a page.
use std::io::BufRead;

use crate::{Page, State, Tab};

#[derive(serde::Deserialize)]
struct Request {
    page: String,
    token: Option<String>,
}

pub fn listen(app: rune::AppHandle<State>) {
    if std::env::var("KOETT_REOPEN").as_deref() != Ok("1") {
        return;
    }
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let Ok(request) = serde_json::from_str::<Request>(&line) else {
                continue;
            };
            app.update(move |s, _| s.request_page(&request.page));
            if let Some(token) = request.token.filter(|token| !token.is_empty()) {
                app.activate(token);
            } else {
                app.open();
            }
        }
    });
}

impl State {
    pub(super) fn request_page(&mut self, page: &str) {
        // Restore the window without dismissing a correction, report or unfinished word.
        if self.panel.is_some()
            || (self.page == Page::Words
                && (self.editing.is_some()
                    || !self.word_term.text.is_empty()
                    || !self.word_heard.text.is_empty()))
        {
            return;
        }
        let setup = self.needs_picker();
        let tab = match page {
            "today" if !setup => return self.open_page(Page::Today),
            "words" => return self.open_page(Page::Words),
            "today" | "model" => Tab::Model,
            "settings" if setup => Tab::Model,
            "settings" => Tab::Look,
            "dictation" => Tab::Dictation,
            "general" => Tab::General,
            _ => return,
        };
        self.open_page(Page::Settings);
        self.tab = tab;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Setup;

    #[test]
    fn reopen_keeps_setup_and_routes_explicit_requests() {
        let mut s = State::new();
        s.setup = Setup::Needed;
        s.request_page("today");
        assert_eq!((s.page.clone(), s.tab), (Page::Settings, Tab::Model));
        s.setup = Setup::Done;
        for (page, tab) in [
            ("general", Tab::General),
            ("model", Tab::Model),
            ("dictation", Tab::Dictation),
        ] {
            s.request_page(page);
            assert_eq!((s.page.clone(), s.tab), (Page::Settings, tab));
        }
        s.request_page("today");
        assert_eq!(s.page, Page::Today);
        let request: Request = serde_json::from_str(r#"{"page":"words","token":null}"#).unwrap();
        s.request_page(&request.page);
        assert_eq!(s.page, Page::Words);
    }

    #[test]
    fn reopen_preserves_edits() {
        let mut s = State::new();
        s.request_page("words");
        s.word_term = rune::TextEdit::new("unfinished");
        s.request_page("model");
        assert_eq!(s.page, Page::Words);
        assert_eq!(s.word_term.text, "unfinished");
        s.stop_editing();
        s.panel = Some(crate::Panel::Fix);
        s.request_page("model");
        assert_eq!(s.panel, Some(crate::Panel::Fix));
        assert_eq!(s.page, Page::Words);
    }
}
