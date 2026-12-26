//! `gluectl ai`: a guide to glue for an AI assistant that helps somebody use
//! it. Prose kept here, the command and action lists taken from where they
//! are defined, and a last section about the machine it runs on.

use crate::check;
use glue_common::config;
use glue_common::rules;
use glue_common::{ipc, ACTION_HELP};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

/// What glue is and how its settings are changed; comes before the lists.
const OVERVIEW: &str = "\
You are helping somebody who uses Glue. This text comes from `gluectl ai` of
the version that is installed: go by it rather than by what you remember, and
run the commands it names to look things up. The last section is about this
machine.

## What Glue is

A desktop for Linux on Wayland: a floating window manager with snapping and
workspaces per monitor, and its own panel. It runs on river, an unmodified
compositor that leaves window management to a separate program.

- `river`: the compositor. Draws, handles input, owns the application windows.
- `gluewm`: the window manager. Key and mouse bindings, snapping, workspaces,
  window rules, monitor setup. Serves the socket `gluectl` talks to.
- `glue-panel`: the panel (taskbar, tray, indicators, clock with the main
  menu), the desktop background, the application launcher, the clipboard
  history, notifications, the polkit password dialog, idle and lock on sleep.
- `glue-settings`: the settings window. A control for every setting; writes
  config.toml. `glue-settings <page>` opens it on a page.
- `glue-lock`: the lock screen. `glue-calendar`: the calendar window.
- `glue-session`: starts river, then keeps gluewm and glue-panel running: one
  that exits is started again within a second, and the windows stay.
- `gluectl`: the command line. Runs actions, prints the state of the session.

## Changing settings

Everything is in one file, `config.toml`, which is optional and holds only
what differs from the built-in defaults (it is merged over them key by key).
`gluectl default-config` prints the defaults with a comment on every option:
read it before changing a setting, to get the section, the name and the type
right. Do not copy it into the user's file.

- An unknown key or a wrong type is an error, and with an error in the file
  the defaults are used for everything until it is fixed. Nothing breaks, but
  run `gluectl check` after every edit: it names the mistake and fails (exit
  status 1) when there is one, and needs no session.
- Keep what is in the file: add or change single keys, leave the comments.
- `[bindings]` entries are `\"Keys\" = \"action\"`, added to the defaults.
  Keys are modifiers (`Super`, `Alt`, `Ctrl`, `Shift`) and an XKB key name
  joined with `+`: `\"Super+Shift+Left\"`, `\"XF86AudioMute\"`. Binding keys
  to `\"none\"` takes a default binding away.
- Colors are `\"#rrggbb\"` or `\"#rrggbbaa\"`.
- A monitor is set in a `[monitor.\"<name>\"]` section; `gluectl monitors`
  shows the names and the modes each monitor offers.

Applying a change:

- `gluectl reload` applies everything except what is listed below, including
  the wallpaper, the idle times and rules.toml.
- `[panel]`, `[launcher]`, `[clipboard]`, `[notifications]` and `[polkit]` are
  read when the panel starts: `pkill -x glue-panel` (it is started again at
  once; open applications are not touched).
- `[calendar]` is read when the calendar starts, `[lock]` at every lock.

## Window rules

How the windows of an application open (workspace, monitor, maximized or
snapped, size and position, above, sticky, no title bar, no focus) is set in
`rules.toml`, next to config.toml, as `[[rule]]` tables with an `app_id`
taken from `gluectl state`. The window menu (right click on a title bar)
writes the same file. `gluectl reload` applies it to windows opened from
then on, and `gluectl rules` prints the rules in use.
";

/// How to look at the session and what to be careful with; comes after the
/// lists.
const PRACTICE: &str = "\
## Looking at the session

`gluectl state` prints JSON:

- `outputs`: the monitors. `id`, `name` (connector, like `DP-1`), position
  and size, `workspace` (the one shown), `active` (the one actions go to).
- `windows`: `id`, `app_id`, `title`, `pid`, `output`, `workspace`, and the
  flags `focused`, `above`, `sticky`, `maximized`, `fullscreen`, `minimized`,
  `snap` (the zone, when snapped), `has_parent` (a dialog).
- `workspaces` (how many per monitor), `layouts` and `layout` (keyboard).
- `config_error`: only there when config.toml or rules.toml has a mistake.

Workspaces count from 0 in this JSON, and from 1 in actions, in config.toml
and in rules.toml: the window with `\"workspace\": 0` is on `workspace 1`.

