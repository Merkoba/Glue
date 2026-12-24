//! Suspend, reboot and power off, asked of logind (system D-Bus). Ending the
//! session is not here: that is gluewm's `exit` action.

use crate::dbus;
use zbus::Connection;

/// logind: its name, the path of its manager and the manager's interface.
pub const LOGIND: &str = "org.freedesktop.login1";
pub const LOGIND_PATH: &str = "/org/freedesktop/login1";
pub const MANAGER: &str = "org.freedesktop.login1.Manager";

/// What the machine can be asked to do.
#[derive(Clone, Copy, Debug)]
pub enum Power {
    Suspend,
    Reboot,
    Off,
}

impl Power {
    /// The method of logind's manager that does it.
    fn method(self) -> &'static str {
        match self {
            Power::Suspend => "Suspend",
            Power::Reboot => "Reboot",
            Power::Off => "PowerOff",
        }
    }
}

/// Ask logind for `what`, and wait for its answer: logind gives it as soon
/// as it has agreed, before the machine goes down. A refusal comes back as
/// what to tell the user.
///
/// `interactive` lets polkit ask for a password where logind wants one first
/// (other users are logged in, say). That takes somebody able to show the
/// question: without it, logind refuses instead.
pub async fn ask(what: Power, interactive: bool) -> Result<(), String> {
    let conn = Connection::system()
        .await
        .map_err(|e| format!("no system bus: {e}"))?;

    let body = (interactive,);

    dbus::call::<_, ()>(&conn, LOGIND, LOGIND_PATH, MANAGER, what.method(), &body)
        .await
        .map_err(|e| dbus::error_text(&e))
}

/// Ask logind for `what`, letting polkit ask for a password. Returns at
/// once; a refusal is only logged.
pub fn request(what: Power) {
    crate::util::spawn(async move {
        if let Err(e) = ask(what, true).await {
            log::error!("power: logind refused {what:?}: {e}");
        }
    });
}
