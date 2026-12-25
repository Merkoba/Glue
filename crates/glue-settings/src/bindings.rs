//! The key bindings page: every binding with its keys and its action.
//! Keys are changed by pressing the new ones, actions by typing them; a
//! default binding that is not wanted is turned off (`none` in the file),
//! one of the user's own is removed.

use crate::store::{Store, Value};
use crate::wm;
use glue_common::config::binding_keys;
use glue_common::Action;
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::rc::Rc;
use toml_edit::{DocumentMut, Item};

/// The section of the bindings.
pub const SECTION: &str = "bindings";
/// The action that turns a default binding off.
const OFF: &str = "none";

/// What the keys of a binding say while new ones are waited for, and what
/// they say they are for.
const WAITING: &str = "Press keys…";
const KEYS_HINT: &str = "Click, then press the new keys (Escape to keep these)";

/// Modifiers as the bindings name them, in the order they are written in.
const MODIFIERS: [(gdk::ModifierType, &str); 4] = [
    (gdk::ModifierType::SUPER_MASK, "Super"),
    (gdk::ModifierType::CONTROL_MASK, "Ctrl"),
    (gdk::ModifierType::ALT_MASK, "Alt"),
    (gdk::ModifierType::SHIFT_MASK, "Shift"),
];

/// What the keypad gives without NumLock, and the name a binding has for
/// the key (which gluewm matches with NumLock on or off).
const KEYPAD: [(&str, &str); 10] = [
    ("KP_Insert", "KP_0"),
    ("KP_End", "KP_1"),
    ("KP_Down", "KP_2"),
    ("KP_Next", "KP_3"),
    ("KP_Left", "KP_4"),
    ("KP_Begin", "KP_5"),
    ("KP_Right", "KP_6"),
    ("KP_Home", "KP_7"),
    ("KP_Up", "KP_8"),
    ("KP_Prior", "KP_9"),
];

/// What a row of the list is, next to the defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// A default, as it comes.
    Default,
    /// The keys of a default, bound to another action.
    Changed,
    /// A default whose action is on no keys.
    Off,
    /// One of the user's own.
    Added,
    /// A default whose action is on other keys than its own.
    Moved,
}

/// A row of the list. Every default has one, in its place, whatever keys
/// its action is on; what the user bound besides has rows of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Binding {
    /// The keys in use; for one that is off, the default ones.
    keys: String,
    /// The action in use; for one that is off, the default one.
    action: String,
    origin: Origin,
    /// The keys and the action of the default the row stands for.
    default: Option<(String, String)>,
}

/// What the keys being pressed are for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Capture {
    /// New keys for a binding.
    Rebind(Binding),
    /// The keys of the binding being added.
    New,
}

/// Keys and the action they get; `None` for keys that are to do nothing.
type Step = (String, Option<String>);

/// A change that waits for a yes: its keys belong to another binding.
struct Offer {
    steps: Vec<Step>,
    /// It is the binding of the entries above the list, which are emptied
    /// once it is made.
    from_form: bool,
}

pub struct Bindings {
    pub widget: gtk::Box,
    store: Rc<Store>,
    list: gtk::Box,
    filter: gtk::SearchEntry,
    /// Says what went wrong with the last change, or what is waited for.
    status: gtk::Label,
    /// Next to the status: goes ahead with `offer`.
    take_over: gtk::Button,
    offer: RefCell<Option<Offer>>,
    new_keys: gtk::Entry,
    new_action: gtk::Entry,
    /// What the list shows, to tell when it has to be built again.
    shown: RefCell<Vec<Binding>>,
    capture: RefCell<Option<Capture>>,
    /// The button that says keys are waited for, and what it said before.
    waiting: RefCell<Option<(gtk::Button, String)>>,
    /// Keeps gluewm's key bindings off while keys are waited for, so that
    /// keys that are bound get here instead of doing what they are bound to.
    hold: RefCell<Option<wm::KeyHold>>,
}

/// The text of a value of the store.
fn text(value: Option<Value>) -> Option<String> {
    match value {
        Some(Value::Text(text)) => Some(text),
        _ => None,
    }
}

/// The modifiers and the key of a binding, for comparing two of them
/// however they are written. `None` for what is not a binding.
fn parse_keys(spec: &str) -> Option<(u8, String)> {
    let keys = binding_keys(spec)?;
    let key = spec.rsplit('+').next()?.trim();

    let known = gdk::Key::from_name(key).is_some()
        || gdk::Key::from_name(&keys.1).is_some()
        || KEYPAD.iter().any(|(_, name)| *name == key);

    known.then_some(keys)
}

