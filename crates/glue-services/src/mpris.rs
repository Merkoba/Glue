//! MPRIS media players on the session bus.

use crate::dbus::{self, Props};
use crate::util::Signal;
use futures_util::future::{self, Either};
use gtk::glib;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use zbus::zvariant::Value;
use zbus::Connection;

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const ROOT_IFACE: &str = "org.mpris.MediaPlayer2";
const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";

/// How long a player gets to say what it is. One that hangs (a stopped
/// process still owns its name) is left out rather than waited for.
const ANSWER_LIMIT: Duration = Duration::from_secs(5);

/// The properties of one interface of a player, unless it takes too long.
async fn player_props(conn: &Connection, bus: &str, iface: &str) -> Option<dbus::Props> {
    let asked = std::pin::pin!(dbus::get_all(conn, bus, PATH, iface));

    match future::select(asked, glib::timeout_future(ANSWER_LIMIT)).await {
        Either::Left((props, _)) => props.ok(),
        Either::Right(_) => {
            log::warn!("mpris: {bus} does not answer, leaving it out");
            None
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Player {
    pub bus: String,
    /// Unique connection name owning `bus`; signals arrive from it.
    pub owner: String,
    pub pid: u32,
    pub identity: String,
    pub desktop_entry: String,
    pub status: String,
    pub title: String,
    pub artist: String,
    /// Where the player says the art of the track is (`mpris:artUrl`);
    /// empty when it names none.
    pub art_url: String,
    pub can_next: bool,
    pub can_previous: bool,
    pub can_control: bool,
    /// The player's own volume, 0.0 to 1.0; `None` when it has none.
    pub volume: Option<f64>,
}

impl Player {
    pub fn playing(&self) -> bool {
        self.status == "Playing"
    }

    /// "Artist - Title", or whichever part is known.
    pub fn track(&self) -> String {
        match (self.artist.is_empty(), self.title.is_empty()) {
            (false, false) => format!("{} - {}", self.artist, self.title),
            (true, false) => self.title.clone(),
            _ => self.identity.clone(),
        }
    }
}

#[derive(Default)]
pub struct Mpris {
    conn: RefCell<Option<Connection>>,
    players: RefCell<Vec<Player>>,
    pub changed: Signal,
}

/// Update a player from (a changed subset of) its properties.
fn apply_player_props(player: &mut Player, props: &Props) {
    if let Some(s) = dbus::p_str(props, "PlaybackStatus") {
        player.status = s;
    }

    if let Some(b) = dbus::p_bool(props, "CanGoNext") {
        player.can_next = b;
    }

    if let Some(b) = dbus::p_bool(props, "CanGoPrevious") {
        player.can_previous = b;
    }

    if let Some(b) = dbus::p_bool(props, "CanControl") {
        player.can_control = b;
    }

    if let Some(v) = dbus::p_f64(props, "Volume") {
        player.volume = Some(v);
    }

    if let Some(Value::Dict(meta)) = props.get("Metadata").map(|v| dbus::unwrap_variant(v)) {
        player.title.clear();
        player.artist.clear();
        player.art_url.clear();

        for (key, value) in meta.iter() {
            let Value::Str(key) = key else { continue };

            match (key.as_str(), dbus::unwrap_variant(value)) {
                ("xesam:title", Value::Str(s)) => player.title = s.to_string(),
                ("mpris:artUrl", Value::Str(s)) => player.art_url = s.to_string(),
                ("xesam:artist", Value::Array(a)) => {
                    let names: Vec<String> = a
                        .iter()
                        .filter_map(|v| match v {
                            Value::Str(s) => Some(s.to_string()),
                            _ => None,
                        })
                        .collect();

                    player.artist = names.join(", ");
                }
                _ => {}
            }
        }
    }
}

impl Mpris {
    pub fn new() -> Rc<Mpris> {
        let this = Rc::new(Mpris::default());
        let weak = Rc::downgrade(&this);

        crate::util::spawn(async move {
            let conn = match Connection::session().await {
                Ok(c) => c,
                Err(e) => {
                    log::warn!("mpris: no session bus: {e}");
                    return;
                }
            };

            let Some(this) = weak.upgrade() else { return };
            *this.conn.borrow_mut() = Some(conn.clone());

            // Subscribe before listing so no player is missed in between.
            let names = dbus::owner_changes(&conn).await;

            let props = dbus::signals(
                &conn,
                None,
                dbus::PROPERTIES,
                Some("PropertiesChanged"),
                Some(PATH),
            )
            .await;

            // The listeners run before the players there are now are
            // asked, and each of those is asked on its own: a player that
            // is slow to answer holds up neither the others nor the changes
            // that come in meanwhile.
            if let Ok(stream) = names {
                let weak = weak.clone();
                let conn = conn.clone();

                crate::util::spawn(dbus::for_each(stream, move |msg| {
                    let Some((name, _old, new)) = dbus::owner_change(&msg) else {
                        return;
                    };

                    if !name.starts_with(PREFIX) {
                        return;
                    }

                    let Some(this) = weak.upgrade() else { return };
                    this.remove(&name);

                    if !new.is_empty() {
                        let conn = conn.clone();
                        crate::util::spawn(async move { this.add(&conn, name).await });
                    }
                }));
            }

            if let Ok(stream) = props {
                let weak = weak.clone();

                crate::util::spawn(dbus::for_each(stream, move |msg| {
                    let Some(this) = weak.upgrade() else { return };
                    let header = msg.header();

                    let Some(sender) = header.sender().map(|s| s.to_string()) else {
                        return;
                    };

                    let Ok((iface, changed, _)) =
                        msg.body().deserialize::<(String, Props, Vec<String>)>()
                    else {
                        return;
                    };

                    if iface != PLAYER_IFACE {
                        return;
                    }

                    // Nothing that is shown follows a player's own volume,
                    // so a change of only that (every step of a slider
                    // drag) is stored without telling the listeners.
                    let shown = changed.keys().any(|k| k != "Volume");

                    let mut touched = false;

                    for p in this
                        .players
                        .borrow_mut()
                        .iter_mut()
                        .filter(|p| p.owner == sender)
                    {
                        apply_player_props(p, &changed);
                        touched = true;
                    }

                    if touched && shown {
                        this.changed.emit();
                    }
                }));
            }

            if let Ok(list) = dbus::daemon_call::<_, Vec<String>>(&conn, "ListNames", &()).await {
                for name in list.into_iter().filter(|n| n.starts_with(PREFIX)) {
                    let (this, conn) = (this.clone(), conn.clone());
                    crate::util::spawn(async move { this.add(&conn, name).await });
                }
            }
        });

        this
    }

    async fn add(&self, conn: &Connection, bus: String) {
        let mut player = Player {
            bus: bus.clone(),
            ..Default::default()
        };

        player.owner = dbus::daemon_call(conn, "GetNameOwner", &(bus.as_str(),))
            .await
            .unwrap_or_default();

        player.pid = dbus::daemon_call(conn, "GetConnectionUnixProcessID", &(bus.as_str(),))
            .await
            .unwrap_or(0);

        // Without these it is no player to show; the name and the desktop
        // entry it can do without.
        let Some(props) = player_props(conn, &bus, PLAYER_IFACE).await else {
            return;
        };

        apply_player_props(&mut player, &props);

        if let Some(root) = player_props(conn, &bus, ROOT_IFACE).await {
            player.identity = dbus::p_str(&root, "Identity").unwrap_or_default();
            player.desktop_entry = dbus::p_str(&root, "DesktopEntry").unwrap_or_default();
        }

        {
            let mut players = self.players.borrow_mut();
            players.retain(|p| p.bus != bus);
            players.push(player);
        }

        self.changed.emit();
    }

    fn remove(&self, bus: &str) {
        let before = self.players.borrow().len();
        self.players.borrow_mut().retain(|p| p.bus != bus);

        if self.players.borrow().len() != before {
            self.changed.emit();
        }
    }

    /// All players that are there, in the order they appeared.
    pub fn players(&self) -> Vec<Player> {
        self.players.borrow().clone()
    }

    /// The player that owns a bus name, as it is now.
    pub fn player(&self, bus: &str) -> Option<Player> {
        self.players.borrow().iter().find(|p| p.bus == bus).cloned()
    }

    /// The player belonging to an application, if it has one. The process
    /// of the window decides where it can: of two instances of a program
    /// (two mpv windows) each has its own player, and both name the same
    /// desktop entry.
    pub fn player_for(&self, app_id: &str, desktop_id: Option<&str>, pid: i32) -> Option<Player> {
        let players = self.players.borrow();

        let ids: Vec<String> = [Some(app_id), desktop_id]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
            .collect();

        let short = |s: &str| s.rsplit('.').next().unwrap_or(s).to_string();

        let by_pid = players.iter().find(|p| pid > 0 && p.pid == pid as u32);

        let by_entry = || {
            players.iter().find(|p| {
                let entry = p.desktop_entry.to_lowercase();

                !entry.is_empty()
                    && ids
                        .iter()
                        .any(|id| *id == entry || short(id) == short(&entry))
            })
        };

        let by_name = || {
            players.iter().find(|p| {
                // org.mpris.MediaPlayer2.firefox.instance_1_2 -> "firefox"
                let tail = p.bus[PREFIX.len()..]
                    .split('.')
                    .next()
                    .unwrap_or("")
                    .to_lowercase();

                !tail.is_empty() && ids.iter().any(|id| *id == tail || short(id) == tail)
            })
        };

        by_pid.or_else(by_entry).or_else(by_name).cloned()
    }

    /// Call a method of the Player interface: PlayPause, Next, Previous, ...
    pub fn control(&self, bus: &str, method: &'static str) {
        let Some(conn) = self.conn.borrow().clone() else {
            return;
        };

        let bus = bus.to_string();

        crate::util::spawn(async move {
            if let Err(e) = dbus::call::<_, ()>(&conn, &bus, PATH, PLAYER_IFACE, method, &()).await
            {
                log::warn!("mpris: {method} on {bus} failed: {e}");
            }
        });
    }

    /// Set a player's own volume, 0.0 to 1.0.
    pub fn set_volume(&self, bus: &str, volume: f64) {
        let Some(conn) = self.conn.borrow().clone() else {
            return;
        };

        // Kept here too: not every player announces the change.
        for p in self
            .players
            .borrow_mut()
            .iter_mut()
            .filter(|p| p.bus == bus)
        {
            p.volume = Some(volume);
        }

        let bus = bus.to_string();

        crate::util::spawn(async move {
            let set = dbus::set(
                &conn,
                &bus,
                PATH,
                PLAYER_IFACE,
                "Volume",
                Value::F64(volume),
            );

            if let Err(e) = set.await {
                log::warn!("mpris: setting the volume of {bus} failed: {e}");
            }
        });
    }
}
