//! The session's polkit authentication agent: registering with the polkit
//! daemon, the requests it sends, and the conversation with polkit's own
//! helper, which is what checks the password. The dialog is in
//! polkit_view.rs.

use crate::dbus::{self, Props};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::CStr;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use zbus::zvariant::{OwnedObjectPath, Value};
use zbus::Connection;

const AUTHORITY: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY_PATH: &str = "/org/freedesktop/PolicyKit1/Authority";
const AUTHORITY_IFACE: &str = "org.freedesktop.PolicyKit1.Authority";

/// Where the agent object of the panel is on the bus.
const AGENT_PATH: &str = "/org/glue/PolicyKit1/AuthenticationAgent";

const LOGIND: &str = "org.freedesktop.login1";

/// Socket of the helper on systems that start it through systemd, which
/// have no setuid helper.
const HELPER_SOCKET: &str = "/run/polkit/agent-helper.socket";

/// Where distributions install the setuid helper.
const HELPERS: [&str; 6] = [
    "/run/wrappers/bin/polkit-agent-helper-1",
    "/usr/lib/polkit-1/polkit-agent-helper-1",
    "/usr/libexec/polkit-agent-helper-1",
    "/usr/libexec/polkit-1/polkit-agent-helper-1",
    "/usr/lib/polkit-agent-helper-1",
    "/usr/lib/policykit-1/polkit-agent-helper-1",
];

/// A user that may authenticate for a request.
#[derive(Debug, Clone, PartialEq)]
pub struct User {
    pub name: String,
}

/// The login name of a user, if there is such a user.
fn user_name(uid: u32) -> Option<String> {
    let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut strings = [0 as libc::c_char; 16 * 1024];
    let mut found = std::ptr::null_mut();

    // SAFETY: every pointer is to a live local of the size that is passed
    // along, and the function writes nowhere else.
    let status = unsafe {
        libc::getpwuid_r(
            uid,
            entry.as_mut_ptr(),
            strings.as_mut_ptr(),
            strings.len(),
            &mut found,
        )
    };

    if status != 0 || found.is_null() {
        return None;
    }

    // SAFETY: the call succeeded, so `found` points to `entry`, filled in,
    // and its name is a NUL-terminated string inside `strings`; both are
    // still alive here.
    let name = unsafe { CStr::from_ptr((*found).pw_name) };

    name.to_str().ok().map(String::from)
}

/// How a request ended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Outcome {
    /// The helper accepted the password and told polkit so.
    Authenticated,
    /// The user, or the program that asked, gave up.
    Cancelled,
}

/// A program needs the user to authenticate. Plain data, as it is handed
/// from the D-Bus thread to the main loop.
pub struct Request {
    /// Names the request towards polkit and its helper.
    pub cookie: String,
    /// The polkit action, like `org.freedesktop.policykit.exec`.
    pub action: String,
    /// What polkit wants the user to be told.
    pub message: String,
    /// The users whose password will do. Never empty.
    pub users: Vec<User>,
    reply: async_channel::Sender<Outcome>,
}

impl Request {
    /// Tell polkit how the request ended. A request that is dropped without
    /// this counts as failed.
    pub fn finish(&self, outcome: Outcome) {
        // Only fails when the call is gone already, as on a second answer.
        let _ = self.reply.try_send(outcome);
    }
}

pub enum Event {
    Begin(Request),
    /// The request with this cookie is no longer wanted.
    Cancel(String),
}

/// Errors of the agent as polkit knows them. It tells a dismissed request
/// from a failed one by the name.
#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.PolicyKit1.Error")]
enum AgentError {
    Failed(String),
    Cancelled(String),
}

