//! The indicators on the right side of the panel: keyboard layout, Wi-Fi,
//! Bluetooth and volume.

use crate::bluetooth::BtDevice;
use crate::network::{signal_icon, AccessPoint, Security};
use crate::ui::{self, Indicator};
use crate::util::ellipsize;
use crate::Hub;
use gtk::glib;
use gtk::prelude::*;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

// ----- keyboard layout ----------------------------------------------------

pub fn layout(hub: &Rc<Hub>) -> gtk::Widget {
    let ind = Indicator::new(false);
    ind.button.add_css_class("layout");

    ind.button
        .set_tooltip_text(Some("Keyboard layout (click to switch)"));

    let wm = hub.wm.clone();

    ind.button
        .connect_clicked(move |_| wm.action("next-layout", None));

    let update = {
        let wm = hub.wm.clone();
        let button = ind.button.clone();
        let label = ind.label.clone();

        move || {
            let state = wm.state();

            let text = state
                .layout_labels
                .get(state.layout as usize)
                .cloned()
                .unwrap_or_default();

            label.set_text(&text);

            // Nothing to switch between with a single layout.
            button.set_visible(state.layout_labels.len() > 1);
        }
    };

    update();
    hub.wm.changed.connect(update);
    ind.button.upcast()
}

// ----- volume -------------------------------------------------------------

pub fn volume(hub: &Rc<Hub>) -> gtk::Widget {
    let ind = Indicator::new(false);
    ind.button.add_css_class("volume");

    let Some(audio) = hub.audio.clone() else {
        ind.button.set_visible(false);
        return ind.button.upcast();
    };

    ind.button
        .set_tooltip_text(Some("Scroll to change volume, click to mute"));

    let update = {
        let audio = audio.clone();
        let button = ind.button.clone();
        let label = ind.label.clone();

        move || match audio.volume() {
            Some(_) if audio.muted() => {
                label.set_text("Vol: muted");
                button.add_css_class("muted");
            }
            Some(v) => {
                label.set_text(&format!("Vol: {v}%"));
                button.remove_css_class("muted");
            }
            None => {
                label.set_text("Vol: --");
                button.add_css_class("muted");
            }
        }
    };

    update();
    audio.changed.connect(update);
    let a = audio.clone();
    ind.button.connect_clicked(move |_| a.toggle_mute());
    ind.button
        .add_controller(volume_scroll(hub, &audio, || true));

    let mixer = hub.cfg.panel.mixer_command.clone();

    if !mixer.is_empty() {
        let middle = gtk::GestureClick::new();
        middle.set_button(2);
        middle.connect_pressed(move |_, _, _, _| crate::util::launch(&mixer));
        ind.button.add_controller(middle);
    }

    ind.button.upcast()
}

/// A scroll controller that steps the volume, for scrolls where `accept`
/// returns true; other scrolls propagate.
fn volume_scroll(
    hub: &Rc<Hub>,
    audio: &Rc<crate::audio::Audio>,
    accept: impl Fn() -> bool + 'static,
) -> gtk::EventControllerScroll {
    let step = hub.cfg.panel.volume_step as i32;
    let max = hub.cfg.panel.volume_max;
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let pending = Cell::new(0.0f64);
    let audio = audio.clone();

    scroll.connect_scroll(move |_, _, dy| {
        if !accept() {
            return glib::Propagation::Proceed;
        }

        // Mice report whole notches, touchpads many small fractions.
        let mut total = pending.get() + dy;

        while total.abs() >= 1.0 {
            let direction = if total < 0.0 { 1 } else { -1 };
            audio.step(direction * step, max);
            total -= total.signum();
        }

        pending.set(total);
        glib::Propagation::Stop
    });

    scroll
}

