//! The window's frame: sidebar, header, the open page, and first-run setup over it all.
use super::icons::{Icon, icon};
use super::pages::{self, Context, Page};
use super::setup::Setup;
use super::{report, widgets::label};
use crate::linux::{TrayAction, history_view::HistoryView, menu, permissions_view};
use crate::runtime::first_model;
use gtk4::{self as gtk, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::Sender;

const SIDEBAR: i32 = 208;
const NARROW: i32 = 680;

pub struct Shell {
    pub history: HistoryView,
    /// The app's state as it is, for whatever acts on it.
    pub status: gtk::Label,
    /// What of it the sidebar shows.
    said: gtk::Label,
    pub meter: gtk::LevelBar,
    pub notices: gtk::Box,
    shortcut: gtk::Label,
    context: Context,
    actions: Sender<TrayAction>,
    root: gtk::Stack,
    content: gtk::Stack,
    sidebar: gtk::Box,
    tabs: Vec<(Page, gtk::ToggleButton)>,
    /// What a narrow window hides from the sidebar.
    wide: Vec<gtk::Widget>,
    record: Record,
    open: Cell<Page>,
    setup: RefCell<Option<Rc<Setup>>>,
}

struct Record {
    button: gtk::Button,
    start: gtk::DrawingArea,
    stop: gtk::DrawingArea,
    text: gtk::Label,
}

impl Record {
    fn new(actions: &Sender<TrayAction>) -> Self {
        let (start, stop) = (icon(Icon::Dot, 14), icon(Icon::Stop, 14));
        let text = gtk::Label::new(Some("Record"));
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        line.set_halign(gtk::Align::Center);
        line.append(&start);
        line.append(&stop);
        line.append(&text);
        stop.set_visible(false);
        let button = gtk::Button::new();
        button.set_child(Some(&line));
        button.add_css_class("koett-record");
        button.set_sensitive(false);
        let actions = actions.clone();
        button.connect_clicked(move |_| {
            let _ = actions.send(TrayAction::Toggle);
        });
        Self {
            button,
            start,
            stop,
            text,
        }
    }
}

impl Shell {
    pub fn new(context: Context, actions: &Sender<TrayAction>) -> Rc<Self> {
        let history = HistoryView::new(&context.window, actions.clone());
        history.record_button.set_sensitive(false);
        let record = Record::new(actions);
        let status = gtk::Label::new(Some("Starting…"));
        let said = label("", "koett-quiet");
        said.set_width_chars(1);
        said.set_max_width_chars(1);
        said.set_natural_wrap_mode(gtk::NaturalWrapMode::Inherit);
        said.set_hexpand(true);
        said.set_lines(5);
        said.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let meter = gtk::LevelBar::for_interval(0.0, 1.0);
        menu::set_accessible_label(meter.upcast_ref(), "Microphone level");
        meter.set_visible(false);
        let shortcut = label("", "koett-quiet");
        let mut wide = vec![shortcut.clone().upcast(), record.text.clone().upcast()];
        let (tabs, nav) = navigation(&mut wide);
        let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 0);
        sidebar.add_css_class("koett-sidebar");
        sidebar.set_hexpand(false);
        let brand = gtk::WindowHandle::new();
        brand.add_css_class("koett-brand");
        let name = label("Koett", "koett-strong");
        brand.set_child(Some(&name));
        wide.push(name.upcast());
        sidebar.append(&brand);
        sidebar.append(&nav);
        let spacer = gtk::WindowHandle::new();
        spacer.set_vexpand(true);
        sidebar.append(&spacer);
        let foot = gtk::Box::new(gtk::Orientation::Vertical, 10);
        foot.add_css_class("koett-foot");
        foot.append(&said);
        foot.append(&meter);
        foot.append(&record.button);
        foot.append(&shortcut);
        shortcut.set_halign(gtk::Align::Center);
        sidebar.append(&foot);
        wide.push(said.clone().upcast());

        let (main, content, notices) = main_area(&history, &said);
        let app = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        app.append(&sidebar);
        app.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        app.append(&main);
        let root = gtk::Stack::new();
        root.add_named(&app, Some("app"));
        let hidden = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        hidden.set_visible(false);
        context.window.set_titlebar(Some(&hidden));
        context.window.set_child(Some(&root));
        let shell = Rc::new(Self {
            history,
            status,
            said,
            meter,
            notices,
            shortcut,
            context,
            actions: actions.clone(),
            root,
            content,
            sidebar,
            tabs,
            wide,
            record,
            open: Cell::new(Page::History),
            setup: RefCell::default(),
        });
        shell.connect();
        shell.show_page(Page::History);
        shell
    }

    fn connect(self: &Rc<Self>) {
        for (page, tab) in &self.tabs {
            let (page, shell) = (*page, Rc::downgrade(self));
            tab.connect_toggled(move |tab| {
                if tab.is_active()
                    && let Some(shell) = shell.upgrade()
                {
                    shell.show_page(page);
                }
            });
        }
        let shell = Rc::downgrade(self);
        self.status.connect_label_notify(move |_| {
            if let Some(shell) = shell.upgrade() {
                shell.show_status();
            }
        });
        let shell = Rc::downgrade(self);
        self.context.window.connect_realize(move |window| {
            let Some(surface) = window.surface() else {
                return;
            };
            let shell = shell.clone();
            surface.connect_layout(move |_, width, _| {
                let shell = shell.clone();
                gtk::glib::idle_add_local_once(move || {
                    if let Some(shell) = shell.upgrade() {
                        shell.fit(width < NARROW);
                    }
                });
            });
        });
        self.fit(false);
    }

    fn narrow(&self) -> bool {
        self.sidebar.has_css_class("koett-narrow")
    }

    fn fit(&self, narrow: bool) {
        if narrow {
            self.sidebar.add_css_class("koett-narrow");
        } else {
            self.sidebar.remove_css_class("koett-narrow");
        }
        self.sidebar
            .set_size_request(if narrow { -1 } else { SIDEBAR }, -1);
        for widget in &self.wide {
            widget.set_visible(!narrow);
        }
        for (page, tab) in &self.tabs {
            tab.set_tooltip_text(narrow.then_some(page.title()));
        }
        self.show_status();
    }

    fn show_status(&self) {
        let text = self.status.text();
        let text = text.strip_prefix("Ready · ").unwrap_or(&text);
        let text = if text == "Ready" { "" } else { text };
        self.said.set_text(text);
        self.said.set_tooltip_text(Some(text));
        self.said.set_visible(!self.narrow() && !text.is_empty());
        let offered = crate::linux::SHORTCUT_STATUS
            .read()
            .is_ok_and(|status| status["error"]["code"] != "shortcut_session_failed");
        self.shortcut
            .set_visible(!self.narrow() && offered && !self.shortcut.text().is_empty());
        if let Some(line) = self.notices.first_child() {
            line.set_visible(self.narrow() && !text.is_empty());
        }
    }

    pub fn set_shortcut(&self, text: &str) {
        self.shortcut.set_text(text);
        self.show_status();
    }

    pub fn set_record(&self, text: &str, enabled: bool) {
        self.record.text.set_text(text);
        self.record.start.set_visible(text != "Stop");
        self.record.stop.set_visible(text == "Stop");
        self.record.button.set_sensitive(enabled);
        menu::set_accessible_label(self.record.button.upcast_ref(), text);
        self.history.record_button.set_label(text);
        self.history.record_button.set_sensitive(enabled);
        if let Some(setup) = self.setup.borrow().as_ref() {
            setup.set_record(text, enabled);
        }
    }

    pub fn completed(&self, text: &str) {
        if let Some(setup) = self.setup.borrow().as_ref() {
            setup.completed(text);
        }
    }

    pub fn open(&self, page: Page) {
        if let Some((_, tab)) = self.tabs.iter().find(|(name, _)| *name == page) {
            tab.set_active(true);
        }
    }

    fn show_page(&self, page: Page) {
        self.open.set(page);
        self.history.search.set_visible(page == Page::History);
        let old = self.content.child_by_name("page");
        if page == Page::History {
            self.content.set_visible_child_name("history");
        }
        if let Some(old) = old {
            self.content.remove(&old);
        }
        if page != Page::History {
            let built = pages::build(page, &self.context);
            self.content.add_named(&built, Some("page"));
            self.content.set_visible_child_name("page");
        }
    }

    pub fn search(&self) {
        self.open(Page::History);
        self.history.search.grab_focus();
    }

    /// Only opening the window calls this; starting in the background stays quiet.
    pub fn first_run(self: &Rc<Self>) {
        if self.setup.borrow().is_some()
            || (permissions_view::pending() == Ok(false) && !first_model::waiting())
        {
            return;
        }
        let shell = Rc::downgrade(self);
        let setup = Setup::new(
            &self.context,
            &self.actions,
            Rc::new(move || {
                if let Some(shell) = shell.upgrade() {
                    shell.finish_setup();
                }
            }),
        );
        setup.set_record(&self.record.text.text(), self.record.button.is_sensitive());
        self.root.add_named(&setup.root, Some("setup"));
        self.root.set_visible_child_name("setup");
        self.setup.replace(Some(setup));
    }

    fn finish_setup(&self) {
        if let Err(error) = permissions_view::remember() {
            eprintln!("Could not save setup status: {error}");
        }
        self.root.set_visible_child_name("app");
        self.open(Page::History);
        if let Some(setup) = self.setup.take() {
            let root = self.root.clone();
            gtk::glib::idle_add_local_once(move || root.remove(&setup.root));
        }
    }
}

