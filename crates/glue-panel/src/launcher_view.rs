//! The application launcher: a search field over the list of matching
//! applications (launcher.rs), on a layer surface that covers the focused
//! monitor. The `launcher` action of gluewm puts it up and takes it down.

use crate::apps::{self, App, Apps};
use crate::launcher::{self, Usage};
use crate::wmclient::{focused_monitor, WmClient};
use crate::{ui, Hub};
use glue_common::config;
use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::rc::{Rc, Weak};

/// Size of the application icons.
const ICON_SIZE: i32 = 32;

/// Room between two rows of the list.
const ROW_GAP: i32 = 2;

/// Room around the list, inside the box.
const LIST_MARGIN: i32 = 8;

/// The launcher of the session; it is up while it has a view.
pub struct Launcher {
    app: gtk::Application,
    cfg: config::Launcher,
    /// Height of a row of the list with its gap, which follows the font size.
    row_height: i32,
    wm: Rc<WmClient>,
    apps: Rc<Apps>,
    usage: Usage,
    view: RefCell<Option<Rc<View>>>,
}

impl Launcher {
    /// Show the launcher whenever gluewm asks for it. It stays for as long
    /// as the panel runs.
    pub fn start(app: &gtk::Application, hub: &Rc<Hub>) {
        let launcher = Rc::new(Launcher {
            app: app.clone(),
            cfg: hub.cfg.launcher.clone(),
            row_height: (hub.cfg.panel.font_size * 2 + 20).max(ICON_SIZE + 20),
            wm: hub.wm.clone(),
            apps: hub.apps.clone(),
            usage: Usage::load(),
            view: RefCell::default(),
        });

        // The handler keeps the launcher alive.
        hub.wm.launcher.connect(move || launcher.toggle());
    }

    fn toggle(self: &Rc<Self>) {
        if self.view.borrow().is_some() {
            self.close();
        } else {
            self.open();
        }
    }

    fn open(self: &Rc<Self>) {
        // Applications installed since the last time are there right away.
        self.apps.refresh();

        let view = View::new(self);
        *self.view.borrow_mut() = Some(view.clone());
        view.update();
        view.window.present();
        view.entry.grab_focus();
    }

    fn close(&self) {
        // Taken out first: closing the window must not find it borrowed.
        let view = self.view.borrow_mut().take();

        if let Some(view) = view {
            view.window.destroy();
        }
    }

    /// Start an application and leave.
    fn launch(&self, app: &App) {
        self.close();
        self.usage.bump(&app.id);
        app.launch();
    }
}

/// The launcher while it is up.
struct View {
    launcher: Weak<Launcher>,
    window: gtk::Window,
    /// The box in the window that holds everything; around it is backdrop.
    card: gtk::Box,
    entry: gtk::Entry,
    /// Desktop ids of the applications listed, best match first.
    ids: gtk::StringList,
    selection: gtk::SingleSelection,
    list: gtk::ListView,
    scroller: gtk::ScrolledWindow,
    /// Shown in place of the list when nothing matches.
    nothing: gtk::Label,
    /// The applications to search, as they were when the launcher opened.
    all: Vec<Rc<App>>,
    /// Rows shown without scrolling.
    rows: i32,
    row_height: i32,
}

/// A label of a row, cut off with an ellipsis when it does not fit.
fn row_label(class: &str) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.add_css_class(class);
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label
}

/// The widgets of a row of the list: icon, name, description.
fn row_parts(row: &gtk::Widget) -> Option<(gtk::Image, gtk::Label, gtk::Label)> {
    let icon = row.first_child()?;
    let name = icon.next_sibling()?;
    let about = name.next_sibling()?;

    Some((
        icon.downcast().ok()?,
        name.downcast().ok()?,
        about.downcast().ok()?,
    ))
}

impl View {
    fn new(launcher: &Rc<Launcher>) -> Rc<View> {
        let monitor = focused_monitor(&launcher.wm);
        let window = gtk::Window::new();
        window.set_application(Some(&launcher.app));

        // The whole monitor, panel included: the backdrop dims what is
        // behind, and a click on it closes the launcher. A layer surface
        // only gets the keyboard by asking for all of it.
        ui::init_layer(&window, "glue-launcher", Layer::Overlay, monitor.as_ref());

        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }

