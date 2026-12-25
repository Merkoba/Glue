//! Desktop notifications: the session's `org.freedesktop.Notifications`
//! service, the list of popups that are up and the history. The widgets
//! showing them are in notify_view.rs.

use crate::dbus::{self, Props};
use crate::util::Signal;
use glue_common::config;
use glue_common::ipc::WindowState;
use gtk::gdk_pixbuf::{Colorspace, InterpType, Pixbuf};
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;
use zbus::fdo::{DBusProxy, NameAcquiredStream, RequestNameFlags};
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::Value;
use zbus::Connection;

// Also used by battery.rs, which sends its warning like any application.
pub(crate) const NAME: &str = "org.freedesktop.Notifications";
pub(crate) const PATH: &str = "/org/freedesktop/Notifications";

// Why a notification went away, as the protocol numbers the reasons.
const EXPIRED: u32 = 1;
const DISMISSED: u32 = 2;
const CLOSED: u32 = 3;

/// Key of the action that a click on the notification itself stands for.
const DEFAULT_ACTION: &str = "default";

/// Larger images than this (in either direction) are not shown.
const MAX_IMAGE: i32 = 2048;

/// Pictures are kept no larger than this, which is plenty for the size
/// they are shown at; applications send whole photos at times.
const KEPT_IMAGE: i32 = 128;

// Texts are cut off after this many characters. Only a few lines of them
// are ever shown, and laying out a huge text would stall the panel.
const MAX_SUMMARY: usize = 300;
const MAX_BODY: usize = 2000;
const MAX_LABEL: usize = 60;

/// Buttons a popup has room for.
const MAX_ACTIONS: usize = 3;

/// How far up the process tree the sender of a notification is followed.
const MAX_ANCESTORS: usize = 32;

/// An application name shorter than this is not looked for in window titles.
const MIN_TITLE_NAME: usize = 3;

/// Tags of a notification body that are passed on to Pango.
const KEPT_TAGS: [&str; 9] = ["b", "i", "u", "s", "tt", "small", "big", "sub", "sup"];

/// Tags that are dropped, keeping the text between them.
const DROPPED_TAGS: [&str; 3] = ["a", "img", "span"];

/// Pixels an application sent along, in rows without padding.
#[derive(Debug, PartialEq)]
struct RawImage {
    width: i32,
    height: i32,
    alpha: bool,
    data: Vec<u8>,
}

impl RawImage {
    /// Check the description of an image against its data and drop the
    /// padding at the end of the rows. `None` for anything inconsistent or
    /// in a format other than 8 bit RGB / RGBA.
    fn checked(
        width: i32,
        height: i32,
        stride: i32,
        alpha: bool,
        bits: i32,
        channels: i32,
        data: &[u8],
    ) -> Option<RawImage> {
        let sizes = 1..=MAX_IMAGE;

        if !sizes.contains(&width) || !sizes.contains(&height) || bits != 8 {
            return None;
        }

        if channels != if alpha { 4 } else { 3 } {
            return None;
        }

        let row = (width * channels) as usize;
        let stride = usize::try_from(stride).ok().filter(|s| *s >= row)?;
        let height_px = height as usize;

        // The last row may come without its padding.
        if data.len() < stride * (height_px - 1) + row {
            return None;
        }

        let mut packed = Vec::with_capacity(row * height_px);

        for y in 0..height_px {
            packed.extend_from_slice(&data[y * stride..y * stride + row]);
        }

        Some(RawImage {
            width,
            height,
            alpha,
            data: packed,
        })
    }

    /// Read the `image-data` hint: (width, height, row stride, has alpha,
    /// bits per sample, channels, pixels).
    fn from_hint(value: &Value<'_>) -> Option<RawImage> {
        let Value::Structure(s) = dbus::unwrap_variant(value) else {
            return None;
        };

        let f = s.fields();

        let (
            Some(Value::I32(width)),
            Some(Value::I32(height)),
            Some(Value::I32(stride)),
            Some(Value::Bool(alpha)),
            Some(Value::I32(bits)),
            Some(Value::I32(channels)),
            Some(data),
        ) = (
            f.first(),
            f.get(1),
            f.get(2),
            f.get(3),
            f.get(4),
            f.get(5),
            f.get(6),
        )
        else {
            return None;
        };

        let data = dbus::v_bytes(data)?;
        RawImage::checked(*width, *height, *stride, *alpha, *bits, *channels, &data)
    }