/// The D-Bus object. Its methods run on the bus connection's own thread and
/// only pass things on to the main loop.
struct Agent {
    tx: async_channel::Sender<Event>,
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl Agent {
    /// Called by polkit; the answer is due when the user is done, however
    /// long that takes. Calls are served side by side, so a cancellation
    /// gets through meanwhile.
    async fn begin_authentication(
        &self,
        action_id: String,
        message: String,
        _icon_name: String,
        _details: HashMap<String, String>,
        cookie: String,
        identities: Vec<(String, Props)>,
    ) -> Result<(), AgentError> {
        // Groups are of no use here: the helper checks one user's password.
        let mut users: Vec<User> = identities
            .iter()
            .filter(|(kind, _)| kind == "unix-user")
            .filter_map(|(_, details)| dbus::p_u32(details, "uid"))
            .filter_map(user_name)
            .map(|name| User { name })
            .collect();

        users.dedup();

        if users.is_empty() {
            return Err(AgentError::Failed("no user to authenticate as".into()));
        }

        let (reply, answer) = async_channel::bounded(1);

        let request = Request {
            cookie,
            action: action_id,
            message,
            users,
            reply,
        };

        if self.tx.send(Event::Begin(request)).await.is_err() {
            return Err(AgentError::Failed("the agent is shutting down".into()));
        }

        match answer.recv().await {
            Ok(Outcome::Authenticated) => Ok(()),
            Ok(Outcome::Cancelled) => Err(AgentError::Cancelled("dismissed".into())),
            Err(_) => Err(AgentError::Failed("the request was dropped".into())),
        }
    }

    async fn cancel_authentication(&self, cookie: String) {
        let _ = self.tx.send(Event::Cancel(cookie)).await;
    }
}

/// The id of the login session the panel runs in.
async fn session_id(conn: &Connection) -> Option<String> {
    if let Some(id) = std::env::var("XDG_SESSION_ID")
        .ok()
        .filter(|id| !id.is_empty())
    {
        return Some(id);
    }

    let session: OwnedObjectPath = dbus::call(
        conn,
        LOGIND,
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        "GetSessionByPID",
        &(std::process::id(),),
    )
    .await
    .ok()?;

    let id = dbus::get(
        conn,
        LOGIND,
        session.as_str(),
        "org.freedesktop.login1.Session",
        "Id",
    )
    .await
    .ok()?;

    match dbus::unwrap_variant(&id) {
        Value::Str(id) => Some(id.to_string()),
        _ => None,
    }
}

/// Tell polkit that the panel answers the authentication requests of this
/// session.
async fn register(conn: &Connection) {
    let Some(session) = session_id(conn).await else {
        log::warn!("polkit: not in a login session, so there will be no password prompts");
        return;
    };

    let subject = (
        "unix-session",
        HashMap::from([("session-id", Value::from(session))]),
    );

    // The language polkit words its messages in.
    let locale = std::env::var("LANG").unwrap_or_else(|_| "en_US.UTF-8".into());

    let registered: zbus::Result<()> = dbus::call(
        conn,
        AUTHORITY,
        AUTHORITY_PATH,
        AUTHORITY_IFACE,
        "RegisterAuthenticationAgent",
        &(subject, locale, AGENT_PATH),
    )
    .await;

    // Most likely another agent is running; it keeps the job then.
    match registered {
        Ok(()) => log::info!("polkit: registered as the authentication agent"),
        Err(e) => log::warn!("polkit: cannot register: {}", dbus::error_text(&e)),
    }
}

/// Register again whenever the polkit daemon (re)starts, as it forgets its
/// agents when it exits. Returns once the bus connection is gone.
async fn follow_daemon(conn: Connection) {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(dbus::DBUS)
        .and_then(|rule| rule.interface(dbus::DBUS))
        .and_then(|rule| rule.member("NameOwnerChanged"))
        .and_then(|rule| rule.arg(0, AUTHORITY))
        .map(|rule| rule.build());

    let stream = match rule {
        Ok(rule) => zbus::MessageStream::for_match_rule(rule, &conn, Some(8)).await,
        Err(e) => Err(e),
    };

    let stream = match stream {
        Ok(stream) => stream,
        Err(e) => {
            log::warn!("polkit: cannot watch the polkit daemon: {e}");
            return;
        }
    };

    let mut pending = std::pin::pin!(stream);

    while let Some(msg) = futures_util::StreamExt::next(&mut pending).await {
        // Registering while it is stopped would only start it again.
        let started = msg
            .ok()
            .and_then(|msg| dbus::owner_change(&msg))
            .is_some_and(|(_, _, owner)| !owner.is_empty());

        if started {
            register(&conn).await;
        }
    }
}

/// Become the session's authentication agent and hand what polkit asks for
/// to `handler`.
async fn serve(handler: impl Fn(Event) + 'static) {
    let conn = match Connection::system().await {
        Ok(conn) => conn,
        Err(e) => {
            log::warn!("polkit: no system bus: {e}");
            return;
        }
    };

    let (tx, rx) = async_channel::unbounded();

    if let Err(e) = conn.object_server().at(AGENT_PATH, Agent { tx }).await {
        log::warn!("polkit: cannot set up the agent: {e}");
        return;
    }

    register(&conn).await;
    crate::util::spawn(follow_daemon(conn.clone()));

    while let Ok(event) = rx.recv().await {
        handler(event);
    }
}

/// Start the agent. `handler` runs on the main loop, for every request and
/// cancellation, for as long as the panel runs.
pub fn start(handler: impl Fn(Event) + 'static) {
    crate::util::spawn(serve(handler));
}

/// Something the helper says while it checks who the user is.
#[derive(Debug, PartialEq)]
pub enum HelperEvent {
    /// It wants an answer, usually the password. `echo` is whether the
    /// answer may be shown while it is typed.
    Prompt {
        text: String,
        echo: bool,
    },
    Info(String),
    Error(String),
    /// It is finished: whether the user is who they say.
    Done(bool),
}

/// Undo the escaping of the helper's lines (that of `g_strescape`): `\n`
/// and the like, and bytes outside ASCII as up to three octal digits.
fn unescape(line: &str) -> String {
    let mut out = Vec::with_capacity(line.len());
    let mut bytes = line.bytes().peekable();

    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            out.push(byte);
            continue;
        }

