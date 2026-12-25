//! Thin helpers over zbus so the service modules stay readable.

use futures_util::StreamExt;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use zbus::zvariant::{DynamicType, OwnedObjectPath, OwnedValue, Type, Value};
use zbus::Connection;

pub type Props = HashMap<String, OwnedValue>;

/// The bus daemon: its name, its interface and the path of its object.
pub const DBUS: &str = "org.freedesktop.DBus";
pub const DBUS_PATH: &str = "/org/freedesktop/DBus";

pub const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
pub const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";

pub async fn call<B, R>(
    conn: &Connection,
    dest: &str,
    path: &str,
    iface: &str,
    method: &str,
    body: &B,
) -> zbus::Result<R>
where
    B: serde::Serialize + DynamicType,
    R: for<'d> serde::Deserialize<'d> + Type,
{
    let reply = conn
        .call_method(Some(dest), path, Some(iface), method, body)
        .await?;

    reply.body().deserialize()
}

/// Call a method of the bus daemon itself.
pub async fn daemon_call<B, R>(conn: &Connection, method: &str, body: &B) -> zbus::Result<R>
where
    B: serde::Serialize + DynamicType,
    R: for<'d> serde::Deserialize<'d> + Type,
{
    call(conn, DBUS, DBUS_PATH, DBUS, method, body).await
}

pub async fn get_all(
    conn: &Connection,
    dest: &str,
    path: &str,
    iface: &str,
) -> zbus::Result<Props> {
    call(conn, dest, path, PROPERTIES, "GetAll", &(iface,)).await
}

pub async fn get(
    conn: &Connection,
    dest: &str,
    path: &str,
    iface: &str,
    prop: &str,
) -> zbus::Result<OwnedValue> {
    call(conn, dest, path, PROPERTIES, "Get", &(iface, prop)).await
}

pub async fn set(
    conn: &Connection,
    dest: &str,
    path: &str,
    iface: &str,
    prop: &str,
    value: Value<'_>,
) -> zbus::Result<()> {
    call(conn, dest, path, PROPERTIES, "Set", &(iface, prop, value)).await
}

/// Subscribe to signals. Every filter is optional except the interface.
pub async fn signals(
    conn: &Connection,
    sender: Option<&str>,
    iface: &str,
    member: Option<&str>,
    path: Option<&str>,
) -> zbus::Result<zbus::MessageStream> {
    let mut rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(iface.to_string())?;

    if let Some(s) = sender {
        rule = rule.sender(s.to_string())?;
    }

    if let Some(m) = member {
        rule = rule.member(m.to_string())?;
    }

    if let Some(p) = path {
        rule = rule.path(p.to_string())?;
    }

    zbus::MessageStream::for_match_rule(rule.build(), conn, Some(64)).await
}

/// Subscribe to the `PropertiesChanged` signals of one interface of `sender`,
/// on one object when `path` is given. The interface is matched by the bus
/// daemon (it is the signal's first argument), so changes of the sender's
/// other interfaces are never delivered and cost no wakeup.
pub async fn property_changes(
    conn: &Connection,
    sender: &str,
    iface: &str,
    path: Option<&str>,
) -> zbus::Result<zbus::MessageStream> {
    let mut rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(sender.to_string())?
        .interface(PROPERTIES)?
        .member("PropertiesChanged")?
        .arg(0, iface.to_string())?;

    if let Some(p) = path {
        rule = rule.path(p.to_string())?;
    }

    zbus::MessageStream::for_match_rule(rule.build(), conn, Some(64)).await
}

/// The properties a `PropertiesChanged` signal reports with their new value.
pub fn changed_props(msg: &zbus::Message) -> Option<Props> {
    let (_, changed, _): (String, Props, Vec<String>) = msg.body().deserialize().ok()?;
    Some(changed)
}

/// The bus daemon's `NameOwnerChanged` signals: (name, old owner, new owner),
/// with an empty owner standing for "none".
pub async fn owner_changes(conn: &Connection) -> zbus::Result<zbus::MessageStream> {
    signals(conn, Some(DBUS), DBUS, Some("NameOwnerChanged"), None).await
}

/// The arguments of a `NameOwnerChanged` signal.
pub fn owner_change(msg: &zbus::Message) -> Option<(String, String, String)> {
    msg.body().deserialize().ok()
}

/// The `NameOwnerChanged` signals of one name. The name is matched by the bus
/// daemon (it is the signal's first argument): every program that connects
/// to a bus or leaves it changes the owner of a name, and none of that is
/// delivered here.
async fn owner_changes_of(conn: &Connection, name: &str) -> zbus::Result<zbus::MessageStream> {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(DBUS)?
        .interface(DBUS)?
        .member("NameOwnerChanged")?
        .arg(0, name.to_string())?
        .build();

    zbus::MessageStream::for_match_rule(rule, conn, Some(64)).await
}

/// Run `f` whenever the service called `name` starts or stops, until the
/// returned task is aborted.
pub async fn on_owner_change(
    conn: &Connection,
    name: &'static str,
    f: impl Fn() + 'static,
) -> Option<glib::JoinHandle<()>> {
    let stream = owner_changes_of(conn, name).await.ok()?;
    Some(glib::spawn_future_local(for_each(stream, move |_| f())))
}

