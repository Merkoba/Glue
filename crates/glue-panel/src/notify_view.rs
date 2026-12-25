//! The widgets of the notifications (notify.rs): the stack of popups in a
//! corner of the focused monitor, and the history shown in the main menu.

use crate::notify::{Icon, Note, Notifications};
use crate::util::Signal;
use crate::wmclient::{focused_monitor, WmClient};
use crate::{clock, ui, Hub};
use gtk::glib;
use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Space between the popups and the edges of the monitor.
const EDGE_MARGIN: i32 = 10;

/// Size of the picture of a popup, and of an entry of the history.
const POPUP_ICON: i32 = 48;
const HISTORY_ICON: i32 = 32;

/// Lines of body text shown before it is cut off.
const POPUP_LINES: i32 = 5;
const HISTORY_LINES: i32 = 3;

/// The history scrolls once it is taller than this.
const HISTORY_HEIGHT: i32 = 420;

/// Width of the history; wide enough for the header row at any font size
/// the panel is usable with.
const HISTORY_WIDTH: i32 = 440;

/// A left-aligned text that wraps within the width it is given and is cut
/// off after `lines` lines.
fn text(class: &str, lines: i32) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.add_css_class(class);
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_wrap(lines > 1);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.set_lines(lines);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);

    // Keeps a long text from asking for its full width; the label is
    // stretched to the width of its container instead.
    label.set_max_width_chars(1);

    label
}

/// The picture of a notification, if it has one.
fn picture(icon: &Icon, size: i32) -> Option<gtk::Image> {
    let image = match icon {
        Icon::None => return None,
        Icon::Named(name) => gtk::Image::from_icon_name(name),
        Icon::Image(texture) => gtk::Image::from_paintable(Some(texture)),
    };

    image.set_pixel_size(size);
    image.set_valign(gtk::Align::Start);
    image.add_css_class("notify-icon");
    Some(image)
}

/// A column of widgets, one per notification. Bringing it up to date keeps
/// the widgets of the notifications that are still there, so that a change
/// to one of them does not take a button away from under the pointer (or
/// undo a press that is halfway done) on another.
struct Cards {
    column: gtk::Box,
    /// The widgets in the column, by the stamp of their notification.
    built: RefCell<Vec<(u64, gtk::Box)>>,
}

impl Cards {
    fn new(spacing: i32) -> Cards {
        Cards {
            column: gtk::Box::new(gtk::Orientation::Vertical, spacing),
            built: RefCell::default(),
        }
    }

    /// Drop all widgets, so that the next `sync` builds them anew.
    fn clear(&self) {
        self.built.borrow_mut().clear();
        ui::clear(&self.column);
    }

    /// Show `notes`, in this order, making the missing widgets with `build`.
    fn sync(&self, notes: &[Rc<Note>], build: impl Fn(&Rc<Note>) -> gtk::Box) {
        let mut built = self.built.borrow_mut();

        built.retain(|(stamp, widget)| {
            let keep = notes.iter().any(|n| n.stamp == *stamp);

            if !keep {
                self.column.remove(widget);
            }

            keep
        });

        let mut previous: Option<gtk::Box> = None;

        for note in notes {
            let existing = built.iter().find(|(stamp, _)| *stamp == note.stamp);

            let widget = match existing {
                Some((_, widget)) => widget.clone(),
                None => {
                    let widget = build(note);
                    self.column.append(&widget);
                    built.push((note.stamp, widget.clone()));
                    widget
                }
            };

            self.column.reorder_child_after(&widget, previous.as_ref());
            previous = Some(widget);
        }
    }
}

/// Picture and texts of a notification. `detail` is shown small above the
/// summary (the application's name, the time).
fn content(note: &Note, detail: &str, icon_size: i32, lines: i32) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);

    if let Some(image) = picture(&note.icon, icon_size) {
        row.append(&image);
    }

    let column = gtk::Box::new(gtk::Orientation::Vertical, 2);
    column.set_hexpand(true);

    if !detail.is_empty() {
        let label = text("notify-app", 1);
        label.set_text(detail);
        column.append(&label);
    }

    if !note.summary.is_empty() {
        let label = text("notify-summary", 2);
        label.set_text(&note.summary);
        column.append(&label);
    }

    if !note.body.is_empty() {
        let label = text("notify-body", lines);
        label.set_markup(&note.body);
        column.append(&label);
    }

    row.append(&column);
    row
}

/// A small button showing a "close" cross.
fn close_button(tooltip: &str) -> gtk::Button {
    let button =
        gtk::Button::from_icon_name(ui::pick_icon(&["window-close-symbolic", "window-close"]));

    button.add_css_class("flat");
    button.add_css_class("notify-close");
    button.set_valign(gtk::Align::Start);
    button.set_tooltip_text(Some(tooltip));
    button
}