/// Whether an action written in the file leaves its keys without one.
fn is_off(action: &str) -> bool {
    let action = action.trim();
    action.is_empty() || action == OFF
}

/// The entries of the user's file for the same keys as `keys` under another
/// spelling ("super+Q" for "Super+q").
fn respellings(doc: &DocumentMut, keys: &str) -> Vec<String> {
    let (Some(wanted), Some(table)) = (
        binding_keys(keys),
        doc.get(SECTION).and_then(Item::as_table_like),
    ) else {
        return Vec::new();
    };

    table
        .iter()
        .map(|(other, _)| other)
        .filter(|other| *other != keys && binding_keys(other).as_ref() == Some(&wanted))
        .map(str::to_string)
        .collect()
}

/// The binding for a key press, as config.toml spells it; `None` for a
/// modifier on its own, which is the start of a combination.
fn spell(
    display: &gdk::Display,
    key: gdk::Key,
    keycode: u32,
    layout: Option<u32>,
    state: gdk::ModifierType,
) -> Option<String> {
    const LONE: [&str; 9] = [
        "Shift_",
        "Control_",
        "Alt_",
        "Super_",
        "Meta_",
        "Hyper_",
        "ISO_",
        "Caps_Lock",
        "Num_Lock",
    ];

    let pressed = key.name()?;

    if LONE.iter().any(|prefix| pressed.starts_with(prefix)) && pressed != "ISO_Left_Tab" {
        return None;
    }

    // Bindings name the key by what it gives without Shift ("1", not
    // "exclam"): the first level of the key in the layout it was typed in.
    let levels = display.map_keycode(keycode).unwrap_or_default();

    let plain = |group: Option<u32>| {
        levels
            .iter()
            .find(|(k, _)| k.level() == 0 && group.is_none_or(|g| k.group() == g as i32))
            .map(|(_, key)| *key)
    };

    let base = plain(layout)
        .or_else(|| plain(None))
        .unwrap_or_else(|| key.to_lower());

    let name = base.name()?;

    let name = KEYPAD
        .iter()
        .find(|(without_numlock, _)| *without_numlock == name)
        .map_or(name.as_str(), |(_, digit)| digit);

    let mut spec = String::new();

    for (mask, modifier) in MODIFIERS {
        if state.contains(mask) {
            spec.push_str(modifier);
            spec.push('+');
        }
    }

    spec.push_str(name);
    Some(spec)
}

impl Bindings {
    pub fn new(store: &Rc<Store>) -> Rc<Bindings> {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);

        let note = gtk::Label::new(Some(
            "Click the keys of a binding and press the new ones; keys another binding has \
             can be taken over from it. Your own bindings come first in the list, and every \
             default keeps its place, whatever keys it is on. Actions are written as in \
             config.toml: close, snap left, workspace 2, spawn firefox.",
        ));

        note.add_css_class("group-note");
        note.set_xalign(0.0);
        note.set_wrap(true);
        widget.append(&note);
        let new_keys = gtk::Entry::new();
        new_keys.set_placeholder_text(Some("Keys: Super+Shift+x"));
        new_keys.set_width_request(200);
        let record = gtk::Button::with_label("Press…");
        record.set_tooltip_text(Some("Press the keys instead of typing them"));
        let new_action = gtk::Entry::new();
        new_action.set_placeholder_text(Some("Action: spawn firefox"));
        new_action.set_hexpand(true);
        let add = gtk::Button::with_label("Add");
        let adder = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        adder.add_css_class("card");
        adder.add_css_class("binding-add");
        adder.append(&new_keys);
        adder.append(&record);
        adder.append(&new_action);
        adder.append(&add);
        widget.append(&adder);
        let filter = gtk::SearchEntry::new();
        filter.set_placeholder_text(Some("Filter by keys or action"));
        filter.add_css_class("binding-filter");
        widget.append(&filter);
        let status = gtk::Label::new(None);
        status.set_xalign(0.0);
        status.set_wrap(true);
        status.set_visible(false);
        let take_over = gtk::Button::with_label("Use them here");
        take_over.set_visible(false);
        let status_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        status_row.add_css_class("binding-status");
        status_row.append(&status);
        status_row.append(&take_over);
        widget.append(&status_row);
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        list.add_css_class("card");
        widget.append(&list);

