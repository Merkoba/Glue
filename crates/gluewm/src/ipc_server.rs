//! The Unix socket that glue-panel and gluectl talk to.

use glue_common::ipc::{self, Reply, Request};
use glue_common::rules::Rule;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

/// A client that falls this far behind is dropped rather than buffered forever.
const MAX_BACKLOG: usize = 4 << 20;

/// Longest request line a client may send; anything longer drops it.
const MAX_LINE: usize = 64 << 10;

/// Most clients connected at a time; further ones are turned away. Far more
/// than a session has (the panel, the settings window, a few `gluectl`), and
/// far fewer than the open files the window manager may have: a program that
/// keeps connecting without ever closing must not use those up, which would
/// also leave the listener ready to be read, and the main loop spinning, for
/// good.
const MAX_CLIENTS: usize = 64;

/// One connected client and what is still to be read from and written to it.
struct Client {
    stream: UnixStream,
    inbuf: Vec<u8>,
    outbuf: Vec<u8>,
    subscribed: bool,
    /// Asked for the key bindings to stay off while it is connected.
    holds_keys: bool,
    dead: bool,
}

impl Client {
    fn new(stream: UnixStream) -> Client {
        Client {
            stream,
            inbuf: Vec::new(),
            outbuf: Vec::new(),
            subscribed: false,
            holds_keys: false,
            dead: false,
        }
    }

    /// Send a reply, as far as the socket takes it right now.
    fn queue(&mut self, reply: &Reply) {
        if let Ok(line) = ipc::to_line(reply) {
            self.queue_raw(&line);
        }
    }

    /// Send an already encoded line.
    fn queue_raw(&mut self, line: &[u8]) {
        if self.outbuf.len() + line.len() > MAX_BACKLOG {
            self.dead = true;
            return;
        }

        self.outbuf.extend_from_slice(line);
        self.flush();
    }

    /// Write as much of the backlog as the socket accepts.
    fn flush(&mut self) {
        while !self.outbuf.is_empty() {
            match self.stream.write(&self.outbuf) {
                Ok(0) => {
                    self.dead = true;
                    return;
                }
                Ok(n) => {
                    self.outbuf.drain(..n);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => {
                    self.dead = true;
                    return;
                }
            }
        }
    }
}

/// What a client asked for, handed to the window manager.
pub enum Incoming {
    Get {
        client: usize,
    },
    Layout {
        client: usize,
    },
    Action {
        client: usize,
        action: String,
        window: Option<u64>,
    },
    Rules {
        client: usize,
    },
    Monitors {
        client: usize,
    },
    SetRule {
        client: usize,
        rule: Rule,
    },
}

pub struct IpcServer {
    listener: UnixListener,
    path: PathBuf,
    clients: Vec<Option<Client>>,
}

impl IpcServer {
    pub fn bind() -> std::io::Result<IpcServer> {
        let path = ipc::socket_path();

        // A leftover socket from a crashed instance would make bind() fail.
        // If something still answers on it, another gluewm is alive.
        if UnixStream::connect(&path).is_ok() {
            return Err(std::io::Error::new(
                ErrorKind::AddrInUse,
                format!("another gluewm is already listening on {}", path.display()),
            ));
        }

        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;

        // Whoever can connect can run commands (`spawn`), and the socket is
        // not always inside the private runtime directory. Not worth losing
        // the window manager over if it fails.
        if let Err(e) = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)) {
            log::warn!("cannot restrict {} to this user: {e}", path.display());
        }

        listener.set_nonblocking(true)?;

