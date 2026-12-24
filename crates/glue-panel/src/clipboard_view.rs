//! The clipboard history on screen: a picker (picker.rs) over the texts
//! that were copied (clipboard.rs). The `clipboard` action of gluewm puts it
//! up and takes it down.

use crate::clipboard::{self, History, Item};
use crate::picker::{self, Picker, Source};
use crate::ui;
use crate::wmclient::{focused_monitor, WmClient};
use crate::Hub;
use glue_common::config;
use gtk::prelude::*;
use gtk::{cairo, gdk};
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

/// What a copied text is, which the mark in front of its row tells: by its
/// shape, and by its color (style.rs).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// A link to a web page: a globe.
    Link,
    /// A single line: one bar.
    Line,
    /// Several lines: a stack of bars.
    Lines,
}

impl Kind {
    const ALL: [Kind; 3] = [Kind::Link, Kind::Line, Kind::Lines];

    fn of(text: &str) -> Kind {
        let text = text.trim();

        if clipboard::is_link(text) {
            Kind::Link
        } else if text.lines().nth(1).is_some() {
            Kind::Lines
        } else {
            Kind::Line
        }
    }

    /// The CSS class of the mark of this kind.
    fn class(self) -> &'static str {
        match self {
            Kind::Link => "clip-link",
            Kind::Line => "clip-line",
            Kind::Lines => "clip-lines",
        }
    }
}

/// The clipboard history of the session; it is on screen while it has a
/// view.
pub struct Clipboard {
    app: gtk::Application,
    cfg: config::Clipboard,
    /// Height of a row of the list with its gap, which follows the font size.
    row_height: i32,
    /// Width and height of the mark of a row, which follow the font size.
    mark_size: i32,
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
            // Tighter than the launcher's rows: this is a list of texts to
            // read down, with no icons to make room for.
            row_height: hub.cfg.panel.font_size * 2 + 6,
            mark_size: hub.cfg.panel.font_size,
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
            mark_size: self.mark_size,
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
    mark_size: i32,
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

/// The widgets of a row of the list: mark, text, title, age.
type RowParts = (gtk::DrawingArea, gtk::Label, gtk::Label, gtk::Label);

/// The widgets of a row made by `build_row`.
fn row_parts(row: &gtk::Box) -> Option<RowParts> {
    let mark = row.first_child()?;
    let text = mark.next_sibling()?;
    let title = text.next_sibling()?;
    let about = title.next_sibling()?;

    Some((
        mark.downcast().ok()?,
        text.downcast().ok()?,
        title.downcast().ok()?,
        about.downcast().ok()?,
    ))
}

/// The mark in front of a row. It draws the kind its CSS class names
/// (`Kind::class`), in the color that class gives it, so a row that is used
/// again for another item only has to change the class.
fn mark(size: i32) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.add_css_class("clip-mark");
    area.set_content_width(size);
    area.set_content_height(size);
    area.set_valign(gtk::Align::Center);

    area.set_draw_func(|area, cr, width, height| {
        let kind = Kind::ALL
            .into_iter()
            .find(|kind| area.has_css_class(kind.class()));

        let color = area.color();

        cr.set_source_rgba(
            color.red().into(),
            color.green().into(),
            color.blue().into(),
            color.alpha().into(),
        );

        let size = f64::from(width.min(height));

        // A square in the middle of the room there is.
        cr.translate(
            (f64::from(width) - size) / 2.0,
            (f64::from(height) - size) / 2.0,
        );

        // A drawing that fails leaves the mark empty, no more: there is
        // nothing to do about it here.
        let _ = match kind {
            Some(Kind::Link) => draw_globe(cr, size),
            Some(Kind::Line) => draw_bars(cr, size, 1),
            Some(Kind::Lines) => draw_bars(cr, size, 3),
            None => Ok(()),
        };
    });

    area
}

/// Draw a globe in a square of `size`: its outline, a meridian, the equator.
fn draw_globe(cr: &cairo::Context, size: f64) -> Result<(), cairo::Error> {
    let width = (size / 11.0).max(1.2);
    let (middle, radius) = (size / 2.0, (size - width) / 2.0);
    let turn = std::f64::consts::TAU;
    cr.set_line_width(width);
    cr.arc(middle, middle, radius, 0.0, turn);
    cr.stroke()?;

    // The meridian is the outline made narrow; the pen is put back to its
    // shape before it draws, so that the line is as thick all around.
    cr.save()?;
    cr.translate(middle, middle);
    cr.scale(0.45, 1.0);
    cr.arc(0.0, 0.0, radius, 0.0, turn);
    cr.restore()?;
    cr.stroke()?;

    cr.move_to(middle - radius, middle);
    cr.line_to(middle + radius, middle);
    cr.stroke()
}

/// Draw `count` lines of text as bars in a square of `size`: one across the
/// middle, or a stack whose last one is short, like the end of a paragraph.
fn draw_bars(cr: &cairo::Context, size: f64, count: u32) -> Result<(), cairo::Error> {
    let thick = (size / 6.0).round().max(2.0);
    let pitch = size * 0.32;
    let first = size / 2.0 - pitch * f64::from(count - 1) / 2.0;
    cr.set_line_width(thick);
    cr.set_line_cap(cairo::LineCap::Round);

    for bar in 0..count {
        let y = first + pitch * f64::from(bar);
        let short = count > 1 && bar == count - 1;
        let length = if short { 0.6 } else { 1.0 };

        // The round ends reach half the thickness beyond the line.
        cr.move_to(thick / 2.0, y);
        cr.line_to(thick / 2.0 + (size - thick) * length, y);
        cr.stroke()?;
    }

    Ok(())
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
        row.append(&mark(self.mark_size));
        let text = picker::row_label("clip-text");
        text.set_hexpand(true);
        row.append(&text);
        row.append(&picker::row_label("clip-title"));
        let about = gtk::Label::new(None);
        about.add_css_class("clip-about");
        row.append(&about);
    }

    fn fill_row(&self, row: &gtk::Box, key: &str) {
        let (Some(item), Some((mark, text, title, about_label))) = (self.item(key), row_parts(row))
        else {
            return;
        };

        let kind = Kind::of(&item.text);

        for each in Kind::ALL {
            ui::set_class(&mark, each.class(), each == kind);
        }

        mark.queue_draw();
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
    fn kinds() {
        assert_eq!(Kind::of("https://example.com/a\n"), Kind::Link);
        assert_eq!(Kind::of("https://example.com and more"), Kind::Line);
        assert_eq!(Kind::of("  one line \n"), Kind::Line);
        assert_eq!(Kind::of("one\ntwo"), Kind::Lines);
    }

    #[test]
    fn previews() {
        assert_eq!(preview("https://www.example.com/a"), "example.com/a");
        assert_eq!(preview("  two   words "), "two words");
        assert_eq!(preview("a\n\n   b\n"), format!("a{LINE_BREAK}b"));
        assert_eq!(preview(&"x".repeat(1000)).len(), PREVIEW_LENGTH);
    }
}
