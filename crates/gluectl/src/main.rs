//! gluectl: talk to a running gluewm.

mod ai;
mod check;

use glue_common::ipc::{self, Reply, Request};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::ExitCode;

const USAGE: &str = "\
Usage:
  gluectl <action...>            run an action on the focused window
  gluectl -w <id> <action...>    run an action on a specific window
  gluectl state                  print the current state as JSON
  gluectl watch                  print the state every time it changes
  gluectl layout                 print where the monitors and windows are as JSON
  gluectl rules                  print the window rules in use as JSON
  gluectl monitors               print the monitors, their modes and settings as JSON
  gluectl default-config         print the built-in default configuration
  gluectl check                  say whether config.toml and rules.toml have a mistake
  gluectl ai                     print a guide to glue for an AI assistant

Actions are the same as in config.toml key bindings, for example:
  gluectl snap left
  gluectl workspace 2
  gluectl toggle-above
  gluectl reload
";

/// Write to the standard output; says whether somebody still reads it.
///
/// Not `print!`, which panics when the reader is gone: `gluectl watch | head
/// -1` ends that way, and it is the reader saying it has enough, not an error.
fn print(text: &str) -> Result<bool, String> {
    let mut out = std::io::stdout().lock();

    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(format!("cannot write the output: {e}")),
    }
}

fn run() -> Result<(), String> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();

    if args.is_empty() || args[0] == "-h" || args[0] == "--help" || args[0] == "help" {
        return print(USAGE).map(|_| ());
    }

    if args[0] == "default-config" {
        return print(glue_common::config::DEFAULT_CONFIG).map(|_| ());
    }

    if args[0] == "check" && args.len() == 1 {
        return print(&check::run()?).map(|_| ());
    }

    if args[0] == "ai" && args.len() == 1 {
        return print(&ai::guide(USAGE)).map(|_| ());
    }

    let mut window = None;

    if args[0] == "-w" || args[0] == "--window" {
        if args.len() < 3 {
            return Err("-w needs a window id and an action".into());
        }

        window = Some(
            args[1]
                .parse::<u64>()
                .map_err(|_| format!("bad window id '{}'", args[1]))?,
        );

        args.drain(..2);
    }

    let path = ipc::socket_path();

    let mut stream = UnixStream::connect(&path)
        .map_err(|e| format!("cannot reach gluewm at {}: {e}", path.display()))?;

    let io = |e: std::io::Error| format!("connection to gluewm failed: {e}");
    let watch = args[0] == "watch" && args.len() == 1;

    let request = if watch {
        Request::Subscribe
    } else if args[0] == "state" && args.len() == 1 {
        Request::Get
    } else if args[0] == "layout" && args.len() == 1 {
        Request::Layout
    } else if args[0] == "rules" && args.len() == 1 {
        Request::Rules
    } else if args[0] == "monitors" && args.len() == 1 {
        Request::Monitors
    } else {
        Request::Action {
            action: args.join(" "),
            window,
        }
    };

    let line = ipc::to_line(&request).map_err(|e| format!("cannot encode the request: {e}"))?;
    stream.write_all(&line).map_err(io)?;
    let reader = BufReader::new(stream);

    for line in reader.lines() {
        let line = line.map_err(io)?;

        // What the reply has to show, if anything.
        let shown = match serde_json::from_str::<Reply>(&line) {
            // One line per state when they keep coming.
            Ok(Reply::State(state)) if watch => serde_json::to_string(&state),
            Ok(Reply::State(state)) => serde_json::to_string_pretty(&state),
            Ok(Reply::Layout(layout)) => serde_json::to_string_pretty(&layout),
            Ok(Reply::Rules { rules }) => serde_json::to_string_pretty(&rules),
            Ok(Reply::Monitors { monitors }) => serde_json::to_string_pretty(&monitors),
            // For the panel; nothing to print.
            Ok(Reply::Launcher | Reply::Clipboard | Reply::Dismiss | Reply::WindowMenu { .. }) => {
                Ok(String::new())
            }
            Ok(Reply::Ok) => Ok(String::new()),
            Ok(Reply::Error { message }) => return Err(message),
            Err(e) => return Err(format!("unexpected reply from gluewm: {e}")),
        };

        let text = shown.map_err(|e| format!("cannot print the reply: {e}"))?;

        // Done as well when nobody reads the output any more.
        if !text.is_empty() && !print(&format!("{text}\n"))? {
            return Ok(());
        }

        if !watch {
            return Ok(());
        }
    }

    if watch {
        Ok(())
    } else {
        Err("gluewm closed the connection without replying".into())
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("gluectl: {e}");
            ExitCode::FAILURE
        }
    }
}
