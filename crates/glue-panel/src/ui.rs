//! Building blocks for the panel's popups: menus with big, easy targets.

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4_layer_shell::{Layer, LayerShell};
use std::rc::Rc;
use std::time::Duration;

/// A popup that opens upwards from a panel widget.
pub fn popover(parent: &impl IsA<gtk::Widget>, class: &str) -> gtk::Popover {
    let popover = gtk::Popover::new();
    popover.set_parent(parent);
    popover.set_has_arrow(false);
    popover.set_position(gtk::PositionType::Top);
    popover.add_css_class(class);
    popover.connect_closed(pass_click);
    popover
}

/// A popup that stays on its panel widget for as long as that is there (a
/// [`Menu`], which is made for one use, takes itself off).
pub fn fixed_popover(parent: &impl IsA<gtk::Widget>, class: &str) -> gtk::Popover {
    let popover = popover(parent, class);
    let weak = popover.downgrade();

    // GTK leaves a popup to whoever hung it on a widget: one that is still
    // there when the widget goes (with the panel of an unplugged monitor)
    // is complained about and left pointing at a parent that is no more.
    parent.connect_destroy(move |_| {
        if let Some(popover) = weak.upgrade() {
            popover.unparent();
        }
    });

    popover
}

/// Whether a popup that hangs on `widget` is open.
pub fn popup_open(widget: &impl IsA<gtk::Widget>) -> bool {
    let mut child = widget.first_child();

    while let Some(c) = child {
        if c.is::<gtk::Popover>() && c.is_visible() {
            return true;
        }

        child = c.next_sibling();
    }

    false
}

/// Whether a popup is open on `widget` or on anything inside of it.
pub fn any_popup_open(widget: &gtk::Widget) -> bool {
    let mut child = widget.first_child();

    while let Some(c) = child {
        if (c.is::<gtk::Popover>() && c.is_visible()) || any_popup_open(&c) {
            return true;
        }

        child = c.next_sibling();
    }

    false
}

/// Close every popup that is open, on all of the panel's windows.
///
/// For when another surface takes the keyboard for itself (a screenshot
/// overlay, the launcher): an open popup holds a grab on the input and is
/// drawn above everything else, so it would stay in front of that surface
/// and keep the keyboard and the next click from it.
pub fn close_popups() {
    for window in gtk::Window::list_toplevels() {
        close_popups_in(&window);
    }
}

fn close_popups_in(widget: &gtk::Widget) {
    let mut child = widget.first_child();

    while let Some(c) = child {
        // Before the popup goes: closing it may take it out of the tree.
        child = c.next_sibling();
        close_popups_in(&c);

        if let Some(popover) = c.downcast_ref::<gtk::Popover>() {
            if popover.is_visible() {
                popover.popdown();
            }
        }
    }
}

/// Close `popover` and have the compositor know of it before anything that
/// is done next, for what goes on to give a window the focus.
///
/// An open popup holds a grab on the keyboard, and a window that is focused
/// while that grab is still there is never told so: it looks focused and
/// gets no keys until the focus has gone elsewhere and come back. Closing
/// the popup only queues that up to be sent when the main loop comes around
/// again, by which time a request to gluewm, which goes over a socket of
/// its own, may well be done with.
pub fn popdown_now(popover: &gtk::Popover) {
    popover.popdown();
    flush(popover);
}

/// Send what is queued for the compositor now, as opposed to when the main
/// loop comes around again.
fn flush(widget: &impl IsA<gtk::Widget>) {
    WidgetExt::display(widget).flush();
}

/// Action group and action a panel button keeps its right click under, for
/// `pass_click` to find.
const PASS_GROUP: &str = "pass";
const PASS_SECONDARY: &str = "secondary";

/// How often a passed right click is checked for its release, and how many
/// times before giving up on it.
const RELEASE_POLL: Duration = Duration::from_millis(15);
const RELEASE_POLLS: u32 = 400;

/// Run `f` when a right click that closed a popup landed on `button`. The
/// button's own gesture never sees such a click (see `pass_click`).
pub fn on_passed_secondary(button: &gtk::Button, f: impl Fn(&gtk::Button) + 'static) {
    // Weak: the action lives on the button.
    let weak = button.downgrade();
    let action = gio::SimpleAction::new(PASS_SECONDARY, None);

    action.connect_activate(move |_, _| {
        if let Some(button) = weak.upgrade() {
            f(&button);
        }
    });

    let group = gio::SimpleActionGroup::new();
    group.add_action(&action);
    button.insert_action_group(PASS_GROUP, Some(&group));
}

