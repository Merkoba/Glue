//! Brightness of the built-in screen, on the displays page: a slider over the
//! backlight the kernel lists, there on a machine that has one only. Unlike
//! every other setting this is not a value of config.toml but how the screen
//! is right now. It is read from /sys/class/backlight and set by running
//! `brightnessctl`, the program the default brightness keys run: it asks
//! logind where the files are not writable, and the slider moves on the same
//! curve as the keys.

use crate::displays::line;
use crate::rows::wheel_scrolls_page;
use gtk::gio;
use gtk::prelude::*;
use std::cell::Cell;
use std::ffi::OsStr;
use std::fs;
use std::path::PathBuf;
use std::rc::{Rc, Weak};

/// Where the kernel lists the backlights.
const BACKLIGHTS: &str = "/sys/class/backlight";

/// The curve of the slider: the exponent `brightnessctl --exponent` uses when
/// it is given none, which is how the default keys run it. Even steps of a
/// percentage then look even, where the raw level would have nearly all of
/// what the eye sees at its low end.
const EXPONENT: f64 = 4.0;

/// The lowest percentage on offer. The level itself stops at 1
/// (`--min-value`): 0 is a black screen on some panels.
const MIN_PERCENT: f64 = 1.0;

const SLIDER_WIDTH: i32 = 300;

/// A backlight of the machine.
struct Backlight {
    name: String,
    dir: PathBuf,
    /// The highest level it takes; never 0.
    max: u64,
}

/// The number a file of sysfs holds.
fn read_number(path: PathBuf) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

impl Backlight {
    /// The backlight to show: the first by name, which is one of the panel
    /// whichever it is (a machine that lists two has two ways to the same
    /// panel).
    fn find() -> Option<Backlight> {
        let mut names: Vec<String> = fs::read_dir(BACKLIGHTS)
            .ok()?
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();

        names.sort();

        names.into_iter().find_map(|name| {
            let dir = PathBuf::from(BACKLIGHTS).join(&name);
            let max = read_number(dir.join("max_brightness")).filter(|max| *max > 0)?;
            Some(Backlight { name, dir, max })
        })
    }

    /// The level it is asked to be at.
    fn level(&self) -> Option<u64> {
        read_number(self.dir.join("brightness"))
    }

    /// A level as the percentage the slider shows, on the curve of
    /// `brightnessctl --exponent`.
    fn percent(&self, level: u64) -> f64 {
        let part = (level as f64 / self.max as f64).clamp(0.0, 1.0);
        part.powf(1.0 / EXPONENT) * 100.0
    }
}

pub struct Brightness {
    /// The group itself, for what its slider does.
    me: Weak<Brightness>,
    pub widget: gtk::Box,
    backlight: Backlight,
    scale: gtk::Scale,
    /// What went wrong setting the brightness; shown while it holds.
    problem: gtk::Label,
    /// The level the slider was last brought in line with. Another one in
    /// sysfs was set elsewhere (the keys), and moves the slider.
    seen: Cell<Option<u64>>,
    /// The slider is being moved to what sysfs says, which is not a wish.
    syncing: Cell<bool>,
    /// A `brightnessctl` is running.
    busy: Cell<bool>,
    /// The percentage asked for while one was running, to set after it.
    pending: Cell<Option<u32>>,
}

impl Brightness {
    /// The group, or none on a machine without a backlight.
    pub fn new() -> Option<Rc<Brightness>> {
        let backlight = Backlight::find()?;
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, MIN_PERCENT, 100.0, 1.0);
        scale.set_size_request(SLIDER_WIDTH, -1);
        scale.set_draw_value(true);
        scale.set_digits(0);
        scale.set_value_pos(gtk::PositionType::Left);
        wheel_scrolls_page(&scale);
        let title = gtk::Label::new(Some("Brightness"));
        title.add_css_class("group-title");
        title.set_xalign(0.0);
        let hint = format!("Backlight {}", backlight.name);
        let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        card.add_css_class("card");
        card.append(&line("Built-in screen", &hint, &scale));
        let problem = gtk::Label::new(None);
        problem.add_css_class("brightness-problem");
        problem.set_xalign(0.0);
        problem.set_wrap(true);
        problem.set_visible(false);
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.add_css_class("group");
        widget.append(&title);
        widget.append(&card);
        widget.append(&problem);