/// Lets the wheel change the volume anywhere from the volume indicator's
/// left edge to the screen's right edge, over the full panel height, so the
/// bottom-right corner works without aiming at the indicator itself.
/// `volume` must be the rightmost widget of `bar`.
pub fn volume_corner(hub: &Rc<Hub>, bar: &gtk::Widget, volume: &gtk::Widget) {
    let Some(audio) = hub.audio.clone() else {
        return;
    };

    // Scroll signals carry no position, so track the pointer separately.
    let pointer_x = Rc::new(Cell::new(None::<f64>));
    let motion = gtk::EventControllerMotion::new();

    {
        let pointer_x = pointer_x.clone();
        motion.connect_enter(move |_, x, _| pointer_x.set(Some(x)));
    }

    {
        let pointer_x = pointer_x.clone();
        motion.connect_motion(move |_, x, _| pointer_x.set(Some(x)));
    }

    {
        let pointer_x = pointer_x.clone();
        motion.connect_leave(move |_| pointer_x.set(None));
    }

    bar.add_controller(motion);
    let bar_weak = bar.downgrade();
    let volume_weak = volume.downgrade();

    // Scrolls on the indicator itself are handled (and stopped) by its own
    // controller; this one only sees the margins and gaps around it.
    let accept = move || {
        let (Some(bar), Some(volume), Some(x)) =
            (bar_weak.upgrade(), volume_weak.upgrade(), pointer_x.get())
        else {
            return false;
        };

        volume.is_visible()
            && volume
                .compute_bounds(&bar)
                .is_some_and(|b| x >= b.x() as f64)
    };

    bar.add_controller(volume_scroll(hub, &audio, accept));
}

// ----- shared applet pieces -----------------------------------------------

fn info_label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_max_width_chars(34);
    label.add_css_class(class);
    label
}

/// One line in an applet list: icon, name, status text, optional extras.
fn applet_row(icon: &str, name: &str, status: &str, strong: bool) -> (gtk::Button, gtk::Box) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let image = gtk::Image::from_icon_name(icon);
    image.set_pixel_size(22);
    row.append(&image);
    let label = gtk::Label::new(Some(name));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(24);

    if strong {
        label.add_css_class("strong");
    }

    row.append(&label);

    if !status.is_empty() {
        let s = gtk::Label::new(Some(status));
        s.add_css_class("row-status");
        row.append(&s);
    }

    let button = gtk::Button::new();
    button.set_child(Some(&row));
    button.add_css_class("flat");
    button.add_css_class("applet-row");
    button.set_hexpand(true);
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    line.append(&button);
    (button, line)
}

fn forget_button(tooltip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(ui::pick_icon(&[
        "user-trash-symbolic",
        "edit-delete-symbolic",
        "edit-delete",
    ]));

    b.add_css_class("flat");
    b.add_css_class("row-extra");
    b.set_tooltip_text(Some(tooltip));
    b
}

fn scrolled(list: &gtk::Box) -> gtk::ScrolledWindow {
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_propagate_natural_height(true);
    scroller.set_max_content_height(460);
    scroller.set_child(Some(list));
    scroller
}

// ----- Wi-Fi --------------------------------------------------------------

struct WifiApplet {
    hub: Rc<Hub>,
    popover: gtk::Popover,
    switch: gtk::Switch,
    body: gtk::Box,
    updating_switch: Cell<bool>,
}