        match bytes.next() {
            Some(b'b') => out.push(0x08),
            Some(b'f') => out.push(0x0c),
            Some(b'n') => out.push(b'\n'),
            Some(b'r') => out.push(b'\r'),
            Some(b't') => out.push(b'\t'),
            Some(b'v') => out.push(0x0b),
            Some(first @ b'0'..=b'7') => {
                let mut value = u32::from(first - b'0');

                for _ in 0..2 {
                    match bytes.next_if(|b| (b'0'..=b'7').contains(b)) {
                        Some(digit) => value = value * 8 + u32::from(digit - b'0'),
                        None => break,
                    }
                }

                // Three digits can say more than a byte holds.
                out.push(value as u8);
            }
            // A backslash or a quote, written with a backslash before it.
            Some(other) => out.push(other),
            None => {}
        }
    }

    String::from_utf8_lossy(&out).into_owned()
}

/// What a line of the helper means; `None` for one that is not part of the
/// protocol.
fn parse(line: &str) -> Option<HelperEvent> {
    let line = unescape(line);
    let said = |keyword: &str| {
        line.strip_prefix(keyword)
            .map(|text| text.trim().to_string())
    };

    if let Some(text) = said("PAM_PROMPT_ECHO_OFF") {
        Some(HelperEvent::Prompt { text, echo: false })
    } else if let Some(text) = said("PAM_PROMPT_ECHO_ON") {
        Some(HelperEvent::Prompt { text, echo: true })
    } else if let Some(text) = said("PAM_ERROR_MSG") {
        Some(HelperEvent::Error(text))
    } else if let Some(text) = said("PAM_TEXT_INFO") {
        Some(HelperEvent::Info(text))
    } else if line.starts_with("SUCCESS") {
        Some(HelperEvent::Done(true))
    } else if line.starts_with("FAILURE") {
        Some(HelperEvent::Done(false))
    } else {
        None
    }
}

/// How a helper is reached, which is also how it is stopped.
enum Link {
    /// Started by systemd for the connection to its socket.
    Socket(UnixStream),
    /// The setuid program, started here. Shared with the thread that reads
    /// its output and collects it when it exits.
    Child(Arc<Mutex<Child>>),
}

/// Both directions of a helper: where the answers go and where its lines
/// come from.
type Pipes = (Box<dyn Write>, Box<dyn Read + Send>, Link);

/// Reach a helper for `user`: through the socket where there is one, by
/// starting the setuid program otherwise.
fn connect(user: &str) -> io::Result<Pipes> {
    // A socket that does not answer is no reason to give up on a setuid
    // helper that may be there as well.
    let socket = UnixStream::connect(HELPER_SOCKET).and_then(|mut stream| {
        // Here the user is not an argument but the first line.
        stream.write_all(format!("{user}\n").as_bytes())?;

        let output = stream.try_clone()?;
        let input = stream.try_clone()?;
        Ok((input, output, stream))
    });

    match socket {
        Ok((input, output, stream)) => {
            return Ok((Box::new(input), Box::new(output), Link::Socket(stream)));
        }
        Err(e) if Path::new(HELPER_SOCKET).exists() => {
            log::warn!("polkit: cannot use {HELPER_SOCKET}: {e}");
        }
        Err(_) => {}
    }

    let program = HELPERS
        .iter()
        .find(|path| Path::new(path).exists())
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "polkit-agent-helper-1 not found")
        })?;

    let mut child = Command::new(program)
        .arg(user)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;

    let pipes = child.stdin.take().zip(child.stdout.take());
    let link = Link::Child(Arc::new(Mutex::new(child)));

    match pipes {
        Some((input, output)) => Ok((Box::new(input), Box::new(output), link)),
        None => Err(io::Error::other("the helper has no pipes")),
    }
}

/// Send the lines of a helper to the main loop until it has no more, then
/// collect the helper if it is a process started here.
fn forward_lines(
    output: Box<dyn Read + Send>,
    child: Option<Arc<Mutex<Child>>>,
    tx: async_channel::Sender<String>,
) {
    for line in BufReader::new(output).lines() {
        let Ok(line) = line else {
            break;
        };

        if tx.send_blocking(line).is_err() {
            break;
        }
    }

    // Tell the main loop that this is the end before waiting for the
    // process, which takes its time to exit.
    drop(tx);

    if let Some(child) = child {
        if let Ok(mut child) = child.lock() {
            let _ = child.wait();
        }
    }
}