/// Hand the click that closed `popover` on to the panel button it landed on,
/// so that clicking another indicator while a popup is open opens that one
/// instead of only closing this one. A right click is handed on as well, to
/// the buttons that take one (`on_passed_secondary`).
///
/// A press outside of a popup closes it and goes no further: GDK swallows it
/// before any widget sees it. This runs while that press is being handled,
/// so the pointer still reports the button as held, which is what tells such
/// a close apart from every other one.
fn pass_click(popover: &gtk::Popover) {
    let Some(owner) = popover.parent() else {
        return;
    };

    let Some(native) = owner.native() else {
        return;
    };

    let Some(surface) = native.surface() else {
        return;
    };

    let pointer = WidgetExt::display(&owner)
        .default_seat()
        .and_then(|seat| seat.pointer());

    let Some(pointer) = pointer else {
        return;
    };

    // `None` when the pointer is not over the panel itself.
    let Some((x, y, held)) = surface.device_position(&pointer) else {
        return;
    };

    let left = held.contains(gdk::ModifierType::BUTTON1_MASK);
    let right = held.contains(gdk::ModifierType::BUTTON3_MASK);

    if !left && !right {
        return;
    }

    let (dx, dy) = native.surface_transform();

    let target = native
        .pick(x - dx, y - dy, gtk::PickFlags::DEFAULT)
        .and_then(|w| w.ancestor(gtk::Button::static_type()))
        .and_downcast::<gtk::Button>();

    // A click on the popup's own button is the way to close it.
    let Some(button) = target.filter(|b| b.upcast_ref::<gtk::Widget>() != &owner) else {
        return;
    };

    if left {
        // Once GTK is done with the popdown, and the compositor knows of it:
        // the click may be one that focuses a window (see `popdown_now`).
        glib::idle_add_local_once(move || {
            flush(&button);
            button.emit_clicked();
        });
    } else {
        pass_secondary(button, surface, pointer);
    }
}

/// Run the right click of `button` once the right button is let go, which
/// is when its own gesture acts too: a menu opened while the button is still
/// held gets the pointer grab mid-press.
fn pass_secondary(button: gtk::Button, surface: gdk::Surface, pointer: gdk::Device) {
    let mut polls = 0;

    // The release is swallowed along with the press, so no gesture reports
    // it; watch the pointer's button state instead.
    glib::timeout_add_local(RELEASE_POLL, move || {
        polls += 1;

        // The pointer left the panel with the button still down.
        let Some((.., held)) = surface.device_position(&pointer) else {
            return glib::ControlFlow::Break;
        };

        if held.contains(gdk::ModifierType::BUTTON3_MASK) {
            return if polls < RELEASE_POLLS {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            };
        }

        // Fails on buttons that take no right click, which is fine.
        let _ = button.activate_action(&format!("{PASS_GROUP}.{PASS_SECONDARY}"), None);

        glib::ControlFlow::Break
    });
}

/// Turn a window into an undecorated layer surface. `name` is both its CSS
/// class and its layer shell namespace.
pub fn init_layer(
    window: &(impl IsA<gtk::Window> + IsA<gtk::Widget>),
    name: &str,
    layer: Layer,
    monitor: Option<&gdk::Monitor>,
) {
    window.add_css_class(name);
    window.set_decorated(false);
    window.init_layer_shell();
    window.set_namespace(Some(name));
    window.set_layer(layer);
    window.set_monitor(monitor);
}

/// A popup menu attached to a panel widget. It destroys itself on close.
pub struct Menu {
    pub popover: gtk::Popover,
    pub list: gtk::Box,
}

/// A menu that is not kept alive by this: what the entries of a menu hold
/// of it, since they are inside of it and the two would keep each other
/// alive for good.
pub struct WeakMenu {
    popover: glib::WeakRef<gtk::Popover>,
    list: glib::WeakRef<gtk::Box>,
}

impl WeakMenu {
    /// The menu, while it is still there.
    pub fn upgrade(&self) -> Option<Rc<Menu>> {
        let (popover, list) = (self.popover.upgrade()?, self.list.upgrade()?);
        Some(Rc::new(Menu { popover, list }))
    }
}

impl Menu {
    pub fn downgrade(&self) -> WeakMenu {
        WeakMenu {
            popover: self.popover.downgrade(),
            list: self.list.downgrade(),
        }
    }

    pub fn new(parent: &impl IsA<gtk::Widget>) -> Rc<Menu> {
        let popover = popover(parent, "glue-menu");
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        popover.set_child(Some(&list));

        popover.connect_closed(|p| {
            // Unparent once GTK is done with the popdown.
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });

        Rc::new(Menu { popover, list })
    }

    pub fn popup(&self) {
        self.popover.popup();
    }

    pub fn header(&self, text: &str) -> gtk::Label {
        let label = gtk::Label::new(Some(text));
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_max_width_chars(36);
        label.add_css_class("menu-header");
        self.list.append(&label);
        label
    }

