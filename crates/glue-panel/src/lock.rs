//! Locking the screen from the panel (before sleep, after idle time): starts
//! glue-lock and waits for it to say that the session is locked.

use futures_util::future::{self, Either};
use glue_common::process;
use gtk::prelude::*;
use gtk::{gio, glib};
use std::ffi::OsStr;
use std::time::Duration;

/// How long glue-lock is waited for. It says that the session is locked, or
/// goes away, within a moment; one that does neither must not be waited for
/// for good: the idle time would never lock the screen again, and every
/// later sleep would be held up for as long as logind puts up with.
const LOCK_TIMEOUT: Duration = Duration::from_secs(30);

/// Lock the session. Returns once it is locked, once glue-lock is gone
/// without having locked it, or once it has taken too long to say.
pub async fn lock_screen() {
    // Found on PATH, like the `spawn glue-lock` binding does.
    let child = gio::Subprocess::newv(
        &[OsStr::new("glue-lock")],
        gio::SubprocessFlags::STDOUT_PIPE,
    );

    let child = match child {
        Ok(child) => child,
        Err(e) => {
            log::error!("lock: cannot start glue-lock: {e}");
            return;
        }
    };

    let Some(stdout) = child.stdout_pipe() else {
        return;
    };

    let lines = gio::DataInputStream::new(&stdout);

    let said = lines.read_line_utf8_future(glib::Priority::DEFAULT);
    let limit = glib::timeout_future(LOCK_TIMEOUT);

    match future::select(said, limit).await {
        Either::Left((Ok(Some(line)), _)) if line == process::LOCKED_NOTE => {
            log::info!("lock: screen locked");
        }
        // Turned away by the compositor when a lock screen is already up.
        Either::Left((Ok(_), _)) => {
            log::info!("lock: glue-lock did not lock (is the screen locked already?)");
        }
        Either::Left((Err(e), _)) => log::warn!("lock: lost glue-lock: {e}"),
        // It is left running: it may lock yet.
        Either::Right(_) => log::warn!("lock: glue-lock does not say whether it locked"),
    }
}
