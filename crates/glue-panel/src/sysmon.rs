//! System monitors: CPU, memory, network rates and CPU temperature as text on
//! the panel.
//!
//! One sampler serves the panels of all monitors from a single timer. It is
//! built to cost next to nothing: the kernel files stay open and are re-read
//! in place into one reused buffer, nothing is allocated per sample, metrics
//! that are not on the panel are not read, and a label is only touched when
//! the value it shows changed.

use crate::util::Signal;
use glue_common::{config, process};
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::{Cell, RefCell};
use std::fs::{self, File};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

/// Number of metrics, see `Metric`.
const COUNT: usize = 5;

/// Enough of a file to hold the first lines of /proc/stat and /proc/meminfo.
const HEAD: usize = 512;

/// Upper bound for a whole file, so a broken read cannot grow the buffer
/// without end.
const MAX_FILE: usize = 1 << 20;

// Route flags, from <linux/route.h>.
const RTF_UP: u32 = 0x1;
const RTF_REJECT: u32 = 0x200;

/// CPU drivers under /sys/class/hwmon, best first. Their first sensor is the
/// temperature of the whole processor.
const HWMON_DRIVERS: [&str; 4] = ["k10temp", "coretemp", "zenpower", "cpu_thermal"];

/// Thermal zones to fall back on when no such driver is loaded.
const THERMAL_ZONES: [&str; 4] = ["x86_pkg_temp", "cpu-thermal", "cpu_thermal", "acpitz"];

/// One number on the panel. The discriminant indexes `Readings`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Metric {
    Cpu,
    Ram,
    Up,
    Down,
    Temp,
}

/// The current value of every metric, by `Metric`: percent for CPU and
/// memory, tenths of a megabit per second for the network, degrees Celsius
/// for the temperature. `None` while there is nothing to show.
type Readings = [Option<u32>; COUNT];

impl Metric {
    /// The metric a name in `[panel] modules` stands for.
    pub fn from_module(name: &str) -> Option<Metric> {
        match name {
            "cpu" => Some(Metric::Cpu),
            "ram" => Some(Metric::Ram),
            "net-up" => Some(Metric::Up),
            "net-down" => Some(Metric::Down),
            "temp" => Some(Metric::Temp),
            _ => None,
        }
    }

    /// Text in front of the value.
    fn prefix(self) -> Option<&'static str> {
        match self {
            Metric::Cpu => Some("CPU"),
            Metric::Ram => Some("RAM"),
            Metric::Up => Some("↑"),
            Metric::Down => Some("↓"),
            // The degree sign says enough.
            Metric::Temp => None,
        }
    }

    /// Characters reserved for the value, so the panel keeps its layout
    /// while the numbers change.
    fn width(self) -> i32 {
        match self {
            Metric::Temp => 3,
            _ => 4,
        }
    }
}

/// The shared sampler and its latest readings.
pub struct Sysmon {
    /// Emitted when any reading changed.
    pub changed: Signal,
    values: Cell<Readings>,
    sampler: RefCell<Sampler>,
    /// What a click runs on the cpu, ram and temp monitors.
    monitor_command: String,
    /// What a click runs on the network monitors.
    network_command: String,
}

impl Sysmon {
    /// Start sampling the metrics named in the panel's modules. `None` when
    /// there are none, so a panel without monitors has no timer at all.
    pub fn new(cfg: &config::Panel) -> Option<Rc<Sysmon>> {
        let mut want = [false; COUNT];

        for metric in cfg.modules.iter().filter_map(|m| Metric::from_module(m)) {
            want[metric as usize] = true;
        }

        if !want.contains(&true) {
            return None;
        }

        let mut sampler = Sampler::new(want);

        // Memory and temperature show right away. CPU and network are
        // differences between two samples: this one is their baseline.
        let values = sampler.sample();

        let sysmon = Rc::new(Sysmon {
            changed: Signal::default(),
            values: Cell::new(values),
            sampler: RefCell::new(sampler),
            monitor_command: cfg.monitor_command.trim().to_string(),
            network_command: cfg.network_command.trim().to_string(),
        });

        let weak = Rc::downgrade(&sysmon);

        // Second granularity lets GLib fire this together with other such
        // timers instead of waking the process up on its own.
        glib::timeout_add_seconds_local(cfg.monitor_interval, move || {
            let Some(sysmon) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };

            sysmon.tick();
            glib::ControlFlow::Continue
        });

