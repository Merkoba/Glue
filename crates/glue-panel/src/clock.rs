//! The clock module: shows no time on the panel itself but the volume
//! (modules.rs), or an icon when there is none. A right click shows the
//! desktop. A click opens the main menu (the "more" popup in the code, with
//! the `more-` classes): the date and the time, live down to the second, which open
//! the calendar; two rows of icons on either side of them for what has no
//! place of its own on the panel (the launcher, the clipboard history,
//! showing the desktop, the settings, the mixer and the lock; the files, the
//! terminal, the screenshot, the system and network monitors and the About
//! window); the notification history; and at the bottom the way
//! out (lock, log out, sleep, reboot, shut down).

use crate::notify_view::History;
use crate::ui::{self, Indicator};
use crate::{about, modules, util, Hub};
use glue_common::process;
use glue_services::power::{self, Power};
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

/// What a click on the date and time runs; a binding with the action
/// `spawn glue-calendar` does the same and is named in their tooltip.
const CALENDAR_COMMAND: &str = "glue-calendar";

/// What the settings button runs; a binding with the action
/// `spawn glue-settings` does the same and is named in its tooltip.
const SETTINGS_COMMAND: &str = "glue-settings";

/// How long after its button the screenshot command runs: the popup is
/// closing then, and must not be in the picture.
const SCREENSHOT_DELAY: Duration = Duration::from_millis(250);

/// What "Lock" in the exit row runs; a binding with the action
/// `spawn glue-lock` does the same and is named in its tooltip.
const LOCK_COMMAND: &str = "glue-lock";

// English names, to go with the English ordinal suffix of the day.
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

struct Clock {
    popover: gtk::Popover,
    time: gtk::Label,
    date: gtk::Label,
    /// Only there when the panel shows the notifications.
    history: Option<Rc<History>>,
    /// The pending update, only set while the popup is open. Cleared by the
    /// timer itself when it fires, so a source is never removed twice.
    timer: Cell<Option<glib::SourceId>>,
}

