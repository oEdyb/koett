//! Which speech models Koett offers, and how far a download has come.
use super::icons::{Icon, icon};
use super::widgets::{disclosure, label};
use crate::linux::TrayAction;
use crate::model::LocalModel;
use crate::runtime::first_model;
use gtk4::{self as gtk, prelude::*};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::Sender;

#[derive(Clone, Default)]
pub struct State {
    pub selected: Option<LocalModel>,
    pub target: Option<LocalModel>,
    pub ready: bool,
    pub choosing: bool,
    pub phase: String,
    pub percent: Option<u32>,
    pub error: String,
}

impl State {
    fn read(&mut self, message: &str) {
        if let Some(notice) = message.strip_prefix("@notice:") {
            if notice == first_model::CHOOSE {
                self.choosing = true;
                self.target = None;
                self.phase.clear();
            } else if let Some(error) = notice.strip_prefix("@model-notice:") {
                self.error = error.to_string();
            }
            return;
        }
        self.ready = message == "Ready";
        self.percent = message
            .strip_prefix("Downloading model… ")
            .and_then(|value| value.strip_suffix('%'))
            .and_then(|value| value.parse().ok());
        if message.to_ascii_lowercase().contains("model") && !message.contains("S1-mini") {
            self.phase = message.to_string();
            self.choosing = false;
            if self.target.is_none() {
                self.target = crate::settings::Settings::load()
                    .ok()
                    .map(|settings| settings.selected_model);
            }
        } else if message != "Starting…" {
            self.phase.clear();
            self.target = None;
        }
    }
}

type Watcher = Box<dyn Fn(&State) -> bool>;

pub struct ModelsPanel {
    actions: Sender<TrayAction>,
    state: RefCell<State>,
    watchers: RefCell<Vec<Watcher>>,
}

impl ModelsPanel {
    pub fn new(actions: Sender<TrayAction>) -> Self {
        Self {
            actions,
            state: RefCell::default(),
            watchers: RefCell::default(),
        }
    }

    /// Calls `watcher` now and on every change until it returns false.
    pub fn watch(&self, watcher: impl Fn(&State) -> bool + 'static) {
        if watcher(&self.state.borrow()) {
            self.watchers.borrow_mut().push(Box::new(watcher));
        }
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state.borrow_mut());
        let state = self.state.borrow().clone();
        let mut watchers = self.watchers.take();
        watchers.retain(|watcher| watcher(&state));
        watchers.append(&mut self.watchers.borrow_mut());
        self.watchers.replace(watchers);
    }

    pub fn update(&self, message: &str) {
        self.change(|state| state.read(message));
    }

    pub fn active(&self, name: &str) {
        let selected = LocalModel::ALL.into_iter().find(|model| {
            model
                .directory()
                .ok()
                .and_then(|path| path.file_name().map(|id| id.to_string_lossy().into_owned()))
                .as_deref()
                == Some(name)
        });
        self.change(|state| state.selected = selected);
    }

    pub fn choose(&self, model: LocalModel) {
        let state = self.state.borrow().clone();
        if state.choosing || first_model::waiting() {
            first_model::choose(model);
        } else if state.ready {
            let _ = self.actions.send(TrayAction::SwitchModel(model));
        } else {
            return;
        }
        self.change(|state| {
            state.target = Some(model);
            state.error.clear();
            state.choosing = false;
        });
    }

    pub fn build(self: &Rc<Self>, page: &gtk::Box) {
        let error = label("", "error");
        let mut rows = Vec::new();
        for model in offered() {
            let row = ModelRow::new(model);
            row.button.connect_clicked({
                let panel = self.clone();
                move |_| panel.choose(model)
            });
            page.append(&row.root);
            rows.push(row);
        }
        page.append(&error);
        let installed: Vec<_> = rows.iter().map(|row| installed(row.model)).collect();
        let installed = RefCell::new(installed);
        let anchor = page.downgrade();
        self.watch(move |state| {
            if anchor.upgrade().is_none() {
                return false;
            }
            error.set_text(&state.error);
            error.set_visible(!state.error.is_empty());
            for (row, installed) in rows.iter().zip(installed.borrow_mut().iter_mut()) {
                if state.ready && !*installed {
                    *installed = self::installed(row.model);
                }
                row.show(state, *installed);
            }
            true
        });
        let licenses = disclosure(page, "Licenses");
        for (url, name) in [
            (
                "https://huggingface.co/CohereLabs/cohere-transcribe-2.0",
                "Cohere Labs, Transcribe 2.0, Apache 2.0",
            ),
            (
                "https://k2-fsa.github.io/sherpa/onnx/pretrained_models/offline-transducer/nemo-transducer-models.html",
                "NVIDIA Parakeet, CC BY 4.0",
            ),
            (
                "https://huggingface.co/nvidia/nemotron-speech-streaming-en-0.6b",
                "NVIDIA Nemotron, NVIDIA Open Model License",
            ),
        ] {
            let link = gtk::LinkButton::with_label(url, name);
            link.set_halign(gtk::Align::Start);
            licenses.append(&link);
        }
    }
}

