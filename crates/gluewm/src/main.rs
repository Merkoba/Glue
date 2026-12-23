//! gluewm: a floating window manager with manual snapping for river.

mod deco;
mod dispatch;
mod geom;
mod input;
mod ipc_server;
mod keys;
mod protocol;
mod wm;

use glue_common::ipc::Reply;
use glue_common::{Action, Config};
use ipc_server::{Incoming, IpcServer};
use std::os::fd::AsRawFd;
use std::process::ExitCode;
use wayland_client::backend::WaylandError;
use wayland_client::{Connection, Proxy};
use wm::Wm;

struct Logger {
    level: log::LevelFilter,
}

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= self.level
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!(
                "gluewm: {}: {}",
                record.level().as_str().to_lowercase(),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}

fn init_logging() {
    let level = match std::env::var("GLUE_LOG").as_deref() {
        Ok("debug") => log::LevelFilter::Debug,
        Ok("error") => log::LevelFilter::Error,
        Ok("warn") => log::LevelFilter::Warn,
        _ => log::LevelFilter::Info,
    };

    let logger: &'static Logger = Box::leak(Box::new(Logger { level }));
    let _ = log::set_logger(logger);
    log::set_max_level(level);
}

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
        wm::spawn(cmd);
    }
}

fn handle_incoming(wm: &mut Wm, incoming: Incoming) {
    match incoming {
        Incoming::Get { client } => {
            let state = wm.ipc_state();
            wm.ipc.reply(client, &Reply::State(state));
        }
        Incoming::Action {
            client,
            action,
            window,
        } => match Action::parse(&action) {
            Ok(action) => {
                if let Some(id) = window {
                    if wm.window(id).is_none() {
                        wm.ipc.reply(
                            client,
                            &Reply::Error {
                                message: format!("no window {id}"),
                            },
                        );

                        return;
                    }
                }

                wm.queue_action(action, window);
                wm.dirty();
                wm.ipc.reply(client, &Reply::Ok);
            }
            Err(message) => wm.ipc.reply(client, &Reply::Error { message }),
        },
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
        let mut fds = Vec::with_capacity(2 + clients.len());

        fds.push(libc::pollfd {
            fd: guard.connection_fd().as_raw_fd(),
            events: libc::POLLIN | if flush_blocked { libc::POLLOUT } else { 0 },
            revents: 0,
        });

        fds.push(libc::pollfd {
            fd: wm.ipc.listener_fd(),
            events: libc::POLLIN,
            revents: 0,
        });

        for (_, fd, wants_write) in &clients {
            fds.push(libc::pollfd {
                fd: *fd,
                events: libc::POLLIN | if *wants_write { libc::POLLOUT } else { 0 },
                revents: 0,
            });
        }

        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };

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
    }

    Ok(())
}

/// Name the process after the program. A packaged binary can be installed
/// under another file name behind a wrapper (Nix: `.gluewm-wrapped`), and
/// `pkill -x gluewm` goes by this name.
fn set_process_name() {
    // SAFETY: PR_SET_NAME reads a NUL-terminated string, which this is.
    unsafe {
        libc::prctl(libc::PR_SET_NAME, c"gluewm".as_ptr());
    }
}

fn main() -> ExitCode {
    set_process_name();
    init_logging();

    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log::error!("{e}");
            ExitCode::FAILURE
        }
    }
}
