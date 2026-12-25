//! Configuration loading.
//!
//! The defaults live in `default-config.toml`, which is embedded in the
//! binaries. The user's `~/.config/glue/config.toml` is merged on top of it
//! table by table, so it only has to contain overrides.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub const DEFAULT_CONFIG: &str = include_str!("../default-config.toml");

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub general: General,
    pub appearance: Appearance,
    pub snap: Snap,
    pub mouse: Mouse,
    pub keyboard: Keyboard,
    pub input: Input,
    pub bindings: BTreeMap<String, String>,
    pub panel: Panel,
    pub launcher: Launcher,
    pub clipboard: Clipboard,
    pub notifications: Notifications,
    pub polkit: Polkit,
    pub desktop: Desktop,
    pub calendar: Calendar,
    pub lock: Lock,
    pub idle: Idle,
    /// Settings of the monitors, by what stands for one: its make, model and
    /// serial number (`monitor_identity`), or its connector ("DP-1").
    pub monitor: BTreeMap<String, Monitor>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct General {
    pub workspaces: u32,
    pub wrap_workspaces: bool,
    pub remember_windows: bool,
    pub autostart: Vec<String>,
    pub cursor_theme: String,
    pub cursor_size: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Appearance {
    pub border_width: i32,
    pub border_focused: Color,
    pub border_unfocused: Color,
    pub gap: i32,
    /// Height of the title bar given to windows without one of their own;
    /// 0 turns title bars off.
    pub titlebar_height: i32,
    pub titlebar_font: String,
    pub titlebar_background: Color,
    pub titlebar_foreground: Color,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snap {
    pub edge_threshold: i32,
    pub corner_size: i32,
    pub preview_color: Color,
    pub magnet: i32,
    pub top_maximizes: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mouse {
    pub modifier: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Keyboard {
    pub layouts: Vec<String>,
    pub labels: Vec<String>,
    pub variants: Vec<String>,
    pub options: String,
    pub model: String,
    pub repeat_rate: i32,
    pub repeat_delay: i32,
    pub numlock: bool,
}

impl Keyboard {
    /// Text to show for the layout at `index`.
    pub fn label(&self, index: usize) -> String {
        self.labels
            .get(index)
            .filter(|l| !l.is_empty())
            .or_else(|| self.layouts.get(index))
            .cloned()
            .unwrap_or_else(|| "??".into())
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub tap_to_click: bool,
    pub natural_scroll: bool,
    pub disable_while_typing: bool,
    pub pointer_speed: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Panel {
    pub height: i32,
    pub font_size: i32,
    pub icon_size: i32,
    pub item_width: i32,
    pub tray_icon_size: i32,
    pub pinned: Vec<String>,
    pub volume_step: u32,
    pub volume_max: u32,
    /// Shell command behind the mixer button of the clock's popup.
    pub mixer_command: String,
    /// Shell command behind the screenshot button of the clock's popup.
    pub screenshot_command: String,
    pub modules: Vec<String>,
    /// Seconds between two samples of the system monitors.
    pub monitor_interval: u32,
    /// Shell command run on a click on the cpu, ram and temp monitors, and
    /// behind the system monitor button of the clock's popup.
    pub monitor_command: String,
    /// Shell command run on a click on the network monitors, and behind the
    /// network monitor button of the clock's popup.
    pub network_command: String,
    /// Battery charge in percent from which the low battery warning is
    /// given; 0 for no warning.
    pub battery_low: u32,
    /// The same for the critical warning.
    pub battery_critical: u32,
    /// Briefly show the new workspace in the middle of the monitor on a switch.
    pub workspace_indicator: bool,
    /// Show the windows that Alt+Tab steps through while it does.
    pub window_switcher: bool,
    pub accent: Color,
    pub background: Color,
    pub foreground: Color,
}

/// The application launcher, shown by glue-panel on the `launcher` action.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launcher {
    /// Width in pixels.
    pub width: i32,
    /// Applications shown at once; the list scrolls beyond that.
    pub rows: u32,
    /// Command that runs terminal programs (`Terminal=true`); the program's
    /// own command is added at its end.
    pub terminal: String,
}

/// The clipboard history, kept by glue-panel and shown on the `clipboard`
/// action.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clipboard {
    pub enabled: bool,
    /// Width in pixels.
    pub width: i32,
    /// Items shown at once; the list scrolls beyond that.
    pub rows: u32,
    /// Items kept; the oldest ones go when there are more.
    pub max_items: u32,
    /// Texts longer than this many characters are not kept.
    pub max_length: u32,
    /// Take the white space off the ends of what is copied.
    pub trim: bool,
    /// Look up the page title of the links that are copied.
    pub titles: bool,
}

/// Desktop notifications, served and shown by glue-panel.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notifications {
    pub enabled: bool,
    /// Corner of the focused monitor the popups stack in.
    pub position: Corner,
    /// Seconds a popup stays when the application does not say; 0 keeps it
    /// until it is dismissed.
    pub timeout: u32,
    /// Popups shown at once; the oldest ones leave when there are more.
    pub max_visible: u32,
    /// Popup width in pixels.
    pub width: i32,
    /// Notifications kept in the history of the clock popup.
    pub history: u32,
}

/// Password prompts for privileged actions (polkit), shown by glue-panel.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Polkit {
    pub enabled: bool,
}

/// A corner of a monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    /// Whether it is one of the two upper corners.
    pub fn is_top(self) -> bool {
        matches!(self, Corner::TopLeft | Corner::TopRight)
    }

    /// Whether it is one of the two left corners.
    pub fn is_left(self) -> bool {
        matches!(self, Corner::TopLeft | Corner::BottomLeft)
    }
}

/// The desktop behind all windows, drawn by glue-panel.
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "RawDesktop")]
pub struct Desktop {
    /// Image file; empty for the plain `color`.
    pub wallpaper: String,
    /// Overrides of `wallpaper` from the `wallpaper_<N>` keys, by zero-based
    /// workspace. An empty file name means the plain `color`.
    pub workspace_wallpapers: BTreeMap<u32, String>,
    pub wallpaper_mode: WallpaperMode,
    pub color: Color,
}

