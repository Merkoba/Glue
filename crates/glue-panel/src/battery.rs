//! Battery module: the charge of a laptop's battery as an icon and a
//! percentage on the panel, and a notification when it runs low.
//!
//! Read from /sys/class/power_supply on a timer, the way the system monitors
//! read their numbers: the kernel files stay open and are re-read in place.
//! A machine without a battery gets no timer and no widget.

use crate::dbus;
use crate::notify::{NAME as NOTIFICATIONS, PATH as NOTIFICATIONS_PATH};
use crate::ui;
use crate::util::Signal;
use glue_common::config;
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs::{self, File};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use zbus::zvariant::Value;
use zbus::Connection;

/// Name of the module in `[panel] modules`.
pub const MODULE: &str = "battery";

/// Where the kernel lists batteries and chargers.
const SUPPLIES: &str = "/sys/class/power_supply";

/// Samples between two looks at which batteries there are, so one that was
/// put in later (a second battery, a swapped one) is picked up.
const RESCAN_EVERY: u32 = 20;

/// Estimates longer than this many minutes are not shown: they come from
/// the moments when next to no current flows, and mean nothing.
const LONGEST_ESTIMATE: f64 = 48.0 * 60.0;

/// Seconds after the start of the panel before a warning is sent. By then
/// the panel's own notification service has its name on the bus; a call
/// made earlier would be lost, or make the bus start some other service.
const STARTUP_GRACE: u32 = 3;

/// Icon when the theme has none of the more telling ones.
const FALLBACK_ICON: &str = "battery-symbolic";

/// Icons by tens of percent, as Adwaita names them.
const LEVEL_ICONS: [&str; 11] = [
    "battery-level-0-symbolic",
    "battery-level-10-symbolic",
    "battery-level-20-symbolic",
    "battery-level-30-symbolic",
    "battery-level-40-symbolic",
    "battery-level-50-symbolic",
    "battery-level-60-symbolic",
    "battery-level-70-symbolic",
    "battery-level-80-symbolic",
    "battery-level-90-symbolic",
    "battery-level-100-symbolic",
];

/// The same while charging.
const CHARGING_ICONS: [&str; 11] = [
    "battery-level-0-charging-symbolic",
    "battery-level-10-charging-symbolic",
    "battery-level-20-charging-symbolic",
    "battery-level-30-charging-symbolic",
    "battery-level-40-charging-symbolic",
    "battery-level-50-charging-symbolic",
    "battery-level-60-charging-symbolic",
    "battery-level-70-charging-symbolic",
    "battery-level-80-charging-symbolic",
    "battery-level-90-charging-symbolic",
    "battery-level-100-charging-symbolic",
];

/// What the battery is doing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Charge {
    Charging,
    Discharging,
    Full,
    /// On the charger without charging, as at a charge limit below 100%;
    /// also what a state the kernel cannot tell counts as.
    Idle,
}

impl Charge {
    /// The state a `status` file names.
    fn parse(status: &[u8]) -> Charge {
        match status {
            b"Charging" => Charge::Charging,
            b"Discharging" => Charge::Discharging,
            b"Full" => Charge::Full,
            _ => Charge::Idle,
        }
    }
}

/// What the panel shows: all batteries of the machine taken as one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Reading {
    pub percent: u32,
    pub charge: Charge,
}

/// How urgent the charge is, least urgent first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Alert {
    None,
    Low,
    Critical,
}

/// Something for the notification service.
enum Post {
    /// Show the warning, in place of an earlier one.
    Warn {
        critical: bool,
        percent: u32,
        minutes: Option<u32>,
    },
    /// Take the warning down: the charger is in.
    Clear,
}

