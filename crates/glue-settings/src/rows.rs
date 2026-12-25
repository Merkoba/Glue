//! The row of a setting: its name, what it is for, the control that edits
//! its key in the store, and a button back to the default.

use crate::pages::{Kind, Options, Setting};
use crate::store::{Store, Value};
use glue_common::config::{self, Color};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::Cell;
use std::rc::Rc;

/// Width of the text controls in pixels.
const TEXT_WIDTH: i32 = 300;
/// Height of the control of a list with one entry per line.
const LINES_HEIGHT: i32 = 96;

/// A built row, and the words a search finds it by.
pub struct Row {
    pub widget: gtk::Widget,
    pub words: String,
}

/// The key a row edits.
struct Slot {
    store: Rc<Store>,
    section: &'static str,
    key: String,
    /// The control is being given the value of the store, which is not a
    /// change by the user.
    loading: Cell<bool>,
}

impl Slot {
    fn get(&self) -> Option<Value> {
        self.store.get(self.section, &self.key)
    }

    /// Take a value from the control. A failure is shown by the window,
    /// which the store tells about it.
    fn set(&self, value: Value) {
        if self.loading.get() || self.get().as_ref() == Some(&value) {
            return;
        }

        let _ = self.store.set(self.section, &self.key, value);
    }

    fn reset(&self) {
        let _ = self.store.reset(self.section, &self.key);
    }

    fn text(&self) -> String {
        match self.get() {
            Some(Value::Text(text)) => text,
            _ => String::new(),
        }
    }

    fn list(&self) -> Vec<String> {
        match self.get() {
            Some(Value::List(list)) => list,
            _ => Vec::new(),
        }
    }
}

/// Shows the value of the store in a control.
type Refresh = Box<dyn Fn()>;

/// Have the wheel scroll the page over a control that would change its value
/// with it: a setting must not change because the pointer happened to be
/// over it.
pub(crate) fn wheel_scrolls_page(widget: &impl IsA<gtk::Widget>) {
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    scroll.set_propagation_phase(gtk::PropagationPhase::Capture);

    scroll.connect_scroll(|scroll, _, dy| {
        let page = scroll
            .widget()
            .and_then(|w| w.ancestor(gtk::ScrolledWindow::static_type()))
            .and_downcast::<gtk::ScrolledWindow>();

        if let Some(page) = page {
            let adjustment = page.vadjustment();
            adjustment.set_value(adjustment.value() + dy * adjustment.step_increment());
        }

        glib::Propagation::Stop
    });

    widget.add_controller(scroll);
}

/// Run `commit` when an entry is done with: on Enter and when the focus
/// leaves it. Not on every letter, which would apply half-typed values.
pub(crate) fn on_commit(entry: &gtk::Entry, commit: impl Fn() + Clone + 'static) {
    let on_enter = commit.clone();
    entry.connect_activate(move |_| on_enter());
    let focus = gtk::EventControllerFocus::new();
    focus.connect_leave(move |_| commit());
    entry.add_controller(focus);
}

fn switch(slot: &Rc<Slot>) -> (gtk::Widget, Refresh) {
    let switch = gtk::Switch::new();
    let s = slot.clone();
    switch.connect_active_notify(move |switch| s.set(Value::Bool(switch.is_active())));
    let (s, w) = (slot.clone(), switch.clone());

    let refresh = move || {
        if let Some(Value::Bool(on)) = s.get() {
            w.set_active(on);
        }
    };

    (switch.upcast(), Box::new(refresh))
}

fn number(slot: &Rc<Slot>, min: i64, max: i64, step: i64) -> (gtk::Widget, Refresh) {
    let spin = gtk::SpinButton::with_range(min as f64, max as f64, step as f64);
    spin.set_numeric(true);
    wheel_scrolls_page(&spin);
    let s = slot.clone();
    spin.connect_value_changed(move |spin| s.set(Value::Int(spin.value_as_int() as i64)));
    let (s, w) = (slot.clone(), spin.clone());

    let refresh = move || {
        if let Some(Value::Int(n)) = s.get() {
            w.set_value(n as f64);
        }
    };

    (spin.upcast(), Box::new(refresh))
}

