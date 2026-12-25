//! Displays page: a card per monitor that is plugged in, with its
//! resolution, refresh rate, scale, rotation and place. The cards show how
//! the monitors are (asked of gluewm); a change is written to the monitor's
//! `[monitor."..."]` section of config.toml, which gluewm applies. Every
//! change has to be confirmed within a few seconds, or the section goes back
//! to what it was: a mode the monitor cannot show must not need a second,
//! working monitor to get out of. A card also has the brightness of its
//! monitor where the monitor can be asked for it (ddc.rs); under the cards,
//! the brightness of the built-in screen (brightness.rs).

use crate::brightness::Brightness;
use crate::ddc::Ddc;
use crate::rows::{on_commit, wheel_scrolls_page};
use crate::store::Store;
use crate::wm;
use glue_common::config::{MonitorMode, MonitorPosition, Rotate, MONITOR_SCALE_RANGE};
use glue_common::ipc::MonitorState;
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;
use toml_edit::{Item, Value};

/// The section of config.toml that has the tables of the monitors.
pub const SECTION: &str = "monitor";

/// Seconds a change waits to be kept before it is taken back.
const TRIAL_SECONDS: u32 = 15;

/// The scales on offer; the one in use is added when it is none of them.
const SCALES: [f64; 8] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0];

const ROTATIONS: [&str; 8] = [
    "Normal",
    "90° clockwise",
    "180°",
    "270° clockwise",
    "Mirrored",
    "Mirrored, 90° clockwise",
    "Mirrored, 180°",
    "Mirrored, 270° clockwise",
];

/// A change that waits to be kept.
struct Trial {
    /// The section before the first change that was not kept yet.
    before: Option<Item>,
    seconds_left: u32,
}

pub struct Displays {
    /// The page itself, for what its controls do.
    me: Weak<Displays>,
    pub widget: gtk::Box,
    store: Rc<Store>,
    /// Asks whether to keep a change; shown while one waits.
    trial_bar: gtk::Box,
    trial_text: gtk::Label,
    /// Said in the place of the cards when there are none to show.
    status: gtk::Label,
    cards: gtk::Box,
    /// The slider of the backlight, on a machine that has one.
    brightness: Option<Rc<Brightness>>,
    /// The brightness of the monitors that can be asked for it.
    ddc: Rc<Ddc>,
    /// The monitors the cards show, to tell when they have to be built
    /// again; `None` has them built again whatever gluewm says.
    shown: RefCell<Option<Vec<MonitorState>>>,
    /// The cards are being taken down to be built again. An entry among
    /// them that has the focus loses it then, which it takes for being done
    /// with: what was half typed in it must not be applied.
    rebuilding: Cell<bool>,
    trial: RefCell<Option<Trial>>,
}

/// A line of a card: what it sets on the left, its control on the right.
pub(crate) fn line(label: &str, hint: &str, control: &impl IsA<gtk::Widget>) -> gtk::Box {
    let name = gtk::Label::new(Some(label));
    name.set_xalign(0.0);
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
    texts.set_hexpand(true);
    texts.set_valign(gtk::Align::Center);
    texts.append(&name);

    if !hint.is_empty() {
        let hint = gtk::Label::new(Some(hint));
        hint.add_css_class("setting-hint");
        hint.set_xalign(0.0);
        hint.set_wrap(true);
        texts.append(&hint);
    }

    control.set_valign(gtk::Align::Center);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    row.add_css_class("setting");
    row.append(&texts);
    row.append(control);
    row
}