        Some(sysmon)
    }

    /// Take a sample and tell the labels if anything changed.
    fn tick(&self) {
        let values = self.sampler.borrow_mut().sample();

        if self.values.replace(values) != values {
            self.changed.emit();
        }
    }

    fn value(&self, metric: Metric) -> Option<u32> {
        self.values.get()[metric as usize]
    }

    /// The command a click on the monitor of `metric` runs; empty for none.
    fn command(&self, metric: Metric) -> &str {
        match metric {
            Metric::Up | Metric::Down => &self.network_command,
            Metric::Cpu | Metric::Ram | Metric::Temp => &self.monitor_command,
        }
    }

    /// Tooltip text. Built when the pointer asks for it, never per sample.
    fn describe(&self, metric: Metric) -> String {
        let sampler = self.sampler.borrow();

        let iface = match sampler.iface.as_str() {
            "" => "no connection",
            name => name,
        };

        match metric {
            Metric::Cpu => "CPU usage".into(),
            Metric::Ram => {
                let gib = |kb: u64| kb as f64 / (1024.0 * 1024.0);
                let (used, total) = sampler.mem;
                format!("Memory in use: {:.1} of {:.1} GiB", gib(used), gib(total))
            }
            Metric::Up => format!("Upload in Mbps ({iface})"),
            Metric::Down => format!("Download in Mbps ({iface})"),
            Metric::Temp => format!("CPU temperature ({})", sampler.temp_name),
        }
    }
}

/// The panel widget of one metric.
pub fn view(sysmon: &Rc<Sysmon>, metric: Metric) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    row.add_css_class("monitor");

    if let Some(prefix) = metric.prefix() {
        let name = gtk::Label::new(Some(prefix));
        name.add_css_class("monitor-name");
        row.append(&name);
    }

    let value = gtk::Label::new(None);
    value.add_css_class("monitor-value");
    value.set_width_chars(metric.width());

    // Left aligned, so the value stays next to its name and the unused part
    // of the reserved width falls between this monitor and the next one.
    value.set_xalign(0.0);

    row.append(&value);

    // A machine without a known sensor has nothing to show here.
    if metric == Metric::Temp && sysmon.sampler.borrow().temp.is_none() {
        row.set_visible(false);
    }

    row.set_has_tooltip(true);
    let source = sysmon.clone();

    row.connect_query_tooltip(move |_, _, _, _, tooltip| {
        tooltip.set_text(Some(&source.describe(metric)));
        true
    });

    let command = sysmon.command(metric).to_string();

    if !command.is_empty() {
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        click.connect_pressed(move |_, _, _, _| process::spawn_shell(&command));
        row.add_controller(click);
    }

    // Both weak: the signal lives in the sampler, and the label goes away
    // with its monitor.
    let (weak, label) = (Rc::downgrade(sysmon), value.downgrade());
    let shown = Cell::new(None);

    let update = move || {
        let (Some(sysmon), Some(label)) = (weak.upgrade(), label.upgrade()) else {
            return;
        };

        let value = sysmon.value(metric);

        // Most samples change only some of the numbers.
        if shown.replace(Some(value)) != Some(value) {
            label.set_text(&format_value(metric, value));
        }
    };

    update();
    sysmon.changed.connect(update);
    row.upcast()
}

/// Reads the kernel's counters and turns them into readings.
struct Sampler {
    /// Which metrics are on the panel, by `Metric`.
    want: [bool; COUNT],
    /// Scratch space for whatever file is being read.
    buf: Vec<u8>,
    stat: Option<File>,
    meminfo: Option<File>,
    net_dev: Option<File>,
    route: Option<File>,
    route6: Option<File>,
    temp: Option<File>,
    /// Name of the temperature sensor, for the tooltip.
    temp_name: String,
    /// Idle and total CPU time at the previous sample.
    cpu_prev: Option<(u64, u64)>,
    /// Used and total memory in kB, for the tooltip.
    mem: (u64, u64),
    /// The interface the default route goes through; empty when offline.
    iface: String,
    /// Received and sent bytes of `iface` at the previous sample.
    net_prev: Option<(u64, u64, Instant)>,
    /// Interfaces seen so far and whether they are hardware.
    physical: Vec<(String, bool)>,
}