impl Desktop {
    /// Image file for a (zero-based) workspace; empty for the plain `color`.
    pub fn wallpaper_for(&self, workspace: u32) -> &str {
        self.workspace_wallpapers
            .get(&workspace)
            .unwrap_or(&self.wallpaper)
    }
}

/// `[desktop]` as written in the file. The `wallpaper_<N>` keys have no fixed
/// names, so they are collected in `rest` and checked by hand; this replaces
/// `deny_unknown_fields`, which serde cannot combine with `flatten`.
#[derive(Deserialize)]
struct RawDesktop {
    wallpaper: String,
    wallpaper_mode: WallpaperMode,
    color: Color,
    #[serde(flatten)]
    rest: BTreeMap<String, toml::Value>,
}

impl TryFrom<RawDesktop> for Desktop {
    type Error = String;

    fn try_from(raw: RawDesktop) -> Result<Desktop, String> {
        let mut workspace_wallpapers = BTreeMap::new();

        for (key, value) in raw.rest {
            let number = key
                .strip_prefix("wallpaper_")
                .and_then(|n| n.parse::<u32>().ok())
                .ok_or_else(|| format!("unknown field `{key}` in [desktop]"))?;

            if number == 0 {
                return Err(format!("`{key}` in [desktop]: workspaces start at 1"));
            }

            let toml::Value::String(file) = value else {
                return Err(format!("`{key}` in [desktop] must be a string"));
            };

            workspace_wallpapers.insert(number - 1, file);
        }

        Ok(Desktop {
            wallpaper: raw.wallpaper,
            workspace_wallpapers,
            wallpaper_mode: raw.wallpaper_mode,
            color: raw.color,
        })
    }
}

/// The calendar, a program of its own (glue-calendar).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Calendar {
    /// The day the weeks start with.
    pub first_day: Weekday,
    /// The days shown as the weekend.
    pub weekend: Vec<Weekday>,
    /// Show the number of each week next to it.
    pub week_numbers: bool,
    /// Decides the names of the seasons and the side the moon is lit on.
    pub hemisphere: Hemisphere,
}

