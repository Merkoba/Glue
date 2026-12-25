//! The lock screen of one monitor: the ring that answers the typing of the
//! password in the middle, the media card at the bottom and the Sleep
//! button in a corner.
//!
//! The password is typed into an ordinary entry, which does the work of a
//! text field (keyboard layouts, dead keys, compose, pasting) but is not
//! shown; what shows is the ring (ring.rs).
//!
//! Nothing here may open a popup (menu, tooltip, emoji chooser): a lock
//! surface is all a locked session shows, so the few ways GTK has of
//! opening one by itself are closed off.

use crate::media::Media;
use crate::pam::Secret;
use crate::ring::Ring;
use crate::Shared;
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub struct View {
    pub window: gtk::ApplicationWindow,
    /// Where the password is typed; not shown.
    entry: gtk::Entry,
    ring: Rc<Ring>,
    status: gtk::Label,
    /// Characters in the entry before its last change.
    length: Cell<u16>,
    /// Where the pointer was last seen on this monitor.
    pointer: Cell<Option<(f64, f64)>>,
    /// Set while the entry is emptied to hand the password over, which is
    /// not the user erasing it.
    handing_over: Cell<bool>,
    shared: Rc<Shared>,
    _media: Option<Rc<Media>>,
}

/// Whether an event is one GTK answers with a popup of its own: the context
/// menu of the password field (right click, Menu, Shift+F10) and the emoji
/// chooser (Ctrl+. and Ctrl+;).
fn opens_popup(event: &gdk::Event) -> bool {
    if let Some(button) = event.downcast_ref::<gdk::ButtonEvent>() {
        return button.button() == gdk::BUTTON_SECONDARY;
    }

    let Some(key) = event.downcast_ref::<gdk::KeyEvent>() else {
        return false;
    };

    let modifiers = key.modifier_state();

    match key.keyval() {
        gdk::Key::Menu => true,
        gdk::Key::F10 => modifiers.contains(gdk::ModifierType::SHIFT_MASK),
        gdk::Key::period | gdk::Key::semicolon => {
            modifiers.contains(gdk::ModifierType::CONTROL_MASK)
        }
        _ => false,
    }
}

impl View {
    /// Build the lock screen for `monitor`, in a window that is not shown
    /// yet. Without a monitor it is the preview, an ordinary window.
    pub fn new(
        app: &gtk::Application,
        shared: &Rc<Shared>,
        monitor: Option<&gdk::Monitor>,
    ) -> Rc<View> {
        let window = gtk::ApplicationWindow::new(app);
        window.add_css_class("glue-lock");
        window.set_title(Some("glue-lock"));
        window.set_default_size(1280, 720);

        // A lock surface has no title bar to drag or close it by, and
        // nothing may close it: what ends it is the lock itself, which
        // destroys the window. Losing the surface any other way would leave
        // a locked monitor with nothing to unlock it on.
        if monitor.is_some() {
            window.set_decorated(false);
            window.set_deletable(false);
            window.connect_close_request(|_| glib::Propagation::Stop);
        }

        // The password, in the middle.
        let middle = gtk::Box::new(gtk::Orientation::Vertical, 0);
        middle.set_halign(gtk::Align::Center);
        middle.set_valign(gtk::Align::Center);

        // The entry lies under the ring's middle, see-through and out of
        // the pointer's reach: it only has the keyboard focus.
        let entry = gtk::Entry::new();
        entry.set_visibility(false);
        entry.set_input_purpose(gtk::InputPurpose::Password);
        entry.set_width_chars(1);
        entry.set_max_width_chars(1);
        entry.set_opacity(0.0);
        entry.set_can_target(false);
        entry.set_halign(gtk::Align::Center);
        entry.set_valign(gtk::Align::Center);

        let ring = Ring::new(&shared.cfg);
        let icon = gtk::Image::from_icon_name("system-lock-screen-symbolic");
        icon.add_css_class("lock-icon");
        icon.set_pixel_size(44);
        icon.set_can_target(false);
        icon.set_halign(gtk::Align::Center);
        icon.set_valign(gtk::Align::Center);
        let field = gtk::Overlay::new();
        field.set_child(Some(&ring.area));
        field.add_overlay(&entry);
        field.add_overlay(&icon);
        let status = gtk::Label::new(None);
        status.add_css_class("lock-status");
        middle.append(&field);
        middle.append(&status);

        // The center box keeps the middle in the middle whatever is under it.
        let content = gtk::CenterBox::new();
        content.set_orientation(gtk::Orientation::Vertical);
        content.set_center_widget(Some(&middle));
        let media = shared.mpris.as_ref().map(|mpris| Media::new(shared, mpris));

        if let Some(media) = &media {
            content.set_end_widget(Some(&media.root));
        }

        // All of it lies over the frosted wallpaper, if there is one.
        let overlay = gtk::Overlay::new();
        let texture = shared.backdrop.as_ref().and_then(|b| b.texture(monitor));

        if let Some(texture) = texture {
            let picture = gtk::Picture::for_paintable(&texture);
            picture.set_content_fit(gtk::ContentFit::Cover);

            // The monitor decides the size, not the image.
            picture.set_can_shrink(true);

            overlay.set_child(Some(&picture));
        }

        overlay.add_overlay(&content);

        if shared.cfg.lock.sleep_button {
            overlay.add_overlay(&crate::sleep::button(shared));
        }

        window.set_child(Some(&overlay));

        let view = Rc::new(View {
            window,
            entry,
            ring,
            status,
            length: Cell::new(0),
            pointer: Cell::new(None),
            handing_over: Cell::new(false),
            shared: shared.clone(),
            _media: media,
        });

        view.connect();
        view.update_status();

        // Typing goes to the password field from the start. Not with
        // `grab_focus`, here or anywhere: that one also selects what is in
        // the field, and the next key typed would replace it.
        view.entry.grab_focus_without_selecting();

        view
    }

