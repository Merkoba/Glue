//! The About window: a card over the dimmed monitor with glue's picture, what
//! is going on in the session (windows, workspace, uptime, memory; kept
//! current while it is up) and what it runs on (system, displays, toolkit).
//! It also has the buttons that reload the config and restart the panel and
//! the window manager. One at a time; Escape or a click beside the card
//! closes it.

use crate::wmclient::{connector_of, focused_monitor, WmClient};
use crate::{ui, util, Hub};
use glue_common::{config, process};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::Cell;
use std::rc::Rc;

/// The picture at the top of the card, compiled in.
static PICTURE: &[u8] = include_bytes!("../../../img/glue.jpeg");

/// Width of the card, on monitors that have the room.
const WIDTH: i32 = 780;

/// Kept free between the card and the sides of the monitor.
const SIDE_MARGIN: i32 = 24;

/// What the settings button runs.
const SETTINGS_COMMAND: &str = "glue-settings";

/// What the button that restarts the window manager runs; glue-session
/// starts it again, and the windows stay where they are.
const RESTART_WM: &str = "pkill -x gluewm";

/// The programs glue is made of, for the line at the bottom.
const PARTS: &str =
    "gluewm  ·  glue-panel  ·  glue-lock  ·  glue-settings  ·  glue-calendar  ·  gluectl";

/// Under the parts: how an AI assistant gets to know glue.
const AI_HINT: &str = "Working with an AI assistant? Have it run  gluectl ai  first";

thread_local! {
    /// The window that is up, if any.
    static OPEN: glib::WeakRef<gtk::Window> = glib::WeakRef::new();
}

/// The window and what changes on it while it is up.
struct About {
    window: gtk::Window,
    card: gtk::Box,
    wm: Rc<WmClient>,
    windows: gtk::Label,
    workspace: gtk::Label,
    uptime: gtk::Label,
    memory: gtk::Label,
    /// What does not change while the window is up, as name and value; for
    /// the copy button.
    facts: Vec<(&'static str, String)>,
    /// Updates the labels every second. It owns the `About`, so removing it
    /// is what lets go of everything.
    timer: Cell<Option<glib::SourceId>>,
}

/// Show the About window on the focused monitor, or bring the one that is
/// up to the front.
pub fn show(hub: &Rc<Hub>) {
    if let Some(window) = OPEN.with(|open| open.upgrade()) {
        window.present();
        return;
    }

    let window = gtk::Window::new();
    let app = gio::Application::default().and_downcast::<gtk::Application>();
    window.set_application(app.as_ref());
    let monitor = focused_monitor(&hub.wm);

    // The whole monitor, panel included: the backdrop dims what is behind,
    // and a click on it closes the window. A layer surface only gets the
    // keyboard by asking for all of it.
    ui::init_layer(&window, "glue-about", Layer::Overlay, monitor.as_ref());

    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(edge, true);
    }

    window.set_exclusive_zone(-1);
    window.set_keyboard_mode(KeyboardMode::Exclusive);
    let geometry = monitor.as_ref().map(|m| m.geometry());
    let screen_width = geometry.map_or(1920, |g| g.width());
    let screen_height = geometry.map_or(1080, |g| g.height());
    let width = WIDTH.min(screen_width - 2 * SIDE_MARGIN).max(320);

    // The whole picture where there is room for it, a strip from its middle
    // on a low monitor.
    let picture_height = (width * 9 / 16).min(screen_height * 2 / 5);

    let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    card.add_css_class("about-box");
    card.set_size_request(width, -1);

    // For the picture to follow the rounded corners.
    card.set_overflow(gtk::Overflow::Hidden);

    let close =
        gtk::Button::from_icon_name(ui::pick_icon(&["window-close-symbolic", "window-close"]));