    fn texture(self) -> gdk::Texture {
        let channels = if self.alpha { 4 } else { 3 };

        let pixbuf = Pixbuf::from_bytes(
            &glib::Bytes::from_owned(self.data),
            Colorspace::Rgb,
            self.alpha,
            8,
            self.width,
            self.height,
            self.width * channels,
        );

        gdk::Texture::for_pixbuf(&shrunk(pixbuf))
    }
}

/// Scale a picture down to the size that is kept, if it is larger.
fn shrunk(pixbuf: Pixbuf) -> Pixbuf {
    let (width, height) = (pixbuf.width(), pixbuf.height());
    let longest = width.max(height);

    if longest <= KEPT_IMAGE {
        return pixbuf;
    }

    let scaled = |side: i32| (side * KEPT_IMAGE / longest).max(1);

    pixbuf
        .scale_simple(scaled(width), scaled(height), InterpType::Bilinear)
        .unwrap_or(pixbuf)
}

/// The first `max` characters of a text.
fn cut(text: &str, max: usize) -> &str {
    match text.char_indices().nth(max) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

/// The parent process, read from the contents of a `/proc/<pid>/stat`.
fn parent_in_stat(stat: &str) -> Option<i32> {
    // The process name, in brackets, may itself hold spaces and brackets.
    let (_, rest) = stat.rsplit_once(')')?;

    rest.split_whitespace().nth(1)?.parse().ok()
}

/// A process and its ancestors, nearest first, leaving out init.
fn ancestry(mut pid: i32) -> Vec<i32> {
    let mut pids = Vec::new();

    while pid > 1 && pids.len() < MAX_ANCESTORS {
        pids.push(pid);

        pid = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| parent_in_stat(&stat))
            .unwrap_or(0);
    }

    pids
}

/// The process that made a bus call and its ancestors, nearest first. Empty
/// if the bus does not tell.
async fn caller_pids(conn: &Connection, header: &Header<'_>) -> Vec<i32> {
    let Some(sender) = header.sender() else {
        return Vec::new();
    };

    let pid: zbus::Result<u32> =
        dbus::daemon_call(conn, "GetConnectionUnixProcessID", &(sender.as_str(),)).await;

    match pid {
        Ok(pid) => ancestry(i32::try_from(pid).unwrap_or(0)),
        Err(e) => {
            log::debug!("notifications: no process for {sender}: {e}");
            Vec::new()
        }
    }
}

/// A `Notify` call as it came over the bus. Plain data, as it is handed
/// from the D-Bus thread to the main loop.
struct Incoming {
    id: u32,
    app: String,
    /// The `desktop-entry` hint, which usually is the app id of the windows.
    desktop: String,
    /// Different for every call; see `Note::stamp`.
    stamp: u64,
    icon: String,
    summary: String,
    body: String,
    /// Action keys and their labels, alternating.
    actions: Vec<String>,
    image: Option<RawImage>,
    image_path: Option<String>,
    critical: bool,
    transient: bool,
    /// Milliseconds; 0 for "never", negative for "up to the server".
    timeout: i32,
}

enum Event {
    Notify(Box<Incoming>),
    /// Who sent the notification with this stamp: the sending process and
    /// its ancestors, nearest first.
    Sender(u64, Vec<i32>),
    Close(u32),
}

/// A signal to send to the applications.
enum Outgoing {
    Closed(u32, u32),
    Action(u32, String),
}

