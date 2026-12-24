//! Locks the screen before the machine sleeps, so that it wakes up locked.
//!
//! logind announces a sleep and then waits, for a few seconds at most, for
//! whoever holds a delay inhibitor. The panel holds one, starts glue-lock
//! when the announcement comes and only lets go once glue-lock says that the
//! session is locked: the machine never goes down with the desktop still on
//! the screen, to show it again for a moment on the way up.

use crate::dbus;
use futures_util::StreamExt;
use glue_common::{process, Config};
use gtk::prelude::*;
use gtk::{gio, glib};
use std::ffi::OsStr;
use zbus::zvariant::OwnedFd;
use zbus::Connection;

/// logind: its name, the path of its manager and the manager's interface.
pub(crate) const LOGIND: &str = "org.freedesktop.login1";
pub(crate) const LOGIND_PATH: &str = "/org/freedesktop/login1";
pub(crate) const MANAGER: &str = "org.freedesktop.login1.Manager";

/// Ask logind to wait for the panel before it sleeps. It waits until the
/// returned descriptor is closed.
async fn inhibit(conn: &Connection) -> Option<OwnedFd> {
    let result = dbus::call::<_, OwnedFd>(
        conn,
        LOGIND,
        LOGIND_PATH,
        MANAGER,
        "Inhibit",
        &("sleep", "glue", "Lock the screen before sleep", "delay"),
    )
    .await;

    match result {
        Ok(fd) => Some(fd),
        Err(e) => {
            log::warn!(
                "sleep: logind will not wait for the lock screen: {}",
                dbus::error_text(&e)
            );

            None
        }
    }
}

/// Lock the session unless `[lock] on_sleep` is off. Returns once it is
/// locked, or once glue-lock is gone without having locked it.
async fn lock_screen() {
    // Read now, like the rest of [lock]: a change needs no panel restart.
    // A broken config gives the defaults, which lock.
    let (cfg, _) = Config::load();

    if !cfg.lock.on_sleep {
        return;
    }

    // Found on PATH, like the `spawn glue-lock` binding does.
    let child = gio::Subprocess::newv(
        &[OsStr::new("glue-lock")],
        gio::SubprocessFlags::STDOUT_PIPE,
    );

    let child = match child {
        Ok(child) => child,
        Err(e) => {
            log::error!("sleep: cannot start glue-lock: {e}");
            return;
        }
    };

    let Some(stdout) = child.stdout_pipe() else {
        return;
    };

    let lines = gio::DataInputStream::new(&stdout);

    // No time limit: logind sleeps without the panel when this takes too
    // long, and the wake-up is handled apart from this wait.
    match lines.read_line_utf8_future(glib::Priority::DEFAULT).await {
        Ok(Some(line)) if line == process::LOCKED_NOTE => log::info!("sleep: screen locked"),
        // Turned away by the compositor when a lock screen is already up.
        Ok(_) => log::info!("sleep: glue-lock did not lock (is the screen locked already?)"),
        Err(e) => log::warn!("sleep: lost glue-lock: {e}"),
    }
}

/// Follow logind's sleep announcements for as long as the panel runs.
async fn watch() {
    let conn = match Connection::system().await {
        Ok(conn) => conn,
        Err(e) => {
            log::warn!("sleep: no system bus, so the screen is not locked before sleep: {e}");
            return;
        }
    };

    let stream = dbus::signals(
        &conn,
        Some(LOGIND),
        MANAGER,
        Some("PrepareForSleep"),
        Some(LOGIND_PATH),
    )
    .await;

    let mut stream = match stream {
        Ok(stream) => stream,
        Err(e) => {
            log::warn!("sleep: cannot follow logind: {e}");
            return;
        }
    };

    let mut inhibitor = inhibit(&conn).await;

    while let Some(msg) = stream.next().await {
        // True on the way down, false on the way up.
        let Some(sleeping) = msg.ok().and_then(|m| m.body().deserialize::<bool>().ok()) else {
            continue;
        };

        if !sleeping {
            // The one of the last sleep was given up; this is for the next.
            inhibitor = inhibit(&conn).await;
            continue;
        }

        let held = inhibitor.take();

        // On its own, so that a lock screen that never answers does not
        // keep the wake-up from being seen.
        crate::util::spawn(async move {
            lock_screen().await;

            // Closing it is what lets the machine sleep.
            drop(held);
        });
    }
}

/// Start locking the screen before every sleep.
pub fn start() {
    crate::util::spawn(watch());
}
