//! The clipboard history on screen: a picker (picker.rs) over the texts
//! that were copied (clipboard.rs). The `clipboard` action of gluewm puts it
//! up and takes it down.

use crate::clipboard::{self, History, Item};
use crate::picker::{self, Picker, Source};
use crate::wmclient::{focused_monitor, WmClient};
use crate::Hub;
use glue_common::config;
use gtk::gdk;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

/// How much of a text a row shows at most, in characters.
const PREVIEW_LENGTH: usize = 300;

/// Stands for a line break in a row, which is a single line.
const LINE_BREAK: &str = "  ⏎  ";

/// The line under the list.
const KEYS: &str =
    "Enter  Copy      Shift+Enter  Copy title      Shift+Delete  Forget      Ctrl+Shift+Delete  Forget all";

/// The clipboard history of the session; it is on screen while it has a
/// view.
pub struct Clipboard {
    app: gtk::Application,
    cfg: config::Clipboard,
    /// Height of a row of the list with its gap, which follows the font size.
    row_height: i32,
    wm: Rc<WmClient>,
    history: Rc<History>,
    view: RefCell<Option<Rc<Picker>>>,
}

impl Clipboard {
    /// Keep the history from now on, and show it whenever gluewm asks for
    /// it. It stays for as long as the panel runs.
    pub fn start(app: &gtk::Application, hub: &Rc<Hub>) {
        let clipboard = Rc::new(Clipboard {
            app: app.clone(),
            cfg: hub.cfg.clipboard.clone(),
            row_height: hub.cfg.panel.font_size * 2 + 20,
            wm: hub.wm.clone(),
            history: History::start(&hub.cfg.clipboard),
            view: RefCell::default(),
        });

        // Something was copied, or a title arrived, while the list is up.
        clipboard
            .history
            .changed
            .connect_weak(&clipboard, |clipboard| {
                let view = clipboard.view.borrow().clone();

                if let Some(view) = view {
                    view.refresh();
                }
            });

        // The handler keeps the clipboard alive.
        hub.wm.clipboard.connect(move || clipboard.toggle());
    }

    fn toggle(self: &Rc<Self>) {
        if self.view.borrow().is_some() {
            self.close();
        } else {
            self.open();
        }
    }

    fn open(self: &Rc<Self>) {
        let options = picker::Options {
            name: "glue-clipboard",
            width: self.cfg.width,
            rows: self.cfg.rows,
            row_height: self.row_height,
            placeholder: "Search the clipboard history",
            nothing: "Nothing found",
            hint: "Copy  ↵",
            footer: KEYS,
        };

        let source = Rc::new(Copies {
            clipboard: Rc::downgrade(self),
            clearing: Cell::new(Clearing::No),
        });

        let monitor = focused_monitor(&self.wm);
        let view = Picker::open(&self.app, monitor.as_ref(), options, source);
        *self.view.borrow_mut() = Some(view);
    }

    fn close(&self) {
        // Taken out first: closing the window must not find it borrowed.
        let view = self.view.borrow_mut().take();

        if let Some(view) = view {
            view.window.destroy();
        }
    }
}

/// What the clipboard's picker lists; the keys of its rows are item ids.
struct Copies {
    clipboard: Weak<Clipboard>,
    clearing: Cell<Clearing>,
}

/// Where forgetting everything stands: it is asked for once, and happens
/// when it is asked for again.
#[derive(Clone, Copy, PartialEq)]
enum Clearing {
    No,
    /// Asked for, with the keys still down. A key that is held repeats, and
    /// that is not asking again.
    Held,
    /// Asked for, and the keys were let go of.
    Asked,
}

/// The widgets of a row of the list: text, title, age.
fn row_parts(row: &gtk::Box) -> Option<(gtk::Label, gtk::Label, gtk::Label)> {
    let text = row.first_child()?;
    let title = text.next_sibling()?;
    let about = title.next_sibling()?;

    Some((
        text.downcast().ok()?,
        title.downcast().ok()?,
        about.downcast().ok()?,
    ))
}

/// A text as a row shows it: its start, on one line.
fn preview(text: &str) -> String {
    let mut shown = text.trim();

    // What all links begin with only takes room; a search still finds it.
    if clipboard::is_link(shown) {
        shown = shown
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_start_matches("www.");
    }

    let lines: Vec<String> = shown
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect();

    lines
        .join(LINE_BREAK)
        .chars()
        .take(PREVIEW_LENGTH)
        .collect()
}

