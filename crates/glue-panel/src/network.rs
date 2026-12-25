//! NetworkManager's D-Bus API: the connection state and the Wi-Fi networks.
//!
//! There are two parts with lifetimes of their own, which share nothing but
//! the bus connection:
//!
//! - The status (`watch_status`, `status`, `status_changed`) is what the
//!   panel icon shows. It is followed for as long as the panel runs, through
//!   one subscription to the properties of NetworkManager's root object.
//!   Those only change when a connection comes or goes, so nothing is polled
//!   and nothing happens while the network stays as it is.
//! - The Wi-Fi networks (`state`, `changed`) are on demand: access points
//!   are only watched, queried and scanned for while an applet popup is open
//!   (`begin_scan` .. `end_scan`). With every popup closed that part has no
//!   signal subscriptions, timers or refreshes.

use crate::dbus::{self, Demand, Props};
use crate::util::{Debounce, Signal};
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::Connection;

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const AP: &str = "org.freedesktop.NetworkManager.AccessPoint";
const SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
const SETTINGS_PATH: &str = "/org/freedesktop/NetworkManager/Settings";
const CONNECTION: &str = "org.freedesktop.NetworkManager.Settings.Connection";

const KEY_MGMT_PSK: u32 = 0x100;
const KEY_MGMT_8021X: u32 = 0x200;
const KEY_MGMT_SAE: u32 = 0x400;

/// How often to ask for a fresh scan while an applet is open.
const RESCAN_SECS: u32 = 8;

/// NetworkManager's overall state (`NMState`): connecting, and the lowest of
/// the connected ones.
const NM_CONNECTING: u32 = 40;
const NM_CONNECTED: u32 = 50;

/// State of an active connection (`NMActiveConnectionState`) that is up.
const ACTIVE_UP: u32 = 2;

/// What the connection in use runs over.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Link {
    /// Not connected.
    #[default]
    None,
    Connecting,
    Wifi,
    Wired,
    /// Connected over something else (mobile broadband, a tunnel, ...).
    Other,
}

/// How far the connection in use reaches, as NetworkManager's connectivity
/// check sees it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Reach {
    /// The internet, or unknown (the check can be turned off).
    #[default]
    Full,
    /// A sign-in page is in the way.
    Portal,
    /// The local network at most.
    Limited,
}