        window.set_exclusive_zone(-1);
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        let row_height = launcher.row_height;
        let screen_height = monitor.map_or(1080, |m| m.geometry().height());

        // The box hangs from a fixed place in the upper part of the monitor,
        // so the search field stays put while the list below it changes.
        let top = screen_height / 5;

        // As many rows as asked for, or as fit on a small monitor.
        let room = screen_height - top - 2 * LIST_MARGIN - 140;
        let rows = (launcher.cfg.rows as i32).min(room / row_height).max(1);

        let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        card.add_css_class("launcher-box");
        card.set_size_request(launcher.cfg.width, -1);
        card.set_halign(gtk::Align::Center);
        card.set_valign(gtk::Align::Start);
        card.set_margin_top(top);
        let search = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        search.add_css_class("launcher-search");

        let glass = gtk::Image::from_icon_name(ui::pick_icon(&[
            "system-search-symbolic",
            "edit-find-symbolic",
            "search-symbolic",
            "edit-find",
        ]));

        glass.set_pixel_size(22);
        search.append(&glass);
        let entry = gtk::Entry::new();
        entry.add_css_class("launcher-entry");
        entry.set_has_frame(false);
        entry.set_hexpand(true);
        entry.set_placeholder_text(Some("Search applications"));
        search.append(&entry);
        card.append(&search);
        card.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let ids = gtk::StringList::new(&[]);
        let selection = gtk::SingleSelection::new(Some(ids.clone()));
        let factory = gtk::SignalListItemFactory::new();
        let list = gtk::ListView::new(Some(selection.clone()), Some(factory.clone()));
        list.add_css_class("launcher-list");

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
        let nothing = gtk::Label::new(Some("No applications found"));
        nothing.add_css_class("launcher-empty");
        card.append(&nothing);
        window.set_child(Some(&card));

        let view = Rc::new(View {
            launcher: Rc::downgrade(launcher),
            window,
            card,
            entry,
            ids,
            selection,
            list,
            scroller,
            nothing,
            all: launcher.apps.listed(),
            rows,
            row_height,
        });

        let weak = Rc::downgrade(&view);

