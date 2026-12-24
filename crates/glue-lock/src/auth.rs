//! The state of unlocking, shared by the lock surfaces of all monitors:
//! whether a password is being checked, and what there is to tell the user
//! (what the last attempt came to, mostly).
//!
//! Where a PAM service for it is set up, the user is also let in without
//! typing, by a security key: that check runs next to the one of the
//! password, each by its own rules, so that neither waits for the other.

use crate::pam::{self, KeyFailure, Secret};
use glue_services::util::Signal;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long after the user last did something the key is still asked for.
/// A screen nobody is at asks for nothing, and leaves the key dark.
const KEY_WINDOW: Duration = Duration::from_secs(30);

/// Pause between two tries of the key: one ends at once when no key is
/// plugged in, and by itself when nobody touches the one that is.
const KEY_RETRY: Duration = Duration::from_secs(1);

pub struct Auth {
    /// PAM service whose rules decide about a password.
    service: &'static CStr,
    /// PAM service of the check without typing; `None` where there is none,
    /// and once its rules turned out not to be for this.
    key_service: Cell<Option<&'static CStr>>,
    user: CString,
    checking: Cell<bool>,
    /// Whether the key is being asked for, one try after another.
    asking_key: Cell<bool>,
    /// When the user last did something.
    active: Cell<Option<Instant>>,
    /// The screen is to be unlocked: nothing is left to check.
    done: Cell<bool>,
    /// What went wrong last, a password turned down for one; empty when
    /// there is nothing to say.
    message: RefCell<String>,
    /// What the key check wants of the user (to touch the key); empty when
    /// it wants nothing.
    hint: RefCell<String>,
    /// `checking`, `message` or `hint` changed.
    pub changed: Signal,
    /// The user is who they say: the screen is to be unlocked.
    pub granted: Signal,
}

impl Auth {
    pub fn new(
        service: &'static CStr,
        key_service: Option<&'static CStr>,
        user: CString,
    ) -> Rc<Auth> {
        Rc::new(Auth {
            service,
            key_service: Cell::new(key_service),
            user,
            checking: Cell::new(false),
            asking_key: Cell::new(false),
            active: Cell::new(None),
            done: Cell::new(false),
            message: RefCell::default(),
            hint: RefCell::default(),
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

    /// What the key check wants of the user; empty when it wants nothing.
    pub fn hint(&self) -> String {
        self.hint.borrow().clone()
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
                    this.grant();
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

    /// Have the screen unlocked. Once: the password and the key may both
    /// come through.
    fn grant(&self) {
        if !self.done.replace(true) {
            self.granted.emit();
        }
    }

    /// The user did something (a key, the pointer): somebody is there, so
    /// ask for the key, where that is set up, until they are idle again.
    pub fn activity(self: &Rc<Self>) {
        self.active.set(Some(Instant::now()));

        let Some(service) = self.key_service.get() else {
            return;
        };

        if self.done.get() || self.asking_key.replace(true) {
            return;
        }

        let this = self.clone();

        glib::spawn_future_local(async move {
            this.ask_key(service).await;
            this.asking_key.set(false);
        });
    }

    /// Whether somebody is there to be asked for the key.
    fn wants_key(&self) -> bool {
        let active = self.active.get();
        !self.done.get() && active.is_some_and(|at| at.elapsed() < KEY_WINDOW)
    }

    /// Check the key, off the main loop, one try after another for as long
    /// as somebody is there.
    async fn ask_key(&self, service: &'static CStr) {
        while self.wants_key() {
            // What the module says while it waits is said on its thread.
            let (tx, rx) = async_channel::unbounded::<String>();
            let user = self.user.clone();

            let check = gio::spawn_blocking(move || {
                pam::check_key(service, &user, &|text| {
                    let _ = tx.try_send(text.to_string());
                })
            });

            // Ends with the check, which drops the other end.
            while let Ok(text) = rx.recv().await {
                self.set_hint(&text);
            }

            let checked = check.await;
            self.set_hint("");

            match checked {
                Ok(Ok(())) => {
                    self.grant();
                    return;
                }
                Ok(Err(KeyFailure::Refused)) => {}
                Ok(Err(KeyFailure::Prompted)) => {
                    log::warn!(
                        "the PAM service {service:?} asks for a password, which is not for it \
                         to do; not asking for the key any more"
                    );

                    self.key_service.set(None);
                    return;
                }
                Err(_) => {
                    log::warn!("the key could not be checked; not asking for it any more");
                    self.key_service.set(None);
                    return;
                }
            }

            glib::timeout_future(KEY_RETRY).await;
        }
    }

    /// Change what the key check wants of the user.
    fn set_hint(&self, hint: &str) {
        if *self.hint.borrow() == hint {
            return;
        }

        *self.hint.borrow_mut() = hint.to_string();
        self.changed.emit();
    }
}
