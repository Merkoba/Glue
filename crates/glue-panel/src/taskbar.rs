//! Icon-only taskbar: pinned applications and the windows of the workspace
//! shown on this panel's monitor.

use crate::apps::{icon_image, App};
use crate::ui::{self, set_class, Menu};
use crate::Hub;
use glue_common::ipc::{State, WindowState};
use glue_common::process;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Key {
    Launcher(String),
    Window(u64),
}

/// Horizontal pointer travel before a press on a pinned item becomes a drag.
const DRAG_THRESHOLD: f64 = 12.0;

/// A pinned app being dragged to a new place.
struct Drag {
    /// Desktop id of the pinned app.
    pin: String,
    /// Where the press happened, in taskbar coordinates.
    start_x: f64,
    moved: bool,
}

struct Item {
    key: Key,
    button: gtk::Button,
    image: gtk::Image,
    badge: gtk::Image,
    /// Icon shown right now; `None` until the first refresh.
    icon: Option<String>,
}

pub struct Taskbar {
    pub widget: gtk::Box,
    hub: Rc<Hub>,
    /// Connector name of the monitor this panel sits on.
    output: Option<String>,
    items: RefCell<Vec<Item>>,
    drag: RefCell<Option<Drag>>,
}

impl Taskbar {
    pub fn new(hub: &Rc<Hub>, output: Option<String>) -> Rc<Taskbar> {
        let widget = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        widget.add_css_class("taskbar");

        let bar = Rc::new(Taskbar {
            widget,
            hub: hub.clone(),
            output,
            items: RefCell::new(Vec::new()),
            drag: RefCell::new(None),
        });

        bar.setup_reorder();

        for signal in [
            &hub.wm.changed,
            &hub.mpris.changed,
            &hub.apps.pinned_changed,
        ] {
            signal.connect_weak(&bar, |bar| bar.refresh());
        }

        bar.refresh();
        bar
    }

    /// Windows that belong on this panel, oldest first.
    fn windows(&self, state: &State) -> Vec<WindowState> {
        let Some(output) = crate::wmclient::output_of(state, &self.output) else {
            return Vec::new();
        };

        let mut windows: Vec<WindowState> = state
            .windows
            .iter()
            .filter(|w| {
                w.output == Some(output.id)
                    && (w.sticky || w.workspace == output.workspace)
                    && !w.has_parent
            })
            .cloned()
            .collect();

        windows.sort_by_key(|w| w.id);
        windows
    }

    /// The items the taskbar should show, in order.
    fn keys(&self, windows: &[WindowState]) -> Vec<Key> {
        let app_of = |w: &WindowState| self.hub.apps.for_window(&w.app_id);

        // Pinned apps keep their slot; their windows take its place.
        let mut keys = Vec::new();
        let mut placed = vec![false; windows.len()];

        for pinned in self.hub.apps.pinned() {
            let mut any = false;

            for (i, w) in windows.iter().enumerate() {
                if !placed[i] && app_of(w).is_some_and(|a| a.id == pinned) {
                    placed[i] = true;
                    any = true;
                    keys.push(Key::Window(w.id));
                }
            }

            if !any && self.hub.apps.by_id(&pinned).is_some() {
                keys.push(Key::Launcher(pinned));
            }
        }

        for (i, w) in windows.iter().enumerate() {
            if !placed[i] {
                keys.push(Key::Window(w.id));
            }
        }

        keys
    }

    /// Make the buttons match `keys`, building and dropping as few as needed.
    fn sync_items(self: &Rc<Self>, keys: Vec<Key>) {
        if self.items.borrow().iter().map(|item| &item.key).eq(&keys) {
            return;
        }

        // Keep the widgets of items that stay: a pinned app that is being
        // dragged must not lose its button mid-drag.
        let mut old = std::mem::take(&mut *self.items.borrow_mut());
        let mut items = Vec::with_capacity(keys.len());

        for key in keys {
            let item = match old.iter().position(|item| item.key == key) {
                Some(pos) => old.swap_remove(pos),
                None => {
                    let item = self.build_item(key);
                    self.widget.append(&item.button);
                    item
                }
            };

            items.push(item);
        }

        for item in old {
            self.widget.remove(&item.button);
        }

        let mut previous: Option<&gtk::Button> = None;

        for item in &items {
            self.widget.reorder_child_after(&item.button, previous);
            previous = Some(&item.button);
        }

        *self.items.borrow_mut() = items;
    }

