use gtk4::{self as gtk, prelude::*};
use std::sync::mpsc::Sender;

/// State follows the engine while no Settings window exists.
pub(super) struct ModelsPanel {
    actions: Sender<super::TrayAction>,
    state: ModelsView,
    current: std::cell::RefCell<Option<ModelsView>>,
}

impl ModelsPanel {
    pub fn new(actions: Sender<super::TrayAction>) -> Self {
        Self {
            state: ModelsView::new(actions.clone()),
            actions,
            current: Default::default(),
        }
    }
    pub fn build(&self) -> gtk::Box {
        let view = ModelsView::new(self.actions.clone());
        view.copy_from(&self.state);
        let root = view.root.clone();
        *self.current.borrow_mut() = Some(view);
        root
    }
    pub fn active(&self, name: &str) {
        self.state.active(name);
        if let Some(view) = self.current.borrow().as_ref() {
            view.active(name);
        }
    }
    pub fn update(&self, message: &str) {
        self.state.update(message);
        if let Some(view) = self.current.borrow().as_ref() {
            view.update(message);
        }
    }
}

struct ModelsView {
    root: gtk::Box,
    active: gtk::Label,
    status: gtk::Label,
    progress: gtk::ProgressBar,
    notice: gtk::Label,
    choices: Vec<gtk::Button>,
    cancel: gtk::Button,
    selected: std::cell::Cell<Option<crate::model::LocalModel>>,
    ready: std::cell::Cell<bool>,
    switching: std::cell::Cell<bool>,
}

