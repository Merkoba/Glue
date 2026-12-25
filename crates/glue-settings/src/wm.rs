//! Requests to gluewm over its socket: one connection per request, kept
//! open only for what lasts as long as it does (the key bindings held off).

use glue_common::ipc::{self, MonitorState, Reply, Request};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// How long gluewm gets to take a request and to answer it. The requests
/// are made from the main loop, which must not hang on a stuck gluewm.
const TIMEOUT: Duration = Duration::from_millis(1500);

/// The key bindings of gluewm held off; they are back when this is dropped,
/// which closes the connection they were asked on.
pub struct KeyHold {
    _connection: UnixStream,
}

/// Send a request and wait for its reply; the connection comes along for
/// the requests that last as long as it is open.
fn request(request: &Request) -> Result<(Reply, UnixStream), String> {
    let path = ipc::socket_path();

    let mut stream = UnixStream::connect(&path)
        .map_err(|e| format!("cannot reach gluewm at {}: {e}", path.display()))?;

    let io = |e: std::io::Error| format!("connection to gluewm failed: {e}");
    stream.set_read_timeout(Some(TIMEOUT)).map_err(io)?;
    stream.set_write_timeout(Some(TIMEOUT)).map_err(io)?;
    let line = ipc::to_line(request).map_err(|e| format!("cannot encode the request: {e}"))?;
    stream.write_all(&line).map_err(io)?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).map_err(io)?;

    let reply =
        serde_json::from_str(&line).map_err(|e| format!("unexpected reply from gluewm: {e}"))?;

    Ok((reply, stream))
}

/// Have gluewm leave its key bindings off, so that the keys of a binding
/// can be pressed without running what they are bound to. A gluewm from
/// before this request refuses it.
pub fn hold_keys() -> Result<KeyHold, String> {
    match request(&Request::HoldKeys)? {
        (Reply::Ok, connection) => Ok(KeyHold {
            _connection: connection,
        }),
        (Reply::Error { message }, _) => Err(message),
        _ => Err("unexpected reply from gluewm".into()),
    }
}

/// The monitors that are plugged in, as gluewm knows them. A gluewm from
/// before this request refuses it.
pub fn monitors() -> Result<Vec<MonitorState>, String> {
    match request(&Request::Monitors)? {
        (Reply::Monitors { monitors }, _) => Ok(monitors),
        (Reply::Error { message }, _) => Err(message),
        _ => Err("unexpected reply from gluewm".into()),
    }
}

/// Have gluewm read config.toml again; glue-panel follows it for the
/// sections it reloads.
pub fn reload() -> Result<(), String> {
    let action = Request::Action {
        action: "reload".into(),
        window: None,
    };

    match request(&action)? {
        (Reply::Error { message }, _) => Err(message),
        _ => Ok(()),
    }
}