/// The clock indicator for the right side of the panel, which is also where
/// the volume is shown and changed.
pub fn clock(hub: &Rc<Hub>) -> gtk::Widget {
    let with_history = hub.cfg.notifications.enabled;
    let ind = Indicator::new(true);
    ind.button.add_css_class("clock");
    ind.label.set_visible(false);
    let with_volume = modules::show_volume(hub, &ind);

    // The volume is what stands for the module on the panel; the icon only
    // takes its place when there is none, so that the popup stays reachable.
    ind.icon.set_visible(!with_volume);

    ind.icon.set_icon_name(Some(ui::pick_icon(&[
        "preferences-system-time-symbolic",
        "clock-symbolic",
        "appointment-soon-symbolic",
        "x-office-calendar-symbolic",
        "preferences-system-time",
    ])));

    let popover = ui::fixed_popover(&ind.button, "glue-applet");
    let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let time = gtk::Label::new(None);
    time.add_css_class("clock-time");
    let date = gtk::Label::new(None);
    date.add_css_class("clock-date");
    let now = gtk::Box::new(gtk::Orientation::Vertical, 4);
    now.append(&time);
    now.append(&date);

    // The date and time are the way to the calendar: a program of its own;
    // one that is already up comes to the front.
    let calendar = popup_button(
        &popover,
        &now,
        &hint(hub, "Calendar", &format!("spawn {CALENDAR_COMMAND}")),
        || process::spawn_shell(CALENDAR_COMMAND),
    );

    calendar.add_css_class("clock-now");

    // Two rows of icons on either side of them, each icon only when there
    // is something behind it. Left what glue does itself: the launcher, the
    // clipboard history and showing the desktop, below them the settings,
    // the mixer and the lock. Right the tools: the files, the terminal and
    // the screenshot, below them what there is to look up: the system and
    // network monitors and, last of all, what there is to know about glue.
    let (left, [left_top, left_bottom]) = corner_rows(gtk::Align::Start);
    let (right, [right_top, right_bottom]) = corner_rows(gtk::Align::End);

    let icons = [
        "view-app-grid-symbolic",
        "view-grid-symbolic",
        "applications-all-symbolic",
        "applications-other-symbolic",
        "system-search-symbolic",
    ];

    let tooltip = hint(hub, "Launcher", "launcher");
    let wm = hub.wm.clone();

    // By way of gluewm, like the key binding: the launcher comes up once
    // the popup is out of its way.
    left_top.append(&corner(&popover, &icons, &tooltip, move || {
        wm.action("launcher", None)
    }));

    if hub.cfg.clipboard.enabled {
        let icons = ["edit-paste-symbolic", "edit-copy-symbolic", "edit-paste"];
        let tooltip = hint(hub, "Clipboard history", "clipboard");
        let wm = hub.wm.clone();

        // By way of gluewm as well, for the same reason.
        left_top.append(&corner(&popover, &icons, &tooltip, move || {
            wm.action("clipboard", None)
        }));
    }

    let icons = [
        "user-desktop-symbolic",
        "desktop-symbolic",
        "view-restore-symbolic",
        "user-desktop",
    ];

    let tooltip = hint(hub, "Show desktop", "show-desktop");
    let wm = hub.wm.clone();

    left_top.append(&corner(&popover, &icons, &tooltip, move || {
        wm.action("show-desktop", None)
    }));

    let icons = [
        "preferences-system-symbolic",
        "emblem-system-symbolic",
        "applications-system-symbolic",
        "preferences-system",
    ];

    let tooltip = hint(hub, "Settings", &format!("spawn {SETTINGS_COMMAND}"));

    left_bottom.append(&corner(&popover, &icons, &tooltip, || {
        process::spawn_shell(SETTINGS_COMMAND)
    }));

    let mixer = hub.cfg.panel.mixer_command.trim().to_string();

    if !mixer.is_empty() {
        let icons = [
            "multimedia-volume-control-symbolic",
            "audio-volume-high-symbolic",
            "audio-card-symbolic",
            "multimedia-volume-control",
        ];

        let tooltip = hint(hub, "Mixer", &format!("spawn {mixer}"));

        left_bottom.append(&corner(&popover, &icons, &tooltip, move || {
            process::spawn_shell(&mixer)
        }));
    }

    let icons = [
        "system-lock-screen-symbolic",
        "lock-symbolic",
        "changes-prevent-symbolic",
        "system-lock-screen",
    ];

    let tooltip = hint(hub, "Lock the screen", &format!("spawn {LOCK_COMMAND}"));

    left_bottom.append(&corner(&popover, &icons, &tooltip, || {
        process::spawn_shell(LOCK_COMMAND)
    }));

    let icons = [
        "system-file-manager-symbolic",
        "folder-symbolic",
        "user-home-symbolic",
        "system-file-manager",
    ];

    // The home folder, in whatever file manager is the default.
    right_top.append(&corner(&popover, &icons, "Files", || {
        util::open_folder(&glib::home_dir())
    }));

    // The terminal is the program at the front of the launcher's command
    // for terminal programs ("alacritty -e" -> "alacritty").
    let terminal = hub.cfg.launcher.terminal.split_whitespace().next();

    if let Some(terminal) = terminal.map(str::to_string) {
        let icons = [
            "utilities-terminal-symbolic",
            "terminal-symbolic",
            "utilities-terminal",
        ];

        let tooltip = hint(hub, "Terminal", &format!("spawn {terminal}"));

        right_top.append(&corner(&popover, &icons, &tooltip, move || {
            process::spawn_shell(&terminal)
        }));
    }

    let screenshot = hub.cfg.panel.screenshot_command.trim().to_string();

    if !screenshot.is_empty() {
        let icons = [
            "camera-photo-symbolic",
            "applets-screenshooter-symbolic",
            "screenshooter-symbolic",
            "camera-symbolic",
            "camera-photo",
        ];

        let tooltip = hint(hub, "Screenshot", &format!("spawn {screenshot}"));

        // A moment later, for the popup to be off the screen by the time
        // the picture is taken.
        right_top.append(&corner(&popover, &icons, &tooltip, move || {
            let screenshot = screenshot.clone();

            glib::timeout_add_local_once(SCREENSHOT_DELAY, move || {
                process::spawn_shell(&screenshot)
            });
        }));
    }

    let monitor = hub.cfg.panel.monitor_command.trim().to_string();

    if !monitor.is_empty() {
        let icons = [
            "utilities-system-monitor-symbolic",
            "org.gnome.SystemMonitor-symbolic",
            "computer-symbolic",
            "utilities-system-monitor",
        ];

        let tooltip = hint(hub, "System monitor", &format!("spawn {monitor}"));

        right_bottom.append(&corner(&popover, &icons, &tooltip, move || {
            process::spawn_shell(&monitor)
        }));
    }

    let network = hub.cfg.panel.network_command.trim().to_string();

    if !network.is_empty() {
        let icons = [
            "globe-symbolic",
            "web-browser-symbolic",
            "applications-internet-symbolic",
            "emblem-web-symbolic",
            "network-workgroup-symbolic",
            "applications-internet",
        ];

        let tooltip = hint(hub, "Network monitor", &format!("spawn {network}"));

        right_bottom.append(&corner(&popover, &icons, &tooltip, move || {
            process::spawn_shell(&network)
        }));
    }

    let icons = [
        "help-about-symbolic",
        "dialog-information-symbolic",
        "help-about",
    ];

    let about_hub = hub.clone();

    right_bottom.append(&corner(&popover, &icons, "About Glue", move || {
        about::show(&about_hub)
    }));

    // The date and time stay in the middle however many buttons there are
    // on either side.
    let head = gtk::CenterBox::new();
    head.add_css_class("more-head");
    head.set_start_widget(Some(&left));
    head.set_center_widget(Some(&calendar));
    head.set_end_widget(Some(&right));
    content.append(&head);
    let history = with_history.then(|| History::new(&hub.notify, &hub.wm));

    // Kept to a few words, so that it never wraps onto a second line; what
    // the wheel and the other buttons do is in the README.
    ind.button.set_tooltip_text(Some("Date, time and more"));

    if let Some(history) = &history {
        content.append(&history.widget);

        // Weak, as the entries inside the popup hold on to this handler.
        let weak = popover.downgrade();

        history.chosen.connect(move || {
            if let Some(popover) = weak.upgrade() {
                ui::popdown_now(&popover);
            }
        });
    }

    content.append(&exit_row(hub, &popover));
    popover.set_child(Some(&content));

    let clock = Rc::new(Clock {
        popover: popover.clone(),
        time,
        date,
        history,
        timer: Cell::new(None),
    });

    let weak = Rc::downgrade(&clock);

    popover.connect_show(move |_| {
        if let Some(clock) = weak.upgrade() {
            clock.stop();
            clock.tick();
            clock.show_history(true);
        }
    });

    // The history is only kept current while somebody can see it.
    hub.notify.changed.connect_weak(&clock, |clock| {
        if clock.popover.is_visible() {
            clock.show_history(false);
        }
    });

    let weak = Rc::downgrade(&clock);

    // Nothing runs while the popup is closed: no timer, no time lookups.
    popover.connect_closed(move |_| {
        if let Some(clock) = weak.upgrade() {
            clock.stop();
        }
    });

    let secondary = gtk::GestureClick::new();
    secondary.set_button(gdk::BUTTON_SECONDARY);
    let wm = hub.wm.clone();
    let weak = ind.button.downgrade();

    // A right click shows the desktop. Clicks inside the open popup bubble
    // up to the button it hangs on, so only while it is closed.
    secondary.connect_pressed(move |gesture, _, _, _| {
        if weak.upgrade().is_some_and(|b| !ui::popup_open(&b)) {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            wm.action("show-desktop", None);
        }
    });

    ind.button.add_controller(secondary);

    // The click handler owns the clock; the popup only refers back weakly.
    ind.button.connect_clicked(move |_| clock.popover.popup());

    ind.button.upcast()
}