        let group = Rc::new_cyclic(|me| Brightness {
            me: me.clone(),
            widget,
            backlight,
            scale,
            problem,
            seen: Cell::new(None),
            syncing: Cell::new(false),
            busy: Cell::new(false),
            pending: Cell::new(None),
        });

        group.sync();
        let weak = Rc::downgrade(&group);

        group.scale.connect_value_changed(move |scale| {
            let Some(group) = weak.upgrade() else {
                return;
            };

            if !group.syncing.get() {
                group.ask(scale.value().round() as u32);
            }
        });

        Some(group)
    }

    /// Bring the slider in line with the backlight when its level was
    /// changed elsewhere. Not while the slider itself is setting it: the
    /// level read then is one it is about to replace.
    pub fn sync(&self) {
        if self.busy.get() {
            return;
        }

        let Some(level) = self.backlight.level() else {
            return;
        };

        if self.seen.get() == Some(level) {
            return;
        }

        self.seen.set(Some(level));
        self.syncing.set(true);
        self.scale.set_value(self.backlight.percent(level));
        self.syncing.set(false);
    }

    /// Set the brightness to `percent`, after the change that is under way
    /// if there is one. One `brightnessctl` at a time: a drag asks for many
    /// levels, and two running at once could end on the older one.
    fn ask(&self, percent: u32) {
        if self.busy.get() {
            self.pending.set(Some(percent));
        } else {
            self.run(percent);
        }
    }

    /// Run `brightnessctl` for `percent`.
    fn run(&self, percent: u32) {
        let value = format!("{percent}%");

        let args = [
            "brightnessctl",
            "--quiet",
            "--exponent",
            "--min-value",
            "--class=backlight",
            "--device",
            &self.backlight.name,
            "set",
            &value,
        ]
        .map(OsStr::new);

        let silent = gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE;

        let child = match gio::Subprocess::newv(&args, silent) {
            Ok(child) => child,
            Err(e) => {
                log::warn!("brightness: brightnessctl did not start: {e}");
                self.pending.set(None);
                // The next look at the backlight puts the slider back.
                self.seen.set(None);
                self.say("Setting the brightness takes brightnessctl, which could not be run.");
                return;
            }
        };

        self.busy.set(true);
        let weak = self.me.clone();

        // Fails for an exit status that is not 0 as well.
        child.wait_check_async(gio::Cancellable::NONE, move |result| {
            if let Some(group) = weak.upgrade() {
                group.done(result.map_err(|e| e.to_string()));
            }
        });
    }

    /// A `brightnessctl` is through.
    fn done(&self, result: Result<(), String>) {
        self.busy.set(false);

        match result {
            Ok(()) => self.problem.set_visible(false),
            Err(e) => {
                log::warn!("brightness: brightnessctl failed: {e}");
                self.say("brightnessctl could not set the brightness.");
            }
        }

        if let Some(percent) = self.pending.take() {
            self.run(percent);
            return;
        }

        // The level it came to is the slider's own doing: it is not moved to
        // it, which on a backlight of few levels would pull it from where it
        // was just put. After a failure the slider goes back to what holds.
        if self.problem.is_visible() {
            self.seen.set(None);
            self.sync();
        } else {
            self.seen.set(self.backlight.level());
        }
    }

    /// Show what went wrong under the slider.
    fn say(&self, text: &str) {
        self.problem.set_text(text);
        self.problem.set_visible(true);
    }
}
