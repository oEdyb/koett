//! Main-window routing; specialized GTK dialogs keep their own presentation paths.
use super::rune_window::{self, Page as RunePage};
use crate::linux::app::{pages::Page, shell::Shell};
use gtk4 as gtk;
use std::rc::Rc;

pub(super) fn open(
    shell: &Rc<Shell>,
    window: &gtk::ApplicationWindow,
    page: Page,
    token: Option<&str>,
) {
    let rune_page = match page {
        Page::History => RunePage::Today,
        Page::Dictation => RunePage::Dictation,
        Page::General => RunePage::General,
        Page::Words => RunePage::Words,
        Page::Model => RunePage::Model,
        _ => {
            gtk(shell, window, page, token);
            return;
        }
    };
    let fallback = {
        let (shell, window, token) = (shell.clone(), window.clone(), token.map(str::to_owned));
        move || gtk(&shell, &window, page, token.as_deref())
    };
    if !rune_window::open(rune_page, token, fallback) {
        gtk(shell, window, page, token);
    }
}

fn gtk(shell: &Rc<Shell>, window: &gtk::ApplicationWindow, page: Page, token: Option<&str>) {
    use gtk::prelude::*;
    if page == Page::History {
        shell.history.refresh();
    }
    shell.open(page);
    super::present(window.upcast_ref(), token);
    if page == Page::History {
        shell.first_run();
    }
}
