//! Words Koett should always spell your way, and phrases it should swap.
use super::icons::Icon;
use super::widgets::{Saver, group, icon_button, label};
use crate::dictionary::{self, DictionaryEntry};
use crate::replacements::Replacement;
use crate::settings::Settings;
use gtk4::{self as gtk, prelude::*};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

type Pair = (gtk::Entry, gtk::Entry, gtk::Box);

/// Two-column rows that report every edit once the typing stops.
struct Pairs {
    list: gtk::Box,
    heads: gtk::Box,
    rows: RefCell<Vec<Pair>>,
    names: (&'static str, &'static str),
    changed: RefCell<Option<Rc<dyn Fn()>>>,
    timer: RefCell<Option<gtk::glib::SourceId>>,
}

impl Pairs {
    fn new(page: &gtk::Box, names: (&'static str, &'static str)) -> Rc<Self> {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let heads = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        heads.set_homogeneous(true);
        heads.set_margin_end(48);
        heads.add_css_class("koett-pair-heads");
        for name in [names.0, names.1] {
            heads.append(&label(name, "koett-quiet"));
        }
        heads.set_visible(false);
        page.append(&heads);
        page.append(&list);
        let pairs = Rc::new(Self {
            list: list.clone(),
            heads,
            rows: RefCell::default(),
            names,
            changed: RefCell::default(),
            timer: RefCell::default(),
        });
        list.connect_unmap({
            let pairs = Rc::downgrade(&pairs);
            move |_| {
                if let Some(pairs) = pairs.upgrade() {
                    let waiting = pairs.timer.take();
                    if let Some(timer) = waiting {
                        timer.remove();
                        pairs.save();
                    }
                }
            }
        });
        pairs
    }

    fn on_change(&self, changed: impl Fn() + 'static) {
        self.changed.replace(Some(Rc::new(changed)));
    }

    fn save(&self) {
        let changed = self.changed.borrow().clone();
        if let Some(changed) = changed {
            changed();
        }
    }

    fn edited(self: &Rc<Self>) {
        if let Some(previous) = self.timer.take() {
            previous.remove();
        }
        let pairs = Rc::downgrade(self);
        let source = gtk::glib::timeout_add_local_once(Duration::from_millis(500), move || {
            if let Some(pairs) = pairs.upgrade() {
                pairs.timer.take();
                pairs.save();
            }
        });
        self.timer.replace(Some(source));
    }

    fn add(self: &Rc<Self>, left: &str, right: &str) -> gtk::Entry {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        row.add_css_class("koett-pair");
        let entry = |name: &str, text: &str| {
            let entry = gtk::Entry::builder()
                .text(text)
                .hexpand(true)
                .width_chars(8)
                .build();
            crate::linux::menu::set_accessible_label(entry.upcast_ref(), name);
            row.append(&entry);
            entry.connect_changed({
                let pairs = Rc::downgrade(self);
                move |_| {
                    if let Some(pairs) = pairs.upgrade() {
                        pairs.edited();
                    }
                }
            });
            entry
        };
        let from = entry(self.names.0, left);
        let to = entry(self.names.1, right);
        let remove = icon_button(Icon::Close, "Remove");
        row.append(&remove);
        self.list.append(&row);
        self.rows.borrow_mut().push((from.clone(), to, row.clone()));
        self.heads.set_visible(true);
        remove.connect_clicked({
            let pairs = Rc::downgrade(self);
            move |_| {
                if let Some(pairs) = pairs.upgrade() {
                    pairs.list.remove(&row);
                    pairs.rows.borrow_mut().retain(|(_, _, kept)| kept != &row);
                    pairs.heads.set_visible(!pairs.rows.borrow().is_empty());
                    pairs.edited();
                }
            }
        });
        from
    }

    /// A new row goes on top, where it can be seen.
    fn add_first(self: &Rc<Self>) {
        let entry = self.add("", "");
        let mut rows = self.rows.borrow_mut();
        rows.rotate_right(1);
        self.list.reorder_child_after(&rows[0].2, gtk::Widget::NONE);
        entry.grab_focus();
    }