/// The battery of the machine and its latest reading.
pub struct Battery {
    /// Emitted when the reading changed.
    pub changed: Signal,
    /// `None` while no battery can be read (it was taken out).
    reading: Cell<Option<Reading>>,
    /// Minutes until empty or full, for the tooltip.
    minutes: Cell<Option<u32>>,
    sampler: RefCell<Sampler>,
    /// Percent from which the low and the critical warning are given; 0 for
    /// no such warning.
    low: u32,
    critical: u32,
    /// The warning given since the battery last stopped discharging.
    warned: Cell<Alert>,
    /// To the task that talks to the notification service; `None` when no
    /// warnings are wanted.
    posts: Option<async_channel::Sender<Post>>,
}

impl Battery {
    /// Start watching the battery. `None` when the module is not on the
    /// panel or the machine has no battery, so nothing runs then.
    pub fn new(cfg: &config::Panel) -> Option<Rc<Battery>> {
        if !cfg.modules.iter().any(|m| m == MODULE) {
            return None;
        }

        let mut sampler = Sampler::new(Path::new(SUPPLIES));

        if sampler.supplies.is_empty() {
            log::info!("battery: no battery found, hiding the battery module");
            return None;
        }

        let (reading, minutes) = sampler.sample().unzip();

        let posts = (cfg.battery_low > 0 || cfg.battery_critical > 0).then(|| {
            let (tx, rx) = async_channel::unbounded();
            crate::util::spawn(post_alerts(rx));
            tx
        });

        let battery = Rc::new(Battery {
            changed: Signal::default(),
            reading: Cell::new(reading),
            minutes: Cell::new(minutes.flatten()),
            sampler: RefCell::new(sampler),
            low: cfg.battery_low,
            critical: cfg.battery_critical,
            warned: Cell::new(Alert::None),
            posts,
        });

        let weak = Rc::downgrade(&battery);

        // Second granularity lets GLib fire this together with the system
        // monitors' timer instead of waking the process up on its own.
        glib::timeout_add_seconds_local(cfg.monitor_interval, move || {
            let Some(battery) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };

            battery.tick();
            glib::ControlFlow::Continue
        });

        Some(battery)
    }

    /// Read the battery, tell the widgets if anything they show changed and
    /// warn if it ran low.
    fn tick(&self) {
        let (reading, minutes) = self.sampler.borrow_mut().sample().unzip();
        self.minutes.set(minutes.flatten());

        if self.reading.replace(reading) != reading {
            self.changed.emit();
        }

        self.warn(reading);
    }

    /// Give each warning once while the battery discharges, and take it
    /// back when that ends.
    fn warn(&self, reading: Option<Reading>) {
        let alert = alert_for(reading, self.low, self.critical);
        let discharging = reading.is_some_and(|r| r.charge == Charge::Discharging);

        let post = match reading {
            // Only ever towards the more urgent: a percentage that wavers
            // around a threshold must not warn again and again.
            Some(reading) if alert > self.warned.get() => {
                self.warned.set(alert);

                Post::Warn {
                    critical: alert == Alert::Critical,
                    percent: reading.percent,
                    minutes: self.minutes.get(),
                }
            }
            _ if !discharging && self.warned.get() != Alert::None => {
                self.warned.set(Alert::None);
                Post::Clear
            }
            _ => return,
        };

        if let Some(posts) = &self.posts {
            // The channel is unbounded and its receiver lives as long as
            // this sender, so this cannot fail.
            let _ = posts.try_send(post);
        }
    }
}

