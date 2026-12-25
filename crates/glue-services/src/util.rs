//! Small helpers the services are built on.

use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

/// A handler of a [`Signal`]. Returns whether it is still of use: one that
/// follows something that is gone says no, and is dropped.
type Handler = Rc<dyn Fn() -> bool>;

/// A list of callbacks to run when some shared state changes.
#[derive(Default)]
pub struct Signal {
    /// The handlers, each under a number of its own to tell them apart by.
    handlers: RefCell<Vec<(u64, Handler)>>,
    /// The number the next handler gets.
    next: Cell<u64>,
}

impl Signal {
    /// Connect a handler for good.
    pub fn connect(&self, f: impl Fn() + 'static) {
        self.add(move || {
            f();
            true
        });
    }

    /// Connect a handler that gets `target`, for as long as that is alive.
    /// The signal does not keep it alive.
    pub fn connect_weak<T: 'static>(&self, target: &Rc<T>, f: impl Fn(&Rc<T>) + 'static) {
        let weak = Rc::downgrade(target);

        self.add(move || {
            let target = weak.upgrade();

            if let Some(target) = &target {
                f(target);
            }

            target.is_some()
        });
    }

    /// Connect a handler that gets `object` (a widget, usually), for as
    /// long as that is alive. The signal does not keep it alive, and what
    /// the handler holds is let go of once the object is gone: the way for
    /// widgets that come and go, with their monitor, to follow a service
    /// that stays.
    pub fn connect_object<O: IsA<glib::Object>>(&self, object: &O, f: impl Fn(&O) + 'static) {
        let weak = object.downgrade();

        self.add(move || {
            let object = weak.upgrade();

            if let Some(object) = &object {
                f(object);
            }

            object.is_some()
        });
    }

    fn add(&self, handler: impl Fn() -> bool + 'static) {
        let id = self.next.get();
        self.next.set(id.wrapping_add(1));
        self.handlers.borrow_mut().push((id, Rc::new(handler)));
    }

    pub fn emit(&self) {
        // Clone first: a handler may connect another handler.
        let handlers = self.handlers.borrow().clone();
        let mut gone = Vec::new();

        for (id, handler) in handlers {
            if !handler() {
                gone.push(id);
            }
        }

        if !gone.is_empty() {
            self.handlers
                .borrow_mut()
                .retain(|(id, _)| !gone.contains(id));
        }
    }
}

/// Run a future on the GTK main loop.
pub fn spawn(fut: impl Future<Output = ()> + 'static) {
    glib::spawn_future_local(fut);
}
