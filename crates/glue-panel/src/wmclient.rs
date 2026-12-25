//! Connection to gluewm: a subscription for state, plus one-shot actions.

use crate::util::Signal;
use glue_common::ipc::{self, OutputState, Reply, Request, State};
use glue_common::rules::Rule;
use gtk::gdk;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::time::Duration;

/// How long an action may take to send and to be answered.
const ACTION_TIMEOUT: Duration = Duration::from_millis(300);

pub struct WmClient {
    state: RefCell<Rc<State>>,
    connected: Cell<bool>,
    pub changed: Signal,
    /// The `launcher` action ran: the launcher is to show, or to go.
    pub launcher: Signal,
    /// The `clipboard` action ran: same for the clipboard history.
    pub clipboard: Signal,
    /// A layer surface took the keyboard for itself: popups are to close.
    pub dismiss: Signal,
    /// The menu of a window was asked for; `take_menu_request` says which.
    pub window_menu: Signal,
    /// The window whose menu was asked for last, and where on screen.
    menu_request: Cell<Option<(u64, i32, i32)>>,
}

/// What the connection to gluewm brings.
enum Update {
    State(State),
    Launcher,
    Clipboard,
    Dismiss,
    WindowMenu(u64, i32, i32),
    /// The connection is gone.
    Lost,
}

/// Connector name ("eDP-1") of a monitor, which is how gluewm's outputs are
/// told apart.
pub fn connector_of(monitor: &gdk::Monitor) -> Option<String> {
    monitor.connector().map(|c| c.to_string())
}

/// The output a monitor's widgets follow: the one with that connector name,
/// or the first one while a name is not known, here or in gluewm. A monitor
/// that gluewm has under no name (not yet, or no more) follows none, so
/// that it never shows what is on another one.
pub fn output_of<'a>(state: &'a State, connector: &Option<String>) -> Option<&'a OutputState> {
    let named = |o: &&OutputState| connector.is_some() && o.name == *connector;
    let unknown = connector.is_none() || state.outputs.iter().any(|o| o.name.is_none());

    state
        .outputs
        .iter()
        .find(named)
        .or_else(|| state.outputs.first().filter(|_| unknown))
}

/// The gdk monitor of one of gluewm's outputs.
pub fn monitor_of(output: &OutputState) -> Option<gdk::Monitor> {
    let name = output.name.as_deref()?;
    let monitors = gdk::Display::default()?.monitors();

    (0..monitors.n_items())
        .filter_map(|i| monitors.item(i).and_downcast::<gdk::Monitor>())
        .find(|m| connector_of(m).as_deref() == Some(name))
}

/// The gdk monitor of the output gluewm's keyboard actions go to.
pub fn focused_monitor(wm: &WmClient) -> Option<gdk::Monitor> {
    let state = wm.state();
    monitor_of(state.outputs.iter().find(|o| o.active)?)
}

/// Forward what gluewm announces, and tell whenever the connection to it is
/// lost, reconnecting for as long as the receiver exists.
fn subscription_thread(tx: async_channel::Sender<Update>) {
    loop {
        if let Ok(mut stream) = UnixStream::connect(ipc::socket_path()) {
            let subscribed =
                ipc::to_line(&Request::Subscribe).is_ok_and(|line| stream.write_all(&line).is_ok());

            if subscribed {
                for line in BufReader::new(stream).lines() {
                    let Ok(line) = line else { break };

                    let update = match serde_json::from_str::<Reply>(&line) {
                        Ok(Reply::State(state)) => Update::State(state),
                        Ok(Reply::Launcher) => Update::Launcher,
                        Ok(Reply::Clipboard) => Update::Clipboard,
                        Ok(Reply::Dismiss) => Update::Dismiss,
                        Ok(Reply::WindowMenu { window, x, y }) => Update::WindowMenu(window, x, y),
                        _ => continue,
                    };

                    if tx.send_blocking(update).is_err() {
                        return;
                    }
                }
            }

            if tx.send_blocking(Update::Lost).is_err() {
                return;
            }
        }

        // gluewm is not there (yet, or it is restarting): keep trying.
        std::thread::sleep(Duration::from_millis(500));
    }
}