    fn values(&self) -> Vec<(String, String)> {
        self.rows
            .borrow()
            .iter()
            .map(|(left, right, _)| (left.text().to_string(), right.text().to_string()))
            .collect()
    }

    fn clear(&self) {
        for (_, _, row) in self.rows.borrow_mut().drain(..) {
            self.list.remove(&row);
        }
    }
}

pub fn build(page: &gtk::Box, window: &gtk::ApplicationWindow, saver: &Saver, settings: &Settings) {
    words(page, window, saver, settings);
    phrases(page, saver, settings);
}

/// A titled group with its buttons on the title's line.
fn section(page: &gtk::Box, title: &str, buttons: &[&gtk::Button]) -> gtk::Box {
    let group = group(page, "");
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let name = label(title, "koett-group-title");
    name.set_hexpand(true);
    line.append(&name);
    for button in buttons {
        button.set_valign(gtk::Align::Center);
        line.append(*button);
    }
    group.append(&line);
    group
}

fn entries(pairs: &Pairs) -> Result<Vec<DictionaryEntry>, String> {
    dictionary::normalize(
        pairs
            .values()
            .into_iter()
            .filter(|(term, _)| !term.trim().is_empty())
            .map(|(term, forms)| DictionaryEntry {
                term,
                sounds_like: forms.split(',').map(str::to_string).collect(),
            })
            .collect(),
    )
}

/// Words added elsewhere since the page opened (Fix a word, another computer) stay.
fn keep_new(
    mine: &[DictionaryEntry],
    base: &[DictionaryEntry],
    saved: &[DictionaryEntry],
) -> Vec<DictionaryEntry> {
    let has = |list: &[DictionaryEntry], term: &str| list.iter().any(|entry| entry.term == term);
    let mut all = mine.to_vec();
    all.extend(
        saved
            .iter()
            .filter(|entry| !has(base, &entry.term) && !has(mine, &entry.term))
            .cloned(),
    );
    all
}

fn words(page: &gtk::Box, window: &gtk::ApplicationWindow, saver: &Saver, settings: &Settings) {
    let import = gtk::Button::with_label("Import…");
    let export = gtk::Button::with_label("Export…");
    let add = gtk::Button::with_label("Add word");
    let group = section(page, "Spell it this way", &[&import, &export, &add]);
    let notice = label("", "koett-quiet");
    notice.set_visible(false);
    notice.connect_label_notify(|notice| notice.set_visible(!notice.text().is_empty()));
    group.append(&notice);
    let pairs = Pairs::new(&group, ("Word", "Sounds like"));
    for entry in &settings.dictionary {
        pairs.add(&entry.term, &entry.sounds_like.join(", "));
    }
    let base = Rc::new(RefCell::new(settings.dictionary.clone()));
    pairs.on_change({
        let pairs = Rc::downgrade(&pairs);
        let saver = saver.clone();
        move || {
            let Some(pairs) = pairs.upgrade() else { return };
            saver.try_save(|settings| {
                let mine = entries(&pairs)?;
                settings.dictionary =
                    dictionary::normalize(keep_new(&mine, &base.borrow(), &settings.dictionary))?;
                *base.borrow_mut() = mine;
                Ok(())
            });
        }
    });
    add.connect_clicked({
        let pairs = pairs.clone();
        move |_| pairs.add_first()
    });
    import.connect_clicked({
        let (pairs, window, notice) = (pairs.clone(), window.clone(), notice.clone());
        move |_| import_words(&pairs, &window, &notice)
    });
    export.connect_clicked({
        let window = window.clone();
        move |_| export_words(&pairs, &window, &notice)
    });
}