impl Sampler {
    /// Open what the wanted metrics need.
    fn new(want: [bool; COUNT]) -> Sampler {
        let is = |metric: Metric| want[metric as usize];
        let net = is(Metric::Up) || is(Metric::Down);
        let open_if = |wanted: bool, path: &str| wanted.then(|| open(Path::new(path))).flatten();
        let sensor = is(Metric::Temp).then(find_temp).flatten();

        if is(Metric::Temp) && sensor.is_none() {
            log::info!("sysmon: no CPU temperature sensor found, hiding the temp module");
        }

        let (temp, temp_name) = match sensor {
            Some((path, name)) => (open(&path), name),
            None => (None, String::new()),
        };

        Sampler {
            want,
            buf: vec![0; 4096],
            stat: open_if(is(Metric::Cpu), "/proc/stat"),
            meminfo: open_if(is(Metric::Ram), "/proc/meminfo"),
            net_dev: open_if(net, "/proc/net/dev"),
            route: open_if(net, "/proc/net/route"),
            // Missing on machines without IPv6, which is fine.
            route6: net
                .then(|| File::open("/proc/net/ipv6_route").ok())
                .flatten(),
            temp,
            temp_name,
            cpu_prev: None,
            mem: (0, 0),
            iface: String::new(),
            net_prev: None,
            physical: Vec::new(),
        }
    }

    /// Read everything that is on the panel.
    fn sample(&mut self) -> Readings {
        let mut out = [None; COUNT];
        let is = |metric: Metric| self.want[metric as usize];
        let (cpu, ram, temp) = (is(Metric::Cpu), is(Metric::Ram), is(Metric::Temp));
        let net = is(Metric::Up) || is(Metric::Down);

        if cpu {
            out[Metric::Cpu as usize] = self.cpu();
        }

        if ram {
            out[Metric::Ram as usize] = self.ram();
        }

        if net {
            let (up, down) = self.net().unzip();
            out[Metric::Up as usize] = up;
            out[Metric::Down as usize] = down;
        }

        if temp {
            out[Metric::Temp as usize] = self.temp();
        }

        out
    }

    /// Busy share of all cores since the previous sample, in percent.
    fn cpu(&mut self) -> Option<u32> {
        let now = parse_cpu(read_head(self.stat.as_ref()?, &mut self.buf)?)?;
        let prev = self.cpu_prev.replace(now)?;
        Some(cpu_percent(prev, now))
    }

    /// Memory that is not available to programs, in percent.
    fn ram(&mut self) -> Option<u32> {
        let data = read_head(self.meminfo.as_ref()?, &mut self.buf)?;
        let total = meminfo_kb(data, b"MemTotal:")?;
        let available = meminfo_kb(data, b"MemAvailable:")?;
        let used = total.saturating_sub(available);
        self.mem = (used, total);
        Some(((used * 100 + total / 2) / total.max(1)) as u32)
    }

    /// Upload and download rate of the active interface since the previous
    /// sample, in tenths of a megabit per second.
    fn net(&mut self) -> Option<(u32, u32)> {
        self.pick_iface();

        if self.iface.is_empty() {
            return None;
        }

        let data = read_all(self.net_dev.as_ref()?, &mut self.buf)?;
        let counters = parse_net_dev(data, &self.iface);
        let now = Instant::now();
        let prev = self.net_prev.take();
        self.net_prev = counters.map(|(rx, tx)| (rx, tx, now));
        let ((rx, tx), (prev_rx, prev_tx, at)) = (counters?, prev?);

        // The real time between the samples: the timer is only roughly on
        // time.
        let secs = now.duration_since(at).as_secs_f64();

        if secs <= 0.0 {
            return None;
        }

        // A counter that went backwards (the interface was replugged)
        // counts as no traffic rather than as a huge burst.
        let rate = |now: u64, prev: u64| {
            let bits = now.saturating_sub(prev) as f64 * 8.0;
            (bits / 100_000.0 / secs).round() as u32
        };

        Some((rate(tx, prev_tx), rate(rx, prev_rx)))
    }

    /// Find the interface the default route goes through: the Wi-Fi or
    /// Ethernet connection in use. IPv4 decides; IPv6 is only looked at on
    /// a network without IPv4.
    fn pick_iface(&mut self) {
        let Sampler {
            buf,
            route,
            route6,
            physical,
            iface,
            net_prev,
            ..
        } = self;

        for (file, v6) in [(route, false), (route6, true)] {
            let name = file
                .as_ref()
                .and_then(|file| read_all(file, buf))
                .and_then(|data| best_route(data, v6, physical));

            let Some(name) = name else {
                continue;
            };

            if iface != name {
                iface.clear();
                iface.push_str(name);
                *net_prev = None;
            }

            return;
        }

        iface.clear();
        *net_prev = None;
    }

