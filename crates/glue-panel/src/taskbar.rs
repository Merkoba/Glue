//! Icon-only taskbar: pinned applications and the windows of the workspace
//! shown on this panel's monitor.

use crate::apps::{icon_image, App};
use crate::ui::Menu;
use crate::Hub;
use glue_common::ipc::{State, WindowState};
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Key {
    Launcher(String),
    Window(u64),
}

struct Item {
    key: Key,
    button: gtk::Button,
    image: gtk::Image,
    badge: gtk::Image,
    icon: String,
}

pub struct Taskbar {
    pub widget: gtk::Box,
    hub: Rc<Hub>,
    /// Connector name of the monitor this panel sits on.
    output: Option<String>,
    items: RefCell<Vec<Item>>,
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
        });

        for signal in [
            &hub.wm.changed,
            &hub.mpris.changed,
            &hub.apps.pinned_changed,
        ] {
            let weak = Rc::downgrade(&bar);

            signal.connect(move || {
                if let Some(bar) = weak.upgrade() {
                    bar.refresh();
                }
            });
        }

        bar.refresh();
        bar
    }

    /// Windows that belong on this panel, oldest first.
    fn windows(&self, state: &State) -> Vec<WindowState> {
        let output = state
            .outputs
            .iter()
            .find(|o| self.output.is_some() && o.name == self.output)
            .or_else(|| state.outputs.first());

        let Some(output) = output else {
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

    fn refresh(self: &Rc<Self>) {
        let state = self.hub.wm.state();
        let windows = self.windows(&state);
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

        let same = {
            let items = self.items.borrow();
            items.len() == keys.len() && items.iter().zip(&keys).all(|(item, key)| item.key == *key)
        };

        if !same {
            crate::ui::clear(&self.widget);
            let mut items = Vec::with_capacity(keys.len());

            for key in keys {
                let item = self.build_item(key);
                self.widget.append(&item.button);
                items.push(item);
            }

            *self.items.borrow_mut() = items;
        }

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

                    let icon = app
                        .as_ref()
                        .map(|a| a.icon.clone())
                        .unwrap_or_else(|| w.app_id.clone());

                    set_icon(item, &icon, size);

                    let title = if w.title.is_empty() {
                        app.as_ref()
                            .map(|a| a.name.clone())
                            .unwrap_or_else(|| w.app_id.clone())
                    } else {
                        w.title.clone()
                    };

                    item.button.set_tooltip_text(Some(&title));
                    set_class(&item.button, "active", w.focused);
                    set_class(&item.button, "minimized", w.minimized);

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
        let badge = gtk::Image::from_icon_name(crate::ui::pick_icon(&[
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

        // Middle click starts another instance, right click opens the menu.
        // Both act on release: a popup opened while the button is still held
        // gets the pointer grab mid-press and briefly highlights whatever
        // entry ends up under the pointer.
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
                    if let Some(app) = bar.app_for(&k) {
                        app.launch();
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

        Item {
            key,
            button,
            image,
            badge,
            icon: String::from("\0"),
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
                menu.separator();
            }
        }

        // Whatever the application itself exposes in its desktop file.
        if let Some(app) = &app {
            for action in &app.actions {
                let exec = action.exec.clone();
                menu.item(&action.name, None, move || crate::util::launch(&exec));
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
                Some(crate::ui::pick_icon(&[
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

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

fn set_icon(item: &mut Item, icon: &str, size: i32) {
    if item.icon == icon {
        return;
    }

    item.icon = icon.to_string();

    // Reuse the lookup rules of `icon_image`, then copy into our widget.
    let source = icon_image(icon, size);

    match source.storage_type() {
        gtk::ImageType::IconName => {
            let name = source.icon_name();

            let known = name
                .as_ref()
                .is_some_and(|n| gtk::IconTheme::for_display(&item.image.display()).has_icon(n));

            item.image.set_icon_name(Some(if known {
                name.as_deref().unwrap()
            } else {
                "application-x-executable"
            }));
        }
        _ => item.image.set_paintable(source.paintable().as_ref()),
    }

    item.image.set_pixel_size(size);
}