fn slider(slot: &Rc<Slot>, min: f64, max: f64) -> (gtk::Widget, Refresh) {
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, 0.05);
    scale.set_size_request(TEXT_WIDTH, -1);
    scale.set_draw_value(true);
    scale.set_digits(2);
    scale.set_value_pos(gtk::PositionType::Left);
    scale.add_mark(0.0, gtk::PositionType::Bottom, None);
    wheel_scrolls_page(&scale);
    let s = slot.clone();

    // Two decimals, so that the file does not get 0.30000000000000004.
    scale.connect_value_changed(move |scale| {
        s.set(Value::Float((scale.value() * 100.0).round() / 100.0))
    });

    let (s, w) = (slot.clone(), scale.clone());

    let refresh = move || match s.get() {
        Some(Value::Float(v)) => w.set_value(v),
        // A whole number is a fine way to write one.
        Some(Value::Int(v)) => w.set_value(v as f64),
        _ => {}
    };

    (scale.upcast(), Box::new(refresh))
}

fn choice(slot: &Rc<Slot>, options: Options) -> (gtk::Widget, Refresh) {
    let labels: Vec<&str> = options.iter().map(|(_, label)| *label).collect();
    let dropdown = gtk::DropDown::from_strings(&labels);
    let s = slot.clone();

    dropdown.connect_selected_notify(move |dropdown| {
        if let Some((value, _)) = options.get(dropdown.selected() as usize) {
            s.set(Value::Text(value.to_string()));
        }
    });

    let (s, w) = (slot.clone(), dropdown.clone());

    let refresh = move || {
        let text = s.text();

        let index = options
            .iter()
            .position(|(value, _)| value.eq_ignore_ascii_case(&text));

        // A value that is none of the options shows none of them.
        w.set_selected(index.map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
    };

    (dropdown.upcast(), Box::new(refresh))
}

fn text(slot: &Rc<Slot>) -> (gtk::Widget, Refresh) {
    let entry = gtk::Entry::new();
    entry.set_width_request(TEXT_WIDTH);
    let (s, w) = (slot.clone(), entry.clone());

    // Only what was edited: a value written with spaces around it in the
    // file must not be rewritten because the focus passed through.
    on_commit(&entry, move || {
        if w.text() != s.text() {
            s.set(Value::Text(w.text().trim().to_string()));
        }
    });

    let (s, w) = (slot.clone(), entry.clone());

    let refresh = move || {
        let text = s.text();

        // Only when it differs, to leave the cursor where it is.
        if w.text() != text {
            w.set_text(&text);
        }
    };

    (entry.upcast(), Box::new(refresh))
}

/// The entries of a list written with `separator` between them. Empty
/// entries count where something follows them: the place in the list is
/// what pairs a keyboard variant with its layout.
fn split(text: &str, separator: char) -> Vec<String> {
    let mut entries: Vec<String> = text
        .split(separator)
        .map(|entry| entry.trim().to_string())
        .collect();

    while entries.last().is_some_and(String::is_empty) {
        entries.pop();
    }

    entries
}

fn words(slot: &Rc<Slot>) -> (gtk::Widget, Refresh) {
    let entry = gtk::Entry::new();
    entry.set_width_request(TEXT_WIDTH);
    let (s, w) = (slot.clone(), entry.clone());

    // Only what was edited (see `text`).
    on_commit(&entry, move || {
        if w.text() != s.list().join(", ") {
            s.set(Value::List(split(&w.text(), ',')));
        }
    });

    let (s, w) = (slot.clone(), entry.clone());

    let refresh = move || {
        let list = s.list();

        if split(&w.text(), ',') != list {
            w.set_text(&list.join(", "));
        }
    };

    (entry.upcast(), Box::new(refresh))
}

fn lines(slot: &Rc<Slot>) -> (gtk::Widget, Refresh) {
    let view = gtk::TextView::new();
    view.add_css_class("lines");
    view.set_monospace(true);
    let frame = gtk::ScrolledWindow::new();
    frame.add_css_class("lines-frame");
    frame.set_size_request(TEXT_WIDTH, LINES_HEIGHT);
    frame.set_child(Some(&view));

    let content = |view: &gtk::TextView| {
        let buffer = view.buffer();
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
        split(&text, '\n')
    };

    let (s, w) = (slot.clone(), view.clone());
    let focus = gtk::EventControllerFocus::new();

    // Only what was edited (see `text`).
    focus.connect_leave(move |_| {
        let buffer = w.buffer();
        let written = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);

        if written != s.list().join("\n") {
            s.set(Value::List(content(&w)));
        }
    });

    view.add_controller(focus);
    let (s, w) = (slot.clone(), view.clone());

    let refresh = move || {
        let list = s.list();

        if content(&w) != list {
            w.buffer().set_text(&list.join("\n"));
        }
    };

    (frame.upcast(), Box::new(refresh))
}

