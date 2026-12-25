//! Brightness of the monitors, on their cards of the displays page. A monitor
//! on a cable has no backlight the kernel knows of: it is asked itself, over
//! DDC/CI, by running `ddcutil` (which needs the i2c-dev kernel module and
//! /dev/i2c-* open to the user). Like the backlight's (brightness.rs) this is
//! not a value of config.toml but how the monitor is right now.
//!
//! The monitor is slow to answer, so everything asked of it waits in a queue
//! that runs one `ddcutil` at a time, off the main loop; of the levels a drag
//! asks for, only the last one waits.

use crate::displays::line;
use crate::rows::wheel_scrolls_page;
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::rc::{Rc, Weak};

const DDCUTIL: &str = "ddcutil";

/// The VCP feature that is the brightness, the way ddcutil takes it (hex).
const FEATURE: &str = "10";

/// The highest level until the monitor says which it is; what nearly every
/// monitor says.
const USUAL_MAX: u32 = 100;

const SLIDER_WIDTH: i32 = 300;

/// What a connector's monitor can be asked over.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Found {
    /// The i2c bus it answers on.
    Bus(u32),
    /// The i2c bus it is on, which this user may not open.
    Denied(u32),
}

/// The brightness of a monitor.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Level {
    current: u32,
    max: u32,
}

/// Something to run `ddcutil` for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Job {
    /// Which monitors there are, and on which buses.
    Detect,
    /// The brightness of the monitor on a bus.
    Get(u32),
    /// Set the brightness of the monitor on a bus.
    Set(u32, u32),
}

impl Job {
    /// The arguments of `ddcutil` for it. A bus given saves ddcutil looking
    /// for the monitors again, which takes seconds.
    fn args(self) -> Vec<String> {
        let args: Vec<&str> = match self {
            Job::Detect => vec!["detect", "--brief"],
            Job::Get(_) => vec!["--brief", "getvcp", FEATURE],
            // Without reading the level back: one more wait for the same.
            Job::Set(..) => vec!["--noverify", "setvcp", FEATURE],
        };

        let mut args: Vec<String> = args.into_iter().map(str::to_string).collect();

        if let Job::Get(bus) | Job::Set(bus, _) = self {
            args.insert(0, format!("--bus={bus}"));
        }

        if let Job::Set(_, level) = self {
            args.push(level.to_string());
        }

        args
    }
}

/// The name gluewm has for a connector ("DP-1") out of the one of the kernel
/// ("card1-DP-1").
fn connector_name(drm: &str) -> &str {
    match drm.split_once('-') {
        Some((card, name)) if card.starts_with("card") => name,
        _ => drm,
    }
}

/// Whether a connector is one of a built-in screen, which has a backlight
/// and is not asked over DDC/CI.
fn built_in(connector: &str) -> bool {
    ["eDP", "LVDS", "DSI"]
        .iter()
        .any(|kind| connector.starts_with(kind))
}

/// The line of a card that says why its monitor has no brightness to set.
fn unavailable(why: &str) -> gtk::Box {
    let nothing = gtk::Label::new(Some("Not available"));
    nothing.add_css_class("setting-hint");
    line("Brightness", why, &nothing)
}

/// Whether opening an i2c bus fails for want of permission.
fn denied(bus: u32) -> bool {
    let opened = OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("/dev/i2c-{bus}"));

    matches!(opened, Err(e) if e.kind() == ErrorKind::PermissionDenied)
}

/// What `ddcutil detect --brief` found, by connector. It prints a block per
/// monitor, its lines indented under "Display 1" where the monitor answers
/// and under "Invalid display" where it does not:
///
/// ```text
/// Display 1
///    I2C bus:          /dev/i2c-6
///    DRM connector:    card1-DP-1
/// ```
fn parse_detect(text: &str) -> HashMap<String, Found> {
    let mut found = HashMap::new();

    // Of the block being read: whether its monitor answers (none outside of
    // a block), its bus and its connector.
    let mut answers = None;
    let mut bus = None;
    let mut connector: Option<String> = None;

    // An empty line at the end closes the last block.
    for text in text.lines().chain([""]) {
        let indented = text.starts_with(char::is_whitespace);

        if indented {
            if let Some((key, value)) = text.trim().split_once(':') {
                match key {
                    "I2C bus" => {
                        let number = value.trim().strip_prefix("/dev/i2c-");
                        bus = number.and_then(|number| number.parse().ok());
                    }
                    "DRM connector" => connector = Some(connector_name(value.trim()).to_string()),
                    _ => {}
                }
            }

            continue;
        }

        if let (Some(answers), Some(bus), Some(connector)) = (answers, bus, connector.take()) {
            if answers {
                found.insert(connector, Found::Bus(bus));
            } else if denied(bus) {
                found.insert(connector, Found::Denied(bus));
            }
        }

        bus = None;
        connector = None;

        answers = if text.starts_with("Display") {
            Some(true)
        } else if text.starts_with("Invalid display") {
            Some(false)
        } else {
            None
        };
    }

    found
}

