//! gluewm: a floating window manager with manual snapping for river.

mod deco;
mod dispatch;
mod geom;
mod input;
mod ipc_server;
mod keys;
mod monitors;
mod protocol;
mod wm;

use glue_common::ipc::Reply;
use glue_common::{logging, process, Action, Config};
use ipc_server::{Incoming, IpcServer};
use std::os::fd::{AsRawFd, RawFd};
use std::process::ExitCode;
use std::time::Instant;
use wayland_client::backend::WaylandError;
use wayland_client::{Connection, Proxy};
use wm::Wm;

/// Run the configured autostart commands once per session, even if gluewm
/// itself is restarted.
fn autostart(cfg: &Config) {
    let mut marker = glue_common::ipc::socket_path();
    marker.set_extension("autostarted");

    if marker.exists() {
        return;
    }

    let _ = std::fs::write(&marker, b"");

    for cmd in &cfg.general.autostart {
        process::spawn_shell(cmd);
    }
}

/// Answer one IPC request.
fn handle_incoming(wm: &mut Wm, incoming: Incoming) {
    let (client, reply) = match incoming {
        Incoming::Get { client } => (client, Reply::State(wm.ipc_state())),
        Incoming::Layout { client } => (client, Reply::Layout(wm.ipc_layout())),
        Incoming::Action {
            client,
            action,
            window,
        } => (client, queue_ipc_action(wm, &action, window)),
        Incoming::Rules { client } => {
            let rules = wm.ipc_rules();
            (client, Reply::Rules { rules })
        }
        Incoming::Monitors { client } => {
            let monitors = wm.ipc_monitors();
            (client, Reply::Monitors { monitors })
        }
        Incoming::SetRule { client, rule } => match wm.set_rule(rule) {
            Ok(()) => (client, Reply::Ok),
            Err(message) => (client, Reply::error(message)),
        },
    };

    wm.ipc.reply(client, &reply);
}

/// Queue an action requested over IPC for the next manage sequence.
fn queue_ipc_action(wm: &mut Wm, action: &str, window: Option<wm::Id>) -> Reply {
    let action = match Action::parse(action) {
        Ok(action) => action,
        Err(message) => return Reply::error(message),
    };

    if let Some(id) = window.filter(|id| wm.window(*id).is_none()) {
        return Reply::error(format!("no window {id}"));
    }

    wm.queue_action(action, window);
    wm.dirty();
    Reply::Ok
}

/// A `pollfd` waiting for input, and for room to write when `wants_write`.
fn pollfd(fd: RawFd, wants_write: bool) -> libc::pollfd {
    libc::pollfd {
        fd,
        events: libc::POLLIN | if wants_write { libc::POLLOUT } else { 0 },
        revents: 0,
    }
}

fn run() -> Result<(), String> {
    let (cfg, config_error) = Config::load();

    if let Some(e) = &config_error {
        log::error!("config: {e} (using defaults)");
    }

    let conn = Connection::connect_to_env()
        .map_err(|e| format!("cannot connect to the Wayland compositor: {e}"))?;

    let mut queue = conn.new_event_queue::<Wm>();
    let qh = queue.handle();
    conn.display().get_registry(&qh, ());
    let ipc = IpcServer::bind().map_err(|e| format!("cannot create the IPC socket: {e}"))?;
    let mut wm = Wm::new(qh, cfg, config_error, ipc);

    queue
        .roundtrip(&mut wm)
        .map_err(|e| format!("initial roundtrip failed: {e}"))?;

    match &wm.wm {
        None => {
            return Err("the compositor does not offer river_window_manager_v1; \
                        gluewm needs river 0.4 or newer"
                .into())
        }
        Some(proxy) if proxy.version() < 4 => {
            return Err("this river is too old; gluewm needs river 0.4.0 or newer".into())
        }
        Some(_) => {}
    }

    wm.apply_input_config();
    autostart(&wm.cfg);
    log::info!("running");

    while wm.running {
        queue
            .dispatch_pending(&mut wm)
            .map_err(|e| format!("Wayland dispatch failed: {e}"))?;

        wm.expire_focus_cycle();
        wm.broadcast_state();

        if !wm.running {
            break;
        }

        let flush_blocked = match queue.flush() {
            Ok(()) => false,
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => true,
            Err(e) => return Err(format!("lost connection to the compositor: {e}")),
        };

        let Some(guard) = queue.prepare_read() else {
            continue;
        };

        let clients = wm.ipc.client_fds();

        // The compositor, the IPC listener, then one entry per IPC client.
        let mut fds = vec![
            pollfd(guard.connection_fd().as_raw_fd(), flush_blocked),
            pollfd(wm.ipc.listener_fd(), false),
        ];

        fds.extend(
            clients
                .iter()
                .map(|(_, fd, wants_write)| pollfd(*fd, *wants_write)),
        );

        // Woken without input only to end a focus cycle that a pause ends.
        let timeout = wm.focus_cycle_deadline().map_or(-1, |deadline| {
            let left = deadline.saturating_duration_since(Instant::now());
            i32::try_from(left.as_millis()).map_or(i32::MAX, |ms| ms.saturating_add(1))
        });

        // SAFETY: the pointer and length describe `fds`, which outlives the call.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };

        if n < 0 {
            let err = std::io::Error::last_os_error();

            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }

            return Err(format!("poll failed: {err}"));
        }

        if fds[0].revents & libc::POLLIN != 0 {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(format!("lost connection to the compositor: {e}")),
            }
        } else {
            drop(guard);

            if fds[0].revents & (libc::POLLERR | libc::POLLHUP) != 0 {
                return Err("the compositor closed the connection".into());
            }
        }

        if fds[1].revents & libc::POLLIN != 0 {
            wm.ipc.accept();
        }

        for (i, (slot, _, _)) in clients.iter().enumerate() {
            let revents = fds[2 + i].revents;

            if revents & libc::POLLOUT != 0 {
                wm.ipc.flush_client(*slot);
            }

            if revents & libc::POLLIN != 0 {
                for incoming in wm.ipc.read_client(*slot) {
                    handle_incoming(&mut wm, incoming);
                }
            } else if revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                wm.ipc.hangup(*slot);
            }
        }

        // A client may have asked for the key bindings to stay off, or the
        // one that did may be gone.
        wm.sync_key_hold();
    }

    Ok(())
}

fn main() -> ExitCode {
    process::set_name(c"gluewm");
    logging::init("gluewm", false);

    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log::error!("{e}");
            ExitCode::FAILURE
        }
    }
}
