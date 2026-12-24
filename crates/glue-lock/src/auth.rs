//! The state of unlocking, shared by the lock surfaces of all monitors:
//! whether a password is being checked, and what there is to tell the user
//! (what the last attempt came to, mostly).

use crate::pam::{self, Secret};
use glue_services::util::Signal;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString};
use std::rc::Rc;

pub struct Auth {
    /// PAM service whose rules decide.
    service: &'static CStr,
    user: CString,
    checking: Cell<bool>,
    /// What went wrong last, a password turned down for one; empty when
    /// there is nothing to say.
    message: RefCell<String>,
    /// `checking` or `message` changed.
    pub changed: Signal,
    /// The password was right: the screen is to be unlocked.
    pub granted: Signal,
}

impl Auth {
    pub fn new(service: &'static CStr, user: CString) -> Rc<Auth> {
        Rc::new(Auth {
            service,
            user,
            checking: Cell::new(false),
            message: RefCell::default(),
            changed: Signal::default(),
            granted: Signal::default(),
        })
    }

    /// Whether a password is being checked right now.
    pub fn checking(&self) -> bool {
        self.checking.get()
    }

    /// What the last attempt failed with; empty when there is nothing to say.
    pub fn message(&self) -> String {
        self.message.borrow().clone()
    }

    /// Show a failure that is not a password's (the machine would not
    /// sleep), until the user types again.
    pub fn complain(&self, message: &str) {
        *self.message.borrow_mut() = message.to_string();
        self.changed.emit();
    }

    /// Forget the last failure: the user is typing again.
    pub fn clear_message(&self) {
        if self.message.borrow().is_empty() {
            return;
        }

        self.message.borrow_mut().clear();
        self.changed.emit();
    }

    /// Check a password, off the main loop. One at a time: while a check
    /// runs, further passwords are dropped.
    pub fn submit(self: &Rc<Self>, password: Secret) {
        if self.checking.replace(true) {
            return;
        }

        self.message.borrow_mut().clear();
        self.changed.emit();
        let (service, user) = (self.service, self.user.clone());
        let this = self.clone();

        glib::spawn_future_local(async move {
            // PAM blocks, for seconds when the password is wrong.
            let checked = gio::spawn_blocking(move || pam::check(service, &user, &password)).await;

            this.checking.set(false);

            match checked {
                Ok(Ok(())) => {
                    this.granted.emit();
                    return;
                }
                Ok(Err(message)) => *this.message.borrow_mut() = message,
                Err(_) => {
                    *this.message.borrow_mut() = "The password could not be checked".to_string();
                }
            }

            this.changed.emit();
        });
    }
}
