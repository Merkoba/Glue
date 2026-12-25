//! Bluetooth through BlueZ's D-Bus API.
//!
//! There are two parts with lifetimes of their own, which share nothing but
//! the bus connection:
//!
//! - The status (`watch_status`, `status`, `status_changed`) is what the
//!   panel icon shows: whether Bluetooth is on and what is connected. It is
//!   followed for as long as the panel runs, through signals that only
//!   arrive when the adapter is switched or a device connects or
//!   disconnects. Nothing is polled.
//! - The device list (`state`, `changed`) is on demand: the devices are only
//!   watched and queried, and the adapter only discovers, while an applet
//!   popup is open (`begin_discovery` .. `end_discovery`). With every popup
//!   closed that part has no signal subscriptions and no refreshes.

use crate::dbus::{self, Demand, Props};
use crate::util::{Debounce, Signal};
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, Value};
use zbus::Connection;

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const AGENT_PATH: &str = "/org/glue/bluetooth_agent";

#[derive(Debug, Clone, PartialEq)]
pub struct BtDevice {
    pub path: String,
    pub name: String,
    pub icon: String,
    pub paired: bool,
    pub connected: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BtState {
    /// A Bluetooth adapter exists.
    pub available: bool,
    pub powered: bool,
    pub discovering: bool,
    pub devices: Vec<BtDevice>,
}

/// What the panel icon shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BtStatus {
    /// A Bluetooth adapter exists.
    pub available: bool,
    pub powered: bool,
    /// Names of the connected devices, sorted.
    pub connected: Vec<String>,
}

pub struct Bluetooth {
    conn: RefCell<Option<Connection>>,
    adapter: RefCell<Option<String>>,
    state: RefCell<BtState>,
    /// Device paths with a connect/pair/disconnect in flight.
    busy: RefCell<Vec<String>>,
    /// Which applets are open, and the listeners that only live while one is.
    demand: Demand,
    pub message: RefCell<Option<String>>,
    pub changed: Signal,
    debounce: RefCell<Option<Rc<Debounce>>>,
    /// What the panel icons show; current once `watch_status` has run.
    status: RefCell<BtStatus>,
    pub status_changed: Signal,
    status_debounce: RefCell<Option<Rc<Debounce>>>,
    status_watched: Cell<bool>,
    /// Number of the latest status refresh, so one that was overtaken while
    /// it waited for its answer can tell.
    status_serial: Cell<u64>,
}

/// Pairing agent. glue has no dialogs for PIN entry, so it only supports
/// devices that pair without one or with a simple confirmation, which
/// covers headphones, speakers, mice and most keyboards.
struct Agent;