pub fn wifi(hub: &Rc<Hub>) -> gtk::Widget {
    let ind = Indicator::new(true);
    ind.button.add_css_class("wifi");
    let (popover, head, body) = ui::applet_popover(&ind.button, "Wi-Fi");
    let switch = gtk::Switch::new();
    switch.set_valign(gtk::Align::Center);
    head.append(&switch);

    let applet = Rc::new(WifiApplet {
        hub: hub.clone(),
        popover: popover.clone(),
        switch: switch.clone(),
        body,
        updating_switch: Cell::new(false),
    });

    let a = applet.clone();

    switch.connect_active_notify(move |s| {
        if !a.updating_switch.get() {
            a.hub.net.set_wifi_enabled(s.is_active());
        }
    });

    // Panel indicator.
    let update_indicator = {
        let net = hub.net.clone();
        let button = ind.button.clone();
        let icon = ind.icon.clone();
        let label = ind.label.clone();

        move || {
            let s = net.state();
            button.set_visible(s.available && (s.has_wifi || s.wired));
            const WEAK: &str = "network-wireless-signal-weak-symbolic";

            let (icon_name, text) = if let (Some(ssid), true) = (&s.ssid, s.device_state == 100) {
                (signal_icon(s.strength), ellipsize(ssid, 18))
            } else if s.has_wifi && s.connecting() {
                (
                    ui::pick_icon(&["network-wireless-acquiring-symbolic", WEAK]),
                    "Connecting…".to_string(),
                )
            } else if s.wired {
                (
                    ui::pick_icon(&[
                        "network-wired-symbolic",
                        "network-wired-activated-symbolic",
                        "network-wired",
                    ]),
                    "Wired".to_string(),
                )
            } else if s.has_wifi && !s.wifi_enabled {
                (
                    ui::pick_icon(&[
                        "network-wireless-disabled-symbolic",
                        "network-wireless-offline-symbolic",
                        WEAK,
                    ]),
                    "Wi-Fi off".to_string(),
                )
            } else {
                (
                    ui::pick_icon(&[
                        "network-wireless-offline-symbolic",
                        "network-wireless-disconnected-symbolic",
                        WEAK,
                    ]),
                    "Offline".to_string(),
                )
            };

            icon.set_icon_name(Some(icon_name));
            label.set_text(&text);
        }
    };

    update_indicator();
    hub.net.changed.connect(update_indicator);
    let weak = Rc::downgrade(&applet);

    hub.net.changed.connect(move || {
        if let Some(a) = weak.upgrade() {
            if a.popover.is_visible() {
                a.rebuild();
            }
        }
    });

    // While open: list networks and rescan every few seconds.
    let open = Rc::new(Cell::new(false));
    let (a, o) = (applet.clone(), open.clone());

    popover.connect_show(move |_| {
        o.set(true);
        a.hub.net.begin_scan();
        a.rebuild();
        let (net, o) = (a.hub.net.clone(), o.clone());

        glib::timeout_add_local(Duration::from_secs(8), move || {
            if o.get() {
                net.request_scan();
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    });

    let (a, o) = (applet.clone(), open);

    popover.connect_closed(move |_| {
        o.set(false);
        a.hub.net.end_scan();
    });

    ind.button.connect_clicked(move |_| popover.popup());
    ind.button.upcast()
}

impl WifiApplet {
    fn rebuild(self: &Rc<Self>) {
        let net = &self.hub.net;
        let state = net.state();
        self.updating_switch.set(true);
        self.switch.set_active(state.wifi_enabled);
        self.switch.set_sensitive(state.has_wifi);
        self.updating_switch.set(false);
        ui::clear(&self.body);

        if let Some(message) = net.message.borrow().as_ref() {
            self.body.append(&info_label(message, "applet-error"));
        }

        if !state.has_wifi {
            self.body
                .append(&info_label("No Wi-Fi adapter found.", "applet-note"));

            return;
        }

        if !state.wifi_enabled {
            self.body
                .append(&info_label("Wi-Fi is turned off.", "applet-note"));

            return;
        }

        if state.aps.is_empty() {
            self.body
                .append(&info_label("Looking for networks…", "applet-note"));

            return;
        }

        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);

        for ap in &state.aps {
            let status = if ap.active && state.device_state == 100 {
                "Connected"
            } else if ap.active {
                "Connecting…"
            } else if ap.known.is_some() {
                "Saved"
            } else if ap.security != Security::Open {
                "Secured"
            } else {
                ""
            };

            let (button, line) = applet_row(signal_icon(ap.strength), &ap.ssid, status, ap.active);
            let (this, a) = (self.clone(), ap.clone());
            button.connect_clicked(move |_| this.activate(&a));

            button.set_tooltip_text(Some(if ap.active {
                "Click to disconnect"
            } else {
                "Click to connect"
            }));

            if ap.known.is_some() {
                let forget = forget_button("Forget this network and its password");
                let (this, a) = (self.clone(), ap.clone());
                forget.connect_clicked(move |_| this.hub.net.forget(&a));
                line.append(&forget);
            }

            list.append(&line);
        }

        self.body.append(&scrolled(&list));
    }

    fn activate(self: &Rc<Self>, ap: &AccessPoint) {
        let net = &self.hub.net;

        if ap.active {
            net.disconnect();
        } else if ap.known.is_some() || ap.security == Security::Open {
            net.connect(ap, None);
        } else if matches!(ap.security, Security::Psk | Security::Sae) {
            self.ask_password(ap);
        } else {
            *net.message.borrow_mut() = Some(format!(
                "\"{}\" uses a kind of security that cannot be set up here. \
                 Create the connection once with nm-connection-editor or nmtui.",
                ap.ssid
            ));

            self.rebuild();
        }
    }

    /// Ask for the network password in a small dialog of its own.
    ///
    /// A popup of the panel cannot reliably receive keyboard input (the
    /// panel never holds keyboard focus), so the prompt is a separate layer
    /// surface that takes the keyboard exclusively while it is open.
    fn ask_password(self: &Rc<Self>, ap: &AccessPoint) {
        use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

        let Some(panel) = self.popover.root().and_downcast::<gtk::Window>() else {
            return;
        };

        let monitor = panel
            .surface()
            .and_then(|s| WidgetExt::display(&panel).monitor_at_surface(&s));

        self.popover.popdown();
        let dialog = gtk::Window::new();

        if let Some(app) = panel.application() {
            dialog.set_application(Some(&app));
        }

        dialog.add_css_class("glue-dialog");
        dialog.set_decorated(false);
        dialog.init_layer_shell();
        dialog.set_namespace(Some("glue-dialog"));
        dialog.set_layer(Layer::Overlay);
        dialog.set_monitor(monitor.as_ref());
        dialog.set_anchor(Edge::Bottom, true);
        dialog.set_anchor(Edge::Right, true);
        dialog.set_margin(Edge::Bottom, 12);
        dialog.set_margin(Edge::Right, 12);
        dialog.set_keyboard_mode(KeyboardMode::Exclusive);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 14);
        content.add_css_class("dialog-box");
        content.set_size_request(440, -1);
        let title = gtk::Label::new(Some(&format!("Connect to {}", ap.ssid)));
        title.set_xalign(0.0);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title.set_max_width_chars(30);
        title.add_css_class("applet-title");
        content.append(&title);
        let entry = gtk::PasswordEntry::new();
        entry.set_show_peek_icon(true);
        entry.set_property("placeholder-text", "Wi-Fi password");
        content.append(&entry);
        let hint = info_label("", "applet-error");
        hint.set_visible(false);
        content.append(&hint);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        buttons.set_halign(gtk::Align::End);
        let cancel = gtk::Button::with_label("Cancel");
        let connect = gtk::Button::with_label("Connect");
        connect.add_css_class("suggested-action");
        buttons.append(&cancel);
        buttons.append(&connect);
        content.append(&buttons);
        dialog.set_child(Some(&content));

        let submit = {
            let (net, ap, entry, dialog, hint) = (
                self.hub.net.clone(),
                ap.clone(),
                entry.clone(),
                dialog.clone(),
                hint.clone(),
            );

            move || {
                let password = entry.text().to_string();

                // WPA passphrases are 8 to 63 characters (or 64 hex digits).
                if !(8..=64).contains(&password.len()) {
                    hint.set_text("The password must be 8 to 63 characters long.");
                    hint.set_visible(true);
                    return;
                }

                net.connect(&ap, Some(password));
                dialog.close();
            }
        };

        let s = submit.clone();
        entry.connect_activate(move |_| s());
        connect.connect_clicked(move |_| submit());
        let d = dialog.clone();
        cancel.connect_clicked(move |_| d.close());
        let keys = gtk::EventControllerKey::new();
        let d = dialog.clone();

        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                d.close();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });

        dialog.add_controller(keys);
        dialog.present();
        entry.grab_focus();
    }
}