/// The panel widget: an icon for the level and the percentage. Hidden while
/// there is no battery to read.
pub fn view(battery: &Rc<Battery>) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.add_css_class("monitor");
    row.add_css_class("battery");
    let icon = gtk::Image::new();
    icon.set_pixel_size(22);
    row.append(&icon);
    let value = gtk::Label::new(None);
    value.add_css_class("monitor-value");
    row.append(&value);
    row.set_has_tooltip(true);
    let source = battery.clone();

    // Built when the pointer asks for it, never per sample.
    row.connect_query_tooltip(move |_, _, _, _, tooltip| {
        let Some(reading) = source.reading.get() else {
            return false;
        };

        tooltip.set_text(Some(&describe(reading, source.minutes.get())));
        true
    });

    // All weak: the signal lives in the battery, and the widgets go away
    // with their monitor.
    let weak = Rc::downgrade(battery);
    let (row_ref, icon_ref, value_ref) = (row.downgrade(), icon.downgrade(), value.downgrade());

    let update = move || {
        let (Some(battery), Some(row)) = (weak.upgrade(), row_ref.upgrade()) else {
            return;
        };

        let (Some(icon), Some(value)) = (icon_ref.upgrade(), value_ref.upgrade()) else {
            return;
        };

        let reading = battery.reading.get();
        row.set_visible(reading.is_some());

        let Some(reading) = reading else {
            return;
        };

        let alert = alert_for(Some(reading), battery.low, battery.critical);
        value.set_text(&format!("{}%", reading.percent));
        icon.set_icon_name(Some(icon_name(reading)));
        ui::set_class(&row, "charging", reading.charge == Charge::Charging);
        ui::set_class(&row, "low", alert == Alert::Low);
        ui::set_class(&row, "critical", alert == Alert::Critical);
    };

    update();
    battery.changed.connect(update);
    row.upcast()
}

/// The files of one battery, kept open.
struct Supply {
    status: File,
    /// Percent, as the kernel works it out.
    capacity: Option<File>,
    /// What is in the battery, what it holds when full and what flows in or
    /// out of it: energy and power, or charge and current on batteries that
    /// count in ampere hours.
    now: Option<File>,
    full: Option<File>,
    rate: Option<File>,
    /// Only for a battery that counts charge, to turn that into energy.
    voltage: Option<File>,
}

/// One battery at one moment.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Sample {
    charge: Charge,
    capacity: Option<u32>,
    // Micro watt hours and micro watts, see `Supply::sample`.
    now: Option<f64>,
    full: Option<f64>,
    rate: Option<f64>,
}

impl Supply {
    /// Open the power supply in `dir` if it is a battery of the machine
    /// itself.
    fn open(dir: &Path) -> Option<Supply> {
        let is = |name: &str, value: &str| {
            fs::read_to_string(dir.join(name)).is_ok_and(|text| text.trim() == value)
        };

        // Chargers are listed here too, and so are the batteries of
        // wireless mice, keyboards and headsets, which have the scope
        // "Device". An empty battery slot says that nothing is present.
        if !is("type", "Battery") || is("scope", "Device") || is("present", "0") {
            return None;
        }

        let file = |name: &str| File::open(dir.join(name)).ok();
        let status = file("status")?;

        let (now, full, rate, voltage) = match file("energy_now") {
            Some(now) => (Some(now), file("energy_full"), file("power_now"), None),
            None => (
                file("charge_now"),
                file("charge_full"),
                file("current_now"),
                file("voltage_now"),
            ),
        };

        Some(Supply {
            status,
            capacity: file("capacity"),
            now,
            full,
            rate,
            voltage,
        })
    }

    /// Read the battery. `None` when it is gone; a value it does not report
    /// is only left out.
    fn sample(&self, buf: &mut [u8]) -> Option<Sample> {
        let charge = Charge::parse(read_trimmed(&self.status, buf)?);

        let mut number =
            |file: &Option<File>| file.as_ref().and_then(|file| read_number(file, buf));

        let capacity = number(&self.capacity).map(|c| c.clamp(0, 100) as u32);

        // Charge times voltage is energy, which is what can be added up
        // over batteries of different voltages. Without a voltage the
        // values stay as they are, which changes nothing for a single
        // battery: its percentage and times are ratios.
        let volts = number(&self.voltage)
            .filter(|micro| *micro > 0)
            .map_or(1.0, |micro| micro as f64 / 1e6);

        // Some drivers report what flows out of the battery as negative.
        let mut scaled = |file: &Option<File>| Some(number(file)?.unsigned_abs() as f64 * volts);

        Some(Sample {
            charge,
            capacity,
            now: scaled(&self.now),
            full: scaled(&self.full),
            rate: scaled(&self.rate),
        })
    }
}