fn phrases(page: &gtk::Box, saver: &Saver, settings: &Settings) {
    let add = gtk::Button::with_label("Add phrase");
    let group = section(page, "Swap phrases", &[&add]);
    let pairs = Pairs::new(&group, ("Koett hears", "Koett writes"));
    for rule in &settings.replacements {
        pairs.add(&rule.phrase, &rule.replacement);
    }
    pairs.on_change({
        let pairs = Rc::downgrade(&pairs);
        let saver = saver.clone();
        move || {
            let Some(pairs) = pairs.upgrade() else { return };
            let rules = pairs
                .values()
                .into_iter()
                .filter(|(phrase, _)| !phrase.trim().is_empty())
                .map(|(phrase, replacement)| Replacement {
                    phrase,
                    replacement,
                })
                .collect();
            saver.save(|settings| settings.replacements = rules);
        }
    });
    add.connect_clicked(move |_| pairs.add_first());
}

fn import_words(pairs: &Rc<Pairs>, window: &gtk::ApplicationWindow, notice: &gtk::Label) {
    let dialog = chooser(window, "Import words", gtk::FileChooserAction::Open);
    let (pairs, notice) = (pairs.clone(), notice.clone());
    run(dialog, move |path| {
        let result = dictionary::read_import(&path).and_then(|imported| {
            let count = imported.len();
            let merged = dictionary::merge(&entries(&pairs)?, imported)?;
            pairs.clear();
            for entry in &merged {
                pairs.add(&entry.term, &entry.sounds_like.join(", "));
            }
            pairs.edited();
            Ok(count)
        });
        notice.set_text(&match result {
            Ok(count) => format!("Imported {count} words"),
            Err(error) => format!("Import failed: {error}"),
        });
    });
}

fn export_words(pairs: &Rc<Pairs>, window: &gtk::ApplicationWindow, notice: &gtk::Label) {
    let entries = match entries(pairs) {
        Ok(entries) => entries,
        Err(error) => return notice.set_text(&error),
    };
    let dialog = chooser(window, "Export words", gtk::FileChooserAction::Save);
    dialog.set_current_name("Koett dictionary.txt");
    let notice = notice.clone();
    run(dialog, move |path| {
        notice.set_text(
            &match std::fs::write(&path, dictionary::to_text(&entries)) {
                Ok(()) => format!("Exported {} words", entries.len()),
                Err(error) => format!("Export failed: {error}"),
            },
        );
    });
}

fn chooser(
    window: &gtk::ApplicationWindow,
    title: &str,
    action: gtk::FileChooserAction,
) -> gtk::FileChooserNative {
    let accept = if action == gtk::FileChooserAction::Save {
        "Export"
    } else {
        "Import"
    };
    let dialog = gtk::FileChooserNative::new(
        Some(title),
        Some(window),
        action,
        Some(accept),
        Some("Cancel"),
    );
    let text = gtk::FileFilter::new();
    text.set_name(Some("Plain text (.txt)"));
    text.add_pattern("*.txt");
    text.add_mime_type("text/plain");
    dialog.add_filter(&text);
    if let Some(documents) = directories::UserDirs::new()
        .and_then(|dirs| dirs.document_dir().map(std::path::Path::to_path_buf))
    {
        // A missing folder only leaves the chooser at its own default.
        let _ = dialog.set_current_folder(Some(&gtk::gio::File::for_path(documents)));
    }
    dialog
}

/// Keep the native chooser alive until it answers, then hand back the chosen path.
fn run(dialog: gtk::FileChooserNative, on_path: impl Fn(std::path::PathBuf) + 'static) {
    let hold = Rc::new(RefCell::new(Some(dialog.clone())));
    dialog.connect_response(move |dialog, response| {
        if response == gtk::ResponseType::Accept
            && let Some(path) = dialog.file().and_then(|file| file.path())
        {
            on_path(path);
        }
        dialog.destroy();
        hold.borrow_mut().take();
    });
    dialog.show();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_keeps_words_added_elsewhere_but_not_ones_removed_here() {
        let word = |term: &str| DictionaryEntry::new(term, &[]);
        let base = [word("Koett"), word("Olle")];
        let saved = [word("Koett"), word("Olle"), word("niri")];
        assert_eq!(
            keep_new(&[word("Koett")], &base, &saved),
            [word("Koett"), word("niri")]
        );
    }
}