impl WmClient {
    pub fn new() -> Rc<WmClient> {
        let client = Rc::new(WmClient {
            state: RefCell::new(Rc::new(State::default())),
            connected: Cell::new(false),
            changed: Signal::default(),
            launcher: Signal::default(),
            clipboard: Signal::default(),
            dismiss: Signal::default(),
            window_menu: Signal::default(),
            menu_request: Cell::new(None),
        });

        let (tx, rx) = async_channel::unbounded();

        let _ = std::thread::Builder::new()
            .name("wm-ipc".into())
            .spawn(move || subscription_thread(tx));

        let weak = Rc::downgrade(&client);

        crate::util::spawn(async move {
            while let Ok(update) = rx.recv().await {
                let Some(client) = weak.upgrade() else { break };

                match update {
                    Update::State(state) => {
                        client.connected.set(true);
                        *client.state.borrow_mut() = Rc::new(state);
                    }
                    Update::Lost => client.connected.set(false),
                    Update::Launcher => {
                        client.launcher.emit();
                        continue;
                    }
                    Update::Clipboard => {
                        client.clipboard.emit();
                        continue;
                    }
                    Update::Dismiss => {
                        client.dismiss.emit();
                        continue;
                    }
                    Update::WindowMenu(window, x, y) => {
                        client.menu_request.set(Some((window, x, y)));
                        client.window_menu.emit();
                        continue;
                    }
                }

                client.changed.emit();
            }
        });

        client
    }

    pub fn state(&self) -> Rc<State> {
        self.state.borrow().clone()
    }

    pub fn connected(&self) -> bool {
        self.connected.get()
    }

    /// The window whose menu was asked for and where on screen, once.
    pub fn take_menu_request(&self) -> Option<(u64, i32, i32)> {
        self.menu_request.take()
    }

    /// Ask gluewm something and wait for its answer. The round trip over
    /// the local socket takes well under a millisecond, so this is done
    /// synchronously. `what` names the request in the log.
    fn request(&self, request: &Request, what: &str) -> Option<Reply> {
        let result = (|| -> std::io::Result<Option<Reply>> {
            let mut stream = UnixStream::connect(ipc::socket_path())?;
            stream.set_write_timeout(Some(ACTION_TIMEOUT))?;
            stream.set_read_timeout(Some(ACTION_TIMEOUT))?;
            stream.write_all(&ipc::to_line(request)?)?;
            let mut reply = String::new();
            BufReader::new(stream).read_line(&mut reply)?;
            Ok(serde_json::from_str::<Reply>(&reply).ok())
        })();

        match result {
            Ok(Some(Reply::Error { message })) => {
                log::warn!("gluewm rejected {what}: {message}");
                None
            }
            Ok(reply) => reply,
            Err(e) => {
                log::warn!("cannot send {what} to gluewm: {e}");
                None
            }
        }
    }

    /// Run an action in gluewm.
    pub fn action(&self, action: &str, window: Option<u64>) {
        let request = Request::Action {
            action: action.to_string(),
            window,
        };

        self.request(&request, &format!("{action:?}"));
    }

    /// The rule for all windows of an application, one that sets nothing
    /// when there is none; `None` when gluewm does not answer.
    pub fn rule_for_app(&self, app_id: &str) -> Option<Rule> {
        let Reply::Rules { rules } = self.request(&Request::Rules, "the rules request")? else {
            return None;
        };

        let rule = rules
            .into_iter()
            .find(|r| r.app_id == app_id && r.title.is_none());

        Some(rule.unwrap_or_else(|| Rule::for_app(app_id)))
    }

    /// Put a window rule in the place of the one for the same windows; one
    /// that sets nothing removes it.
    pub fn set_rule(&self, rule: Rule) {
        self.request(&Request::SetRule { rule }, "a window rule");
    }
}
