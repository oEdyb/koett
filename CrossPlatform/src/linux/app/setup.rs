//! The first time Koett opens: a model, a microphone, a shortcut, one try.
use super::clamp;
use super::icons::{Icon, icon};
use super::models::{self, ModelRow};
use super::pages::{Context, dictation, general, shortcuts};
use super::widgets::{Saver, label};
use crate::linux::TrayAction;
use crate::model::LocalModel;
use crate::runtime::first_model;
use crate::settings::Settings;
use gtk4::{self as gtk, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::Sender;

const STEPS: [&str; 4] = ["model", "microphone", "shortcut", "try"];

pub struct Setup {
    pub root: gtk::Box,
    steps: gtk::Stack,
    at: Cell<usize>,
    first: usize,
    back: gtk::Button,
    next: gtk::Button,
    picked: Cell<LocalModel>,
    record: gtk::Button,
    heard: gtk::Label,
    done: Rc<dyn Fn()>,
    context: Context,
}

/// Whether there is still no model, so the first step must ask.
fn needs_model() -> bool {
    first_model::waiting()
        || Settings::load().is_ok_and(|settings| {
            first_model::nothing_installed(&settings)
                && settings.selected_model == LocalModel::default()
        })
}

impl Setup {
    pub fn new(context: &Context, actions: &Sender<TrayAction>, done: Rc<dyn Fn()>) -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("koett-setup");
        let bar = gtk::HeaderBar::new();
        bar.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        root.append(&bar);
        let steps = gtk::Stack::new();
        steps.set_vexpand(true);
        steps.set_vhomogeneous(true);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.append(&steps);
        let record = gtk::Button::with_label("Record");
        let heard = label("", "koett-heard");
        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        footer.add_css_class("koett-setup-footer");
        let back = gtk::Button::with_label("Back");
        back.add_css_class("koett-plain");
        let next = gtk::Button::with_label("Continue");
        next.add_css_class("koett-primary");
        footer.append(&back);
        footer.append(&download(context));
        footer.append(&next);
        body.append(&footer);
        let framed = clamp(&body, 560);
        framed.set_vexpand(true);
        root.append(&framed);
        let first = usize::from(!needs_model());
        let setup = Rc::new(Self {
            root,
            steps,
            at: Cell::new(first),
            first,
            back: back.clone(),
            next: next.clone(),
            picked: Cell::new(models::recommended()),
            record,
            heard,
            done,
            context: context.clone(),
        });
        setup.build(actions);
        back.connect_clicked({
            let setup = Rc::downgrade(&setup);
            move |_| {
                if let Some(setup) = setup.upgrade() {
                    setup.show(setup.at.get().saturating_sub(1).max(setup.first));
                }
            }
        });
        next.connect_clicked({
            let setup = Rc::downgrade(&setup);
            move |_| {
                if let Some(setup) = setup.upgrade() {
                    setup.forward();
                }
            }
        });
        setup.show(first);
        setup
    }

    fn page(&self, name: &str, title: &str) -> gtk::Box {
        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        page.add_css_class("koett-setup-page");
        page.set_valign(gtk::Align::Center);
        page.append(&label(title, "koett-setup-title"));
        let scroll = gtk::ScrolledWindow::builder()
            .child(&page)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        self.steps.add_named(&scroll, Some(name));
        page
    }

    fn build(self: &Rc<Self>, actions: &Sender<TrayAction>) {
        let settings = Settings::load().unwrap_or_default();
        self.models(&self.page("model", "Pick a speech model"));
        let page = self.page("microphone", "Say something");
        let saver = Saver::new(&page, self.context.saved.clone());
        dictation::microphone(&page, &saver, &settings);
        let page = self.page("shortcut", "Your shortcut");
        let saver = Saver::new(&page, self.context.saved.clone());
        shortcuts::rows(&page, &saver, &settings, 1);
        let page = self.page("try", "Try it");
        let saver = Saver::new(&page, self.context.saved.clone());
        self.record.add_css_class("koett-record");
        self.record.set_halign(gtk::Align::Start);
        self.record.connect_clicked({
            let actions = actions.clone();
            move |_| {
                let _ = actions.send(TrayAction::Toggle);
            }
        });
        self.heard.set_selectable(true);
        self.heard.set_visible(false);
        page.append(&self.record);
        page.append(&self.heard);
        general::start_at_login(&page, &saver, &settings);
    }

    fn models(self: &Rc<Self>, page: &gtk::Box) {
        let rows: Rc<RefCell<Vec<ModelRow>>> = Rc::default();
        for model in models::offered() {
            let row = ModelRow::new(model);
            row.mark(model == self.picked.get());
            page.append(&row.root);
            row.button.connect_clicked({
                let setup = Rc::downgrade(self);
                let rows = Rc::downgrade(&rows);
                move |_| {
                    if let (Some(setup), Some(rows)) = (setup.upgrade(), rows.upgrade()) {
                        setup.picked.set(model);
                        for row in rows.borrow().iter() {
                            row.mark(row.model == model);
                        }
                    }
                }
            });
            rows.borrow_mut().push(row);
        }
        let problem = label("", "error");
        problem.set_visible(false);
        page.append(&problem);
        let setup = Rc::downgrade(self);
        let asked = Cell::new(true);
        self.context.models.watch(move |state| {
            let _keep = &rows;
            let Some(setup) = setup.upgrade() else {
                return false;
            };
            problem.set_text(&state.error);
            problem.set_visible(!state.error.is_empty());
            let again = state.choosing && !asked.replace(state.choosing);
            if again {
                setup.show(0);
            }
            true
        });
    }

    fn forward(&self) {
        let at = self.at.get();
        if STEPS[at] == "model" {
            self.context.models.choose(self.picked.get());
        }
        if at + 1 < STEPS.len() {
            self.show(at + 1);
        } else {
            (self.done)();
        }
    }

    fn show(&self, at: usize) {
        self.at.set(at);
        self.steps.set_visible_child_name(STEPS[at]);
        self.back.set_visible(at > self.first);
        self.next.set_label(match STEPS[at] {
            "model" => "Download",
            "try" => "Done",
            _ => "Continue",
        });
    }

    pub fn completed(&self, text: &str) {
        self.heard.set_text(text);
        self.heard.set_visible(!text.is_empty());
    }

    pub fn set_record(&self, text: &str, enabled: bool) {
        self.record.set_label(text);
        self.record.set_sensitive(enabled);
    }
}

/// How far the model is, beside the buttons on every step.
fn download(context: &Context) -> gtk::Box {
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 6);
    outer.set_hexpand(true);
    outer.set_valign(gtk::Align::Center);
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let mark = icon(Icon::Check, 16);
    let text = label("", "koett-quiet");
    line.append(&mark);
    line.append(&text);
    let progress = gtk::ProgressBar::new();
    outer.append(&line);
    outer.append(&progress);
    crate::linux::menu::set_accessible_label(progress.upcast_ref(), "Model download");
    let anchor = outer.downgrade();
    context.models.watch(move |state| {
        if anchor.upgrade().is_none() {
            return false;
        }
        let working = !state.phase.is_empty();
        line.set_visible(working || state.ready);
        mark.set_visible(state.ready);
        progress.set_visible(working);
        text.set_text(&match (state.ready, state.percent, state.target) {
            (true, _, _) => "Model ready".to_string(),
            (_, Some(percent), Some(model)) => {
                format!("Downloading {} {percent}%", models::name(model))
            }
            _ => "Getting the model ready…".to_string(),
        });
        match state.percent {
            Some(percent) => progress.set_fraction(f64::from(percent.min(100)) / 100.0),
            None => progress.pulse(),
        }
        true
    });
    outer
}
