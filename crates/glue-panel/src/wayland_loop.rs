//! The loop of a thread that has a Wayland connection of its own (the
//! clipboard watch, the idle watch): waiting for the compositor and for the
//! main loop at once.

use std::io::Read;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use wayland_client::backend::WaylandError;
use wayland_client::EventQueue;

/// What ended a wait.
pub enum Turn {
    /// The compositor said something, or nothing worth telling happened.
    Events,
    /// The main loop wrote to the socket: it has something for the thread.
    Woken,
    /// The other end of the socket is gone, and with it whoever the thread
    /// worked for.
    Closed,
}

/// Handle the events that have arrived, send what is to be sent and wait for
/// more, or for a byte on `woken`. `woken` must not block.
pub fn turn<S>(
    queue: &mut EventQueue<S>,
    state: &mut S,
    woken: &mut UnixStream,
) -> Result<Turn, String> {
    queue
        .dispatch_pending(state)
        .map_err(|e| format!("Wayland dispatch failed: {e}"))?;

    let flush_blocked = match queue.flush() {
        Ok(()) => false,
        Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => true,
        Err(e) => return Err(format!("lost connection to the compositor: {e}")),
    };

    // Events that came in meanwhile are handled first, by the next turn.
    let Some(guard) = queue.prepare_read() else {
        return Ok(Turn::Events);
    };

    let out = if flush_blocked { libc::POLLOUT } else { 0 };

    let mut fds = [
        pollfd(guard.connection_fd(), libc::POLLIN | out),
        pollfd(woken.as_fd(), libc::POLLIN),
    ];

    if let Err(e) = poll(&mut fds, -1) {
        return Err(format!("poll failed: {e}"));
    }

    if fds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
        match guard.read() {
            Ok(_) => {}
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(format!("lost connection to the compositor: {e}")),
        }
    } else {
        drop(guard);
    }

    if fds[1].revents == 0 {
        return Ok(Turn::Events);
    }

    let mut bytes = [0; 64];

    // Only there to wake the thread; what it says does not matter.
    loop {
        match woken.read(&mut bytes) {
            Ok(0) => return Ok(Turn::Closed),
            Ok(_) => {}
            Err(_) => return Ok(Turn::Woken),
        }
    }
}

/// A `pollfd` waiting for `events` on `fd`.
pub fn pollfd(fd: BorrowedFd, events: libc::c_short) -> libc::pollfd {
    libc::pollfd {
        fd: fd.as_raw_fd(),
        events,
        revents: 0,
    }
}

/// Wait until one of `fds` has something, or `timeout` milliseconds passed
/// (never, when negative). Returns how many have something.
pub fn poll(fds: &mut [libc::pollfd], timeout: i32) -> std::io::Result<usize> {
    loop {
        // SAFETY: the pointer and length describe `fds`, which outlives the call.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };

        if n >= 0 {
            return Ok(n as usize);
        }

        let error = std::io::Error::last_os_error();

        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}