/// Bring up the window a notification came from, if it can be found.
/// Applications cannot raise their own windows here, so it is done for them.
fn go_to_window(wm: &WmClient, note: &Note) {
    if let Some(id) = note.window(&wm.state().windows) {
        wm.action("activate", Some(id));
    }
}

/// The popups: one layer surface holding a card per notification.
pub struct Popups {
    window: gtk::ApplicationWindow,
    cards: Cards,
    notes: Rc<Notifications>,
    wm: Rc<WmClient>,
    /// Width of a card.
    width: i32,
    /// Newest card on top, which is the end nearest to the corner.
    newest_first: bool,
}

impl Popups {
    /// Set the popups up. They follow the notifications from here on and
    /// stay for as long as those exist.
    pub fn start(app: &gtk::Application, hub: &Rc<Hub>) {
        let cfg = &hub.cfg.notifications;
        let window = gtk::ApplicationWindow::new(app);

        // Above fullscreen windows too. The monitor is chosen when shown.
        ui::init_layer(&window, "glue-notify", Layer::Overlay, None);

        window.set_keyboard_mode(KeyboardMode::None);
        let top = cfg.position.is_top();
        let left = cfg.position.is_left();

        let edges = [
            if top { Edge::Top } else { Edge::Bottom },
            if left { Edge::Left } else { Edge::Right },
        ];

        for edge in edges {
            window.set_anchor(edge, true);
            window.set_margin(edge, EDGE_MARGIN);
        }

        let cards = Cards::new(8);
        window.set_child(Some(&cards.column));

        let popups = Rc::new(Popups {
            window,
            cards,
            notes: hub.notify.clone(),
            wm: hub.wm.clone(),
            width: cfg.width,
            newest_first: top,
        });

        // The compositor closes the surface when its monitor goes away,
        // which would destroy the window. Only hide it: it comes back, on a
        // monitor that exists, with the next change. (Showing it again
        // right away could go on forever with a compositor that refuses.)
        popups.window.connect_close_request(|window| {
            window.set_visible(false);
            glib::Propagation::Stop
        });

        // The handler keeps the popups alive.
        hub.notify.popups_changed.connect(move || popups.refresh());
    }

    /// Show a card for every notification that is up.
    fn refresh(&self) {
        let mut notes = self.notes.popups();

        if self.newest_first {
            notes.reverse();
        }

        self.cards.sync(&notes, |note| self.card(note));

        if notes.is_empty() {
            self.window.set_visible(false);
            return;
        }

        // A stack that is up stays where it is, so that the cards do not
        // jump to another monitor under the pointer.
        if !self.window.is_visible() {
            self.window.set_monitor(focused_monitor(&self.wm).as_ref());
        }

        // Shrink back when there are fewer cards than last time.
        self.window.set_default_size(1, 1);

        self.window.set_visible(true);
    }

    /// The card of one notification: a click on it brings up the window it
    /// came from, runs the default action and closes it; the cross only
    /// closes it.
    fn card(&self, note: &Rc<Note>) -> gtk::Box {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        card.add_css_class("notify-card");
        ui::set_class(&card, "critical", note.critical);
        card.set_size_request(self.width, -1);
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let main = gtk::Button::new();
        main.add_css_class("flat");
        main.add_css_class("notify-main");
        main.set_hexpand(true);
        main.set_child(Some(&content(note, &note.app, POPUP_ICON, POPUP_LINES)));
        let (notes, wm, n) = (self.notes.clone(), self.wm.clone(), note.clone());

        main.connect_clicked(move |_| {
            go_to_window(&wm, &n);
            notes.activate(&n);
        });

        top.append(&main);
        let close = close_button("Dismiss");
        let (notes, id) = (self.notes.clone(), note.id);
        close.connect_clicked(move |_| notes.dismiss(id));
        top.append(&close);
        card.append(&top);

        if note.actions.is_empty() {
            return card;
        }

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        actions.set_homogeneous(true);

        for (key, label) in &note.actions {
            let text = gtk::Label::new(Some(label));
            text.set_ellipsize(gtk::pango::EllipsizeMode::End);
            let button = gtk::Button::new();
            button.set_child(Some(&text));
            button.add_css_class("notify-action");
            let (notes, id, key) = (self.notes.clone(), note.id, key.clone());
            button.connect_clicked(move |_| notes.invoke(id, &key));
            actions.append(&button);
        }

        card.append(&actions);
        card
    }
}

/// The notification history with the do-not-disturb switch, as a section
/// of a popup.
pub struct History {
    pub widget: gtk::Box,
    switch: gtk::Switch,
    clear: gtk::Button,
    scroller: gtk::ScrolledWindow,
    rows: Cards,
    note: gtk::Label,
    notes: Rc<Notifications>,
    wm: Rc<WmClient>,
    /// An entry was clicked, which is when the popup should get out of the
    /// way of the window that is about to come up (`ui::popdown_now`).
    pub chosen: Rc<Signal>,
    /// Set while the switch is being brought in line with the state, as
    /// opposed to flipped by the user.
    updating_switch: Cell<bool>,
}

