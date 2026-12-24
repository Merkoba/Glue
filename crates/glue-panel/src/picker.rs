//! A search field over a list to pick from, on a layer surface that covers
//! the focused monitor. What is listed, how a row looks and what picking one
//! does is up to its [`Source`]: the application launcher (launcher_view.rs)
//! and the clipboard history (clipboard_view.rs).

use crate::ui;
use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::rc::Rc;

/// Room between two rows of the list.
const ROW_GAP: i32 = 2;

/// Room around the list, inside the box.
const LIST_MARGIN: i32 = 8;

/// Room kept free on each side of the box on a narrow monitor.
const SIDE_MARGIN: i32 = 20;

/// What a picker lists. A row is known by its key, a text the source makes
/// up and finds its entry by.
pub trait Source {
    /// The keys of the entries that match what is typed, best first.
    fn search(&self, query: &str) -> Vec<String>;

    /// Put the widgets of a row into its box. The list makes only as many
    /// rows as it shows, and reuses them for other entries as it scrolls.
    fn build_row(&self, row: &gtk::Box);

    /// Show the entry with this key in a row made by `build_row`.
    fn fill_row(&self, row: &gtk::Box, key: &str);

    /// An entry was picked, with Enter or a click.
    fn activate(&self, key: &str, modifiers: gdk::ModifierType);

    /// A key the picker has no use for was pressed; whether it was used here.
    fn key(&self, _picker: &Picker, _key: gdk::Key, _modifiers: gdk::ModifierType) -> bool {
        false
    }

    /// A key was let go of.
    fn key_released(&self, _key: gdk::Key) {}

    /// Escape, or a click beside the box: the picker is to go.
    fn dismiss(&self);
}

/// How a picker looks.
pub struct Options {
    /// Layer shell namespace, and CSS class of the window.
    pub name: &'static str,
    /// Width of the box in pixels.
    pub width: i32,
    /// Rows shown without scrolling.
    pub rows: u32,
    /// Height of a row with its gap.
    pub row_height: i32,
    /// Shown in the search field while it is empty.
    pub placeholder: &'static str,
    /// Shown in place of the list when nothing matches.
    pub nothing: &'static str,
    /// Says on the selected row what Enter does; none when empty.
    pub hint: &'static str,
    /// A line under the list; none when empty.
    pub footer: &'static str,
}

/// A picker while it is up. Destroying its window takes it down.
pub struct Picker {
    pub window: gtk::Window,
    source: Rc<dyn Source>,
    /// The box in the window that holds everything; around it is backdrop.
    card: gtk::Box,
    entry: gtk::Entry,
    /// Keys of the entries listed, best match first.
    keys: gtk::StringList,
    selection: gtk::SingleSelection,
    list: gtk::ListView,
    scroller: gtk::ScrolledWindow,
    nothing: gtk::Label,
    footer: gtk::Label,
    /// Rows shown without scrolling.
    rows: i32,
    row_height: i32,
}

impl Picker {
    /// Put a picker up on `monitor`, listing what matches an empty search.
    pub fn open(
        app: &gtk::Application,
        monitor: Option<&gdk::Monitor>,
        options: Options,
        source: Rc<dyn Source>,
    ) -> Rc<Picker> {
        let window = gtk::Window::new();
        window.set_application(Some(app));

        // The whole monitor, panel included: the backdrop dims what is
        // behind, and a click on it closes the picker. A layer surface
        // only gets the keyboard by asking for all of it.
        ui::init_layer(&window, options.name, Layer::Overlay, monitor);

        window.add_css_class("glue-picker");

        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }

        window.set_exclusive_zone(-1);
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        let row_height = options.row_height;
        let geometry = monitor.map(|m| m.geometry());
        let screen_height = geometry.map_or(1080, |g| g.height());
        let screen_width = geometry.map_or(1920, |g| g.width());

        // The box hangs from a fixed place in the upper part of the monitor,
        // so the search field stays put while the list below it changes.
        let top = screen_height / 5;

        // As many rows as asked for, or as fit on a small monitor.
        let room = screen_height - top - 2 * LIST_MARGIN - 140;
        let rows = (options.rows as i32).min(room / row_height).max(1);

        let width = options.width.min(screen_width - 2 * SIDE_MARGIN);
        let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        card.add_css_class("picker-box");
        card.set_size_request(width, -1);
        card.set_halign(gtk::Align::Center);
        card.set_valign(gtk::Align::Start);
        card.set_margin_top(top);
        let search = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        search.add_css_class("picker-search");

