//! The Sleep button in a corner of the lock screen: puts the machine to
//! sleep without unlocking it first. Sleep only: unlike a reboot or a power
//! off, it costs whoever is logged in nothing, so anybody may press it.

use crate::Shared;
use glue_services::power::{self, Power};
use gtk::prelude::*;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long after a press further presses are ignored: a double click, or
/// the button of another monitor, would ask logind for a sleep while it is
/// already on its way to one, which it refuses.
const SETTLE: Duration = Duration::from_secs(3);

/// Ask logind to suspend, and say so on the lock screen when it will not.
fn suspend(shared: &Rc<Shared>) {
    let now = Instant::now();
    let last = shared.slept.get();

    if last.is_some_and(|last| now.duration_since(last) < SETTLE) {
        return;
    }

    shared.slept.set(Some(now));
    let shared = shared.clone();

    glue_services::util::spawn(async move {
        // Not interactive: polkit's question would be asked under the lock
        // screen, where nobody can answer it.
        if let Err(e) = power::ask(Power::Suspend, false).await {
            log::error!("sleep: logind refused to suspend: {e}");
            shared.auth.complain("The computer would not go to sleep");
        }
    });
}

/// Build the button. It never takes the keyboard focus, which stays with
/// the password field: no key typed for the password can press it.
pub fn button(shared: &Rc<Shared>) -> gtk::Button {
    let icon = gtk::Image::from_icon_name("weather-clear-night-symbolic");

    // No tooltip can explain the icon (a lock surface opens no popups), so
    // the button says what it does.
    let label = gtk::Label::new(Some("Sleep"));

    let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    content.append(&icon);
    content.append(&label);
    let button = gtk::Button::new();
    button.set_child(Some(&content));
    button.add_css_class("lock-sleep");
    button.set_focusable(false);
    button.set_focus_on_click(false);
    button.set_halign(gtk::Align::End);
    button.set_valign(gtk::Align::End);
    let shared = shared.clone();
    button.connect_clicked(move |_| suspend(&shared));
    button
}
