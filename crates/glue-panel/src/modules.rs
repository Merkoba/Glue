//! The indicators on the right side of the panel: keyboard layout, network
//! (the `wifi` module) and Bluetooth, and the volume that the clock's
//! indicator shows.

use crate::bluetooth::{Bluetooth, BtDevice, BtStatus};
use crate::network::{signal_icon, AccessPoint, Link, NetStatus, Reach, Security};
use crate::ui::{self, Indicator};
use crate::Hub;
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

// ----- keyboard layout ----------------------------------------------------

pub fn layout(hub: &Rc<Hub>) -> gtk::Widget {
    let ind = Indicator::new(false);
    ind.button.add_css_class("layout");

    ind.button
        .set_tooltip_text(Some("Keyboard layout (click to switch)"));

    let wm = hub.wm.clone();

    ind.button
        .connect_clicked(move |_| wm.action("next-layout", None));

    let wm = hub.wm.clone();
    let label = ind.label.clone();

    let update = move |button: &gtk::Button| {
        let state = wm.state();

        let text = state
            .layout_labels
            .get(state.layout as usize)
            .cloned()
            .unwrap_or_default();

        label.set_text(&text);

        // Nothing to switch between with a single layout.
        button.set_visible(state.layout_labels.len() > 1);
    };

    update(&ind.button);

    // For as long as the button is there: gluewm's connection outlives the
    // panel of a monitor that is unplugged.
    hub.wm.changed.connect_object(&ind.button, update);

    ind.button.upcast()
}

// ----- volume -------------------------------------------------------------

/// Put the volume on `ind`, the indicator of the clock: its label shows the
/// volume, the wheel over it changes it and a middle click mutes. The left
/// and right clicks stay with the clock (clock.rs). Returns whether there is a
/// volume to show; without one the label stays hidden.
pub(crate) fn show_volume(hub: &Rc<Hub>, ind: &Indicator) -> bool {
    let Some(audio) = hub.audio.clone() else {
        return false;
    };

    ind.button.add_css_class("volume");
    ind.label.set_visible(true);

    let update = {
        let audio = audio.clone();
        let label = ind.label.clone();

        move |button: &gtk::Button| match audio.volume() {
            Some(_) if audio.muted() => {
                label.set_text("Muted");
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

    update(&ind.button);

    // For as long as the button is there: the audio service outlives the
    // panel of a monitor that is unplugged.
    audio.changed.connect_object(&ind.button, update);

    // Weak, as the controllers live on the button. What happens inside the
    // open popup bubbles up to the button it hangs on, so the wheel and the
    // middle click only count while it is closed: turning the wheel over the
    // notification history must not change the volume.
    let weak = ind.button.downgrade();
    let closed = move || weak.upgrade().is_some_and(|b| !ui::popup_open(&b));

    ind.button
        .add_controller(volume_scroll(hub, &audio, closed.clone()));

    let middle = gtk::GestureClick::new();
    middle.set_button(gdk::BUTTON_MIDDLE);

    middle.connect_pressed(move |_, _, _, _| {
        if closed() {
            audio.toggle_mute();
        }
    });

    ind.button.add_controller(middle);
    true
}

/// Most notches taken from one scroll event; a device that reports more in
/// one go is not telling the truth.
const MAX_NOTCHES: f64 = 20.0;

/// The whole wheel notches a scroll of `dy` adds up to, with what is left
/// of earlier ones in `pending`: mice report whole notches, touchpads many
/// small fractions. Negative is up.
fn notches(pending: &Cell<f64>, dy: f64) -> i32 {
    if !dy.is_finite() {
        return 0;
    }

    let total = (pending.get() + dy).clamp(-MAX_NOTCHES, MAX_NOTCHES);
    let whole = total.trunc();
    pending.set(total - whole);
    whole as i32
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

        let turned = notches(&pending, dy);

        // Up is louder.
        for _ in 0..turned.abs() {
            audio.step(-turned.signum() * step, max);
        }

        glib::Propagation::Stop
    });

    scroll
}

/// Lets the wheel change the volume anywhere from the left edge of `volume`
/// (the indicator that shows it) to the screen's right edge, over the full
/// panel height, so the bottom-right corner works without aiming at the
/// indicator itself. `volume` must be the last module of `bar`.
pub fn volume_corner(hub: &Rc<Hub>, bar: &gtk::Widget, volume: &gtk::Widget) {
    let Some(audio) = hub.audio.clone() else {
        return;
    };

    // Scroll signals carry no position, so track the pointer separately.
    let pointer_x = Rc::new(Cell::new(None::<f64>));
    let motion = gtk::EventControllerMotion::new();
    let (entered, moved, left) = (pointer_x.clone(), pointer_x.clone(), pointer_x.clone());
    motion.connect_enter(move |_, x, _| entered.set(Some(x)));
    motion.connect_motion(move |_, x, _| moved.set(Some(x)));
    motion.connect_leave(move |_| left.set(None));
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

        // Not while a popup is open, the indicator's or any other on the
        // panel: scrolls inside it bubble up to the bar as well, and where
        // the pointer is then says nothing about this corner.
        volume.is_visible()
            && !ui::any_popup_open(&bar)
            && volume
                .compute_bounds(&bar)
                .is_some_and(|b| x >= b.x() as f64)
    };

    bar.add_controller(volume_scroll(hub, &audio, accept));
}

