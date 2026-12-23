//! The password dialog of the polkit agent (polkit.rs): a layer surface in
//! the middle of the focused monitor, one request at a time.

use crate::polkit::{self, Event, Helper, HelperEvent, Outcome, Request, User};
use crate::wmclient::{focused_monitor, WmClient};
use crate::{ui, Hub};
use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4_layer_shell::{KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

/// Width of the dialog.
const WIDTH: i32 = 440;

/// Lines of polkit's message shown before it is cut off.
const MESSAGE_LINES: i32 = 6;

/// The requests of the session and the dialog of the one that is up.
pub struct Prompts {
    app: gtk::Application,
    wm: Rc<WmClient>,
    /// The requests in the order they came. The first one has the dialog,
    /// the others wait for their turn.
    queue: RefCell<VecDeque<Request>>,
    dialog: RefCell<Option<Rc<Dialog>>>,
}

impl Prompts {
    /// Make the panel the session's authentication agent. The prompts stay
    /// for as long as the panel runs.
    pub fn start(app: &gtk::Application, hub: &Rc<Hub>) {
        let prompts = Rc::new(Prompts {
            app: app.clone(),
            wm: hub.wm.clone(),
            queue: RefCell::default(),
            dialog: RefCell::default(),
        });

        // The handler keeps the prompts alive.
        polkit::start(move |event| prompts.handle(event));
    }

    fn handle(self: &Rc<Self>, event: Event) {
        match event {
            Event::Begin(request) => {
                self.queue.borrow_mut().push_back(request);
                self.show_next();
            }
            Event::Cancel(cookie) => {
                let index = self.queue.borrow().iter().position(|r| r.cookie == cookie);

                match index {
                    Some(0) => self.finish(Outcome::Cancelled),
                    Some(waiting) => {
                        if let Some(request) = self.queue.borrow_mut().remove(waiting) {
                            request.finish(Outcome::Cancelled);
                        }
                    }
                    None => {}
                }
            }
        }
    }

    /// Put up the dialog of the first request, unless one is up already.
    fn show_next(self: &Rc<Self>) {
        if self.dialog.borrow().is_some() {
            return;
        }

        let dialog = {
            let queue = self.queue.borrow();

            let Some(request) = queue.front() else {
                return;
            };

            let weak = Rc::downgrade(self);

            let done = move |outcome| {
                if let Some(prompts) = weak.upgrade() {
                    prompts.finish(outcome);
                }
            };

            let monitor = focused_monitor(&self.wm);
            Dialog::new(&self.app, monitor.as_ref(), request, done)
        };

        *self.dialog.borrow_mut() = Some(dialog.clone());
        dialog.open();
    }

    /// The request that has the dialog is over: answer polkit and go on
    /// with the next one.
    fn finish(self: &Rc<Self>, outcome: Outcome) {
        // Taken out first: closing the window must not find it borrowed.
        let dialog = self.dialog.borrow_mut().take();

        // Without a dialog there is nothing to end. A second report about
        // one that is gone must not end the request that comes after it.
        let Some(dialog) = dialog else {
            return;
        };

        dialog.window.destroy();
        let request = self.queue.borrow_mut().pop_front();

        if let Some(request) = request {
            request.finish(outcome);
        }

        self.show_next();
    }
}

/// Where the conversation with the helper stands.
#[derive(Clone, Copy, PartialEq)]
enum Stage {
    /// The helper is busy: starting up, or checking an answer.
    Waiting,
    /// The helper waits for an answer from the user.
    Asking,
    /// The helper gave up or could not be started; the user may start over.
    Stopped,
}

/// A left-aligned text that wraps within the dialog.
fn text(content: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(content));
    label.add_css_class(class);
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.set_max_width_chars(36);
    label
}

/// The dialog of one request.
struct Dialog {
    window: gtk::Window,
    cookie: String,
    users: Vec<User>,
    /// Chooses among the users when there are several.
    chooser: Option<gtk::DropDown>,
    /// What the helper asks for, like "Password:".
    prompt: gtk::Label,
    /// Takes an answer that must not be seen; the usual case.
    secret: gtk::PasswordEntry,
    /// Takes an answer that may be seen. Only one of the two is shown.
    plain: gtk::Entry,
    /// What the helper has to say, and what went wrong.
    note: gtk::Label,
    ok: gtk::Button,
    stage: Cell<Stage>,
    /// Whether the user gave the running helper an answer.
    answered: Cell<bool>,
    helper: RefCell<Option<Helper>>,
    /// Reports how the request ended; the dialog is taken down by it.
    done: Box<dyn Fn(Outcome)>,
}