    fn refresh(self: &Rc<Self>) {
        let state = self.hub.wm.state();
        let windows = self.windows(&state);
        self.sync_items(self.keys(&windows));
        let app_of = |w: &WindowState| self.hub.apps.for_window(&w.app_id);
        let size = self.hub.cfg.panel.icon_size;

        for item in self.items.borrow_mut().iter_mut() {
            match &item.key {
                Key::Launcher(id) => {
                    let app = self.hub.apps.by_id(id);
                    let icon = app.as_ref().map(|a| a.icon.clone()).unwrap_or_default();
                    set_icon(item, &icon, size);

                    item.button
                        .set_tooltip_text(app.as_ref().map(|a| a.name.as_str()));

                    item.badge.set_visible(false);
                }
                Key::Window(id) => {
                    let Some(w) = windows.iter().find(|w| w.id == *id) else {
                        continue;
                    };

                    let app = app_of(w);

                    let icon = app.as_ref().map_or(&w.app_id, |a| &a.icon);
                    set_icon(item, icon, size);

                    let title = if w.title.is_empty() {
                        app.as_ref().map_or(&w.app_id, |a| &a.name)
                    } else {
                        &w.title
                    };

                    item.button.set_tooltip_text(Some(title));
                    set_class(&item.button, "active", w.focused);

                    let playing = self
                        .hub
                        .mpris
                        .player_for(&w.app_id, app.as_ref().map(|a| a.id.as_str()), w.pid)
                        .is_some_and(|p| p.playing());

                    item.badge.set_visible(playing);
                }
            }
        }
    }

