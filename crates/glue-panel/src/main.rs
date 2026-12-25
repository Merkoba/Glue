//! glue-panel: the dark bottom panel of glue.

mod about;
mod apps;
mod battery;
mod bluetooth;
mod clipboard;
mod clipboard_view;
mod clipboard_watch;
mod clock;
mod desktop;
mod idle;
mod idle_watch;
mod launcher;
mod launcher_view;
mod lock;
mod modules;
mod network;
mod notify;
mod notify_view;
mod osd;
mod picker;
mod polkit;
mod polkit_view;
mod screensaver;
mod sleep;
mod style;
mod switcher;
mod sysmon;
mod taskbar;
mod tray;
mod ui;
mod util;
mod wayland_loop;
mod window_menu;
mod wmclient;

use glue_common::{logging, process, Config};
use glue_services::{audio, dbus, mpris};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Everything the panel's widgets share.
pub struct Hub {
    pub cfg: Config,
    /// Shared by the desktop surfaces of all monitors.
    pub backdrop: Rc<desktop::Backdrop>,
    /// Locks the screen and turns the screens off after idle time.
    pub idle: Rc<idle::Idle>,
    pub wm: Rc<wmclient::WmClient>,
    pub apps: Rc<apps::Apps>,
    pub mpris: Rc<mpris::Mpris>,
    pub tray: Rc<tray::Tray>,
    pub audio: Option<Rc<audio::Audio>>,
    pub net: Rc<network::Network>,
    pub bt: Rc<bluetooth::Bluetooth>,
    pub notify: Rc<notify::Notifications>,
    /// Only there when a system monitor is among the panel's modules.
    pub sysmon: Option<Rc<sysmon::Sysmon>>,
    /// Only there when the battery module is on the panel and the machine
    /// has a battery.
    pub battery: Option<Rc<battery::Battery>>,
}

/// Kept alive for as long as its monitor exists.
struct Panel {
    window: gtk::ApplicationWindow,
    desktop: Rc<desktop::DesktopView>,
    osd: Option<Rc<osd::WorkspaceOsd>>,
    monitor: gdk::Monitor,
    _taskbar: Rc<taskbar::Taskbar>,
    _tray: Option<Rc<tray::TrayView>>,
}

/// Shows a warning on the panel when config.toml has a problem. A click
/// opens the settings where the file is at hand (the about page).
fn config_warning(hub: &Rc<Hub>, own_error: Option<String>) -> gtk::Widget {
    let ind = ui::Indicator::new(true);
    ind.button.add_css_class("warning");
    ind.icon.set_icon_name(Some("dialog-warning-symbolic"));
    ind.label.set_text("Config");

    ind.button
        .connect_clicked(|_| process::spawn_shell("glue-settings about"));

    let wm = hub.wm.clone();

    let update = move |button: &gtk::Button| {
        let error = wm
            .state()
            .config_error
            .clone()
            .or_else(|| own_error.clone());

        button.set_visible(error.is_some());
        button.set_tooltip_text(error.as_deref());
    };

    update(&ind.button);

    // For as long as the button is there, which is as long as its monitor.
    hub.wm.changed.connect_object(&ind.button, update);

    ind.button.upcast()
}