/// One attempt to authenticate a user: a running helper of polkit, which
/// asks for the password, checks it and tells polkit the result itself. It
/// is stopped when this is dropped.
pub struct Helper {
    input: RefCell<Box<dyn Write>>,
    link: Link,
    /// Cleared when this is dropped, after which no event is delivered.
    alive: Rc<Cell<bool>>,
}

impl Helper {
    /// Start authenticating `user` for the request `cookie` stands for.
    /// `on_event` is called on the main loop, the last time with `Done`.
    pub fn start(
        user: &str,
        cookie: &str,
        on_event: impl Fn(HelperEvent) + 'static,
    ) -> io::Result<Helper> {
        let (input, output, link) = connect(user)?;

        let child = match &link {
            Link::Child(child) => Some(child.clone()),
            Link::Socket(_) => None,
        };

        let (tx, rx) = async_channel::unbounded();
        let alive = Rc::new(Cell::new(true));

        // From here on a failure drops the helper, which stops the process.
        let helper = Helper {
            input: RefCell::new(input),
            link,
            alive: alive.clone(),
        };

        // Started before anything else can fail: it is also what collects
        // the process once that has exited.
        std::thread::Builder::new()
            .name("polkit-helper".into())
            .spawn(move || forward_lines(output, child, tx))?;

        // On its input and not as an argument, where others could see it.
        let sent = helper
            .input
            .borrow_mut()
            .write_all(format!("{cookie}\n").as_bytes());

        sent?;

        crate::util::spawn(async move {
            while let Ok(line) = rx.recv().await {
                if !alive.get() {
                    return;
                }

                match parse(&line) {
                    // The handler may drop the helper, and this with it.
                    Some(HelperEvent::Done(ok)) => return on_event(HelperEvent::Done(ok)),
                    Some(event) => on_event(event),
                    None => {
                        log::warn!("polkit: the helper said something unexpected");
                        break;
                    }
                }
            }

            // It went away without a verdict.
            if alive.get() {
                on_event(HelperEvent::Done(false));
            }
        });

        Ok(helper)
    }

    /// Answer the helper's prompt.
    pub fn respond(&self, answer: &str) {
        let mut line = Vec::with_capacity(answer.len() + 1);
        line.extend_from_slice(answer.as_bytes());
        line.push(b'\n');

        // A helper that is gone shows as the end of its output.
        if let Err(e) = self.input.borrow_mut().write_all(&line) {
            log::debug!("polkit: cannot answer the helper: {e}");
        }

        // Do not leave the password lying around in freed memory. The
        // black_box keeps the compiler from dropping the "useless" write.
        line.fill(0);
        std::hint::black_box(&line);
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.alive.set(false);

        match &self.link {
            Link::Socket(stream) => {
                let _ = stream.shutdown(Shutdown::Both);
            }
            // When the lock is taken the reading thread is collecting the
            // process already. Should the signal not be allowed, the helper
            // still ends: its input closes when this is gone.
            Link::Child(child) => {
                if let Ok(mut child) = child.try_lock() {
                    let _ = child.kill();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescapes() {
        assert_eq!(unescape("plain"), "plain");
        assert_eq!(unescape(r"a\tb\\c\042d"), "a\tb\\c\"d");
        assert_eq!(unescape(r"Contrase\303\261a: "), "Contraseña: ");
        assert_eq!(unescape(r"\0"), "\0");
        assert_eq!(unescape("end\\"), "end");
    }

    #[test]
    fn helper_lines() {
        let prompt = |text: &str, echo| {
            Some(HelperEvent::Prompt {
                text: text.into(),
                echo,
            })
        };

        assert_eq!(
            parse("PAM_PROMPT_ECHO_OFF Password: "),
            prompt("Password:", false)
        );
        assert_eq!(parse("PAM_PROMPT_ECHO_ON Code:"), prompt("Code:", true));
        assert_eq!(parse("PAM_PROMPT_ECHO_OFF"), prompt("", false));
        assert_eq!(
            parse(r"PAM_ERROR_MSG Sorry,\ntry again"),
            Some(HelperEvent::Error("Sorry,\ntry again".into()))
        );
        assert_eq!(
            parse("PAM_TEXT_INFO hi"),
            Some(HelperEvent::Info("hi".into()))
        );
        assert_eq!(parse("SUCCESS"), Some(HelperEvent::Done(true)));
        assert_eq!(parse("FAILURE"), Some(HelperEvent::Done(false)));
        assert_eq!(parse("garbage"), None);
    }
}