/// The keys bound to an action, as config.toml spells them; empty when
/// there is no such binding.
fn keys_for<'a>(hub: &'a Hub, wanted: &str) -> &'a str {
    hub.cfg
        .bindings
        .iter()
        .find(|(_, action)| action.trim() == wanted)
        .map_or("", |(keys, _)| keys.as_str())
}

/// What a button of the popup says it does: `name`, and the keys bound to
/// `action` when there are any, as "Calendar (Super+c)".
fn hint(hub: &Hub, name: &str, action: &str) -> String {
    match keys_for(hub, action) {
        "" => name.to_string(),
        keys => format!("{name} ({keys})"),
    }
}

/// A flat button around `child` for the popup: a click closes `popover` and
/// runs `run`.
fn popup_button(
    popover: &gtk::Popover,
    child: &impl IsA<gtk::Widget>,
    tooltip: &str,
    run: impl Fn() + 'static,
) -> gtk::Button {
    let button = gtk::Button::new();
    button.set_child(Some(child));
    button.add_css_class("flat");
    button.set_tooltip_text(Some(tooltip));

    // Weak, as the button is inside the popup.
    let weak = popover.downgrade();

    button.connect_clicked(move |_| {
        if let Some(popover) = weak.upgrade() {
            popover.popdown();
        }

        run();
    });

    button
}

