//! glue-lock: the lock screen of glue. Locks the session through the
//! compositor (ext-session-lock), shows one lock surface per monitor and
//! unlocks when PAM accepts the password, or a security key where that is
//! set up.
//!
//! The compositor is what keeps the session locked: if this program dies,
//! the screen stays locked. So everything that can fail is done before the
//! lock is asked for, and nothing after it may panic.

mod art;
mod auth;
mod backdrop;
mod media;
mod pam;
mod ring;
mod sleep;
mod style;
mod view;

use glue_common::{logging, process, Config};
use glue_services::audio::Audio;
use glue_services::mpris::Mpris;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4_session_lock as session_lock;
use std::cell::Cell;
use std::io::Write;
use std::rc::Rc;
use std::time::Instant;

/// What the lock surfaces of all monitors share.
pub struct Shared {
    pub cfg: Config,
    pub auth: Rc<auth::Auth>,
    /// `None` when the wallpaper is not to be shown.
    pub backdrop: Option<backdrop::Backdrop>,
    /// The media players; `None` when the media card is turned off.
    pub mpris: Option<Rc<Mpris>>,
    /// The volume; `None` with the media card off or without an audio server.
    pub audio: Option<Rc<Audio>>,
    /// When the Sleep button was last pressed, on whichever monitor.
    pub slept: Cell<Option<Instant>>,
}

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

    // Optional user tweaks on top: ~/.config/glue/lock.css
    let user_css = glue_common::config::config_path().with_file_name("lock.css");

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

/// The lock screen is dark like the panel, whatever the desktop's color
/// scheme says; this is for what the stylesheet leaves to the theme.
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

/// Read the configuration and set up what the lock surfaces share.
fn shared(display: &gdk::Display, auth: &Rc<auth::Auth>) -> Rc<Shared> {
    let (cfg, config_error) = Config::load();

    if let Some(e) = &config_error {
        log::error!("config: {e} (using defaults)");
    }

    prefer_dark();
    load_css(display, &cfg);
    let (wallpaper, media) = (cfg.lock.wallpaper, cfg.lock.media);

    Rc::new(Shared {
        auth: auth.clone(),
        backdrop: wallpaper.then(|| backdrop::Backdrop::new(&cfg.desktop)),
        mpris: media.then(Mpris::new),
        audio: media.then(|| Audio::new("glue-lock")).flatten(),
        slept: Cell::new(None),
        cfg,
    })
}

/// Show the lock screen in an ordinary window, locking nothing: to see what
/// it looks like and to try the password check. The right password closes it.
fn preview(app: &gtk::Application, shared: &Rc<Shared>) {
    let view = view::View::new(app, shared, None);
    let app = app.clone();
    shared.auth.granted.connect(move || app.quit());
    view.window.present();
}

/// Tell whoever started the lock screen and reads its output that the
/// session is locked: glue-panel holds the machine back from sleeping until
/// then.
fn announce_locked() {
    // Not `println!`, which panics when the reader is gone: nothing may
    // panic once the session is locked.
    let _ = writeln!(std::io::stdout(), "{}", process::LOCKED_NOTE);
}

/// Lock the session, with a lock surface on every monitor, until the
/// password is right. `failed` is set when the session could not be locked.
fn lock(
    app: &gtk::Application,
    display: &gdk::Display,
    shared: &Rc<Shared>,
    failed: &Rc<Cell<bool>>,
) {
    let lock = session_lock::Instance::new();

    // Runs until it quits itself: there are moments without any window.
    std::mem::forget(app.hold());

    {
        let (app, failed) = (app.clone(), failed.clone());

        lock.connect_failed(move |_| {
            log::error!("the session could not be locked (is another lock screen up?)");
            failed.set(true);
            app.quit();
        });
    }

    lock.connect_locked(|_| {
        log::info!("session locked");
        announce_locked();
    });

    {
        let (app, display) = (app.clone(), display.clone());

        // By the right password, or by the compositor ending the lock.
        lock.connect_unlocked(move |_| {
            // Have the compositor see the unlock before the program is
            // gone: a lock screen that disappears without one leaves the
            // session locked for good.
            display.sync();

            log::info!("session unlocked");
            app.quit();
        });
    }

    {
        let (app, shared) = (app.clone(), shared.clone());

        // Once for every monitor there is, and again for each that is
        // plugged in later. The lock owns the windows from here on: it
        // destroys them on unlock and when their monitor goes away.
        lock.connect_monitor(move |lock, monitor| {
            let view = view::View::new(&app, &shared, Some(monitor));
            lock.assign_window_to_monitor(&view.window, monitor);
            view.window.present();
        });
    }

    {
        let lock = lock.clone();
        shared.auth.granted.connect(move || lock.unlock());
    }

    if !lock.lock() {
        failed.set(true);
        app.quit();
    }
}

fn main() -> glib::ExitCode {
    process::set_name(c"glue-lock");
    logging::init("glue-lock", true);
    let args: Vec<String> = std::env::args().skip(1).collect();

    let preview_only = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => false,
        ["--preview"] => true,
        _ => {
            log::error!("usage: glue-lock [--preview]");
            return glib::ExitCode::from(2);
        }
    };

    // Found out before anything is locked: without rules to check the
    // password by, or a name to check it for, nobody could unlock again.
    let Some(service) = pam::service() else {
        log::error!(
            "no PAM service to check the password with (/etc/pam.d/glue-lock); not locking"
        );
        return glib::ExitCode::FAILURE;
    };

    let Some(user) = pam::user_name() else {
        log::error!("cannot tell which user this is; not locking");
        return glib::ExitCode::FAILURE;
    };

    let key_service = pam::key_service();
    log::debug!("checking passwords with the PAM service {service:?}");
    log::debug!("checking a key with the PAM service {key_service:?}");
    let auth = auth::Auth::new(service, key_service, user);

    // Not unique: a second lock screen is turned away by the compositor,
    // and this way locking does not depend on the session bus.
    let app = gtk::Application::builder()
        .application_id("org.glue.Lock")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();

    let failed = Rc::new(Cell::new(false));

    {
        let failed = failed.clone();
        let started = Cell::new(false);

        app.connect_activate(move |app| {
            if started.replace(true) {
                return;
            }

            let Some(display) = gdk::Display::default() else {
                log::error!("no display");
                failed.set(true);
                return;
            };

            if preview_only {
                preview(app, &shared(&display, &auth));
                return;
            }

            if !session_lock::is_supported() {
                log::error!("the compositor does not support the session lock protocol");
                failed.set(true);
                return;
            }

            lock(app, &display, &shared(&display, &auth), &failed);
        });
    }

    app.run_with_args::<&str>(&[]);

    if failed.get() {
        glib::ExitCode::FAILURE
    } else {
        glib::ExitCode::SUCCESS
    }
}