impl History {
    /// Build the section. It shows nothing until `refresh`, which is up to
    /// the owner of the popup to call while that is open.
    pub fn new(notes: &Rc<Notifications>, wm: &Rc<WmClient>) -> Rc<History> {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 6);
        widget.add_css_class("notify-history");
        widget.set_size_request(HISTORY_WIDTH, -1);
        widget.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let title = gtk::Label::new(Some("Notifications"));
        title.add_css_class("strong");
        title.set_xalign(0.0);
        title.set_hexpand(true);
        head.append(&title);
        let dnd = gtk::Label::new(Some("Do not disturb"));
        dnd.add_css_class("row-status");
        head.append(&dnd);
        let switch = gtk::Switch::new();
        switch.set_valign(gtk::Align::Center);
        head.append(&switch);

        let clear = gtk::Button::from_icon_name(ui::pick_icon(&[
            "edit-clear-all-symbolic",
            "user-trash-symbolic",
            "edit-delete-symbolic",
            "edit-clear",
        ]));

        clear.add_css_class("flat");
        clear.add_css_class("row-extra");
        clear.set_tooltip_text(Some("Clear all"));
        head.append(&clear);
        widget.append(&head);
        let rows = Cards::new(2);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller.set_max_content_height(HISTORY_HEIGHT);
        scroller.set_child(Some(&rows.column));
        widget.append(&scroller);
        let note = gtk::Label::new(None);
        note.add_css_class("applet-note");
        note.set_xalign(0.0);
        widget.append(&note);

        let history = Rc::new(History {
            widget,
            switch,
            clear,
            scroller,
            rows,
            note,
            notes: notes.clone(),
            wm: wm.clone(),
            chosen: Rc::default(),
            updating_switch: Cell::new(false),
        });

        let weak = Rc::downgrade(&history);

        history.switch.connect_active_notify(move |switch| {
            if let Some(history) = weak.upgrade() {
                if !history.updating_switch.get() {
                    history.notes.set_dnd(switch.is_active());
                }
            }
        });

        let notes = notes.clone();
        history
            .clear
            .connect_clicked(move |_| notes.clear_history());
        history
    }

    /// Show the current history and do-not-disturb state. `fresh` is for
    /// when the popup opens: the entries are made anew then, as the times
    /// on them are worded for the day they are read on.
    pub fn refresh(&self, fresh: bool) {
        if fresh {
            self.rows.clear();
        }

        self.updating_switch.set(true);
        self.switch.set_active(self.notes.dnd());
        self.updating_switch.set(false);
        let entries = self.notes.history();
        let now = glib::DateTime::now_local().ok();
        self.rows
            .sync(&entries, |entry| self.row(entry, now.as_ref()));

        // On two lines, as one long line would widen the whole popup.
        let message = if self.notes.is_foreign() {
            "Another notification service is running.\nThe panel takes over when it exits."
        } else {
            "No notifications."
        };

        self.note.set_text(message);
        self.note.set_visible(entries.is_empty());
        self.scroller.set_visible(!entries.is_empty());
        self.clear.set_sensitive(!entries.is_empty());
        self.switch.set_sensitive(!self.notes.is_foreign());
    }

    /// One entry of the history: a click on it brings up the window it came
    /// from, the cross removes it.
    fn row(&self, note: &Rc<Note>, now: Option<&glib::DateTime>) -> gtk::Box {
        let when = match (&note.time, now) {
            (Some(time), Some(now)) => clock::format_stamp(time, now),
            _ => String::new(),
        };

        let detail = match (note.app.is_empty(), when.is_empty()) {
            (false, false) => format!("{} · {when}", note.app),
            (false, true) => note.app.clone(),
            (true, _) => when,
        };

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        row.add_css_class("notify-row");
        let main = gtk::Button::new();
        main.add_css_class("flat");
        main.add_css_class("notify-main");
        main.set_hexpand(true);
        main.set_child(Some(&content(note, &detail, HISTORY_ICON, HISTORY_LINES)));
        let (notes, wm, n) = (self.notes.clone(), self.wm.clone(), note.clone());
        let chosen = self.chosen.clone();

        // The popup goes first: a window that is focused while the popup
        // still holds its grab on the keyboard gets no keys.
        main.connect_clicked(move |_| {
            chosen.emit();
            go_to_window(&wm, &n);
            notes.revisit(&n);
        });

        row.append(&main);
        let remove = close_button("Remove");
        let (notes, id) = (self.notes.clone(), note.id);
        remove.connect_clicked(move |_| notes.forget(id));
        row.append(&remove);
        row
    }
}