/// The lock screen, a program of its own (glue-lock).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    /// Show the desktop's wallpaper, blurred and dimmed, behind it all.
    pub wallpaper: bool,
    /// Show what is playing, with its buttons, and the volume.
    pub media: bool,
    /// Lock before the machine sleeps, so that it wakes up locked.
    pub on_sleep: bool,
    /// Show a button that puts the machine to sleep from the lock screen.
    pub sleep_button: bool,
}

/// What happens when nobody touches the machine (glue-panel).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Idle {
    /// Minutes until the screen is locked; 0 for never.
    pub lock: u32,
    /// Minutes until the screens are turned off; 0 for never.
    pub screen_off: u32,
}

/// What is asked of one monitor (gluewm). What is left out stays the way
/// the compositor, or another program, has it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Monitor {
    /// false turns the monitor off and takes it out of the desktop.
    pub enabled: Option<bool>,
    pub mode: Option<MonitorMode>,
    pub scale: Option<f64>,
    pub position: Option<MonitorPosition>,
    pub rotate: Option<Rotate>,
    /// Variable refresh rate (adaptive sync).
    pub vrr: Option<bool>,
}

/// A resolution and refresh rate, written "2560x1440" or "2560x1440@144".
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorMode {
    pub width: i32,
    pub height: i32,
    /// In Hz; without one the monitor's best rate for the size is used.
    pub refresh: Option<f64>,
}

impl MonitorMode {
    pub fn parse(s: &str) -> Option<MonitorMode> {
        let (size, refresh) = match s.split_once('@') {
            Some((size, refresh)) => (size, Some(refresh.trim().parse::<f64>().ok()?)),
            None => (s, None),
        };

        let (width, height) = size.split_once('x')?;
        let width = width.trim().parse::<i32>().ok()?;
        let height = height.trim().parse::<i32>().ok()?;
        let refresh_ok = refresh.is_none_or(|r| r.is_finite() && r > 0.0 && r <= 1000.0);

        (width > 0 && height > 0 && refresh_ok).then_some(MonitorMode {
            width,
            height,
            refresh,
        })
    }
}

impl std::fmt::Display for MonitorMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}x{}", self.width, self.height)?;

        match self.refresh {
            Some(refresh) => write!(f, "@{}", (refresh * 1000.0).round() / 1000.0),
            None => Ok(()),
        }
    }
}

impl<'de> Deserialize<'de> for MonitorMode {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;

        MonitorMode::parse(&s).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "invalid mode {s:?}, expected \"1920x1080\" or \"1920x1080@60\""
            ))
        })
    }
}

/// Where the top left corner of a monitor is among the others, written
/// "1920,0": in the pixels windows are placed in (after scaling).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorPosition {
    pub x: i32,
    pub y: i32,
}

impl MonitorPosition {
    pub fn parse(s: &str) -> Option<MonitorPosition> {
        let (x, y) = s.split_once(',')?;
        let x = x.trim().parse::<i32>().ok()?;
        let y = y.trim().parse::<i32>().ok()?;
        let range = -100_000..=100_000;
        (range.contains(&x) && range.contains(&y)).then_some(MonitorPosition { x, y })
    }
}

impl std::fmt::Display for MonitorPosition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{},{}", self.x, self.y)
    }
}

impl<'de> Deserialize<'de> for MonitorPosition {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;

        MonitorPosition::parse(&s).ok_or_else(|| {
            serde::de::Error::custom(format!("invalid position {s:?}, expected \"1920,0\""))
        })
    }
}

/// How the picture of a monitor is turned (clockwise) and mirrored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rotate {
    #[default]
    #[serde(rename = "normal")]
    Normal,
    #[serde(rename = "90")]
    R90,
    #[serde(rename = "180")]
    R180,
    #[serde(rename = "270")]
    R270,
    #[serde(rename = "flipped")]
    Flipped,
    #[serde(rename = "flipped-90")]
    Flipped90,
    #[serde(rename = "flipped-180")]
    Flipped180,
    #[serde(rename = "flipped-270")]
    Flipped270,
}