    pub fn separator(&self) {
        // Never start a menu with, or double up, separators.
        match self.list.last_child() {
            None => return,
            Some(last) if last.is::<gtk::Separator>() => return,
            _ => {}
        }

        self.list
            .append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    }

    /// A plain entry. The menu closes when it is chosen.
    pub fn item(&self, label: &str, icon: Option<&str>, f: impl Fn() + 'static) -> gtk::Button {
        self.add(menu_button(label, icon, None), f)
    }

    /// An entry with a check mark showing whether it is on.
    pub fn check(&self, label: &str, active: bool, f: impl Fn() + 'static) -> gtk::Button {
        self.add(menu_button(label, None, Some(active)), f)
    }

    /// Append an entry that leaves the menu open when chosen, for those that
    /// change what the menu shows. `f` runs once GTK is done with the click,
    /// so it may take the entry itself out of the menu.
    pub fn stay(&self, button: gtk::Button, f: impl Fn() + 'static) -> gtk::Button {
        let f = Rc::new(f);

        button.connect_clicked(move |_| {
            let f = f.clone();
            glib::idle_add_local_once(move || f());
        });

        self.list.append(&button);
        button
    }

    /// Append an entry that closes the menu and runs `f` when chosen.
    fn add(&self, button: gtk::Button, f: impl Fn() + 'static) -> gtk::Button {
        // Weak: the entry is inside the popup, and holding on to it would
        // keep both alive after the menu closed.
        let popover = self.popover.downgrade();

        button.connect_clicked(move |_| {
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }

            f();
        });

        self.list.append(&button);
        button
    }
}

/// The row widget used for menu entries.
pub fn menu_button(label: &str, icon: Option<&str>, check: Option<bool>) -> gtk::Button {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);

    if let Some(active) = check {
        let mark = gtk::Image::from_icon_name(pick_icon(&[
            "object-select-symbolic",
            "checkmark-symbolic",
            "emblem-ok-symbolic",
            "dialog-ok",
        ]));

        mark.set_pixel_size(18);
        mark.set_opacity(if active { 1.0 } else { 0.0 });
        row.append(&mark);
    } else if let Some(icon) = icon {
        let image = crate::apps::icon_image(icon, 20);
        row.append(&image);
    }

    let text = gtk::Label::new(Some(label));
    text.set_xalign(0.0);
    text.set_hexpand(true);
    text.set_ellipsize(gtk::pango::EllipsizeMode::End);
    text.set_max_width_chars(40);
    row.append(&text);
    let button = gtk::Button::new();
    button.set_child(Some(&row));
    button.add_css_class("flat");
    button.add_css_class("menu-item");
    button
}

/// A text + icon indicator button for the right side of the panel.
pub struct Indicator {
    pub button: gtk::Button,
    pub icon: gtk::Image,
    pub label: gtk::Label,
}

impl Indicator {
    pub fn new(with_icon: bool) -> Indicator {
        // The button fills the panel height; the highlight is drawn on this
        // inner body (see the stylesheet).
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("indicator-body");

        let icon = gtk::Image::new();
        icon.set_pixel_size(22);
        icon.set_visible(with_icon);
        row.append(&icon);
        let label = gtk::Label::new(None);
        row.append(&label);
        let button = gtk::Button::new();
        button.set_child(Some(&row));
        button.add_css_class("flat");
        button.add_css_class("indicator");

        Indicator {
            button,
            icon,
            label,
        }
    }
}

/// A popup panel for an applet (wifi, bluetooth) with a title row.
pub fn applet_popover(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
) -> (gtk::Popover, gtk::Box, gtk::Box) {
    let popover = fixed_popover(parent, "glue-applet");
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let label = gtk::Label::new(Some(title));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.add_css_class("applet-title");
    head.append(&label);
    outer.append(&head);
    let body = gtk::Box::new(gtk::Orientation::Vertical, 6);

    // Wide enough for long network and device names at the panel's font size.
    outer.set_size_request(440, -1);
    outer.append(&body);
    popover.set_child(Some(&outer));
    (popover, head, body)
}

/// The first of `candidates` that the icon theme has. Icon themes disagree
/// on names (Adwaita, Breeze, Papirus...), so callers list alternatives.
pub fn pick_icon(candidates: &[&'static str]) -> &'static str {
    let Some(display) = gdk::Display::default() else {
        return candidates[0];
    };

    let theme = gtk::IconTheme::for_display(&display);

    candidates
        .iter()
        .copied()
        .find(|c| theme.has_icon(c))
        .unwrap_or(candidates[0])
}

/// Add or remove a CSS class.
pub fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

/// Remove every child of a box.
pub fn clear(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}
