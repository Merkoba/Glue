//! What glue's GTK programs (glue-panel, glue-lock) share to talk to the
//! session around them: thin D-Bus helpers, the MPRIS media players, the
//! volume of the default output and what logind is asked to do with the
//! machine. Everything here runs on the GTK main loop.

pub mod audio;
pub mod dbus;
pub mod mpris;
pub mod power;
pub mod util;