/// What the panel icon shows: whether there is a connection, and of which
/// kind. Signal strength is left out on purpose: it changes all the time,
/// and following it would keep the panel busy for a few bars.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetStatus {
    /// NetworkManager is running.
    pub available: bool,
    pub wifi_enabled: bool,
    pub link: Link,
    /// Name of the connection in use or being made; for Wi-Fi that is the
    /// network's name unless the profile was renamed.
    pub name: Option<String>,
    pub reach: Reach,
    /// Name of a VPN that is up.
    pub vpn: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Security {
    Open,
    /// WPA/WPA2 personal.
    Psk,
    /// WPA3 personal.
    Sae,
    /// 802.1X: needs a full connection editor.
    Enterprise,
    /// WEP and other relics.
    Unsupported,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AccessPoint {
    pub ssid: String,
    pub path: String,
    pub strength: u32,
    pub security: Security,
    pub active: bool,
    /// Saved connection profile for this network, if any.
    pub known: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NetState {
    /// NetworkManager is running.
    pub available: bool,
    pub has_wifi: bool,
    pub wifi_enabled: bool,
    pub wired: bool,
    pub ssid: Option<String>,
    pub strength: u32,
    /// NM device state: 100 is connected, 40..90 is connecting.
    pub device_state: u32,
    pub aps: Vec<AccessPoint>,
}

impl NetState {
    pub fn connecting(&self) -> bool {
        (40..100).contains(&self.device_state)
    }
}

pub struct Network {
    conn: RefCell<Option<Connection>>,
    device: RefCell<Option<String>>,
    state: RefCell<NetState>,
    /// Which applets are open, and the listeners and rescan timer that only
    /// live while one is.
    demand: Demand,
    pub message: RefCell<Option<String>>,
    pub changed: Signal,
    debounce: RefCell<Option<Rc<Debounce>>>,
    /// What the panel icons show; current once `watch_status` has run.
    status: RefCell<NetStatus>,
    pub status_changed: Signal,
    status_debounce: RefCell<Option<Rc<Debounce>>>,
    status_watched: Cell<bool>,
    /// Number of the latest status refresh, so one that was overtaken while
    /// it waited for answers can tell.
    status_serial: Cell<u64>,
}

pub fn signal_icon(strength: u32) -> &'static str {
    match strength {
        0..=24 => "network-wireless-signal-weak-symbolic",
        25..=49 => "network-wireless-signal-ok-symbolic",
        50..=74 => "network-wireless-signal-good-symbolic",
        _ => "network-wireless-signal-excellent-symbolic",
    }
}

fn security_of(props: &Props) -> Security {
    let flags = dbus::p_u32(props, "Flags").unwrap_or(0);
    let wpa = dbus::p_u32(props, "WpaFlags").unwrap_or(0);
    let rsn = dbus::p_u32(props, "RsnFlags").unwrap_or(0);
    let both = wpa | rsn;

    if both & KEY_MGMT_8021X != 0 {
        Security::Enterprise
    } else if both & KEY_MGMT_PSK != 0 {
        Security::Psk
    } else if both & KEY_MGMT_SAE != 0 {
        Security::Sae
    } else if both == 0 && flags & 1 == 0 {
        Security::Open
    } else {
        Security::Unsupported
    }
}

/// A network name, which NetworkManager hands out as raw bytes.
fn ssid_of(props: &Props, key: &str) -> Option<String> {
    dbus::p_bytes(props, key).map(|b| String::from_utf8_lossy(&b).into_owned())
}

impl Network {
    /// Create the service. It stays idle (no bus connection, no listeners)
    /// until the status is watched or an applet opens.
    pub fn new() -> Rc<Network> {
        let net = Rc::new(Network {
            conn: RefCell::new(None),
            device: RefCell::new(None),
            state: RefCell::new(NetState::default()),
            demand: Demand::default(),
            message: RefCell::new(None),
            changed: Signal::default(),
            debounce: RefCell::new(None),
            status: RefCell::new(NetStatus::default()),
            status_changed: Signal::default(),
            status_debounce: RefCell::new(None),
            status_watched: Cell::new(false),
            status_serial: Cell::new(0),
        });

        let weak = Rc::downgrade(&net);

        let debounce = Debounce::new(400, move || {
            if let Some(net) = weak.upgrade() {
                crate::util::spawn(async move { net.refresh().await });
            }
        });

        *net.debounce.borrow_mut() = Some(debounce);
        let weak = Rc::downgrade(&net);

        // Connecting walks through several states within a second or two.
        let status_debounce = Debounce::new(300, move || {
            if let Some(net) = weak.upgrade() {
                crate::util::spawn(async move { net.refresh_status().await });
            }
        });

        *net.status_debounce.borrow_mut() = Some(status_debounce);
        net
    }

    /// What the panel icon shows. Empty until `watch_status` has had its
    /// first answer.
    pub fn status(&self) -> NetStatus {
        self.status.borrow().clone()
    }

    /// Follow the connection state from now on, for the panel icons. Called
    /// by every icon; only the first call does something.
    pub fn watch_status(self: &Rc<Self>) {
        if self.status_watched.replace(true) {
            return;
        }

        let this = self.clone();

        crate::util::spawn(async move {
            let Some(conn) = this.connection().await else {
                return;
            };

            let Some(debounce) = this.status_debounce.borrow().clone() else {
                return;
            };

            // Only the root object: its properties sum up the connections,
            // and they are quiet while nothing connects or disconnects. The
            // listeners live as long as the panel, so their handles are not
            // kept (dropping one does not stop its task).
            match dbus::property_changes(&conn, NM, NM, Some(NM_PATH)).await {
                Ok(stream) => {
                    let d = debounce.clone();
                    glib::spawn_future_local(dbus::for_each(stream, move |_| d.trigger()));
                }
                Err(e) => log::warn!("network: cannot watch the connection state: {e}"),
            }

            // The root object lists a connection from the moment it starts
            // to come up, and need not change again when it is up: a VPN
            // takes seconds to get there and, without a default route of
            // its own, changes nothing else. The state of the connections
            // themselves is as quiet as the root object: it only changes
            // while one comes or goes.
            let d = debounce.clone();
            let watch = dbus::on_property_change(&conn, NM, ACTIVE, "State", move || d.trigger());

            if let Err(e) = watch.await {
                log::warn!("network: cannot watch the connections: {e}");
            }

            // NetworkManager starting or stopping.
            let _ = dbus::on_owner_change(&conn, NM, move || debounce.trigger()).await;

            this.refresh_status().await;
        });
    }

    /// Read the connection state again and announce it if it changed.
    async fn refresh_status(self: Rc<Self>) {
        let Some(conn) = self.conn.borrow().clone() else {
            return;
        };

        let serial = self.status_serial.get() + 1;
        self.status_serial.set(serial);
        let mut new = NetStatus::default();

        if let Ok(nm) = dbus::get_all(&conn, NM, NM_PATH, NM).await {
            let path_of = |key: &str| dbus::p_str(&nm, key).filter(|p| p != "/");
            let primary = path_of("PrimaryConnection");
            let activating = path_of("ActivatingConnection");
            let state = dbus::p_u32(&nm, "State").unwrap_or(0);
            new.available = true;
            new.wifi_enabled = dbus::p_bool(&nm, "WirelessEnabled").unwrap_or(false);

            // The connection with the default route decides; without one
            // (only a container bridge is up, say) there is no connection.
            if state >= NM_CONNECTED && primary.is_some() {
                new.link = match dbus::p_str(&nm, "PrimaryConnectionType").as_deref() {
                    Some("802-11-wireless") => Link::Wifi,
                    Some("802-3-ethernet") => Link::Wired,
                    _ => Link::Other,
                };

                new.reach = match dbus::p_u32(&nm, "Connectivity") {
                    Some(2) => Reach::Portal,
                    Some(1 | 3) => Reach::Limited,
                    _ => Reach::Full,
                };
            } else if state == NM_CONNECTING || activating.is_some() {
                new.link = Link::Connecting;
            }

            let shown = match new.link {
                Link::None => None,
                Link::Connecting => activating,
                _ => primary,
            };

            // A handful at most: the connection in use, a VPN, bridges.
            for path in dbus::p_paths(&nm, "ActiveConnections") {
                let Ok(active) = dbus::get_all(&conn, NM, &path, ACTIVE).await else {
                    continue;
                };

                let id = dbus::p_str(&active, "Id");

                // WireGuard is a device of its own to NetworkManager, not
                // one of its VPN plugins.
                let vpn = dbus::p_bool(&active, "Vpn").unwrap_or(false)
                    || dbus::p_str(&active, "Type").is_some_and(|t| t == "wireguard");

                if vpn && new.vpn.is_none() && dbus::p_u32(&active, "State") == Some(ACTIVE_UP) {
                    new.vpn = id.clone();
                }

                if shown.as_deref() == Some(path.as_str()) {
                    new.name = id;
                }
            }
        }

        // A later refresh started while this one waited: its answer counts.
        if self.status_serial.get() != serial {
            return;
        }

        if *self.status.borrow() != new {
            *self.status.borrow_mut() = new;
            self.status_changed.emit();
        }
    }

    pub fn state(&self) -> NetState {
        self.state.borrow().clone()
    }

    fn trigger(&self) {
        if let Some(d) = self.debounce.borrow().as_ref() {
            d.trigger();
        }
    }

    /// Whether `state` is current. False from the moment an applet opens
    /// until NetworkManager has answered, and always while none is open.
    pub fn loaded(&self) -> bool {
        self.demand.loaded()
    }

    /// An applet opened: list access points and keep the list fresh.
    pub fn begin_scan(self: &Rc<Self>) {
        *self.message.borrow_mut() = None;

        // Another applet is already open and everything is running.
        if !self.demand.open() {
            self.request_scan();
            return;
        }

        let this = self.clone();
        crate::util::spawn(async move { this.watch().await });
    }

    /// An applet closed. When it was the last one, stop everything.
    pub fn end_scan(&self) {
        if !self.demand.close() {
            return;
        }

        // Nobody keeps this current from here on, so do not keep it around.
        *self.state.borrow_mut() = NetState::default();
    }

    /// The system bus connection, made the first time it is needed.
    async fn connection(&self) -> Option<Connection> {
        let cached = self.conn.borrow().clone();

        if cached.is_some() {
            return cached;
        }

        match Connection::system().await {
            Ok(conn) => {
                *self.conn.borrow_mut() = Some(conn.clone());
                Some(conn)
            }
            Err(e) => {
                log::warn!("network: no system bus: {e}");
                None
            }
        }
    }

    /// Runs when the first applet opens: listen for changes, load the state
    /// and scan, until `end_scan` tears the listeners down again.
    async fn watch(self: Rc<Self>) {
        let session = self.demand.session();

        let Some(conn) = self.connection().await else {
            // Show the applet as "not available" instead of loading forever.
            if self.demand.in_session(session) {
                self.demand.set_loaded();
                self.changed.emit();
            }

            return;
        };

        let Some(debounce) = self.debounce.borrow().clone() else {
            return;
        };

        let mut watchers = Vec::new();

        // Anything NetworkManager reports as changed triggers a refresh;
        // bursts are collapsed by the debounce.
        for (iface, member) in [
            (dbus::PROPERTIES, Some("PropertiesChanged")),
            (NM, None),
            (WIRELESS, None),
            (SETTINGS, None),
        ] {
            if let Ok(stream) = dbus::signals(&conn, Some(NM), iface, member, None).await {
                let d = debounce.clone();
                watchers.push(glib::spawn_future_local(dbus::for_each(
                    stream,
                    move |_| d.trigger(),
                )));
            }
        }

        // NetworkManager starting or stopping.
        watchers.extend(dbus::on_owner_change(&conn, NM, move || debounce.trigger()).await);

        let weak = Rc::downgrade(&self);

        watchers.push(glib::spawn_future_local(async move {
            loop {
                glib::timeout_future_seconds(RESCAN_SECS).await;

                let Some(net) = weak.upgrade() else {
                    break;
                };

                net.request_scan();
            }
        }));

        // The applet closed (and maybe reopened) while subscribing.
        if !self.demand.keep(session, watchers) {
            return;
        }

        self.clone().refresh().await;

        // The scan needs the Wi-Fi device, which the refresh just found.
        if self.demand.in_session(session) {
            self.request_scan();
        }
    }

    pub fn request_scan(self: &Rc<Self>) {
        let (Some(conn), Some(device)) = (self.conn.borrow().clone(), self.device.borrow().clone())
        else {
            return;
        };

        crate::util::spawn(async move {
            let options: HashMap<&str, Value> = HashMap::new();

            // Fails harmlessly when a scan is already running.
            let _ =
                dbus::call::<_, ()>(&conn, NM, &device, WIRELESS, "RequestScan", &(options,)).await;
        });
    }

    async fn refresh(self: Rc<Self>) {
        let session = self.demand.session();

        // Late triggers (a debounce still pending, an action finishing)
        // must not wake anything up once the applets are closed.
        if !self.demand.in_session(session) {
            return;
        }

        let Some(conn) = self.conn.borrow().clone() else {
            return;
        };

        let mut new = NetState::default();
        let mut wifi_device = None;

        if let Ok(nm) = dbus::get_all(&conn, NM, NM_PATH, NM).await {
            new.available = true;
            new.wifi_enabled = dbus::p_bool(&nm, "WirelessEnabled").unwrap_or(false);

            new.wired =
                dbus::p_str(&nm, "PrimaryConnectionType").is_some_and(|t| t == "802-3-ethernet");

            for path in dbus::p_paths(&nm, "Devices") {
                let Ok(dev) = dbus::get_all(&conn, NM, &path, DEVICE).await else {
                    continue;
                };

                if dbus::p_u32(&dev, "DeviceType") == Some(2) {
                    new.has_wifi = true;
                    new.device_state = dbus::p_u32(&dev, "State").unwrap_or(0);
                    wifi_device = Some(path);
                    break;
                }
            }
        }

        if let Some(device) = &wifi_device {
            if let Ok(wireless) = dbus::get_all(&conn, NM, device, WIRELESS).await {
                let active = dbus::p_str(&wireless, "ActiveAccessPoint").filter(|p| p != "/");

                if let Some(active) = &active {
                    if let Ok(ap) = dbus::get_all(&conn, NM, active, AP).await {
                        new.ssid = ssid_of(&ap, "Ssid");

                        new.strength = dbus::p_u32(&ap, "Strength").unwrap_or(0);
                    }
                }

                let known = self.known_networks(&conn).await;
                let mut by_ssid: HashMap<String, AccessPoint> = HashMap::new();

                for path in dbus::p_paths(&wireless, "AccessPoints") {
                    let Ok(ap) = dbus::get_all(&conn, NM, &path, AP).await else {
                        continue;
                    };

                    let Some(ssid) = ssid_of(&ap, "Ssid").filter(|s| !s.is_empty()) else {
                        continue;
                    };

                    let entry = AccessPoint {
                        known: known.get(&ssid).cloned(),
                        active: active.as_deref() == Some(path.as_str()),
                        strength: dbus::p_u32(&ap, "Strength").unwrap_or(0),
                        security: security_of(&ap),
                        ssid: ssid.clone(),
                        path,
                    };

                    // One row per network name: the connected access
                    // point wins, otherwise the strongest.
                    match by_ssid.get(&ssid) {
                        Some(old)
                            if old.active || (!entry.active && old.strength >= entry.strength) => {}
                        _ => {
                            by_ssid.insert(ssid, entry);
                        }
                    }
                }

                let mut aps: Vec<AccessPoint> = by_ssid.into_values().collect();

                aps.sort_by(|a, b| {
                    (b.active, b.known.is_some(), b.strength, &a.ssid).cmp(&(
                        a.active,
                        a.known.is_some(),
                        a.strength,
                        &b.ssid,
                    ))
                });

                new.aps = aps;
            }
        }

        // Closed while the queries above were in flight: drop the result.
        if !self.demand.in_session(session) {
            return;
        }

        *self.device.borrow_mut() = wifi_device;

        // The first answer after opening is always announced, even when it
        // matches the empty state, so the applet can stop showing "loading".
        let first = self.demand.set_loaded();

        if first || *self.state.borrow() != new {
            *self.state.borrow_mut() = new;
            self.changed.emit();
        }
    }

    /// SSID -> saved connection profile path.
    async fn known_networks(&self, conn: &Connection) -> HashMap<String, String> {
        let mut known = HashMap::new();

        let Ok(paths) = dbus::call::<_, Vec<OwnedObjectPath>>(
            conn,
            NM,
            SETTINGS_PATH,
            SETTINGS,
            "ListConnections",
            &(),
        )
        .await
        else {
            return known;
        };

        for path in dbus::paths_to_strings(paths) {
            let settings = dbus::call::<_, HashMap<String, HashMap<String, OwnedValue>>>(
                conn,
                NM,
                &path,
                CONNECTION,
                "GetSettings",
                &(),
            )
            .await;

            let Ok(settings) = settings else { continue };

            let Some(wifi) = settings.get("802-11-wireless") else {
                continue;
            };

            if let Some(ssid) = ssid_of(wifi, "ssid") {
                known.insert(ssid, path);
            }
        }

        known
    }

    fn report(self: &Rc<Self>, what: &str, result: zbus::Result<()>) {
        if let Err(e) = result {
            let text = dbus::error_text(&e);
            log::warn!("network: {what}: {text}");
            *self.message.borrow_mut() = Some(format!("{what}: {text}"));
            self.changed.emit();
        }

        self.trigger();
    }

    pub fn set_wifi_enabled(self: &Rc<Self>, enabled: bool) {
        let Some(conn) = self.conn.borrow().clone() else {
            return;
        };

        let this = self.clone();

        crate::util::spawn(async move {
            let r = dbus::set(
                &conn,
                NM,
                NM_PATH,
                NM,
                "WirelessEnabled",
                Value::Bool(enabled),
            )
            .await;

            this.report("Could not switch Wi-Fi", r);
        });
    }

    /// Connect to a network. `password` is needed for secured networks
    /// that have no saved profile yet.
    pub fn connect(self: &Rc<Self>, ap: &AccessPoint, password: Option<String>) {
        let (Some(conn), Some(device)) = (self.conn.borrow().clone(), self.device.borrow().clone())
        else {
            return;
        };

        *self.message.borrow_mut() = None;
        let this = self.clone();
        let ap = ap.clone();

        crate::util::spawn(async move {
            let (Ok(device_path), Ok(ap_path)) = (
                ObjectPath::try_from(device.as_str()),
                ObjectPath::try_from(ap.path.as_str()),
            ) else {
                return;
            };

            let result = if let Some(profile) = ap
                .known
                .as_deref()
                .and_then(|p| ObjectPath::try_from(p).ok())
            {
                dbus::call::<_, OwnedObjectPath>(
                    &conn,
                    NM,
                    NM_PATH,
                    NM,
                    "ActivateConnection",
                    &(profile, device_path, ap_path),
                )
                .await
                .map(|_| ())
            } else {
                // NetworkManager fills in everything it can derive from the
                // access point; only the secret has to be supplied.
                let mut settings: HashMap<&str, HashMap<&str, Value>> = HashMap::new();

                if let Some(password) = password.as_deref() {
                    let key_mgmt = if ap.security == Security::Sae {
                        "sae"
                    } else {
                        "wpa-psk"
                    };

                    let mut security = HashMap::new();
                    security.insert("key-mgmt", Value::from(key_mgmt));
                    security.insert("psk", Value::from(password));
                    settings.insert("802-11-wireless-security", security);
                }

                dbus::call::<_, (OwnedObjectPath, OwnedObjectPath)>(
                    &conn,
                    NM,
                    NM_PATH,
                    NM,
                    "AddAndActivateConnection",
                    &(settings, device_path, ap_path),
                )
                .await
                .map(|_| ())
            };

            this.report(&format!("Could not connect to {}", ap.ssid), result);
        });
    }

    pub fn disconnect(self: &Rc<Self>) {
        let (Some(conn), Some(device)) = (self.conn.borrow().clone(), self.device.borrow().clone())
        else {
            return;
        };

        let this = self.clone();

        crate::util::spawn(async move {
            let r = dbus::call::<_, ()>(&conn, NM, &device, DEVICE, "Disconnect", &()).await;
            this.report("Could not disconnect", r);
        });
    }

    /// Delete the saved profile of a network (and with it its password).
    pub fn forget(self: &Rc<Self>, ap: &AccessPoint) {
        let (Some(conn), Some(profile)) = (self.conn.borrow().clone(), ap.known.clone()) else {
            return;
        };

        let this = self.clone();

        crate::util::spawn(async move {
            let r = dbus::call::<_, ()>(&conn, NM, &profile, CONNECTION, "Delete", &()).await;
            this.report("Could not forget the network", r);
        });
    }
}