    close.add_css_class("about-close");
    close.set_tooltip_text(Some("Close (Escape)"));
    card.append(&head(width, picture_height, &close));
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    line.add_css_class("about-line");
    card.append(&line);
    let body = gtk::Box::new(gtk::Orientation::Vertical, 18);
    body.add_css_class("about-body");
    card.append(&body);
    let windows = tile_value();
    let workspace = tile_value();
    let uptime = tile_value();
    let displays = tile_value();
    displays.set_text(&monitors().len().to_string());
    let tiles = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    tiles.set_homogeneous(true);
    tiles.append(&tile(&windows, "Windows"));
    tiles.append(&tile(&workspace, "Workspace"));
    tiles.append(&tile(&displays, "Displays"));
    tiles.append(&tile(&uptime, "Uptime"));
    body.append(&tiles);
    let memory = value_label("");
    let system = system_facts();
    let desktop = desktop_facts(hub);
    let columns = gtk::Box::new(gtk::Orientation::Horizontal, 28);
    columns.set_homogeneous(true);
    columns.append(&column("SYSTEM", &system, Some(("Memory", &memory))));
    columns.append(&column("DESKTOP", &desktop, None));
    body.append(&columns);
    let parts = gtk::Label::new(Some(PARTS));
    parts.add_css_class("about-parts");
    parts.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let ai_hint = gtk::Label::new(Some(AI_HINT));
    ai_hint.add_css_class("about-parts");
    ai_hint.set_ellipsize(gtk::pango::EllipsizeMode::End);
    ai_hint.set_tooltip_text(Some("Prints a guide to glue for an AI assistant"));
    let notes = gtk::Box::new(gtk::Orientation::Vertical, 4);
    notes.append(&parts);
    notes.append(&ai_hint);
    body.append(&notes);
    let settings = gtk::Button::with_label("Settings");
    let folder = gtk::Button::with_label("Config folder");
    let copy = gtk::Button::with_label("Copy details");
    let done = gtk::Button::with_label("Close");
    done.add_css_class("suggested-action");
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    buttons.set_halign(gtk::Align::End);
    buttons.append(&settings);
    buttons.append(&folder);
    buttons.append(&copy);
    buttons.append(&done);
    let reload = gtk::Button::with_label("Reload config");
    reload.set_tooltip_text(Some("Read config.toml and rules.toml again"));
    let restart_panel = gtk::Button::with_label("Restart panel");
    restart_panel.set_tooltip_text(Some("Start glue-panel again; this window closes with it"));
    let restart_wm = gtk::Button::with_label("Restart window manager");
    restart_wm.set_tooltip_text(Some("Start gluewm again; the windows stay open"));
    let session = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    session.set_homogeneous(true);
    session.append(&reload);
    session.append(&restart_panel);
    session.append(&restart_wm);
    body.append(&session);
    body.append(&buttons);

    // The glow, behind the card and as large as it: the card is laid over
    // it and gives the size.
    let glow = gtk::Box::new(gtk::Orientation::Vertical, 0);
    glow.add_css_class("about-glow");
    glow.set_can_target(false);

    let frame = gtk::Overlay::new();
    frame.set_halign(gtk::Align::Center);
    frame.set_valign(gtk::Align::Center);
    frame.set_child(Some(&glow));
    frame.add_overlay(&card);
    frame.set_measure_overlay(&card, true);
    window.set_child(Some(&frame));

    let about = Rc::new(About {
        window: window.clone(),
        card,
        wm: hub.wm.clone(),
        windows,
        workspace,
        uptime,
        memory,
        facts: system.into_iter().chain(desktop).collect(),
        timer: Cell::new(None),
    });

    for button in [&close, &done] {
        let weak = Rc::downgrade(&about);

        button.connect_clicked(move |_| {
            if let Some(about) = weak.upgrade() {
                about.close();
            }
        });
    }

    let weak = Rc::downgrade(&about);

    settings.connect_clicked(move |_| {
        if let Some(about) = weak.upgrade() {
            about.close();
            process::spawn_shell(SETTINGS_COMMAND);
        }
    });

    let weak = Rc::downgrade(&about);

    folder.connect_clicked(move |_| {
        if let Some(about) = weak.upgrade() {
            about.close();

            if let Some(dir) = config::config_path().parent() {
                util::open_folder(dir);
            }
        }
    });

    let weak = Rc::downgrade(&about);

    copy.connect_clicked(move |button| {
        if let Some(about) = weak.upgrade() {
            about.window.clipboard().set_text(&about.report());
            button.set_label("Copied");
        }
    });

    let weak = Rc::downgrade(&about);

    reload.connect_clicked(move |button| {
        if let Some(about) = weak.upgrade() {
            about.wm.action("reload", None);
            button.set_label("Reloaded");
        }
    });

    let weak = Rc::downgrade(&about);

    restart_panel.connect_clicked(move |_| {
        let Some(about) = weak.upgrade() else {
            return;
        };

        about.close();

        // This is the panel: leaving is the restart, as glue-session starts
        // it again. Unlike `pkill`, it leaves the panels of other sessions
        // alone.
        match gio::Application::default() {
            Some(app) => app.quit(),
            None => log::error!("no application to quit, the panel was not restarted"),
        }
    });

    let weak = Rc::downgrade(&about);
    let armed = Cell::new(false);

