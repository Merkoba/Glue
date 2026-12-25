//! Locking the screen from the panel (before sleep, after idle time): starts
//! glue-lock and waits for it to say that the session is locked.

use glue_common::process;
use gtk::prelude::*;
use gtk::{gio, glib};
use std::ffi::OsStr;

/// Lock the session. Returns once it is locked, or once glue-lock is gone
/// without having locked it. There is no time limit.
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

    match lines.read_line_utf8_future(glib::Priority::DEFAULT).await {
        Ok(Some(line)) if line == process::LOCKED_NOTE => log::info!("lock: screen locked"),
        // Turned away by the compositor when a lock screen is already up.
        Ok(_) => log::info!("lock: glue-lock did not lock (is the screen locked already?)"),
        Err(e) => log::warn!("lock: lost glue-lock: {e}"),
    }
}