impl Rotate {
    pub const ALL: [Rotate; 8] = [
        Rotate::Normal,
        Rotate::R90,
        Rotate::R180,
        Rotate::R270,
        Rotate::Flipped,
        Rotate::Flipped90,
        Rotate::Flipped180,
        Rotate::Flipped270,
    ];

    /// The way it is written in config.toml.
    pub fn as_str(self) -> &'static str {
        match self {
            Rotate::Normal => "normal",
            Rotate::R90 => "90",
            Rotate::R180 => "180",
            Rotate::R270 => "270",
            Rotate::Flipped => "flipped",
            Rotate::Flipped90 => "flipped-90",
            Rotate::Flipped180 => "flipped-180",
            Rotate::Flipped270 => "flipped-270",
        }
    }

    /// Whether width and height trade places.
    pub fn is_sideways(self) -> bool {
        matches!(
            self,
            Rotate::R90 | Rotate::R270 | Rotate::Flipped90 | Rotate::Flipped270
        )
    }
}

/// Smallest and largest scale a monitor can be given.
pub const MONITOR_SCALE_RANGE: (f64, f64) = (0.5, 4.0);

/// What stands for a monitor wherever it is plugged in: its make, model and
/// serial number. `None` for a monitor that says none of them; its connector
/// is all there is to go by then.
pub fn monitor_identity(make: &str, model: &str, serial: &str) -> Option<String> {
    let parts: Vec<&str> = [make, model, serial]
        .into_iter()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();

    (!parts.is_empty()).then(|| parts.join(" "))
}

/// A day of the week.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Weekday {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl Weekday {
    /// Its place in a week that starts on Monday, from 0.
    pub fn index(self) -> u32 {
        self as u32
    }
}

/// A half of the Earth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Hemisphere {
    North,
    South,
}

/// How a wallpaper that does not match the monitor's shape is fitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WallpaperMode {
    /// Cover the whole monitor, cropping what does not fit.
    Fill,
    /// Show the whole image, leaving bars in `color`.
    Fit,
    /// Distort the image to the monitor's shape.
    Stretch,
}

/// An RGBA color parsed from "#rrggbb" or "#rrggbbaa".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub fn parse(s: &str) -> Option<Color> {
        let h = s.strip_prefix('#')?;

        if !h.is_ascii() || (h.len() != 6 && h.len() != 8) {
            return None;
        }

        let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();

        Some(Color {
            r: byte(0)?,
            g: byte(2)?,
            b: byte(4)?,
            a: if h.len() == 8 { byte(6)? } else { 255 },
        })
    }

    /// Premultiplied components scaled to the full u32 range, as wanted by
    /// river's set_borders and by wp_single_pixel_buffer.
    pub fn premultiplied_u32(self) -> (u32, u32, u32, u32) {
        let a = self.a as u64;

        let scale = |c: u8| -> u32 {
            let pre = c as u64 * a; // 0..=255*255
            ((pre * u32::MAX as u64) / (255 * 255)) as u32
        };

        let alpha = ((a * u32::MAX as u64) / 255) as u32;
        (scale(self.r), scale(self.g), scale(self.b), alpha)
    }

    /// CSS `rgba()` notation.
    pub fn css(self) -> String {
        format!(
            "rgba({}, {}, {}, {:.3})",
            self.r,
            self.g,
            self.b,
            self.a as f64 / 255.0
        )
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;

        Color::parse(&s).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "invalid color {s:?}, expected \"#rrggbb\" or \"#rrggbbaa\""
            ))
        })
    }
}

/// `$XDG_CONFIG_HOME/glue/config.toml`, usually `~/.config/glue/config.toml`.
pub fn config_path() -> PathBuf {
    xdg_dir("XDG_CONFIG_HOME", ".config").join("glue/config.toml")
}

/// `$XDG_STATE_HOME/glue`, usually `~/.local/state/glue`.
pub fn state_dir() -> PathBuf {
    xdg_dir("XDG_STATE_HOME", ".local/state").join("glue")
}