/// Lets the wheel, turned anywhere over the panel with the `[mouse]`
/// modifier held, grow (up) or shrink (down) the focused window. River has
/// no wheel bindings a window manager could use over the windows
/// themselves, so the panel, which does get the wheel, stands in.
pub fn window_size_wheel(hub: &Rc<Hub>, bar: &gtk::Widget) {
    let modifier = match hub.cfg.mouse.modifier.to_ascii_lowercase().as_str() {
        "alt" | "mod1" => gdk::ModifierType::ALT_MASK,
        "ctrl" | "control" => gdk::ModifierType::CONTROL_MASK,
        "shift" => gdk::ModifierType::SHIFT_MASK,
        _ => gdk::ModifierType::SUPER_MASK,
    };

    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);

    // Before the modules see it: with the modifier held the wheel means
    // this everywhere on the panel, the volume corner included.
    scroll.set_propagation_phase(gtk::PropagationPhase::Capture);

    let pending = Cell::new(0.0f64);
    let hub = hub.clone();

    scroll.connect_scroll(move |scroll, _, dy| {
        if !scroll.current_event_state().contains(modifier) {
            return glib::Propagation::Proceed;
        }

        let turned = notches(&pending, dy);
        let action = if turned < 0 { "grow" } else { "shrink" };

        for _ in 0..turned.abs() {
            hub.wm.action(action, None);
        }

        glib::Propagation::Stop
    });

    bar.add_controller(scroll);
}

// ----- shared applet pieces -----------------------------------------------

/// A line of text in an applet; `class` is `applet-note` or `applet-error`.
fn info_label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_max_width_chars(34);
    label.add_css_class(class);
    label
}

/// One line in an applet list: icon, name, status text, optional extras.
/// `action` names what a click does ("Connect"); it shows in place of the
/// status while the pointer is over the row. Empty for none.
pub(crate) fn applet_row(
    icon: &str,
    name: &str,
    status: &str,
    action: &str,
    strong: bool,
) -> (gtk::Button, gtk::Box) {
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
    let button = gtk::Button::new();
    button.add_css_class("flat");
    button.add_css_class("applet-row");

    // The status and the action share one cell, so the row is as wide as the
    // longer of the two and nothing moves when the stylesheet swaps them.
    let end = gtk::Grid::new();
    end.set_valign(gtk::Align::Center);

    for (text, class) in [(status, "row-status"), (action, "row-action")] {
        if !text.is_empty() {
            let l = gtk::Label::new(Some(text));
            l.set_halign(gtk::Align::End);
            l.set_valign(gtk::Align::Center);
            l.add_css_class(class);
            end.attach(&l, 0, 0, 1, 1);
        }
    }

    if !status.is_empty() || !action.is_empty() {
        row.append(&end);
    }

    ui::set_class(&button, "has-action", !action.is_empty());
    button.set_child(Some(&row));
    button.set_hexpand(true);
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    line.append(&button);
    (button, line)
}