fn navigation(wide: &mut Vec<gtk::Widget>) -> (Vec<(Page, gtk::ToggleButton)>, gtk::Box) {
    let nav = gtk::Box::new(gtk::Orientation::Vertical, 2);
    nav.add_css_class("koett-nav");
    let mut tabs: Vec<(Page, gtk::ToggleButton)> = Vec::new();
    for page in Page::ALL {
        let name = label(page.title(), "");
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        line.append(&icon(page.icon(), 18));
        line.append(&name);
        let tab = gtk::ToggleButton::new();
        tab.set_child(Some(&line));
        menu::set_accessible_label(tab.upcast_ref(), page.title());
        if let Some((_, first)) = tabs.first() {
            tab.set_group(Some(first));
        } else {
            tab.set_active(true);
        }
        nav.append(&tab);
        wide.push(name.upcast());
        tabs.push((*page, tab));
    }
    (tabs, nav)
}

fn main_area(
    history: &HistoryView,
    said: &gtk::Label,
) -> (gtk::Box, gtk::Stack, gtk::Box) {
    let main = gtk::Box::new(gtk::Orientation::Vertical, 0);
    main.set_hexpand(true);
    let header = gtk::HeaderBar::new();
    header.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
    header.pack_start(&history.search);
    header.pack_end(&menu::button());
    main.append(&header);
    let content = gtk::Stack::new();
    content.set_vexpand(true);
    content.add_named(&history.root, Some("history"));
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&content));
    overlay.add_overlay(&report::button());
    main.append(&overlay);
    let notices = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let line = label("", "koett-notice");
    said.bind_property("label", &line, "label").build();
    notices.append(&line);
    main.append(&notices);
    (main, content, notices)
}
