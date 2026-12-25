//! IPC between gluewm and its clients (glue-panel, gluectl).
//!
//! A Unix stream socket carrying one JSON object per line in each direction.
//! Clients send [`Request`]s. gluewm answers each `action` and `get` with one
//! [`Reply`]; after `subscribe` it additionally pushes a `state` reply every
//! time something changes, a `launcher` or `clipboard` reply every time the
//! action of that name runs, and a `dismiss` reply every time a layer surface
//! takes the keyboard for itself. `layout` is answered with one `layout` reply,
//! `rules` with one `rules` reply, `monitors` with one `monitors` reply. A
//! `window-menu` reply is pushed when the menu of a window is asked for.
//! `hold-keys` is answered with `ok` and lasts for as long as the connection
//! it came on.

use crate::config::Rotate;
use crate::rules::Rule;
use crate::SnapZone;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum Request {
    /// Send the current state now and again whenever it changes.
    Subscribe,
    /// Send the current state once.
    Get,
    /// Say once where the monitors and the visible windows are on screen
    /// (for screenshot tools and the like). Not part of the state, so that
    /// moving a window does not wake every subscriber.
    Layout,
    /// Run an action (same grammar as key bindings), optionally on a
    /// specific window instead of the focused one.
    Action {
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<u64>,
    },
    /// Send the window rules once.
    Rules,
    /// Put a window rule in the place of the one for the same windows (same
    /// app id and title), and save the rules. A rule that sets nothing
    /// removes the one it stands for.
    SetRule { rule: Rule },
    /// Send the monitors once: the ones that are plugged in, with the modes
    /// they offer and how they are set.
    Monitors,
    /// Leave the key bindings off for as long as this connection is open, so
    /// that every key reaches the focused window: for a program that asks
    /// for the keys of a binding to be pressed (glue-settings). Tied to the
    /// connection so that a program that dies cannot leave them off.
    HoldKeys,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Reply {
    State(State),
    Layout(Layout),
    /// Pushed to subscribers when the `launcher` action runs: the one that
    /// has an application launcher (glue-panel) shows it, or hides it.
    Launcher,
    /// Pushed to subscribers when the `clipboard` action runs: the one that
    /// keeps a clipboard history (glue-panel) shows it, or hides it.
    Clipboard,
    /// Pushed to subscribers when a layer surface takes the keyboard for
    /// itself (a screenshot overlay, the launcher, a password prompt) or a
    /// new window opens: the one that has popups open (glue-panel) closes
    /// them.
    Dismiss,
    /// Pushed to subscribers when the menu of a window is asked for (right
    /// click on its title bar, the `window-menu` action): the one that has
    /// window menus (glue-panel) shows it at this place, in the coordinates
    /// the outputs are positioned in.
    WindowMenu {
        window: u64,
        x: i32,
        y: i32,
    },
    /// The window rules, in the order of rules.toml.
    Rules {
        rules: Vec<Rule>,
    },
    /// The monitors that are plugged in, the ones turned off included.
    Monitors {
        monitors: Vec<MonitorState>,
    },
    Ok,
    Error {
        message: String,
    },
}

impl Reply {
    /// An `error` reply with the given message.
    pub fn error(message: impl Into<String>) -> Reply {
        Reply::Error {
            message: message.into(),
        }
    }
}

/// Encode a request or reply as one line of the wire format.
pub fn to_line<T: Serialize>(message: &T) -> serde_json::Result<Vec<u8>> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    Ok(line)
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub outputs: Vec<OutputState>,
    pub windows: Vec<WindowState>,
    /// Number of workspaces per output.
    pub workspaces: u32,
    /// Configured keyboard layout names, in order.
    pub layouts: Vec<String>,
    /// Display labels matching `layouts`.
    pub layout_labels: Vec<String>,
    /// Index of the active layout.
    pub layout: u32,
    /// Problem with config.toml, if any (defaults are in use then).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_error: Option<String>,
    /// Counts the reloads of config.toml, so clients can re-read it too.
    #[serde(default)]
    pub config_serial: u32,
    /// The windows `focus-next` / `focus-prev` are stepping through, for as
    /// long as that goes on: what a window switcher (glue-panel) shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switcher: Option<SwitcherState>,
}

/// A run of `focus-next` / `focus-prev` in progress.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SwitcherState {
    /// The output whose windows are stepped through.
    pub output: u64,
    /// The windows in the order they are stepped through: most recently
    /// used first, as of when the run began.
    pub windows: Vec<u64>,
    /// The window the run is on, which has the focus.
    pub selected: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OutputState {
    pub id: u64,
    /// Connector name such as "eDP-1", when known.
    pub name: Option<String>,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// Zero-based workspace shown on this output.
    pub workspace: u32,
    /// Whether this is the output that keyboard actions currently target.
    pub active: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub id: u64,
    pub app_id: String,
    pub title: String,
    pub pid: i32,
    pub output: Option<u64>,
    pub workspace: u32,
    pub focused: bool,
    pub above: bool,
    pub sticky: bool,
    pub maximized: bool,
    /// The zone the window is snapped to, if it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snap: Option<SnapZone>,
    pub fullscreen: bool,
    pub minimized: bool,
    /// Windows with a parent are dialogs; taskbars usually skip them.
    pub has_parent: bool,
}

/// A rectangle in the compositor's logical coordinates, the ones the
/// outputs are positioned in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Where things are on screen right now.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub outputs: Vec<OutputState>,
    /// The windows that are shown, topmost first.
    pub windows: Vec<WindowLayout>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowLayout {
    pub id: u64,
    pub output: Option<u64>,
    pub focused: bool,
    /// The whole window: content, title bar and border.
    pub frame: Rect,
    /// What the application draws.
    pub content: Rect,
}

/// A monitor that is plugged in, and how it is set.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MonitorState {
    /// Connector name such as "eDP-1".
    pub name: String,
    pub description: String,
    pub make: String,
    pub model: String,
    pub serial: String,
    /// The name of the `[monitor."..."]` section of config.toml that means
    /// this monitor wherever it is plugged in; the connector name for a
    /// monitor that does not say what it is, or says the same as another.
    pub identity: String,
    /// Whether a section of config.toml is in use for it.
    pub configured: bool,
    pub enabled: bool,
    pub modes: Vec<MonitorModeState>,
    /// Top left corner, in the coordinates windows are placed in.
    pub x: i32,
    pub y: i32,
    pub scale: f64,
    pub rotate: Rotate,
    /// Variable refresh rate; `None` when the compositor does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vrr: Option<bool>,
    /// Size of the panel in millimeters; 0 when unknown.
    pub physical_width: i32,
    pub physical_height: i32,
}

/// A resolution and refresh rate a monitor offers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorModeState {
    pub width: i32,
    pub height: i32,
    /// In mHz; 0 when unknown.
    pub refresh: i32,
    /// The one the monitor says suits it best.
    pub preferred: bool,
    /// The one in use.
    pub current: bool,
}

/// Path of gluewm's socket for the current Wayland session.
pub fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("GLUE_SOCKET") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }

    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));

    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());

    // WAYLAND_DISPLAY may be an absolute path; keep only its file name.
    let display = display
        .rsplit('/')
        .next()
        .unwrap_or("wayland-0")
        .to_string();

    runtime.join(format!("glue-{display}.sock"))
}