/// `$XDG_DATA_HOME/glue`, usually `~/.local/share/glue`: what the user wrote
/// and would not want to lose, unlike the state directory.
pub fn data_dir() -> PathBuf {
    xdg_dir("XDG_DATA_HOME", ".local/share").join("glue")
}

/// The user's home directory; `/` when `$HOME` is not set.
pub fn home_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into()))
}

/// An XDG base directory: `$var`, or `fallback` under the home directory
/// when it is unset or empty.
pub fn xdg_dir(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home_dir().join(fallback),
    }
}

/// The keys of a binding ("Super+Shift+Left") in a form that is the same
/// however they are spelled: its modifiers as bits, whatever their names,
/// order and case, and the name of the key in lower case. `None` for what
/// has no key or a modifier that is not one. Whether there is a key of that
/// name is not looked at.
pub fn binding_keys(spec: &str) -> Option<(u8, String)> {
    let mut parts: Vec<&str> = spec.split('+').map(str::trim).collect();
    let key = parts.pop().filter(|key| !key.is_empty())?;
    let mut modifiers = 0;

    // The names gluewm takes (keys.rs).
    for part in parts {
        modifiers |= match part.to_ascii_lowercase().as_str() {
            "super" | "win" | "logo" | "mod4" | "meta" => 1,
            "ctrl" | "control" => 2,
            "alt" | "mod1" => 4,
            "shift" => 8,
            _ => return None,
        };
    }

    Some((modifiers, key.to_lowercase()))
}

/// Take the default bindings out of `base` whose keys the user's file binds
/// under another spelling ("super+Q" for "Super+q"). Merging goes by the
/// text of the key, so both would stay: binding the keys to `none` would
/// not take the default away, and any other action would leave the keys
/// bound twice.
fn drop_respelled_bindings(base: &mut toml::Table, user: &toml::Table) {
    let (Some(toml::Value::Table(defaults)), Some(toml::Value::Table(own))) =
        (base.get_mut("bindings"), user.get("bindings"))
    else {
        return;
    };

    let own: Vec<(u8, String)> = own.keys().filter_map(|spec| binding_keys(spec)).collect();
    defaults.retain(|spec, _| binding_keys(spec).is_none_or(|keys| !own.contains(&keys)));
}

/// Put `over` on top of `base`, table by table.
fn merge(base: &mut toml::Table, over: toml::Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(b)), toml::Value::Table(o)) => merge(b, o),
            (_, v) => {
                base.insert(key, v);
            }
        }
    }
}

/// The embedded defaults as a TOML table.
fn default_table() -> toml::Table {
    toml::from_str(DEFAULT_CONFIG).expect("built-in default config is valid TOML")
}

impl Config {
    /// The built-in defaults.
    pub fn defaults() -> Config {
        default_table()
            .try_into()
            .expect("built-in default config has every field")
    }

    /// Defaults with `user_toml` merged on top.
    pub fn from_user_str(user_toml: &str) -> Result<Config, String> {
        let mut base = default_table();
        let user: toml::Table = toml::from_str(user_toml).map_err(|e| e.to_string())?;
        drop_respelled_bindings(&mut base, &user);
        merge(&mut base, user);

        let mut cfg: Config = base
            .try_into()
            .map_err(|e: toml::de::Error| e.to_string())?;

        cfg.sanitize();
        Ok(cfg)
    }

    /// Load the user's config. A missing file gives the defaults. A broken
    /// file also gives the defaults, plus the error so it can be reported:
    /// a typo must never keep the session from starting.
    pub fn load() -> (Config, Option<String>) {
        let path = config_path();

        let loaded = match std::fs::read_to_string(&path) {
            Ok(text) => Config::from_user_str(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::defaults()),
            Err(e) => Err(e.to_string()),
        };

        match loaded {
            Ok(cfg) => (cfg, None),
            Err(e) => (
                Config::defaults(),
                Some(format!("{}: {}", path.display(), e)),
            ),
        }
    }