    fn build_item(self: &Rc<Self>, key: Key) -> Item {
        let cfg = &self.hub.cfg.panel;
        let image = gtk::Image::new();
        image.set_pixel_size(cfg.icon_size);
        image.set_halign(gtk::Align::Center);
        image.set_valign(gtk::Align::Center);
        image.add_css_class("task-icon");

        // Small "this app is playing audio" marker in the corner.
        let badge = gtk::Image::from_icon_name(ui::pick_icon(&[
            "audio-volume-high-symbolic",
            "audio-speakers-symbolic",
            "audio-volume-high",
        ]));

        badge.set_pixel_size((cfg.icon_size * 4 / 10).max(14));
        badge.set_halign(gtk::Align::End);
        badge.set_valign(gtk::Align::Start);
        badge.add_css_class("playing-badge");
        badge.set_visible(false);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        line.add_css_class("task-line");
        line.set_halign(gtk::Align::Center);
        line.set_valign(gtk::Align::End);

        // The button itself spans the full panel height and has no margins,
        // so every pixel of the taskbar (including the screen corner for the
        // first item) is clickable. The visible pill is drawn on this inner
        // body instead.
        let overlay = gtk::Overlay::new();
        overlay.add_css_class("task-body");
        overlay.set_child(Some(&image));
        overlay.add_overlay(&line);
        overlay.add_overlay(&badge);

        let button = gtk::Button::new();
        button.set_child(Some(&overlay));
        button.add_css_class("flat");
        button.add_css_class("task");

        button.add_css_class(if matches!(key, Key::Window(_)) {
            "running"
        } else {
            "launcher"
        });

        button.set_size_request(cfg.item_width, -1);

        // Windows react to a single click. Pinned launchers need a double
        // click, so a stray click never starts an application.
        let weak = Rc::downgrade(self);
        let k = key.clone();
        let last_click: Cell<Option<Instant>> = Cell::new(None);

        button.connect_clicked(move |_| {
            let Some(bar) = weak.upgrade() else { return };

            if matches!(k, Key::Launcher(_)) {
                let now = Instant::now();

                let limit = gtk::Settings::default()
                    .map_or(400, |s| s.gtk_double_click_time())
                    .max(1) as u64;

                let double = last_click
                    .get()
                    .is_some_and(|t| now.duration_since(t) <= Duration::from_millis(limit));

                last_click.set(if double { None } else { Some(now) });

                if !double {
                    return;
                }
            }

            bar.primary(&k);
        });

        // Middle click closes the window, right click opens the menu. A
        // pinned launcher ignores the middle click: it takes the place of
        // its last window, so a second click meant for another window would
        // start the application again. Both act on release: a popup opened
        // while the button is still held gets the pointer grab mid-press and
        // briefly highlights whatever entry ends up under the pointer.
        let extra = gtk::GestureClick::new();
        extra.set_button(0);

        extra.connect_pressed(|gesture, _, _, _| {
            if matches!(gesture.current_button(), 2 | 3) {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        });

        let weak = Rc::downgrade(self);
        let k = key.clone();

        extra.connect_released(move |gesture, _, _, _| {
            let Some(bar) = weak.upgrade() else { return };

            match gesture.current_button() {
                2 => {
                    if let Key::Window(id) = &k {
                        bar.hub.wm.action("close", Some(*id));
                    }
                }
                3 => {
                    if let Some(widget) = gesture.widget() {
                        bar.context_menu(&k, &widget);
                    }
                }
                _ => {}
            }
        });

        button.add_controller(extra);

        // A right click that closed another popup never reaches the gesture.
        let weak = Rc::downgrade(self);
        let k = key.clone();

        ui::on_passed_secondary(&button, move |button| {
            if let Some(bar) = weak.upgrade() {
                bar.context_menu(&k, button.upcast_ref());
            }
        });

        Item {
            key,
            button,
            image,
            badge,
            icon: None,
        }
    }

    /// Let pinned apps be dragged along the taskbar to reorder them.
    fn setup_reorder(self: &Rc<Self>) {
        let drag = gtk::GestureDrag::new();
        drag.set_button(1);

        // Watch from above the buttons: they keep handling plain clicks, and
        // lose the press only once it turns into a drag.
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);

        let weak = Rc::downgrade(self);

        drag.connect_drag_begin(move |_, x, _| {
            if let Some(bar) = weak.upgrade() {
                let pin = bar.pin_at(x).map(|(pin, ..)| pin);

                *bar.drag.borrow_mut() = pin.map(|pin| Drag {
                    pin,
                    start_x: x,
                    moved: false,
                });
            }
        });

        let weak = Rc::downgrade(self);

        drag.connect_drag_update(move |gesture, dx, _| {
            if let Some(bar) = weak.upgrade() {
                bar.drag_update(gesture, dx);
            }
        });

        // A drag ends the same way whether it is dropped or cancelled.
        let end = {
            let weak = Rc::downgrade(self);

            move || {
                if let Some(bar) = weak.upgrade() {
                    bar.drag_end();
                }
            }
        };

        drag.connect_drag_end({
            let end = end.clone();
            move |_, _, _| end()
        });

        drag.connect_cancel(move |_, _| end());

        self.widget.add_controller(drag);
    }

    /// The pinned app an item stands for: a launcher, or a window that has
    /// taken its launcher's place.
    fn pin_of(&self, key: &Key) -> Option<String> {
        match key {
            Key::Launcher(id) => Some(id.clone()),
            Key::Window(_) => self
                .app_for(key)
                .map(|app| app.id.clone())
                .filter(|id| self.hub.apps.is_pinned(id)),
        }
    }

    /// The pinned app at a taskbar x coordinate, with the left and right
    /// end of all its items together.
    fn pin_at(&self, x: f64) -> Option<(String, f64, f64)> {
        let items = self.items.borrow();

        let spans: Vec<(Option<String>, f64, f64)> = items
            .iter()
            .filter_map(|item| {
                let bounds = item.button.compute_bounds(&self.widget)?;
                let left = bounds.x() as f64;
                Some((self.pin_of(&item.key), left, left + bounds.width() as f64))
            })
            .collect();

        let pin = spans
            .iter()
            .find(|(_, left, right)| x >= *left && x < *right)
            .and_then(|(pin, ..)| pin.clone())?;

        let own = || spans.iter().filter(|(p, ..)| p.as_ref() == Some(&pin));
        let left = own().map(|s| s.1).fold(f64::INFINITY, f64::min);
        let right = own().map(|s| s.2).fold(f64::NEG_INFINITY, f64::max);
        Some((pin, left, right))
    }