/// The D-Bus object. Its methods run on the bus connection's own thread and
/// only pass things on to the main loop.
struct Server {
    tx: async_channel::Sender<Event>,
    next_id: AtomicU32,
    /// Number of `Notify` calls so far.
    stamps: AtomicU64,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    // The argument list is the protocol's.
    #[allow(clippy::too_many_arguments)]
    async fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: Props,
        expire_timeout: i32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> u32 {
        let mut id = replaces_id;

        // Keep the counter ahead of ids that applications made up, so no
        // unrelated notification is handed one of them later.
        self.next_id
            .fetch_max(replaces_id.wrapping_add(1), Ordering::Relaxed);

        // Zero means "none", so it is skipped when the counter wraps.
        while id == 0 {
            id = self.next_id.fetch_add(1, Ordering::Relaxed);
        }

        let hint = |names: &[&str]| names.iter().find_map(|n| hints.get(*n));

        let image =
            hint(&["image-data", "image_data", "icon_data"]).and_then(|v| RawImage::from_hint(v));

        let image_path = ["image-path", "image_path"]
            .iter()
            .find_map(|n| dbus::p_str(&hints, n));

        let desktop = dbus::p_str(&hints, "desktop-entry").unwrap_or_default();

        let app = if app_name.is_empty() {
            desktop.clone()
        } else {
            app_name
        };

        let stamp = self.stamps.fetch_add(1, Ordering::Relaxed) + 1;

        let incoming = Incoming {
            id,
            app,
            desktop,
            stamp,
            icon: app_icon,
            summary,
            body,
            actions,
            image,
            image_path,
            critical: dbus::p_u32(&hints, "urgency") == Some(2),
            // A boolean, but sent as a number by some.
            transient: dbus::p_bool(&hints, "transient")
                .unwrap_or_else(|| dbus::p_u32(&hints, "transient") == Some(1)),
            timeout: expire_timeout,
        };

        // Passed on before anything is waited for: every call runs as a
        // task of its own, and one that waits is overtaken by the calls
        // after it. A notification closed right after it was updated would
        // come back up, with nobody left to close it.
        let _ = self.tx.try_send(Event::Notify(Box::new(incoming)));

        // Who sent it is asked of the bus, which takes a moment, and follows
        // by itself. Asked before the call is answered, while the sender is
        // still there: a helper such as notify-send is gone long before
        // anybody clicks.
        let pids = caller_pids(conn, &header).await;

        if !pids.is_empty() {
            let _ = self.tx.try_send(Event::Sender(stamp, pids));
        }

        id
    }

    async fn close_notification(&self, id: u32) {
        let _ = self.tx.send(Event::Close(id)).await;
    }

    fn get_capabilities(&self) -> Vec<String> {
        ["actions", "body", "body-markup", "icon-static"]
            .map(String::from)
            .to_vec()
    }

    /// Name, vendor, version and the version of the specification.
    fn get_server_information(&self) -> (String, String, String, String) {
        (
            "glue-panel".into(),
            "glue".into(),
            env!("CARGO_PKG_VERSION").into(),
            "1.2".into(),
        )
    }

