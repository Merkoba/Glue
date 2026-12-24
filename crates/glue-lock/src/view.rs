//! The lock screen of one monitor: the time and the date, the password
//! field, and the media card at the bottom.
//!
//! Nothing here may open a popup (menu, tooltip, emoji chooser): a lock
//! surface is all a locked session shows, so the few ways GTK has of
//! opening one by itself are closed off.

use crate::media::Media;
use crate::pam::Secret;
use crate::Shared;
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::rc::Rc;

/// How the time is written when the configured way cannot be used.
const CLOCK_FALLBACK: &str = "%H:%M";

pub struct View {
    pub window: gtk::ApplicationWindow,
    clock: gtk::Label,
    date: gtk::Label,
    entry: gtk::Entry,
    status: gtk::Label,
    shared: Rc<Shared>,
    _media: Option<Rc<Media>>,
}

/// The current local time written by `pattern` (strftime notation), or by
/// `fallback` when the pattern is not one that can be used.
fn now_text(pattern: &str, fallback: &str) -> String {
    let Ok(now) = glib::DateTime::now_local() else {
        return String::new();
    };

    now.format(pattern)
        .or_else(|_| now.format(fallback))
        .map(|text| text.to_string())
        .unwrap_or_default()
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

        // The time, the date and the password, in the middle.
        let middle = gtk::Box::new(gtk::Orientation::Vertical, 0);
        middle.set_halign(gtk::Align::Center);
        middle.set_valign(gtk::Align::Center);
        let clock = gtk::Label::new(None);
        clock.add_css_class("lock-clock");
        let date = gtk::Label::new(None);
        date.add_css_class("lock-date");
        date.set_visible(!shared.cfg.lock.date.is_empty());

        // A plain entry with hidden text rather than a GtkPasswordEntry,
        // whose Caps Lock icon comes with a tooltip, which is a popup. The
        // status line says it instead.
        let entry = gtk::Entry::new();
        entry.add_css_class("lock-entry");
        entry.set_visibility(false);
        entry.set_input_purpose(gtk::InputPurpose::Password);
        entry.set_placeholder_text(Some("Password"));
        gtk::prelude::EntryExt::set_alignment(&entry, 0.5);
        entry.set_halign(gtk::Align::Center);
        entry.set_size_request(320, -1);

        let status = gtk::Label::new(None);
        status.add_css_class("lock-status");
        middle.append(&clock);
        middle.append(&date);
        middle.append(&entry);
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
        window.set_child(Some(&overlay));

        let view = Rc::new(View {
            window,
            clock,
            date,
            entry,
            status,
            shared: shared.clone(),
            _media: media,
        });

        view.connect();
        view.tick();
        view.update_status();
        view.entry.grab_focus();
        view
    }

    /// Wire up the keyboard, the password field and what the view follows.
    fn connect(self: &Rc<Self>) {
        // Seen before the widgets see them, so that what would open a popup
        // never reaches the widget that would open it.
        let guard = gtk::EventControllerLegacy::new();
        guard.set_propagation_phase(gtk::PropagationPhase::Capture);

        guard.connect_event(|_, event| {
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

        // Typing again takes the complaint about the last attempt away.
        let auth = self.shared.auth.clone();
        self.entry.connect_changed(move |_| auth.clear_message());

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

        // The clock, for as long as the view is there.
        let weak = Rc::downgrade(self);

        glib::timeout_add_seconds_local(1, move || match weak.upgrade() {
            Some(view) => {
                view.tick();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });

        // The window keeps the view alive until it is destroyed, which is
        // when the screen is unlocked or its monitor is gone.
        let keep = RefCell::new(Some(self.clone()));

        self.window.connect_destroy(move |_| {
            keep.borrow_mut().take();
        });
    }

    /// Show the current time and date.
    fn tick(&self) {
        let lock = &self.shared.cfg.lock;

        let pattern = if lock.clock.is_empty() {
            CLOCK_FALLBACK
        } else {
            &lock.clock
        };

        self.clock.set_text(&now_text(pattern, CLOCK_FALLBACK));

        if !lock.date.is_empty() {
            self.date.set_text(&now_text(&lock.date, "%x"));
        }
    }

    /// Hand what was typed to be checked, and take it out of the field.
    fn submit(&self) {
        // The copy of the text made here is freed without being wiped; the
        // field's own buffer and the `Secret` do wipe theirs.
        let Some(password) = Secret::new(&self.entry.text()) else {
            return;
        };

        self.entry.set_text("");
        self.shared.auth.submit(password);
    }

    /// Whether Caps Lock is on.
    fn caps_lock(&self) -> bool {
        RootExt::display(&self.window)
            .default_seat()
            .and_then(|seat| seat.keyboard())
            .is_some_and(|keyboard| keyboard.is_caps_locked())
    }

    /// Show where unlocking stands: checking, failed, or nothing to say.
    fn update_status(&self) {
        let auth = &self.shared.auth;
        let checking = auth.checking();
        let failure = auth.message();
        let failed = !checking && !failure.is_empty();

        let text = if checking {
            "Checking…"
        } else if failed {
            failure.as_str()
        } else if self.caps_lock() {
            "Caps Lock is on"
        } else {
            ""
        };

        self.status.set_text(text);

        for (widget, class) in [
            (self.status.upcast_ref::<gtk::Widget>(), "error"),
            (self.entry.upcast_ref::<gtk::Widget>(), "failed"),
        ] {
            if failed {
                widget.add_css_class(class);
            } else {
                widget.remove_css_class(class);
            }
        }

        self.entry.set_sensitive(!checking);

        // A field that was insensitive has lost the focus.
        if !checking {
            self.entry.grab_focus();
        }
    }
}
