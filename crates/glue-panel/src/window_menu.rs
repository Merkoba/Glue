//! The menu of a window: the entries about the window itself, which the
//! taskbar puts into the menus of its items, the page that sets window rules
//! for the window's application, and the menu shown where a title bar asked
//! for it.

use crate::ui::{self, Menu, WeakMenu};
use crate::Hub;
use glue_common::ipc::WindowState;
use glue_common::rules::{Rule, RuleMode};
use glue_common::SnapZone;
use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::rc::Rc;

/// Puts back what a menu showed before one of its pages took its place.
pub type Home = Rc<dyn Fn(&Rc<Menu>)>;

/// Show the menu of a window whenever gluewm asks for it.
pub fn start(app: &gtk::Application, hub: &Rc<Hub>) {
    let (app, weak) = (app.clone(), Rc::downgrade(hub));

    hub.wm.window_menu.connect(move || {
        let Some(hub) = weak.upgrade() else { return };

        if let Some((window, x, y)) = hub.wm.take_menu_request() {
            show_at(&app, &hub, window, x, y);
        }
    });
}

fn window_state(hub: &Hub, id: u64) -> Option<WindowState> {
    hub.wm.state().windows.iter().find(|w| w.id == id).cloned()
}

/// Append the entries about a window to a menu. `home` shows the menu as it
/// is now again, for coming back from the rules page.
pub fn window_section(hub: &Rc<Hub>, menu: &Rc<Menu>, w: &WindowState, home: &Home) {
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
        let label = gtk::Label::new(Some("Workspace"));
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
            let popover = menu.popover.downgrade();

            b.connect_clicked(move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }

                wm.action(&format!("move-to-workspace {}", n + 1), Some(id));
            });

            row.append(&b);
        }

        menu.list.append(&row);
    }

    let (again, weak, back) = (hub.clone(), menu.downgrade(), home.clone());

    // The check mark that is never shown lines the entry up with the ones
    // above it.
    menu.stay(ui::menu_button("Snap…", None, Some(false)), move || {
        if let Some(menu) = weak.upgrade() {
            snap_page(&again, &menu, id, &back);
        }
    });

    // Rules go by the application, which a window without an app id does
    // not say.
    if !w.app_id.is_empty() {
        let (hub, weak, home) = (hub.clone(), menu.downgrade(), home.clone());

        menu.stay(
            ui::menu_button("Window rules…", None, Some(false)),
            move || {
                if let Some(menu) = weak.upgrade() {
                    rules_page(&hub, &menu, id, &home);
                }
            },
        );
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

/// A place of the snap page: a zone, or `None` for the middle of the screen.
type Place = Option<SnapZone>;

/// The places of the snap page, row by row. They sit where the numpad keys
/// of the default bindings do (7 8 9, 4 5 6, 1 2 3), with centering in the
/// middle.
const SNAP_PLACES: [[Place; 3]; 3] = [
    [
        Some(SnapZone::TopLeft),
        Some(SnapZone::Top),
        Some(SnapZone::TopRight),
    ],
    [Some(SnapZone::Left), None, Some(SnapZone::Right)],
    [
        Some(SnapZone::BottomLeft),
        Some(SnapZone::Bottom),
        Some(SnapZone::BottomRight),
    ],
];

/// The part of the screen a place takes, as fractions of it: x, y, width,
/// height.
fn place_rect(place: Place) -> (f64, f64, f64, f64) {
    match place {
        Some(SnapZone::TopLeft) => (0.0, 0.0, 0.5, 0.5),
        Some(SnapZone::Top) => (0.0, 0.0, 1.0, 0.5),
        Some(SnapZone::TopRight) => (0.5, 0.0, 0.5, 0.5),
        Some(SnapZone::Left) => (0.0, 0.0, 0.5, 1.0),
        Some(SnapZone::Right) => (0.5, 0.0, 0.5, 1.0),
        Some(SnapZone::BottomLeft) => (0.0, 0.5, 0.5, 0.5),
        Some(SnapZone::Bottom) => (0.0, 0.5, 1.0, 0.5),
        Some(SnapZone::BottomRight) => (0.5, 0.5, 0.5, 0.5),
        None => (0.25, 0.25, 0.5, 0.5),
    }
}

/// What the pointer resting on a place says.
fn place_label(place: Place) -> &'static str {
    match place {
        Some(SnapZone::TopLeft) => "Top left",
        Some(SnapZone::Top) => "Top",
        Some(SnapZone::TopRight) => "Top right",
        Some(SnapZone::Left) => "Left",
        Some(SnapZone::Right) => "Right",
        Some(SnapZone::BottomLeft) => "Bottom left",
        Some(SnapZone::Bottom) => "Bottom",
        Some(SnapZone::BottomRight) => "Bottom right",
        None => "Center",
    }
}