    restart_wm.connect_clicked(move |button| {
        let Some(about) = weak.upgrade() else {
            return;
        };

        // A restarted gluewm starts over on the first workspace, so a slip
        // of the pointer should not do it: the first click only asks.
        if !armed.replace(true) {
            button.set_label("Click again to restart");
            return;
        }

        about.close();
        process::spawn_shell(RESTART_WM);
    });

    let keys = gtk::EventControllerKey::new();
    let weak = Rc::downgrade(&about);

    keys.connect_key_pressed(move |_, key, _, _| match weak.upgrade() {
        Some(about) if key == gdk::Key::Escape => {
            about.close();
            glib::Propagation::Stop
        }
        _ => glib::Propagation::Proceed,
    });

    window.add_controller(keys);

    // Any button, anywhere but on the card.
    let click = gtk::GestureClick::new();
    click.set_button(0);
    let weak = Rc::downgrade(&about);

    click.connect_pressed(move |_, _, x, y| {
        let Some(about) = weak.upgrade() else {
            return;
        };

        let on_card = about
            .window
            .pick(x, y, gtk::PickFlags::DEFAULT)
            .is_some_and(|w| w == about.card || w.is_ancestor(&about.card));

        if !on_card {
            about.close();
        }
    });

    window.add_controller(click);

    // The compositor closes the surface when its monitor goes away.
    let weak = Rc::downgrade(&about);

    window.connect_close_request(move |_| {
        if let Some(about) = weak.upgrade() {
            about.close();
        }

        glib::Propagation::Stop
    });

    // Windows and workspaces show as they change, not a second later.
    hub.wm.changed.connect_weak(&about, |about| about.refresh());

    about.refresh();
    OPEN.with(|open| open.set(Some(&window)));
    window.present();
    done.grab_focus();

    // The timer's own reference is what keeps the `About` once this
    // function is done, until `close` removes the timer.
    let owner = about.clone();

    let timer = glib::timeout_add_seconds_local(1, move || {
        owner.refresh();
        glib::ControlFlow::Continue
    });

    about.timer.set(Some(timer));
}

impl About {
    /// Take the window down and stop the updates.
    fn close(&self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }

        self.window.destroy();
    }

    /// Bring the numbers that change up to date.
    fn refresh(&self) {
        let state = self.wm.state();
        self.windows.set_text(&state.windows.len().to_string());
        let current = state.outputs.iter().find(|o| o.active);

        let workspace = match current {
            Some(output) => format!("{} of {}", output.workspace + 1, state.workspaces),
            None => state.workspaces.to_string(),
        };

        self.workspace.set_text(&workspace);
        self.uptime.set_text(&uptime().unwrap_or_default());
        self.memory.set_text(&memory().unwrap_or_default());
    }

    /// Everything the window says, as plain text.
    fn report(&self) -> String {
        let mut text = format!("Glue {}\n", env!("CARGO_PKG_VERSION"));

        for (name, value) in &self.facts {
            // Several displays are one per line; keep them on one here.
            text.push_str(&format!("{name}: {}\n", value.replace('\n', ", ")));
        }

        text.push_str(&format!("Memory: {}\n", self.memory.text()));
        text.push_str(&format!("Uptime: {}\n", self.uptime.text()));
        text
    }
}

/// The top of the card: the picture, fading into the card at its lower
/// edge, with the name and version on it and `close` in its corner.
fn head(width: i32, height: i32, close: &gtk::Button) -> gtk::Overlay {
    let overlay = gtk::Overlay::new();

    // The size comes from this; the picture is laid over it, as its own
    // natural size is that of the file.
    let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
    frame.set_size_request(width, height);

    overlay.set_child(Some(&frame));
    let picture = gtk::Picture::new();
    picture.set_content_fit(gtk::ContentFit::Cover);
    picture.set_can_shrink(true);
    picture.set_overflow(gtk::Overflow::Hidden);

    match gdk::Texture::from_bytes(&glib::Bytes::from_static(PICTURE)) {
        Ok(texture) => picture.set_paintable(Some(&texture)),
        Err(e) => log::error!("cannot decode the picture of the About window: {e}"),
    }

    overlay.add_overlay(&picture);
    let fade = gtk::Box::new(gtk::Orientation::Vertical, 0);
    fade.add_css_class("about-fade");
    fade.set_size_request(-1, height / 3);
    fade.set_valign(gtk::Align::End);
    overlay.add_overlay(&fade);
    let name = gtk::Label::new(Some("Glue"));
    name.add_css_class("about-name");
    name.set_xalign(0.0);
    let tagline = gtk::Label::new(Some("A fast, opinionated floating desktop for Wayland"));
    tagline.add_css_class("about-tagline");
    tagline.set_xalign(0.0);
    tagline.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let names = gtk::Box::new(gtk::Orientation::Vertical, 2);
    names.set_hexpand(true);
    names.append(&name);
    names.append(&tagline);
    let version = gtk::Label::new(Some(concat!("Version ", env!("CARGO_PKG_VERSION"))));
    version.add_css_class("about-chip");
    version.set_valign(gtk::Align::End);
    let title = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    title.add_css_class("about-title");
    title.set_valign(gtk::Align::End);
    title.append(&names);
    title.append(&version);
    overlay.add_overlay(&title);
    close.set_halign(gtk::Align::End);
    close.set_valign(gtk::Align::Start);
    overlay.add_overlay(close);
    overlay
}