/// A list to choose one of `labels` from, showing the one at `selected`;
/// `choose` is run with the place of another one that is chosen.
fn dropdown(
    labels: &[String],
    selected: Option<usize>,
    choose: impl Fn(usize) + 'static,
) -> gtk::DropDown {
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let dropdown = gtk::DropDown::from_strings(&labels);
    dropdown.set_selected(selected.map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
    wheel_scrolls_page(&dropdown);

    // Connected after the selection above, which is not a choice.
    dropdown.connect_selected_notify(move |dropdown| choose(dropdown.selected() as usize));

    dropdown
}

/// The size a monitor takes among the others: its mode, scaled and turned.
fn logical_size(monitor: &MonitorState) -> Option<(i32, i32)> {
    let mode = monitor.modes.iter().find(|mode| mode.current)?;
    let scale = monitor.scale.max(MONITOR_SCALE_RANGE.0);
    let width = (mode.width as f64 / scale).round() as i32;
    let height = (mode.height as f64 / scale).round() as i32;

    Some(if monitor.rotate.is_sideways() {
        (height, width)
    } else {
        (width, height)
    })
}

/// The way a mode is written in config.toml, its rate in mHz.
fn mode_text(width: i32, height: i32, refresh: i32) -> String {
    let refresh = (refresh > 0).then_some(refresh as f64 / 1000.0);

    let mode = MonitorMode {
        width,
        height,
        refresh,
    };

    mode.to_string()
}

impl Displays {
    pub fn new(store: &Rc<Store>) -> Rc<Displays> {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);

        let note = gtk::Label::new(Some(
            "The monitors that are plugged in. What is changed here is written to the \
             monitor's section of config.toml and follows the monitor to whatever socket \
             it is plugged into; what is left alone stays up to the compositor. Do not \
             also set the monitors with kanshi or wlr-randr.",
        ));

        note.add_css_class("group-note");
        note.set_xalign(0.0);
        note.set_wrap(true);
        widget.append(&note);
        let trial_text = gtk::Label::new(None);
        trial_text.set_xalign(0.0);
        trial_text.set_hexpand(true);
        let keep = gtk::Button::with_label("Keep");
        let revert = gtk::Button::with_label("Revert");
        let trial_bar = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        trial_bar.add_css_class("trial-bar");
        trial_bar.append(&trial_text);
        trial_bar.append(&revert);
        trial_bar.append(&keep);
        trial_bar.set_visible(false);
        widget.append(&trial_bar);
        let status = gtk::Label::new(None);
        status.add_css_class("display-status");
        status.set_xalign(0.0);
        status.set_wrap(true);
        status.set_visible(false);
        widget.append(&status);
        let cards = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.append(&cards);
        let brightness = Brightness::new();

        if let Some(brightness) = &brightness {
            widget.append(&brightness.widget);
        }

        let page = Rc::new_cyclic(|me: &Weak<Displays>| {
            let weak = me.clone();

            // The cards are built again once it is known which monitors can
            // be asked for their brightness.
            let ddc = Ddc::new(move || {
                if let Some(page) = weak.upgrade() {
                    page.rebuild();
                }
            });

            Displays {
                me: me.clone(),
                ddc,
                widget,
                store: store.clone(),
                trial_bar,
                trial_text,
                status,
                cards,
                brightness,
                shown: RefCell::default(),
                rebuilding: Cell::new(false),
                trial: RefCell::default(),
            }
        });

        // Weak references below: the widgets are owned by the page.
        let weak = Rc::downgrade(&page);

        keep.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.keep();
            }
        });

        let weak = Rc::downgrade(&page);

        revert.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.revert();
            }
        });

        let weak = Rc::downgrade(&page);

        // The monitors are asked for when the page comes up, and then with
        // every tick below.
        page.widget.connect_map(move |_| {
            if let Some(page) = weak.upgrade() {
                page.refresh();
                page.ddc.reread();
            }
        });

        let weak = Rc::downgrade(&page);

        // A window that goes away cannot be asked whether to keep a change.
        page.widget.connect_unrealize(move |_| {
            if let Some(page) = weak.upgrade() {
                page.revert();
            }
        });

        let weak = Rc::downgrade(&page);

        // One tick for both: the countdown of a change that waits, and the
        // monitors that may have changed (plugged in, set by gluewm).
        glib::timeout_add_local(Duration::from_secs(1), move || {
            let Some(page) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };

            page.tick();
            glib::ControlFlow::Continue
        });

        page
    }

    fn tick(&self) {
        let expired = match self.trial.borrow_mut().as_mut() {
            Some(trial) => {
                trial.seconds_left = trial.seconds_left.saturating_sub(1);
                trial.seconds_left == 0
            }
            None => false,
        };

        if expired {
            self.revert();
        } else {
            self.show_trial();
        }

        // Nobody looks at a page that is not shown.
        if self.widget.is_mapped() {
            self.refresh();
        }
    }

    /// Ask gluewm for the monitors and build the cards when they changed;
    /// the brightness may have changed as well (its keys).
    fn refresh(&self) {
        if let Some(brightness) = &self.brightness {
            brightness.sync();
        }

        let monitors = match wm::monitors() {
            Ok(monitors) => monitors,
            Err(e) => {
                self.say(&format!("The monitors are shown while gluewm runs ({e})."));
                return;
            }
        };

        if self.shown.borrow().as_ref() == Some(&monitors) {
            return;
        }

        self.clear_cards();

        if monitors.is_empty() {
            self.say("The compositor reports no monitors.");
        } else {
            self.status.set_visible(false);
        }

        let enabled = monitors.iter().filter(|monitor| monitor.enabled).count();

        // Before the cards, which have a row for what it knows by then.
        let on = monitors
            .iter()
            .filter(|monitor| monitor.enabled)
            .map(|monitor| monitor.name.clone())
            .collect();

        self.ddc.watch(on);

        for monitor in &monitors {
            // The last monitor that is on stays on.
            let may_turn_off = enabled > 1;
            self.cards.append(&self.card(monitor, may_turn_off));
        }

        *self.shown.borrow_mut() = Some(monitors);
    }

    /// Build the cards again, whatever gluewm says of the monitors.
    fn rebuild(&self) {
        *self.shown.borrow_mut() = None;

        if self.widget.is_mapped() {
            self.refresh();
        }
    }

    /// Take the cards down.
    fn clear_cards(&self) {
        self.rebuilding.set(true);

        while let Some(card) = self.cards.first_child() {
            self.cards.remove(&card);
        }

        self.rebuilding.set(false);
    }

    /// Show `text` in the place of the cards.
    fn say(&self, text: &str) {
        self.clear_cards();
        self.status.set_text(text);
        self.status.set_visible(true);
        *self.shown.borrow_mut() = None;
    }

    /// The name of the table of config.toml for a monitor: the one it has,
    /// or else the one that follows it to any connector.
    fn table_name(&self, monitor: &MonitorState) -> String {
        let by_connector = self.store.has_table(SECTION, &monitor.name);
        let by_identity = self.store.has_table(SECTION, &monitor.identity);

        if by_connector && !by_identity {
            monitor.name.clone()
        } else {
            monitor.identity.clone()
        }
    }

    /// Write one setting of a monitor, to be kept or taken back.
    fn set(&self, monitor: &MonitorState, key: &str, value: impl Into<Value>) {
        let name = self.table_name(monitor);
        let value = value.into();

        self.try_change(|doc| {
            let table = Store::table(doc, SECTION, &name)?;
            table.insert(key, Item::Value(value));
            Ok(())
        });
    }

    /// Take the section of a monitor out of the file, which has gluewm put
    /// the monitor back the way it found it.
    fn forget(&self, monitor: &MonitorState) {
        let names = [monitor.name.clone(), monitor.identity.clone()];

        self.try_change(|doc| {
            for name in &names {
                Store::take_table(doc, SECTION, name);
            }

            Ok(())
        });
    }

    /// Make a change to the section and start waiting for it to be kept.
    fn try_change(&self, edit: impl FnOnce(&mut toml_edit::DocumentMut) -> Result<(), String>) {
        // Not a change the user made (see `rebuilding`).
        if self.rebuilding.get() {
            return;
        }

        let before = self.store.section(SECTION);

        // The cards are built again either way: to show what the change
        // did, or that it was not taken (the window says why).
        *self.shown.borrow_mut() = None;

        if self.store.change(SECTION, edit).is_err() {
            return;
        }

        {
            let mut trial = self.trial.borrow_mut();

            match trial.as_mut() {
                Some(trial) => trial.seconds_left = TRIAL_SECONDS,
                None => {
                    *trial = Some(Trial {
                        before,
                        seconds_left: TRIAL_SECONDS,
                    });
                }
            }
        }

        // Applied now, not after the delay the store gives typing.
        self.store.flush();
        self.show_trial();
    }

    fn show_trial(&self) {
        let trial = self.trial.borrow();

        if let Some(trial) = trial.as_ref() {
            let seconds = trial.seconds_left;
            let unit = if seconds == 1 { "second" } else { "seconds" };

            self.trial_text.set_text(&format!(
                "Keep these display settings? Going back in {seconds} {unit}."
            ));
        }

        self.trial_bar.set_visible(trial.is_some());
    }

    fn keep(&self) {
        self.trial.borrow_mut().take();
        self.show_trial();
    }

    /// Put the section back the way it was before the changes that were
    /// not kept; gluewm sets the monitors back with it.
    fn revert(&self) {
        let Some(trial) = self.trial.borrow_mut().take() else {
            return;
        };

        // A failure is shown by the window, which the store tells.
        let _ = self.store.restore(SECTION, trial.before);
        self.store.flush();
        *self.shown.borrow_mut() = None;
        self.show_trial();
    }

    /// The card of one monitor.
    fn card(&self, monitor: &MonitorState, may_turn_off: bool) -> gtk::Box {
        let title = if monitor.description.is_empty() {
            monitor.identity.clone()
        } else {
            monitor.description.clone()
        };

        let name = gtk::Label::new(Some(&title));
        name.add_css_class("display-name");
        name.set_xalign(0.0);
        name.set_hexpand(true);
        name.set_wrap(true);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        head.add_css_class("setting");
        head.append(&name);
        let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        card.add_css_class("card");
        card.add_css_class("display");
        card.append(&head);
        let monitor = Rc::new(monitor.clone());

        // Runs `change` with the page and the monitor when a control is used.
        let with = |change: fn(&Displays, &MonitorState, usize)| {
            let (weak, monitor) = (self.me.clone(), monitor.clone());

            move |index: usize| {
                if let Some(page) = weak.upgrade() {
                    change(&page, &monitor, index);
                }
            }
        };

        if monitor.configured {
            let forget = gtk::Button::with_label("Forget settings");
            forget.set_tooltip_text(Some("Remove this monitor's section from config.toml"));
            forget.set_valign(gtk::Align::Center);
            let forgetting = with(|page, monitor, _| page.forget(monitor));
            forget.connect_clicked(move |_| forgetting(0));
            head.append(&forget);
        }

        let on = gtk::Switch::new();
        on.set_active(monitor.enabled);
        on.set_sensitive(!monitor.enabled || may_turn_off);
        let (weak, of) = (self.me.clone(), monitor.clone());

        on.connect_active_notify(move |on| {
            if let Some(page) = weak.upgrade() {
                page.set(&of, "enabled", on.is_active());
            }
        });

        card.append(&line("On", &format!("Connector {}", monitor.name), &on));

        // How a monitor that is off is set says nothing.
        if !monitor.enabled {
            return card;
        }

        let current = monitor.modes.iter().find(|mode| mode.current).copied();

        if let Some(current) = current {
            // The sizes there are modes for, the largest first.
            let mut sizes: Vec<(i32, i32)> =
                monitor.modes.iter().map(|m| (m.width, m.height)).collect();

            sizes.sort_by_key(|(width, height)| std::cmp::Reverse((width * height, *width)));
            sizes.dedup();
            let labels: Vec<String> = sizes.iter().map(|(w, h)| format!("{w} × {h}")).collect();
            let size = (current.width, current.height);
            let selected = sizes.iter().position(|s| *s == size);
            let (weak, of, choices) = (self.me.clone(), monitor.clone(), sizes);

            let resolution = dropdown(&labels, selected, move |index| {
                let (Some(page), Some((width, height))) = (weak.upgrade(), choices.get(index))
                else {
                    return;
                };

                // Without a rate: gluewm takes the monitor's best for it.
                page.set(&of, "mode", mode_text(*width, *height, 0));
            });

            card.append(&line("Resolution", "", &resolution));

            // The rates of the size in use, the fastest first.
            let mut rates: Vec<i32> = monitor
                .modes
                .iter()
                .filter(|m| (m.width, m.height) == (current.width, current.height))
                .map(|m| m.refresh)
                .collect();

            rates.sort_by_key(|rate| std::cmp::Reverse(*rate));
            rates.dedup();

            let labels: Vec<String> = rates
                .iter()
                .map(|rate| format!("{:.2} Hz", *rate as f64 / 1000.0))
                .collect();

            let selected = rates.iter().position(|rate| *rate == current.refresh);
            let (weak, of, choices) = (self.me.clone(), monitor.clone(), rates);

            let refresh = dropdown(&labels, selected, move |index| {
                let (Some(page), Some(rate)) = (weak.upgrade(), choices.get(index)) else {
                    return;
                };

                page.set(&of, "mode", mode_text(current.width, current.height, *rate));
            });

            card.append(&line("Refresh rate", "", &refresh));
        }

        let mut scales = SCALES.to_vec();

        if !scales.iter().any(|s| (s - monitor.scale).abs() < 0.005) {
            scales.push(monitor.scale);
            scales.sort_by(f64::total_cmp);
        }

        let labels: Vec<String> = scales
            .iter()
            .map(|scale| format!("{}%", (scale * 100.0).round()))
            .collect();

        let selected = scales
            .iter()
            .position(|s| (s - monitor.scale).abs() < 0.005);

        let (weak, of, choices) = (self.me.clone(), monitor.clone(), scales);

        let scale = dropdown(&labels, selected, move |index| {
            if let (Some(page), Some(scale)) = (weak.upgrade(), choices.get(index)) {
                page.set(&of, "scale", *scale);
            }
        });

        card.append(&line("Scale", "How large everything is drawn", &scale));
        let labels: Vec<String> = ROTATIONS.iter().map(|label| label.to_string()).collect();
        let selected = Rotate::ALL.iter().position(|r| *r == monitor.rotate);

        let rotate = dropdown(
            &labels,
            selected,
            with(|page, monitor, index| {
                if let Some(rotate) = Rotate::ALL.get(index) {
                    page.set(monitor, "rotate", rotate.as_str());
                }
            }),
        );

        card.append(&line("Rotation", "", &rotate));
        let place = MonitorPosition {
            x: monitor.x,
            y: monitor.y,
        };

        let position = gtk::Entry::new();
        position.set_text(&place.to_string());
        position.set_width_chars(12);
        let (weak, of, entry) = (self.me.clone(), monitor.clone(), position.clone());

        on_commit(&position, move || {
            let Some(page) = weak.upgrade() else { return };

            match MonitorPosition::parse(&entry.text()) {
                Some(new) if new != place => page.set(&of, "position", new.to_string()),
                Some(_) => {}
                // Not a place: back to the one in use.
                None => entry.set_text(&place.to_string()),
            }
        });

        let hint = match logical_size(&monitor) {
            Some((width, height)) => format!(
                "Top left corner among the monitors, as x,y. This monitor takes \
                 {width} × {height} there."
            ),
            None => "Top left corner among the monitors, as x,y.".to_string(),
        };

        card.append(&line("Position", &hint, &position));

        if let Some(vrr) = monitor.vrr {
            let switch = gtk::Switch::new();
            switch.set_active(vrr);
            let (weak, of) = (self.me.clone(), monitor.clone());

            switch.connect_active_notify(move |switch| {
                if let Some(page) = weak.upgrade() {
                    page.set(&of, "vrr", switch.is_active());
                }
            });

            card.append(&line(
                "Variable refresh rate",
                "Adaptive sync, for monitors that have it",
                &switch,
            ));
        }

        if let Some(row) = self.ddc.row(&monitor.name) {
            card.append(&row);
        }

        card
    }
}
