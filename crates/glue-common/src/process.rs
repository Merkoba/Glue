//! Process helpers shared by the binaries: detached shell commands and the
//! process name.

use std::ffi::CStr;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

/// What glue-lock writes on a line of its standard output once the session
/// is locked. glue-panel, which starts it before the machine sleeps, waits
/// for it.
pub const LOCKED_NOTE: &str = "locked";

/// Run a shell command detached from the calling program.
pub fn spawn_shell(cmd: &str) {
    let mut command = Command::new("/bin/sh");
    command.arg("-c").arg(cmd).stdin(Stdio::null());

    // Own session: the child must survive a restart of the program that
    // started it and must not receive signals aimed at it.
    //
    // SAFETY: the closure runs between fork and exec and only calls
    // setsid(), which is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }

    match command.spawn() {
        Ok(mut child) => {
            // Reap it whenever it exits so no zombie is left behind.
            let _ = std::thread::Builder::new()
                .name("reaper".into())
                .stack_size(64 * 1024)
                .spawn(move || {
                    let _ = child.wait();
                });
        }
        Err(e) => log::error!("cannot run {cmd:?}: {e}"),
    }
}

/// Name the process after the program. A packaged binary can be installed
/// under another file name behind a wrapper (Nix: `.gluewm-wrapped`), and
/// `pkill -x <program>` goes by this name.
pub fn set_name(name: &CStr) {
    // SAFETY: PR_SET_NAME reads a NUL-terminated string, which a `CStr` is.
    unsafe {
        libc::prctl(libc::PR_SET_NAME, name.as_ptr());
    }
}
