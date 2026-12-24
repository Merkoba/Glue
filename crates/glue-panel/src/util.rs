//! Small helpers shared by the panel modules.

// Shared with glue-lock; the panel modules reach them through this module.
pub use glue_services::util::{spawn, Signal};

use gtk::glib;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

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