/// A panel indicator with an icon, and an applet popup with a title and an
/// on/off switch hanging on it. Returns the indicator, the popup, the switch
/// and the box for the popup's content. The icon is the caller's to set
/// (`show_status`), and so is opening the popup on a click.
fn switch_applet(class: &str, title: &str) -> (Indicator, gtk::Popover, gtk::Switch, gtk::Box) {
    let ind = Indicator::new(true);
    ind.button.add_css_class(class);
    ind.label.set_visible(false);
    let (popover, head, body) = ui::applet_popover(&ind.button, title);
    let switch = gtk::Switch::new();
    switch.set_valign(gtk::Align::Center);
    head.append(&switch);
    (ind, popover, switch, body)
}

/// How an indicator shows the state of what is behind it.
struct Look {
    /// Icon names, the preferred one first (`ui::pick_icon`).
    icons: Vec<&'static str>,
    tooltip: String,
}

/// Keep the icon and tooltip of `ind` at what `look` returns, which is asked
/// again whenever `changed` is emitted.
fn show_status(ind: &Indicator, changed: &crate::util::Signal, look: impl Fn() -> Look + 'static) {
    let icon = ind.icon.clone();

    let update = move |button: &gtk::Button| {
        let look = look();
        icon.set_icon_name(Some(ui::pick_icon(&look.icons)));
        button.set_tooltip_text(Some(&look.tooltip));
    };

    update(&ind.button);

    // For as long as the button is there: the signal belongs to a service
    // that outlives the panel of a monitor that is unplugged.
    changed.connect_object(&ind.button, update);
}

/// Show the state a service reports on an applet's switch, without that
/// counting as the user flipping it (`updating` tells the two apart).
fn show_switch(switch: &gtk::Switch, updating: &Cell<bool>, active: bool) {
    updating.set(true);
    switch.set_active(active);
    updating.set(false);
}

/// The button at the end of a row that deletes what the row stands for.
fn forget_button(tooltip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(ui::pick_icon(&[
        "user-trash-symbolic",
        "edit-delete-symbolic",
        "edit-delete",
    ]));

    b.add_css_class("flat");
    b.add_css_class("row-extra");
    b.add_css_class("danger");
    b.set_tooltip_text(Some(tooltip));
    b
}

/// Wrap a list that may get longer than the screen is high.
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

/// Icons of the network indicator: before anything is known, and per state.
/// Themes do not have all of them, so each state falls back on a plainer one.
const NET_PLAIN: &[&str] = &[
    "network-wireless-symbolic",
    "network-wireless-signal-excellent-symbolic",
    "network-wireless",
];

const NET_WIFI: &[&str] = &[
    "network-wireless-connected-symbolic",
    "network-wireless-signal-excellent-symbolic",
];

const NET_WIRED: &[&str] = &["network-wired-symbolic", "network-wired"];
const NET_OTHER: &[&str] = &["network-transmit-receive-symbolic"];
const NET_VPN: &[&str] = &["network-vpn-symbolic", "network-vpn"];

const NET_CONNECTING: &[&str] = &[
    "network-wireless-acquiring-symbolic",
    "network-wired-acquiring-symbolic",
];

const NET_OFFLINE: &[&str] = &[
    "network-wireless-offline-symbolic",
    "network-offline-symbolic",
    "network-wired-disconnected-symbolic",
];

const NET_WIFI_OFF: &[&str] = &[
    "network-wireless-disabled-symbolic",
    "network-wireless-hardware-disabled-symbolic",
];

