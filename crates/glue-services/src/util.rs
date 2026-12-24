//! Small helpers the services are built on.

use gtk::glib;
use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;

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