    fn drag_update(&self, gesture: &gtk::GestureDrag, dx: f64) {
        let (pin, x, started) = {
            let mut drag = self.drag.borrow_mut();
            let Some(drag) = drag.as_mut() else { return };

            if !drag.moved && dx.abs() < DRAG_THRESHOLD {
                return;
            }

            let started = !std::mem::replace(&mut drag.moved, true);
            (drag.pin.clone(), drag.start_x + dx, started)
        };

        if started {
            // From here on this is a drag: the button under the pointer
            // must not also treat it as a click.
            gesture.set_state(gtk::EventSequenceState::Claimed);

            for item in self.items.borrow().iter() {
                if self.pin_of(&item.key).as_ref() == Some(&pin) {
                    item.button.add_css_class("dragging");
                }
            }
        }

        let Some((target, left, right)) = self.pin_at(x) else {
            return;
        };

        let pinned = self.hub.apps.pinned();
        let index = |id: &String| pinned.iter().position(|p| p == id);

        let (Some(from), Some(to)) = (index(&pin), index(&target)) else {
            return;
        };

        // Swap only once the pointer is past the middle of the neighbour.
        // Right after the swap it is then on the far half of that
        // neighbour's new place, which keeps the two from flipping back.
        let middle = (left + right) / 2.0;

        if (from < to && x > middle) || (from > to && x < middle) {
            self.hub.apps.move_pinned(&pin, to);
        }
    }

    fn drag_end(&self) {
        if self.drag.borrow_mut().take().is_some() {
            for item in self.items.borrow().iter() {
                item.button.remove_css_class("dragging");
            }
        }
    }

    fn window(&self, id: u64) -> Option<WindowState> {
        self.hub
            .wm
            .state()
            .windows
            .iter()
            .find(|w| w.id == id)
            .cloned()
    }

    fn app_for(&self, key: &Key) -> Option<Rc<App>> {
        match key {
            Key::Launcher(id) => self.hub.apps.by_id(id),
            Key::Window(id) => self
                .window(*id)
                .and_then(|w| self.hub.apps.for_window(&w.app_id)),
        }
    }

    fn primary(&self, key: &Key) {
        match key {
            Key::Launcher(id) => {
                if let Some(app) = self.hub.apps.by_id(id) {
                    app.launch();
                }
            }
            Key::Window(id) => self.hub.wm.action("activate-or-minimize", Some(*id)),
        }
    }

    /// The slider of a media player's own volume (not the system's), for its
    /// menu. `volume` is where it stands now, 0.0 to 1.0.
    fn player_volume(&self, bus: &str, volume: f64) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.add_css_class("media-volume");

        let icon = gtk::Image::from_icon_name(ui::pick_icon(&[
            "audio-volume-high-symbolic",
            "audio-volume-high",
        ]));

        icon.set_pixel_size(18);
        row.append(&icon);
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
        scale.set_increments(1.0, 5.0);
        scale.set_draw_value(false);
        scale.set_hexpand(true);
        scale.set_size_request(180, -1);
        scale.set_tooltip_text(Some("Player volume"));

        // Set before the handler is connected, so that opening the menu does
        // not write the volume back to the player.
        let percent = (volume * 100.0).round().clamp(0.0, 100.0);
        scale.set_value(percent);

        let mpris = self.hub.mpris.clone();
        let bus = bus.to_string();
        let sent = Cell::new(percent);

        scale.connect_value_changed(move |scale| {
            // A drag reports many positions within one percent.
            let percent = scale.value().round();

            if sent.replace(percent) != percent {
                mpris.set_volume(&bus, percent / 100.0);
            }
        });