    /// Temperature of the processor in degrees Celsius.
    fn temp(&mut self) -> Option<u32> {
        let data = read_head(self.temp.as_ref()?, &mut self.buf)?;
        let millis = std::str::from_utf8(data).ok()?.trim().parse::<i64>().ok()?;
        Some(((millis + 500) / 1000).clamp(0, 999) as u32)
    }
}

/// Open a file that is expected to exist, with a warning when it does not.
fn open(path: &Path) -> Option<File> {
    match File::open(path) {
        Ok(file) => Some(file),
        Err(e) => {
            log::warn!("sysmon: cannot open {}: {e}", path.display());
            None
        }
    }
}

/// The start of a file, read anew. procfs and sysfs files produce fresh
/// content on every read from offset zero, so they never need reopening.
fn read_head<'a>(file: &File, buf: &'a mut [u8]) -> Option<&'a [u8]> {
    let head = buf.get_mut(..HEAD)?;
    let len = file.read_at(head, 0).ok()?;
    head.get(..len)
}

/// A whole file, read anew into `buf`, which grows to fit and then stays
/// that size.
fn read_all<'a>(file: &File, buf: &'a mut Vec<u8>) -> Option<&'a [u8]> {
    let mut len = 0;

    loop {
        if len == buf.len() {
            if len >= MAX_FILE {
                return None;
            }

            buf.resize(len * 2, 0);
        }

        match file.read_at(&mut buf[len..], len as u64) {
            // Only an empty read means the end: these files hand out their
            // content in pieces.
            Ok(0) => break,
            Ok(n) => len += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }

    buf.get(..len)
}

/// The whitespace-separated fields of a line.
fn fields(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    line.split(|b| b.is_ascii_whitespace())
        .filter(|field| !field.is_empty())
}

/// A decimal field.
fn number(field: &[u8]) -> Option<u64> {
    std::str::from_utf8(field).ok()?.parse().ok()
}

/// A hexadecimal field.
fn hex(field: &[u8]) -> Option<u32> {
    u32::from_str_radix(std::str::from_utf8(field).ok()?, 16).ok()
}

/// Idle and total time of all cores from the first line of /proc/stat.
fn parse_cpu(data: &[u8]) -> Option<(u64, u64)> {
    let line = data.split(|b| *b == b'\n').next()?;
    let mut times = fields(line.strip_prefix(b"cpu ")?);
    let (mut idle, mut total) = (0, 0);

    // user nice system idle iowait irq softirq steal; the guest columns
    // after them are already part of user and nice.
    for column in 0..8 {
        let time = number(times.next()?)?;
        total += time;

        if column == 3 || column == 4 {
            idle += time;
        }
    }

    Some((idle, total))
}

/// Busy percentage between two (idle, total) samples.
fn cpu_percent(prev: (u64, u64), now: (u64, u64)) -> u32 {
    let total = now.1.saturating_sub(prev.1);
    let idle = now.0.saturating_sub(prev.0).min(total);

    if total == 0 {
        return 0;
    }

    (((total - idle) * 100 + total / 2) / total) as u32
}

/// The kB value of a /proc/meminfo line, by its key with the colon.
fn meminfo_kb(data: &[u8], key: &[u8]) -> Option<u64> {
    data.split(|b| *b == b'\n')
        .find_map(|line| line.strip_prefix(key))
        .and_then(|rest| number(fields(rest).next()?))
}

/// Received and sent bytes of an interface from /proc/net/dev.
fn parse_net_dev(data: &[u8], iface: &str) -> Option<(u64, u64)> {
    for line in data.split(|b| *b == b'\n') {
        let Some(colon) = line.iter().position(|b| *b == b':') else {
            continue;
        };

        if line[..colon].trim_ascii() != iface.as_bytes() {
            continue;
        }

        // Eight receive columns, bytes first, then the transmit columns.
        let mut columns = fields(&line[colon + 1..]);
        let rx = number(columns.next()?)?;
        let tx = number(columns.nth(7)?)?;
        return Some((rx, tx));
    }

    None
}

