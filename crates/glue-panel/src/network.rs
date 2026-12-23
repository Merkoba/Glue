//! Wi-Fi through NetworkManager's D-Bus API.
//!
//! Everything here is on demand: the bus is only watched, queried and asked
//! to scan while an applet popup is open (`begin_scan` .. `end_scan`). With
//! every popup closed there are no signal subscriptions, timers or refreshes.

use crate::dbus::{self, Props};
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
const AP: &str = "org.freedesktop.NetworkManager.AccessPoint";
const SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
const SETTINGS_PATH: &str = "/org/freedesktop/NetworkManager/Settings";
const CONNECTION: &str = "org.freedesktop.NetworkManager.Settings.Connection";

const KEY_MGMT_PSK: u32 = 0x100;
const KEY_MGMT_8021X: u32 = 0x200;
const KEY_MGMT_SAE: u32 = 0x400;

/// How often to ask for a fresh scan while an applet is open.
const RESCAN_SECS: u32 = 8;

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
    /// Number of open applets. Nothing runs while this is zero.
    scanning: Cell<u32>,
    /// Bumped every time the first applet opens, so work started for an
    /// earlier opening can tell that it is stale.
    session: Cell<u64>,
    /// `state` has been read from NetworkManager since the applet opened.
    loaded: Cell<bool>,
    /// Signal listeners and the rescan timer; they only live while open.
    watchers: RefCell<Vec<glib::JoinHandle<()>>>,
    pub message: RefCell<Option<String>>,
    pub changed: Signal,
    debounce: RefCell<Option<Rc<Debounce>>>,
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

impl Network {
    /// Create the service. It stays idle (no bus connection, no listeners)
    /// until an applet opens.
    pub fn new() -> Rc<Network> {
        let net = Rc::new(Network {
            conn: RefCell::new(None),
            device: RefCell::new(None),
            state: RefCell::new(NetState::default()),
            scanning: Cell::new(0),
            session: Cell::new(0),
            loaded: Cell::new(false),
            watchers: RefCell::new(Vec::new()),
            message: RefCell::new(None),
            changed: Signal::default(),
            debounce: RefCell::new(None),
        });

        let weak = Rc::downgrade(&net);

        let debounce = Debounce::new(400, move || {
            if let Some(net) = weak.upgrade() {
                crate::util::spawn(async move { net.refresh().await });
            }
        });

        *net.debounce.borrow_mut() = Some(debounce);
        net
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
        self.loaded.get()
    }

    /// True while the applet opening numbered `session` is still open.
    fn in_session(&self, session: u64) -> bool {
        self.scanning.get() > 0 && self.session.get() == session
    }

    /// An applet opened: list access points and keep the list fresh.
    pub fn begin_scan(self: &Rc<Self>) {
        self.scanning.set(self.scanning.get() + 1);
        *self.message.borrow_mut() = None;

        // Another applet is already open and everything is running.
        if self.scanning.get() > 1 {
            self.request_scan();
            return;
        }

        self.session.set(self.session.get() + 1);
        let this = self.clone();
        crate::util::spawn(async move { this.watch().await });
    }

    /// An applet closed. When it was the last one, stop everything.
    pub fn end_scan(&self) {
        let open = self.scanning.get().saturating_sub(1);
        self.scanning.set(open);

        if open > 0 {
            return;
        }

        // Aborting a listener drops its stream, which also removes the
        // match rule from the bus, so no more signals are delivered.
        for watcher in self.watchers.borrow_mut().drain(..) {
            watcher.abort();
        }

        // Nobody keeps this current from here on, so do not keep it around.
        self.loaded.set(false);
        *self.state.borrow_mut() = NetState::default();
    }

    /// The system bus connection, made the first time an applet opens.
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
        let session = self.session.get();

        let Some(conn) = self.connection().await else {
            // Show the applet as "not available" instead of loading forever.
            if self.in_session(session) {
                self.loaded.set(true);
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
            ("org.freedesktop.DBus.Properties", Some("PropertiesChanged")),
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
        if let Ok(stream) = dbus::signals(
            &conn,
            Some("org.freedesktop.DBus"),
            "org.freedesktop.DBus",
            Some("NameOwnerChanged"),
            None,
        )
        .await
        {
            let d = debounce.clone();

            watchers.push(glib::spawn_future_local(dbus::for_each(
                stream,
                move |msg| {
                    if msg
                        .body()
                        .deserialize::<(String, String, String)>()
                        .is_ok_and(|(n, _, _)| n == NM)
                    {
                        d.trigger();
                    }
                },
            )));
        }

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
        if !self.in_session(session) {
            for watcher in watchers {
                watcher.abort();
            }

            return;
        }

        self.watchers.borrow_mut().extend(watchers);
        self.clone().refresh().await;

        // The scan needs the Wi-Fi device, which the refresh just found.
        if self.in_session(session) {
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
        let session = self.session.get();

        // Late triggers (a debounce still pending, an action finishing)
        // must not wake anything up once the applets are closed.
        if !self.in_session(session) {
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
                        new.ssid = dbus::p_bytes(&ap, "Ssid")
                            .map(|b| String::from_utf8_lossy(&b).into_owned());

                        new.strength = dbus::p_u32(&ap, "Strength").unwrap_or(0);
                    }
                }

                let known = self.known_networks(&conn).await;
                let mut by_ssid: HashMap<String, AccessPoint> = HashMap::new();

                for path in dbus::p_paths(&wireless, "AccessPoints") {
                    let Ok(ap) = dbus::get_all(&conn, NM, &path, AP).await else {
                        continue;
                    };

                    let Some(ssid) = dbus::p_bytes(&ap, "Ssid")
                        .map(|b| String::from_utf8_lossy(&b).into_owned())
                    else {
                        continue;
                    };

                    if ssid.is_empty() {
                        continue;
                    }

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
        if !self.in_session(session) {
            return;
        }

        *self.device.borrow_mut() = wifi_device;

        // The first answer after opening is always announced, even when it
        // matches the empty state, so the applet can stop showing "loading".
        let first = !self.loaded.replace(true);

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

            if let Some(ssid) = dbus::p_bytes(wifi, "ssid") {
                known.insert(String::from_utf8_lossy(&ssid).into_owned(), path);
            }
        }

        known
    }

    fn report(self: &Rc<Self>, what: &str, result: zbus::Result<()>) {
        if let Err(e) = result {
            let text = match &e {
                zbus::Error::MethodError(_, Some(detail), _) => detail.clone(),
                other => other.to_string(),
            };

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