        let glass = gtk::Image::from_icon_name(ui::pick_icon(&[
            "system-search-symbolic",
            "edit-find-symbolic",
            "search-symbolic",
            "edit-find",
        ]));

        glass.set_pixel_size(22);
        search.append(&glass);
        let entry = gtk::Entry::new();
        entry.add_css_class("picker-entry");
        entry.set_has_frame(false);
        entry.set_hexpand(true);
        entry.set_placeholder_text(Some(options.placeholder));
        search.append(&entry);
        card.append(&search);
        card.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let keys = gtk::StringList::new(&[]);
        let selection = gtk::SingleSelection::new(Some(keys.clone()));
        let factory = gtk::SignalListItemFactory::new();
        let list = gtk::ListView::new(Some(selection.clone()), Some(factory.clone()));
        list.add_css_class("picker-list");

        // The keyboard stays in the search field; the list is driven from
        // there (see `key`).
        list.set_can_focus(false);

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_child(Some(&list));
        scroller.set_margin_top(LIST_MARGIN);
        scroller.set_margin_start(LIST_MARGIN);
        scroller.set_margin_end(LIST_MARGIN);

        // Less the gap under the last row.
        scroller.set_margin_bottom(LIST_MARGIN - ROW_GAP);

        card.append(&scroller);
        let nothing = gtk::Label::new(Some(options.nothing));
        nothing.add_css_class("picker-empty");
        card.append(&nothing);
        let footer = gtk::Label::new(Some(options.footer));
        footer.add_css_class("picker-footer");
        footer.set_ellipsize(gtk::pango::EllipsizeMode::End);

        if !options.footer.is_empty() {
            card.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            card.append(&footer);
        }

        window.set_child(Some(&card));

        let picker = Rc::new(Picker {
            window,
            source,
            card,
            entry,
            keys,
            selection,
            list,
            scroller,
            nothing,
            footer,
            rows,
            row_height,
        });

        let weak = Rc::downgrade(&picker);
        let hint = options.hint;

        factory.connect_setup(move |_, item| {
            if let (Some(picker), Some(item)) =
                (weak.upgrade(), item.downcast_ref::<gtk::ListItem>())
            {
                item.set_child(Some(&picker.build_row(item, hint)));
            }
        });

        let weak = Rc::downgrade(&picker);

        factory.connect_bind(move |_, item| {
            let (Some(picker), Some(item)) = (weak.upgrade(), item.downcast_ref::<gtk::ListItem>())
            else {
                return;
            };

            let key = item.item().and_downcast::<gtk::StringObject>();
            let row = item.child().and_downcast::<gtk::Box>();

            if let (Some(key), Some(row)) = (key, row) {
                picker.source.fill_row(&row, &key.string());
            }
        });

        let weak = Rc::downgrade(&picker);

        picker.entry.connect_changed(move |_| {
            if let Some(picker) = weak.upgrade() {
                picker.update(0);
            }
        });