/// How the network indicator shows `status`.
fn network_look(status: &NetStatus) -> Look {
    let name = status.name.as_deref().unwrap_or_default();
    let mut icons: Vec<&'static str> = Vec::new();

    let mut tooltip = match status.link {
        _ if !status.available => "Network".to_string(),
        Link::Wifi if name.is_empty() => "Wi-Fi".to_string(),
        Link::Wifi => format!("Wi-Fi: {name}"),
        // Its name is of no use ("Wired connection 1").
        Link::Wired => "Ethernet".to_string(),
        Link::Other if name.is_empty() => "Connected".to_string(),
        Link::Other => format!("Connected: {name}"),
        Link::Connecting if name.is_empty() => "Connecting…".to_string(),
        Link::Connecting => format!("Connecting to {name}…"),
        Link::None if status.wifi_enabled => "Not connected".to_string(),
        Link::None => "Not connected (Wi-Fi is off)".to_string(),
    };

    let connected = matches!(status.link, Link::Wifi | Link::Wired | Link::Other);

    if connected {
        match status.reach {
            Reach::Full => {}
            Reach::Portal => tooltip.push_str(" (sign-in needed)"),
            Reach::Limited => tooltip.push_str(" (no internet)"),
        }

        // The VPN is what is worth knowing at a glance; what it runs over
        // is in the tooltip.
        if let Some(vpn) = &status.vpn {
            tooltip.push_str(&format!("\nVPN: {vpn}"));
            icons.extend(NET_VPN);
        }

        if status.reach != Reach::Full {
            icons.push(match status.link {
                Link::Wired => "network-wired-no-route-symbolic",
                _ => "network-wireless-no-route-symbolic",
            });
        }
    }

    match status.link {
        _ if !status.available => {}
        Link::Wifi => icons.extend(NET_WIFI),
        Link::Wired => icons.extend(NET_WIRED),
        Link::Other => icons.extend(NET_OTHER.iter().chain(NET_WIRED)),
        Link::Connecting => icons.extend(NET_CONNECTING),
        Link::None if status.wifi_enabled => icons.extend(NET_OFFLINE),
        Link::None => icons.extend(NET_WIFI_OFF.iter().chain(NET_OFFLINE)),
    }

    icons.extend(NET_PLAIN);

    Look { icons, tooltip }
}

pub fn wifi(hub: &Rc<Hub>) -> gtk::Widget {
    let (ind, popover, switch, body) = switch_applet("wifi", "Wi-Fi");
    let button = ind.button.clone();
    let net = hub.net.clone();

    show_status(&ind, &hub.net.status_changed, move || {
        network_look(&net.status())
    });

    // The connection state is followed for as long as the panel runs; the
    // list of networks in the popup is not (see below).
    hub.net.watch_status();

    let applet = Rc::new(WifiApplet {
        hub: hub.clone(),
        popover: popover.clone(),
        switch: switch.clone(),
        body,
        updating_switch: Cell::new(false),
    });

    // What is inside of the applet's popup refers to it weakly, here and in
    // the rows: the applet holds the popup, and the two would keep each
    // other alive for good.
    let weak = Rc::downgrade(&applet);

    switch.connect_active_notify(move |s| {
        if let Some(a) = weak.upgrade().filter(|a| !a.updating_switch.get()) {
            a.hub.net.set_wifi_enabled(s.is_active());
        }
    });

    hub.net.changed.connect_weak(&applet, |a| {
        if a.popover.is_visible() {
            a.rebuild();
        }
    });

    // The networks are only looked at while the popup is open: the network
    // service only lists and scans between these two calls.
    let weak = Rc::downgrade(&applet);

    popover.connect_show(move |_| {
        if let Some(a) = weak.upgrade() {
            a.hub.net.begin_scan();
            a.rebuild();
        }
    });

    let net = hub.net.clone();
    popover.connect_closed(move |_| net.end_scan());

    // The click handler owns the applet, which so lives as long as the
    // indicator does.
    button.connect_clicked(move |_| applet.popover.popup());

    button.upcast()
}