To act on a window that is not the focused one, find its `id` in the state
and pass it: `gluectl -w <id> activate`.

## When something is wrong

- A setting does nothing: run `gluectl check`, which reads config.toml and
  rules.toml as they are on disk. `config_error` in `gluectl state` is what
  the session found at its last reload. No mistake: it may not have been
  applied yet (see \"Applying a change\").
- Something misbehaves: read the logs, `gluewm.log`, `glue-panel.log` and
  `river.log` in the state directory named below. `*.log.old` are those of
  the session before. `GLUE_LOG=debug` in the environment of the session
  makes them detailed.
- `gluectl` cannot reach gluewm: no Glue session is running where the command
  was run, or `WAYLAND_DISPLAY` / `XDG_RUNTIME_DIR` are not those of the
  session. `GLUE_SOCKET` names the socket outright.

## Take care

- `gluectl exit` ends the session and closes every application, and killing
  `river` does the same. Never do either unless the user asks for exactly
  that.
- Actions without `-w` go to the focused window, which may be the terminal
  you run in: `gluectl close` would close it. Say what an action will do
  before trying one out, and prefer `-w <id>`.
- Restarting `glue-panel` or `gluewm` is safe for the windows, but say so
  before doing it.
- Prefer the smallest edit of config.toml that does what was asked, and tell
  the user which key was changed and how to undo it.
";

/// The whole guide. `usage` is the command list `gluectl help` prints, so the
/// two cannot say different things.
pub fn guide(usage: &str) -> String {
    let mut out = format!(
        "# Glue {}: guide for AI assistants\n\n",
        env!("CARGO_PKG_VERSION")
    );

    out.push_str(OVERVIEW);
    out.push_str("\n## gluectl\n\n```\n");
    out.push_str(usage.trim_end());
    out.push_str("\n```\n\n## Actions\n\n");

    out.push_str(
        "What a key binding runs and what `gluectl <action>` runs. They act on the\n\
         focused window, or on the one given with `-w <id>`.\n\n",
    );

    for entry in ACTION_HELP {
        out.push_str(&format!("- `{}`: {}\n", entry.usage, entry.about));
    }

    out.push('\n');
    out.push_str(PRACTICE);
    out.push_str(&system());
    out
}

/// The section about this machine: where the files are, whether they can be
/// used, and whether a session is there to talk to.
fn system() -> String {
    let config_path = config::config_path();
    let rules_path = rules::rules_path();
    let socket = ipc::socket_path();
    let mut out = String::from("\n## This system\n\n");
    out.push_str(&file_line("config.toml", &config_path));
    out.push_str(&file_line("rules.toml", &rules_path));

    out.push_str(&format!(
        "- logs and state: `{}`\n",
        config::state_dir().display()
    ));

    out.push_str(&format!("- data: `{}`\n", config::data_dir().display()));

    // Only a connection says that gluewm is there: the socket file of a
    // session that was killed stays behind.
    let session = match UnixStream::connect(&socket) {
        Ok(_) => "a session is running",
        Err(_) => "no session answers there, so only `ai`, `check` and `default-config` work",
    };

    out.push_str(&format!("- socket: `{}` ({session})\n", socket.display()));

    match docs_dir() {
        Some(dir) => out.push_str(&format!(
            "- reference: `{}` has every setting explained at length, \
             `{}` the whole desktop\n",
            dir.join("CONFIG.md").display(),
            dir.join("README.md").display()
        )),
        None => out.push_str(
            "- reference: no installed documentation was found; \
             `gluectl default-config` describes every setting\n",
        ),
    }

    let problems = check::problems();

    if problems.is_empty() {
        out.push_str("- config.toml and rules.toml have no mistakes\n");
    }

    for problem in problems {
        out.push_str(&format!("- MISTAKE, fix this first: {problem}\n"));
    }

    out
}

/// The line of a file the user may or may not have written yet.
fn file_line(name: &str, path: &Path) -> String {
    let note = if path.exists() {
        ""
    } else {
        " (not there yet: create it for the first change)"
    };

    format!("- {name}: `{}`{note}\n", path.display())
}

/// Where the package put CONFIG.md and README.md: `share/doc/glue` next to
/// the `bin` this program is in. `None` for a build that was not installed.
fn docs_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.parent()?.join("share/doc/glue");
    dir.join("CONFIG.md").exists().then_some(dir)
}