fn installed(model: LocalModel) -> bool {
    model.directory().is_ok_and(|path| path.is_dir())
}

fn cohere_runs() -> bool {
    crate::transcription::cohere::load_api().is_ok()
}

pub fn recommended() -> LocalModel {
    if cohere_runs() {
        LocalModel::CohereTranscribe2Nano
    } else {
        LocalModel::ParakeetV3
    }
}

pub fn offered() -> Vec<LocalModel> {
    let cohere = cohere_runs();
    [
        LocalModel::CohereTranscribe2Nano,
        LocalModel::CohereTranscribe2,
        LocalModel::ParakeetV3,
        LocalModel::Compact,
        LocalModel::Nemotron,
    ]
    .into_iter()
    .filter(|model| cohere || !model.is_cohere())
    .collect()
}

pub fn name(model: LocalModel) -> &'static str {
    match model {
        LocalModel::CohereTranscribe2Nano => "Cohere Nano",
        LocalModel::CohereTranscribe2 => "Cohere",
        LocalModel::ParakeetV3 => "Parakeet",
        LocalModel::Compact => "Parakeet small",
        LocalModel::Nemotron => "Nemotron",
    }
}

fn facts(model: LocalModel) -> &'static str {
    match model {
        LocalModel::CohereTranscribe2Nano => "14 languages, fast, 528 MB",
        LocalModel::CohereTranscribe2 => "14 languages, most accurate, 2.4 GB",
        LocalModel::ParakeetV3 => "25 languages, 488 MB",
        LocalModel::Compact => "English, 105 MB",
        LocalModel::Nemotron => "English, experimental, 464 MB",
    }
}

pub struct ModelRow {
    pub model: LocalModel,
    pub root: gtk::Box,
    pub button: gtk::Button,
    on: gtk::DrawingArea,
    off: gtk::DrawingArea,
    note: gtk::Label,
    progress: gtk::ProgressBar,
    strip: gtk::Box,
}

impl ModelRow {
    pub fn new(model: LocalModel) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("koett-row");
        root.add_css_class("koett-model");
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        let (on, off) = (icon(Icon::RadioOn, 18), icon(Icon::RadioOff, 18));
        off.add_css_class("koett-quiet");
        line.append(&on);
        line.append(&off);
        let words = gtk::Box::new(gtk::Orientation::Vertical, 2);
        words.set_hexpand(true);
        let title = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        title.append(&label(name(model), "koett-strong"));
        if model == recommended() {
            title.append(&label("Recommended", "koett-quiet"));
        }
        words.append(&title);
        words.append(&label(facts(model), "koett-quiet"));
        line.append(&words);
        let note = label("", "koett-quiet");
        line.append(&note);
        let button = gtk::Button::new();
        button.set_child(Some(&line));
        button.add_css_class("koett-bare");
        let strip = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        strip.add_css_class("koett-progress");
        let progress = gtk::ProgressBar::new();
        progress.set_hexpand(true);
        progress.set_valign(gtk::Align::Center);
        crate::linux::menu::set_accessible_label(progress.upcast_ref(), "Model download");
        let cancel = gtk::Button::with_label("Cancel");
        cancel.connect_clicked(|_| {
            crate::model::SWITCH_CANCELLED.store(true, std::sync::atomic::Ordering::Release)
        });
        strip.append(&progress);
        strip.append(&cancel);
        strip.set_visible(false);
        root.append(&button);
        root.append(&strip);
        Self {
            model,
            root,
            button,
            on,
            off,
            note,
            progress,
            strip,
        }
    }

    pub fn mark(&self, on: bool) {
        self.on.set_visible(on);
        self.off.set_visible(!on);
        let state = if on { ", selected" } else { "" };
        crate::linux::menu::set_accessible_label(
            self.button.upcast_ref(),
            &format!("{}, {}{state}", name(self.model), facts(self.model)),
        );
    }

    fn show(&self, state: &State, installed: bool) {
        let working = state.target == Some(self.model) && !state.phase.is_empty();
        let selected = state.selected == Some(self.model);
        self.mark(if state.target.is_some() {
            state.target == Some(self.model)
        } else {
            selected
        });
        self.button
            .set_sensitive(selected || state.ready || state.choosing);
        self.button.set_can_target(!selected);
        self.note.set_text(&match (working, state.percent) {
            (true, Some(percent)) => format!("{percent}%"),
            (true, None) => "Getting ready…".into(),
            _ if installed => String::new(),
            _ => "Download".into(),
        });
        self.strip.set_visible(working);
        match state.percent {
            Some(percent) => self
                .progress
                .set_fraction(f64::from(percent.min(100)) / 100.0),
            None if working => self.progress.pulse(),
            None => {}
        }
    }
}