/// Interface and metric of a /proc/net/route line, if it is a default route.
fn route4_entry(line: &[u8]) -> Option<(&str, u32)> {
    // Iface Destination Gateway Flags RefCnt Use Metric Mask ...
    let mut columns = fields(line);
    let name = columns.next()?;
    let dest = columns.next()?;
    let flags = hex(columns.nth(1)?)?;
    let metric = number(columns.nth(2)?)?;
    let mask = columns.next()?;
    let default = dest == b"00000000" && mask == b"00000000" && flags & RTF_UP != 0;
    default.then_some((std::str::from_utf8(name).ok()?, metric as u32))
}

/// Interface and metric of a /proc/net/ipv6_route line, if it is a usable
/// default route.
fn route6_entry(line: &[u8]) -> Option<(&str, u32)> {
    // dest prefix-len src src-len next-hop metric refcnt use flags iface
    let mut columns = fields(line);
    let prefix_len = columns.nth(1)?;
    let metric = hex(columns.nth(3)?)?;
    let flags = hex(columns.nth(2)?)?;
    let name = columns.next()?;

    // The kernel keeps an "unreachable" default on lo for when there is no
    // other.
    let usable = flags & RTF_UP != 0 && flags & RTF_REJECT == 0 && name != b"lo";

    (prefix_len == b"00" && usable).then_some((std::str::from_utf8(name).ok()?, metric))
}

/// The interface of the preferred default route in a routing table: the
/// lowest metric, with hardware first, so a VPN that takes over the default
/// route does not hide the connection that carries it.
fn best_route<'a>(data: &'a [u8], v6: bool, physical: &mut Vec<(String, bool)>) -> Option<&'a str> {
    let mut best: Option<(&str, (bool, u32))> = None;

    for line in data.split(|b| *b == b'\n') {
        let entry = if v6 {
            route6_entry(line)
        } else {
            route4_entry(line)
        };

        let Some((name, metric)) = entry else {
            continue;
        };

        let key = (!is_physical(physical, name), metric);

        if best.is_none_or(|(_, best_key)| key < best_key) {
            best = Some((name, key));
        }
    }

    best.map(|(name, _)| name)
}

/// Whether an interface is backed by a device (Wi-Fi, Ethernet, USB modem)
/// rather than by software (VPN tunnel, bridge). Looked up once per name.
fn is_physical(cache: &mut Vec<(String, bool)>, name: &str) -> bool {
    if let Some((_, physical)) = cache.iter().find(|(known, _)| known == name) {
        return *physical;
    }

    let physical = Path::new("/sys/class/net")
        .join(name)
        .join("device")
        .exists();

    // Interfaces that come and go under new names must not pile up.
    if cache.len() >= 16 {
        cache.clear();
    }

    cache.push((name.to_owned(), physical));
    physical
}

/// The file with the processor's temperature in millidegrees, and the name
/// of the sensor. The numbering under /sys changes between boots, so the
/// sensor is found by name.
fn find_temp() -> Option<(PathBuf, String)> {
    find_sensor("/sys/class/hwmon", "name", "temp1_input", &HWMON_DRIVERS)
        .or_else(|| find_sensor("/sys/class/thermal", "type", "temp", &THERMAL_ZONES))
}

/// Look through the directories in `base` for the one whose `name_file`
/// holds the earliest of `names`, and return its `value_file`.
fn find_sensor(
    base: &str,
    name_file: &str,
    value_file: &str,
    names: &[&str],
) -> Option<(PathBuf, String)> {
    let mut best: Option<(usize, PathBuf)> = None;

    for entry in fs::read_dir(base).ok()?.flatten() {
        let dir = entry.path();

        let Ok(name) = fs::read_to_string(dir.join(name_file)) else {
            continue;
        };

        let Some(rank) = names.iter().position(|n| *n == name.trim()) else {
            continue;
        };

        if best.as_ref().is_none_or(|(best_rank, _)| rank < *best_rank) {
            best = Some((rank, dir.join(value_file)));
        }
    }

    best.map(|(rank, path)| (path, names[rank].to_owned()))
}

/// The text of a reading.
fn format_value(metric: Metric, value: Option<u32>) -> String {
    let Some(value) = value else {
        return "–".into();
    };

    match metric {
        Metric::Cpu | Metric::Ram => format!("{value}%"),
        Metric::Up | Metric::Down => format_rate(value),
        Metric::Temp => format!("{value}°"),
    }
}