    #[zbus(signal)]
    async fn notification_closed(
        emitter: &SignalEmitter<'_>,
        id: u32,
        reason: u32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn action_invoked(
        emitter: &SignalEmitter<'_>,
        id: u32,
        action_key: &str,
    ) -> zbus::Result<()>;
}

/// Picture shown next to a notification.
pub enum Icon {
    None,
    /// Icon theme name.
    Named(String),
    Image(gdk::Texture),
}

impl Icon {
    /// The picture an application's icon string stands for: a theme name,
    /// a path or a `file://` URI. `None` if there is no such icon or file.
    fn from_source(source: &str) -> Icon {
        if source.is_empty() {
            return Icon::None;
        }

        let path = if source.starts_with('/') {
            Some(PathBuf::from(source))
        } else if source.starts_with("file:") {
            gio::File::for_uri(source).path()
        } else {
            let known = gdk::Display::default()
                .is_some_and(|d| gtk::IconTheme::for_display(&d).has_icon(source));

            return if known {
                Icon::Named(source.to_string())
            } else {
                Icon::None
            };
        };

        // Read at the size that is kept, not at the full size of the file.
        let loaded = path.map(|p| Pixbuf::from_file_at_scale(p, KEPT_IMAGE, KEPT_IMAGE, true));

        match loaded {
            Some(Ok(pixbuf)) => Icon::Image(gdk::Texture::for_pixbuf(&pixbuf)),
            _ => Icon::None,
        }
    }
}

/// One notification, as shown in a popup and in the history.
pub struct Note {
    pub id: u32,
    pub app: String,
    pub summary: String,
    /// Pango markup.
    pub body: String,
    pub icon: Icon,
    /// Key and label of the buttons.
    pub actions: Vec<(String, String)>,
    /// Whether a click on the notification itself does something in the
    /// application.
    pub default_action: bool,
    pub critical: bool,
    /// When it arrived; `None` if the local time could not be read.
    pub time: Option<glib::DateTime>,
    /// Different for every notification received, also for one that
    /// replaced another under the same id.
    pub stamp: u64,
    desktop: String,
    /// The sending process and its ancestors, nearest first. Empty until
    /// the bus has told (see `Notifications::set_sender`), and if it never
    /// does.
    pids: RefCell<Vec<i32>>,
    transient: bool,
    /// How long the popup stays up; `None` for until it is dismissed.
    stays: Option<Duration>,
}

impl Note {
    fn new(incoming: Incoming, default_timeout: u32) -> Note {
        // The picture of this notification if there is a usable one, the
        // icon of the application otherwise.
        let icon = match (incoming.image, incoming.image_path) {
            (Some(image), _) => Icon::Image(image.texture()),
            (None, Some(path)) => match Icon::from_source(&path) {
                Icon::None => Icon::from_source(&incoming.icon),
                icon => icon,
            },
            (None, None) => Icon::from_source(&incoming.icon),
        };

        // A key without a label at the end is ignored.
        let (pairs, _) = incoming.actions.as_chunks::<2>();

        let pairs = pairs
            .iter()
            .map(|[key, label]| (key.clone(), cut(label.trim(), MAX_LABEL).to_string()));

        let (default, actions): (Vec<_>, Vec<_>) = pairs.partition(|(k, _)| k == DEFAULT_ACTION);

        let stays = match incoming.timeout {
            0 => None,
            ms if ms > 0 => Some(Duration::from_millis(ms as u64)),
            _ if incoming.critical || default_timeout == 0 => None,
            _ => Some(Duration::from_secs(default_timeout.into())),
        };

        Note {
            id: incoming.id,
            app: cut(incoming.app.trim(), MAX_LABEL).to_string(),
            summary: cut(incoming.summary.trim(), MAX_SUMMARY).to_string(),
            body: body_markup(cut(incoming.body.trim(), MAX_BODY)),
            icon,
            actions: actions.into_iter().take(MAX_ACTIONS).collect(),
            default_action: !default.is_empty(),
            critical: incoming.critical,
            time: glib::DateTime::now_local().ok(),
            stamp: incoming.stamp,
            desktop: incoming.desktop,
            pids: RefCell::default(),
            transient: incoming.transient,
            stays,
        }
    }

    /// The window to bring up when the notification is clicked, if one of
    /// `windows` can be told to belong to it.
    pub fn window(&self, windows: &[WindowState]) -> Option<u64> {
        let name = self.app.to_lowercase();

        let titled = |w: &&WindowState| {
            name.chars().count() >= MIN_TITLE_NAME && w.title.to_lowercase().contains(&name)
        };

        // A window of the sender itself, or of the nearest process it runs
        // under: the terminal, for a program in one. A process with several
        // windows is asked for the one that names the application.
        for pid in self.pids.borrow().iter() {
            let own: Vec<&WindowState> = windows.iter().filter(|w| w.pid == *pid).collect();

            if let Some(first) = own.first() {
                return Some(own.iter().copied().find(titled).unwrap_or(first).id);
            }
        }

        // Senders that are not near any window (a background service, a
        // program inside tmux) are looked for by name.
        let is_app = |w: &&WindowState| {
            [&self.desktop, &self.app]
                .iter()
                .any(|n| !n.is_empty() && n.eq_ignore_ascii_case(&w.app_id))
        };

        let found = windows.iter().find(is_app);

        found.or_else(|| windows.iter().find(titled)).map(|w| w.id)
    }
}

/// Whether `text` starts with a character reference Pango understands,
/// such as `&amp;` or `&#8212;`.
fn starts_with_entity(text: &str) -> bool {
    let Some(end) = text.find(';').filter(|end| *end <= 9) else {
        return false;
    };

    let name = &text[1..end];

    match name.strip_prefix('#') {
        Some(number) => match number.strip_prefix('x') {
            Some(hex) => !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit()),
            None => !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()),
        },
        None => ["amp", "lt", "gt", "quot", "apos"].contains(&name),
    }
}