// ----- Bluetooth ----------------------------------------------------------

pub fn bluetooth(hub: &Rc<Hub>) -> gtk::Widget {
    let ind = Indicator::new(true);
    ind.button.add_css_class("bluetooth");
    let (popover, head, body) = ui::applet_popover(&ind.button, "Bluetooth");
    let switch = gtk::Switch::new();
    switch.set_valign(gtk::Align::Center);
    head.append(&switch);
    let updating_switch = Rc::new(Cell::new(false));
    let (bt, u) = (hub.bt.clone(), updating_switch.clone());

    switch.connect_active_notify(move |s| {
        if !u.get() {
            bt.set_powered(s.is_active());
        }
    });

    let update_indicator = {
        let bt = hub.bt.clone();
        let button = ind.button.clone();
        let icon = ind.icon.clone();
        let label = ind.label.clone();

        move || {
            let s = bt.state();
            button.set_visible(s.available);
            let connected = s.connected();

            const OFF: &[&str] = &[
                "bluetooth-disabled-symbolic",
                "network-bluetooth-inactive-symbolic",
                "bluetooth-symbolic",
                "network-bluetooth-symbolic",
                "bluetooth",
            ];

            const ON: &[&str] = &[
                "bluetooth-symbolic",
                "network-bluetooth-symbolic",
                "bluetooth-active-symbolic",
                "bluetooth",
            ];

            const ACTIVE: &[&str] = &[
                "bluetooth-active-symbolic",
                "network-bluetooth-activated-symbolic",
                "bluetooth-symbolic",
                "network-bluetooth-symbolic",
                "bluetooth",
            ];

            let (icons, text) = match (s.powered, connected.len()) {
                (false, _) => (OFF, "Off".to_string()),
                (true, 0) => (ON, "On".to_string()),
                (true, 1) => (ACTIVE, ellipsize(&connected[0].name, 16)),
                (true, n) => (ACTIVE, format!("{n} devices")),
            };

            icon.set_icon_name(Some(ui::pick_icon(icons)));
            label.set_text(&text);
        }
    };

    update_indicator();
    hub.bt.changed.connect(update_indicator);

    let rebuild: Rc<dyn Fn()> = {
        let bt = hub.bt.clone();
        let (switch, body, u) = (switch.clone(), body.clone(), updating_switch.clone());

        Rc::new(move || {
            let state = bt.state();
            u.set(true);
            switch.set_active(state.powered);
            u.set(false);
            ui::clear(&body);

            if let Some(message) = bt.message.borrow().as_ref() {
                body.append(&info_label(message, "applet-error"));
            }

            if !state.powered {
                body.append(&info_label("Bluetooth is turned off.", "applet-note"));
                return;
            }

            let list = gtk::Box::new(gtk::Orientation::Vertical, 2);

            for device in &state.devices {
                let status = if bt.is_busy(&device.path) {
                    if device.connected {
                        "Disconnecting…"
                    } else {
                        "Connecting…"
                    }
                } else if device.connected {
                    "Connected"
                } else if device.paired {
                    "Paired"
                } else {
                    ""
                };

                let (button, line) =
                    applet_row(&device_icon(device), &device.name, status, device.connected);

                button.set_tooltip_text(Some(if device.connected {
                    "Click to disconnect"
                } else if device.paired {
                    "Click to connect"
                } else {
                    "Click to pair and connect"
                }));

                let (b, d) = (bt.clone(), device.clone());
                button.connect_clicked(move |_| b.toggle(&d));

                if device.paired {
                    let forget = forget_button("Forget this device");
                    let (b, d) = (bt.clone(), device.clone());
                    forget.connect_clicked(move |_| b.forget(&d));
                    line.append(&forget);
                }

                list.append(&line);
            }

            if !state.devices.is_empty() {
                body.append(&scrolled(&list));
            }

            let note = if state.discovering {
                "Searching for nearby devices…"
            } else if state.devices.is_empty() {
                "No devices."
            } else {
                ""
            };

            if !note.is_empty() {
                body.append(&info_label(note, "applet-note"));
            }
        })
    };

    let (p, r) = (popover.clone(), rebuild.clone());

    hub.bt.changed.connect(move || {
        if p.is_visible() {
            r();
        }
    });

    let (bt, r) = (hub.bt.clone(), rebuild);

    popover.connect_show(move |_| {
        bt.begin_discovery();
        r();
    });

    let bt = hub.bt.clone();
    popover.connect_closed(move |_| bt.end_discovery());
    ind.button.connect_clicked(move |_| popover.popup());
    ind.button.upcast()
}

fn device_icon(device: &BtDevice) -> String {
    let fallback = || {
        ui::pick_icon(&[
            "bluetooth-symbolic",
            "network-bluetooth-symbolic",
            "bluetooth",
        ])
        .to_string()
    };

    if device.icon.is_empty() {
        return fallback();
    }

    let Some(display) = gtk::gdk::Display::default() else {
        return fallback();
    };

    let theme = gtk::IconTheme::for_display(&display);
    let symbolic = format!("{}-symbolic", device.icon);

    if theme.has_icon(&symbolic) {
        symbolic
    } else if theme.has_icon(&device.icon) {
        device.icon.clone()
    } else {
        fallback()
    }
}