/// The label of the number on a tile.
fn tile_value() -> gtk::Label {
    let value = gtk::Label::new(None);
    value.add_css_class("about-tile-value");
    value
}

/// One of the tiles under the picture: a number and what it counts.
fn tile(value: &gtk::Label, name: &str) -> gtk::Box {
    let caption = gtk::Label::new(Some(name));
    caption.add_css_class("about-tile-name");
    let tile = gtk::Box::new(gtk::Orientation::Vertical, 2);
    tile.add_css_class("about-tile");
    tile.append(value);
    tile.append(&caption);
    tile
}

/// The label of a value in one of the columns. Long ones are cut off, and
/// shown whole in the tooltip.
fn value_label(text: &str) -> gtk::Label {
    let value = gtk::Label::new(Some(text));
    value.set_xalign(0.0);
    value.set_hexpand(true);
    value.set_ellipsize(gtk::pango::EllipsizeMode::End);

    if !text.is_empty() {
        value.set_tooltip_text(Some(text));
    }

    value
}

/// A titled column of names and values, with a row for `live`, whose value
/// is a label somebody else keeps current, after them.
fn column(
    title: &str,
    facts: &[(&'static str, String)],
    live: Option<(&str, &gtk::Label)>,
) -> gtk::Box {
    let heading = gtk::Label::new(Some(title));
    heading.add_css_class("about-heading");
    heading.set_xalign(0.0);
    let grid = gtk::Grid::new();
    grid.set_column_spacing(14);
    grid.set_row_spacing(7);

    let rows = facts
        .iter()
        .map(|(name, value)| (*name, value_label(value)))
        .chain(live.map(|(name, value)| (name, value.clone())));

    for (row, (name, value)) in rows.enumerate() {
        let key = gtk::Label::new(Some(name));
        key.add_css_class("about-key");
        key.set_xalign(0.0);
        key.set_valign(gtk::Align::Start);
        grid.attach(&key, 0, row as i32, 1, 1);
        grid.attach(&value, 1, row as i32, 1, 1);
    }

    let column = gtk::Box::new(gtk::Orientation::Vertical, 10);
    column.append(&heading);
    column.append(&grid);
    column
}

/// What the machine is, as far as it says.
fn system_facts() -> Vec<(&'static str, String)> {
    let mut facts = Vec::new();

    if let Some(os) = os_name() {
        facts.push(("System", os));
    }

    if let Some(kernel) = first_line("/proc/sys/kernel/osrelease") {
        facts.push(("Kernel", format!("{kernel} ({})", std::env::consts::ARCH)));
    }

    let user = glib::user_name().to_string_lossy().into_owned();

    let host = match first_line("/proc/sys/kernel/hostname") {
        Some(host) => format!("{user}@{host}"),
        None => user,
    };

    facts.push(("Host", host));

    if let Some(cpu) = processor() {
        facts.push(("Processor", cpu));
    }

    if let Some(disk) = disk() {
        facts.push(("Disk", disk));
    }

    facts
}

/// What the session is made of.
fn desktop_facts(hub: &Hub) -> Vec<(&'static str, String)> {
    let mut facts = vec![("Session", "Wayland: river with gluewm".to_string())];
    let displays = monitors();

    if !displays.is_empty() {
        facts.push(("Displays", displays.join("\n")));
    }

    let state = hub.wm.state();

    if let Some(layout) = state.layout_labels.get(state.layout as usize) {
        facts.push(("Keyboard", layout.clone()));
    }

    let toolkit = format!(
        "GTK {}.{}.{}",
        gtk::major_version(),
        gtk::minor_version(),
        gtk::micro_version()
    );

    facts.push(("Toolkit", toolkit));
    let theme = gtk::Settings::default().and_then(|s| s.gtk_icon_theme_name());

    if let Some(theme) = theme {
        facts.push(("Icons", theme.to_string()));
    }

    facts.push(("Config", tilde(&config::config_path().to_string_lossy())));
    facts.push(("License", env!("CARGO_PKG_LICENSE").to_string()));
    facts
}

/// The monitors of the display, one line each: connector, size in the
/// pixels windows are placed in, refresh rate.
fn monitors() -> Vec<String> {
    let Some(display) = gdk::Display::default() else {
        return Vec::new();
    };

    let monitors = display.monitors();

    (0..monitors.n_items())
        .filter_map(|i| monitors.item(i).and_downcast::<gdk::Monitor>())
        .map(|monitor| {
            let geometry = monitor.geometry();
            let name = connector_of(&monitor).unwrap_or_else(|| "Display".to_string());
            let mut line = format!("{name}  {}×{}", geometry.width(), geometry.height());

            // In millihertz; 0 when the monitor does not say.
            let rate = (monitor.refresh_rate() as f64 / 1000.0).round() as i32;

            if rate > 0 {
                line.push_str(&format!(" at {rate} Hz"));
            }

            line
        })
        .collect()
}

/// The first line of a file, without the space around it.
fn first_line(path: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| line.to_string())
}

/// The name of the distribution, from os-release.
fn os_name() -> Option<String> {
    let text = std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
        .ok()?;

    let name = text.lines().find_map(|l| l.strip_prefix("PRETTY_NAME="))?;
    let name = name.trim().trim_matches(['"', '\'']);
    (!name.is_empty()).then(|| name.to_string())
}

/// The processor's model and how many threads it runs.
fn processor() -> Option<String> {
    let text = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    let threads = text.lines().filter(|l| l.starts_with("processor")).count();

    let model = text
        .lines()
        .find(|l| l.starts_with("model name"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, model)| model.split_whitespace().collect::<Vec<_>>().join(" "));

    match model {
        Some(model) if threads > 0 => Some(format!("{model} ({threads} threads)")),
        Some(model) => Some(model),
        None if threads > 0 => Some(format!("{threads} threads")),
        None => None,
    }
}

/// A value of /proc/meminfo, which is in kibibytes there, in bytes.
fn meminfo(text: &str, key: &str) -> Option<u64> {
    let line = text.lines().find(|l| l.starts_with(key))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib * 1024)
}