impl Sample {
    /// The charge in percent: the kernel's own number, or the share of
    /// what the battery holds.
    fn percent(&self) -> Option<u32> {
        self.capacity.or_else(|| ratio(self.now?, self.full?))
    }
}

/// Reads the batteries and turns them into one reading.
struct Sampler {
    /// The directory the batteries are listed in.
    base: PathBuf,
    supplies: Vec<Supply>,
    /// What the batteries said last, kept to not allocate per sample.
    samples: Vec<Sample>,
    /// Scratch space for whatever file is being read; they hold one word
    /// or one number.
    buf: [u8; 64],
    /// Samples left until the batteries are looked for again.
    until_rescan: u32,
}

impl Sampler {
    /// Find the batteries listed in `base`.
    fn new(base: &Path) -> Sampler {
        let mut sampler = Sampler {
            base: base.to_path_buf(),
            supplies: Vec::new(),
            samples: Vec::new(),
            buf: [0; 64],
            until_rescan: 0,
        };

        sampler.scan();
        sampler
    }

    /// Open the batteries there are now.
    fn scan(&mut self) {
        self.until_rescan = RESCAN_EVERY;

        self.supplies = match fs::read_dir(&self.base) {
            Ok(entries) => entries
                .flatten()
                .filter_map(|entry| Supply::open(&entry.path()))
                .collect(),
            Err(_) => Vec::new(),
        };
    }

    /// The reading of all batteries together and the minutes until they
    /// are empty or full. `None` when there is no battery to read.
    fn sample(&mut self) -> Option<(Reading, Option<u32>)> {
        self.until_rescan = self.until_rescan.saturating_sub(1);

        // A battery that was taken out fails to read; look at once at what
        // is left.
        if self.until_rescan == 0 || !self.read() {
            self.scan();
            self.read();
        }

        combine(&self.samples)
    }

    /// Read every battery into `samples`. False if one of them is gone.
    fn read(&mut self) -> bool {
        let mut complete = true;
        self.samples.clear();

        for supply in &self.supplies {
            match supply.sample(&mut self.buf) {
                Some(sample) => self.samples.push(sample),
                None => complete = false,
            }
        }

        complete
    }
}

/// The content of a small sysfs file, read anew, without the line end.
/// Such files produce fresh content on every read from offset zero, so they
/// never need reopening.
fn read_trimmed<'a>(file: &File, buf: &'a mut [u8]) -> Option<&'a [u8]> {
    let len = file.read_at(buf, 0).ok()?;
    Some(buf.get(..len)?.trim_ascii())
}

/// A sysfs file that holds one number.
fn read_number(file: &File, buf: &mut [u8]) -> Option<i64> {
    std::str::from_utf8(read_trimmed(file, buf)?)
        .ok()?
        .parse()
        .ok()
}

/// `now` as a percentage of `full`.
fn ratio(now: f64, full: f64) -> Option<u32> {
    (full > 0.0).then(|| (now / full * 100.0).round().clamp(0.0, 100.0) as u32)
}

/// What is in all batteries, what they hold when full and what flows, if
/// every one of them reports the first two.
fn totals(samples: &[Sample]) -> Option<(f64, f64, f64)> {
    let mut sum = (0.0, 0.0, 0.0);

    for sample in samples {
        let (now, full) = (sample.now?, sample.full.filter(|full| *full > 0.0)?);
        sum = (
            sum.0 + now,
            sum.1 + full,
            sum.2 + sample.rate.unwrap_or(0.0),
        );
    }

    Some(sum)
}