        let page = Rc::new(Bindings {
            widget,
            store: store.clone(),
            list,
            filter,
            status,
            take_over,
            offer: RefCell::default(),
            new_keys,
            new_action,
            shown: RefCell::default(),
            capture: RefCell::default(),
            waiting: RefCell::default(),
            hold: RefCell::default(),
        });

        // Weak references below: the widgets are owned by the page.
        let weak = Rc::downgrade(&page);

        page.filter.connect_search_changed(move |_| {
            if let Some(page) = weak.upgrade() {
                page.build();
            }
        });

        let weak = Rc::downgrade(&page);

        page.take_over.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.accept_offer();
            }
        });

        let weak = Rc::downgrade(&page);

        record.connect_clicked(move |record| {
            if let Some(page) = weak.upgrade() {
                page.start_capture(Capture::New, record);
            }
        });

        let weak = Rc::downgrade(&page);

        let on_add = move || {
            if let Some(page) = weak.upgrade() {
                page.add();
            }
        };

        add.connect_clicked({
            let on_add = on_add.clone();
            move |_| on_add()
        });

        page.new_action.connect_activate(move |_| on_add());
        let action = page.new_action.downgrade();

        // Enter in the keys leads on to the action.
        page.new_keys.connect_activate(move |_| {
            if let Some(action) = action.upgrade() {
                action.grab_focus();
            }
        });

        // Before the widget with the focus sees the key, while keys are
        // being pressed for a binding.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&page);

        keys.connect_key_pressed(
            move |controller, key, keycode, state| match weak.upgrade() {
                Some(page) if page.key_pressed(controller, key, keycode, state) => {
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            },
        );

        page.widget.add_controller(keys);

        // A click anywhere on the page, or leaving the page, is a change of
        // mind: the next keys must not be taken for a binding that was
        // waited for a while ago. The click itself goes on to what is under
        // it, which may be the keys of another binding.
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&page);

        click.connect_pressed(move |_, _, _, _| {
            if let Some(page) = weak.upgrade() {
                page.cancel_capture();
            }
        });

        page.widget.add_controller(click);
        let weak = Rc::downgrade(&page);

        page.widget.connect_unmap(move |_| {
            if let Some(page) = weak.upgrade() {
                page.cancel_capture();
            }
        });

        // The same when the keyboard goes elsewhere: to another part of the
        // window, or to another window. The key bindings are off for as
        // long as keys are waited for, which must not outlast the interest.
        let focus = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(&page);

        focus.connect_leave(move |_| {
            if let Some(page) = weak.upgrade() {
                page.cancel_capture();
            }
        });

        page.widget.add_controller(focus);
        let weak = Rc::downgrade(&page);

        store.connect(move || {
            if let Some(page) = weak.upgrade() {
                if page.bindings() != *page.shown.borrow() {
                    page.build();
                }
            }
        });

        page.build();
        page
    }

    /// The rows of the list: the user's own bindings, then one for every
    /// default, in the order of the defaults. The row of a default follows
    /// its action: to other keys when it is bound to them and not to its
    /// own, and to no keys at all (off). Only when the action is on no keys
    /// while the default keys do something else does the row show that.
    fn bindings(&self) -> Vec<Binding> {
        let mut defaults: Vec<(String, String)> = Vec::new();
        let mut in_use: Vec<(String, String)> = Vec::new();

        let all = self.store.keys(SECTION);
        let set = |keys: &str| self.store.is_set(SECTION, keys);

        // The keys the user's file binds, however it spells them: its entry
        // takes the place of a default on the same keys (config.rs), which
        // is not in use then.
        let own: Vec<(u8, String)> = all
            .iter()
            .filter(|keys| set(keys))
            .filter_map(|keys| binding_keys(keys))
            .collect();

        for keys in all {
            if let Some(action) = text(self.store.default(SECTION, &keys)) {
                defaults.push((keys.clone(), action));
            }

            let replaced = !set(&keys) && binding_keys(&keys).is_some_and(|k| own.contains(&k));

            match text(self.store.get(SECTION, &keys)) {
                Some(action) if !replaced && !is_off(&action) => in_use.push((keys, action)),
                _ => {}
            }
        }

        // What is in use and already has its row.
        let mut claimed = vec![false; in_use.len()];
        let mut rows: Vec<Option<Binding>> = vec![None; defaults.len()];

        // The first binding in use without a row that `wanted` holds for.
        let free = |claimed: &[bool], wanted: &dyn Fn(&(String, String)) -> bool| {
            (0..in_use.len()).find(|&i| !claimed[i] && wanted(&in_use[i]))
        };

        // The defaults that are as they come, before any of them is looked
        // for elsewhere: two defaults may have one action.
        for (row, default) in rows.iter_mut().zip(&defaults) {
            if let Some(i) = free(&claimed, &|binding| binding == default) {
                claimed[i] = true;

                *row = Some(Binding {
                    keys: default.0.clone(),
                    action: default.1.clone(),
                    origin: Origin::Default,
                    default: Some(default.clone()),
                });
            }
        }

        for (row, default) in rows.iter_mut().zip(&defaults) {
            if row.is_some() {
                continue;
            }

            if let Some(i) = free(&claimed, &|binding| binding.1 == default.1) {
                claimed[i] = true;

                *row = Some(Binding {
                    keys: in_use[i].0.clone(),
                    action: default.1.clone(),
                    origin: Origin::Moved,
                    default: Some(default.clone()),
                });
            }
        }

        for (row, default) in rows.iter_mut().zip(&defaults) {
            if row.is_some() {
                continue;
            }

            let changed = free(&claimed, &|binding| binding.0 == default.0);

            if let Some(i) = changed {
                claimed[i] = true;
            }

            *row = Some(Binding {
                keys: default.0.clone(),
                action: changed.map_or(&default.1, |i| &in_use[i].1).clone(),
                origin: if changed.is_some() {
                    Origin::Changed
                } else {
                    Origin::Off
                },
                default: Some(default.clone()),
            });
        }

        let own = in_use
            .iter()
            .zip(&claimed)
            .filter(|(_, claimed)| !**claimed)
            .map(|((keys, action), _)| Binding {
                keys: keys.clone(),
                action: action.clone(),
                origin: Origin::Added,
                default: None,
            });

        own.chain(rows.into_iter().flatten()).collect()
    }

    /// Bind keys to actions, or to nothing, all at once or not at all. Each
    /// is written the shortest way: not at all when it is what the defaults
    /// say, and `none` only for keys that have a default to take away.
    fn apply(&self, steps: &[Step]) -> Result<(), String> {
        self.store.change(SECTION, |doc| {
            for (keys, action) in steps {
                // What the file says of these keys under another spelling
                // would go on holding for them.
                for other in respellings(doc, keys) {
                    Store::take(doc, SECTION, &other);
                }

                let default = text(self.store.default(SECTION, keys));

                match action {
                    Some(action) if default.as_ref() == Some(action) => {
                        Store::take(doc, SECTION, keys)
                    }
                    Some(action) => Store::put(doc, SECTION, keys, action)?,
                    None if default.is_some() => Store::put(doc, SECTION, keys, OFF)?,
                    None => Store::take(doc, SECTION, keys),
                }
            }

            Ok(())
        })
    }

    /// Show a problem, or what is waited for; an empty text hides the line.
    /// What was offered before is off the table.
    fn say(&self, text: &str) {
        self.offer.borrow_mut().take();
        self.take_over.set_visible(false);
        self.status.set_text(text);
        self.status.set_visible(!text.is_empty());
    }

    /// Say what a change to the store failed with, or nothing.
    fn report(&self, result: Result<(), String>) {
        self.say(&result.err().unwrap_or_default());
    }

    /// Keys were asked for that `taken` has: say so, and offer to take them
    /// from it, which `offer` does.
    fn offer(&self, keys: &str, taken: &Binding, offer: Offer) {
        self.say(&format!("{keys} is bound to: {}", taken.action));
        *self.offer.borrow_mut() = Some(offer);
        self.take_over.set_visible(true);
    }

    /// Go ahead with what was offered.
    fn accept_offer(&self) {
        let Some(offer) = self.offer.borrow_mut().take() else {
            return;
        };

        let result = self.apply(&offer.steps);

        if result.is_ok() && offer.from_form {
            self.new_keys.set_text("");
            self.new_action.set_text("");
        }

        self.report(result);
    }

    /// Build the list again from the store.
    fn build(self: &Rc<Self>) {
        // The button that waits for keys may be among what goes.
        self.cancel_capture();

        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }

        let bindings = self.bindings();
        let wanted = self.filter.text().to_lowercase();

        for binding in &bindings {
            let words = format!("{} {}", binding.keys, binding.action).to_lowercase();

            if wanted.is_empty() || words.contains(&wanted) {
                self.list.append(&self.row(binding));
            }
        }

        *self.shown.borrow_mut() = bindings;
    }

    /// The row of one binding.
    fn row(self: &Rc<Self>, binding: &Binding) -> gtk::Box {
        let off = binding.origin == Origin::Off;
        let keys = gtk::Button::with_label(&binding.keys);
        keys.add_css_class("binding-keys");
        keys.set_tooltip_text(Some(KEYS_HINT));
        let (weak, old) = (Rc::downgrade(self), binding.clone());

        keys.connect_clicked(move |keys| {
            if let Some(page) = weak.upgrade() {
                page.start_capture(Capture::Rebind(old.clone()), keys);
            }
        });

        // The action of one that is off is what new keys would bring back.
        let action = gtk::Entry::new();
        action.set_text(&binding.action);
        action.set_hexpand(true);
        action.set_sensitive(!off);
        let (weak, old) = (Rc::downgrade(self), binding.clone());

        let commit = move |entry: &gtk::Entry| {
            if let Some(page) = weak.upgrade() {
                page.set_action(&old, entry.text().trim());
            }
        };

        action.connect_activate(commit.clone());
        let focus = gtk::EventControllerFocus::new();
        let entry = action.downgrade();

        focus.connect_leave(move |_| {
            if let Some(entry) = entry.upgrade() {
                commit(&entry);
            }
        });

        action.add_controller(focus);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("setting");
        row.add_css_class("binding");
        row.append(&keys);
        row.append(&action);

        if off {
            row.add_css_class("binding-off");
        }

        // Back to the default, for the defaults that are not as they come.
        if let (Some((default_keys, default_action)), true) =
            (binding.default.clone(), binding.origin != Origin::Default)
        {
            let reset = gtk::Button::from_icon_name("edit-undo-symbolic");
            reset.add_css_class("flat");
            let tooltip = format!("Back to the default ({default_keys}: {default_action})");
            reset.set_tooltip_text(Some(&tooltip));
            let (weak, old) = (Rc::downgrade(self), binding.clone());

            reset.connect_clicked(move |_| {
                let Some(page) = weak.upgrade() else { return };
                let mut steps: Vec<Step> = Vec::new();

                // The keys it moved to are given up for the default ones.
                if old.origin == Origin::Moved {
                    steps.push((old.keys.clone(), None));
                }

                steps.push((default_keys.clone(), Some(default_action.clone())));
                page.report(page.apply(&steps));
            });

            row.append(&reset);
        }

        if !off {
            let remove = gtk::Button::from_icon_name("edit-delete-symbolic");
            remove.add_css_class("flat");

            remove.set_tooltip_text(Some(match binding.origin {
                Origin::Added => "Remove",
                _ => "Turn off",
            }));

            let (weak, old) = (Rc::downgrade(self), binding.clone());

            remove.connect_clicked(move |_| {
                if let Some(page) = weak.upgrade() {
                    page.report(page.apply(&[(old.keys.clone(), None)]));
                }
            });

            row.append(&remove);
        }

        row
    }

    /// Give the keys of a binding another action.
    fn set_action(&self, binding: &Binding, action: &str) {
        if action == binding.action || binding.origin == Origin::Off {
            return;
        }

        if let Err(e) = Action::parse(action) {
            self.say(&format!("{}: {e}", binding.keys));
            return;
        }

        // No action is the binding turned off, not one that does nothing
        // and still has a row of its own.
        let action = (!is_off(action)).then(|| action.to_string());
        self.report(self.apply(&[(binding.keys.clone(), action)]));
    }

    /// The binding in use on the same keys as `keys`, however written.
    fn bound(&self, keys: &str) -> Option<Binding> {
        let wanted = parse_keys(keys)?;

        self.bindings()
            .into_iter()
            .find(|b| b.origin != Origin::Off && parse_keys(&b.keys).as_ref() == Some(&wanted))
    }

    /// Wait for the keys of a binding to be pressed; `button`, which was
    /// clicked for it and has the focus, says so until then.
    fn start_capture(&self, capture: Capture, button: &gtk::Button) {
        self.cancel_capture();
        let label = button.label().map(String::from).unwrap_or_default();
        button.set_label(WAITING);
        *self.waiting.borrow_mut() = Some((button.clone(), label));
        *self.capture.borrow_mut() = Some(capture);

        // Without the hold (no gluewm, or one from before it knew how),
        // keys go on doing what they are bound to.
        match wm::hold_keys() {
            Ok(hold) => {
                *self.hold.borrow_mut() = Some(hold);
                self.say("Press the keys of the binding. Escape leaves things as they are.");
            }
            Err(e) => {
                log::debug!("key bindings stay on: {e}");

                self.say(
                    "Press the keys of the binding. Escape leaves things as they are. \
                     Keys that are bound already do their action instead.",
                );
            }
        }
    }

    /// Give the button that waited for keys its text back, and gluewm its
    /// key bindings.
    fn stop_waiting(&self) {
        self.hold.borrow_mut().take();

        if let Some((button, label)) = self.waiting.borrow_mut().take() {
            button.set_label(&label);
        }
    }

    /// Stop waiting for the keys of a binding, if that is going on.
    fn cancel_capture(&self) {
        self.stop_waiting();

        if self.capture.borrow_mut().take().is_some() {
            self.say("");
        }
    }

    /// A key press on the page; `true` when it was taken for a binding.
    fn key_pressed(
        self: &Rc<Self>,
        controller: &gtk::EventControllerKey,
        key: gdk::Key,
        keycode: u32,
        state: gdk::ModifierType,
    ) -> bool {
        if self.capture.borrow().is_none() {
            return false;
        }

        let layout = controller
            .current_event()
            .and_then(|event| event.downcast::<gdk::KeyEvent>().ok())
            .map(|event| event.layout());

        let Some(spec) = spell(&self.widget.display(), key, keycode, layout, state) else {
            // A modifier on its way down; the key is still to come.
            return true;
        };

        let Some(capture) = self.capture.borrow_mut().take() else {
            return true;
        };

        self.stop_waiting();

        if spec == "Escape" {
            self.say("");
        } else if !spec.contains('+') && key.to_unicode().is_some()
            || spec.starts_with("Shift+") && key.to_unicode().is_some_and(char::is_alphanumeric)
        {
            // A key that types or edits something would be lost to every
            // program.
            self.say(&format!("{spec} needs Super, Ctrl or Alt with it."));
        } else {
            match capture {
                Capture::Rebind(binding) => self.rebind(&binding, &spec),
                Capture::New => {
                    self.new_keys.set_text(&spec);
                    self.say("");
                    self.new_action.grab_focus();
                }
            }
        }

        true
    }

    /// Give a binding other keys. Keys that another binding has are only
    /// taken from it on a yes.
    fn rebind(&self, binding: &Binding, new: &str) {
        let has_keys = binding.origin != Origin::Off;

        // The same keys, pressed again. (Keys this program cannot read, as
        // somebody may have written them in the file, are no keys pressed.)
        if has_keys && parse_keys(&binding.keys).is_some_and(|keys| Some(keys) == parse_keys(new)) {
            self.say("");
            return;
        }

        let mut steps: Vec<Step> = Vec::new();

        if has_keys {
            steps.push((binding.keys.clone(), None));
        }

        steps.push((new.to_string(), Some(binding.action.clone())));

        match self.bound(new) {
            Some(taken) => {
                // First, so that the keys end up with what is bound last.
                steps.insert(0, (taken.keys.clone(), None));

                let offer = Offer {
                    steps,
                    from_form: false,
                };

                self.offer(new, &taken, offer);
            }
            None => self.report(self.apply(&steps)),
        }
    }

    /// Add the binding written in the entries above the list.
    fn add(&self) {
        let keys = self.new_keys.text().trim().to_string();
        let action = self.new_action.text().trim().to_string();

        if parse_keys(&keys).is_none() {
            self.say("Keys are written like Super+Shift+x, with the name of a key at the end.");
            return;
        }

        if let Err(e) = Action::parse(&action) {
            self.say(&e);
            return;
        }

        let bind = (keys.clone(), Some(action));

        if let Some(taken) = self.bound(&keys) {
            let offer = Offer {
                steps: vec![(taken.keys.clone(), None), bind],
                from_form: true,
            };

            self.offer(&keys, &taken, offer);
            return;
        }

        let result = self.apply(&[bind]);

        if result.is_ok() {
            self.new_keys.set_text("");
            self.new_action.set_text("");
        }

        self.report(result);
    }
}