/// Run `f` whenever the property `prop` of the interface `iface` changes on
/// any object of `sender`, until the returned task is aborted. Changes of
/// the interface's other properties are looked at and dropped.
pub async fn on_property_change(
    conn: &Connection,
    sender: &str,
    iface: &str,
    prop: &'static str,
    f: impl Fn() + 'static,
) -> zbus::Result<glib::JoinHandle<()>> {
    let stream = property_changes(conn, sender, iface, None).await?;

    Ok(glib::spawn_future_local(for_each(stream, move |msg| {
        if changed_props(&msg).is_some_and(|p| p.contains_key(prop)) {
            f();
        }
    })))
}

/// What to tell the user about a failed call: the service's own explanation
/// when it gave one.
pub fn error_text(error: &zbus::Error) -> String {
    match error {
        zbus::Error::MethodError(_, Some(detail), _) => detail.clone(),
        other => other.to_string(),
    }
}

/// Bookkeeping of a service that only works on demand: it watches and
/// queries the bus while at least one of its applet popups is open, and does
/// nothing at all otherwise.
#[derive(Default)]
pub struct Demand {
    /// Number of open applets. Nothing runs while this is zero.
    users: Cell<u32>,
    /// Bumped every time the first applet opens, so work started for an
    /// earlier opening can tell that it is stale.
    session: Cell<u64>,
    /// The service's state has been read since the applet opened.
    loaded: Cell<bool>,
    /// Signal listeners and timers; they only live while an applet is open.
    watchers: RefCell<Vec<glib::JoinHandle<()>>>,
}

impl Demand {
    /// An applet opened. True when it is the first one, which starts a new
    /// session; with others open already everything is running.
    pub fn open(&self) -> bool {
        self.users.set(self.users.get() + 1);

        if self.users.get() > 1 {
            return false;
        }

        self.session.set(self.session.get() + 1);
        true
    }

    /// An applet closed. True when it was the last one; the watchers are
    /// stopped then and the state counts as unknown again.
    pub fn close(&self) -> bool {
        let open = self.users.get().saturating_sub(1);
        self.users.set(open);

        if open > 0 {
            return false;
        }

        // Aborting a listener drops its stream, which also removes the
        // match rule from the bus, so no more signals are delivered.
        for watcher in self.watchers.borrow_mut().drain(..) {
            watcher.abort();
        }

        self.loaded.set(false);
        true
    }

    /// The number of the current session.
    pub fn session(&self) -> u64 {
        self.session.get()
    }

    /// True while the applet opening numbered `session` is still open.
    pub fn in_session(&self, session: u64) -> bool {
        self.users.get() > 0 && self.session.get() == session
    }

    /// Whether the state is current. False from the moment an applet opens
    /// until the service has answered, and always while none is open.
    pub fn loaded(&self) -> bool {
        self.loaded.get()
    }

    /// The state has been read. True the first time in a session.
    pub fn set_loaded(&self) -> bool {
        !self.loaded.replace(true)
    }

    /// Hand over the watchers started for `session`, to be stopped when it
    /// ends. False, with the watchers stopped right away, if it ended while
    /// they were being set up.
    pub fn keep(&self, session: u64, watchers: Vec<glib::JoinHandle<()>>) -> bool {
        if self.in_session(session) {
            self.watchers.borrow_mut().extend(watchers);
            return true;
        }

        for watcher in watchers {
            watcher.abort();
        }

        false
    }
}

/// Run `f` for every message of a stream until the stream ends.
pub async fn for_each(mut stream: zbus::MessageStream, mut f: impl FnMut(zbus::Message)) {
    while let Some(msg) = stream.next().await {
        if let Ok(msg) = msg {
            f(msg);
        }
    }
}

pub fn p_str(props: &Props, key: &str) -> Option<String> {
    match &**props.get(key)? {
        Value::Str(s) => Some(s.to_string()),
        Value::ObjectPath(p) => Some(p.to_string()),
        _ => None,
    }
}

pub fn p_bool(props: &Props, key: &str) -> Option<bool> {
    match &**props.get(key)? {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

pub fn p_f64(props: &Props, key: &str) -> Option<f64> {
    match &**props.get(key)? {
        Value::F64(v) => Some(*v),
        _ => None,
    }
}

pub fn p_u32(props: &Props, key: &str) -> Option<u32> {
    v_u32(props.get(key)?)
}

pub fn v_u32(value: &Value<'_>) -> Option<u32> {
    match value {
        Value::U32(v) => Some(*v),
        Value::U8(v) => Some(*v as u32),
        Value::U16(v) => Some(*v as u32),
        Value::I32(v) => u32::try_from(*v).ok(),
        Value::I16(v) => u32::try_from(*v).ok(),
        Value::Value(inner) => v_u32(inner),
        _ => None,
    }
}

pub fn v_bytes(value: &Value<'_>) -> Option<Vec<u8>> {
    match value {
        Value::Array(a) => a
            .iter()
            .map(|v| match v {
                Value::U8(b) => Some(*b),
                _ => None,
            })
            .collect(),
        Value::Value(inner) => v_bytes(inner),
        _ => None,
    }
}

pub fn p_bytes(props: &Props, key: &str) -> Option<Vec<u8>> {
    v_bytes(props.get(key)?)
}

pub fn p_paths(props: &Props, key: &str) -> Vec<String> {
    match props.get(key).map(|v| &**v) {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| match v {
                Value::ObjectPath(p) => Some(p.to_string()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

pub fn paths_to_strings(paths: Vec<OwnedObjectPath>) -> Vec<String> {
    paths.into_iter().map(|p| p.to_string()).collect()
}

/// Look through any number of variant wrappers.
pub fn unwrap_variant<'a, 'v>(mut value: &'a Value<'v>) -> &'a Value<'v> {
    while let Value::Value(inner) = value {
        value = inner;
    }

    value
}