impl Dialog {
    fn new(
        app: &gtk::Application,
        monitor: Option<&gdk::Monitor>,
        request: &Request,
        done: impl Fn(Outcome) + 'static,
    ) -> Rc<Dialog> {
        let window = gtk::Window::new();
        window.set_application(Some(app));

        // Above fullscreen windows too, and with no anchors, which centers
        // it. A layer surface only gets the keyboard by asking for all of it.
        ui::init_layer(&window, "glue-dialog", Layer::Overlay, monitor);
        window.set_keyboard_mode(KeyboardMode::Exclusive);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.add_css_class("dialog-box");
        content.set_size_request(WIDTH, -1);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 12);

        let icon = gtk::Image::from_icon_name(ui::pick_icon(&[
            "dialog-password-symbolic",
            "system-lock-screen-symbolic",
            "changes-prevent-symbolic",
            "dialog-password",
        ]));

        icon.set_pixel_size(28);
        head.append(&icon);
        head.append(&text("Authentication required", "applet-title"));
        content.append(&head);

        if !request.message.trim().is_empty() {
            let message = text(request.message.trim(), "dialog-message");
            message.set_lines(MESSAGE_LINES);
            message.set_ellipsize(gtk::pango::EllipsizeMode::End);
            content.append(&message);
        }

        let action = text(&request.action, "row-status");
        action.set_wrap(false);
        action.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        content.append(&action);

        // The user's own password is asked for whenever that will do.
        let own = glib::user_name();
        let names: Vec<&str> = request.users.iter().map(|u| u.name.as_str()).collect();

        let default = names
            .iter()
            .position(|name| own.to_str() == Some(*name))
            .unwrap_or(0);

        let chooser = (names.len() > 1).then(|| {
            let chooser = gtk::DropDown::from_strings(&names);
            chooser.set_selected(default as u32);
            content.append(&chooser);
            chooser
        });

        let prompt = text("", "strong");
        content.append(&prompt);
        let secret = gtk::PasswordEntry::new();
        secret.set_show_peek_icon(true);
        content.append(&secret);
        let plain = gtk::Entry::new();
        plain.set_visible(false);
        content.append(&plain);
        let note = text("", "applet-note");
        note.set_visible(false);
        content.append(&note);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        buttons.set_halign(gtk::Align::End);
        let cancel = gtk::Button::with_label("Cancel");
        let ok = gtk::Button::with_label("Authenticate");
        ok.add_css_class("suggested-action");
        buttons.append(&cancel);
        buttons.append(&ok);
        content.append(&buttons);
        window.set_child(Some(&content));

        let dialog = Rc::new(Dialog {
            window,
            cookie: request.cookie.clone(),
            users: request.users.clone(),
            chooser,
            prompt,
            secret,
            plain,
            note,
            ok,
            stage: Cell::new(Stage::Waiting),
            answered: Cell::new(false),
            helper: RefCell::default(),
            done: Box::new(done),
        });

        // Run a method of the dialog, if that is still there.
        let on = |f: fn(&Rc<Dialog>)| {
            let weak = Rc::downgrade(&dialog);

            move || {
                if let Some(dialog) = weak.upgrade() {
                    f(&dialog);
                }
            }
        };

        let confirm = on(Dialog::confirm);
        dialog.secret.connect_activate(move |_| confirm());
        let confirm = on(Dialog::confirm);
        dialog.plain.connect_activate(move |_| confirm());
        let confirm = on(Dialog::confirm);
        dialog.ok.connect_clicked(move |_| confirm());
        let dismiss = on(Dialog::dismiss);
        cancel.connect_clicked(move |_| dismiss());

        if let Some(chooser) = &dialog.chooser {
            // Another user means another helper, asking for that password.
            let restart = on(Dialog::begin);

            chooser.connect_selected_notify(move |_| restart());
        }

