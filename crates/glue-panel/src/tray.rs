//! System tray: a StatusNotifierItem host. If no StatusNotifierWatcher is
//! running in the session (the normal case under glue), the panel provides
//! that service itself.

use crate::dbus::{self, Props};
use crate::util::Signal;
use crate::Hub;
use futures_util::future::{self, Either};
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{DynamicType, OwnedValue, Value};
use zbus::Connection;

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";

/// Items the watcher keeps a registration of. Anything on the session bus
/// can register, as often and under as many names as it likes.
const MAX_REGISTERED: usize = 256;

/// How long an application has to answer when asked for its menu.
const MENU_TIMEOUT: Duration = Duration::from_secs(3);

/// The answer to a call, unless it takes longer than `limit`: an
/// application that hangs answers never, or all at once much later.
async fn within<T>(limit: Duration, call: impl Future<Output = zbus::Result<T>>) -> Option<T> {
    let call = std::pin::pin!(call);

    match future::select(call, glib::timeout_future(limit)).await {
        Either::Left((answer, _)) => answer.ok(),
        Either::Right(_) => None,
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrayItem {
    /// "<bus name><object path>", unique per item.
    pub key: String,
    pub bus: String,
    pub path: String,
    pub title: String,
    pub status: String,
    pub icon_name: String,
    pub icon_theme_path: String,
    /// Width, height and ARGB32 pixels in network byte order. Shared: an
    /// item is copied for every panel and every comparison.
    pub pixmap: Option<(i32, i32, Rc<[u8]>)>,
    pub menu: Option<String>,
    pub item_is_menu: bool,
}

struct Watcher {
    registered: Arc<Mutex<Vec<String>>>,
    tx: async_channel::Sender<String>,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    async fn register_status_notifier_item(
        &self,
        service: &str,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) {
        let sender = header.sender().map(|s| s.to_string()).unwrap_or_default();

        // Items register either with an object path (the bus name is then
        // the caller) or with a bus name (the path is the standard one).
        let key = if service.starts_with('/') {
            format!("{sender}{service}")
        } else {
            format!("{service}/StatusNotifierItem")
        };

        let new = {
            let mut registered = self.registered.lock().unwrap();

            if registered.contains(&key) {
                false
            } else if registered.len() >= MAX_REGISTERED {
                log::warn!("tray: too many items, not taking {key:?}");
                return;
            } else {
                registered.push(key.clone());
                true
            }
        };

        if new {
            let _ = Self::status_notifier_item_registered(&emitter, &key).await;
        }

        let _ = self.tx.send(key).await;
    }

    fn register_status_notifier_host(&self, _service: &str) {}

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.registered.lock().unwrap().clone()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(signal)]
    async fn status_notifier_item_registered(
        emitter: &SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_item_unregistered(
        emitter: &SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_host_registered(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

#[derive(Default)]
pub struct Tray {
    conn: RefCell<Option<Connection>>,
    items: RefCell<Vec<TrayItem>>,
    /// Set when we are the session's watcher.
    registered: RefCell<Option<Arc<Mutex<Vec<String>>>>>,
    /// The items being read right now, by key, and whether each was asked
    /// for again meanwhile (see `request`).
    loading: RefCell<HashMap<String, bool>>,
    pub changed: Signal,
}

/// Split "<bus name><object path>". Other watchers may list an item by its
/// bus name alone, which means the standard path.
fn split_key(key: &str) -> Option<(String, String)> {
    if key.is_empty() {
        return None;
    }

    match key.find('/') {
        Some(slash) => Some((key[..slash].to_string(), key[slash..].to_string())),
        None => Some((key.to_string(), "/StatusNotifierItem".to_string())),
    }
}

fn parse_pixmap(value: &Value<'_>) -> Option<(i32, i32, Rc<[u8]>)> {
    let Value::Array(list) = dbus::unwrap_variant(value) else {
        return None;
    };

    let mut best: Option<(i32, i32, Vec<u8>)> = None;

    for entry in list.iter() {
        let Value::Structure(s) = entry else { continue };
        let fields = s.fields();

        let (Some(Value::I32(w)), Some(Value::I32(h)), Some(data)) =
            (fields.first(), fields.get(1), fields.get(2))
        else {
            continue;
        };

        let Some(bytes) = dbus::v_bytes(data) else {
            continue;
        };

        if *w <= 0 || *h <= 0 || bytes.len() != (*w as usize) * (*h as usize) * 4 {
            continue;
        }

        // Prefer the largest icon up to 64px, it scales down nicely.
        let better = match &best {
            None => true,
            Some((bw, _, _)) => (*w > *bw && *w <= 64) || (*bw > 64 && *w < *bw),
        };

        if better {
            best = Some((*w, *h, bytes));
        }
    }

    best.map(|(w, h, bytes)| (w, h, bytes.into()))
}

fn item_from_props(key: &str, bus: &str, path: &str, props: &Props) -> TrayItem {
    let tooltip_title = match props.get("ToolTip").map(|v| dbus::unwrap_variant(v)) {
        Some(Value::Structure(s)) => match s.fields().get(2) {
            Some(Value::Str(t)) => t.to_string(),
            _ => String::new(),
        },
        _ => String::new(),
    };

    let title = [
        tooltip_title,
        dbus::p_str(props, "Title").unwrap_or_default(),
        dbus::p_str(props, "Id").unwrap_or_default(),
    ]
    .into_iter()
    .find(|s| !s.is_empty())
    .unwrap_or_default();

    let status = dbus::p_str(props, "Status").unwrap_or_else(|| "Active".into());
    let attention = status == "NeedsAttention";

    let pick = |normal: &str, urgent: &str| {
        let urgent = if attention {
            dbus::p_str(props, urgent).filter(|s| !s.is_empty())
        } else {
            None
        };

        urgent
            .or_else(|| dbus::p_str(props, normal))
            .unwrap_or_default()
    };

    TrayItem {
        key: key.to_string(),
        bus: bus.to_string(),
        path: path.to_string(),
        title,
        icon_name: pick("IconName", "AttentionIconName"),
        icon_theme_path: dbus::p_str(props, "IconThemePath").unwrap_or_default(),
        pixmap: props.get("IconPixmap").and_then(|v| parse_pixmap(v)),
        menu: dbus::p_str(props, "Menu").filter(|m| m != "/" && !m.is_empty()),
        item_is_menu: dbus::p_bool(props, "ItemIsMenu").unwrap_or(false),
        status,
    }
}

impl Tray {
    pub fn new() -> Rc<Tray> {
        let tray = Rc::new(Tray::default());
        let weak = Rc::downgrade(&tray);

        crate::util::spawn(async move {
            let conn = match Connection::session().await {
                Ok(c) => c,
                Err(e) => {
                    log::warn!("tray: no session bus: {e}");
                    return;
                }
            };

            let Some(tray) = weak.upgrade() else { return };
            *tray.conn.borrow_mut() = Some(conn.clone());
            tray.run(conn).await;
        });

        tray
    }

    async fn run(self: Rc<Self>, conn: Connection) {
        let (tx, rx) = async_channel::unbounded::<String>();

        // Become the watcher if nobody else is.
        let registered = Arc::new(Mutex::new(Vec::new()));

        let watcher = Watcher {
            registered: registered.clone(),
            tx: tx.clone(),
        };

        let served = conn.object_server().at(WATCHER_PATH, watcher).await.is_ok();
        let flags = zbus::fdo::RequestNameFlags::DoNotQueue;

        let own = served
            && matches!(
                conn.request_name_with_flags(WATCHER, flags.into()).await,
                Ok(zbus::fdo::RequestNameReply::PrimaryOwner
                    | zbus::fdo::RequestNameReply::AlreadyOwner)
            );

        if own {
            *self.registered.borrow_mut() = Some(registered);
        } else {
            // Another watcher exists: register as an additional host.
            let _ = conn
                .object_server()
                .remove::<Watcher, _>(WATCHER_PATH)
                .await;

            let name = conn
                .unique_name()
                .map(|n| n.to_string())
                .unwrap_or_default();

            let _ = dbus::call::<_, ()>(
                &conn,
                WATCHER,
                WATCHER_PATH,
                WATCHER,
                "RegisterStatusNotifierHost",
                &(name.as_str(),),
            )
            .await;

            if let Ok(stream) = dbus::signals(
                &conn,
                Some(WATCHER),
                WATCHER,
                Some("StatusNotifierItemRegistered"),
                None,
            )
            .await
            {
                let tx = tx.clone();

                crate::util::spawn(dbus::for_each(stream, move |msg| {
                    if let Ok((key,)) = msg.body().deserialize::<(String,)>() {
                        let _ = tx.try_send(key);
                    }
                }));
            }

            if let Ok(value) = dbus::get(
                &conn,
                WATCHER,
                WATCHER_PATH,
                WATCHER,
                "RegisteredStatusNotifierItems",
            )
            .await
            {
                if let Value::Array(list) = dbus::unwrap_variant(&value) {
                    for v in list.iter() {
                        if let Value::Str(s) = v {
                            let _ = tx.try_send(s.to_string());
                        }
                    }
                }
            }
        }

        // Items disappear when their bus connection does.
        if let Ok(stream) = dbus::owner_changes(&conn).await {
            let weak = Rc::downgrade(&self);

            crate::util::spawn(dbus::for_each(stream, move |msg| {
                let Some((name, _, new)) = dbus::owner_change(&msg) else {
                    return;
                };

                if new.is_empty() {
                    if let Some(tray) = weak.upgrade() {
                        tray.remove_bus(&name);
                    }
                }
            }));
        }

        // Property updates of items: refetch the item that sent the signal.
        if let Ok(stream) = dbus::signals(&conn, None, ITEM, None, None).await {
            let tx = tx.clone();
            let weak = Rc::downgrade(&self);

            crate::util::spawn(dbus::for_each(stream, move |msg| {
                let Some(tray) = weak.upgrade() else { return };
                let header = msg.header();

                let (Some(sender), Some(path)) = (header.sender(), header.path()) else {
                    return;
                };

                // The sender is a unique name. An item registered under a
                // well-known name cannot be told apart from others with the
                // same path here, so all of those are refetched: picking the
                // first would leave the icons of the rest stale.
                let keys: Vec<String> = tray
                    .items
                    .borrow()
                    .iter()
                    .filter(|i| {
                        i.path == path.as_str()
                            && (i.bus == sender.as_str() || !i.bus.starts_with(':'))
                    })
                    .map(|i| i.key.clone())
                    .collect();

                for key in keys {
                    let _ = tx.try_send(key);
                }
            }));
        }

        drop(tx);

        while let Ok(key) = rx.recv().await {
            self.request(&conn, key);
        }
    }

    /// Read an item (again). Each item is read on its own, so that an
    /// application that does not answer holds up nothing but its own icon,
    /// and one at a time: asked for again while it is being read (an icon
    /// that changes many times a second), it is read once more afterwards
    /// instead of once per request, and answers cannot overtake each other.
    fn request(self: &Rc<Self>, conn: &Connection, key: String) {
        if let Some(again) = self.loading.borrow_mut().get_mut(&key) {
            *again = true;
            return;
        }

        self.loading.borrow_mut().insert(key.clone(), false);
        let (tray, conn) = (self.clone(), conn.clone());

        crate::util::spawn(async move {
            loop {
                tray.load(&conn, &key).await;
                let mut loading = tray.loading.borrow_mut();

                let again = loading.get_mut(&key).is_some_and(std::mem::take);

                if !again {
                    loading.remove(&key);
                    break;
                }
            }
        });
    }

    async fn load(&self, conn: &Connection, key: &str) {
        let Some((bus, path)) = split_key(key) else {
            return;
        };

        let Ok(props) = dbus::get_all(conn, &bus, &path, ITEM).await else {
            // Gone, or not a tray item after all.
            self.remove_key(key);
            return;
        };

        let item = item_from_props(key, &bus, &path, &props);

        {
            let mut items = self.items.borrow_mut();

            match items.iter_mut().find(|i| i.key == key) {
                Some(existing) if *existing == item => return,
                Some(existing) => *existing = item,
                None => items.push(item),
            }
        }

        self.changed.emit();
    }

    fn forget_registration(&self, keys: &[String]) {
        let Some(registered) = self.registered.borrow().clone() else {
            return;
        };

        // Only what was registered is said to be gone.
        let keys: Vec<String> = {
            let mut registered = registered.lock().unwrap();
            let (gone, kept) = registered.drain(..).partition(|k| keys.contains(k));
            *registered = kept;
            gone
        };

        if keys.is_empty() {
            return;
        }

        let Some(conn) = self.conn.borrow().clone() else {
            return;
        };

        crate::util::spawn(async move {
            if let Ok(iface) = conn
                .object_server()
                .interface::<_, Watcher>(WATCHER_PATH)
                .await
            {
                for key in keys {
                    let _ =
                        Watcher::status_notifier_item_unregistered(iface.signal_emitter(), &key)
                            .await;
                }
            }
        });
    }

    fn remove_bus(&self, bus: &str) {
        let gone: Vec<String> = self
            .items
            .borrow()
            .iter()
            .filter(|i| i.bus == bus)
            .map(|i| i.key.clone())
            .collect();

        if gone.is_empty() {
            return;
        }

        self.items.borrow_mut().retain(|i| i.bus != bus);
        self.forget_registration(&gone);
        self.changed.emit();
    }

    fn remove_key(&self, key: &str) {
        let before = self.items.borrow().len();
        self.items.borrow_mut().retain(|i| i.key != key);
        self.forget_registration(&[key.to_string()]);

        if self.items.borrow().len() != before {
            self.changed.emit();
        }
    }

    pub fn items(&self) -> Vec<TrayItem> {
        self.items.borrow().clone()
    }

    /// Call a method of an item, not waiting for it and ignoring failures:
    /// items are free to leave out what they do not support.
    fn call_item<B>(&self, item: &TrayItem, method: &'static str, body: B)
    where
        B: serde::Serialize + DynamicType + 'static,
    {
        let Some(conn) = self.conn.borrow().clone() else {
            return;
        };

        let (bus, path) = (item.bus.clone(), item.path.clone());

        crate::util::spawn(async move {
            let _ = dbus::call::<_, ()>(&conn, &bus, &path, ITEM, method, &body).await;
        });
    }

    /// Activate an item in one of the ways the protocol knows. The position
    /// passed along is a hint for where to open a window: the middle of the
    /// button on screen is not knowable under Wayland, so (0, 0) it is.
    fn activate(&self, item: &TrayItem, method: &'static str) {
        self.call_item(item, method, (0, 0));
    }

    fn scroll(&self, item: &TrayItem, delta: i32) {
        self.call_item(item, "Scroll", (delta, "vertical"));
    }
}

// ----- dbusmenu -----------------------------------------------------------

#[derive(Debug, Default)]
struct MenuNode {
    id: i32,
    label: String,
    enabled: bool,
    visible: bool,
    separator: bool,
    toggle: Option<bool>,
    icon: String,
    children: Vec<MenuNode>,
}

/// "_Open" -> "Open", "Save __ Quit" -> "Save _ Quit".
fn strip_mnemonic(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '_' {
            if chars.peek() == Some(&'_') {
                out.push('_');
                chars.next();
            }
        } else {
            out.push(c);
        }
    }

    out
}

fn parse_node(id: i32, props: &HashMap<String, Value<'_>>, children: &[Value<'_>]) -> MenuNode {
    let text = |key: &str| match props.get(key).map(dbus::unwrap_variant) {
        Some(Value::Str(s)) => s.to_string(),
        _ => String::new(),
    };

    let flag = |key: &str, default: bool| match props.get(key).map(dbus::unwrap_variant) {
        Some(Value::Bool(b)) => *b,
        _ => default,
    };

    let toggle_state = props
        .get("toggle-state")
        .and_then(|v| dbus::v_u32(v))
        .unwrap_or(0);

    MenuNode {
        id,
        label: strip_mnemonic(&text("label")),
        enabled: flag("enabled", true),
        visible: flag("visible", true),
        separator: text("type") == "separator",
        toggle: (!text("toggle-type").is_empty()).then_some(toggle_state == 1),
        icon: text("icon-name"),
        children: children.iter().filter_map(parse_value_node).collect(),
    }
}

fn parse_value_node(value: &Value<'_>) -> Option<MenuNode> {
    let Value::Structure(s) = dbus::unwrap_variant(value) else {
        return None;
    };

    let fields = s.fields();

    let (Some(Value::I32(id)), Some(Value::Dict(dict)), Some(Value::Array(children))) =
        (fields.first(), fields.get(1), fields.get(2))
    else {
        return None;
    };

    let mut props = HashMap::new();

    for (k, v) in dict.iter() {
        if let Value::Str(k) = k {
            props.insert(k.to_string(), v.try_clone().ok()?);
        }
    }

    let children: Vec<Value<'_>> = children.iter().filter_map(|c| c.try_clone().ok()).collect();
    Some(parse_node(*id, &props, &children))
}

async fn fetch_menu(conn: &Connection, bus: &str, path: &str) -> Option<MenuNode> {
    // Lets the application refresh its menu before we read it.
    let about = dbus::call::<_, bool>(conn, bus, path, MENU, "AboutToShow", &(0i32,));
    let _ = within(MENU_TIMEOUT, about).await;
    type Layout = (u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>));

    let whole = (0i32, -1i32, Vec::<&str>::new());
    let layout = dbus::call(conn, bus, path, MENU, "GetLayout", &whole);

    // Given up on after a while: the menus of every click made meanwhile
    // would all come up at once when a hung application wakes up.
    let (_revision, (id, props, children)): Layout = within(MENU_TIMEOUT, layout).await?;

    let props: HashMap<String, Value<'_>> = props
        .iter()
        .filter_map(|(k, v)| Some((k.clone(), v.try_clone().ok()?.into())))
        .collect();

    let children: Vec<Value<'_>> = children
        .iter()
        .filter_map(|c| Some(Value::from(c.try_clone().ok()?)))
        .collect();

    Some(parse_node(id, &props, &children))
}

/// Name of the stack page showing the children of a menu node.
fn page_name(id: i32) -> String {
    format!("menu-{id}")
}

/// Add a page for `node`'s children to `stack`, and pages for their sub
/// menus; entries with a sub menu switch to its page.
fn build_menu_page(
    stack: &gtk::Stack,
    popover: &gtk::Popover,
    node: &MenuNode,
    parent_page: Option<String>,
    send: &Rc<dyn Fn(i32)>,
) {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let name = page_name(node.id);

    if let Some(parent) = parent_page {
        let back = crate::ui::menu_button(&node.label, Some("go-previous-symbolic"), None);
        back.add_css_class("menu-back");
        let stack = stack.clone();
        back.connect_clicked(move |_| stack.set_visible_child_name(&parent));
        page.append(&back);
        page.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    }

    let mut last_was_separator = true;

    for child in node.children.iter().filter(|c| c.visible) {
        if child.separator {
            if !last_was_separator {
                page.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
                last_was_separator = true;
            }

            continue;
        }

        last_was_separator = false;
        let has_submenu = !child.children.is_empty();

        let label = if has_submenu {
            format!("{}  ›", child.label)
        } else {
            child.label.clone()
        };

        let icon = (!child.icon.is_empty()).then_some(child.icon.as_str());
        let button = crate::ui::menu_button(&label, icon, child.toggle);
        button.set_sensitive(child.enabled);

        if has_submenu {
            build_menu_page(stack, popover, child, Some(name.clone()), send);
            let stack = stack.clone();
            let target = page_name(child.id);
            button.connect_clicked(move |_| stack.set_visible_child_name(&target));
        } else {
            let (send, id, popover) = (send.clone(), child.id, popover.clone());

            button.connect_clicked(move |_| {
                popover.popdown();
                send(id);
            });
        }

        page.append(&button);
    }

    // Trailing separators look sloppy.
    if let Some(last) = page.last_child() {
        if last.is::<gtk::Separator>() {
            page.remove(&last);
        }
    }

    stack.add_named(&page, Some(&name));
}

fn show_menu(tray: &Rc<Tray>, item: &TrayItem, parent: &gtk::Widget) {
    let (Some(conn), Some(menu_path)) = (tray.conn.borrow().clone(), item.menu.clone()) else {
        return;
    };

    let (bus, parent) = (item.bus.clone(), parent.clone());

    crate::util::spawn(async move {
        let Some(root) = fetch_menu(&conn, &bus, &menu_path).await else {
            return;
        };

        // The item can have left the tray while its menu was fetched.
        if root.children.iter().all(|c| !c.visible) || parent.root().is_none() {
            return;
        }

        let menu = crate::ui::Menu::new(&parent);
        let stack = gtk::Stack::new();
        stack.set_vhomogeneous(false);
        stack.set_hhomogeneous(false);
        stack.set_interpolate_size(false);

        let send: Rc<dyn Fn(i32)> = Rc::new(move |id| {
            let (conn, bus, path) = (conn.clone(), bus.clone(), menu_path.clone());

            crate::util::spawn(async move {
                let body = (id, "clicked", Value::I32(0), 0u32);
                let _ = dbus::call::<_, ()>(&conn, &bus, &path, MENU, "Event", &body).await;
            });
        });

        build_menu_page(&stack, &menu.popover, &root, None, &send);
        stack.set_visible_child_name(&page_name(root.id));
        menu.list.append(&stack);
        menu.popup();
    });
}

// ----- widgets ------------------------------------------------------------

struct Entry {
    button: gtk::Button,
    image: gtk::Image,
    item: Rc<RefCell<TrayItem>>,
    shown: Option<TrayItem>,
}

pub struct TrayView {
    pub widget: gtk::Box,
    hub: Rc<Hub>,
    entries: RefCell<Vec<Entry>>,
}

impl TrayView {
    pub fn new(hub: &Rc<Hub>) -> Rc<TrayView> {
        let widget = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        widget.add_css_class("tray");

        let view = Rc::new(TrayView {
            widget,
            hub: hub.clone(),
            entries: RefCell::new(Vec::new()),
        });

        hub.tray.changed.connect_weak(&view, |view| view.refresh());
        view.refresh();
        view
    }

    fn refresh(self: &Rc<Self>) {
        let items = self.hub.tray.items();
        let mut entries = self.entries.borrow_mut();

        // Drop buttons of items that left.
        entries.retain(|e| {
            let keep = items.iter().any(|i| i.key == e.item.borrow().key);

            if !keep {
                self.widget.remove(&e.button);
            }

            keep
        });

        for item in &items {
            let index = match entries.iter().position(|e| e.item.borrow().key == item.key) {
                Some(i) => i,
                None => {
                    let entry = self.build(item);
                    self.widget.append(&entry.button);
                    entries.push(entry);
                    entries.len() - 1
                }
            };

            let entry = &mut entries[index];

            if entry.shown.as_ref() == Some(item) {
                continue;
            }

            *entry.item.borrow_mut() = item.clone();
            entry.button.set_visible(item.status != "Passive");

            entry
                .button
                .set_tooltip_text((!item.title.is_empty()).then_some(item.title.as_str()));

            self.set_icon(&entry.image, item);
            entry.shown = Some(item.clone());
        }

        // `get_visible` is the button's own flag; `is_visible` would also
        // require the (possibly still hidden) tray box to be visible.
        self.widget
            .set_visible(entries.iter().any(|e| e.button.get_visible()));
    }

    fn set_icon(&self, image: &gtk::Image, item: &TrayItem) {
        let size = self.hub.cfg.panel.tray_icon_size;
        image.set_pixel_size(size);
        let theme = gtk::IconTheme::for_display(&image.display());

        if !item.icon_theme_path.is_empty()
            && !theme
                .search_path()
                .iter()
                .any(|p| p.to_str() == Some(item.icon_theme_path.as_str()))
        {
            theme.add_search_path(&item.icon_theme_path);
        }

        if item.icon_name.starts_with('/') {
            image.set_from_file(Some(&item.icon_name));
        } else if !item.icon_name.is_empty() && theme.has_icon(&item.icon_name) {
            image.set_icon_name(Some(&item.icon_name));
        } else if let Some((w, h, data)) = &item.pixmap {
            let bytes = glib::Bytes::from(&data[..]);

            let texture = gdk::MemoryTexture::new(
                *w,
                *h,
                gdk::MemoryFormat::A8r8g8b8,
                &bytes,
                *w as usize * 4,
            );

            image.set_paintable(Some(&texture));
        } else if !item.icon_name.is_empty() {
            image.set_icon_name(Some(&item.icon_name));
        } else {
            image.set_icon_name(Some("application-x-executable-symbolic"));
        }
    }

    fn build(self: &Rc<Self>, item: &TrayItem) -> Entry {
        let image = gtk::Image::new();

        // The button fills the panel height, so it works with the pointer on
        // the screen edge; the highlight is drawn on this inner body.
        let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        body.add_css_class("tray-body");
        body.append(&image);

        let button = gtk::Button::new();
        button.set_child(Some(&body));
        button.add_css_class("flat");
        button.add_css_class("tray-item");
        let current = Rc::new(RefCell::new(item.clone()));

        let tray = self.hub.tray.clone();
        let cur = current.clone();

        button.connect_clicked(move |b| {
            let item = cur.borrow().clone();

            if item.item_is_menu && item.menu.is_some() {
                show_menu(&tray, &item, b.upcast_ref());
            } else {
                tray.activate(&item, "Activate");
            }
        });

        let extra = gtk::GestureClick::new();
        extra.set_button(0);
        let tray = self.hub.tray.clone();
        let cur = current.clone();

        extra.connect_pressed(move |gesture, _, _, _| {
            let item = cur.borrow().clone();

            match gesture.current_button() {
                2 => {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    tray.activate(&item, "SecondaryActivate");
                }
                3 => {
                    gesture.set_state(gtk::EventSequenceState::Claimed);

                    if item.menu.is_some() {
                        if let Some(widget) = gesture.widget() {
                            show_menu(&tray, &item, &widget);
                        }
                    } else {
                        tray.activate(&item, "ContextMenu");
                    }
                }
                _ => {}
            }
        });

        button.add_controller(extra);

        let scroll = gtk::EventControllerScroll::new(
            gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE,
        );

        let tray = self.hub.tray.clone();
        let cur = current.clone();

        scroll.connect_scroll(move |_, _, dy| {
            tray.scroll(&cur.borrow(), (dy * -120.0) as i32);
            glib::Propagation::Stop
        });

        button.add_controller(scroll);

        Entry {
            button,
            image,
            item: current,
            shown: None,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mnemonics() {
        assert_eq!(super::strip_mnemonic("_Open"), "Open");
        assert_eq!(super::strip_mnemonic("Save __ Quit"), "Save _ Quit");

        assert_eq!(
            super::split_key(":1.42/StatusNotifierItem"),
            Some((":1.42".into(), "/StatusNotifierItem".into()))
        );

        assert_eq!(
            super::split_key("org.kde.StatusNotifierItem-7-1"),
            Some((
                "org.kde.StatusNotifierItem-7-1".into(),
                "/StatusNotifierItem".into()
            ))
        );

        assert_eq!(super::split_key(""), None);
    }
}
