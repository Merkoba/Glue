//! The user's config.toml as a document that is changed key by key, keeping
//! the comments and the order of what is written in it. Only what differs
//! from the built-in defaults is kept in the file; every change is checked
//! with the loader of the other programs before it is taken, written a
//! moment later, and gluewm is told to read the file again.

use crate::wm;
use glue_common::config::{self, Config, DEFAULT_CONFIG};
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::io::Write;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;
use toml_edit::{Array, DocumentMut, Item, Table};

/// Milliseconds a change waits before the file is written, so that a held
/// spin button or a dragged slider writes once.
const SAVE_DELAY: u64 = 350;

/// Sections glue-panel reads once, when it starts.
const PANEL_SECTIONS: [&str; 5] = ["panel", "launcher", "clipboard", "notifications", "polkit"];

/// What a new config.toml starts with.
const HEADER: &str = "\
# Configuration of glue. Only what differs from the defaults has to be here;
# `gluectl default-config` prints every option. Glue Settings writes this file
# too, and leaves the comments in it alone.
";

/// A value of the configuration, of the kinds the settings rows edit.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    List(Vec<String>),
}

/// The configuration: the user's file over the built-in defaults.
pub struct Store {
    /// The store itself, for the timer that writes the file.
    me: Weak<Store>,
    path: PathBuf,
    defaults: DocumentMut,
    doc: RefCell<DocumentMut>,
    /// The file as it was last read or written, to tell the changes of
    /// others from our own; `None` when it could not be read.
    disk: RefCell<Option<String>>,
    /// The file could not be read or is not TOML at all, so there is
    /// nothing to edit.
    broken: Cell<bool>,
    /// What is wrong with the file or with the last change, for the window.
    problem: RefCell<Option<String>>,
    /// Changes that are not in the file yet, and the write that waits for
    /// them. The timer clears its own id when it fires.
    dirty: Cell<bool>,
    timer: RefCell<Option<glib::SourceId>>,
    /// A change was made that glue-panel only sees after a restart.
    panel_stale: Cell<bool>,
    listeners: RefCell<Vec<Rc<dyn Fn()>>>,
    /// Kept so that the file stays watched.
    monitor: RefCell<Option<gio::FileMonitor>>,
}

/// The value of a TOML item, when it is of a kind the rows edit.
fn read_value(item: &Item) -> Option<Value> {
    match item.as_value()? {
        toml_edit::Value::Boolean(v) => Some(Value::Bool(*v.value())),
        toml_edit::Value::Integer(v) => Some(Value::Int(*v.value())),
        toml_edit::Value::Float(v) => Some(Value::Float(*v.value())),
        toml_edit::Value::String(v) => Some(Value::Text(v.value().clone())),
        toml_edit::Value::Array(a) => a
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .map(Value::List),
        _ => None,
    }
}

fn write_value(value: &Value) -> toml_edit::Value {
    match value {
        Value::Bool(v) => (*v).into(),
        Value::Int(v) => (*v).into(),
        Value::Float(v) => (*v).into(),
        Value::Text(v) => v.as_str().into(),
        Value::List(v) => toml_edit::Value::Array(Array::from_iter(v.iter().map(String::as_str))),
    }
}

fn lookup(doc: &DocumentMut, section: &str, key: &str) -> Option<Value> {
    read_value(doc.get(section)?.as_table_like()?.get(key)?)
}

/// The table of a section of the document, made when it is not there.
fn section_table<'a>(
    doc: &'a mut DocumentMut,
    section: &str,
) -> Result<&'a mut dyn toml_edit::TableLike, String> {
    if !doc.contains_key(section) {
        let mut table = Table::new();

        // Comments at the end of the file (all of it, in a file of comments
        // only) are what the document ends with, and would end up under the
        // new section instead of staying where they are.
        let comments = doc.trailing().as_str().unwrap_or_default().to_string();

        if !comments.trim().is_empty() {
            let gap = if doc.is_empty() { "" } else { "\n" };
            table.decor_mut().set_prefix(format!("{comments}{gap}"));
            doc.set_trailing("");
        }

        doc.insert(section, Item::Table(table));
    }

    doc.get_mut(section)
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| format!("`{section}` in config.toml is not a section"))
}