/// Several batteries as one: the reading for the panel and the minutes
/// until empty (discharging) or full (charging), if that can be told.
fn combine(samples: &[Sample]) -> Option<(Reading, Option<u32>)> {
    let any = |charge: Charge| samples.iter().any(|s| s.charge == charge);

    // Machines with two batteries use one after the other, so the one that
    // is doing something says what the whole is doing.
    let charge = if any(Charge::Charging) {
        Charge::Charging
    } else if any(Charge::Discharging) {
        Charge::Discharging
    } else if samples.iter().all(|s| s.charge == Charge::Full) {
        Charge::Full
    } else {
        Charge::Idle
    };

    let sums = totals(samples);

    let percent = match (samples, sums) {
        ([], _) => return None,
        // The number every other program shows for this battery.
        ([one], _) => one.percent()?,
        // Batteries differ in size, so their percentages cannot simply be
        // averaged...
        (_, Some((now, full, _))) => ratio(now, full)?,
        // ...unless that is all there is.
        (many, None) => {
            let known = many.iter().filter_map(Sample::percent);
            let (sum, count) = known.fold((0, 0), |(sum, count), p| (sum + p, count + 1));

            if count == 0 {
                return None;
            }

            (sum + count / 2) / count
        }
    };

    let minutes = sums.and_then(|(now, full, rate)| {
        let left = match charge {
            Charge::Discharging => now,
            Charge::Charging => (full - now).max(0.0),
            Charge::Full | Charge::Idle => return None,
        };

        if rate <= 0.0 {
            return None;
        }

        let minutes = (left / rate * 60.0).round();
        (minutes <= LONGEST_ESTIMATE).then_some(minutes as u32)
    });

    Some((Reading { percent, charge }, minutes))
}

/// The warning a reading calls for, with the percentages from which the
/// low and the critical one are given (0 for never). Only a battery that
/// is being used up is warned about.
fn alert_for(reading: Option<Reading>, low: u32, critical: u32) -> Alert {
    let Some(reading) = reading.filter(|r| r.charge == Charge::Discharging) else {
        return Alert::None;
    };

    if critical > 0 && reading.percent <= critical {
        Alert::Critical
    } else if low > 0 && reading.percent <= low {
        Alert::Low
    } else {
        Alert::None
    }
}

/// Minutes as a text: "40 min", "2 h", "2 h 40 min".
fn duration(minutes: u32) -> String {
    match (minutes / 60, minutes % 60) {
        (0, min) => format!("{min} min"),
        (h, 0) => format!("{h} h"),
        (h, min) => format!("{h} h {min} min"),
    }
}

/// Tooltip text.
fn describe(reading: Reading, minutes: Option<u32>) -> String {
    let percent = reading.percent;

    // Zero minutes is what the last stretch of charging rounds to.
    let time = minutes.filter(|m| *m > 0).map(duration);

    match (reading.charge, time) {
        (Charge::Charging, Some(time)) => {
            format!("Battery: {percent}%, charging, about {time} until full")
        }
        (Charge::Charging, None) => format!("Battery: {percent}%, charging"),
        (Charge::Discharging, Some(time)) => format!("Battery: {percent}%, about {time} left"),
        (Charge::Discharging, None) => format!("Battery: {percent}%"),
        (Charge::Full, _) => format!("Battery: {percent}%, full"),
        (Charge::Idle, _) => format!("Battery: {percent}%, plugged in, not charging"),
    }
}

/// The icon of a reading under the names of the older icon naming scheme,
/// which has five levels.
fn legacy_icon(reading: Reading) -> &'static str {
    let charging = reading.charge == Charge::Charging;

    match (reading.percent, charging) {
        (0..=5, false) => "battery-empty-symbolic",
        (0..=5, true) => "battery-empty-charging-symbolic",
        (6..=20, false) => "battery-caution-symbolic",
        (6..=20, true) => "battery-caution-charging-symbolic",
        (21..=45, false) => "battery-low-symbolic",
        (21..=45, true) => "battery-low-charging-symbolic",
        (46..=80, false) => "battery-good-symbolic",
        (46..=80, true) => "battery-good-charging-symbolic",
        (_, false) => "battery-full-symbolic",
        (_, true) => "battery-full-charging-symbolic",
    }
}