        let keys = gtk::EventControllerKey::new();
        let dismiss = on(Dialog::dismiss);

        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                dismiss();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });

        dialog.window.add_controller(keys);

        // The compositor closes the surface when its monitor goes away.
        // The request ends with it, in place of a prompt nobody can see.
        let dismiss = on(Dialog::dismiss);

        dialog.window.connect_close_request(move |_| {
            dismiss();
            glib::Propagation::Stop
        });

        dialog
    }

    /// Show the dialog and start asking.
    fn open(self: &Rc<Self>) {
        self.window.present();
        self.begin();
    }

    /// Start a helper for the chosen user, in place of the one running.
    fn begin(self: &Rc<Self>) {
        let chosen = self.chooser.as_ref().map_or(0, |c| c.selected() as usize);

        let Some(user) = self.users.get(chosen) else {
            return;
        };

        self.answered.set(false);
        self.set_stage(Stage::Waiting);
        let weak = Rc::downgrade(self);

        let helper = Helper::start(&user.name, &self.cookie, move |event| {
            if let Some(dialog) = weak.upgrade() {
                dialog.heard(event);
            }
        });

        match helper {
            // This also stops the one that was running.
            Ok(helper) => *self.helper.borrow_mut() = Some(helper),
            Err(e) => {
                log::warn!("polkit: cannot start the authentication helper: {e}");
                self.say(
                    "The password cannot be checked: polkit's helper did not start.",
                    true,
                );
                self.stop();
            }
        }
    }

    /// The helper said something.
    fn heard(self: &Rc<Self>, event: HelperEvent) {
        match event {
            HelperEvent::Prompt { text, echo } => {
                self.prompt.set_text(&text);
                self.secret.set_visible(!echo);
                self.plain.set_visible(echo);
                self.set_stage(Stage::Asking);

                if echo {
                    self.plain.grab_focus();
                } else {
                    self.secret.grab_focus();
                }
            }
            HelperEvent::Info(text) => self.say(&text, false),
            HelperEvent::Error(text) => self.say(&text, true),
            HelperEvent::Done(true) => (self.done)(Outcome::Authenticated),
            // A wrong answer: ask again, as often as the user likes.
            HelperEvent::Done(false) if self.answered.get() => {
                self.say("That did not work. Try again.", true);
                self.begin();
            }
            // It failed all by itself, and would do so over and over.
            HelperEvent::Done(false) => {
                if !self.note.is_visible() {
                    self.say("Authentication failed.", true);
                }

                self.stop();
            }
        }
    }

    /// Show a message of the helper, or what went wrong.
    fn say(&self, message: &str, error: bool) {
        self.note.set_text(message);
        ui::set_class(&self.note, "applet-error", error);
        ui::set_class(&self.note, "applet-note", !error);
        self.note.set_visible(!message.is_empty());
    }

    /// There is no helper to talk to (any more).
    fn stop(&self) {
        self.helper.borrow_mut().take();
        self.set_stage(Stage::Stopped);
        self.ok.grab_focus();
    }

    fn set_stage(&self, stage: Stage) {
        self.stage.set(stage);
        self.secret.set_sensitive(stage == Stage::Asking);
        self.plain.set_sensitive(stage == Stage::Asking);
        self.ok.set_sensitive(stage != Stage::Waiting);

        self.ok.set_label(match stage {
            Stage::Stopped => "Try again",
            _ => "Authenticate",
        });
    }

    /// The main button, or Enter: send the answer, or start over.
    fn confirm(self: &Rc<Self>) {
        match self.stage.get() {
            Stage::Waiting => {}
            Stage::Asking => self.answer(),
            Stage::Stopped => {
                self.say("", false);
                self.begin();
            }
        }
    }

    /// Give the helper what the user typed.
    fn answer(&self) {
        let typed = if self.secret.is_visible() {
            self.secret.text()
        } else {
            self.plain.text()
        };

        if let Some(helper) = &*self.helper.borrow() {
            helper.respond(&typed);
        }

        self.secret.set_text("");
        self.plain.set_text("");
        self.answered.set(true);
        self.say("", false);
        self.set_stage(Stage::Waiting);
    }

    /// The user does not want to authenticate.
    fn dismiss(self: &Rc<Self>) {
        (self.done)(Outcome::Cancelled);
    }
}