    /// Bring every number into the range the programs can work with.
    fn sanitize(&mut self) {
        self.general.workspaces = self.general.workspaces.clamp(1, 32);
        self.general.cursor_size = self.general.cursor_size.clamp(8, 512);
        self.appearance.border_width = self.appearance.border_width.clamp(0, 64);
        self.appearance.gap = self.appearance.gap.clamp(0, 256);
        let titlebar = self.appearance.titlebar_height;

        // Anything too small to hold the buttons means "off".
        self.appearance.titlebar_height = if titlebar < 16 { 0 } else { titlebar.min(96) };

        self.snap.edge_threshold = self.snap.edge_threshold.clamp(1, 400);
        self.snap.corner_size = self.snap.corner_size.clamp(1, 2000);
        self.snap.magnet = self.snap.magnet.clamp(0, 200);
        self.keyboard.repeat_rate = self.keyboard.repeat_rate.clamp(0, 200);
        self.keyboard.repeat_delay = self.keyboard.repeat_delay.clamp(0, 5000);

        // `nan` is valid TOML and survives clamp().
        if self.input.pointer_speed.is_nan() {
            self.input.pointer_speed = 0.0;
        }

        self.input.pointer_speed = self.input.pointer_speed.clamp(-1.0, 1.0);

        if self.keyboard.layouts.is_empty() {
            self.keyboard.layouts.push("us".into());
        }

        self.panel.height = self.panel.height.clamp(24, 200);
        self.panel.font_size = self.panel.font_size.clamp(8, 64);
        self.panel.icon_size = self.panel.icon_size.clamp(12, 180);
        self.panel.item_width = self.panel.item_width.max(self.panel.icon_size + 4);
        self.panel.tray_icon_size = self.panel.tray_icon_size.clamp(12, 128);
        self.panel.volume_step = self.panel.volume_step.clamp(1, 50);
        self.panel.volume_max = self.panel.volume_max.clamp(10, 200);
        self.panel.monitor_interval = self.panel.monitor_interval.clamp(1, 60);
        self.panel.battery_low = self.panel.battery_low.clamp(0, 100);
        self.panel.battery_critical = self.panel.battery_critical.clamp(0, 100);
        self.launcher.width = self.launcher.width.clamp(320, 2000);
        self.launcher.rows = self.launcher.rows.clamp(1, 30);
        self.clipboard.width = self.clipboard.width.clamp(320, 4000);
        self.clipboard.rows = self.clipboard.rows.clamp(1, 30);
        self.clipboard.max_items = self.clipboard.max_items.clamp(1, 10000);
        self.clipboard.max_length = self.clipboard.max_length.clamp(1, 1_000_000);
        self.notifications.timeout = self.notifications.timeout.clamp(0, 3600);
        self.notifications.max_visible = self.notifications.max_visible.clamp(1, 20);
        self.notifications.width = self.notifications.width.clamp(240, 1000);
        self.notifications.history = self.notifications.history.clamp(0, 500);
        let (scale_min, scale_max) = MONITOR_SCALE_RANGE;

        for monitor in self.monitor.values_mut() {
            // `nan` is valid TOML and survives clamp().
            monitor.scale = monitor
                .scale
                .filter(|scale| !scale.is_nan())
                .map(|scale| scale.clamp(scale_min, scale_max));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_parse() {
        let c = Config::defaults();
        assert_eq!(c.general.workspaces, 4);

        for (key, action) in &c.bindings {
            assert!(
                crate::Action::parse(action).is_ok(),
                "default binding {key} has bad action {action}"
            );
        }
    }

    #[test]
    fn overrides_merge() {
        let c = Config::from_user_str(
            "[appearance]\nborder_width = 5\n[bindings]\n\"Super+q\" = \"none\"\n\"Super+x\" = \"close\"\n",
        )
        .unwrap();

        assert_eq!(c.appearance.border_width, 5);
        assert_eq!(c.appearance.gap, 0);
        assert_eq!(c.bindings["Super+q"], "none");
        assert_eq!(c.bindings["Super+x"], "close");
        assert_eq!(c.bindings["Super+KP_5"], "maximize");
    }

    #[test]
    fn respelled_bindings_replace_the_default() {
        let c = Config::from_user_str("[bindings]\n\"super + Q\" = \"none\"\n").unwrap();
        assert!(!c.bindings.contains_key("Super+q"));
        assert_eq!(c.bindings["super + Q"], "none");
        assert_eq!(c.bindings["Super+KP_5"], "maximize");
        let c = Config::from_user_str("[bindings]\n\"WIN+kp_5\" = \"close\"\n").unwrap();
        assert!(!c.bindings.contains_key("Super+KP_5"));

        assert_eq!(
            binding_keys("Ctrl+Shift+x"),
            binding_keys("shift+control+X")
        );

        assert_eq!(binding_keys("Hyper+x"), None);
        assert_eq!(binding_keys("Super+"), None);
    }

    #[test]
    fn pointer_speed_is_always_a_number() {
        let c = Config::from_user_str("[input]\npointer_speed = nan\n").unwrap();
        assert_eq!(c.input.pointer_speed, 0.0);
        let c = Config::from_user_str("[input]\npointer_speed = inf\n").unwrap();
        assert_eq!(c.input.pointer_speed, 1.0);
    }

    #[test]
    fn unknown_key_is_an_error() {
        assert!(Config::from_user_str("[appearance]\nborder = 5\n").is_err());
    }

    #[test]
    fn notifications() {
        let c = Config::defaults();
        assert!(c.notifications.enabled);
        assert_eq!(c.notifications.position, Corner::BottomRight);

        let c = Config::from_user_str(
            "[notifications]\nposition = \"top-left\"\nmax_visible = 0\nwidth = 5\n",
        )
        .unwrap();

        assert_eq!(c.notifications.position, Corner::TopLeft);
        assert_eq!(c.notifications.max_visible, 1);
        assert_eq!(c.notifications.width, 240);
        assert!(Config::from_user_str("[notifications]\nposition = \"middle\"\n").is_err());
    }

    #[test]
    fn launcher() {
        let c = Config::defaults();
        assert_eq!(c.bindings["Super+space"], "launcher");
        let c = Config::from_user_str("[launcher]\nrows = 0\nterminal = \"foot\"\n").unwrap();
        assert_eq!(c.launcher.rows, 1);
        assert_eq!(c.launcher.terminal, "foot");
    }

    #[test]
    fn clipboard() {
        let c = Config::defaults();
        assert_eq!(c.bindings["Ctrl+grave"], "clipboard");
        assert!(c.clipboard.enabled);
        let c = Config::from_user_str("[clipboard]\nmax_items = 0\ntitles = false\n").unwrap();
        assert_eq!(c.clipboard.max_items, 1);
        assert!(!c.clipboard.titles);
    }

    #[test]
    fn polkit() {
        assert!(Config::defaults().polkit.enabled);
        let c = Config::from_user_str("[polkit]\nenabled = false\n").unwrap();
        assert!(!c.polkit.enabled);
    }

    #[test]
    fn calendar() {
        let c = Config::defaults();
        assert_eq!(c.calendar.first_day, Weekday::Monday);
        assert_eq!(c.calendar.weekend, [Weekday::Saturday, Weekday::Sunday]);

        let c = Config::from_user_str(
            "[calendar]\nfirst_day = \"sunday\"\nweekend = [\"friday\"]\nhemisphere = \"south\"\n",
        )
        .unwrap();

        assert_eq!(c.calendar.first_day.index(), 6);
        assert_eq!(c.calendar.weekend, [Weekday::Friday]);
        assert_eq!(c.calendar.hemisphere, Hemisphere::South);
        assert!(Config::from_user_str("[calendar]\nfirst_day = \"someday\"\n").is_err());
    }

    #[test]
    fn lock() {
        let c = Config::defaults();
        assert_eq!(c.bindings["Super+l"], "spawn glue-lock");
        assert!(c.lock.wallpaper && c.lock.media && c.lock.on_sleep && c.lock.sleep_button);
        let user = "[lock]\nmedia = false\non_sleep = false\nsleep_button = false\n";
        let c = Config::from_user_str(user).unwrap();
        assert!(c.lock.wallpaper && !c.lock.media && !c.lock.on_sleep && !c.lock.sleep_button);
        assert!(Config::from_user_str("[lock]\nblur = 3\n").is_err());
    }

    #[test]
    fn idle() {
        let c = Config::defaults();
        assert_eq!((c.idle.lock, c.idle.screen_off), (10, 15));
        let c = Config::from_user_str("[idle]\nlock = 0\n").unwrap();
        assert_eq!((c.idle.lock, c.idle.screen_off), (0, 15));
        assert!(Config::from_user_str("[idle]\nlock = -1\n").is_err());
        assert!(Config::from_user_str("[idle]\nsuspend = 30\n").is_err());
    }

    #[test]
    fn monitors() {
        assert!(Config::defaults().monitor.is_empty());

        let c = Config::from_user_str(
            "[monitor.\"DP-1\"]\nmode = \"2560x1440@143.9\"\nscale = 9\nrotate = \"90\"\n\
             [monitor.\"Dell U2720Q 7XK2F\"]\nposition = \"-1920, 0\"\nenabled = false\n",
        )
        .unwrap();

        let dp = &c.monitor["DP-1"];
        let mode = dp.mode.unwrap();
        assert_eq!(
            (mode.width, mode.height, mode.refresh),
            (2560, 1440, Some(143.9))
        );
        assert_eq!(mode.to_string(), "2560x1440@143.9");
        assert_eq!(dp.scale, Some(4.0));
        assert_eq!(dp.rotate, Some(Rotate::R90));
        assert_eq!((dp.enabled, dp.position, dp.vrr), (None, None, None));
        let dell = &c.monitor["Dell U2720Q 7XK2F"];
        assert_eq!(dell.position, Some(MonitorPosition { x: -1920, y: 0 }));
        assert_eq!(dell.enabled, Some(false));
        let c = Config::from_user_str("[monitor.a]\nscale = nan\nmode = \"800x600\"\n").unwrap();
        assert_eq!(c.monitor["a"].scale, None);
        assert_eq!(c.monitor["a"].mode.unwrap().to_string(), "800x600");
        assert!(Config::from_user_str("[monitor.a]\nmode = \"800\"\n").is_err());
        assert!(Config::from_user_str("[monitor.a]\nmode = \"0x600\"\n").is_err());
        assert!(Config::from_user_str("[monitor.a]\nposition = \"left\"\n").is_err());
        assert!(Config::from_user_str("[monitor.a]\nrotate = \"45\"\n").is_err());
        assert!(Config::from_user_str("[monitor.a]\nscal = 2\n").is_err());
        assert_eq!(
            monitor_identity(" Dell ", "", "7XK2F"),
            Some("Dell 7XK2F".into())
        );
        assert_eq!(monitor_identity("", " ", ""), None);
    }

    #[test]
    fn workspace_wallpapers() {
        let c = Config::from_user_str(
            "[desktop]\nwallpaper = \"a.png\"\nwallpaper_3 = \"c.png\"\nwallpaper_2 = \"\"\n",
        )
        .unwrap();

        assert_eq!(c.desktop.wallpaper_for(0), "a.png");
        assert_eq!(c.desktop.wallpaper_for(1), "");
        assert_eq!(c.desktop.wallpaper_for(2), "c.png");
        assert!(Config::from_user_str("[desktop]\nwallpaper_0 = \"a.png\"\n").is_err());
        assert!(Config::from_user_str("[desktop]\nwallpaper_x = \"a.png\"\n").is_err());
        assert!(Config::from_user_str("[desktop]\nwallpaper_1 = 5\n").is_err());
        assert!(Config::from_user_str("[desktop]\nwalpaper = \"a.png\"\n").is_err());
    }

    #[test]
    fn colors() {
        assert_eq!(
            Color::parse("#ff000080"),
            Some(Color {
                r: 255,
                g: 0,
                b: 0,
                a: 128
            })
        );

        assert_eq!(Color::parse("ff0000"), None);
        let (r, _, _, a) = Color::parse("#ffffff").unwrap().premultiplied_u32();
        assert_eq!((r, a), (u32::MAX, u32::MAX));
    }
}