fn flags(slot: &Rc<Slot>, options: Options) -> (gtk::Widget, Refresh) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.add_css_class("linked");

    let buttons: Rc<Vec<gtk::ToggleButton>> = Rc::new(
        options
            .iter()
            .map(|(_, label)| gtk::ToggleButton::with_label(label))
            .collect(),
    );

    for button in buttons.iter() {
        let (s, all) = (slot.clone(), Rc::downgrade(&buttons));

        button.connect_toggled(move |_| {
            let Some(all) = all.upgrade() else { return };

            let on = options
                .iter()
                .zip(all.iter())
                .filter(|(_, button)| button.is_active())
                .map(|((value, _), _)| value.to_string())
                .collect();

            s.set(Value::List(on));
        });

        row.append(button);
    }

    let s = slot.clone();

    let refresh = move || {
        let list = s.list();

        for ((value, _), button) in options.iter().zip(buttons.iter()) {
            button.set_active(list.iter().any(|v| v == value));
        }
    };

    (row.upcast(), Box::new(refresh))
}

/// "#rrggbb", or "#rrggbbaa" for a color that lets something through.
fn hex(rgba: &gdk::RGBA) -> String {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;

    let (r, g, b, a) = (
        byte(rgba.red()),
        byte(rgba.green()),
        byte(rgba.blue()),
        byte(rgba.alpha()),
    );

    if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

/// Whether GTK can show the dialog whose settings have this schema. GTK
/// does not report a schema that is missing: it ends the program. That is
/// the case for a binary run as it was built on a system that keeps the
/// schemas of every package apart (NixOS), where only the installed,
/// wrapped program is told where they are.
fn dialog_usable(schema: &str) -> bool {
    let found = gio::SettingsSchemaSource::default()
        .is_some_and(|source| source.lookup(schema, true).is_some());

    if !found {
        log::warn!("GTK's settings schema {schema} is not installed; doing without its dialog");
    }

    found
}

thread_local! {
    /// Looked up once: every color and file row asks.
    static COLOR_DIALOG: bool = dialog_usable("org.gtk.gtk4.Settings.ColorChooser");
    static FILE_DIALOG: bool = dialog_usable("org.gtk.gtk4.Settings.FileChooser");
}

/// A color: a sample of it, which opens GTK's color dialog where there is
/// one, and the color as it is written, to type or paste.
fn color(slot: &Rc<Slot>, alpha: bool) -> (gtk::Widget, Refresh) {
    let entry = gtk::Entry::new();
    entry.set_width_chars(10);
    entry.set_max_width_chars(10);
    let (s, w) = (slot.clone(), entry.clone());

    on_commit(&entry, move || {
        let written = w.text().trim().to_lowercase();

        if written == s.text() {
            return;
        }

        // Without alpha, where the color has to cover what is behind it.
        match Color::parse(&written) {
            Some(c) if alpha || c.a == 255 => s.set(Value::Text(written)),
            _ => w.set_text(&s.text()),
        }
    });

    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);

    let rgba = |c: Color| {
        let part = |v: u8| v as f32 / 255.0;
        gdk::RGBA::new(part(c.r), part(c.g), part(c.b), part(c.a))
    };

    // Shows the color in the sample, whichever kind it is.
    let show: Box<dyn Fn(Color)> = if COLOR_DIALOG.with(|usable| *usable) {
        let dialog = gtk::ColorDialog::new();
        dialog.set_with_alpha(alpha);
        let button = gtk::ColorDialogButton::new(Some(dialog));
        let s = slot.clone();
        button.connect_rgba_notify(move |button| s.set(Value::Text(hex(&button.rgba()))));
        row.append(&button);

        Box::new(move |c| {
            // Compared as written: the button's own color has more digits.
            if hex(&button.rgba()) != hex(&rgba(c)) {
                button.set_rgba(&rgba(c));
            }
        })
    } else {
        let shown = Rc::new(Cell::new(None::<Color>));
        let sample = gtk::DrawingArea::new();
        sample.set_content_width(40);
        sample.set_content_height(28);
        let drawn = shown.clone();

        sample.set_draw_func(move |_, cr, width, height| {
            if let Some(c) = drawn.get() {
                let (c, size) = (rgba(c), (f64::from(width), f64::from(height)));
                let (red, green, blue) = (c.red().into(), c.green().into(), c.blue().into());
                cr.set_source_rgba(red, green, blue, c.alpha().into());
                cr.rectangle(0.0, 0.0, size.0, size.1);

                // Nothing to do about a sample that cannot be painted.
                let _ = cr.fill();
            }
        });

        row.append(&sample);

        Box::new(move |c| {
            shown.set(Some(c));
            sample.queue_draw();
        })
    };

    row.append(&entry);
    let (s, w) = (slot.clone(), entry.clone());

    let refresh = move || {
        let text = s.text();

        if w.text() != text {
            w.set_text(&text);
        }

        if let Some(c) = Color::parse(&text) {
            show(c);
        }
    };

    (row.upcast(), Box::new(refresh))
}

