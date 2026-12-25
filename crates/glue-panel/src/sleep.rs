//! Locks the screen before the machine sleeps, so that it wakes up locked.
//!
//! logind announces a sleep and then waits, for a few seconds at most, for
//! whoever holds a delay inhibitor. The panel holds one, starts glue-lock
//! when the announcement comes and only lets go once glue-lock says that the
//! session is locked: the machine never goes down with the desktop still on
//! the screen, to show it again for a moment on the way up.

use crate::dbus;
use futures_util::StreamExt;
use glue_common::Config;
use glue_services::power::{LOGIND, LOGIND_PATH, MANAGER};
use zbus::zvariant::OwnedFd;
use zbus::Connection;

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
/// locked, or once glue-lock is gone or given up on without having locked
/// it (lock.rs).
async fn lock_screen() {
    // Read now, like the rest of [lock]: a change needs no panel restart.
    // A broken config gives the defaults, which lock.
    let (cfg, _) = Config::load();

    // logind sleeps without the panel when this takes too long, and the
    // wake-up is handled apart from this wait.
    if cfg.lock.on_sleep {
        crate::lock::lock_screen().await;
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
