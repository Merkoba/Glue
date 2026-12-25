//! What happens when nobody touches the machine (`[idle]`): the screen is
//! locked, and the screens are turned off.
//!
//! The compositor counts the idle time (idle_watch.rs) and holds the count
//! by itself while a window keeps the screen awake the Wayland way. Programs
//! that ask over D-Bus instead (screensaver.rs) are handled here: nothing is
//! waited for while one of them asks, and the count starts over when the
//! last one lets go.

use crate::idle_watch::{self, Timeouts};
use crate::screensaver::{self, Inhibits};
use glue_common::config;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

/// Idle handling of the session.
pub struct Idle {
    cfg: Cell<config::Idle>,
    /// Missing when the thread could not be started.
    watch: Option<idle_watch::Setter>,
    inhibits: Arc<Inhibits>,
    /// What the watch was last told to wait for.
    waiting_for: Cell<Option<Timeouts>>,
}

/// Minutes of the configuration as the milliseconds the compositor counts.
fn millis(minutes: u32) -> u32 {
    minutes.saturating_mul(60_000)
}

impl Idle {
    pub fn new(cfg: &config::Idle) -> Rc<Idle> {
        let (lock, locks) = async_channel::unbounded();

        let watch = match idle_watch::start(lock) {
            Ok(watch) => Some(watch),
            Err(e) => {
                log::warn!("idle: cannot watch for idle time: {e}");
                None
            }
        };

        let (inhibits, changes) = screensaver::start();

        let idle = Rc::new(Idle {
            cfg: Cell::new(*cfg),
            watch,
            inhibits,
            waiting_for: Cell::new(None),
        });

        idle.apply();

        crate::util::spawn(async move {
            while locks.recv().await.is_ok() {
                log::info!("idle: locking the screen");
                crate::lock::lock_screen().await;
            }
        });

        let weak = Rc::downgrade(&idle);

        crate::util::spawn(async move {
            while changes.recv().await.is_ok() {
                let Some(idle) = weak.upgrade() else {
                    break;
                };

                idle.apply();
            }
        });

        idle
    }

    /// The configuration was read again.
    pub fn reload(&self, cfg: &config::Idle) {
        self.cfg.set(*cfg);
        self.apply();
    }

    /// Tell the watch what to wait for as things are now.
    fn apply(&self) {
        let cfg = self.cfg.get();

        let timeouts = if self.inhibits.any() {
            Timeouts::default()
        } else {
            Timeouts {
                lock: millis(cfg.lock),
                screen_off: millis(cfg.screen_off),
            }
        };

        // Setting them makes the idle time count from zero again, which
        // only a change is worth.
        if self.waiting_for.replace(Some(timeouts)) == Some(timeouts) {
            return;
        }

        if let Some(watch) = &self.watch {
            watch.set(timeouts);
        }
    }
}
