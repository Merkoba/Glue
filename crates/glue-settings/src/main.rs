//! glue-settings: a window to change the configuration of glue. It edits
//! config.toml and has gluewm read it again. One instance: starting it again
//! brings the window that is up to the front; `glue-settings <page>` opens
//! it on a page (general, appearance, windows, displays, input, bindings, panel,
//! desktop, pickers, notifications, lock, calendar, about).

mod bindings;
mod brightness;
mod ddc;
mod displays;
mod pages;
mod rows;
mod store;
mod style;
mod window;
mod wm;

use glue_common::{logging, process, Config};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::rc::Rc;

/// Install the stylesheet generated from the configuration, and the user's
/// own on top of it.
fn load_css(display: &gdk::Display, cfg: &Config) {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&style::css(cfg));

    gtk::style_context_add_provider_for_display(
        display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    // Optional user tweaks on top: ~/.config/glue/settings.css
    let user_css = glue_common::config::config_path().with_file_name("settings.css");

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

/// The window is dark like the panel, whatever the desktop's color scheme
/// says; this is for what the stylesheet leaves to the theme (the entries,
/// the switches, the buttons).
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

fn main() -> glib::ExitCode {
    process::set_name(c"glue-settings");
    logging::init("glue-settings", true);

    // Unique by its name on the session bus: a second start hands its
    // arguments to the first, which is what `connect_command_line` sees.
    let app = gtk::Application::builder()
        .application_id("org.glue.Settings")
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    let shown: Rc<RefCell<Option<Rc<window::Window>>>> = Rc::default();

    app.connect_command_line(move |app, command| {
        let arguments = command.arguments();
        let page = arguments.get(1).and_then(|page| page.to_str());

        if let Some(window) = shown.borrow().as_ref() {
            window.present(page);
            return glib::ExitCode::SUCCESS;
        }

        let Some(display) = gdk::Display::default() else {
            log::error!("no display");
            return glib::ExitCode::FAILURE;
        };

        // For the colors only; the store reads the file for itself and
        // shows what is wrong with it.
        let (cfg, _) = Config::load();
        prefer_dark();
        load_css(&display, &cfg);
        let store = store::Store::open();
        let window = window::Window::new(app, &store);
        window.present(page);
        *shown.borrow_mut() = Some(window);
        glib::ExitCode::SUCCESS
    });

    app.run()
}