        Ok(IpcServer {
            listener,
            path,
            clients: Vec::new(),
        })
    }

    pub fn listener_fd(&self) -> RawFd {
        self.listener.as_raw_fd()
    }

    /// (slot, fd, wants_write) for every live client, for poll().
    pub fn client_fds(&self) -> Vec<(usize, RawFd, bool)> {
        self.clients
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                c.as_ref()
                    .map(|c| (i, c.stream.as_raw_fd(), !c.outbuf.is_empty()))
            })
            .collect()
    }

    pub fn accept(&mut self) {
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    // Dropping the stream closes it: the client sees the end
                    // of the connection in place of an answer.
                    if self.clients.iter().flatten().count() >= MAX_CLIENTS {
                        log::warn!("ipc: too many clients; turning one away");
                        continue;
                    }

                    if stream.set_nonblocking(true).is_err() {
                        continue;
                    }

                    let client = Client::new(stream);

                    match self.clients.iter().position(Option::is_none) {
                        Some(slot) => self.clients[slot] = Some(client),
                        None => self.clients.push(Some(client)),
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return,
            }
        }
    }

    /// Whether a connected client asked for the key bindings to stay off.
    pub fn keys_held(&self) -> bool {
        self.clients.iter().flatten().any(|c| c.holds_keys)
    }

    /// Read whatever the client sent. Returns parsed requests; `subscribe`
    /// is handled here and reported as a `Get` so the client gets a state,
    /// and `hold-keys` is answered here (see `keys_held`).
    pub fn read_client(&mut self, slot: usize) -> Vec<Incoming> {
        let mut out = Vec::new();

        let Some(Some(client)) = self.clients.get_mut(slot) else {
            return out;
        };

        let mut buf = [0u8; 4096];

        loop {
            match client.stream.read(&mut buf) {
                Ok(0) => {
                    client.dead = true;
                    break;
                }
                Ok(n) => {
                    client.inbuf.extend_from_slice(&buf[..n]);

                    // Enough for now: a client that never stops writing must
                    // not grow the buffer forever. poll() reports the rest.
                    if client.inbuf.len() > MAX_LINE {
                        break;
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => {
                    client.dead = true;
                    break;
                }
            }
        }

        while let Some(pos) = client.inbuf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = client.inbuf.drain(..=pos).collect();
            let line = &line[..line.len() - 1];

            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }

            match serde_json::from_slice::<Request>(line) {
                Ok(Request::Subscribe) => {
                    client.subscribed = true;
                    out.push(Incoming::Get { client: slot });
                }
                Ok(Request::Get) => out.push(Incoming::Get { client: slot }),
                Ok(Request::Layout) => out.push(Incoming::Layout { client: slot }),
                Ok(Request::Action { action, window }) => out.push(Incoming::Action {
                    client: slot,
                    action,
                    window,
                }),
                Ok(Request::Rules) => out.push(Incoming::Rules { client: slot }),
                Ok(Request::Monitors) => out.push(Incoming::Monitors { client: slot }),
                Ok(Request::SetRule { rule }) => out.push(Incoming::SetRule { client: slot, rule }),
                Ok(Request::HoldKeys) => {
                    client.holds_keys = true;
                    client.queue(&Reply::Ok);
                }
                Err(e) => client.queue(&Reply::error(format!("bad request: {e}"))),
            }
        }

        if client.inbuf.len() > MAX_LINE {
            client.dead = true;
        }

        self.reap(slot);
        out
    }

    pub fn flush_client(&mut self, slot: usize) {
        if let Some(Some(client)) = self.clients.get_mut(slot) {
            client.flush();
        }

        self.reap(slot);
    }

    pub fn hangup(&mut self, slot: usize) {
        if let Some(c) = self.clients.get_mut(slot) {
            *c = None;
        }
    }

    pub fn reply(&mut self, slot: usize, reply: &Reply) {
        if let Some(Some(client)) = self.clients.get_mut(slot) {
            client.queue(reply);
        }

        self.reap(slot);
    }

    /// Push a reply (a state update, an event) to every subscriber.
    pub fn broadcast(&mut self, reply: &Reply) {
        let Ok(line) = ipc::to_line(reply) else {
            return;
        };

        for slot in 0..self.clients.len() {
            if let Some(client) = &mut self.clients[slot] {
                if client.subscribed {
                    client.queue_raw(&line);
                }
            }

            self.reap(slot);
        }
    }

    /// Forget the client in `slot` if it died.
    fn reap(&mut self, slot: usize) {
        if matches!(self.clients.get(slot), Some(Some(c)) if c.dead) {
            self.clients[slot] = None;
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
