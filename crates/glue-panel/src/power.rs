//! Suspend, reboot and power off, asked of logind (system D-Bus). Ending the
//! session is not here: that is gluewm's `exit` action.

use crate::dbus;
use crate::sleep::{LOGIND, LOGIND_PATH, MANAGER};
use zbus::Connection;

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

/// Ask logind for `what`. Returns at once; a refusal is only logged.
pub fn request(what: Power) {
    crate::util::spawn(async move {
        let conn = match Connection::system().await {
            Ok(conn) => conn,
            Err(e) => {
                log::error!("power: no system bus for {what:?}: {e}");
                return;
            }
        };

        // Interactive: where logind wants a password first (other users are
        // logged in, say), polkit asks for it, through the panel's own agent.
        let result =
            dbus::call::<_, ()>(&conn, LOGIND, LOGIND_PATH, MANAGER, what.method(), &(true,)).await;

        if let Err(e) = result {
            log::error!("power: logind refused {what:?}: {}", dbus::error_text(&e));
        }
    });
}
