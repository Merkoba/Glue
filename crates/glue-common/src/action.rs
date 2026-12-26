//! The action grammar used by key bindings, gluectl and the panel.

use serde::{Deserialize, Serialize};
use std::fmt;

/// On the wire and in files a zone goes by its `name`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SnapZone {
    TopLeft,
    Top,
    TopRight,
    Left,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl SnapZone {
    pub fn parse(s: &str) -> Option<SnapZone> {
        Some(match s {
            "top-left" => SnapZone::TopLeft,
            "top" => SnapZone::Top,
            "top-right" => SnapZone::TopRight,
            "left" => SnapZone::Left,
            "right" => SnapZone::Right,
            "bottom-left" => SnapZone::BottomLeft,
            "bottom" => SnapZone::Bottom,
            "bottom-right" => SnapZone::BottomRight,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            SnapZone::TopLeft => "top-left",
            SnapZone::Top => "top",
            SnapZone::TopRight => "top-right",
            SnapZone::Left => "left",
            SnapZone::Right => "right",
            SnapZone::BottomLeft => "bottom-left",
            SnapZone::Bottom => "bottom",
            SnapZone::BottomRight => "bottom-right",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Prev,
    Next,
    /// Zero-based index.
    Index(u32),
}

impl Direction {
    fn parse(s: &str, allow_index: bool) -> Option<Direction> {
        match s {
            "prev" | "previous" => Some(Direction::Prev),
            "next" => Some(Direction::Next),
            n if allow_index => parse_index(n).map(Direction::Index),
            _ => None,
        }
    }
}

/// A number counted from 1, as users write them, to a zero-based index.
fn parse_index(s: &str) -> Option<u32> {
    s.parse::<u32>().ok()?.checked_sub(1)
}

impl fmt::Display for Direction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Direction::Prev => f.write_str("prev"),
            Direction::Next => f.write_str("next"),
            Direction::Index(i) => write!(f, "{}", i + 1),
        }
    }
}

/// How much `grow` and `shrink` change a window without an argument, in
/// percent of the work area.
const DEFAULT_GROW_STEP: i32 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    Snap(SnapZone),
    Maximize,
    Fullscreen,
    Minimize,
    Close,
    ToggleAbove,
    ToggleSticky,
    Center,
    /// Center the window and grow it by this many percent of the work area
    /// in each dimension; negative shrinks it.
    Grow(i32),
    Workspace(Direction),
    MoveToWorkspace(Direction),
    MoveToOutput(Direction),
    FocusNext,
    FocusPrev,
    /// Bring a window to the front, switching workspace if needed.
    Activate,
    /// What a taskbar click does: activate, or minimize if already focused.
    ActivateOrMinimize,
    /// Minimize the windows on screen in two steps: first all but the focused
    /// one, then that one too.
    ShowDesktop,
    /// Show the panel's menu of a window, at the window.
    WindowMenu,
    NextLayout,
    Layout(u32),
    Spawn(String),
    /// Show the panel's application launcher, or hide it when it is up.
    Launcher,
    /// Show the panel's clipboard history, or hide it when it is up.
    Clipboard,
    Reload,
    Exit,
}

/// One line of the action reference: what `gluectl ai` lists.
pub struct ActionHelp {
    /// How the action is written, arguments included: `snap <zone>`.
    pub usage: &'static str,
    /// An action of that form that parses; what the tests check the entry by.
    pub example: &'static str,
    /// What it does, in a few words.
    pub about: &'static str,
}

/// Shorthand for the entries of [`ACTION_HELP`].
const fn help(usage: &'static str, example: &'static str, about: &'static str) -> ActionHelp {
    ActionHelp {
        usage,
        example,
        about,
    }
}

/// Every action [`Action::parse`] takes, in the order of the reference in
/// docs/CONFIG.md. A new verb in `parse` gets an entry here.
pub const ACTION_HELP: &[ActionHelp] = &[
    help(
        "snap <zone>",
        "snap left",
        "snap the window: top-left, top, top-right, left, right, bottom-left, bottom, bottom-right",
    ),
    help("maximize", "maximize", "toggle maximize"),
    help("fullscreen", "fullscreen", "toggle fullscreen"),
    help("minimize", "minimize", "hide the window"),
    help("close", "close", "ask the window to close"),
    help("center", "center", "un-snap and center the window"),
    help(
        "grow [N]",
        "grow 10",
        "center the window and make it N percent of the work area larger (5 without N)",
    ),
    help("shrink [N]", "shrink 10", "the same, smaller"),
    help(
        "toggle-above",
        "toggle-above",
        "keep the window above others, or stop",
    ),
    help(
        "toggle-sticky",
        "toggle-sticky",
        "show the window on all workspaces, or stop",
    ),
    help(
        "workspace <prev|next|N>",
        "workspace 2",
        "switch the workspace of the current monitor (N counts from 1)",
    ),
    help(
        "move-to-workspace <prev|next|N>",
        "move-to-workspace next",
        "move the window to that workspace and follow it",
    ),
    help(
        "move-to-output <prev|next>",
        "move-to-output next",
        "move the window to another monitor",
    ),
    help(
        "focus-next",
        "focus-next",
        "focus the next window of the workspace, most recently used first",
    ),
    help("focus-prev", "focus-prev", "the same, backwards"),
    help(
        "activate",
        "activate",
        "show and focus a window, switching workspace if needed (with -w <id>)",
    ),
    help(
        "activate-or-minimize",
        "activate-or-minimize",
        "what a taskbar click does: activate, or minimize when already focused",
    ),
    help(
        "show-desktop",
        "show-desktop",
        "minimize the windows of the workspace, in two steps",
    ),
    help(
        "window-menu",
        "window-menu",
        "show the panel's menu of the window",
    ),
    help(
        "next-layout",
        "next-layout",
        "switch to the next keyboard layout",
    ),
    help(
        "layout <N>",
        "layout 1",
        "switch to keyboard layout N (counts from 1)",
    ),
    help(
        "spawn <command>",
        "spawn alacritty",
        "run a shell command, detached",
    ),
    help(
        "launcher",
        "launcher",
        "show or hide the panel's application launcher",
    ),
    help(
        "clipboard",
        "clipboard",
        "show or hide the panel's clipboard history",
    ),
    help("reload", "reload", "read config.toml and rules.toml again"),
    help("exit", "exit", "end the session: every application closes"),
    help(
        "none",
        "none",
        "nothing; as a binding, takes a default binding away",
    ),
];