/// The icons on one side of the date and time: two rows, top and bottom,
/// which keep to the outer edge of the popup (`align`) when one of them has
/// fewer buttons than the other.
fn corner_rows(align: gtk::Align) -> (gtk::Box, [gtk::Box; 2]) {
    let block = gtk::Box::new(gtk::Orientation::Vertical, 4);
    block.set_valign(gtk::Align::Center);

    let rows = [(); 2].map(|()| {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.set_halign(align);
        block.append(&row);
        row
    });

    (block, rows)
}

/// An icon button for one of the rows next to the date and time.
fn corner(
    popover: &gtk::Popover,
    icons: &[&'static str],
    tooltip: &str,
    run: impl Fn() + 'static,
) -> gtk::Button {
    let image = gtk::Image::from_icon_name(ui::pick_icon(icons));
    image.set_pixel_size(22);
    let button = popup_button(popover, &image, tooltip, run);
    button.add_css_class("row-extra");
    button.add_css_class("more-corner");
    button.set_valign(gtk::Align::Start);
    button
}

/// Names of the two faces of the exit row.
const EXIT_CLOSED: &str = "closed";
const EXIT_OPEN: &str = "open";

/// The bottom row of the popup: "Exit", which a click turns into the ways
/// out. Two steps, so that no single stray click ends anything; it is back
/// to "Exit" the next time the popup opens.
fn exit_row(hub: &Rc<Hub>, popover: &gtk::Popover) -> gtk::Stack {
    let stack = gtk::Stack::new();
    stack.add_css_class("exit-row");
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.set_transition_duration(120);
    let toggle = gtk::Button::with_label("Exit");
    toggle.add_css_class("flat");
    toggle.add_css_class("exit-toggle");
    toggle.set_tooltip_text(Some("Lock, log out, sleep, reboot or shut down"));
    stack.add_named(&toggle, Some(EXIT_CLOSED));
    let options = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    options.set_homogeneous(true);
    let wm = hub.wm.clone();
    let lock = hint(hub, "Lock the screen", &format!("spawn {LOCK_COMMAND}"));
    let logout = hint(hub, "End the session", "exit");

    // From the mildest to the most final. The lock screen is a program of
    // its own and ending the session is gluewm's to do, as with their key
    // bindings; the rest is asked of logind, and a suspend locks the screen
    // on its way (sleep.rs).
    options.append(&exit_option(popover, "Lock", &lock, || {
        process::spawn_shell(LOCK_COMMAND)
    }));

    options.append(&exit_option(popover, "Log out", &logout, move || {
        wm.action("exit", None)
    }));

    options.append(&exit_option(
        popover,
        "Sleep",
        "Suspend, to wake up where you left",
        || power::request(Power::Suspend),
    ));

    options.append(&exit_option(
        popover,
        "Reboot",
        "Restart the computer",
        || power::request(Power::Reboot),
    ));

    options.append(&exit_option(
        popover,
        "Shut down",
        "Turn the computer off",
        || power::request(Power::Off),
    ));

    stack.add_named(&options, Some(EXIT_OPEN));

    // Weak, as the button is inside the stack.
    let weak = stack.downgrade();

    toggle.connect_clicked(move |_| {
        if let Some(stack) = weak.upgrade() {
            stack.set_visible_child_name(EXIT_OPEN);
        }
    });

    let weak = stack.downgrade();

    // Before it is seen again, without the fade.
    popover.connect_show(move |_| {
        if let Some(stack) = weak.upgrade() {
            stack.set_visible_child_full(EXIT_CLOSED, gtk::StackTransitionType::None);
        }
    });

    stack
}

/// One of the ways out in the exit row: a click closes `popover` and runs
/// `run`.
fn exit_option(
    popover: &gtk::Popover,
    name: &str,
    tooltip: &str,
    run: impl Fn() + 'static,
) -> gtk::Button {
    let button = popup_button(popover, &gtk::Label::new(Some(name)), tooltip, run);
    button.add_css_class("exit-option");
    button
}

impl Clock {
    /// Bring the notification history up to date; from scratch if `fresh`.
    fn show_history(&self, fresh: bool) {
        if let Some(history) = &self.history {
            history.refresh(fresh);
        }
    }

    /// Cancel the pending update, if any.
    fn stop(&self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
    }

    /// Show the current date and time, then come back at the start of the
    /// next second. Runs from the popup opening until `stop`.
    fn tick(self: &Rc<Self>) {
        let wait_ms = match glib::DateTime::now_local() {
            Ok(now) => {
                self.time
                    .set_text(&format_time(now.hour(), now.minute(), now.second()));

                self.date
                    .set_text(&format_date(now.day_of_month(), now.month(), now.year()));

                // Aim just past the second boundary, so the display neither
                // drifts nor skips a second.
                (1_000_000 - now.microsecond().clamp(0, 999_999)) as u64 / 1000 + 5
            }
            Err(e) => {
                log::warn!("clock: cannot read the local time: {e}");
                1000
            }
        };

        let weak = Rc::downgrade(self);

        let timer = glib::timeout_add_local_once(Duration::from_millis(wait_ms), move || {
            let Some(clock) = weak.upgrade() else {
                return;
            };

            // This source is done; forget it so `stop` does not remove it.
            clock.timer.set(None);

            // Backstop in case the popup went away without a close signal.
            if clock.popover.is_visible() {
                clock.tick();
            }
        });

        self.timer.set(Some(timer));
    }
}

/// English ordinal suffix of a day of the month: 1st, 2nd, 3rd, 4th, 11th...
fn ordinal(day: i32) -> &'static str {
    match (day % 10, day % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    }
}

