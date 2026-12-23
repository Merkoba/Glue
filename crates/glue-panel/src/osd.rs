//! Workspace switch indicator: the workspace numbers, shown for a moment in
//! the middle of a monitor when its workspace changes.

use crate::wmclient::{output_of, WmClient};
use gtk::prelude::*;
use gtk::{cairo, gdk, glib};
use gtk4_layer_shell::{KeyboardMode, Layer, LayerShell};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

/// How long the indicator stays up after the last switch.
const SHOW_MS: u64 = 650;

/// With more workspaces than this only the current number is shown, as the
/// full row would get too wide.
const MAX_CELLS: u32 = 10;

/// The indicator of one monitor.
pub struct WorkspaceOsd {
    pub window: gtk::ApplicationWindow,
    row: gtk::Box,
    /// Connector name of the monitor.
    output: Option<String>,
    wm: Rc<WmClient>,
    /// Workspace last seen on the monitor; `None` until gluewm reports one.
    last: Cell<Option<u32>>,
    /// Counts the times it was shown, so only the latest hide timer acts.
    shows: Cell<u32>,
}

impl WorkspaceOsd {
    pub fn new(
        app: &gtk::Application,
        wm: &Rc<WmClient>,
        monitor: &gdk::Monitor,
    ) -> Rc<WorkspaceOsd> {
        let window = gtk::ApplicationWindow::new(app);
        window.add_css_class("glue-osd");
        window.set_decorated(false);
        window.init_layer_shell();
        window.set_namespace(Some("glue-osd"));

        // No anchors: the compositor centers it. Above fullscreen windows too.
        window.set_layer(Layer::Overlay);

        window.set_monitor(Some(monitor));
        window.set_keyboard_mode(KeyboardMode::None);

        // Clicks go through to whatever is below.
        window.connect_realize(|window| {
            if let Some(surface) = window.surface() {
                surface.set_input_region(Some(&cairo::Region::create()));
            }
        });

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.add_css_class("osd-box");
        window.set_child(Some(&row));

        let osd = Rc::new(WorkspaceOsd {
            window,
            row,
            output: monitor.connector().map(|c| c.to_string()),
            wm: wm.clone(),
            last: Cell::new(None),
            shows: Cell::new(0),
        });

        let weak = Rc::downgrade(&osd);

        wm.changed.connect(move || {
            if let Some(osd) = weak.upgrade() {
                osd.update();
            }
        });

        osd.update();
        osd
    }

    /// Show the indicator if the monitor's workspace changed.
    fn update(self: &Rc<Self>) {
        // A restarted gluewm starts over on the first workspace; that is not
        // a switch worth announcing.
        if !self.wm.connected() {
            self.last.set(None);
            return;
        }

        let state = self.wm.state();

        let Some(output) = output_of(&state, &self.output) else {
            return;
        };

        let previous = self.last.replace(Some(output.workspace));

        if previous.is_some() && previous != Some(output.workspace) {
            self.show(output.workspace, state.workspaces);
        }
    }

    fn show(self: &Rc<Self>, current: u32, count: u32) {
        while let Some(child) = self.row.first_child() {
            self.row.remove(&child);
        }

        let cells = if count > MAX_CELLS {
            current..current + 1
        } else {
            0..count
        };

        for n in cells {
            let cell = gtk::Label::new(Some(&(n + 1).to_string()));
            cell.add_css_class("osd-cell");

            if n == current {
                cell.add_css_class("current");
            }

            self.row.append(&cell);
        }

        // Shrink back when there are fewer cells than last time.
        self.window.set_default_size(1, 1);

        self.window.set_visible(true);
        let show = self.shows.get().wrapping_add(1);
        self.shows.set(show);
        let weak = Rc::downgrade(self);

        glib::timeout_add_local_once(Duration::from_millis(SHOW_MS), move || {
            if let Some(osd) = weak.upgrade() {
                // Switching again meanwhile keeps it up for a full period.
                if osd.shows.get() == show {
                    osd.window.set_visible(false);
                }
            }
        });
    }
}