/// Build everything one monitor gets: the panel, the desktop behind the
/// windows and the workspace indicator.
fn build_panel(
    app: &gtk::Application,
    hub: &Rc<Hub>,
    monitor: &gdk::Monitor,
    config_error: &Option<String>,
) -> Panel {
    let cfg = &hub.cfg.panel;
    let window = gtk::ApplicationWindow::new(app);
    window.set_default_size(-1, cfg.height);
    window.set_size_request(-1, cfg.height);
    ui::init_layer(&window, "glue-panel", Layer::Top, Some(monitor));

    for edge in [Edge::Left, Edge::Right, Edge::Bottom] {
        window.set_anchor(edge, true);
    }

    window.auto_exclusive_zone_enable();

    // The panel never takes the keyboard, except while a popup that needs
    // typing is open (see ui::grab_keyboard_while_open).
    window.set_keyboard_mode(KeyboardMode::None);

    let taskbar = taskbar::Taskbar::new(hub, wmclient::connector_of(monitor));
    let right = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    right.add_css_class("modules");
    right.append(&config_warning(hub, config_error.clone()));
    let mut tray_view = None;
    let mut last_module = None;

    for module in &cfg.modules {
        let widget = match module.as_str() {
            "tray" => {
                let view = tray::TrayView::new(hub);
                let widget = view.widget.clone().upcast::<gtk::Widget>();
                tray_view = Some(view);
                widget
            }
            "layout" => modules::layout(hub),
            "wifi" => modules::wifi(hub),
            "bluetooth" => modules::bluetooth(hub),
            battery::MODULE => match &hub.battery {
                Some(battery) => battery::view(battery),
                // A machine without a battery has nothing to show here.
                None => continue,
            },
            // The volume used to be a module of its own and is part of the
            // clock now; a list from before that names both.
            "volume" if cfg.modules.iter().any(|m| m == "clock") => continue,
            "clock" | "volume" => clock::clock(hub),
            other => match (sysmon::Metric::from_module(other), &hub.sysmon) {
                (Some(metric), Some(sysmon)) => sysmon::view(sysmon, metric),
                _ => {
                    log::warn!("unknown panel module {other:?}");
                    continue;
                }
            },
        };

        right.append(&widget);
        last_module = Some((module.as_str(), widget));
    }

    let bar = gtk::CenterBox::new();
    bar.set_start_widget(Some(&taskbar.widget));
    bar.set_end_widget(Some(&right));

    // With the clock, which shows the volume, as the last module, the wheel
    // works anywhere in that corner.
    if let Some(("clock" | "volume", volume)) = &last_module {
        modules::volume_corner(hub, bar.upcast_ref(), volume);
    }

    modules::window_size_wheel(hub, bar.upcast_ref());
    window.set_child(Some(&bar));
    window.present();
    let desktop = desktop::DesktopView::new(app, &hub.backdrop, &hub.wm, monitor);

    let osd = cfg
        .workspace_indicator
        .then(|| osd::WorkspaceOsd::new(app, &hub.wm, monitor));

    Panel {
        window,
        desktop,
        osd,
        monitor: monitor.clone(),
        _taskbar: taskbar,
        _tray: tray_view,
    }
}

/// Install the stylesheet generated from the configuration, and the
/// user's own on top of it.
fn load_css(display: &gdk::Display, cfg: &Config) {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&style::css(cfg));

    gtk::style_context_add_provider_for_display(
        display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    // Optional user tweaks on top: ~/.config/glue/panel.css
    let user_css = glue_common::config::config_path().with_file_name("panel.css");

    if user_css.exists() {
        let provider = gtk::CssProvider::new();
        provider.load_from_path(&user_css);

        gtk::style_context_add_provider_for_display(
            display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_USER,
        );
    }
}

/// The panel is always dark, whatever the desktop's color scheme says.
fn prefer_dark() {
    let Some(settings) = gtk::Settings::default() else {
        return;
    };

    // Newer GTK has a dedicated setting for it.
    match settings.find_property("gtk-interface-color-scheme") {
        Some(pspec) => {
            let dark = glib::EnumClass::with_type(pspec.value_type())
                .and_then(|class| class.to_value_by_nick("dark"));

            if let Some(dark) = dark {
                settings.set_property_from_value("gtk-interface-color-scheme", &dark);
            }
        }
        None => settings.set_gtk_application_prefer_dark_theme(true),
    }
}

impl Panel {
    /// Close everything the monitor had.
    fn destroy(&self) {
        self.window.destroy();
        self.desktop.window.destroy();

        if let Some(osd) = &self.osd {
            osd.window.destroy();
        }
    }
}

/// Give every monitor its panel, and take those of monitors that are gone.
fn sync_panels(
    app: &gtk::Application,
    hub: &Rc<Hub>,
    monitors: &gio::ListModel,
    panels: &RefCell<Vec<Panel>>,
    config_error: &Option<String>,
) {
    let current: Vec<gdk::Monitor> = (0..monitors.n_items())
        .filter_map(|i| monitors.item(i).and_downcast())
        .collect();

    let mut panels = panels.borrow_mut();

    panels.retain(|p| {
        let keep = current.contains(&p.monitor);

        if !keep {
            p.destroy();
        }

        keep
    });

    for monitor in &current {
        if !panels.iter().any(|p| p.monitor == *monitor) {
            panels.push(build_panel(app, hub, monitor, config_error));
        }
    }
}