impl WifiApplet {
    fn rebuild(self: &Rc<Self>) {
        let net = &self.hub.net;
        let state = net.state();
        let loaded = net.loaded();
        self.switch.set_sensitive(loaded && state.has_wifi);
        ui::clear(&self.body);

        if loaded {
            show_switch(&self.switch, &self.updating_switch, state.wifi_enabled);

            if let Some(message) = net.message.borrow().as_ref() {
                self.body.append(&info_label(message, "applet-error"));
            }
        }

        // What there is to say instead of listing networks, if anything.
        // Just opened, the state is still being read from NetworkManager.
        let note = if !loaded {
            Some("Looking for networks…")
        } else if !state.available {
            Some("NetworkManager is not running.")
        } else if !state.has_wifi {
            Some("No Wi-Fi adapter found.")
        } else if !state.wifi_enabled {
            Some("Wi-Fi is turned off.")
        } else if state.aps.is_empty() {
            Some("Looking for networks…")
        } else {
            None
        };

        if let Some(note) = note {
            self.body.append(&info_label(note, "applet-note"));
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

            let action = if ap.active { "Disconnect" } else { "Connect" };

            let (button, line) = applet_row(
                signal_icon(ap.strength),
                &ap.ssid,
                status,
                action,
                ap.active,
            );

            let (weak, a) = (Rc::downgrade(self), ap.clone());

            button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.activate(&a);
                }
            });

            if ap.known.is_some() {
                let forget = forget_button("Forget this network and its password");
                let (net, a) = (self.hub.net.clone(), ap.clone());
                forget.connect_clicked(move |_| net.forget(&a));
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

        ui::init_layer(&dialog, "glue-dialog", Layer::Overlay, monitor.as_ref());

        for edge in [Edge::Bottom, Edge::Right] {
            dialog.set_anchor(edge, true);
            dialog.set_margin(edge, 12);
        }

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

/// Icons of the Bluetooth indicator, per state.
const BT_PLAIN: &[&str] = &[
    "bluetooth-symbolic",
    "network-bluetooth-symbolic",
    "bluetooth-active-symbolic",
    "bluetooth",
];

const BT_CONNECTED: &[&str] = &[
    "bluetooth-connected-symbolic",
    "network-bluetooth-activated-symbolic",
    "bluetooth-active-symbolic",
];

const BT_OFF: &[&str] = &[
    "bluetooth-disabled-symbolic",
    "network-bluetooth-inactive-symbolic",
];

/// How the Bluetooth indicator shows `status`.
fn bluetooth_look(status: &BtStatus) -> Look {
    let connected = status.powered && !status.connected.is_empty();
    let mut icons: Vec<&'static str> = Vec::new();

    let tooltip = if !status.available {
        "Bluetooth".to_string()
    } else if !status.powered {
        icons.extend(BT_OFF);
        "Bluetooth is off".to_string()
    } else if connected {
        icons.extend(BT_CONNECTED);
        format!("Bluetooth: {}", status.connected.join(", "))
    } else {
        "Bluetooth: nothing connected".to_string()
    };

    icons.extend(BT_PLAIN);

    Look { icons, tooltip }
}

pub fn bluetooth(hub: &Rc<Hub>) -> gtk::Widget {
    let (ind, popover, switch, body) = switch_applet("bluetooth", "Bluetooth");
    let button = ind.button.clone();
    let bt = hub.bt.clone();

    show_status(&ind, &hub.bt.status_changed, move || {
        bluetooth_look(&bt.status())
    });

    // Whether it is on and what is connected is followed for as long as the
    // panel runs; the list of devices in the popup is not (see below).
    hub.bt.watch_status();

    let updating_switch = Rc::new(Cell::new(false));
    let (bt, u) = (hub.bt.clone(), updating_switch.clone());

    switch.connect_active_notify(move |s| {
        if !u.get() {
            bt.set_powered(s.is_active());
        }
    });

    // The popup's content is built once and updated in place. BlueZ reports
    // changes all the time while it discovers, and replacing a row that the
    // pointer is over would take its hover state (and with it the action
    // shown on the row) away until the pointer moves again.
    let message = info_label("", "applet-error");
    let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let scroller = scrolled(&list);
    let note = info_label("", "applet-note");
    body.append(&message);
    body.append(&scroller);
    body.append(&note);

    // The rows in the list, each with what it was built from.
    let rows: RefCell<Vec<(BtDevice, bool, gtk::Box)>> = RefCell::new(Vec::new());

    let rebuild: Rc<dyn Fn()> = {
        let bt = hub.bt.clone();
        let (switch, u) = (switch.clone(), updating_switch.clone());

        Rc::new(move || {
            let state = bt.state();
            let loaded = bt.loaded();
            switch.set_sensitive(loaded && state.available);

            if loaded {
                show_switch(&switch, &u, state.powered);
            }

            let error = bt.message.borrow().clone().filter(|_| loaded);
            message.set_text(error.as_deref().unwrap_or_default());
            message.set_visible(error.is_some());

            let devices: &[BtDevice] = if loaded && state.available && state.powered {
                &state.devices
            } else {
                &[]
            };

            // Rows whose device looks the same as before are kept (and moved
            // if the order changed); only the others are built or dropped.
            let mut old = rows.take();
            let mut new = Vec::with_capacity(devices.len());
            let mut previous: Option<gtk::Box> = None;

            for device in devices {
                let busy = bt.is_busy(&device.path);
                let kept = old.iter().position(|(d, b, _)| d == device && *b == busy);

                let line = match kept {
                    Some(i) => old.swap_remove(i).2,
                    None => {
                        let line = device_row(&bt, device, busy);
                        list.append(&line);
                        line
                    }
                };

                list.reorder_child_after(&line, previous.as_ref());
                previous = Some(line.clone());
                new.push((device.clone(), busy, line));
            }

            for (_, _, line) in old {
                list.remove(&line);
            }

            rows.replace(new);
            scroller.set_visible(!devices.is_empty());

            // Just opened, the state is still being read from BlueZ.
            let text = if !loaded {
                "Checking Bluetooth…"
            } else if !state.available {
                "No Bluetooth adapter found."
            } else if !state.powered {
                "Bluetooth is turned off."
            } else if state.discovering {
                "Searching for nearby devices…"
            } else if devices.is_empty() {
                "No devices."
            } else {
                ""
            };

            note.set_text(text);
            note.set_visible(!text.is_empty());
        })
    };

    let r = rebuild.clone();

    // For as long as the popup is there: the Bluetooth service outlives the
    // panel of a monitor that is unplugged.
    hub.bt.changed.connect_object(&popover, move |popover| {
        if popover.is_visible() {
            r();
        }
    });

    let (bt, r) = (hub.bt.clone(), rebuild);

    // The devices are only looked at while the popup is open: the Bluetooth
    // service only lists and discovers between these two calls.
    popover.connect_show(move |_| {
        bt.begin_discovery();
        r();
    });

    let bt = hub.bt.clone();
    popover.connect_closed(move |_| bt.end_discovery());
    button.connect_clicked(move |_| popover.popup());
    button.upcast()
}

/// One device in the Bluetooth applet's list; `busy` while it is being
/// connected or disconnected.
fn device_row(bt: &Rc<Bluetooth>, device: &BtDevice, busy: bool) -> gtk::Box {
    let status = match (busy, device.connected, device.paired) {
        (true, true, _) => "Disconnecting…",
        (true, false, _) => "Connecting…",
        (false, true, _) => "Connected",
        (false, false, true) => "Paired",
        (false, false, false) => "",
    };

    // Clicks do nothing while the device is busy.
    let action = if busy {
        ""
    } else if device.connected {
        "Disconnect"
    } else if device.paired {
        "Connect"
    } else {
        "Pair"
    };

    let (button, line) = applet_row(
        &device_icon(device),
        &device.name,
        status,
        action,
        device.connected,
    );

    let (b, d) = (bt.clone(), device.clone());
    button.connect_clicked(move |_| b.toggle(&d));

    if device.paired {
        let forget = forget_button("Forget this device");
        let (b, d) = (bt.clone(), device.clone());
        forget.connect_clicked(move |_| b.forget(&d));
        line.append(&forget);
    }

    line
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