        // Before the search field sees the keys: it has uses of its own for
        // some of them.
        let controller = gtk::EventControllerKey::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&picker);

        controller.connect_key_pressed(move |_, key, _, modifiers| match weak.upgrade() {
            Some(picker) => picker.key(key, modifiers),
            None => glib::Propagation::Proceed,
        });

        let weak = Rc::downgrade(&picker);

        controller.connect_key_released(move |_, key, _, _| {
            if let Some(picker) = weak.upgrade() {
                picker.source.key_released(key);
            }
        });

        picker.window.add_controller(controller);

        // Any button, anywhere but on the box.
        let click = gtk::GestureClick::new();
        click.set_button(0);
        let weak = Rc::downgrade(&picker);

        click.connect_pressed(move |_, _, x, y| {
            let Some(picker) = weak.upgrade() else {
                return;
            };

            let on_card = picker
                .window
                .pick(x, y, gtk::PickFlags::DEFAULT)
                .is_some_and(|w| w == picker.card || w.is_ancestor(&picker.card));

            if !on_card {
                picker.source.dismiss();
            }
        });

        picker.window.add_controller(click);

        // The compositor closes the surface when its monitor goes away.
        let weak = Rc::downgrade(&picker);

        picker.window.connect_close_request(move |_| {
            if let Some(picker) = weak.upgrade() {
                picker.source.dismiss();
            }

            glib::Propagation::Stop
        });

        picker.update(0);
        picker.window.present();
        picker.entry.grab_focus();
        picker
    }

    /// One row of the list: what the source puts in it, then the hint.
    fn build_row(self: &Rc<Self>, item: &gtk::ListItem, hint: &str) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        row.add_css_class("picker-row");
        row.set_size_request(-1, self.row_height - ROW_GAP);
        row.set_margin_bottom(ROW_GAP);
        self.source.build_row(&row);

        // Only the selected row shows it (style.rs), but every row keeps
        // the room for it.
        if !hint.is_empty() {
            let hint = gtk::Label::new(Some(hint));
            hint.add_css_class("picker-hint");
            row.append(&hint);
        }

        let click = gtk::GestureClick::new();
        let (picker, item) = (Rc::downgrade(self), item.downgrade());

        click.connect_released(move |gesture, _, _, _| {
            if let (Some(picker), Some(item)) = (picker.upgrade(), item.upgrade()) {
                picker.activate_at(item.position(), gesture.current_event_state());
            }
        });

        row.add_controller(click);
        row
    }

    /// List again what matches what is typed, after the entries changed.
    /// The selection stays where it is in the list.
    pub fn refresh(&self) {
        // Nothing selected (an empty list) reads as a position far beyond
        // any list.
        let selected = match self.selection.selected() {
            gtk::INVALID_LIST_POSITION => 0,
            position => position,
        };

        self.update(selected);
    }

    /// The key of the selected entry.
    pub fn selected(&self) -> Option<String> {
        let key = self.keys.string(self.selection.selected())?;
        Some(key.to_string())
    }

    /// Change the line under the list.
    pub fn set_footer(&self, text: &str) {
        self.footer.set_text(text);
    }

    /// List what matches what is typed now, and select the entry at
    /// `position`, or the last one when there are fewer.
    fn update(&self, position: u32) {
        let found = self.source.search(&self.entry.text());
        let keys: Vec<&str> = found.iter().map(String::as_str).collect();
        self.keys.splice(0, self.keys.n_items(), &keys);
        let shown = (keys.len() as i32).min(self.rows);
        self.scroller.set_visible(shown > 0);
        self.nothing.set_visible(shown == 0);

        // As tall as its rows, up to the most it shows at once.
        self.scroller.set_size_request(-1, shown * self.row_height);

        self.select(position.min((keys.len() as u32).saturating_sub(1)));
    }

    /// Select the entry at `position` and bring it into view.
    fn select(&self, position: u32) {
        if position < self.keys.n_items() {
            self.selection.set_selected(position);

            self.list
                .scroll_to(position, gtk::ListScrollFlags::NONE, None);
        }
    }

    /// Move the selection by `step` rows. Single steps wrap around at the
    /// ends, bigger ones stop there.
    fn step(&self, step: i64) {
        let count = self.keys.n_items() as i64;

        if count == 0 {
            return;
        }

        // Nothing selected reads as a position far beyond the list.
        let current = (self.selection.selected() as i64).min(count - 1);

        let next = match current + step {
            n if step.abs() > 1 => n.clamp(0, count - 1),
            n => n.rem_euclid(count),
        };

        self.select(next as u32);
    }

    /// A key was pressed anywhere in the picker.
    fn key(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> glib::Propagation {
        let ctrl = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
        let page = self.rows as i64;

        match key {
            gdk::Key::Escape => self.source.dismiss(),
            gdk::Key::Return | gdk::Key::KP_Enter => {
                self.activate_at(self.selection.selected(), modifiers)
            }
            gdk::Key::Down | gdk::Key::KP_Down | gdk::Key::Tab => self.step(1),
            gdk::Key::Up | gdk::Key::KP_Up | gdk::Key::ISO_Left_Tab => self.step(-1),
            gdk::Key::n | gdk::Key::j if ctrl => self.step(1),
            gdk::Key::p | gdk::Key::k if ctrl => self.step(-1),
            gdk::Key::Page_Down | gdk::Key::KP_Page_Down => self.step(page),
            gdk::Key::Page_Up | gdk::Key::KP_Page_Up => self.step(-page),
            // Everything else the source has no use for is typing.
            _ if self.source.key(self, key, modifiers) => {}
            _ => return glib::Propagation::Proceed,
        }

        glib::Propagation::Stop
    }

    /// Pick the entry at `position` of the list, if there is one.
    fn activate_at(&self, position: u32, modifiers: gdk::ModifierType) {
        if let Some(key) = self.keys.string(position) {
            self.source.activate(&key, modifiers);
        }
    }
}

/// A label of a row, cut off with an ellipsis when it does not fit.
pub fn row_label(class: &str) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.add_css_class(class);
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label
}