        factory.connect_setup(move |_, item| {
            if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
                item.set_child(Some(&View::build_row(&weak, item, row_height)));
            }
        });

        let weak = Rc::downgrade(&view);

        factory.connect_bind(move |_, item| {
            if let (Some(view), Some(item)) = (weak.upgrade(), item.downcast_ref()) {
                view.fill_row(item);
            }
        });

        let weak = Rc::downgrade(&view);

        view.entry.connect_changed(move |_| {
            if let Some(view) = weak.upgrade() {
                view.update();
            }
        });

        // Before the search field sees the keys: it has uses of its own for
        // some of them.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&view);

        keys.connect_key_pressed(move |_, key, _, modifiers| match weak.upgrade() {
            Some(view) => view.key(key, modifiers),
            None => glib::Propagation::Proceed,
        });

        view.window.add_controller(keys);

        // Any button, anywhere but on the box.
        let click = gtk::GestureClick::new();
        click.set_button(0);
        let weak = Rc::downgrade(&view);

        click.connect_pressed(move |_, _, x, y| {
            let Some(view) = weak.upgrade() else {
                return;
            };

            let on_card = view
                .window
                .pick(x, y, gtk::PickFlags::DEFAULT)
                .is_some_and(|w| w == view.card || w.is_ancestor(&view.card));

            if !on_card {
                view.dismiss();
            }
        });

        view.window.add_controller(click);

        // The compositor closes the surface when its monitor goes away.
        let weak = Rc::downgrade(&view);

        view.window.connect_close_request(move |_| {
            if let Some(view) = weak.upgrade() {
                view.dismiss();
            }

            glib::Propagation::Stop
        });

        view
    }

    /// The widgets of one row of the list. The list makes only as many as
    /// it shows, and reuses them for other applications as it scrolls.
    fn build_row(view: &Weak<View>, item: &gtk::ListItem, row_height: i32) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        row.add_css_class("launcher-row");
        row.set_size_request(-1, row_height - ROW_GAP);
        row.set_margin_bottom(ROW_GAP);
        let icon = gtk::Image::new();
        icon.set_pixel_size(ICON_SIZE);
        row.append(&icon);
        row.append(&row_label("launcher-name"));
        let about = row_label("launcher-about");
        about.set_hexpand(true);
        row.append(&about);

        // Says what Enter does; only the selected row shows it (style.rs).
        let hint = gtk::Label::new(Some("Open  ↵"));
        hint.add_css_class("launcher-hint");
        row.append(&hint);

        let click = gtk::GestureClick::new();
        let (view, item) = (view.clone(), item.downgrade());

        click.connect_released(move |_, _, _, _| {
            if let (Some(view), Some(item)) = (view.upgrade(), item.upgrade()) {
                view.launch_at(item.position());
            }
        });

        row.add_controller(click);
        row
    }

    /// Show the application a row of the list now stands for.
    fn fill_row(&self, item: &gtk::ListItem) {
        let app = item
            .item()
            .and_downcast::<gtk::StringObject>()
            .and_then(|id| self.app(&id.string()));

        let parts = item.child().as_ref().and_then(row_parts);

        let (Some(app), Some((icon, name, about))) = (app, parts) else {
            return;
        };

        apps::set_icon(&icon, &app.icon);
        name.set_text(&app.name);

        // The kind of program says more in less room than the description.
        let text = match app.generic_name.as_str() {
            "" => app.comment.as_str(),
            kind => kind,
        };

        // Not what the name says already ("Files", "Files").
        about.set_text(if text == app.name { "" } else { text });
    }

    /// An application by desktop id.
    fn app(&self, id: &str) -> Option<Rc<App>> {
        self.launcher.upgrade()?.apps.by_id(id)
    }

    /// List the applications that match what is typed now.
    fn update(&self) {
        let Some(launcher) = self.launcher.upgrade() else {
            return;
        };

        let found = launcher::rank(&self.all, &self.entry.text(), |id| launcher.usage.count(id));
        let ids: Vec<&str> = found.iter().map(|app| app.id.as_str()).collect();
        self.ids.splice(0, self.ids.n_items(), &ids);
        let shown = (ids.len() as i32).min(self.rows);
        self.scroller.set_visible(shown > 0);
        self.nothing.set_visible(shown == 0);

        // As tall as its rows, up to the most it shows at once.
        self.scroller.set_size_request(-1, shown * self.row_height);

        self.select(0);
    }

    /// Select the application at `position` and bring it into view.
    fn select(&self, position: u32) {
        if position < self.ids.n_items() {
            self.selection.set_selected(position);

            self.list
                .scroll_to(position, gtk::ListScrollFlags::NONE, None);
        }
    }

    /// Move the selection by `step` rows. Single steps wrap around at the
    /// ends, bigger ones stop there.
    fn step(&self, step: i64) {
        let count = self.ids.n_items() as i64;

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

    /// A key was pressed anywhere in the launcher.
    fn key(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> glib::Propagation {
        let ctrl = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
        let page = self.rows as i64;

        match key {
            gdk::Key::Escape => self.dismiss(),
            gdk::Key::Return | gdk::Key::KP_Enter => self.launch_at(self.selection.selected()),
            gdk::Key::Down | gdk::Key::KP_Down | gdk::Key::Tab => self.step(1),
            gdk::Key::Up | gdk::Key::KP_Up | gdk::Key::ISO_Left_Tab => self.step(-1),
            gdk::Key::n | gdk::Key::j if ctrl => self.step(1),
            gdk::Key::p | gdk::Key::k if ctrl => self.step(-1),
            gdk::Key::Page_Down | gdk::Key::KP_Page_Down => self.step(page),
            gdk::Key::Page_Up | gdk::Key::KP_Page_Up => self.step(-page),
            // Everything else is typing.
            _ => return glib::Propagation::Proceed,
        }

        glib::Propagation::Stop
    }

    /// Start the application at `position` of the list, if there is one.
    fn launch_at(&self, position: u32) {
        let app = self.ids.string(position).and_then(|id| self.app(&id));

        if let (Some(launcher), Some(app)) = (self.launcher.upgrade(), app) {
            launcher.launch(&app);
        }
    }

    /// Leave without starting anything.
    fn dismiss(&self) {
        if let Some(launcher) = self.launcher.upgrade() {
            launcher.close();
        }
    }
}