/// Make Pango markup of a notification body. Bodies may use a little HTML,
/// but most applications send plain text with stray `<` and `&` in it, so:
/// simple formatting tags are kept, links and images are reduced to their
/// text, and everything else is escaped to show up as written.
fn sanitize_markup(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;

    while let Some(c) = rest.chars().next() {
        let mut skip = c.len_utf8();

        match c {
            '<' => {
                // What is between the brackets of the tag starting here (less
                // a closing slash), its name and where it ends. A space
                // after the "<" means it is a plain "less than".
                let tag = rest
                    .find('>')
                    .filter(|_| !rest[1..].starts_with(char::is_whitespace))
                    .map(|end| {
                        let inner = rest[1..end].trim_end_matches('/').trim_end();
                        let words = inner.trim_start_matches('/');
                        let name = words.split_whitespace().next().unwrap_or_default();
                        (inner, name.to_ascii_lowercase(), end)
                    });

                match tag {
                    // Formatting tags have no attributes; with some, it is
                    // not one of ours.
                    Some((inner, name, end))
                        if KEPT_TAGS.contains(&name.as_str())
                            && inner.trim_start_matches('/').len() == name.len() =>
                    {
                        let slash = if inner.starts_with('/') { "/" } else { "" };
                        out.push_str(&format!("<{slash}{name}>"));
                        skip = end + 1;
                    }
                    Some((_, name, end)) if DROPPED_TAGS.contains(&name.as_str()) => {
                        skip = end + 1;
                    }
                    Some((_, name, end)) if name == "br" => {
                        out.push('\n');
                        skip = end + 1;
                    }
                    _ => out.push_str("&lt;"),
                }
            }
            '>' => out.push_str("&gt;"),
            '&' if !starts_with_entity(rest) => out.push_str("&amp;"),
            c => out.push(c),
        }

        rest = &rest[skip..];
    }

    out
}

/// Pango markup for a notification body; the body as plain text when its
/// own markup makes no sense (tags that are never closed and the like).
fn body_markup(body: &str) -> String {
    let markup = sanitize_markup(body);

    if pango::parse_markup(&markup, '\0').is_ok() {
        markup
    } else {
        glib::markup_escape_text(body).to_string()
    }
}

/// The notifications of the session.
pub struct Notifications {
    cfg: config::Notifications,
    /// The ones with a popup up, oldest first.
    popups: RefCell<Vec<Rc<Note>>>,
    /// Newest first.
    history: RefCell<VecDeque<Rc<Note>>>,
    dnd: Cell<bool>,
    /// Another notification service has the bus name, so nothing arrives here.
    foreign: Cell<bool>,
    /// Signals on their way to the applications, sent in this order.
    out: RefCell<Option<async_channel::Sender<Outgoing>>>,
    /// The list of popups changed.
    pub popups_changed: Signal,
    /// The history, do-not-disturb or `is_foreign` changed.
    pub changed: Signal,
}

/// Send the queued signals to the applications, one after the other.
async fn send_signals(conn: Connection, rx: async_channel::Receiver<Outgoing>) {
    while let Ok(signal) = rx.recv().await {
        let Ok(iface) = conn.object_server().interface::<_, Server>(PATH).await else {
            continue;
        };

        let emitter = iface.signal_emitter();

        let sent = match &signal {
            Outgoing::Closed(id, reason) => {
                Server::notification_closed(emitter, *id, *reason).await
            }
            Outgoing::Action(id, key) => Server::action_invoked(emitter, *id, key).await,
        };

        if let Err(e) = sent {
            log::debug!("notifications: cannot send a signal: {e}");
        }
    }
}