/// Megabits per second from tenths: one decimal below 100, none from there.
fn format_rate(tenths: u32) -> String {
    if tenths < 1000 {
        format!("{}.{}", tenths / 10, tenths % 10)
    } else {
        ((tenths + 5) / 10).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu() {
        let a = parse_cpu(b"cpu  100 0 100 700 100 0 0 0 0 0\ncpu0 1 2 3 4\n");
        assert_eq!(a, Some((800, 1000)));
        let b = parse_cpu(b"cpu  150 0 150 1400 100 100 100 0 50 0\n");
        assert_eq!(b, Some((1500, 2000)));
        assert_eq!(cpu_percent((800, 1000), (1500, 2000)), 30);
        assert_eq!(cpu_percent((800, 1000), (800, 1000)), 0);
        assert_eq!(cpu_percent((800, 1000), (800, 1100)), 100);
        assert_eq!(parse_cpu(b"cpu0 1 2 3 4 5 6 7 8\n"), None);
        assert_eq!(parse_cpu(b"cpu  1 2 3\n"), None);
    }

    #[test]
    fn meminfo() {
        let data =
            b"MemTotal:       32000000 kB\nMemFree:         1000 kB\nMemAvailable:   24000000 kB\n";
        assert_eq!(meminfo_kb(data, b"MemTotal:"), Some(32_000_000));
        assert_eq!(meminfo_kb(data, b"MemAvailable:"), Some(24_000_000));
        assert_eq!(meminfo_kb(data, b"SwapTotal:"), None);
    }

    #[test]
    fn net_dev() {
        let data = b"Inter-|   Receive  |  Transmit\n face |bytes packets|bytes packets\n    lo: 5 1 0 0 0 0 0 0 5 1 0 0 0 0 0 0\nwlan0: 1000 9 0 0 0 0 0 0 2000 8 0 0 0 0 0 0\n";
        assert_eq!(parse_net_dev(data, "wlan0"), Some((1000, 2000)));
        assert_eq!(parse_net_dev(data, "lo"), Some((5, 5)));
        assert_eq!(parse_net_dev(data, "wlan"), None);
    }

    #[test]
    fn routes() {
        let header =
            b"Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT";
        assert_eq!(route4_entry(header), None);
        let default = b"wlan0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0";
        assert_eq!(route4_entry(default), Some(("wlan0", 600)));
        let subnet = b"wlan0\t0001A8C0\t00000000\t0001\t0\t0\t600\t00FFFFFF\t0\t0\t0";
        assert_eq!(route4_entry(subnet), None);
        let zeros = "00000000000000000000000000000000";
        let v6 = format!("{zeros} 00 {zeros} 00 fe800000000000000000000000000001 00000258 00000001 00000000 00000003 wlan0");
        assert_eq!(route6_entry(v6.as_bytes()), Some(("wlan0", 600)));
        let reject =
            format!("{zeros} 00 {zeros} 00 {zeros} ffffffff 00000001 00000000 00200200       lo");
        assert_eq!(route6_entry(reject.as_bytes()), None);
        let prefix = format!("fe800000000000000000000000000000 40 {zeros} 00 {zeros} 00000100 00000001 00000000 00000001 wlan0");
        assert_eq!(route6_entry(prefix.as_bytes()), None);
    }

    #[test]
    fn route_choice() {
        let table = b"Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\n\
            tun0\t00000000\t00000000\t0003\t0\t0\t50\t00000000\n\
            wlan0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\n\
            eth0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\n";

        let mut known = vec![
            ("tun0".to_owned(), false),
            ("wlan0".to_owned(), true),
            ("eth0".to_owned(), true),
        ];

        assert_eq!(best_route(table, false, &mut known), Some("eth0"));
        let mut known = vec![("tun0".to_owned(), false)];
        let only_tunnel = b"tun0\t00000000\t00000000\t0003\t0\t0\t50\t00000000\n";
        assert_eq!(best_route(only_tunnel, false, &mut known), Some("tun0"));
        assert_eq!(best_route(b"", false, &mut known), None);
    }

    #[test]
    fn values() {
        assert_eq!(format_rate(0), "0.0");
        assert_eq!(format_rate(3), "0.3");
        assert_eq!(format_rate(124), "12.4");
        assert_eq!(format_rate(999), "99.9");
        assert_eq!(format_rate(1000), "100");
        assert_eq!(format_rate(12346), "1235");
        assert_eq!(format_value(Metric::Cpu, Some(7)), "7%");
        assert_eq!(format_value(Metric::Temp, Some(48)), "48°");
        assert_eq!(format_value(Metric::Down, None), "–");
    }
}