    /// Wire up the keyboard, the password field and what the view follows.
    fn connect(self: &Rc<Self>) {
        // Seen before the widgets see them, so that what would open a popup
        // never reaches the widget that would open it.
        let guard = gtk::EventControllerLegacy::new();
        guard.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);

        guard.connect_event(move |_, event| {
            if let Some(view) = weak.upgrade() {
                view.note_activity(event);
            }

            if opens_popup(event) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });

        self.window.add_controller(guard);

        // Escape empties the password field.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);

        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(view) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };

            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }

            view.entry.set_text("");
            glib::Propagation::Stop
        });

        self.window.add_controller(keys);
        let weak = Rc::downgrade(self);

        self.entry.connect_activate(move |_| {
            if let Some(view) = weak.upgrade() {
                view.submit();
            }
        });

        let weak = Rc::downgrade(self);

        self.entry.connect_changed(move |_| {
            if let Some(view) = weak.upgrade() {
                view.text_changed();
            }
        });

        self.shared
            .auth
            .changed
            .connect_weak(self, |view| view.update_status());

        // Caps Lock is the usual reason for a right password to be wrong.
        let keyboard = RootExt::display(&self.window)
            .default_seat()
            .and_then(|seat| seat.keyboard());

        if let Some(keyboard) = keyboard {
            let weak = Rc::downgrade(self);

            keyboard.connect_caps_lock_state_notify(move |_| {
                if let Some(view) = weak.upgrade() {
                    view.update_status();
                }
            });
        }

        // The window keeps the view alive until it is destroyed, which is
        // when the screen is unlocked or its monitor is gone.
        let keep = RefCell::new(Some(self.clone()));

        self.window.connect_destroy(move |_| {
            keep.borrow_mut().take();
        });
    }

    /// Tell the unlocking when an event shows that somebody is there: it
    /// asks for the security key only then.
    fn note_activity(&self, event: &gdk::Event) {
        let there = match event.event_type() {
            gdk::EventType::KeyPress | gdk::EventType::ButtonPress | gdk::EventType::TouchBegin => {
                true
            }
            // The pointer is also reported where it already lies when the
            // lock screen comes up under it: only a change is a movement.
            gdk::EventType::MotionNotify => {
                let now = event.position();
                let before = self.pointer.replace(now);
                before.is_some() && now.is_some() && before != now
            }
            _ => false,
        };

        if there {
            self.shared.auth.activity();
        }
    }

    /// Hand what was typed to be checked, and take it out of the field.
    fn submit(&self) {
        // One check at a time, and PAM takes seconds over a wrong password:
        // what is typed and entered meanwhile (the right one, usually) stays
        // in the field for the next Enter, instead of being thrown away
        // unchecked without a word.
        if self.shared.auth.checking() {
            return;
        }

        // The copy of the text made here is freed without being wiped; the
        // field's own buffer and the `Secret` do wipe theirs.
        let Some(password) = Secret::new(&self.entry.text()) else {
            return;
        };

        self.handing_over.set(true);
        self.entry.set_text("");
        self.handing_over.set(false);
        self.shared.auth.submit(password);
    }

    /// The password in the entry changed: have the ring answer the key.
    fn text_changed(&self) {
        let length = self.entry.text_length();
        let before = self.length.replace(length);

        // Typing again takes the complaint about the last attempt away.
        self.shared.auth.clear_message();

        if self.handing_over.get() {
            return;
        }

        if length > before {
            self.ring.typed();
        } else if length == 0 && before > 1 {
            self.ring.cleared();
        } else if length < before {
            self.ring.erased();
        }
    }

    /// Whether Caps Lock is on.
    fn caps_lock(&self) -> bool {
        RootExt::display(&self.window)
            .default_seat()
            .and_then(|seat| seat.keyboard())
            .is_some_and(|keyboard| keyboard.is_caps_locked())
    }

    /// Show where unlocking stands: checking, failed, waiting for the key,
    /// or nothing to say.
    fn update_status(&self) {
        let auth = &self.shared.auth;
        let checking = auth.checking();
        let failure = auth.message();
        let hint = auth.hint();
        let failed = !checking && !failure.is_empty();

        // A check shows on the ring, and needs no words.
        let text = if checking {
            ""
        } else if failed {
            failure.as_str()
        } else if self.caps_lock() {
            "Caps Lock is on"
        } else {
            hint.as_str()
        };

        self.status.set_text(text);

        if failed {
            self.status.add_css_class("error");
        } else {
            self.status.remove_css_class("error");
        }

        let was_checking = !self.entry.get_sensitive();
        self.entry.set_sensitive(!checking);

        // The field lost the focus when it went insensitive for the check;
        // give it back once, when the check is over. This also runs while
        // the user types (a failure cleared, Caps Lock), and must leave the
        // field alone then.
        if was_checking && !checking {
            self.entry.grab_focus_without_selecting();
        }

        self.ring.set_verifying(checking);

        if was_checking && failed {
            self.ring.wrong();
        }
    }
}
