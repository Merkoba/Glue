//! Bluetooth through BlueZ's D-Bus API.
//!
//! Everything here is on demand: the bus is only watched and queried, and
//! the adapter only discovers, while an applet popup is open
//! (`begin_discovery` .. `end_discovery`). With every popup closed there are
//! no signal subscriptions and no refreshes.

use crate::dbus::{self, Props};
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
    /// Signal strength while discovering; unnamed far away devices are noise.
    pub rssi: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BtState {
    /// A Bluetooth adapter exists.
    pub available: bool,
    pub powered: bool,
    pub discovering: bool,
    pub devices: Vec<BtDevice>,
}

pub struct Bluetooth {
    conn: RefCell<Option<Connection>>,
    adapter: RefCell<Option<String>>,
    state: RefCell<BtState>,
    /// Device paths with a connect/pair/disconnect in flight.
    busy: RefCell<Vec<String>>,
    /// Number of open applets. Nothing runs while this is zero.
    discovery_users: Cell<u32>,
    /// Bumped every time the first applet opens, so work started for an
    /// earlier opening can tell that it is stale.
    session: Cell<u64>,
    /// `state` has been read from BlueZ since the applet opened.
    loaded: Cell<bool>,
    /// Signal listeners; they only live while an applet is open.
    watchers: RefCell<Vec<glib::JoinHandle<()>>>,
    pub message: RefCell<Option<String>>,
    pub changed: Signal,
    debounce: RefCell<Option<Rc<Debounce>>>,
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

impl Bluetooth {
    /// Create the service. It stays idle (no bus connection, no listeners)
    /// until an applet opens.
    pub fn new() -> Rc<Bluetooth> {
        let bt = Rc::new(Bluetooth {
            conn: RefCell::new(None),
            adapter: RefCell::new(None),
            state: RefCell::new(BtState::default()),
            busy: RefCell::new(Vec::new()),
            discovery_users: Cell::new(0),
            session: Cell::new(0),
            loaded: Cell::new(false),
            watchers: RefCell::new(Vec::new()),
            message: RefCell::new(None),
            changed: Signal::default(),
            debounce: RefCell::new(None),
        });

        let weak = Rc::downgrade(&bt);

        let debounce = Debounce::new(250, move || {
            if let Some(bt) = weak.upgrade() {
                crate::util::spawn(async move { bt.refresh().await });
            }
        });

        *bt.debounce.borrow_mut() = Some(debounce);
        bt
    }

    /// The system bus connection, made the first time an applet opens.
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

        for (iface, member) in [
            ("org.freedesktop.DBus.Properties", "PropertiesChanged"),
            ("org.freedesktop.DBus.ObjectManager", "InterfacesAdded"),
            ("org.freedesktop.DBus.ObjectManager", "InterfacesRemoved"),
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
                        .is_ok_and(|(n, _, _)| n == BLUEZ)
                    {
                        d.trigger();
                    }
                },
            )));
        }

        // The applet closed (and maybe reopened) while subscribing.
        if !self.in_session(session) {
            for watcher in watchers {
                watcher.abort();
            }

            return;
        }

        self.watchers.borrow_mut().extend(watchers);
        self.clone().refresh().await;

        // Discovery needs the adapter, which the refresh just found.
        if self.in_session(session) {
            self.discovery("StartDiscovery");
        }
    }

    /// Whether `state` is current. False from the moment an applet opens
    /// until BlueZ has answered, and always while none is open.
    pub fn loaded(&self) -> bool {
        self.loaded.get()
    }

    /// True while the applet opening numbered `session` is still open.
    fn in_session(&self, session: u64) -> bool {
        self.discovery_users.get() > 0 && self.session.get() == session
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
        let session = self.session.get();

        // Late triggers (a debounce still pending, an action finishing)
        // must not wake anything up once the applets are closed.
        if !self.in_session(session) {
            return;
        }

        let Some(conn) = self.conn.borrow().clone() else {
            return;
        };

        let mut new = BtState::default();
        let mut adapter = None;

        let objects = dbus::call::<_, Managed>(
            &conn,
            BLUEZ,
            "/",
            "org.freedesktop.DBus.ObjectManager",
            "GetManagedObjects",
            &(),
        )
        .await;

        if let Ok(objects) = objects {
            let mut paths: Vec<&OwnedObjectPath> = objects.keys().collect();
            paths.sort_by(|a, b| a.as_str().cmp(b.as_str()));

            for path in paths {
                let ifaces = &objects[path];

                if let (Some(props), None) = (ifaces.get(ADAPTER), &adapter) {
                    adapter = Some(path.to_string());
                    new.available = true;
                    new.powered = dbus::p_bool(props, "Powered").unwrap_or(false);
                    new.discovering = dbus::p_bool(props, "Discovering").unwrap_or(false);
                }
            }

            for (path, ifaces) in &objects {
                let Some(props) = ifaces.get(DEVICE) else {
                    continue;
                };

                if adapter
                    .as_deref()
                    .is_some_and(|a| !path.as_str().starts_with(a))
                {
                    continue;
                }

                let name = dbus::p_str(props, "Alias").or_else(|| dbus::p_str(props, "Name"));
                let paired = dbus::p_bool(props, "Paired").unwrap_or(false);
                let connected = dbus::p_bool(props, "Connected").unwrap_or(false);
                let has_name = dbus::p_str(props, "Name").is_some();

                // Anonymous beacons that were merely seen are not listed.
                if !paired && !connected && !has_name {
                    continue;
                }

                let rssi = match props.get("RSSI").map(|v| &**v) {
                    Some(Value::I16(v)) => Some(*v as i32),
                    _ => None,
                };

                new.devices.push(BtDevice {
                    path: path.to_string(),
                    name: name.unwrap_or_else(|| "Unknown device".into()),
                    icon: dbus::p_str(props, "Icon").unwrap_or_default(),
                    paired,
                    connected,
                    rssi,
                });
            }

            new.devices.sort_by(|a, b| {
                (b.connected, b.paired, b.rssi.unwrap_or(-200), &a.name).cmp(&(
                    a.connected,
                    a.paired,
                    a.rssi.unwrap_or(-200),
                    &b.name,
                ))
            });
        }

        // Closed while the query above was in flight: drop the result.
        if !self.in_session(session) {
            return;
        }

        *self.adapter.borrow_mut() = adapter;

        // The first answer after opening is always announced, even when it
        // matches the empty state, so the applet can stop showing "loading".
        let first = !self.loaded.replace(true);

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
            let text = match &e {
                zbus::Error::MethodError(_, Some(detail), _) => detail.clone(),
                other => other.to_string(),
            };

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
        self.discovery_users.set(self.discovery_users.get() + 1);

        // Another applet is already open and everything is running.
        if self.discovery_users.get() > 1 {
            return;
        }

        self.session.set(self.session.get() + 1);
        let this = self.clone();
        crate::util::spawn(async move { this.watch().await });
    }

    /// An applet closed. When it was the last one, stop everything.
    pub fn end_discovery(self: &Rc<Self>) {
        let open = self.discovery_users.get().saturating_sub(1);
        self.discovery_users.set(open);

        if open > 0 {
            return;
        }

        // Aborting a listener drops its stream, which also removes the
        // match rule from the bus, so no more signals are delivered.
        for watcher in self.watchers.borrow_mut().drain(..) {
            watcher.abort();
        }

        self.discovery("StopDiscovery");

        // Nobody keeps this current from here on, so do not keep it around.
        self.loaded.set(false);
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
