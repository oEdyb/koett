//! The settings pages. Each is built fresh from the saved settings when opened.
pub mod dictation;
mod drawing;
pub mod general;
pub mod shortcuts;

use super::icons::Icon;
use super::models::ModelsPanel;
use super::widgets::{Saver, column, group, label};
use crate::linux::formatting_view::FormattingPanel;
use crate::settings::Settings;
use gtk4::{self as gtk, prelude::*};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Page {
    History,
    Words,
    Dictation,
    Model,
    Shortcuts,
    Drawing,
    General,
    #[cfg(feature = "ask")]
    Ask,
}

impl Page {
    pub const ALL: &'static [Self] = &[
        Self::History,
        Self::Words,
        Self::Dictation,
        Self::Model,
        Self::Shortcuts,
        Self::Drawing,
        Self::General,
        #[cfg(feature = "ask")]
        Self::Ask,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::History => "History",
            Self::Words => "Words",
            Self::Dictation => "Dictation",
            Self::Model => "Model",
            Self::Shortcuts => "Shortcuts",
            Self::Drawing => "Drawing",
            Self::General => "General",
            #[cfg(feature = "ask")]
            Self::Ask => "Ask",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::History => Icon::History,
            Self::Words => Icon::Words,
            Self::Dictation => Icon::Microphone,
            Self::Model => Icon::Model,
            Self::Shortcuts => Icon::Keyboard,
            Self::Drawing => Icon::Pen,
            Self::General => Icon::Sliders,
            #[cfg(feature = "ask")]
            Self::Ask => Icon::Screen,
        }
    }
}

#[derive(Clone)]
pub struct Context {
    pub window: gtk::ApplicationWindow,
    pub models: Rc<ModelsPanel>,
    pub formatting: Rc<FormattingPanel>,
    pub saved: Rc<dyn Fn(&Settings)>,
}

pub fn build(page: Page, context: &Context) -> gtk::Widget {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    match Settings::load() {
        Ok(settings) => {
            let saver = Saver::new(&content, context.saved.clone());
            match page {
                Page::History => {}
                Page::Words => {
                    super::words::build(&content, &context.window, &saver, &settings);
                }
                Page::Dictation => dictation::build(&content, &saver, &settings),
                Page::Model => {
                    context.models.build(&group(&content, ""));
                    if super::super::formatting_view::available() {
                        group(&content, "Formatting").append(&context.formatting.build());
                    }
                }
                Page::Shortcuts => shortcuts::build(&content, &saver, &settings),
                Page::Drawing => drawing::build(&content, &saver, &settings),
                Page::General => general::build(&content, &saver, &settings),
                #[cfg(feature = "ask")]
                Page::Ask => super::super::ask_settings::build(&group(&content, "")),
            }
        }
        Err(error) => content.append(&label(&error, "error")),
    }
    column(&content, page.title()).upcast()
}
