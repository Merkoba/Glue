//! Small helpers shared by the panel modules.

use gtk::glib;
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;
use std::time::Duration;

/// A list of callbacks to run when some shared state changes.
#[derive(Default)]
pub struct Signal {
    handlers: RefCell<Vec<Rc<dyn Fn()>>>,
}

impl Signal {
    pub fn connect(&self, f: impl Fn() + 'static) {
        self.handlers.borrow_mut().push(Rc::new(f));
    }

    /// Connect a handler that gets `target`, for as long as that is alive.
    /// The signal does not keep it alive.
    pub fn connect_weak<T: 'static>(&self, target: &Rc<T>, f: impl Fn(&Rc<T>) + 'static) {
        let weak = Rc::downgrade(target);

        self.connect(move || {
            if let Some(target) = weak.upgrade() {
                f(&target);
            }
        });
    }

    pub fn emit(&self) {
        // Clone first: a handler may connect another handler.
        let handlers = self.handlers.borrow().clone();

        for h in handlers {
            h();
        }
    }
}

/// Run a future on the GTK main loop.
pub fn spawn(fut: impl Future<Output = ()> + 'static) {
    glib::spawn_future_local(fut);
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
