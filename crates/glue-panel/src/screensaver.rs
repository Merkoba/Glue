//! org.freedesktop.ScreenSaver on the session bus, for the one thing
//! programs still use it for: asking that the screen is left alone while
//! they play something (`Inhibit` / `UnInhibit`). Browsers and games ask
//! here instead of, or besides, holding a Wayland idle inhibitor, which the
//! compositor takes care of by itself.

use crate::dbus;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use zbus::fdo::RequestNameFlags;
use zbus::message::Header;
use zbus::Connection;

const NAME: &str = "org.freedesktop.ScreenSaver";

/// The object is looked for at either path, depending on the program.
const PATHS: [&str; 2] = ["/org/freedesktop/ScreenSaver", "/ScreenSaver"];

/// The requests to leave the screen alone that are in force.
#[derive(Default)]
struct Held {
    /// The last cookie handed out.
    last: u32,
    /// The bus name of whoever asked, by the cookie it got.
    holders: HashMap<u32, String>,
}

/// Who asks that the screen is left alone right now. Shared with the bus
/// connection's own thread, where the requests arrive.
pub struct Inhibits {
    held: Mutex<Held>,
    /// Told whenever the first request arrives or the last one ends.
    changed: async_channel::Sender<()>,
}

impl Inhibits {
    /// The list of requests. One that was left behind by a panic is as good
    /// as any other.
    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Somebody asks that the screen is left alone.
    pub fn any(&self) -> bool {
        !self.held().holders.is_empty()
    }

    /// Take the requests out that `keep` turns down, and tell when none is
    /// left.
    fn retain(&self, keep: impl Fn(u32, &str) -> bool) {
        let mut held = self.held();
        let before = held.holders.len();
        held.holders.retain(|cookie, sender| keep(*cookie, sender));

        if before > 0 && held.holders.is_empty() {
            let _ = self.changed.try_send(());
        }
    }
}

/// The D-Bus object. Its methods run on the bus connection's own thread.
struct Server(Arc<Inhibits>);

#[zbus::interface(name = "org.freedesktop.ScreenSaver")]
impl Server {
    /// Leave the screen alone until `UnInhibit` is called with the returned
    /// cookie, or the caller leaves the bus.
    async fn inhibit(
        &self,
        application_name: String,
        reason_for_inhibit: String,
        #[zbus(header)] header: Header<'_>,
    ) -> u32 {
        let sender = header.sender().map(|s| s.to_string()).unwrap_or_default();
        let mut held = self.0.held();

        // Never 0, which some programs take for "no cookie".
        held.last = held.last.checked_add(1).unwrap_or(1);

        let cookie = held.last;
        log::info!("idle: held off by {application_name} ({reason_for_inhibit})");

        if held.holders.is_empty() {
            let _ = self.0.changed.try_send(());
        }

        held.holders.insert(cookie, sender);
        cookie
    }

    /// End the request that `cookie` was handed out for.
    #[zbus(name = "UnInhibit")]
    async fn un_inhibit(&self, cookie: u32, #[zbus(header)] header: Header<'_>) {
        let caller = header.sender().map(|s| s.to_string()).unwrap_or_default();

        // Only its own: cookies are easy to guess.
        self.0
            .retain(|held, sender| held != cookie || sender != caller);
    }
}

/// Become the session's screen saver service and keep `inhibits` current,
/// for as long as the panel runs.
async fn serve(inhibits: Arc<Inhibits>) {
    let conn = match Connection::session().await {
        Ok(conn) => conn,
        Err(e) => {
            log::warn!("idle: no session bus, so programs cannot hold the screen on: {e}");
            return;
        }
    };

    for path in PATHS {
        if let Err(e) = conn
            .object_server()
            .at(path, Server(inhibits.clone()))
            .await
        {
            log::warn!("idle: cannot set up {NAME}: {e}");
            return;
        }
    }

    // A program that goes away without a word takes its requests with it.
    let gone = match dbus::owner_changes(&conn).await {
        Ok(gone) => gone,
        Err(e) => {
            log::warn!("idle: cannot follow the session bus: {e}");
            return;
        }
    };

    // Whoever has the name keeps it: another screen saver or idle daemon
    // was started on purpose.
    if let Err(e) = conn
        .request_name_with_flags(NAME, RequestNameFlags::DoNotQueue.into())
        .await
    {
        log::warn!("idle: cannot get the name {NAME}: {e}");
        return;
    }

    dbus::for_each(gone, |msg| {
        let Some((name, _, new_owner)) = dbus::owner_change(&msg) else {
            return;
        };

        if new_owner.is_empty() {
            inhibits.retain(|_, sender| sender != name);
        }
    })
    .await;
}

/// Start the service. A message arrives on the returned channel whenever
/// [`Inhibits::any`] has changed.
pub fn start() -> (Arc<Inhibits>, async_channel::Receiver<()>) {
    let (changed, changes) = async_channel::unbounded();

    let inhibits = Arc::new(Inhibits {
        held: Mutex::default(),
        changed,
    });

    crate::util::spawn(serve(inhibits.clone()));
    (inhibits, changes)
}