/// A small picture of the screen with the part a place takes filled in, in
/// the text color of where it is shown.
fn place_picture(place: Place) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(48);
    area.set_content_height(30);
    area.set_halign(gtk::Align::Center);
    area.set_valign(gtk::Align::Center);

    area.set_draw_func(move |area, cr, width, height| {
        let color = area.color();
        let (r, g, b) = (color.red(), color.green(), color.blue());
        let (w, h) = (f64::from(width), f64::from(height));

        // A drawing that fails leaves the picture empty, no more: there is
        // nothing to do about it here.
        cr.set_source_rgba(r.into(), g.into(), b.into(), 0.16);
        cr.rectangle(0.0, 0.0, w, h);
        let _ = cr.fill();

        // The window, a little inside of its part so that the screen shows
        // around it.
        let (x, y, pw, ph) = place_rect(place);
        let gap = 2.0;
        cr.set_source_rgba(r.into(), g.into(), b.into(), 0.85);

        cr.rectangle(
            x * w + gap,
            y * h + gap,
            pw * w - 2.0 * gap,
            ph * h - 2.0 * gap,
        );

        let _ = cr.fill();
    });

    area
}

/// Show the places a window can be put at in a menu, in the place of what it
/// shows now: what the numpad bindings do, for the mouse. Each is a picture
/// of the screen to click on; the zone the window is snapped to is marked.
/// Choosing one closes the menu.
fn snap_page(hub: &Rc<Hub>, menu: &Rc<Menu>, id: u64, home: &Home) {
    ui::clear(&menu.list);

    // The window went away while the menu was up.
    let Some(w) = window_state(hub, id) else {
        menu.popover.popdown();
        return;
    };

    menu.header("Snap");
    let (weak, back) = (menu.downgrade(), home.clone());

    menu.stay(
        ui::menu_button("Back", Some("go-previous-symbolic"), None),
        move || {
            if let Some(menu) = weak.upgrade() {
                back(&menu);
            }
        },
    );

    menu.separator();
    let grid = gtk::Grid::new();
    grid.add_css_class("snap-grid");
    grid.set_halign(gtk::Align::Center);
    grid.set_row_spacing(4);
    grid.set_column_spacing(4);

    for (row, places) in (0..).zip(SNAP_PLACES) {
        for (column, place) in (0..).zip(places) {
            let b = gtk::Button::new();
            b.set_child(Some(&place_picture(place)));
            b.set_tooltip_text(Some(place_label(place)));
            b.add_css_class("flat");
            b.add_css_class("snap-button");

            // A maximized window is at no zone, whatever it was snapped to
            // before.
            if place.is_some() && !w.maximized && w.snap == place {
                b.add_css_class("current");
            }

            let action = match place {
                Some(zone) => format!("snap {}", zone.name()),
                None => "center".to_string(),
            };

            let wm = hub.wm.clone();
            let popover = menu.popover.downgrade();

            b.connect_clicked(move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }

                wm.action(&action, Some(id));
            });

            grid.attach(&b, column, row, 1, 1);
        }
    }

    menu.list.append(&grid);
}

/// What the entries of a rules page share.
struct Page {
    hub: Rc<Hub>,
    menu: WeakMenu,
    /// The window the page was opened from.
    window: u64,
    home: Home,
    /// The rule for all windows of the application, as it is now.
    rule: Rule,
}

impl Page {
    /// Save `rule` in the place of the page's, and show the page again.
    fn save(&self, rule: Rule) {
        self.hub.wm.set_rule(rule);

        if let Some(menu) = self.menu.upgrade() {
            rules_page(&self.hub, &menu, self.window, &self.home);
        }
    }

