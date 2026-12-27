//! Koett's window.

mod days;
mod engine;
mod files;
mod history;
mod home;
mod icons;
mod look;
mod paint;
mod palette;
mod picture;
mod pill;
mod reopen;
mod scene;
mod settings;
mod shell;
mod spelling;
mod swell;
mod terrain;
mod topics;
mod transcribed;
mod words;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use engine::{Ask, Engine, News};
use history::{Day, History, Now, Sentence};
use palette::{Moment, Weather};
use rune::{App, AppSpec, FileDialogOptions, TextEdit, Tx, Waker, WindowOptions};
use scene::{BACKDROP, Scene, Stage, Style};
use serde_json::{Map, Value};
use settings::Tab;
use terrain::Noise2;
use topics::Topics;
use words::Word;

#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Today,
    Past(Day),
    Days,
    Words,
    Settings,
}

impl Page {
    fn name(&self) -> &str {
        match self {
            Page::Today => "today",
            Page::Past(day) => &day.date,
            Page::Days => "days",
            Page::Words => "words",
            Page::Settings => "settings",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Report,
    Fix,
    Retry,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RetryModel {
    pub id: String,
    pub label: String,
    pub model_name: String,
    pub installed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RetryVersion {
    pub id: i64,
    pub model: String,
    pub text: String,
    pub asr_ms: i64,
    pub created_at_ms: i64,
}

#[derive(Clone, Debug, Default)]
pub struct RetryState {
    pub id: String,
    pub current_model: String,
    pub current_text: String,
    pub has_audio: bool,
    pub loading: bool,
    pub busy: bool,
    pub problem: Option<String>,
    pub models: Vec<RetryModel>,
    pub versions: Vec<RetryVersion>,
}

/// A short message at the bottom. A deleted sentence waits here until it is too late to undo.
pub struct Note {
    text: String,
    deleted: Option<String>,
    until: f64,
}

/// What only this window remembers.
pub struct Prefs {
    style: Style,
    pill: Style,
    /// How the full pill draws the sound.
    wave: pill::Wave,
    light_days: bool,
}

impl Prefs {
    fn load() -> Self {
        let all = files::load(files::WINDOW).unwrap_or_default();
        let style = shell::saved_style(&all, "look");
        Prefs {
            style,
            pill: shell::saved_style(&all, "pill"),
            wave: pill::Wave::saved(&all),
            light_days: all
                .get("light_days")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        }
    }
}

pub struct State {
    scene: Rc<RefCell<Scene>>,
    engine: Engine,
    now: Now,
    page: Page,
    listed: Vec<Sentence>,
    newest: Vec<Sentence>,
    shown: Vec<Sentence>,
    open: Option<String>,
    finding: bool,
    query: TextEdit,
    /// The sentence just copied, until its tick goes away.
    copied: Option<String>,
    copied_until: f64,
    note: Option<Note>,
    panel: Option<Panel>,
    report: TextEdit,
    fix_id: String,
    fix_heard: TextEdit,
    fix_said: TextEdit,
    fix_sure: bool,
    fix_problem: Option<String>,
    retry: RetryState,
    days: Vec<Day>,
    days_at: Rc<Cell<usize>>,
    top_day: usize,
    cards: Rc<days::Cards>,
    topics: Topics,
    noise: Noise2,
    words: Vec<Word>,
    word_term: TextEdit,
    word_heard: TextEdit,
    editing: Option<String>,
    settings: Map<String, Value>,
    prefs: Prefs,
    tab: Tab,
    mics: Vec<(String, String)>,
    mic_open: bool,
    models: Vec<Value>,
    /// No model was there when the window opened: Settings opens on the model list until one is in use.
    pub setup: Setup,
    seconds: u32,
    clock: f64,
    minute_due: f64,
    /// When to ask again how far a model has downloaded.
    models_due: Option<f64>,
    model_failures: u8,
    querying_models: bool,
    /// The model asked for, until it is in use or its time runs out.
    switching: Option<(String, f64)>,
    changed: Option<Receiver<()>>,
    /// Scenes freeze the clock so pictures repeat.
    frozen: bool,
}

const MINUTE: f64 = 20.0;
/// Seconds between looks at a model that is on its way.
const MODELS: f64 = 1.0;
const MODEL_ATTEMPTS: u8 = 3;
/// How long a model may take to start.
const SWITCH: f64 = 30.0;
const UNDO: f64 = 6.0;
const NEW_ISSUE: &str = "https://github.com/oEdyb/koett/issues/new";
const ISSUE_TITLE: usize = 80;

impl State {
    fn new() -> Self {
        let now = History::now().unwrap_or(Now {
            weekday: 0,
            date: String::new(),
            moment: Moment {
                day_of_year: 1,
                minute: 720,
                utc_offset_minutes: 0,
                unix: 0,
            },
        });
        let prefs = Prefs::load();
        let mut scene = Scene::new(now.moment);
        scene.set_look(prefs.style, prefs.light_days);
        let mut s = State {
            scene: Rc::new(RefCell::new(scene)),
            engine: Engine::new(),
            now,
            page: Page::Today,
            listed: Vec::new(),
            newest: Vec::new(),
            shown: Vec::new(),
            open: None,
            finding: false,
            query: TextEdit::new(""),
            copied: None,
            copied_until: 0.0,
            note: None,
            panel: None,
            report: TextEdit::new(""),
            fix_id: String::new(),
            fix_heard: TextEdit::new(""),
            fix_said: TextEdit::new(""),
            fix_sure: false,
            fix_problem: None,
            retry: RetryState::default(),
            days: Vec::new(),
            days_at: Rc::default(),
            top_day: 0,
            cards: Rc::default(),
            topics: Topics::default(),
            noise: Noise2::new(),
            words: Vec::new(),
            word_term: TextEdit::new(""),
            word_heard: TextEdit::new(""),
            editing: None,
            settings: files::load(files::SETTINGS).unwrap_or_default(),
            prefs,
            tab: Tab::Look,
            mics: Vec::new(),
            mic_open: false,
            models: Vec::new(),
            setup: Setup::Unknown,
            seconds: 0,
            clock: 0.0,
            minute_due: MINUTE,
            models_due: None,
            model_failures: 0,
            querying_models: false,
            switching: None,
            changed: None,
            frozen: false,
        };
        s.reload();
        s
    }

    /// Opens another page; the mountains move with it.
    fn go(&mut self, page: Page, tx: &mut Tx) {
        self.open_page(page);
        tx.request_poll();
    }

    fn open_page(&mut self, page: Page) {
        if page == self.page {
            return;
        }
        self.find(false);
        self.panel = None;
        self.open = None;
        self.page = page;
        if self.page == Page::Settings && self.needs_picker() {
            self.tab = Tab::Model;
        }
        let stage = match &self.page {
            Page::Today => Stage::Today,
            Page::Past(day) => Stage::Past(day.moment),
            _ => Stage::Page,
        };
        self.scene.borrow_mut().show(stage);
        match self.page {
            Page::Today | Page::Past(_) => self.reload(),
            Page::Days => {
                self.load_days();
                self.days_at.set(0);
                self.cards.scrolled(0.0);
                self.top_day = 0;
            }
            Page::Words | Page::Settings => {
                self.stop_editing();
                self.load_settings();
            }
        }
    }

    fn load_days(&mut self) {
        let read = History::open().and_then(|h| {
            let mut days = h.days()?;
            self.topics.name(&h, &mut days)?;
            Ok(days)
        });
        match read {
            Ok(days) => self.days = days,
            Err(e) => eprintln!("Koett: cannot read the days: {e}"),
        }
    }

    fn load_settings(&mut self) {
        match files::load(files::SETTINGS) {
            Ok(all) => self.settings = all,
            Err(e) => self.say(e),
        }
        self.words = words::list(&self.settings);
        self.engine.ask(Ask::Microphones);
        if self.model_failures == 0 {
            self.query_models();
        }
    }

    fn needs_picker(&self) -> bool {
        self.setup == Setup::Needed
            || (self.setup == Setup::Unknown && self.model_failures >= MODEL_ATTEMPTS)
    }

    fn retry_models(&mut self) {
        self.model_failures = 0;
        self.query_models();
    }

    fn query_models(&mut self) {
        if self.engine.on() && !self.querying_models {
            self.querying_models = true;
            self.models_due = None;
            self.engine.ask(Ask::Models);
        }
    }

    // A query started before a download or cancellation may still report the old state.
    fn models_changed(&mut self) {
        if self.querying_models {
            self.models_due = Some(self.clock);
        } else {
            self.query_models();
        }
    }

    fn received_models(&mut self, answer: &Value) {
        if self.querying_models && self.models_due.is_some() {
            self.querying_models = false;
            self.query_models();
            return;
        }
        let models = answer["models"]
            .as_array()
            .filter(|list| answer["ok"] != false && !list.is_empty());
        let Some(models) = models else {
            self.querying_models = false;
            self.model_failures = self.model_failures.saturating_add(1);
            self.models_due = (self.model_failures < MODEL_ATTEMPTS).then_some(self.clock + MODELS);
            if self.setup == Setup::Unknown && self.models_due.is_none() {
                self.request_page("model");
            }
            return;
        };
        self.model_failures = 0;
        self.models.clone_from(models);
        self.models.sort_by_key(|m| m["recommended"] != true);
        let any = self.models.iter().any(|m| m["downloaded"] == true);
        let in_use = self
            .models
            .iter()
            .any(|m| m["selected"] == true && m["downloaded"] == true);
        let initial = self.setup == Setup::Unknown;
        self.setup = self.setup.next(any, in_use);
        if initial && self.setup == Setup::Needed {
            self.request_page("model");
        }
        self.querying_models = false;
        let downloading = self.models.iter().any(|m| !m["downloading"].is_null());
        let late = self.clock;
        self.switching.take_if(|(id, until)| {
            late > *until
                || self.models.iter().any(|m| {
                    m["id"] == id.as_str() && (m["selected"] == true || m["error"].is_string())
                })
        });
        self.models_due = (downloading || self.switching.is_some() || self.setup == Setup::Needed)
            .then_some(self.clock + MODELS);
    }

    fn next_model_check(&self) -> Option<f64> {
        self.models_due.filter(|_| {
            !self.querying_models && (self.page == Page::Settings || self.setup == Setup::Unknown)
        })
    }

    /// Reads the sentences on this page again.
    fn reload(&mut self) {
        let date = match &self.page {
            Page::Past(day) => &day.date,
            _ => &self.now.date,
        };
        match History::open().and_then(|h| Ok((h.day(date)?, h.newest(BACKDROP)?))) {
            Ok((rows, newest)) => {
                self.listed = rows;
                self.newest = newest;
            }
            Err(e) => eprintln!("Koett: cannot read the history: {e}"),
        }
        self.scene
            .borrow_mut()
            .set_backdrop(self.newest.iter().map(|x| (x.id.as_str(), x.text.as_str())));
        self.search();
    }

    fn search(&mut self) {
        let words = self.query.text.trim();
        self.shown = if words.is_empty() {
            self.listed.clone()
        } else {
            History::open()
                .and_then(|h| h.search(words, &self.now.date))
                .unwrap_or_default()
        };
        if let Some(gone) = self.note.as_ref().and_then(|n| n.deleted.as_deref()) {
            self.shown.retain(|x| x.id != gone);
        }
    }

    fn find(&mut self, on: bool) {
        self.finding = on;
        self.scene.borrow_mut().finding = on;
        if !on {
            self.query.clear();
            self.search();
        }
    }

    fn copy(&mut self, id: &str, tx: &mut Tx) {
        if let Some(row) = self.shown.iter().find(|r| r.id == id) {
            tx.copy(row.text.clone());
            self.copied = Some(id.to_string());
            self.copied_until = self.clock + 1.3;
            tx.wake_after(Duration::from_millis(1300));
        }
    }

    fn say(&mut self, text: String) {
        self.finish_delete();
        self.note = Some(Note {
            text,
            deleted: None,
            until: self.clock + UNDO,
        });
    }

    fn delete(&mut self, id: &str, tx: &mut Tx) {
        self.finish_delete();
        self.note = Some(Note {
            text: "Deleted".into(),
            deleted: Some(id.to_string()),
            until: self.clock + UNDO,
        });
        self.search();
        tx.wake_after(Duration::from_secs_f64(UNDO));
    }

    fn undo(&mut self) {
        self.note = None;
        self.search();
    }

    /// Deletes for real the sentence whose undo has run out.
    fn finish_delete(&mut self) {
        if let Some(id) = self.note.take().and_then(|n| n.deleted) {
            self.listed.retain(|x| x.id != id);
            self.search();
            self.engine.ask(Ask::Delete(id));
        }
    }

    fn begin_fix(&mut self, id: &str, tx: &mut Tx) {
        self.fix_id = id.to_string();
        self.fix_heard.clear();
        self.fix_said.clear();
        (self.fix_sure, self.fix_problem) = (false, None);
        self.panel = Some(Panel::Fix);
        tx.focus_when_shown("fix-heard", false);
    }

    fn begin_retry(&mut self, id: &str, tx: &mut Tx) {
        self.retry = RetryState {
            id: id.to_string(),
            loading: true,
            ..RetryState::default()
        };
        self.panel = Some(Panel::Retry);
        self.engine.ask(Ask::Versions(id.to_string()));
        tx.request_poll();
    }

    fn retranscribe(&mut self, model: Option<String>, reformat: bool) {
        if self.retry.busy || self.retry.id.is_empty() {
            return;
        }
        self.retry.busy = true;
        self.retry.problem = None;
        self.engine.ask(Ask::Retranscribe {
            id: self.retry.id.clone(),
            model,
            reformat,
        });
    }

    fn restore_version(&mut self, id: &str, version_id: Option<i64>) {
        if self.panel == Some(Panel::Retry) && self.retry.id == id {
            self.retry.busy = true;
            self.retry.problem = None;
        }
        self.engine.ask(Ask::Restore {
            id: id.to_string(),
            version_id,
        });
    }

    fn fix(&mut self, _: &mut Tx) {
        let (wrong, right) = (
            self.fix_heard.text.trim().to_string(),
            self.fix_said.text.trim().to_string(),
        );
        if !wrong.is_empty() && !right.is_empty() {
            self.engine.ask(Ask::Fix {
                id: self.fix_id.clone(),
                wrong,
                right,
                sure: self.fix_sure,
            });
        }
    }

    fn close_panel(&mut self, tx: &mut Tx) {
        self.panel = None;
        tx.blur();
    }

    /// The window is about to be gone; a sentence waiting to be deleted goes first.
    fn closing(&mut self, _: &mut Tx) {
        if let Some(id) = self.note.take().and_then(|n| n.deleted) {
            self.engine.ask_now(&Ask::Delete(id));
        }
    }

    fn post_report(&mut self, tx: &mut Tx) {
        let words = self.report.text.trim();
        if words.is_empty() {
            return;
        }
        let title: String = words
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(ISSUE_TITLE)
            .collect();
        let about = format!("Koett {} on Linux", env!("CARGO_PKG_VERSION"));
        let link = format!(
            "{NEW_ISSUE}?title={}&body={}",
            escape(&title),
            escape(&format!("{words}\n\n{about}"))
        );
        match tx.open_url(&link) {
            Ok(()) => {
                self.report.clear();
                self.close_panel(tx);
            }
            Err(e) => self.say(format!("Could not open your browser: {e}")),
        }
    }

    fn pick_file(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "Transcribe a file".into(),
            ..Default::default()
        };
        tx.open_files(options, |s: &mut State, answer, _| match answer {
            Ok(Some(paths)) => paths
                .into_iter()
                .for_each(|p: PathBuf| s.engine.ask(Ask::File(p))),
            Ok(None) => {}
            Err(e) => s.say(e.to_string()),
        });
    }

    fn shortcut(&self) -> String {
        self.settings
            .get("shortcut")
            .and_then(Value::as_str)
            .unwrap_or("Ctrl+Shift+Space")
            .to_string()
    }

    fn save_settings(&mut self, change: impl FnOnce(&mut Map<String, Value>)) {
        let saved = if self.engine.on() {
            files::load(files::SETTINGS).map(|old| {
                let mut all = old.clone();
                change(&mut all);
                let changes: Map<String, Value> = all
                    .iter()
                    .filter(|(k, v)| old.get(*k) != Some(*v))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                self.engine
                    .ask(Ask::Set(Value::Object(changes).to_string()));
                all
            })
        } else {
            files::edit(files::SETTINGS, change)
        };
        match saved {
            Ok(all) => {
                self.words = words::list(&all);
                self.settings = all;
            }
            Err(e) => self.say(e),
        }
    }

    fn set(&mut self, key: &str, value: Value) {
        self.save_settings(|all| {
            all.insert(key.into(), value);
        });
    }

    fn set_look(&mut self, style: Style, light_days: bool, tx: &mut Tx) {
        (self.prefs.style, self.prefs.light_days) = (style, light_days);
        self.scene.borrow_mut().set_look(style, light_days);
        let saved = files::edit(files::WINDOW, |all| {
            all.insert(
                "look".into(),
                shell::style_name(style).to_lowercase().into(),
            );
            all.insert("light_days".into(), light_days.into());
        });
        if let Err(e) = saved {
            self.say(e);
        }
        tx.request_poll();
    }

    /// The pill reads this the next time it comes up.
    fn set_pill(&mut self, style: Style) {
        self.prefs.pill = style;
        let saved = files::edit(files::WINDOW, |all| {
            all.insert(
                "pill".into(),
                shell::style_name(style).to_lowercase().into(),
            );
        });
        if let Err(e) = saved {
            self.say(e);
        }
    }

    /// The pill reads this too the next time it comes up.
    fn set_wave(&mut self, wave: pill::Wave) {
        self.prefs.wave = wave;
        let saved = files::edit(files::WINDOW, |all| {
            all.insert(pill::Wave::KEY.into(), wave.id().into());
        });
        if let Err(e) = saved {
            self.say(e);
        }
    }

    fn save_word(&mut self, tx: &mut Tx) {
        let (term, heard) = (self.word_term.text.clone(), self.word_heard.text.clone());
        if term.trim().is_empty() {
            tx.focus_when_shown("word-term", false);
            return;
        }
        let editing = self.editing.take();
        self.save_settings(|all| words::put(all, editing.as_deref(), &term, &heard));
        self.stop_editing();
        tx.focus_when_shown("word-term", false);
    }

    fn edit_word(&mut self, word: &Word, tx: &mut Tx) {
        self.word_term = TextEdit::new(&word.term);
        self.word_heard = TextEdit::new(&word.heard);
        self.editing = Some(word.term.clone());
        tx.focus_when_shown("word-heard", false);
    }

    fn stop_editing(&mut self) {
        self.editing = None;
        self.word_term.clear();
        self.word_heard.clear();
    }

    fn remove_word(&mut self, term: &str) {
        if self.editing.as_deref() == Some(term) {
            self.stop_editing();
        }
        self.save_settings(|all| words::remove(all, term));
    }

    fn hear(&mut self, news: News, tx: &mut Tx) -> bool {
        match news {
            News::Voice(voice) => {
                let mut scene = self.scene.borrow_mut();
                let rebuild =
                    scene.recording() != voice.recording || self.seconds != voice.seconds as u32;
                self.seconds = voice.seconds as u32;
                scene.hear(voice.recording, voice.level);
                rebuild
            }
            News::Answer(ask, answer) => {
                self.answered(ask, &answer, tx);
                true
            }
        }
    }

    fn answered(&mut self, ask: Ask, answer: &Value, tx: &mut Tx) {
        let ok = answer["ok"] != false;
        let error = answer["error"]
            .as_str()
            .unwrap_or("That did not work")
            .to_string();
        match ask {
            Ask::Microphones if ok => {
                let device = |d: &Value| {
                    Some((
                        d["id"].as_str()?.to_string(),
                        d["label"].as_str()?.to_string(),
                    ))
                };
                let all = answer["devices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(device);
                // ALSA lists every microphone many times over; this is the one entry each card has.
                let (cards, rest): (Vec<_>, Vec<_>) =
                    all.partition(|(id, _)| id.starts_with("alsa:sysdefault:"));
                let chosen = self.settings.get("microphone").and_then(Value::as_str);
                let kept = rest
                    .iter()
                    .find(|(id, _)| Some(id.as_str()) == chosen)
                    .cloned();
                let short = |(id, label): (String, String)| {
                    (id, label.split(", ").next().unwrap_or_default().to_string())
                };
                self.mics = if cards.is_empty() {
                    rest
                } else {
                    cards.into_iter().map(short).chain(kept).collect()
                };
            }
            Ask::Set(_) if ok => self.engine.ask(Ask::Reload),
            Ask::Set(_) => {
                self.say(error);
                self.load_settings();
            }
            Ask::Models => self.received_models(answer),
            Ask::UseModel(id) if ok => {
                self.switching = Some((id, self.clock + SWITCH));
                self.models_changed();
            }
            Ask::CancelModel(id) if ok => {
                // A setup download is a switch too; cancelled, its row must offer Download again at once.
                self.switching.take_if(|(to, _)| *to == id);
                self.models_changed();
            }
            Ask::DownloadModel(_) if ok => self.models_changed(),
            Ask::Fix { .. } if ok => {
                self.close_panel(tx);
                self.load_settings();
                self.reload();
            }
            Ask::Fix { .. } => {
                self.fix_sure = answer["confirm"] == true;
                self.fix_problem = Some(error);
            }
            Ask::Versions(id) if ok => {
                if self.retry.id == id {
                    self.retry.loading = false;
                    self.retry.busy = false;
                    self.retry.problem = None;
                    self.retry.current_model = answer["current"]["model"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    self.retry.current_text = answer["current"]["text"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    self.retry.has_audio = answer["has_audio"] == true;
                    self.retry.models = parse_retry_models(&answer["models"]);
                    self.retry.versions = parse_retry_versions(&answer["versions"]);
                }
            }
            Ask::Versions(id) => {
                if self.retry.id == id {
                    self.retry.loading = false;
                    self.retry.busy = false;
                    self.retry.problem = Some(error);
                }
            }
            Ask::Retranscribe { id, .. } if ok => {
                self.reload();
                if self.retry.id == id {
                    self.retry.busy = false;
                    self.retry.problem = None;
                    self.retry.current_model = answer["version"]["model"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    self.retry.current_text = answer["version"]["text"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    self.retry.versions = parse_retry_versions(&answer["versions"]);
                }
            }
            Ask::Retranscribe { id, .. } => {
                if self.retry.id == id {
                    self.retry.busy = false;
                    self.retry.problem = Some(error);
                } else {
                    self.say(error);
                }
            }
            Ask::Restore { id, .. } if ok => {
                self.reload();
                if self.retry.id == id {
                    self.retry.busy = false;
                    self.retry.problem = None;
                    self.retry.current_model = answer["record"]["model"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    self.retry.current_text = answer["record"]["text"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    self.retry.versions = parse_retry_versions(&answer["versions"]);
                } else {
                    self.say("Restored previous version".into());
                }
            }
            Ask::Restore { id, .. } => {
                if self.retry.id == id {
                    self.retry.busy = false;
                    self.retry.problem = Some(error);
                } else {
                    self.say(error);
                }
            }
            Ask::File(path) if ok => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.say(format!("Transcribing {name}"));
            }
            Ask::Delete(_) if !ok => {
                self.say(error);
                self.reload();
            }
            // Asked in passing; the page still works without an answer.
            Ask::Microphones => {}
            _ if !ok => self.say(error),
            _ => {}
        }
    }

    /// Shows the window as it looks at `minute` of this day.
    fn at(&mut self, minute: i32) {
        self.frozen = true;
        self.now.moment.minute = minute;
        self.scene.borrow_mut().set_moment(self.now.moment);
    }

    fn weather(&mut self, w: Weather) {
        self.scene.borrow_mut().weather = w;
    }
}

/// Percent-encodes everything a link could trip over.
fn escape(s: &str) -> String {
    s.bytes().fold(String::new(), |mut out, b| {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
        out
    })
}

fn parse_retry_models(value: &Value) -> Vec<RetryModel> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            Some(RetryModel {
                id: m["id"].as_str()?.to_string(),
                label: m["label"].as_str()?.to_string(),
                model_name: m["model_name"].as_str().unwrap_or_default().to_string(),
                installed: m["installed"] == true,
            })
        })
        .collect()
}

fn parse_retry_versions(value: &Value) -> Vec<RetryVersion> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            Some(RetryVersion {
                id: v["id"].as_i64()?,
                model: v["model"].as_str()?.to_string(),
                text: v["text"].as_str()?.to_string(),
                asr_ms: v["asr_ms"].as_i64().unwrap_or(0),
                created_at_ms: v["created_at_ms"].as_i64().unwrap_or(0),
            })
        })
        .collect()
}

/// Concise single-line word diff comparing `before` to `after`.
pub fn word_diff(before: &str, after: &str) -> String {
    let a: Vec<&str> = before.split_whitespace().collect();
    let b: Vec<&str> = after.split_whitespace().collect();
    let mut lcs = vec![vec![0_usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let mut parts = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            i += 1;
            j += 1;
        } else if i < a.len() && (j == b.len() || lcs[i + 1][j] >= lcs[i][j + 1]) {
            parts.push(format!("-{}", a[i]));
            i += 1;
        } else {
            parts.push(format!("+{}", b[j]));
            j += 1;
        }
    }
    if parts.is_empty() {
        "No text changes".into()
    } else {
        parts.join(" ")
    }
}

fn poll(s: &mut State, t: f64, tx: &mut Tx) -> bool {
    s.clock = t;
    let mut rebuild = false;
    for news in s.engine.news() {
        rebuild |= s.hear(news, tx);
    }
    if s.changed.as_ref().is_some_and(|c| c.try_iter().count() > 0) {
        s.reload();
        if s.page == Page::Days {
            s.load_days();
        }
        rebuild = true;
    }
    if !s.frozen && t >= s.minute_due {
        s.minute_due = t + MINUTE;
        if let Ok(now) = History::now()
            && now != s.now
        {
            let new_day = now.date != s.now.date;
            rebuild |= new_day || now.moment.minute != s.now.moment.minute;
            s.now = now;
            s.scene.borrow_mut().set_moment(s.now.moment);
            if new_day {
                s.reload();
            }
        }
    }
    if s.next_model_check().is_some_and(|due| t >= due) {
        s.query_models();
    }
    if s.copied.is_some() && t >= s.copied_until {
        s.copied = None;
        rebuild = true;
    }
    if s.note.as_ref().is_some_and(|n| t >= n.until) {
        s.finish_delete();
        rebuild = true;
    }
    if s.page == Page::Days && s.days_at.get() != s.top_day {
        s.top_day = s.days_at.get();
        rebuild = true;
    }
    let mut scene = s.scene.borrow_mut();
    let moving = scene.tick(t);
    if s.page == Page::Days {
        s.cards.follow(scene.swell());
    }
    let mut wait = match (moving, scene.weather.moving()) {
        (true, _) => Duration::ZERO,
        (_, true) => Duration::from_millis(42),
        _ => Duration::from_secs_f64(MINUTE),
    };
    if let Some(due) = s.next_model_check() {
        wait = wait.min(Duration::from_secs_f64((due - t).max(0.0)));
    }
    if let Some(note) = &s.note {
        wait = wait.min(Duration::from_secs_f64((note.until - t).max(0.0)));
    }
    tx.wake_after(wait);
    rebuild
}

/// Follows the database and the app for anything new.
/// The first time Koett opens there is no speech model yet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Setup {
    Unknown,
    /// No model yet: the model list stays open, and Download uses the model it fetches.
    Needed,
    /// A model came into use during this setup.
    Ready,
    Done,
}

impl Setup {
    /// During setup the engine itself downloads, starts and remembers the chosen model.
    pub fn download(self, id: String) -> Ask {
        match self {
            Setup::Needed => Ask::UseModel(id),
            _ => Ask::DownloadModel(id),
        }
    }

    fn next(self, any: bool, in_use: bool) -> Setup {
        match self {
            Setup::Unknown if !any => Setup::Needed,
            Setup::Unknown => Setup::Done,
            Setup::Needed if in_use => Setup::Ready,
            other => other,
        }
    }
}

fn watch(s: &mut State, wake: Waker) {
    s.engine.listen(wake.clone());
    s.query_models();
    if let Ok(page) = std::env::var("KOETT_OPEN") {
        s.request_page(&page);
    }
    let (tell, changed) = channel();
    s.changed = Some(changed);
    std::thread::spawn(move || {
        let history = loop {
            match History::open() {
                Ok(history) => break history,
                Err(_) => std::thread::sleep(Duration::from_secs(1)),
            }
        };
        if tell.send(()).is_err() {
            return;
        }
        wake();
        let version = || {
            (
                history.version().ok(),
                history::corrected_at(),
                transcribed::version(),
            )
        };
        let mut seen = version();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let now = version();
            if now != seen {
                seen = now;
                if tell.send(()).is_err() {
                    return;
                }
                wake();
            }
        }
    });
}

fn main() {
    let mut args = std::env::args().skip(1);
    let first = args.next();
    if first.as_deref() == Some("pill") {
        return pill::run(args.collect());
    }
    let spec = AppSpec::<State> {
        min_size: Some((640.0, 480.0)),
        scenes: &[
            ("home", |_| {}),
            ("dawn", |s| s.at(505)),
            ("day", |s| s.at(740)),
            ("gold", |s| s.at(850)),
            ("dusk", |s| s.at(915)),
            ("night", |s| s.at(1300)),
            ("snow", |s| {
                s.at(915);
                s.weather(Weather {
                    clouds: 0.72,
                    snow: 1.0,
                    ..Weather::default()
                });
            }),
            ("find", |s| {
                s.at(915);
                s.find(true);
                s.query = TextEdit::new("mouse");
                s.search();
            }),
            ("recording", |s| {
                s.at(915);
                s.scene.borrow_mut().pretend_to_listen();
            }),
            ("days", |s| {
                s.at(915);
                s.open_page(Page::Days);
            }),
            ("past", |s| {
                s.load_days();
                if let Some(day) = s.days.get(2).cloned() {
                    s.open_page(Page::Past(day));
                }
            }),
            ("words", |s| {
                s.at(915);
                s.open_page(Page::Words);
            }),
            ("settings", |s| {
                s.at(915);
                s.open_page(Page::Settings);
            }),
            ("dictation", |s| {
                s.at(915);
                s.open_page(Page::Settings);
                s.tab = Tab::Dictation;
            }),
            ("calm", |s| {
                s.at(915);
                s.scene.borrow_mut().set_look(Style::Calm, true);
            }),
            ("plain", |s| {
                s.at(915);
                s.scene.borrow_mut().set_look(Style::Plain, true);
            }),
            ("feedback", |s| s.panel = Some(Panel::Report)),
        ],
        fonts: &[include_bytes!("../assets/FamiljenGrotesk.ttf")],
        families: ("Familjen Grotesk", "Familjen Grotesk"),
        setup: Some(watch),
        poll: Some(poll),
        ..AppSpec::new("Koett", (1000.0, 660.0), State::new, shell::view)
    };
    let app = App::new(spec)
        .app_id("com.olledyberg.KoettWindow")
        .on_quit(State::closing)
        .window_options(WindowOptions::default().borderless(true).resizable(true));
    reopen::listen(app.handle());
    app.run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_retries_on_home_and_recovers_to_the_picker() {
        let mut s = State::new();
        s.clock = 4.0;
        s.received_models(&serde_json::json!({"ok":false}));
        assert_eq!(s.page, Page::Today);
        assert_eq!(s.next_model_check(), Some(5.0));
        s.clock = 5.0;
        s.received_models(&serde_json::json!({"models":[{"id":"compact","downloaded":false}]}));
        assert_eq!(s.setup, Setup::Needed);
        assert_eq!((s.page.clone(), s.tab), (Page::Settings, Tab::Model));
        assert_eq!(s.model_failures, 0);
        assert_eq!(s.next_model_check(), Some(6.0));
    }

    #[test]
    fn setup_stops_after_three_failures_and_manual_retry_can_recover() {
        let mut s = State::new();
        for bad in [
            serde_json::json!({"ok":false}),
            serde_json::json!({}),
            serde_json::json!({"models":[]}),
        ] {
            s.received_models(&bad);
        }
        assert_eq!(s.model_failures, MODEL_ATTEMPTS);
        assert_eq!(s.next_model_check(), None);
        assert_eq!((s.page.clone(), s.tab), (Page::Settings, Tab::Model));
        s.retry_models();
        assert_eq!(s.model_failures, 0);
        s.received_models(
            &serde_json::json!({"models":[{"id":"compact","selected":true,"downloaded":true}]}),
        );
        assert_eq!(s.setup, Setup::Done);
        assert_eq!(s.next_model_check(), None);
    }

    #[test]
    fn setup_download_uses_the_model_and_later_downloads_only() {
        assert_eq!(
            Setup::Needed.download("parakeet_v3".into()),
            Ask::UseModel("parakeet_v3".into())
        );
        for setup in [Setup::Unknown, Setup::Ready, Setup::Done] {
            assert_eq!(
                setup.download("parakeet_v3".into()),
                Ask::DownloadModel("parakeet_v3".into())
            );
        }
        // A model that shows up downloaded (say from the command line) does not end setup by itself.
        assert_eq!(Setup::Needed.next(true, false), Setup::Needed);
        assert_eq!(Setup::Needed.next(true, true), Setup::Ready);
    }

    #[test]
    fn word_diff_highlights_removed_and_added_words() {
        assert_eq!(
            word_diff("hello fuid audio world", "hello FluidAudio world"),
            "-fuid -audio +FluidAudio"
        );
        assert_eq!(word_diff("same words", "same words"), "No text changes");
    }
}