/// The icon for a reading: the level in tens of percent where the theme
/// has that, a coarser one otherwise.
fn icon_name(reading: Reading) -> &'static str {
    let step = ((reading.percent + 5) / 10).min(10) as usize;
    let legacy = legacy_icon(reading);

    match reading.charge {
        Charge::Charging => ui::pick_icon(&[CHARGING_ICONS[step], legacy, FALLBACK_ICON]),
        Charge::Full => ui::pick_icon(&[
            "battery-level-100-charged-symbolic",
            "battery-full-charged-symbolic",
            LEVEL_ICONS[10],
            legacy,
            FALLBACK_ICON,
        ]),
        Charge::Discharging | Charge::Idle => {
            ui::pick_icon(&[LEVEL_ICONS[step], legacy, FALLBACK_ICON])
        }
    }
}

/// Show the low battery warning through the session's notification service
/// and return the id it got. `replaces` is the id of the warning it takes
/// the place of, or 0.
///
/// Sent over the bus although the service usually is this very program:
/// that also works when another notification service runs instead.
async fn notify(
    conn: &Connection,
    replaces: u32,
    critical: bool,
    percent: u32,
    minutes: Option<u32>,
) -> zbus::Result<u32> {
    let (summary, icons): (_, &[&'static str]) = if critical {
        (
            "Battery critically low",
            &[
                "battery-empty-symbolic",
                "battery-caution-symbolic",
                FALLBACK_ICON,
            ],
        )
    } else {
        (
            "Battery low",
            &[
                "battery-caution-symbolic",
                "battery-low-symbolic",
                FALLBACK_ICON,
            ],
        )
    };

    let body = match minutes.filter(|m| *m > 0) {
        Some(minutes) => format!(
            "{percent}% left, about {}. Plug in the charger.",
            duration(minutes)
        ),
        None => format!("{percent}% left. Plug in the charger."),
    };

    // A critical notification stays up until it is dismissed and shows
    // through do-not-disturb; the low one goes away by itself.
    let urgency: u8 = if critical { 2 } else { 1 };

    let hints = HashMap::from([("urgency", Value::U8(urgency))]);
    let actions: [&str; 0] = [];

    // -1: how long it stays up is the service's choice.
    let call = (
        "Battery",
        replaces,
        ui::pick_icon(icons),
        summary,
        body.as_str(),
        &actions[..],
        hints,
        -1i32,
    );

    dbus::call(
        conn,
        NOTIFICATIONS,
        NOTIFICATIONS_PATH,
        NOTIFICATIONS,
        "Notify",
        &call,
    )
    .await
}

/// Pass the warnings on to the notification service, one after the other,
/// so that taking a warning down never overtakes putting it up.
async fn post_alerts(posts: async_channel::Receiver<Post>) {
    // This task is started with the panel; warnings wait in the channel.
    glib::timeout_future_seconds(STARTUP_GRACE).await;

    let mut conn: Option<Connection> = None;

    // Id of the warning that was shown last; 0 for none.
    let mut id = 0;

    while let Ok(post) = posts.recv().await {
        // Opened at the first warning: most sessions never get to one.
        if conn.is_none() {
            conn = match Connection::session().await {
                Ok(conn) => Some(conn),
                Err(e) => {
                    log::warn!("battery: no session bus for the warning: {e}");
                    None
                }
            };
        }

        let Some(conn) = &conn else {
            continue;
        };

        match post {
            Post::Warn {
                critical,
                percent,
                minutes,
            } => match notify(conn, id, critical, percent, minutes).await {
                Ok(shown) => id = shown,
                Err(e) => log::warn!("battery: cannot show the warning: {}", dbus::error_text(&e)),
            },
            Post::Clear if id != 0 => {
                let closed: zbus::Result<()> = dbus::call(
                    conn,
                    NOTIFICATIONS,
                    NOTIFICATIONS_PATH,
                    NOTIFICATIONS,
                    "CloseNotification",
                    &(id,),
                )
                .await;

                if let Err(e) = closed {
                    log::debug!("battery: cannot close the warning: {e}");
                }

                id = 0;
            }
            Post::Clear => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(charge: Charge, capacity: Option<u32>, values: Option<(f64, f64, f64)>) -> Sample {
        Sample {
            charge,
            capacity,
            now: values.map(|v| v.0),
            full: values.map(|v| v.1),
            rate: values.map(|v| v.2),
        }
    }

    fn reading(percent: u32, charge: Charge) -> Reading {
        Reading { percent, charge }
    }

    #[test]
    fn states() {
        assert_eq!(Charge::parse(b"Charging"), Charge::Charging);
        assert_eq!(Charge::parse(b"Discharging"), Charge::Discharging);
        assert_eq!(Charge::parse(b"Full"), Charge::Full);
        assert_eq!(Charge::parse(b"Not charging"), Charge::Idle);
        assert_eq!(Charge::parse(b"Unknown"), Charge::Idle);
    }

    #[test]
    fn one_battery() {
        assert_eq!(combine(&[]), None);

        // The kernel's percentage wins over the ratio; 30 Wh at 15 W last
        // two hours.
        let discharging = sample(Charge::Discharging, Some(61), Some((30e6, 50e6, 15e6)));
        let expected = (reading(61, Charge::Discharging), Some(120));
        assert_eq!(combine(&[discharging]), Some(expected));

        // 20 Wh to go at 40 W.
        let charging = sample(Charge::Charging, None, Some((30e6, 50e6, 40e6)));
        let expected = (reading(60, Charge::Charging), Some(30));
        assert_eq!(combine(&[charging]), Some(expected));

        let bare = sample(Charge::Discharging, Some(40), None);
        let expected = (reading(40, Charge::Discharging), None);
        assert_eq!(combine(&[bare]), Some(expected));
        let limit = sample(Charge::Idle, Some(80), Some((40e6, 50e6, 0.0)));
        assert_eq!(combine(&[limit]), Some((reading(80, Charge::Idle), None)));
        let idle_current = sample(Charge::Discharging, Some(50), Some((25e6, 50e6, 0.0)));
        let expected = (reading(50, Charge::Discharging), None);
        assert_eq!(combine(&[idle_current]), Some(expected));
        let nothing = sample(Charge::Discharging, None, None);
        assert_eq!(combine(&[nothing]), None);
    }

    #[test]
    fn two_batteries() {
        // A full small one and a large one in use: 20 + 30 of 20 + 80 Wh.
        let small = sample(Charge::Full, Some(100), Some((20e6, 20e6, 0.0)));
        let large = sample(Charge::Discharging, Some(38), Some((30e6, 80e6, 10e6)));
        let expected = (reading(50, Charge::Discharging), Some(300));
        assert_eq!(combine(&[small, large]), Some(expected));

        // Without the energies the percentages are all there is.
        let a = sample(Charge::Full, Some(100), None);
        let b = sample(Charge::Full, Some(95), Some((19e6, 20e6, 0.0)));
        assert_eq!(combine(&[a, b]), Some((reading(98, Charge::Full), None)));
        let c = sample(Charge::Idle, Some(80), None);
        assert_eq!(combine(&[a, c]), Some((reading(90, Charge::Idle), None)));
    }

    #[test]
    fn alerts() {
        let at = |percent, charge| alert_for(Some(reading(percent, charge)), 15, 5);
        assert_eq!(at(16, Charge::Discharging), Alert::None);
        assert_eq!(at(15, Charge::Discharging), Alert::Low);
        assert_eq!(at(6, Charge::Discharging), Alert::Low);
        assert_eq!(at(5, Charge::Discharging), Alert::Critical);
        assert_eq!(at(3, Charge::Charging), Alert::None);
        assert_eq!(at(3, Charge::Idle), Alert::None);
        assert_eq!(alert_for(None, 15, 5), Alert::None);
        let off = reading(2, Charge::Discharging);
        assert_eq!(alert_for(Some(off), 0, 0), Alert::None);
        assert_eq!(alert_for(Some(off), 15, 0), Alert::Low);
        assert_eq!(alert_for(Some(off), 0, 5), Alert::Critical);
        assert!(Alert::Critical > Alert::Low && Alert::Low > Alert::None);
    }

    #[test]
    fn texts() {
        assert_eq!(duration(40), "40 min");
        assert_eq!(duration(120), "2 h");
        assert_eq!(duration(160), "2 h 40 min");
        let text = describe(reading(85, Charge::Discharging), Some(160));
        assert_eq!(text, "Battery: 85%, about 2 h 40 min left");
        let text = describe(reading(99, Charge::Charging), Some(0));
        assert_eq!(text, "Battery: 99%, charging");
        let text = describe(reading(80, Charge::Idle), None);
        assert_eq!(text, "Battery: 80%, plugged in, not charging");
        let icon = |percent, charge| legacy_icon(reading(percent, charge));
        assert_eq!(icon(4, Charge::Discharging), "battery-empty-symbolic");
        assert_eq!(icon(50, Charge::Charging), "battery-good-charging-symbolic");
        assert_eq!(icon(100, Charge::Full), "battery-full-symbolic");
    }

    /// A made-up /sys/class/power_supply, removed again when dropped.
    struct Tree(PathBuf);

    impl Tree {
        fn new(name: &str) -> Tree {
            let name = format!("glue-battery-{}-{name}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("the test directory can be made");
            Tree(dir)
        }

        fn supply(&self, name: &str, files: &[(&str, &str)]) {
            let dir = self.0.join(name);
            fs::create_dir_all(&dir).expect("the supply directory can be made");

            for (file, content) in files {
                fs::write(dir.join(file), format!("{content}\n")).expect("the file can be written");
            }
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn finds_the_battery() {
        let tree = Tree::new("find");
        tree.supply("AC", &[("type", "Mains"), ("online", "1")]);

        tree.supply(
            "hidpp_battery_0",
            &[
                ("type", "Battery"),
                ("scope", "Device"),
                ("status", "Discharging"),
                ("capacity", "12"),
            ],
        );

        tree.supply("BAT1", &[("type", "Battery"), ("present", "0")]);

        tree.supply(
            "BAT0",
            &[
                ("type", "Battery"),
                ("present", "1"),
                ("status", "Discharging"),
                ("capacity", "72"),
                ("energy_now", "36000000"),
                ("energy_full", "50000000"),
                ("power_now", "12000000"),
            ],
        );

        let mut sampler = Sampler::new(&tree.0);
        assert_eq!(sampler.supplies.len(), 1);
        let expected = (reading(72, Charge::Discharging), Some(180));
        assert_eq!(sampler.sample(), Some(expected));

        // The open files see what the kernel would say next.
        tree.supply("BAT0", &[("status", "Charging"), ("capacity", "73")]);

        let (now, _) = sampler.sample().expect("the battery is still there");
        assert_eq!(now, reading(73, Charge::Charging));
    }

    #[test]
    fn counts_charge() {
        let tree = Tree::new("charge");

        // 2 Ah of 4 Ah at 10 V, drawn at 1 A (reported as negative).
        tree.supply(
            "BAT0",
            &[
                ("type", "Battery"),
                ("status", "Discharging"),
                ("charge_now", "2000000"),
                ("charge_full", "4000000"),
                ("current_now", "-1000000"),
                ("voltage_now", "10000000"),
            ],
        );

        let mut sampler = Sampler::new(&tree.0);
        let expected = (reading(50, Charge::Discharging), Some(120));
        assert_eq!(sampler.sample(), Some(expected));
        assert_eq!(sampler.samples[0].now, Some(20e6));
    }

    #[test]
    fn no_battery() {
        let tree = Tree::new("none");
        tree.supply("AC", &[("type", "Mains"), ("online", "1")]);
        let mut sampler = Sampler::new(&tree.0);
        assert!(sampler.supplies.is_empty());
        assert_eq!(sampler.sample(), None);
        assert!(Sampler::new(&tree.0.join("missing")).supplies.is_empty());
    }
}