/// How long ago something was, in words.
fn age(date: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());

    let minutes = now.saturating_sub(date) / 60;

    match minutes {
        0 => "now".into(),
        1..=59 => format!("{minutes} min"),
        60..=1439 => format!("{} h", minutes / 60),
        _ => format!("{} d", minutes / 1440),
    }
}

/// What a row says about an item besides its text.
fn about(item: &Item) -> String {
    match item.text.lines().count() {
        0 | 1 => age(item.date),
        lines => format!("{lines} lines  ·  {}", age(item.date)),
    }
}

impl Copies {
    /// The item a key stands for.
    fn item(&self, key: &str) -> Option<Rc<Item>> {
        self.clipboard.upgrade()?.history.by_id(key.parse().ok()?)
    }
}

impl Source for Copies {
    fn search(&self, query: &str) -> Vec<String> {
        let Some(clipboard) = self.clipboard.upgrade() else {
            return Vec::new();
        };

        let found = clipboard.history.search(query);
        found.iter().map(|item| item.id.to_string()).collect()
    }

    fn build_row(&self, row: &gtk::Box) {
        let text = picker::row_label("clip-text");
        text.set_hexpand(true);
        row.append(&text);
        row.append(&picker::row_label("clip-title"));
        let about = gtk::Label::new(None);
        about.add_css_class("clip-about");
        row.append(&about);
    }

    fn fill_row(&self, row: &gtk::Box, key: &str) {
        let (Some(item), Some((text, title, about_label))) = (self.item(key), row_parts(row))
        else {
            return;
        };

        text.set_text(&preview(&item.text));
        title.set_text(&item.title);
        title.set_visible(!item.title.is_empty());
        about_label.set_text(&about(&item));
    }

    /// Copy the item again; with Shift, the title of its page.
    fn activate(&self, key: &str, modifiers: gdk::ModifierType) {
        let (Some(clipboard), Some(item)) = (self.clipboard.upgrade(), self.item(key)) else {
            return;
        };

        let text = if modifiers.contains(gdk::ModifierType::SHIFT_MASK) {
            &item.title
        } else {
            &item.text
        };

        // An item without a title: nothing to copy, and the list stays.
        if text.is_empty() {
            return;
        }

        clipboard.close();
        clipboard.history.copy(text);
    }

    fn key(&self, picker: &Picker, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
        let Some(clipboard) = self.clipboard.upgrade() else {
            return false;
        };

        let shift = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
        let ctrl = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
        let delete = matches!(key, gdk::Key::Delete | gdk::Key::KP_Delete);

        // Forgetting everything takes the keys twice.
        if delete && shift && ctrl {
            match self.clearing.get() {
                Clearing::No => {
                    let count = clipboard.history.count();
                    self.clearing.set(Clearing::Held);

                    picker.set_footer(&format!(
                        "Ctrl+Shift+Delete again forgets all {count} items; any other key keeps them"
                    ));
                }
                Clearing::Held => {}
                Clearing::Asked => {
                    self.clearing.set(Clearing::No);
                    picker.set_footer(KEYS);
                    clipboard.history.clear();
                }
            }

            return true;
        }

        // Modifier keys on their own are on the way to the second time.
        let modifier = matches!(
            key,
            gdk::Key::Shift_L | gdk::Key::Shift_R | gdk::Key::Control_L | gdk::Key::Control_R
        );

        if self.clearing.get() != Clearing::No && !modifier {
            self.clearing.set(Clearing::No);
            picker.set_footer(KEYS);
        }

        if delete && shift {
            let selected = picker.selected().and_then(|key| key.parse().ok());

            // The list follows by way of the history's signal.
            if let Some(id) = selected {
                clipboard.history.delete(id);
            }

            return true;
        }

        false
    }

    fn key_released(&self, key: gdk::Key) {
        let delete = matches!(key, gdk::Key::Delete | gdk::Key::KP_Delete);

        if delete && self.clearing.get() == Clearing::Held {
            self.clearing.set(Clearing::Asked);
        }
    }

    fn dismiss(&self) {
        if let Some(clipboard) = self.clipboard.upgrade() {
            clipboard.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews() {
        assert_eq!(preview("https://www.example.com/a"), "example.com/a");
        assert_eq!(preview("  two   words "), "two words");
        assert_eq!(preview("a\n\n   b\n"), format!("a{LINE_BREAK}b"));
        assert_eq!(preview(&"x".repeat(1000)).len(), PREVIEW_LENGTH);
    }
}