        row.append(&scale);
        row
    }

    fn context_menu(self: &Rc<Self>, key: &Key, parent: &gtk::Widget) {
        let hub = &self.hub;
        let menu = Menu::new(parent);
        let app = self.app_for(key);

        let window = match key {
            Key::Window(id) => self.window(*id),
            Key::Launcher(_) => None,
        };

        // Media controls, when the application is a media player.
        if let Some(w) = &window {
            let player =
                hub.mpris
                    .player_for(&w.app_id, app.as_ref().map(|a| a.id.as_str()), w.pid);

            if let Some(player) = player {
                menu.header(&player.track());
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                row.set_halign(gtk::Align::Center);
                row.add_css_class("media-row");

                let controls = [
                    (
                        "media-skip-backward-symbolic",
                        "Previous",
                        player.can_previous,
                    ),
                    (
                        if player.playing() {
                            "media-playback-pause-symbolic"
                        } else {
                            "media-playback-start-symbolic"
                        },
                        "PlayPause",
                        true,
                    ),
                    ("media-skip-forward-symbolic", "Next", player.can_next),
                ];

                for (icon, method, enabled) in controls {
                    let b = gtk::Button::from_icon_name(icon);
                    b.add_css_class("flat");
                    b.add_css_class("media-button");
                    b.set_sensitive(enabled);
                    let mpris = hub.mpris.clone();
                    let bus = player.bus.clone();
                    let popover = menu.popover.clone();

                    b.connect_clicked(move |_| {
                        mpris.control(&bus, method);

                        // Play/pause closes the menu; skipping tracks keeps
                        // it open so several can be skipped in a row.
                        if method == "PlayPause" {
                            popover.popdown();
                        }
                    });

                    row.append(&b);
                }

                menu.list.append(&row);

                if let Some(volume) = player.volume.filter(|_| player.can_control) {
                    menu.list.append(&self.player_volume(&player.bus, volume));
                }

                menu.separator();
            }
        }

        // Whatever the application itself exposes in its desktop file.
        if let Some(app) = &app {
            for action in &app.actions {
                let exec = action.exec.clone();
                menu.item(&action.name, None, move || process::spawn_shell(&exec));
            }

            menu.separator();
            let a = app.clone();

            let label = if window.is_some() {
                "Open new window"
            } else {
                "Open"
            };

            menu.item(label, Some(&app.icon), move || a.launch());
            let pinned = hub.apps.is_pinned(&app.id);
            let apps = hub.apps.clone();
            let id = app.id.clone();

            menu.item(
                if pinned {
                    "Unpin from panel"
                } else {
                    "Pin to panel"
                },
                Some(ui::pick_icon(&[
                    "view-pin-symbolic",
                    "window-pin-symbolic",
                    "pin-symbolic",
                    "window-pin",
                ])),
                move || apps.set_pinned(&id, !pinned),
            );
        }

        if let Some(w) = window {
            menu.separator();
            let id = w.id;

            let act = |action: &'static str| {
                let wm = hub.wm.clone();
                move || wm.action(action, Some(id))
            };

            menu.check("Keep above others", w.above, act("toggle-above"));
            menu.check("Show on all workspaces", w.sticky, act("toggle-sticky"));
            let count = hub.wm.state().workspaces;

            if count > 1 && !w.sticky {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                row.add_css_class("workspace-row");
                let label = gtk::Label::new(Some("Move to workspace"));
                label.set_xalign(0.0);
                label.set_hexpand(true);
                row.append(&label);

                for n in 0..count {
                    let b = gtk::Button::with_label(&(n + 1).to_string());
                    b.add_css_class("flat");
                    b.add_css_class("workspace-button");

                    if n == w.workspace {
                        b.add_css_class("current");
                        b.set_sensitive(false);
                    }

                    let wm = hub.wm.clone();
                    let popover = menu.popover.clone();

                    b.connect_clicked(move |_| {
                        popover.popdown();
                        wm.action(&format!("move-to-workspace {}", n + 1), Some(id));
                    });

                    row.append(&b);
                }

                menu.list.append(&row);
            }

            menu.separator();

            menu.item(
                if w.maximized { "Restore" } else { "Maximize" },
                Some("window-maximize-symbolic"),
                act("maximize"),
            );

            if !w.minimized {
                menu.item(
                    "Minimize",
                    Some("window-minimize-symbolic"),
                    act("minimize"),
                );
            }

            menu.separator();
            menu.item("Close", Some("window-close-symbolic"), act("close"));
        }

        menu.popup();
    }
}

/// Show `icon` on an item, unless it already does.
fn set_icon(item: &mut Item, icon: &str, size: i32) {
    if item.icon.as_deref() == Some(icon) {
        return;
    }

    item.icon = Some(icon.to_string());

    // Reuse the lookup rules of `icon_image`, then copy into our widget.
    let source = icon_image(icon, size);

    match source.storage_type() {
        gtk::ImageType::IconName => {
            let theme = gtk::IconTheme::for_display(&item.image.display());
            let name = source.icon_name().filter(|n| theme.has_icon(n));

            item.image
                .set_icon_name(Some(name.as_deref().unwrap_or("application-x-executable")));
        }
        _ => item.image.set_paintable(source.paintable().as_ref()),
    }

    item.image.set_pixel_size(size);
}
