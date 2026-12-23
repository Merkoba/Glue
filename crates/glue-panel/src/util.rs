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

/// Start a shell command detached from the panel.
pub fn launch(cmd: &str) {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut command = Command::new("/bin/sh");
    command.arg("-c").arg(cmd).stdin(Stdio::null());

    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }

    match command.spawn() {
        Ok(mut child) => {
            let _ = std::thread::Builder::new()
                .stack_size(64 * 1024)
                .spawn(move || {
                    let _ = child.wait();
                });
        }
        Err(e) => log::error!("cannot run {cmd:?}: {e}"),
    }
}

/// Shorten text for display in the panel.
pub fn ellipsize(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}
