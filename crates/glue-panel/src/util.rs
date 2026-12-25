//! Small helpers shared by the panel modules.

// Shared with glue-lock; the panel modules reach them through this module.
pub use glue_services::util::{spawn, Signal};

use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

/// Write a small text file of the state directory, by way of a second file
/// so that it is never half there: what is read back from an empty or cut
/// off file would take the place of what was saved before.
pub fn write_state(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }

    let mut partial = path.as_os_str().to_owned();
    partial.push(".tmp");
    std::fs::write(&partial, text)?;
    std::fs::rename(&partial, path)
}

/// Show a folder in the file manager that is the default for folders.
pub fn open_folder(path: &Path) {
    let uri = gio::File::for_path(path).uri();

    if let Err(e) = gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE) {
        log::error!("cannot open {}: {e}", path.display());
    }
}

/// Collapses bursts of triggers into one call after things calm down.
pub struct Debounce {
    pending: Cell<bool>,
    delay: u64,
    action: Box<dyn Fn()>,
}

impl Debounce {
    pub fn new(delay_ms: u64, action: impl Fn() + 'static) -> Rc<Debounce> {
        Rc::new(Debounce {
            pending: Cell::new(false),
            delay: delay_ms,
            action: Box::new(action),
        })
    }

    pub fn trigger(self: &Rc<Self>) {
        if self.pending.replace(true) {
            return;
        }

        let this = self.clone();

        glib::timeout_add_local_once(Duration::from_millis(self.delay), move || {
            this.pending.set(false);
            (this.action)();
        });
    }
}