/// Notice the bus handing the name over, which it does when the service
/// that had it exits: the history says so right away then, instead of when
/// the first notification arrives.
async fn watch_name(notifications: Weak<Notifications>, mut acquired: NameAcquiredStream) {
    while let Some(signal) = futures_util::StreamExt::next(&mut acquired).await {
        // The connection's own unique name is announced the same way.
        if !signal.args().is_ok_and(|args| args.name.as_str() == NAME) {
            continue;
        }

        let Some(notifications) = notifications.upgrade() else {
            break;
        };

        notifications.took_over();
    }
}

/// Become the session's notification service and feed what arrives to
/// `notifications`, for as long as that exists.
async fn serve(notifications: Weak<Notifications>) {
    let conn = match Connection::session().await {
        Ok(c) => c,
        Err(e) => {
            log::warn!("notifications: no session bus: {e}");
            return;
        }
    };

    let (tx, rx) = async_channel::unbounded();

    let server = Server {
        tx,
        next_id: AtomicU32::new(1),
        stamps: AtomicU64::new(0),
    };

    if let Err(e) = conn.object_server().at(PATH, server).await {
        log::warn!("notifications: cannot set up the service: {e}");
        return;
    }

    // Listened for before the name is asked for, so that getting it later
    // is never missed.
    let acquired = match DBusProxy::new(&conn).await {
        Ok(bus) => bus.receive_name_acquired().await,
        Err(e) => Err(e),
    };

    // Without "do not queue": if another notification service has the name,
    // this one is next in line and takes over when that one exits (as when
    // one was started by the bus while the panel was restarting).
    //
    // That takes a request with no flags at all, which is spelled as two
    // flags that have nothing in common: the default set of zbus is not the
    // empty one, it replaces the current owner and lets others replace us.
    let flags = RequestNameFlags::DoNotQueue & RequestNameFlags::AllowReplacement;

    let own = match conn.request_name_with_flags(NAME, flags).await {
        Ok(zbus::fdo::RequestNameReply::InQueue) => false,
        Ok(_) => true,
        Err(e) => {
            log::warn!("notifications: cannot get the name {NAME}: {e}");
            return;
        }
    };

    {
        let Some(notifications) = notifications.upgrade() else {
            return;
        };

        if !own {
            log::warn!("notifications: another notification service is running; waiting for it");
            notifications.foreign.set(true);
            notifications.changed.emit();
        }

        let (out_tx, out_rx) = async_channel::unbounded();
        *notifications.out.borrow_mut() = Some(out_tx);
        crate::util::spawn(send_signals(conn.clone(), out_rx));
    }

    match acquired {
        Ok(acquired) => crate::util::spawn(watch_name(notifications.clone(), acquired)),
        // Not fatal: the first call that arrives tells as much, below.
        Err(e) => log::debug!("notifications: cannot watch the name {NAME}: {e}"),
    }

    while let Ok(event) = rx.recv().await {
        let Some(notifications) = notifications.upgrade() else {
            break;
        };

        // Calls only arrive here while the name is ours.
        notifications.took_over();

        match event {
            Event::Notify(incoming) => notifications.receive(*incoming),
            Event::Sender(stamp, pids) => notifications.set_sender(stamp, pids),
            Event::Close(id) => notifications.close(id, CLOSED),
        }
    }
}

impl Notifications {
    pub fn new(cfg: &config::Notifications) -> Rc<Notifications> {
        let notifications = Rc::new(Notifications {
            cfg: cfg.clone(),
            popups: RefCell::default(),
            history: RefCell::default(),
            dnd: Cell::new(false),
            foreign: Cell::new(false),
            out: RefCell::default(),
            popups_changed: Signal::default(),
            changed: Signal::default(),
        });

        if cfg.enabled {
            crate::util::spawn(serve(Rc::downgrade(&notifications)));
        }

        notifications
    }

    /// The notifications to show as popups, oldest first.
    pub fn popups(&self) -> Vec<Rc<Note>> {
        self.popups.borrow().clone()
    }

    /// The notifications received earlier, newest first.
    pub fn history(&self) -> Vec<Rc<Note>> {
        self.history.borrow().iter().cloned().collect()
    }