    /// Append an entry with a check mark; choosing it saves the rule with
    /// `change` made to it.
    fn toggle(
        self: &Rc<Self>,
        menu: &Menu,
        label: &str,
        active: bool,
        change: impl Fn(&mut Rule) + 'static,
    ) {
        let page = self.clone();

        menu.stay(ui::menu_button(label, None, Some(active)), move || {
            let mut rule = page.rule.clone();
            change(&mut rule);
            page.save(rule);
        });
    }
}

/// How the entry for a mode reads.
fn mode_label(mode: RuleMode) -> String {
    match mode {
        RuleMode::Floating => "Open floating".to_string(),
        RuleMode::Maximized => "Open maximized".to_string(),
        RuleMode::Snapped(zone) => format!("Open snapped {}", zone.name().replace('-', " ")),
    }
}

/// Show the window rules of a window's application in a menu, in the place
/// of what it shows now: an entry per property that the menu can set.
///
/// A property the rule sets is checked and reads as the rule has it;
/// choosing it takes it out of the rule. One it does not set reads as the
/// window is right now, and choosing it puts that into the rule: the window
/// is arranged first, then what should stick is picked here.
fn rules_page(hub: &Rc<Hub>, menu: &Rc<Menu>, id: u64, home: &Home) {
    ui::clear(&menu.list);

    // The window went away while the menu was up.
    let Some(w) = window_state(hub, id) else {
        menu.popover.popdown();
        return;
    };

    let name = hub
        .apps
        .for_window(&w.app_id)
        .map_or_else(|| w.app_id.clone(), |app| app.name.clone());

    menu.header(&format!("New windows of {name}"));
    let (weak, back) = (menu.downgrade(), home.clone());

    menu.stay(
        ui::menu_button("Back", Some("go-previous-symbolic"), None),
        move || {
            if let Some(menu) = weak.upgrade() {
                back(&menu);
            }
        },
    );

    menu.separator();

    let Some(rule) = hub.wm.rule_for_app(&w.app_id) else {
        let note = menu.item("The window rules cannot be read", None, || {});
        note.set_sensitive(false);
        return;
    };

    let page = Rc::new(Page {
        hub: hub.clone(),
        menu: menu.downgrade(),
        window: id,
        home: home.clone(),
        rule: rule.clone(),
    });

    // A window on all workspaces has none of its own to open on.
    if rule.workspace.is_some() || (hub.wm.state().workspaces > 1 && !w.sticky) {
        let here = w.workspace + 1;
        let set = rule.workspace.is_none().then_some(here);

        page.toggle(
            menu,
            &format!("Open on workspace {}", rule.workspace.unwrap_or(here)),
            rule.workspace.is_some(),
            move |r| r.workspace = set,
        );
    }

    let now = match (w.maximized, w.snap) {
        (true, _) => RuleMode::Maximized,
        (false, Some(zone)) => RuleMode::Snapped(zone),
        (false, None) => RuleMode::Floating,
    };

    let set = rule.mode.is_none().then_some(now);

    page.toggle(
        menu,
        &mode_label(rule.mode.unwrap_or(now)),
        rule.mode.is_some(),
        move |r| r.mode = set,
    );

    let on = rule.remember_geometry == Some(true);

    page.toggle(menu, "Remember size and position", on, move |r| {
        r.remember_geometry = (!on).then_some(true)
    });

    // The next two the window can be given right away, and is: turning
    // one on here shows.
    let on = rule.above == Some(true);
    let (wm, give) = (hub.wm.clone(), !on && !w.above);

    page.toggle(menu, "Keep above others", on, move |r| {
        r.above = (!on).then_some(true);

        if give {
            wm.action("toggle-above", Some(id));
        }
    });

    let on = rule.sticky == Some(true);
    let (wm, give) = (hub.wm.clone(), !on && !w.sticky);

    page.toggle(menu, "Show on all workspaces", on, move |r| {
        r.sticky = (!on).then_some(true);

        if give {
            wm.action("toggle-sticky", Some(id));
        }
    });

    // gluewm takes the title bar of the open windows away as well.
    let on = rule.titlebar == Some(false);

    page.toggle(menu, "No title bar", on, move |r| {
        r.titlebar = (!on).then_some(false)
    });

    if !rule.is_empty() {
        menu.separator();
        let app_id = w.app_id.clone();

        menu.stay(
            ui::menu_button("Forget these rules", None, Some(false)),
            move || page.save(Rule::for_app(&app_id)),
        );
    }
}