/// "26th October 2026". `month` is 1 to 12.
fn format_date(day: i32, month: i32, year: i32) -> String {
    let name = usize::try_from(month - 1)
        .ok()
        .and_then(|m| MONTHS.get(m))
        .copied()
        .unwrap_or("?");

    format!("{day}{} {name} {year}", ordinal(day))
}

/// Hour and suffix of a 24-hour time on the 12-hour clock: (1, "pm").
fn hour12(hour: i32) -> (i32, &'static str) {
    let suffix = if hour < 12 { "am" } else { "pm" };

    let hour12 = match hour % 12 {
        0 => 12,
        h => h,
    };

    (hour12, suffix)
}

/// "1:32:33 pm", from a 24-hour time.
fn format_time(hour: i32, minute: i32, second: i32) -> String {
    let (hour, suffix) = hour12(hour);
    format!("{hour}:{minute:02}:{second:02} {suffix}")
}

/// When something happened, for a reader at `now`: "1:32 pm" if that was
/// today, "25th October, 1:32 pm" otherwise.
pub fn format_stamp(then: &glib::DateTime, now: &glib::DateTime) -> String {
    let (hour, suffix) = hour12(then.hour());
    let time = format!("{hour}:{:02} {suffix}", then.minute());

    if then.ymd() == now.ymd() {
        return time;
    }

    let date = format_date(then.day_of_month(), then.month(), then.year());

    // Without the year, which is the last word.
    let day = date.rsplit_once(' ').map_or(date.as_str(), |(day, _)| day);

    format!("{day}, {time}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(format_date(26, 10, 2026), "26th October 2026");
        assert_eq!(format_date(1, 1, 2027), "1st January 2027");
        assert_eq!(format_date(2, 2, 2027), "2nd February 2027");
        assert_eq!(format_date(3, 3, 2027), "3rd March 2027");
        assert_eq!(format_date(11, 4, 2027), "11th April 2027");
        assert_eq!(format_date(12, 5, 2027), "12th May 2027");
        assert_eq!(format_date(13, 6, 2027), "13th June 2027");
        assert_eq!(format_date(21, 7, 2027), "21st July 2027");
        assert_eq!(format_date(22, 8, 2027), "22nd August 2027");
        assert_eq!(format_date(23, 12, 2027), "23rd December 2027");
        assert_eq!(format_date(31, 12, 2027), "31st December 2027");
    }

    #[test]
    fn stamps() {
        let at = |day, hour, minute| {
            let utc = glib::TimeZone::utc();
            glib::DateTime::new(&utc, 2026, 10, day, hour, minute, 0.0).unwrap()
        };

        let yesterday = format_stamp(&at(25, 0, 30), &at(26, 0, 0));
        assert_eq!(format_stamp(&at(26, 13, 5), &at(26, 23, 0)), "1:05 pm");
        assert_eq!(yesterday, "25th October, 12:30 am");
    }

    #[test]
    fn times() {
        assert_eq!(format_time(13, 32, 33), "1:32:33 pm");
        assert_eq!(format_time(0, 5, 9), "12:05:09 am");
        assert_eq!(format_time(12, 0, 0), "12:00:00 pm");
        assert_eq!(format_time(9, 59, 59), "9:59:59 am");
        assert_eq!(format_time(23, 59, 59), "11:59:59 pm");
    }
}