    /// Whether another program shows the session's notifications.
    pub fn is_foreign(&self) -> bool {
        self.foreign.get()
    }

    /// The bus name is ours (now): notifications arrive here.
    fn took_over(&self) {
        if self.foreign.replace(false) {
            log::info!("notifications: the other notification service is gone; taking over");
            self.changed.emit();
        }
    }

    pub fn dnd(&self) -> bool {
        self.dnd.get()
    }

    /// Turn do-not-disturb on or off. While it is on only critical
    /// notifications get a popup; the others go to the history alone.
    pub fn set_dnd(&self, on: bool) {
        if self.dnd.replace(on) != on {
            self.changed.emit();
        }
    }

    /// Queue a signal for the applications.
    fn tell(&self, signal: Outgoing) {
        if let Some(out) = &*self.out.borrow() {
            // The channel is unbounded and its receiver lives as long as
            // the bus connection, so this only fails once that is gone.
            let _ = out.try_send(signal);
        }
    }

    /// Take in a notification an application sent.
    fn receive(self: &Rc<Self>, incoming: Incoming) {
        let stamp = incoming.stamp;
        let note = Rc::new(Note::new(incoming, self.cfg.timeout));
        let keep = self.cfg.history as usize;

        if !note.transient && keep > 0 {
            let mut history = self.history.borrow_mut();

            // An update of a notification takes the place of the original.
            history.retain(|n| n.id != note.id);

            history.push_front(note.clone());
            history.truncate(keep);
        }

        let show = note.critical || !self.dnd.get();

        // Ids of notifications that will have no popup (any more). Their
        // applications are told, so that none waits for an answer forever.
        let mut pushed_out = Vec::new();

        if !show {
            pushed_out.push(note.id);
        }

        {
            let mut popups = self.popups.borrow_mut();
            let replaced = popups.iter().position(|n| n.id == note.id);

            match (show, replaced) {
                (true, Some(i)) => popups[i] = note.clone(),
                (true, None) => popups.push(note.clone()),
                (false, Some(i)) => drop(popups.remove(i)),
                (false, None) => {}
            }

            // Make room by letting the oldest ones go early.
            while popups.len() > self.cfg.max_visible as usize {
                pushed_out.push(popups.remove(0).id);
            }
        }

        for id in pushed_out {
            self.tell(Outgoing::Closed(id, EXPIRED));
        }

        if let (true, Some(stays)) = (show, note.stays) {
            let weak = Rc::downgrade(self);
            let id = note.id;

            glib::timeout_add_local_once(stays, move || {
                if let Some(notifications) = weak.upgrade() {
                    notifications.expire(id, stamp);
                }
            });
        }

        self.popups_changed.emit();
        self.changed.emit();
    }

    /// Note who sent the notification with this stamp, if it is still
    /// around: what a click on it looks for a window by.
    fn set_sender(&self, stamp: u64, pids: Vec<i32>) {
        let popups = self.popups.borrow();
        let history = self.history.borrow();

        // One that is in both lists is the same note in both.
        let note = popups
            .iter()
            .chain(history.iter())
            .find(|n| n.stamp == stamp);

        if let Some(note) = note {
            *note.pids.borrow_mut() = pids;
        }
    }

    /// The time of a popup is up. Does nothing if the notification was
    /// replaced by a newer one meanwhile, which has a timer of its own.
    fn expire(&self, id: u32, stamp: u64) {
        let current = self
            .popups
            .borrow()
            .iter()
            .any(|n| n.id == id && n.stamp == stamp);

        if current {
            self.close(id, EXPIRED);
        }
    }

    /// Take a popup down and tell its application why. The notification
    /// stays in the history.
    fn close(&self, id: u32, reason: u32) {
        let index = self.popups.borrow().iter().position(|n| n.id == id);

        let Some(index) = index else {
            return;
        };

        self.popups.borrow_mut().remove(index);
        self.tell(Outgoing::Closed(id, reason));
        self.popups_changed.emit();
    }

    /// The user closed a popup.
    pub fn dismiss(&self, id: u32) {
        self.close(id, DISMISSED);
    }