#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {}

    fn request_pin_code(&self, _device: ObjectPath<'_>) -> String {
        "0000".into()
    }

    fn display_pin_code(&self, _device: ObjectPath<'_>, _pincode: &str) {}

    fn request_passkey(&self, _device: ObjectPath<'_>) -> u32 {
        0
    }

    fn display_passkey(&self, _device: ObjectPath<'_>, _passkey: u32, _entered: u16) {}

    fn request_confirmation(&self, _device: ObjectPath<'_>, _passkey: u32) {}

    fn request_authorization(&self, _device: ObjectPath<'_>) {}

    fn authorize_service(&self, _device: ObjectPath<'_>, _uuid: &str) {}

    fn cancel(&self) {}
}

type Managed = HashMap<OwnedObjectPath, HashMap<String, Props>>;

/// Everything BlueZ knows: adapters and devices with their properties.
async fn managed_objects(conn: &Connection) -> zbus::Result<Managed> {
    dbus::call(
        conn,
        BLUEZ,
        "/",
        dbus::OBJECT_MANAGER,
        "GetManagedObjects",
        &(),
    )
    .await
}

/// The adapter that is used: the first one by path.
fn adapter_of(objects: &Managed) -> Option<(&str, &Props)> {
    objects
        .iter()
        .filter_map(|(path, ifaces)| Some((path.as_str(), ifaces.get(ADAPTER)?)))
        .min_by_key(|(path, _)| *path)
}

/// Whether the object at `path` (a device) is one of the adapter at
/// `adapter`. Not a plain prefix: `hci1` is not the adapter of what is
/// under `hci10`.
fn on_adapter(path: &str, adapter: &str) -> bool {
    path.strip_prefix(adapter)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// What a device is called.
fn device_name(props: &Props) -> Option<String> {
    dbus::p_str(props, "Alias").or_else(|| dbus::p_str(props, "Name"))
}

impl Bluetooth {
    /// Create the service. It stays idle (no bus connection, no listeners)
    /// until the status is watched or an applet opens.
    pub fn new() -> Rc<Bluetooth> {
        let bt = Rc::new(Bluetooth {
            conn: RefCell::new(None),
            adapter: RefCell::new(None),
            state: RefCell::new(BtState::default()),
            busy: RefCell::new(Vec::new()),
            demand: Demand::default(),
            message: RefCell::new(None),
            changed: Signal::default(),
            debounce: RefCell::new(None),
            status: RefCell::new(BtStatus::default()),
            status_changed: Signal::default(),
            status_debounce: RefCell::new(None),
            status_watched: Cell::new(false),
            status_serial: Cell::new(0),
        });

        let weak = Rc::downgrade(&bt);

        let debounce = Debounce::new(250, move || {
            if let Some(bt) = weak.upgrade() {
                crate::util::spawn(async move { bt.refresh().await });
            }
        });

        *bt.debounce.borrow_mut() = Some(debounce);
        let weak = Rc::downgrade(&bt);

        let status_debounce = Debounce::new(300, move || {
            if let Some(bt) = weak.upgrade() {
                crate::util::spawn(async move { bt.refresh_status().await });
            }
        });

        *bt.status_debounce.borrow_mut() = Some(status_debounce);
        bt
    }

    /// What the panel icon shows. Empty until `watch_status` has had its
    /// first answer.
    pub fn status(&self) -> BtStatus {
        self.status.borrow().clone()
    }

    /// Follow whether Bluetooth is on and what is connected from now on, for
    /// the panel icons. Called by every icon; only the first call does
    /// something.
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

            // BlueZ has no property that sums up its devices, so their
            // changes are listened to, and looked at before anything is
            // asked: a device reports more than connecting (signal strength
            // while an applet has the adapter discovering, for one), and
            // only what the icon shows may cost a refresh. The listeners
            // live as long as the panel, so their handles are not kept
            // (dropping one does not stop its task).
            for (iface, prop) in [(DEVICE, "Connected"), (ADAPTER, "Powered")] {
                let d = debounce.clone();
                let watch =
                    dbus::on_property_change(&conn, BLUEZ, iface, prop, move || d.trigger());

                if let Err(e) = watch.await {
                    log::warn!("bluetooth: cannot watch {iface}: {e}");
                }
            }

            // An adapter plugged in, or a device that shows up connected.
            // Devices merely found while discovering are of no interest.
            if let Ok(stream) = dbus::signals(
                &conn,
                Some(BLUEZ),
                dbus::OBJECT_MANAGER,
                Some("InterfacesAdded"),
                None,
            )
            .await
            {
                let d = debounce.clone();

                glib::spawn_future_local(dbus::for_each(stream, move |msg| {
                    let Ok((_, ifaces)) = msg
                        .body()
                        .deserialize::<(OwnedObjectPath, HashMap<String, Props>)>()
                    else {
                        return;
                    };

                    let connected = ifaces
                        .get(DEVICE)
                        .is_some_and(|p| dbus::p_bool(p, "Connected") == Some(true));

                    if connected || ifaces.contains_key(ADAPTER) {
                        d.trigger();
                    }
                }));
            }

            // An adapter unplugged. A device that goes away says that it
            // disconnected first, except when there is something wrong, so
            // those only count while one is shown as connected.
            if let Ok(stream) = dbus::signals(
                &conn,
                Some(BLUEZ),
                dbus::OBJECT_MANAGER,
                Some("InterfacesRemoved"),
                None,
            )
            .await
            {
                let d = debounce.clone();
                let weak = Rc::downgrade(&this);

                glib::spawn_future_local(dbus::for_each(stream, move |msg| {
                    let Ok((_, ifaces)) =
                        msg.body().deserialize::<(OwnedObjectPath, Vec<String>)>()
                    else {
                        return;
                    };

                    let has = |iface: &str| ifaces.iter().any(|i| i == iface);

                    let shown = weak
                        .upgrade()
                        .is_some_and(|bt| !bt.status.borrow().connected.is_empty());

                    if has(ADAPTER) || (shown && has(DEVICE)) {
                        d.trigger();
                    }
                }));
            }

            // BlueZ starting or stopping.
            let _ = dbus::on_owner_change(&conn, BLUEZ, move || debounce.trigger()).await;

            this.refresh_status().await;
        });
    }

    /// Read what the panel icon shows again and announce it if it changed.
    async fn refresh_status(self: Rc<Self>) {
        let Some(conn) = self.conn.borrow().clone() else {
            return;
        };

        let serial = self.status_serial.get() + 1;
        self.status_serial.set(serial);
        let mut new = BtStatus::default();

        if let Ok(objects) = managed_objects(&conn).await {
            if let Some((adapter, props)) = adapter_of(&objects) {
                new.available = true;
                new.powered = dbus::p_bool(props, "Powered").unwrap_or(false);

                for (path, ifaces) in &objects {
                    let Some(props) = ifaces.get(DEVICE) else {
                        continue;
                    };

                    let connected = dbus::p_bool(props, "Connected").unwrap_or(false);

                    if connected && on_adapter(path.as_str(), adapter) {
                        let name = device_name(props);
                        new.connected
                            .push(name.unwrap_or_else(|| "Unknown device".into()));
                    }
                }

                new.connected.sort();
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

    /// The system bus connection, made the first time it is needed.
    async fn connection(&self) -> Option<Connection> {
        let cached = self.conn.borrow().clone();

        if cached.is_some() {
            return cached;
        }

        let conn = match Connection::system().await {
            Ok(c) => c,
            Err(e) => {
                log::warn!("bluetooth: no system bus: {e}");
                return None;
            }
        };

        // Serve a pairing agent; registering it is retried on demand.
        if let Err(e) = conn.object_server().at(AGENT_PATH, Agent).await {
            log::warn!("bluetooth: cannot export pairing agent: {e}");
        }

        *self.conn.borrow_mut() = Some(conn.clone());
        Some(conn)
    }

    /// Runs when the first applet opens: listen for changes, load the state
    /// and start discovery, until `end_discovery` tears it down again.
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

        for (iface, member) in [
            (dbus::PROPERTIES, "PropertiesChanged"),
            (dbus::OBJECT_MANAGER, "InterfacesAdded"),
            (dbus::OBJECT_MANAGER, "InterfacesRemoved"),
        ] {
            if let Ok(stream) = dbus::signals(&conn, Some(BLUEZ), iface, Some(member), None).await {
                let d = debounce.clone();
                watchers.push(glib::spawn_future_local(dbus::for_each(
                    stream,
                    move |_| d.trigger(),
                )));
            }
        }

        // BlueZ starting or stopping.
        watchers.extend(dbus::on_owner_change(&conn, BLUEZ, move || debounce.trigger()).await);

        // The applet closed (and maybe reopened) while subscribing.
        if !self.demand.keep(session, watchers) {
            return;
        }

        self.clone().refresh().await;

        // Discovery needs the adapter, which the refresh just found.
        if self.demand.in_session(session) {
            self.discovery("StartDiscovery");
        }
    }

    /// Whether `state` is current. False from the moment an applet opens
    /// until BlueZ has answered, and always while none is open.
    pub fn loaded(&self) -> bool {
        self.demand.loaded()
    }

    pub fn state(&self) -> BtState {
        self.state.borrow().clone()
    }

    pub fn is_busy(&self, path: &str) -> bool {
        self.busy.borrow().iter().any(|p| p == path)
    }

    fn trigger(&self) {
        if let Some(d) = self.debounce.borrow().as_ref() {
            d.trigger();
        }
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

        let mut new = BtState::default();
        let mut adapter = None;

        if let Ok(objects) = managed_objects(&conn).await {
            if let Some((path, props)) = adapter_of(&objects) {
                adapter = Some(path.to_string());
                new.available = true;
                new.powered = dbus::p_bool(props, "Powered").unwrap_or(false);
                new.discovering = dbus::p_bool(props, "Discovering").unwrap_or(false);
            }

            for (path, ifaces) in &objects {
                let Some(props) = ifaces.get(DEVICE) else {
                    continue;
                };

                // Without an adapter nothing is listed: a device cannot be
                // used through an adapter that is gone.
                if !adapter
                    .as_deref()
                    .is_some_and(|a| on_adapter(path.as_str(), a))
                {
                    continue;
                }

                let name = device_name(props);
                let paired = dbus::p_bool(props, "Paired").unwrap_or(false);
                let connected = dbus::p_bool(props, "Connected").unwrap_or(false);
                let has_name = dbus::p_str(props, "Name").is_some();

                // Anonymous beacons that were merely seen are not listed.
                if !paired && !connected && !has_name {
                    continue;
                }

                new.devices.push(BtDevice {
                    path: path.to_string(),
                    name: name.unwrap_or_else(|| "Unknown device".into()),
                    icon: dbus::p_str(props, "Icon").unwrap_or_default(),
                    paired,
                    connected,
                });
            }

            // Signal strength is left out on purpose: it changes all the
            // time while discovering, and rows that keep trading places
            // cannot be clicked.
            new.devices.sort_by(|a, b| {
                (b.connected, b.paired, &a.name, &a.path).cmp(&(
                    a.connected,
                    a.paired,
                    &b.name,
                    &b.path,
                ))
            });
        }

        // Closed while the query above was in flight: drop the result.
        if !self.demand.in_session(session) {
            return;
        }

        *self.adapter.borrow_mut() = adapter;

        // The first answer after opening is always announced, even when it
        // matches the empty state, so the applet can stop showing "loading".
        let first = self.demand.set_loaded();

        // Discovery is started when the applet opens, which does nothing
        // with the adapter off: catch up when it is switched on meanwhile.
        let switched_on = !first && new.powered && !self.state.borrow().powered;

        if first || *self.state.borrow() != new {
            *self.state.borrow_mut() = new;
            self.changed.emit();
        }

        if switched_on {
            self.discovery("StartDiscovery");
        }
    }

    fn report(self: &Rc<Self>, what: &str, result: zbus::Result<()>) {
        if let Err(e) = result {
            let text = dbus::error_text(&e);
            log::warn!("bluetooth: {what}: {text}");
            *self.message.borrow_mut() = Some(format!("{what}: {text}"));
        }

        self.changed.emit();
        self.trigger();
    }

    pub fn set_powered(self: &Rc<Self>, on: bool) {
        let (Some(conn), Some(adapter)) =
            (self.conn.borrow().clone(), self.adapter.borrow().clone())
        else {
            return;
        };

        let this = self.clone();

        crate::util::spawn(async move {
            let r = dbus::set(&conn, BLUEZ, &adapter, ADAPTER, "Powered", Value::Bool(on)).await;
            this.report("Could not switch Bluetooth", r);
        });
    }

    /// An applet opened: load the devices and look for nearby ones while it
    /// stays open.
    pub fn begin_discovery(self: &Rc<Self>) {
        *self.message.borrow_mut() = None;

        // Another applet is already open and everything is running.
        if !self.demand.open() {
            return;
        }

        let this = self.clone();
        crate::util::spawn(async move { this.watch().await });
    }

    /// An applet closed. When it was the last one, stop everything.
    pub fn end_discovery(self: &Rc<Self>) {
        if !self.demand.close() {
            return;
        }

        self.discovery("StopDiscovery");

        // Nobody keeps this current from here on, so do not keep it around.
        *self.state.borrow_mut() = BtState::default();
    }

    fn discovery(self: &Rc<Self>, method: &'static str) {
        let (Some(conn), Some(adapter)) =
            (self.conn.borrow().clone(), self.adapter.borrow().clone())
        else {
            return;
        };

        if !self.state.borrow().powered {
            return;
        }

        crate::util::spawn(async move {
            // Errors here ("already in progress", "not ready") are harmless.
            let _ = dbus::call::<_, ()>(&conn, BLUEZ, &adapter, ADAPTER, method, &()).await;
        });
    }

    /// Connect a device (pairing it first if needed), or disconnect it.
    pub fn toggle(self: &Rc<Self>, device: &BtDevice) {
        let Some(conn) = self.conn.borrow().clone() else {
            return;
        };

        if self.is_busy(&device.path) {
            return;
        }

        *self.message.borrow_mut() = None;
        self.busy.borrow_mut().push(device.path.clone());
        self.changed.emit();
        let this = self.clone();
        let device = device.clone();

        crate::util::spawn(async move {
            let path = device.path.as_str();

            let result = async {
                if device.connected {
                    return dbus::call::<_, ()>(&conn, BLUEZ, path, DEVICE, "Disconnect", &())
                        .await;
                }

                if !device.paired {
                    if let Ok(agent) = ObjectPath::try_from(AGENT_PATH) {
                        // "AlreadyExists" on later calls is fine.
                        let _ = dbus::call::<_, ()>(
                            &conn,
                            BLUEZ,
                            "/org/bluez",
                            "org.bluez.AgentManager1",
                            "RegisterAgent",
                            &(agent, "DisplayYesNo"),
                        )
                        .await;
                    }

                    dbus::call::<_, ()>(&conn, BLUEZ, path, DEVICE, "Pair", &()).await?;

                    // Trusted devices may reconnect on their own later.
                    let _ =
                        dbus::set(&conn, BLUEZ, path, DEVICE, "Trusted", Value::Bool(true)).await;
                }

                dbus::call::<_, ()>(&conn, BLUEZ, path, DEVICE, "Connect", &()).await
            }
            .await;

            this.busy.borrow_mut().retain(|p| p != path);

            let what = if device.connected {
                "Could not disconnect"
            } else {
                "Could not connect to"
            };

            this.report(&format!("{what} {}", device.name), result);
        });
    }

    /// Unpair a device and remove it from the list.
    pub fn forget(self: &Rc<Self>, device: &BtDevice) {
        let (Some(conn), Some(adapter)) =
            (self.conn.borrow().clone(), self.adapter.borrow().clone())
        else {
            return;
        };

        let this = self.clone();
        let device = device.clone();

        crate::util::spawn(async move {
            let r = match ObjectPath::try_from(device.path.as_str()) {
                Ok(path) => {
                    dbus::call::<_, ()>(&conn, BLUEZ, &adapter, ADAPTER, "RemoveDevice", &(path,))
                        .await
                }
                Err(e) => Err(e.into()),
            };

            this.report(&format!("Could not forget {}", device.name), r);
        });
    }
}