/// The level in what `ddcutil --brief getvcp 10` prints: "VCP 10 C 70 100",
/// the level and the highest one last.
fn parse_level(text: &str) -> Option<Level> {
    let mut words = text.split_whitespace();

    if (words.next()?, words.next()?, words.next()?) != ("VCP", FEATURE, "C") {
        return None;
    }

    let current = words.next()?.parse().ok()?;
    let max: u32 = words.next()?.parse().ok()?;

    (max > 0).then_some(Level { current, max })
}

pub struct Ddc {
    /// Itself, for what runs later.
    me: Weak<Ddc>,
    /// The monitors that can be asked, by connector.
    found: RefCell<HashMap<String, Found>>,
    /// The connectors the monitors were last looked for with; other ones
    /// have them looked for again.
    looked_for: RefCell<Option<Vec<String>>>,
    /// The brightness last known of the monitor on a bus.
    levels: RefCell<HashMap<u32, Level>>,
    /// The slider that is up for a bus.
    sliders: RefCell<HashMap<u32, glib::WeakRef<gtk::Scale>>>,
    /// What waits for the `ddcutil` that is running.
    queue: RefCell<VecDeque<Job>>,
    busy: Cell<bool>,
    /// A slider is being moved to what the monitor says, which is not a wish.
    syncing: Cell<bool>,
    /// `ddcutil` could not be run, and is not tried again.
    missing: Cell<bool>,
    /// Run when the monitors were looked for: the cards get other rows.
    on_found: Box<dyn Fn()>,
}

impl Ddc {
    pub fn new(on_found: impl Fn() + 'static) -> Rc<Ddc> {
        Rc::new_cyclic(|me| Ddc {
            me: me.clone(),
            found: RefCell::default(),
            looked_for: RefCell::default(),
            levels: RefCell::default(),
            sliders: RefCell::default(),
            queue: RefCell::default(),
            busy: Cell::new(false),
            syncing: Cell::new(false),
            missing: Cell::new(false),
            on_found: Box::new(on_found),
        })
    }

    /// Tell which connectors have a monitor that is on. The monitors are
    /// looked for when these are not the ones they were last looked for with.
    pub fn watch(&self, connectors: Vec<String>) {
        if self.looked_for.borrow().as_ref() == Some(&connectors) {
            return;
        }

        *self.looked_for.borrow_mut() = Some(connectors);

        // The buses known are those of the monitors there were: until they
        // are looked for again, a slider could set the brightness of
        // whatever monitor is on its bus now.
        self.found.borrow_mut().clear();
        self.levels.borrow_mut().clear();
        self.sliders.borrow_mut().clear();
        self.queue.borrow_mut().clear();

        self.push(Job::Detect);
    }

    /// Ask the monitors for their brightness again: it may have been set on
    /// the monitor itself since.
    pub fn reread(&self) {
        let buses: Vec<u32> = self
            .found
            .borrow()
            .values()
            .filter_map(|found| match found {
                Found::Bus(bus) => Some(*bus),
                Found::Denied(_) => None,
            })
            .collect();

        for bus in buses {
            self.push(Job::Get(bus));
        }
    }

    /// The line of a monitor's card for its brightness: a slider if the
    /// monitor on that connector can be asked for it, what is in the way
    /// where that is known, and none for a monitor that just does not answer.
    pub fn row(&self, connector: &str) -> Option<gtk::Box> {
        // Said on the card: nothing else tells why there is no slider.
        if self.missing.get() {
            let why = "Takes ddcutil, which could not be run: see the README";
            return (!built_in(connector)).then(|| unavailable(why));
        }

        let found = self.found.borrow().get(connector).copied()?;

        let bus = match found {
            Found::Bus(bus) => bus,
            Found::Denied(bus) => {
                let why = format!("/dev/i2c-{bus} may not be opened: see the README");
                return Some(unavailable(&why));
            }
        };

        let level = self.levels.borrow().get(&bus).copied();
        let max = level.map_or(USUAL_MAX, |level| level.max);
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, max as f64, 1.0);
        scale.set_size_request(SLIDER_WIDTH, -1);
        scale.set_draw_value(true);
        scale.set_digits(0);
        scale.set_value_pos(gtk::PositionType::Left);
        wheel_scrolls_page(&scale);