/// A file name as the config writes it: with `~/` for the home directory.
fn short_path(path: &std::path::Path) -> String {
    match path.strip_prefix(config::home_dir()) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// An image file: its name, and a button to choose one. A key without a
/// default (the wallpaper of one workspace) is taken out of the file when
/// the name is emptied.
fn file(slot: &Rc<Slot>) -> (gtk::Widget, Refresh) {
    let entry = gtk::Entry::new();
    entry.set_width_request(TEXT_WIDTH - 90);
    let optional = slot.store.default(slot.section, &slot.key).is_none();

    if optional {
        entry.set_placeholder_text(Some("Same as above"));
    }

    let commit = {
        let (s, w) = (slot.clone(), entry.clone());

        move || {
            // Nothing was typed: an unset key and an empty one look the
            // same here, and neither must turn into the other.
            if w.text() == s.text() {
                return;
            }

            let name = w.text().trim().to_string();

            if !optional || !name.is_empty() {
                s.set(Value::Text(name));
            } else if s.store.is_set(s.section, &s.key) && !s.loading.get() {
                s.reset();
            }
        }
    };

    on_commit(&entry, commit.clone());
    let choose = gtk::Button::with_label("Choose…");
    let w = entry.clone();

    choose.connect_clicked(move |button| {
        let images = gtk::FileFilter::new();
        images.set_name(Some("Images"));
        images.add_pixbuf_formats();
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&images);
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Choose an image");
        dialog.set_filters(Some(&filters));
        let window = button.root().and_downcast::<gtk::Window>();
        let (w, commit) = (w.clone(), commit.clone());

        dialog.open(window.as_ref(), gio::Cancellable::NONE, move |chosen| {
            // An error is the dialog being closed without a choice.
            if let Some(path) = chosen.ok().and_then(|file| file.path()) {
                w.set_text(&short_path(&path));
                commit();
            }
        });
    });

    // Without GTK's file dialog the name is typed.
    choose.set_visible(FILE_DIALOG.with(|usable| *usable));
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.append(&entry);
    row.append(&choose);
    let (s, w) = (slot.clone(), entry.clone());

    let refresh = move || {
        let text = s.text();

        if w.text() != text {
            w.set_text(&text);
        }
    };

    (row.upcast(), Box::new(refresh))
}