impl ModelsView {
    pub fn new(actions: Sender<super::TrayAction>) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let active = gtk::Label::new(Some("Loading active model…"));
        active.set_wrap(true);
        active.set_xalign(0.0);
        active.add_css_class("koett-setting-help");
        let mut choices = Vec::new();
        for model in crate::model::LocalModel::ALL {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row.add_css_class("koett-setting-row");
            let label = gtk::Label::new(Some(model.label()));
            label.set_xalign(0.0);
            label.set_wrap(true);
            label.set_hexpand(true);
            let button = gtk::Button::with_label("Use");
            button.set_valign(gtk::Align::Center);
            super::menu::set_accessible_label(
                button.upcast_ref(),
                &format!("Use {}", model.label()),
            );
            row.append(&label);
            row.append(&button);
            let sender = actions.clone();
            button.connect_clicked(move |_| {
                let _ = sender.send(super::TrayAction::SwitchModel(model));
            });
            root.append(&row);
            choices.push(button);
        }
        root.append(&active);
        let status = gtk::Label::new(None);
        status.set_wrap(true);
        status.set_xalign(0.0);
        status.set_visible(false);
        status.connect_label_notify(|status| status.set_visible(!status.text().is_empty()));
        let progress = gtk::ProgressBar::new();
        progress.set_show_text(true);
        progress.set_visible(false);
        super::menu::set_accessible_label(progress.upcast_ref(), "Model download progress");
        let notice = gtk::Label::new(None);
        notice.set_wrap(true);
        notice.set_xalign(0.0);
        notice.add_css_class("error");
        notice.set_visible(false);
        notice.connect_label_notify(|notice| notice.set_visible(!notice.text().is_empty()));
        let cancel = gtk::Button::with_label("Cancel model setup");
        cancel.set_halign(gtk::Align::Start);
        cancel.set_visible(false);
        cancel.connect_clicked(|_| {
            crate::model::SWITCH_CANCELLED.store(true, std::sync::atomic::Ordering::Release)
        });
        for widget in [
            status.upcast_ref::<gtk::Widget>(),
            progress.upcast_ref(),
            notice.upcast_ref(),
            cancel.upcast_ref(),
        ] {
            root.append(widget);
        }
        let details = gtk::Expander::new(Some("Downloads and licenses"));
        let links = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let sizes = gtk::Label::new(Some(
            "Cohere 2.0 2.35 GB · Cohere Nano 528 MB · v3 488 MB · 110M 105 MB · Nemotron 464 MB",
        ));
        sizes.set_wrap(true);
        sizes.set_xalign(0.0);
        sizes.add_css_class("koett-setting-help");
        links.append(&sizes);
        for (url, label) in [
            (
                "https://huggingface.co/CohereLabs/cohere-transcribe-2.0",
                "Cohere Labs · Transcribe 2.0 · Apache 2.0",
            ),
            (
                "https://k2-fsa.github.io/sherpa/onnx/pretrained_models/offline-transducer/nemo-transducer-models.html",
                "NVIDIA · sherpa-onnx · CC BY 4.0",
            ),
            (
                "https://huggingface.co/nvidia/nemotron-speech-streaming-en-0.6b",
                "Nemotron · NVIDIA Open Model License",
            ),
        ] {
            let link = gtk::LinkButton::with_label(url, label);
            link.set_halign(gtk::Align::Start);
            if let Some(label) = link.child().and_downcast::<gtk::Label>() {
                label.set_wrap(true);
            }
            links.append(&link);
        }
        details.set_child(Some(&links));
        root.append(&details);
        Self {
            root,
            active,
            status,
            progress,
            notice,
            choices,
            cancel,
            selected: Default::default(),
            ready: Default::default(),
            switching: Default::default(),
        }
    }
    fn copy_from(&self, other: &Self) {
        self.active.set_text(&other.active.text());
        self.active
            .set_tooltip_text(other.active.tooltip_text().as_deref());
        self.status.set_text(&other.status.text());
        self.notice.set_text(&other.notice.text());
        self.progress.set_visible(other.progress.is_visible());
        self.progress.set_fraction(other.progress.fraction());
        self.progress.set_text(other.progress.text().as_deref());
        self.cancel.set_visible(other.cancel.is_visible());
        self.selected.set(other.selected.get());
        self.ready.set(other.ready.get());
        self.switching.set(other.switching.get());
        self.refresh_choices();
    }
    pub fn active(&self, name: &str) {
        let label = if name.starts_with("sherpa-onnx-nemotron-speech-streaming") {
            "Nemotron 0.6B · 560 ms · Experimental"
        } else if name == "cohere-transcribe-2.0-q8" {
            crate::model::LocalModel::CohereTranscribe2.label()
        } else if name == "cohere-transcribe-2.0-nano-q8" {
            crate::model::LocalModel::CohereTranscribe2Nano.label()
        } else if name == "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8" {
            crate::model::LocalModel::ParakeetV3.label()
        } else if name == crate::paths::DEFAULT_MODEL_ID {
            "Parakeet 110M · CTC int8"
        } else {
            name
        };
        self.active.set_text(&format!("Active: {label}"));
        self.active.set_tooltip_text(Some(name));
        self.selected
            .set(crate::model::LocalModel::ALL.into_iter().find(|model| {
                model
                    .directory()
                    .ok()
                    .and_then(|path| {
                        path.file_name()
                            .map(|value| value.to_string_lossy().into_owned())
                    })
                    .as_deref()
                    == Some(name)
            }));
        self.refresh_choices();
    }
    fn refresh_choices(&self) {
        for (button, model) in self.choices.iter().zip(crate::model::LocalModel::ALL) {
            let selected = self.selected.get() == Some(model);
            let label = if selected {
                "Selected"
            } else if model.directory().is_ok_and(|path| path.is_dir()) {
                "Use"
            } else {
                "Download"
            };
            button.set_label(label);
            super::menu::set_accessible_label(
                button.upcast_ref(),
                &format!("{label} {}", model.label()),
            );
            button.set_sensitive(self.ready.get() && !selected);
        }
    }
    pub fn update(&self, message: &str) {
        let about_models = message.to_ascii_lowercase().contains("model");
        if let Some(notice) = message.strip_prefix("@notice:") {
            if let Some(notice) = notice.strip_prefix("@model-notice:") {
                self.notice.set_text(notice);
            }
            return;
        }
        if message == "Starting…" {
            self.notice.set_text("");
        }
        self.switching
            .set(about_models && !message.contains("S1-mini"));
        let percent = message
            .strip_prefix("Downloading model… ")
            .and_then(|value| value.strip_suffix('%'))
            .and_then(|value| value.parse::<u32>().ok());
        self.progress.set_visible(percent.is_some());
        if let Some(percent) = percent {
            self.progress
                .set_fraction(f64::from(percent.min(100)) / 100.0);
            self.progress.set_text(Some(&format!("{percent}%")));
            self.status.set_text("Downloading model…");
        } else if self.switching.get() {
            self.status.set_text(message);
        } else {
            self.status.set_text("");
        }
        self.ready.set(message == "Ready");
        self.refresh_choices();
        self.cancel.set_visible(self.switching.get());
    }
}
