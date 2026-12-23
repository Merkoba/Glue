//! glue-panel: the dark bottom panel of glue.

mod apps;
mod audio;
mod bluetooth;
mod clock;
mod dbus;
mod desktop;
mod modules;
mod mpris;
mod network;
mod osd;
mod style;
mod taskbar;
mod tray;
mod ui;
mod util;
mod wmclient;

use glue_common::Config;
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
    pub wm: Rc<wmclient::WmClient>,
    pub apps: Rc<apps::Apps>,
    pub mpris: Rc<mpris::Mpris>,
    pub tray: Rc<tray::Tray>,
    pub audio: Option<Rc<audio::Audio>>,
    pub net: Rc<network::Network>,
    pub bt: Rc<bluetooth::Bluetooth>,
}

struct Logger;

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &log::Record) {
        // Only our own messages; the D-Bus library is chatty at debug level.
        if self.enabled(record.metadata()) && record.target().starts_with("glue") {
            eprintln!(
                "glue-panel: {}: {}",
                record.level().as_str().to_lowercase(),
                record.args()
            );
        }
    }

    fn flush(&self) {}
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

/// Shows a warning on the panel when config.toml has a problem.
fn config_warning(hub: &Rc<Hub>, own_error: Option<String>) -> gtk::Widget {
    let ind = ui::Indicator::new(true);
    ind.button.add_css_class("warning");
    ind.icon.set_icon_name(Some("dialog-warning-symbolic"));
    ind.label.set_text("Config");

    let update = {
        let (wm, button) = (hub.wm.clone(), ind.button.clone());

        move || {
            let error = wm
                .state()
                .config_error
                .clone()
                .or_else(|| own_error.clone());

            button.set_visible(error.is_some());
            button.set_tooltip_text(error.as_deref());
        }
    };

    update();
    hub.wm.changed.connect(update);
    ind.button.upcast()
}

fn build_panel(
    app: &gtk::Application,
    hub: &Rc<Hub>,
    monitor: &gdk::Monitor,
    config_error: &Option<String>,
) -> Panel {
    let cfg = &hub.cfg.panel;
    let window = gtk::ApplicationWindow::new(app);
    window.add_css_class("glue-panel");
    window.set_decorated(false);
    window.set_default_size(-1, cfg.height);
    window.set_size_request(-1, cfg.height);
    window.init_layer_shell();
    window.set_namespace(Some("glue-panel"));
    window.set_layer(Layer::Top);
    window.set_monitor(Some(monitor));

    for edge in [Edge::Left, Edge::Right, Edge::Bottom] {
        window.set_anchor(edge, true);
    }

    window.auto_exclusive_zone_enable();

    // The panel never takes the keyboard, except while a popup that needs
    // typing is open (see ui::grab_keyboard_while_open).
    window.set_keyboard_mode(KeyboardMode::None);

    let connector = monitor.connector().map(|c| c.to_string());
    let taskbar = taskbar::Taskbar::new(hub, connector);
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
            "clock" => clock::clock(),
            "volume" => modules::volume(hub),
            other => {
                log::warn!("unknown panel module {other:?}");
                continue;
            }
        };

        right.append(&widget);
        last_module = Some((module.as_str(), widget));
    }

    let bar = gtk::CenterBox::new();
    bar.set_start_widget(Some(&taskbar.widget));
    bar.set_end_widget(Some(&right));

    // With volume in the corner, the wheel works anywhere in that corner.
    if let Some(("volume", volume)) = &last_module {
        modules::volume_corner(hub, bar.upcast_ref(), volume);
    }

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

/// Returns a handler for gluewm state changes that re-reads the `[desktop]`
/// section whenever gluewm reloaded its configuration or was restarted, so
/// a new wallpaper needs no panel restart. The rest of the panel is built
/// once from the configuration and keeps what it started with.
fn desktop_reloader(hub: &Rc<Hub>) -> impl Fn() + 'static {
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
            (cfg, None) => hub.backdrop.reload(&cfg.desktop),
            // Keep the current desktop over falling back to the defaults.
            (_, Some(e)) => log::error!("config: {e} (desktop not reloaded)"),
        }
    }
}

/// Name the process after the program. A packaged binary can be installed
/// under another file name behind a wrapper (Nix: `.glue-panel-wrapped`),
/// and the default binding that restarts the panel (`pkill -x glue-panel`)
/// goes by this name.
fn set_process_name() {
    // SAFETY: PR_SET_NAME reads a NUL-terminated string, which this is.
    unsafe {
        libc::prctl(libc::PR_SET_NAME, c"glue-panel".as_ptr());
    }
}

fn main() -> glib::ExitCode {
    set_process_name();
    static LOGGER: Logger = Logger;
    let _ = log::set_logger(&LOGGER);

    log::set_max_level(if std::env::var("GLUE_LOG").as_deref() == Ok("debug") {
        log::LevelFilter::Debug
    } else {
        log::LevelFilter::Info
    });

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

        if let Some(settings) = gtk::Settings::default() {
            // Always dark. Newer GTK has a dedicated setting for it.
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

        load_css(&display, &cfg);

        let hub = Rc::new(Hub {
            wm: wmclient::WmClient::new(),
            apps: apps::Apps::new(&cfg.panel.pinned),
            mpris: mpris::Mpris::new(),
            tray: tray::Tray::new(),
            audio: audio::Audio::new(),
            net: network::Network::new(),
            bt: bluetooth::Bluetooth::new(),
            backdrop: desktop::Backdrop::new(&display, &cfg.desktop),
            cfg: cfg.clone(),
        });

        hub.wm.changed.connect(desktop_reloader(&hub));

        // One panel per monitor, following monitors as they come and go.
        let panels: Rc<RefCell<Vec<Panel>>> = Rc::new(RefCell::new(Vec::new()));
        let monitors = display.monitors();

        let sync = {
            let (app, hub, panels, monitors, config_error) = (
                app.clone(),
                hub.clone(),
                panels.clone(),
                monitors.clone(),
                config_error.clone(),
            );

            move || {
                let current: Vec<gdk::Monitor> = (0..monitors.n_items())
                    .filter_map(|i| monitors.item(i).and_downcast())
                    .collect();

                let mut panels = panels.borrow_mut();

                panels.retain(|p| {
                    let keep = current.contains(&p.monitor);

                    if !keep {
                        p.window.destroy();
                        p.desktop.window.destroy();

                        if let Some(osd) = &p.osd {
                            osd.window.destroy();
                        }
                    }

                    keep
                });

                for monitor in &current {
                    if !panels.iter().any(|p| p.monitor == *monitor) {
                        panels.push(build_panel(&app, &hub, monitor, &config_error));
                    }
                }
            }
        };

        sync();
        monitors.connect_items_changed(move |_, _, _, _| sync());

        // Stay alive even while no monitor is connected.
        std::mem::forget(app.hold());
    });

    app.run_with_args::<&str>(&[])
}