/// Fill the menu shown at a title bar: the window's title over the entries
/// about the window.
fn fill_own(hub: &Rc<Hub>, menu: &Rc<Menu>, id: u64) {
    ui::clear(&menu.list);

    let Some(w) = window_state(hub, id) else {
        menu.popover.popdown();
        return;
    };

    let again = hub.clone();
    let home: Home = Rc::new(move |menu| fill_own(&again, menu, id));

    if !w.title.is_empty() {
        menu.header(&w.title);
    }

    window_section(hub, menu, &w, &home);
}

/// Show the menu of a window at a place on screen, given in the coordinates
/// gluewm positions its outputs in.
///
/// A menu needs a surface of the panel to hang on, and there is none where
/// a title bar is: a transparent layer surface over the whole monitor is put
/// up for as long as the menu is open. A click on it, anywhere beside the
/// menu, closes the menu.
fn show_at(app: &gtk::Application, hub: &Rc<Hub>, id: u64, x: i32, y: i32) {
    // The window went away on the way here: no surface is put up for a menu
    // with nothing in it.
    if window_state(hub, id).is_none() {
        return;
    }

    let state = hub.wm.state();
    let inside = |o: &&glue_common::ipc::OutputState| {
        x >= o.x && x < o.x + o.width && y >= o.y && y < o.y + o.height
    };

    let Some(output) = state.outputs.iter().find(inside).or(state.outputs.first()) else {
        return;
    };

    // One menu at a time, the taskbar's included.
    ui::close_popups();

    let monitor = crate::wmclient::monitor_of(output);
    let overlay = gtk::Window::new();
    overlay.set_application(Some(app));
    ui::init_layer(
        &overlay,
        "glue-window-menu",
        Layer::Overlay,
        monitor.as_ref(),
    );

    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        overlay.set_anchor(edge, true);
    }

    // Over the panel too, so that places on it are places on the monitor.
    overlay.set_exclusive_zone(-1);
    overlay.set_keyboard_mode(KeyboardMode::None);

    let backdrop = gtk::Box::new(gtk::Orientation::Vertical, 0);
    overlay.set_child(Some(&backdrop));
    let menu = Menu::new(&backdrop);
    let place = gdk::Rectangle::new(x - output.x, y - output.y, 1, 1);
    menu.popover.set_pointing_to(Some(&place));

    // Downwards and to the right of the place, as far as the monitor goes.
    menu.popover.set_position(gtk::PositionType::Bottom);
    menu.popover.set_halign(gtk::Align::Start);

    // No grab on the input: the click that asked for the menu went to
    // gluewm, not to the panel, so the compositor would turn a grab down
    // and close the menu at once. The surface under it catches the clicks
    // beside the menu instead.
    menu.popover.set_autohide(false);

    // Any button, anywhere on the surface. On the window itself, as the
    // picker has it.
    let click = gtk::GestureClick::new();
    click.set_button(0);
    let popover = menu.popover.downgrade();

    click.connect_pressed(move |gesture, _, _, _| {
        // Presses inside the menu come by here too: it is a child of this
        // window, on a surface of its own.
        let own = gesture
            .widget()
            .and_then(|w| w.native())
            .and_then(|n| n.surface());

        let hit = gesture.current_event().and_then(|e| e.surface());

        if hit.is_some() && hit != own {
            return;
        }

        if let Some(popover) = popover.upgrade() {
            popover.popdown();
        }
    });

    overlay.add_controller(click);
    let weak = overlay.downgrade();

    menu.popover.connect_closed(move |_| {
        // Once GTK is done with the popdown.
        if let Some(overlay) = weak.upgrade() {
            glib::idle_add_local_once(move || overlay.destroy());
        }
    });

    fill_own(hub, &menu, id);

    // The menu can only come up on a surface that is there: once the layer
    // surface is mapped.
    let popover = menu.popover.downgrade();

    overlay.connect_map(move |_| {
        let popover = popover.clone();

        glib::idle_add_local_once(move || {
            if let Some(popover) = popover.upgrade() {
                popover.popup();
            }
        });
    });

    overlay.present();
}
