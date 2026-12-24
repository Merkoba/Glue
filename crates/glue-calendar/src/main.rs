//! glue-calendar: a calendar window with what there is to know about each
//! day and a note for every day. One instance: starting it again brings
//! the window that is up to the front.

mod astro;
mod date;
mod local;
mod month;
mod notes;
mod style;
mod window;

use glue_common::{logging, process, Config};
use gtk::prelude::*;
use gtk::{gdk, glib};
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

    // Optional user tweaks on top: ~/.config/glue/calendar.css
    let user_css = glue_common::config::config_path().with_file_name("calendar.css");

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

/// The calendar is dark like the panel, whatever the desktop's color scheme
/// says; this is for what the stylesheet leaves to the theme (scrollbars,
/// the text selection).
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
    process::set_name(c"glue-calendar");
    logging::init("glue-calendar", true);

    // Unique by its name on the session bus: a second start only activates
    // the first, which is what `connect_activate` below sees.
    let app = gtk::Application::builder()
        .application_id("org.glue.Calendar")
        .build();

    let shown: Rc<RefCell<Option<Rc<window::Window>>>> = Rc::default();

    app.connect_activate(move |app| {
        if let Some(window) = shown.borrow().as_ref() {
            window.present();
            return;
        }

        let Some(display) = gdk::Display::default() else {
            log::error!("no display");
            return;
        };

        let (cfg, config_error) = Config::load();

        if let Some(e) = &config_error {
            log::error!("config: {e} (using defaults)");
        }

        prefer_dark();
        load_css(&display, &cfg);
        let window = window::Window::new(app, &cfg.calendar);
        window.present();
        *shown.borrow_mut() = Some(window);
    });

    app.run()
}