/// A value as the tooltip of the reset button says it.
fn describe(value: &Value) -> String {
    match value {
        Value::Bool(true) => "on".into(),
        Value::Bool(false) => "off".into(),
        Value::Int(n) => n.to_string(),
        Value::Float(v) => v.to_string(),
        Value::Text(text) if text.is_empty() => "empty".into(),
        Value::Text(text) => text.clone(),
        Value::List(list) if list.is_empty() => "empty".into(),
        Value::List(list) => list.join(", "),
    }
}

/// Build the row of a setting. It follows the store for as long as the
/// program runs, like the window it is in.
pub fn row(store: &Rc<Store>, setting: &Setting) -> Row {
    let slot = Rc::new(Slot {
        store: store.clone(),
        section: setting.section,
        key: setting.key.clone(),
        loading: Cell::new(false),
    });

    let (control, refresh) = match setting.kind {
        Kind::Switch => switch(&slot),
        Kind::Number { min, max, step } => number(&slot, min, max, step),
        Kind::Slider { min, max } => slider(&slot, min, max),
        Kind::Choice(options) => choice(&slot, options),
        Kind::Text => text(&slot),
        Kind::Words => words(&slot),
        Kind::Lines => lines(&slot),
        Kind::Flags(options) => flags(&slot, options),
        Kind::Color { alpha } => color(&slot, alpha),
        Kind::File => file(&slot),
    };

    control.set_valign(gtk::Align::Center);
    let name = gtk::Label::new(Some(&setting.label));
    name.add_css_class("setting-name");
    name.set_xalign(0.0);
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
    texts.set_hexpand(true);
    texts.set_valign(gtk::Align::Center);
    texts.append(&name);

    if !setting.hint.is_empty() {
        let hint = gtk::Label::new(Some(&setting.hint));
        hint.add_css_class("setting-hint");
        hint.set_xalign(0.0);
        hint.set_wrap(true);
        texts.append(&hint);
    }

    let reset = gtk::Button::from_icon_name("edit-undo-symbolic");
    reset.add_css_class("flat");
    reset.add_css_class("setting-reset");
    reset.set_valign(gtk::Align::Center);

    let tooltip = match store.default(setting.section, &setting.key) {
        Some(default) => format!("Back to the default ({})", describe(&default)),
        None => "Remove".to_string(),
    };

    reset.set_tooltip_text(Some(&tooltip));
    let s = slot.clone();
    reset.connect_clicked(move |_| s.reset());
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    row.add_css_class("setting");
    row.append(&texts);
    row.append(&control);
    row.append(&reset);

    let update = move || {
        slot.loading.set(true);
        refresh();
        slot.loading.set(false);
        let changed = slot.store.is_set(slot.section, &slot.key);

        // Hidden without giving up its place, so that the controls of all
        // rows stay in one line.
        reset.set_opacity(if changed { 1.0 } else { 0.0 });
        reset.set_sensitive(changed);
    };

    update();
    store.connect(update);

    Row {
        widget: row.upcast(),
        words: format!(
            "{} {} {} {}",
            setting.label, setting.hint, setting.section, setting.key
        )
        .to_lowercase(),
    }
}
