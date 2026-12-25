//! gluectl: talk to a running gluewm.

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

Actions are the same as in config.toml key bindings, for example:
  gluectl snap left
  gluectl workspace 2
  gluectl toggle-above
  gluectl reload
";

fn run() -> Result<(), String> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();

    if args.is_empty() || args[0] == "-h" || args[0] == "--help" || args[0] == "help" {
        print!("{USAGE}");
        return Ok(());
    }

    if args[0] == "default-config" {
        print!("{}", glue_common::config::DEFAULT_CONFIG);
        return Ok(());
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

        match serde_json::from_str::<Reply>(&line) {
            Ok(Reply::State(state)) => {
                let text = if watch {
                    serde_json::to_string(&state)
                } else {
                    serde_json::to_string_pretty(&state)
                };

                let text = text.map_err(|e| format!("cannot print the state: {e}"))?;
                println!("{text}");
            }
            Ok(Reply::Layout(layout)) => {
                let text = serde_json::to_string_pretty(&layout)
                    .map_err(|e| format!("cannot print the layout: {e}"))?;

                println!("{text}");
            }
            Ok(Reply::Rules { rules }) => {
                let text = serde_json::to_string_pretty(&rules)
                    .map_err(|e| format!("cannot print the rules: {e}"))?;

                println!("{text}");
            }
            Ok(Reply::Monitors { monitors }) => {
                let text = serde_json::to_string_pretty(&monitors)
                    .map_err(|e| format!("cannot print the monitors: {e}"))?;

                println!("{text}");
            }
            // For the panel; nothing to print.
            Ok(Reply::Launcher | Reply::Clipboard | Reply::Dismiss | Reply::WindowMenu { .. }) => {}
            Ok(Reply::Ok) => {}
            Ok(Reply::Error { message }) => return Err(message),
            Err(e) => return Err(format!("unexpected reply from gluewm: {e}")),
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
