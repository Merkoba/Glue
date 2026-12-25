//! The application launcher: a picker (picker.rs) over the applications
//! that match what is typed (launcher.rs). The `launcher` action of gluewm
//! puts it up and takes it down.

use crate::apps::{self, App, Apps};
use crate::launcher::{self, Usage};
use crate::picker::{self, Picker, Source};
use crate::wmclient::{focused_monitor, WmClient};
use crate::Hub;
use glue_common::config;
use gtk::gdk;
use gtk::prelude::*;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

/// Size of the application icons.
const ICON_SIZE: i32 = 32;

/// The launcher of the session; it is up while it has a view.
pub struct Launcher {
    app: gtk::Application,
    cfg: config::Launcher,
    /// Height of a row of the list with its gap, which follows the font size.
    row_height: i32,
    wm: Rc<WmClient>,
    apps: Rc<Apps>,
    usage: Usage,
    view: RefCell<Option<Rc<Picker>>>,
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

        let options = picker::Options {
            name: "glue-launcher",
            width: self.cfg.width,
            rows: self.cfg.rows,
            row_height: self.row_height,
            placeholder: "Search applications",
            nothing: "No applications found",
            hint: "Open  ↵",
            footer: "",
        };

        let source = Rc::new(Listed {
            launcher: Rc::downgrade(self),
            all: self.apps.listed(),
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

    /// Start an application and leave.
    fn launch(&self, app: &App) {
        self.close();
        self.usage.bump(&app.id);
        app.launch();
    }
}

/// What the launcher's picker lists; the keys of its rows are desktop ids.
struct Listed {
    launcher: Weak<Launcher>,
    /// The applications to search, as they were when the launcher opened.
    all: Vec<Rc<App>>,
}

/// The widgets of a row of the list: icon, name, description.
fn row_parts(row: &gtk::Box) -> Option<(gtk::Image, gtk::Label, gtk::Label)> {
    let icon = row.first_child()?;
    let name = icon.next_sibling()?;
    let about = name.next_sibling()?;

    Some((
        icon.downcast().ok()?,
        name.downcast().ok()?,
        about.downcast().ok()?,
    ))
}

impl Listed {
    /// The application a key stands for. Of the ones the launcher opened
    /// with: the index may have been read again since, and a row whose
    /// application is not found would keep showing another one.
    fn app(&self, key: &str) -> Option<&Rc<App>> {
        self.all.iter().find(|app| app.id == key)
    }
}

impl Source for Listed {
    fn search(&self, query: &str) -> Vec<String> {
        let Some(launcher) = self.launcher.upgrade() else {
            return Vec::new();
        };

        let found = launcher::rank(&self.all, query, |id| launcher.usage.count(id));
        found.iter().map(|app| app.id.clone()).collect()
    }

    fn build_row(&self, row: &gtk::Box) {
        let icon = gtk::Image::new();
        icon.set_pixel_size(ICON_SIZE);
        row.append(&icon);
        row.append(&picker::row_label("launcher-name"));
        let about = picker::row_label("launcher-about");
        about.set_hexpand(true);
        row.append(&about);
    }

    fn fill_row(&self, row: &gtk::Box, key: &str) {
        let (Some(app), Some((icon, name, about))) = (self.app(key), row_parts(row)) else {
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

    fn activate(&self, key: &str, _modifiers: gdk::ModifierType) {
        let Some(launcher) = self.launcher.upgrade() else {
            return;
        };

        if let Some(app) = self.app(key) {
            launcher.launch(app);
        }
    }

    fn dismiss(&self) {
        if let Some(launcher) = self.launcher.upgrade() {
            launcher.close();
        }
    }
}