    /// The user chose an action of a popup (a button, or the notification
    /// itself for the default action), which also closes it.
    pub fn invoke(&self, id: u32, key: &str) {
        self.tell(Outgoing::Action(id, key.to_string()));
        self.close(id, DISMISSED);
    }

    /// The user clicked a popup itself.
    pub fn activate(&self, note: &Note) {
        if note.default_action {
            self.invoke(note.id, DEFAULT_ACTION);
        } else {
            self.dismiss(note.id);
        }
    }

    /// The user clicked an entry of the history, which counts as a click
    /// on its popup if that is still up. Later the application has been
    /// told that the notification is gone, and no longer listens.
    pub fn revisit(&self, note: &Note) {
        let up = self.popups.borrow().iter().any(|n| n.stamp == note.stamp);

        if up {
            self.activate(note);
        }
    }

    /// Remove one notification from the history.
    pub fn forget(&self, id: u32) {
        self.history.borrow_mut().retain(|n| n.id != id);
        self.changed.emit();
    }

    /// Empty the history.
    pub fn clear_history(&self) {
        self.history.borrow_mut().clear();
        self.changed.emit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parents() {
        assert_eq!(parent_in_stat("42 (a) b) c) S 7 42 42 0"), Some(7));
        assert_eq!(parent_in_stat("42 (sh) R 1 1"), Some(1));
        assert_eq!(parent_in_stat("garbage"), None);
    }

    #[test]
    fn markup() {
        let cases = [
            ("plain text", "plain text"),
            ("a < b && c > d", "a &lt; b &amp;&amp; c &gt; d"),
            ("<b>bold</b> <I>it</I>", "<b>bold</b> <i>it</i>"),
            (
                "Tom &amp; Jerry &#8212; &x;",
                "Tom &amp; Jerry &#8212; &amp;x;",
            ),
            ("see <a href=\"http://x.y/?a=1\">here</a>", "see here"),
            ("one<br/>two<img src=\"x\" alt=\"y\"/>", "one\ntwo"),
            ("<script>x</script>", "&lt;script&gt;x&lt;/script&gt;"),
            ("<b onclick=\"x\">y", "&lt;b onclick=\"x\"&gt;y"),
            ("über <3 ñ", "über &lt;3 ñ"),
            ("1 <b and c> 2", "1 &lt;b and c&gt; 2"),
        ];

        for (body, markup) in cases {
            assert_eq!(sanitize_markup(body), markup, "body {body:?}");
        }
    }

    #[test]
    fn bodies() {
        assert_eq!(body_markup("<b>ok</b> & fine"), "<b>ok</b> &amp; fine");

        // Markup that does not add up is shown as it was written.
        assert_eq!(body_markup("<b>never closed"), "&lt;b&gt;never closed");
    }

    #[test]
    fn cuts() {
        assert_eq!(cut("añb", 2), "añ");
        assert_eq!(cut("ab", 5), "ab");
        assert_eq!(cut("", 0), "");
    }

    #[test]
    fn images() {
        // 2x2 RGB with two bytes of padding per row, the last row without.
        let data = [1, 2, 3, 4, 5, 6, 0, 0, 7, 8, 9, 10, 11, 12];
        let image = RawImage::checked(2, 2, 8, false, 8, 3, &data).unwrap();
        assert_eq!(image.data, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        assert_eq!(RawImage::checked(2, 2, 8, false, 8, 3, &data[..13]), None);
        assert_eq!(RawImage::checked(2, 2, 8, true, 8, 3, &data), None);
        assert_eq!(RawImage::checked(2, 2, 5, false, 8, 3, &data), None);
        assert_eq!(RawImage::checked(0, 2, 8, false, 8, 3, &data), None);
        assert_eq!(RawImage::checked(2, 2, -8, false, 8, 3, &data), None);
        assert_eq!(RawImage::checked(2, 2, 8, false, 16, 3, &data), None);
        assert_eq!(
            RawImage::checked(MAX_IMAGE + 1, 1, 8, true, 8, 4, &data),
            None
        );
    }
}