/// Memory in use and in all, as "5.2 of 31.3 GiB".
fn memory() -> Option<String> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let total = meminfo(&text, "MemTotal:")?;
    let available = meminfo(&text, "MemAvailable:")?;
    Some(used_of(total.saturating_sub(available), total))
}

/// Space in use and in all on the root file system.
fn disk() -> Option<String> {
    let info = gio::File::for_path("/")
        .query_filesystem_info("filesystem::size,filesystem::free", gio::Cancellable::NONE)
        .ok()?;

    let total = info.attribute_uint64("filesystem::size");
    let free = info.attribute_uint64("filesystem::free");
    (total > 0).then(|| used_of(total.saturating_sub(free), total))
}

/// Two byte counts as "5.2 of 31.3 GiB".
fn used_of(used: u64, total: u64) -> String {
    const GIB: f64 = (1u64 << 30) as f64;
    format!("{:.1} of {:.1} GiB", used as f64 / GIB, total as f64 / GIB)
}

/// How long the machine has been up, as "3d 04:12:55".
fn uptime() -> Option<String> {
    let text = std::fs::read_to_string("/proc/uptime").ok()?;
    let seconds = text.split_whitespace().next()?.parse::<f64>().ok()? as u64;
    Some(format_uptime(seconds))
}

/// Seconds as "04:12:55", with the days in front once there are any.
fn format_uptime(seconds: u64) -> String {
    let (days, rest) = (seconds / 86400, seconds % 86400);
    let (hours, minutes) = (rest / 3600, rest % 3600 / 60);
    let clock = format!("{hours:02}:{minutes:02}:{:02}", rest % 60);

    if days > 0 {
        format!("{days}d {clock}")
    } else {
        clock
    }
}

/// A path with the home directory written as `~`.
fn tilde(path: &str) -> String {
    let home = glib::home_dir();

    match path.strip_prefix(&*home.to_string_lossy()) {
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uptimes() {
        assert_eq!(format_uptime(59), "00:00:59");
        assert_eq!(format_uptime(3 * 3600 + 62), "03:01:02");
        assert_eq!(format_uptime(2 * 86400 + 5), "2d 00:00:05");
    }

    #[test]
    fn sizes() {
        assert_eq!(used_of(1 << 30, 4 << 30), "1.0 of 4.0 GiB");
        let text = "MemTotal:  2048 kB\n";
        assert_eq!(meminfo(text, "MemTotal:"), Some(2048 * 1024));
        assert_eq!(meminfo(text, "MemFree:"), None);
    }
}