/// Take a whole section out of the document. The comments from the end of
/// the file that `section_table` put above it when making it stay, back at
/// the end of the file.
fn take_section(doc: &mut DocumentMut, section: &str) {
    let Some(Item::Table(table)) = doc.remove(section) else {
        return;
    };

    let prefix = table.decor().prefix().and_then(|p| p.as_str());
    let comments = prefix.unwrap_or_default();

    if comments.trim().is_empty() {
        return;
    }

    // Without the empty line that was put between them and the section,
    // which was only there when something came before them.
    let comments = match comments.strip_suffix('\n') {
        Some(rest) if !doc.is_empty() => rest,
        _ => comments,
    };

    let after = doc.trailing().as_str().unwrap_or_default().to_string();
    doc.set_trailing(format!("{comments}{after}"));
}

/// Put a value into the document, making the section when it is not there.
fn insert(doc: &mut DocumentMut, section: &str, key: &str, value: &Value) -> Result<(), String> {
    let table = section_table(doc, section)?;
    let mut new = write_value(value);

    // What is around the old value stays: a comment at the end of its line.
    if let Some(old) = table.get(key).and_then(Item::as_value) {
        *new.decor_mut() = old.decor().clone();
    }

    table.insert(key, Item::Value(new));
    Ok(())
}

/// Take a key out of the document. Its section stays, even when empty: it
/// may carry comments of the user.
fn remove(doc: &mut DocumentMut, section: &str, key: &str) {
    if let Some(table) = doc.get_mut(section).and_then(Item::as_table_like_mut) {
        table.remove(key);
    }
}

impl Store {
    /// Read the user's file and watch it for changes made elsewhere.
    pub fn open() -> Rc<Store> {
        let store = Rc::new_cyclic(|me| Store {
            me: me.clone(),
            path: config::config_path(),
            defaults: DEFAULT_CONFIG
                .parse()
                .expect("built-in default config is valid TOML"),
            doc: RefCell::default(),
            disk: RefCell::default(),
            broken: Cell::new(false),
            problem: RefCell::default(),
            dirty: Cell::new(false),
            timer: RefCell::default(),
            panel_stale: Cell::new(false),
            listeners: RefCell::default(),
            monitor: RefCell::default(),
        });

        store.load(store.read_file());
        store.watch();
        store
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }

    /// The text of the file; empty when there is none. A file that is there
    /// and cannot be read (no permission, not UTF-8) is an error, not an
    /// empty one: the next change would be written over all that is in it.
    fn read_file(&self) -> Result<String, String> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => Ok(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(format!("cannot read {}: {e}", self.path.display())),
        }
    }

    /// Take what `read_file` gave as the file's content.
    fn load(&self, read: Result<String, String>) {
        let parsed = read.as_ref().map_err(String::clone).and_then(|text| {
            let doc = text.parse::<DocumentMut>().map_err(|e| e.to_string())?;
            Ok((doc, Config::from_user_str(text).err()))
        });

        match parsed {
            Ok((doc, problem)) => {
                *self.doc.borrow_mut() = doc;
                self.broken.set(false);
                *self.problem.borrow_mut() = problem;
            }
            Err(e) => {
                log::error!("{e}");
                *self.doc.borrow_mut() = DocumentMut::new();
                self.broken.set(true);
                *self.problem.borrow_mut() = Some(e);
            }
        }

        *self.disk.borrow_mut() = read.ok();
    }

    /// Follow the changes others make to the file (an editor, a script).
    fn watch(self: &Rc<Self>) {
        let file = gio::File::for_path(&self.path);

        let monitor = match file.monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE) {
            Ok(monitor) => monitor,
            Err(e) => {
                log::warn!("cannot watch {}: {e}", self.path.display());
                return;
            }
        };

        let weak = Rc::downgrade(self);

        monitor.connect_changed(move |_, _, _, _| {
            let Some(store) = weak.upgrade() else { return };
            let read = store.read_file();

            // Our own write, or an event that changed nothing.
            if read.as_ref().ok() == store.disk.borrow().as_ref() {
                return;
            }

            // The file wins over what was not written yet.
            store.dirty.set(false);
            store.load(read);
            store.notify();
        });

        *self.monitor.borrow_mut() = Some(monitor);
    }

    /// Run `f` after every change: of a value, of the file, of the problem.
    pub fn connect(&self, f: impl Fn() + 'static) {
        self.listeners.borrow_mut().push(Rc::new(f));
    }

    fn notify(&self) {
        // A copy, so that a listener may use the store.
        let listeners = self.listeners.borrow().clone();

        for listener in listeners {
            listener();
        }
    }

    /// What is wrong with the file or the last change, if anything.
    pub fn problem(&self) -> Option<String> {
        self.problem.borrow().clone()
    }

    /// Whether glue-panel has to restart to see what was changed.
    pub fn panel_stale(&self) -> bool {
        self.panel_stale.get()
    }

    pub fn clear_panel_stale(&self) {
        self.panel_stale.set(false);
        self.notify();
    }

    pub fn default(&self, section: &str, key: &str) -> Option<Value> {
        lookup(&self.defaults, section, key)
    }

    /// The value in use: the user's, or the default.
    pub fn get(&self, section: &str, key: &str) -> Option<Value> {
        lookup(&self.doc.borrow(), section, key).or_else(|| self.default(section, key))
    }

    /// Whether the user's file has the key.
    pub fn is_set(&self, section: &str, key: &str) -> bool {
        let doc = self.doc.borrow();

        doc.get(section)
            .and_then(Item::as_table_like)
            .is_some_and(|t| t.contains_key(key))
    }

    /// The keys of a section, the default ones first and then the user's own.
    pub fn keys(&self, section: &str) -> Vec<String> {
        let doc = self.doc.borrow();
        let mut keys: Vec<String> = Vec::new();

        for source in [&self.defaults, &*doc] {
            let Some(table) = source.get(section).and_then(Item::as_table_like) else {
                continue;
            };

            for (key, _) in table.iter() {
                if !keys.iter().any(|k| k == key) {
                    keys.push(key.to_string());
                }
            }
        }

        keys
    }

    /// Set a value. One that is the default is taken out of the file.
    pub fn set(&self, section: &str, key: &str, value: Value) -> Result<(), String> {
        let is_default = self.default(section, key).as_ref() == Some(&value);

        self.change(section, |doc| {
            if is_default {
                remove(doc, section, key);
                Ok(())
            } else {
                insert(doc, section, key, &value)
            }
        })
    }

    /// Go back to the default: take the key out of the file.
    pub fn reset(&self, section: &str, key: &str) -> Result<(), String> {
        self.change(section, |doc| {
            remove(doc, section, key);
            Ok(())
        })
    }

    /// The sections there are: those of the defaults.
    pub fn sections(&self) -> Vec<String> {
        self.defaults
            .iter()
            .map(|(name, _)| name.to_string())
            .collect()
    }

    /// Whether the user's file sets anything in one of these sections.
    pub fn any_set(&self, sections: &[String]) -> bool {
        let doc = self.doc.borrow();

        sections.iter().any(|section| {
            doc.get(section)
                .and_then(Item::as_table_like)
                .is_some_and(|table| !table.is_empty())
        })
    }

    /// Go back to the defaults for everything in these sections: take their
    /// keys out of the file. The sections themselves stay, like the comments
    /// above them.
    pub fn reset_sections(&self, sections: &[String]) -> Result<(), String> {
        let panel = sections
            .iter()
            .any(|s| PANEL_SECTIONS.contains(&s.as_str()));

        self.change_any(panel, |doc| {
            for section in sections {
                if let Some(table) = doc.get_mut(section).and_then(Item::as_table_like_mut) {
                    table.clear();
                }
            }

            Ok(())
        })
    }

    /// Several changes of one section at once, taken together or not at all.
    pub fn change(
        &self,
        section: &str,
        edit: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
    ) -> Result<(), String> {
        self.change_any(PANEL_SECTIONS.contains(&section), edit)
    }

    /// A change to the document; `panel` for one that glue-panel only sees
    /// after a restart.
    fn change_any(
        &self,
        panel: bool,
        edit: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
    ) -> Result<(), String> {
        let result = self.try_change(edit);

        if result.is_ok() {
            self.dirty.set(true);
            self.schedule();

            if panel {
                self.panel_stale.set(true);
            }
        }

        *self.problem.borrow_mut() = result.clone().err();
        self.notify();
        result
    }

    /// Edit a copy of the document and keep it when the other programs
    /// would load the result.
    fn try_change(
        &self,
        edit: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.broken.get() {
            return Err(format!(
                "{} cannot be read; fix it by hand first",
                self.path.display()
            ));
        }

        let mut doc = self.doc.borrow().clone();
        edit(&mut doc)?;
        Config::from_user_str(&doc.to_string())?;
        *self.doc.borrow_mut() = doc;
        Ok(())
    }

    /// Put a value into a document being changed (see `change`).
    pub fn put(doc: &mut DocumentMut, section: &str, key: &str, value: &str) -> Result<(), String> {
        insert(doc, section, key, &Value::Text(value.to_string()))
    }

    /// The table `[section."name"]` of a document being changed (see
    /// `change`), made when it is not there: for the sections that have one
    /// table per thing they are about (the monitors).
    pub fn table<'a>(
        doc: &'a mut DocumentMut,
        section: &str,
        name: &str,
    ) -> Result<&'a mut dyn toml_edit::TableLike, String> {
        let parent = section_table(doc, section)?;

        if !parent.contains_key(name) {
            parent.insert(name, Item::Table(Table::new()));
        }

        parent
            .get_mut(name)
            .and_then(Item::as_table_like_mut)
            .ok_or_else(|| format!("`{section}.{name}` in config.toml is not a section"))
    }

    /// Take the table `[section."name"]` out of a document being changed.
    pub fn take_table(doc: &mut DocumentMut, section: &str, name: &str) {
        remove(doc, section, name);
    }

    /// Whether the user's file has the table `[section."name"]`.
    pub fn has_table(&self, section: &str, name: &str) -> bool {
        let doc = self.doc.borrow();

        doc.get(section)
            .and_then(Item::as_table_like)
            .and_then(|table| table.get(name))
            .is_some_and(Item::is_table_like)
    }

    /// A section of the user's file as it is written, to put it back later
    /// (`restore`); `None` when the file does not have it.
    pub fn section(&self, section: &str) -> Option<Item> {
        self.doc.borrow().get(section).cloned()
    }

    /// Put a section back the way `section` gave it.
    pub fn restore(&self, section: &str, item: Option<Item>) -> Result<(), String> {
        self.change(section, |doc| {
            match item {
                Some(item) => {
                    doc.insert(section, item);
                }
                None => take_section(doc, section),
            }

            Ok(())
        })
    }

    /// Take a key out of a document being changed (see `change`).
    pub fn take(doc: &mut DocumentMut, section: &str, key: &str) {
        remove(doc, section, key);
    }

    /// Write the file a moment from now, once for all changes until then.
    fn schedule(&self) {
        if self.timer.borrow().is_some() {
            return;
        }

        let weak = self.me.clone();

        let id = glib::timeout_add_local_once(Duration::from_millis(SAVE_DELAY), move || {
            if let Some(store) = weak.upgrade() {
                store.timer.borrow_mut().take();
                store.flush();
            }
        });

        *self.timer.borrow_mut() = Some(id);
    }

    /// Write what was changed now, and have gluewm read it.
    pub fn flush(&self) {
        if !self.dirty.replace(false) {
            return;
        }

        let text = self.doc.borrow().to_string();

        if let Err(e) = self.write_file(&text) {
            *self.problem.borrow_mut() = Some(format!("cannot write {}: {e}", self.path.display()));
            self.notify();
            return;
        }

        *self.disk.borrow_mut() = Some(text);
        self.apply();
    }

    /// Make the file when there is none, for an editor to open.
    pub fn ensure_file(&self) {
        if self.path.exists() {
            return;
        }

        if let Err(e) = self.write_file(HEADER) {
            log::error!("cannot write {}: {e}", self.path.display());
            return;
        }

        *self.disk.borrow_mut() = Some(HEADER.to_string());
        *self.doc.borrow_mut() = HEADER.parse().unwrap_or_default();
    }

    /// Have gluewm read the configuration again. Without a gluewm to tell,
    /// the file is still written, for the next session.
    pub fn apply(&self) {
        if let Err(e) = wm::reload() {
            log::warn!("configuration saved, not applied: {e}");
        }
    }

    /// Replace the file in one step, so that no program reads half of it.
    fn write_file(&self, text: &str) -> std::io::Result<()> {
        // A link is written through, to the file it points at.
        let target = std::fs::canonicalize(&self.path).unwrap_or_else(|_| self.path.clone());

        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir)?;
        }

        let temporary = target.with_extension("toml.tmp");

        let replace = || {
            let mut file = std::fs::File::create(&temporary)?;

            // The new file is the user's old one to everybody else: one
            // that was made private stays private.
            if let Ok(old) = std::fs::metadata(&target) {
                let _ = file.set_permissions(old.permissions());
            }

            file.write_all(text.as_bytes())?;

            // On disk before it takes the place of the old file, which a
            // crash would otherwise leave empty.
            file.sync_all()?;

            std::fs::rename(&temporary, &target)
        };

        replace().inspect_err(|_| {
            let _ = std::fs::remove_file(&temporary);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> DocumentMut {
        text.parse().expect("test document is valid TOML")
    }

    #[test]
    fn values_are_read_and_written() {
        let mut d = doc("[idle]\nlock = 10 # minutes\n\n[panel]\nmodules = [\"clock\"]\n");
        assert_eq!(lookup(&d, "idle", "lock"), Some(Value::Int(10)));
        assert_eq!(lookup(&d, "idle", "screen_off"), None);
        let list = Value::List(vec!["clock".into()]);
        assert_eq!(lookup(&d, "panel", "modules"), Some(list));
        insert(&mut d, "idle", "lock", &Value::Int(5)).unwrap();
        insert(&mut d, "desktop", "color", &Value::Text("#000000".into())).unwrap();
        let text = d.to_string();
        let again = doc(&text);
        let color = Value::Text("#000000".into());
        assert_eq!(lookup(&again, "idle", "lock"), Some(Value::Int(5)));
        assert_eq!(lookup(&again, "desktop", "color"), Some(color));

        // The comment at the end of the changed line is still there.
        assert!(text.contains("# minutes"), "{text}");

        assert!(Config::from_user_str(&text).is_ok(), "{text}");
    }

    #[test]
    fn tables_of_a_section() {
        let mut d = doc("# mine\n[idle]\nlock = 5\n");
        let table = Store::table(&mut d, "monitor", "Dell U2720Q 7XK2F").unwrap();
        table.insert("scale", Item::Value(1.5.into()));
        let table = Store::table(&mut d, "monitor", "Dell U2720Q 7XK2F").unwrap();
        table.insert("mode", Item::Value("3840x2160@60".into()));
        Store::table(&mut d, "monitor", "DP-1").unwrap();
        let text = d.to_string();
        let cfg = Config::from_user_str(&text).expect(&text);
        let dell = &cfg.monitor["Dell U2720Q 7XK2F"];
        assert_eq!(dell.scale, Some(1.5));
        assert_eq!(
            dell.mode.map(|m| m.to_string()),
            Some("3840x2160@60".into())
        );
        assert!(cfg.monitor.contains_key("DP-1"));
        assert!(text.contains("# mine"), "{text}");
        Store::take_table(&mut d, "monitor", "DP-1");
        let cfg = Config::from_user_str(&d.to_string()).unwrap();
        assert_eq!(cfg.monitor.len(), 1);
    }

    #[test]
    fn a_section_taken_out_leaves_the_comments() {
        for before in ["[idle]\nlock = 5\n# height = 40\n", HEADER] {
            let mut d = doc(before);
            let table = Store::table(&mut d, "monitor", "DP-1").unwrap();
            table.insert("scale", Item::Value(2.0.into()));
            assert_ne!(d.to_string(), before);
            take_section(&mut d, "monitor");
            assert_eq!(d.to_string(), before);
        }
    }

    #[test]
    fn removing_leaves_the_rest() {
        let mut d = doc("# mine\n[idle]\n# never\nlock = 0\nscreen_off = 3\n");
        remove(&mut d, "idle", "screen_off");
        remove(&mut d, "panel", "height");
        let text = d.to_string();
        assert_eq!(lookup(&d, "idle", "screen_off"), None);
        assert_eq!(lookup(&d, "idle", "lock"), Some(Value::Int(0)));
        assert!(text.contains("# mine"), "{text}");
        assert!(text.contains("# never"), "{text}");
    }

    #[test]
    fn comments_of_an_empty_file_stay_on_top() {
        let mut d = doc(HEADER);
        insert(&mut d, "bindings", "Super+x", &Value::Text("close".into())).unwrap();
        let text = d.to_string();
        assert!(text.starts_with(HEADER), "{text}");
        let value = lookup(&doc(&text), "bindings", "Super+x");
        assert_eq!(value, Some(Value::Text("close".into())));
    }

    #[test]
    fn comments_at_the_end_stay_above_a_new_section() {
        let mut d = doc("[idle]\nlock = 5\n# height = 40\n");
        insert(&mut d, "desktop", "color", &Value::Text("#000000".into())).unwrap();
        let text = d.to_string();
        let comment = text.find("# height").expect("the comment is kept");
        let section = text.find("[desktop]").expect("the section is added");
        assert!(comment < section, "{text}");
        assert!(Config::from_user_str(&text).is_ok(), "{text}");
    }
}
