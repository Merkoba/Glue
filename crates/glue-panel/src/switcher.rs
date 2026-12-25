//! Window switcher: the windows that Alt+Tab (`focus-next` / `focus-prev`)
//! steps through, shown in the middle of their monitor for as long as gluewm
//! says such a cycle goes on. Only a picture of it: the stepping, and what
//! ends it, are gluewm's.

use crate::apps::{icon_image, Apps};
use crate::ui;
use crate::wmclient::{monitor_of, WmClient};
use crate::Hub;
use glue_common::ipc::{State, SwitcherState, WindowState};
use gtk::prelude::*;
use gtk::{cairo, glib, pango};
use gtk4_layer_shell::{KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// How long a cycle must last before the switcher comes up, so that a quick
/// Alt+Tab between the last two windows does not flash it.
const SHOW_DELAY_MS: u64 = 120;

const ICON_SIZE: i32 = 64;

/// The most characters of a title that are shown.
const TITLE_CHARS: i32 = 16;

/// Room a cell is reckoned to take when working out how many fit side by
/// side on a monitor, and the most that are put in a row on a wide one.
const CELL_WIDTH: i32 = 170;
const MAX_PER_ROW: i32 = 8;

/// The cell of one window.
struct Item {
    window: u64,
    cell: gtk::Box,
    title: gtk::Label,
}

pub struct Switcher {
    window: gtk::ApplicationWindow,
    grid: gtk::Grid,
    wm: Rc<WmClient>,
    apps: Rc<Apps>,
    /// The cells of the cycle going on; none between cycles.
    items: RefCell<Vec<Item>>,
    /// Cells in a row on the monitor of the cycle going on.
    per_row: Cell<i32>,
    /// Whether a cycle goes on, shown yet or not.
    cycling: Cell<bool>,
    /// The output of the cycle going on.
    output: Cell<Option<u64>>,
    /// Counts the cycles, so only the show timer of the current one acts.
    cycles: Cell<u32>,
}

impl Switcher {
    pub fn start(app: &gtk::Application, hub: &Rc<Hub>) {
        let window = gtk::ApplicationWindow::new(app);

        // No anchors: the compositor centers it. Above fullscreen windows
        // too. The monitor is chosen when a cycle begins.
        ui::init_layer(&window, "glue-switcher", Layer::Overlay, None);

        // The keys stay with gluewm's bindings and the focused window.
        window.set_keyboard_mode(KeyboardMode::None);

        // Clicks go through to whatever is below.
        window.connect_realize(|window| {
            if let Some(surface) = window.surface() {
                surface.set_input_region(Some(&cairo::Region::create()));
            }
        });

        let grid = gtk::Grid::new();
        grid.add_css_class("switcher-box");
        grid.set_column_homogeneous(true);
        window.set_child(Some(&grid));

        let switcher = Rc::new(Switcher {
            window,
            grid,
            wm: hub.wm.clone(),
            apps: hub.apps.clone(),
            items: RefCell::default(),
            per_row: Cell::new(MAX_PER_ROW),
            cycling: Cell::new(false),
            output: Cell::new(None),
            cycles: Cell::new(0),
        });

        // The handler keeps the switcher alive.
        hub.wm.changed.connect(move || switcher.update());
    }

    /// Follow gluewm's state: show the cycle it tells of, or go away.
    fn update(self: &Rc<Self>) {
        let state = self.wm.state();

        // A gluewm that is gone tells of no end.
        let Some(cycle) = state.switcher.as_ref().filter(|_| self.wm.connected()) else {
            self.hide();
            return;
        };

        // One cycle may follow another on a different monitor without a
        // state between them that has none.
        if self.output.get() != Some(cycle.output) {
            self.hide();
        }

        if !self.cycling.replace(true) {
            self.begin(&state, cycle);
        }

        self.fill(&state, cycle);
    }

    /// A cycle began: get ready on its monitor, and come up shortly.
    fn begin(self: &Rc<Self>, state: &State, cycle: &SwitcherState) {
        let monitor = state
            .outputs
            .iter()
            .find(|o| o.id == cycle.output)
            .and_then(monitor_of);

        let per_row = monitor
            .as_ref()
            .map_or(MAX_PER_ROW, |m| m.geometry().width() / CELL_WIDTH);

        self.per_row.set(per_row.clamp(1, MAX_PER_ROW));
        self.output.set(Some(cycle.output));

        // Hidden at this point, which is when a layer surface can be told
        // where to be.
        self.window.set_monitor(monitor.as_ref());

        let cycle = self.cycles.get().wrapping_add(1);
        self.cycles.set(cycle);
        let weak = Rc::downgrade(self);

        glib::timeout_add_local_once(Duration::from_millis(SHOW_DELAY_MS), move || {
            if let Some(switcher) = weak.upgrade() {
                if switcher.cycling.get() && switcher.cycles.get() == cycle {
                    // Shrink back when there are fewer cells than last time.
                    switcher.window.set_default_size(1, 1);

                    switcher.window.set_visible(true);
                }
            }
        });
    }

    /// The cycle is over.
    fn hide(&self) {
        if !self.cycling.replace(false) {
            return;
        }

        self.window.set_visible(false);
        self.output.set(None);
        self.clear();
    }

    /// Take every cell out.
    fn clear(&self) {
        for item in self.items.borrow_mut().drain(..) {
            self.grid.remove(&item.cell);
        }
    }

    /// Show the windows of the cycle, with the one it is on marked.
    fn fill(&self, state: &State, cycle: &SwitcherState) {
        let windows: Vec<&WindowState> = cycle
            .windows
            .iter()
            .filter_map(|id| state.windows.iter().find(|w| w.id == *id))
            .collect();

        let same = {
            let items = self.items.borrow();

            items.len() == windows.len()
                && items.iter().zip(&windows).all(|(i, w)| i.window == w.id)
        };

        // A step leaves the windows as they are; one that closed does not.
        if !same {
            self.clear();
            let per_row = self.per_row.get();

            for (n, w) in windows.iter().enumerate() {
                let item = self.item(w);
                let n = n as i32;
                self.grid.attach(&item.cell, n % per_row, n / per_row, 1, 1);
                self.items.borrow_mut().push(item);
            }

            // Shrink back when there are fewer cells than before.
            self.window.set_default_size(1, 1);
        }

        for (item, w) in self.items.borrow().iter().zip(&windows) {
            item.title.set_text(&self.title_of(w));
            ui::set_class(&item.cell, "current", w.id == cycle.selected);
        }
    }

    /// Build the cell of a window: its icon over its title.
    fn item(&self, w: &WindowState) -> Item {
        let cell = gtk::Box::new(gtk::Orientation::Vertical, 8);
        cell.add_css_class("switcher-cell");
        let app = self.apps.for_window(&w.app_id);
        let icon = app.as_ref().map_or(w.app_id.as_str(), |a| a.icon.as_str());
        let theme = gtk::IconTheme::for_display(&self.grid.display());

        // The app id of a window no application is known for may still name
        // an icon; one that does not gets the generic icon.
        let known = icon.starts_with('/') || theme.has_icon(icon);

        cell.append(&icon_image(if known { icon } else { "" }, ICON_SIZE));
        let title = gtk::Label::new(None);
        title.set_ellipsize(pango::EllipsizeMode::End);
        title.set_width_chars(TITLE_CHARS);
        title.set_max_width_chars(TITLE_CHARS);
        cell.append(&title);

        Item {
            window: w.id,
            cell,
            title,
        }
    }

    /// What a window is called: its title, or its application without one.
    fn title_of(&self, w: &WindowState) -> String {
        if !w.title.is_empty() {
            return w.title.clone();
        }

        match self.apps.for_window(&w.app_id) {
            Some(app) => app.name.clone(),
            None => w.app_id.clone(),
        }
    }
}