/// Returns a handler for gluewm state changes that re-reads the `[desktop]`
/// and `[idle]` sections whenever gluewm reloaded its configuration or was
/// restarted, so a new wallpaper or idle time needs no panel restart. The
/// rest of the panel is built once from the configuration and keeps what it
/// started with.
fn config_reloader(hub: &Rc<Hub>) -> impl Fn() + 'static {
    let hub = hub.clone();

    // Reload count of the gluewm connected right now, and whether there
    // has been a connection at all.
    let seen = Cell::new(None::<u32>);
    let started = Cell::new(false);

    move || {
        if !hub.wm.connected() {
            seen.set(None);
            return;
        }

        let serial = hub.wm.state().config_serial;

        if seen.replace(Some(serial)) == Some(serial) {
            return;
        }

        // The first connection belongs to the panel's own start, when the
        // configuration was just read.
        if !started.replace(true) {
            return;
        }

        match Config::load() {
            (cfg, None) => {
                hub.backdrop.reload(&cfg.desktop);
                hub.idle.reload(&cfg.idle);
            }
            // Keep what there is over falling back to the defaults.
            (_, Some(e)) => log::error!("config: {e} (desktop and idle times not reloaded)"),
        }
    }
}

fn main() -> glib::ExitCode {
    // The default binding that restarts the panel (`pkill -x glue-panel`)
    // goes by this name.
    process::set_name(c"glue-panel");

    // Only our own messages; the D-Bus library is chatty at debug level.
    logging::init("glue-panel", true);

    let (cfg, config_error) = Config::load();

    if let Some(e) = &config_error {
        log::error!("config: {e} (using defaults)");
    }

    let app = gtk::Application::builder()
        .application_id("org.glue.Panel")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();

    app.connect_activate(move |app| {
        let Some(display) = gdk::Display::default() else {
            log::error!("no display");
            return;
        };

        if !gtk4_layer_shell::is_supported() {
            log::error!("the compositor does not support the layer shell protocol");
            app.quit();
            return;
        }

        prefer_dark();
        load_css(&display, &cfg);

        let hub = Rc::new(Hub {
            wm: wmclient::WmClient::new(),
            apps: apps::Apps::new(&cfg.panel.pinned, &cfg.launcher.terminal),
            mpris: mpris::Mpris::new(),
            tray: tray::Tray::new(),
            audio: audio::Audio::new("glue-panel"),
            net: network::Network::new(),
            bt: bluetooth::Bluetooth::new(),
            notify: notify::Notifications::new(&cfg.notifications),
            sysmon: sysmon::Sysmon::new(&cfg.panel),
            battery: battery::Battery::new(&cfg.panel),
            backdrop: desktop::Backdrop::new(&display, &cfg.desktop),
            idle: idle::Idle::new(&cfg.idle),
            cfg: cfg.clone(),
        });

        hub.wm.changed.connect(config_reloader(&hub));
        hub.wm.dismiss.connect(ui::close_popups);

        launcher_view::Launcher::start(app, &hub);
        window_menu::start(app, &hub);

        if cfg.panel.window_switcher {
            switcher::Switcher::start(app, &hub);
        }

        if cfg.clipboard.enabled {
            clipboard_view::Clipboard::start(app, &hub);
        }

        if cfg.notifications.enabled {
            notify_view::Popups::start(app, &hub);
        }

        if cfg.polkit.enabled {
            polkit_view::Prompts::start(app, &hub);
        }

        // Always on: whether to lock is read from [lock] at each sleep.
        sleep::start();

        // One panel per monitor, following monitors as they come and go.
        let panels: RefCell<Vec<Panel>> = RefCell::new(Vec::new());
        let monitors = display.monitors();

        let sync = {
            let (app, config_error) = (app.clone(), config_error.clone());

            move |monitors: &gio::ListModel| {
                sync_panels(&app, &hub, monitors, &panels, &config_error)
            }
        };

        sync(&monitors);
        monitors.connect_items_changed(move |monitors, _, _, _| sync(monitors));

        // Stay alive even while no monitor is connected.
        std::mem::forget(app.hold());
    });

    app.run_with_args::<&str>(&[])
}
