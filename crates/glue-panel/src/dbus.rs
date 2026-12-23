//! Thin helpers over zbus so the service modules stay readable.

use futures_util::StreamExt;
use std::collections::HashMap;
use zbus::zvariant::{DynamicType, OwnedObjectPath, OwnedValue, Type, Value};
use zbus::Connection;

pub type Props = HashMap<String, OwnedValue>;

const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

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