impl Action {
    pub fn parse(s: &str) -> Result<Action, String> {
        let s = s.trim();

        let (verb, arg) = match s.split_once(char::is_whitespace) {
            Some((v, a)) => (v, a.trim()),
            None => (s, ""),
        };

        let no_arg = |a: Action| {
            if arg.is_empty() {
                Ok(a)
            } else {
                Err(format!("action '{verb}' takes no argument"))
            }
        };

        let workspace = || {
            Direction::parse(arg, true)
                .ok_or_else(|| format!("bad workspace '{arg}', expected prev, next or a number"))
        };

        // The optional step of `grow` and `shrink`, in percent of the work area.
        let step = || match arg {
            "" => Ok(DEFAULT_GROW_STEP),
            n => n
                .parse::<i32>()
                .ok()
                .filter(|n| (1..=100).contains(n))
                .ok_or_else(|| format!("bad step '{arg}', expected a percentage from 1 to 100")),
        };

        match verb {
            "" | "none" => no_arg(Action::None),
            "snap" => SnapZone::parse(arg)
                .map(Action::Snap)
                .ok_or_else(|| format!("unknown snap zone '{arg}'")),
            "maximize" => no_arg(Action::Maximize),
            "fullscreen" => no_arg(Action::Fullscreen),
            "minimize" => no_arg(Action::Minimize),
            "close" => no_arg(Action::Close),
            "toggle-above" => no_arg(Action::ToggleAbove),
            "toggle-sticky" => no_arg(Action::ToggleSticky),
            "center" => no_arg(Action::Center),
            "grow" => step().map(Action::Grow),
            "shrink" => step().map(|n| Action::Grow(-n)),
            "workspace" => workspace().map(Action::Workspace),
            "move-to-workspace" => workspace().map(Action::MoveToWorkspace),
            "move-to-output" => Direction::parse(arg, false)
                .map(Action::MoveToOutput)
                .ok_or_else(|| format!("bad output '{arg}', expected prev or next")),
            "focus-next" => no_arg(Action::FocusNext),
            "focus-prev" => no_arg(Action::FocusPrev),
            "activate" => no_arg(Action::Activate),
            "activate-or-minimize" => no_arg(Action::ActivateOrMinimize),
            "show-desktop" => no_arg(Action::ShowDesktop),
            "window-menu" => no_arg(Action::WindowMenu),
            "next-layout" => no_arg(Action::NextLayout),
            "layout" => parse_index(arg)
                .map(Action::Layout)
                .ok_or_else(|| format!("bad layout number '{arg}'")),
            "spawn" => {
                if arg.is_empty() {
                    Err("spawn needs a command".into())
                } else {
                    Ok(Action::Spawn(arg.to_string()))
                }
            }
            "launcher" => no_arg(Action::Launcher),
            "clipboard" => no_arg(Action::Clipboard),
            "reload" => no_arg(Action::Reload),
            "exit" => no_arg(Action::Exit),
            other => Err(format!("unknown action '{other}'")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse() {
        assert_eq!(
            Action::parse("snap top-left"),
            Ok(Action::Snap(SnapZone::TopLeft))
        );

        assert_eq!(
            Action::parse("workspace 2"),
            Ok(Action::Workspace(Direction::Index(1)))
        );

        assert_eq!(
            Action::parse("workspace next"),
            Ok(Action::Workspace(Direction::Next))
        );

        assert_eq!(
            Action::parse("spawn rofi -show drun"),
            Ok(Action::Spawn("rofi -show drun".into()))
        );

        assert_eq!(Action::parse("launcher"), Ok(Action::Launcher));
        assert_eq!(Action::parse("clipboard"), Ok(Action::Clipboard));
        assert_eq!(Action::parse("layout 1"), Ok(Action::Layout(0)));
        assert_eq!(Action::parse("grow"), Ok(Action::Grow(5)));
        assert_eq!(Action::parse("grow 10"), Ok(Action::Grow(10)));
        assert_eq!(Action::parse("shrink 2"), Ok(Action::Grow(-2)));
        assert!(Action::parse("grow 0").is_err());
        assert!(Action::parse("shrink -5").is_err());
        assert!(Action::parse("layout 0").is_err());
        assert!(Action::parse("workspace 0").is_err());
        assert!(Action::parse("close now").is_err());
        assert!(Action::parse("move-to-output 2").is_err());
        assert!(Action::parse("bogus").is_err());
    }

    /// The reference lists actions that exist, each written as its example is.
    #[test]
    fn help_entries_parse() {
        for entry in ACTION_HELP {
            assert!(
                Action::parse(entry.example).is_ok(),
                "example '{}' does not parse",
                entry.example
            );

            assert_eq!(
                entry.usage.split(' ').next(),
                entry.example.split(' ').next(),
                "usage and example of '{}' name different actions",
                entry.usage
            );
        }
    }
}