        // Until the monitor has said where it is, there is nothing to drag.
        match level {
            Some(level) => scale.set_value(level.current as f64),
            None => {
                scale.set_sensitive(false);
                self.push(Job::Get(bus));
            }
        }

        let weak = self.me.clone();

        scale.connect_value_changed(move |scale| {
            let Some(ddc) = weak.upgrade() else {
                return;
            };

            if !ddc.syncing.get() {
                ddc.push(Job::Set(bus, scale.value().round() as u32));
            }
        });

        self.sliders.borrow_mut().insert(bus, scale.downgrade());
        Some(line("Brightness", "Set on the monitor itself", &scale))
    }

    /// Put a job in the queue, unless one that waits already does it, and
    /// instead of the ones it makes pointless.
    fn push(&self, job: Job) {
        if self.missing.get() {
            return;
        }

        {
            let mut queue = self.queue.borrow_mut();

            let covered = match job {
                Job::Detect => queue.contains(&job),
                // A level that is about to be set is known then.
                Job::Get(bus) => queue
                    .iter()
                    .any(|waiting| matches!(waiting, Job::Get(b) | Job::Set(b, _) if *b == bus)),
                Job::Set(bus, _) => {
                    queue.retain(
                        |waiting| !matches!(waiting, Job::Get(b) | Job::Set(b, _) if *b == bus),
                    );

                    false
                }
            };

            if !covered {
                queue.push_back(job);
            }
        }

        self.pump();
    }

    /// Run the next job of the queue when no `ddcutil` is running.
    fn pump(&self) {
        if self.busy.get() {
            return;
        }

        let Some(job) = self.queue.borrow_mut().pop_front() else {
            return;
        };

        let mut args = vec![DDCUTIL.to_string()];
        args.extend(job.args());
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        let flags = gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE;

        let child = match gio::Subprocess::newv(&args, flags) {
            Ok(child) => child,
            Err(e) => {
                log::info!("ddc: no monitor brightness, ddcutil did not start: {e}");
                self.missing.set(true);
                self.queue.borrow_mut().clear();
                return;
            }
        };

        self.busy.set(true);
        let (weak, process) = (self.me.clone(), child.clone());

        child.communicate_utf8_async(None, gio::Cancellable::NONE, move |result| {
            let Some(ddc) = weak.upgrade() else {
                return;
            };

            // What it printed, if it ended well.
            let output = match result {
                Ok((output, _)) if process.is_successful() => Some(output.unwrap_or_default()),
                Ok(_) => None,
                Err(e) => {
                    log::warn!("ddc: ddcutil could not be waited for: {e}");
                    None
                }
            };

            ddc.busy.set(false);
            ddc.done(job, output.as_deref());
            ddc.pump();
        });
    }

    /// A `ddcutil` is through; `output` is what it printed, or none when it
    /// failed.
    fn done(&self, job: Job, output: Option<&str>) {
        match job {
            Job::Detect => {
                // It fails when it finds no monitor that answers, and still
                // says which ones there are; so only nothing at all is taken
                // for a failure.
                let found = parse_detect(output.unwrap_or_default());
                log::debug!("ddc: monitors found: {found:?}");
                *self.found.borrow_mut() = found;

                // The buses may be other ones than before.
                self.levels.borrow_mut().clear();
                self.sliders.borrow_mut().clear();
                self.queue.borrow_mut().clear();

                (self.on_found)();
            }
            Job::Get(bus) => match output.and_then(parse_level) {
                Some(level) => {
                    self.levels.borrow_mut().insert(bus, level);
                    self.show(bus, level);
                }
                None => log::debug!("ddc: the monitor on bus {bus} did not say its brightness"),
            },
            Job::Set(bus, current) => {
                if output.is_none() {
                    // The slider goes back to where the monitor is.
                    log::warn!("ddc: the monitor on bus {bus} did not take its brightness");
                    self.push(Job::Get(bus));
                } else if let Some(level) = self.levels.borrow_mut().get_mut(&bus) {
                    level.current = current;
                }
            }
        }
    }

    /// Move the slider of a bus to the level its monitor is at.
    fn show(&self, bus: u32, level: Level) {
        let slider = self.sliders.borrow().get(&bus).and_then(|s| s.upgrade());

        let Some(slider) = slider else {
            return;
        };

        // A level that waits to be set is newer than the one read.
        let waiting = self
            .queue
            .borrow()
            .iter()
            .any(|job| matches!(job, Job::Set(b, _) if *b == bus));

        if waiting {
            return;
        }

        self.syncing.set(true);
        slider.set_range(0.0, level.max as f64);
        slider.set_value(level.current as f64);
        slider.set_sensitive(true);
        self.syncing.set(false);
    }
}
