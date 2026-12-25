//! Idle time as the compositor counts it: a thread with a Wayland
//! connection of its own that asks to be told (ext-idle-notify-v1) when
//! nobody has touched the machine for a while, and turns the screens off and
//! on (wlr-output-power-management-v1).
//!
//! The compositor does the counting, and it stops while a window that is
//! shown holds an idle inhibitor (a video player, say): nothing here has to
//! know about those.

use crate::wayland_loop::{turn, Turn};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use wayland_client::globals::{registry_queue_init, GlobalList, GlobalListContents};
use wayland_client::protocol::{wl_output::WlOutput, wl_registry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};
use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1,
    zwlr_output_power_v1::{Mode, ZwlrOutputPowerV1},
};

/// How long nobody has to touch the machine for each thing to happen, in
/// milliseconds; 0 for never.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Timeouts {
    pub lock: u32,
    pub screen_off: u32,
}

/// Tells the watching thread what to wait for.
pub struct Setter {
    timeouts: mpsc::Sender<Timeouts>,
    /// A byte written here wakes the thread up.
    wake: UnixStream,
}

impl Setter {
    /// Wait for these from now on: the idle time counts from this moment.
    /// Screens that were off come back on. Nothing happens when the thread
    /// is gone (no compositor support).
    pub fn set(&self, timeouts: Timeouts) {
        if self.timeouts.send(timeouts).is_ok() {
            // A full socket means it is about to wake up anyway.
            let _ = (&self.wake).write(&[1]);
        }
    }
}

/// Start watching. Nothing is waited for until the first [`Setter::set`].
/// A message arrives on `lock` whenever it is time to lock the screen; the
/// screens are turned off and on from the thread itself.
pub fn start(lock: async_channel::Sender<()>) -> std::io::Result<Setter> {
    let (wake, woken) = UnixStream::pair()?;
    wake.set_nonblocking(true)?;
    woken.set_nonblocking(true)?;
    let (timeouts, to_set) = mpsc::channel();

    std::thread::Builder::new()
        .name("idle".into())
        .spawn(move || {
            if let Err(e) = run(lock, to_set, woken) {
                log::warn!("idle: {e}");
            }
        })?;

    Ok(Setter { timeouts, wake })
}

/// What an idle notification stands for.
#[derive(Debug, Clone, Copy)]
enum Stage {
    Lock,
    ScreenOff,
}

/// What the thread keeps between events.
struct Watch {
    lock: async_channel::Sender<()>,
    globals: GlobalList,
    handle: QueueHandle<Watch>,
    notifier: ExtIdleNotifierV1,
    seat: WlSeat,
    /// Missing when the compositor cannot turn screens off for us.
    power: Option<ZwlrOutputPowerManagerV1>,
    /// The notifications of the timeouts that are waited for.
    notifications: Vec<ExtIdleNotificationV1>,
    /// The screens were turned off here and not back on yet.
    screens_off: bool,
    /// The receiver of `lock` is gone: time to stop.
    done: bool,
}

/// The thread: wait for what arrives on `to_set`, until the connection or
/// the main loop is gone.
fn run(
    lock: async_channel::Sender<()>,
    to_set: mpsc::Receiver<Timeouts>,
    mut woken: UnixStream,
) -> Result<(), String> {
    let connection =
        Connection::connect_to_env().map_err(|e| format!("no Wayland connection: {e}"))?;

    let (globals, mut queue): (_, EventQueue<Watch>) =
        registry_queue_init(&connection).map_err(|e| format!("no Wayland globals: {e}"))?;

    let handle = queue.handle();

    let notifier: ExtIdleNotifierV1 = globals
        .bind(&handle, 1..=1, ())
        .map_err(|e| format!("the compositor has no ext-idle-notify-v1: {e}"))?;

    let seat: WlSeat = globals
        .bind(&handle, 1..=1, ())
        .map_err(|e| format!("no seat: {e}"))?;

    let power: Option<ZwlrOutputPowerManagerV1> = match globals.bind(&handle, 1..=1, ()) {
        Ok(power) => Some(power),
        Err(e) => {
            log::warn!("idle: the compositor cannot turn the screens off for us: {e}");
            None
        }
    };

    let mut watch = Watch {
        lock,
        globals,
        handle,
        notifier,
        seat,
        power,
        notifications: Vec::new(),
        screens_off: false,
        done: false,
    };

    // A panel that died with the screens off would have left them so, with
    // nothing that turns them on again.
    watch.set_screens(true);

    while !watch.done {
        match turn(&mut queue, &mut watch, &mut woken)? {
            Turn::Events => {}
            Turn::Closed => break,
            Turn::Woken => {
                // Only the last word counts.
                if let Some(timeouts) = to_set.try_iter().last() {
                    watch.wait_for(timeouts);
                }
            }
        }
    }

    Ok(())
}

impl Watch {
    /// Forget what was waited for and wait for `timeouts`, counting from now.
    fn wait_for(&mut self, timeouts: Timeouts) {
        for notification in self.notifications.drain(..) {
            notification.destroy();
        }

        // Only a notification tells of the activity that screens are turned
        // back on for, and the one that would have is gone.
        if self.screens_off {
            self.set_screens(true);
        }

        let stages = [
            (Stage::Lock, timeouts.lock),
            (Stage::ScreenOff, timeouts.screen_off),
        ];

        for (stage, timeout) in stages {
            if timeout == 0 {
                continue;
            }

            let notification =
                self.notifier
                    .get_idle_notification(timeout, &self.seat, &self.handle, stage);

            self.notifications.push(notification);
        }
    }

    /// Turn every screen on or off. They stay part of the desktop either
    /// way: windows and panels are where they were when they come back.
    fn set_screens(&mut self, on: bool) {
        let Some(power) = &self.power else {
            return;
        };

        // The screens there are right now: the list follows the compositor.
        let outputs: Vec<(u32, u32)> = self.globals.contents().with_list(|globals| {
            globals
                .iter()
                .filter(|global| global.interface == WlOutput::interface().name)
                .map(|global| (global.name, global.version))
                .collect()
        });

        let registry = self.globals.registry();
        let mode = if on { Mode::On } else { Mode::Off };

        for (name, version) in outputs {
            let version = version.min(WlOutput::interface().version);
            let output: WlOutput = registry.bind(name, version, &self.handle, ());
            let control = power.get_output_power(&output, &self.handle, ());

            // The mode outlives the object that set it, so nothing has to
            // be kept until the screens are turned back on.
            control.set_mode(mode);
            control.destroy();

            // Older outputs cannot be let go of.
            if output.version() >= 3 {
                output.release();
            }
        }

        self.screens_off = !on;
        log::debug!("idle: screens {}", if on { "on" } else { "off" });
    }
}

impl Dispatch<ExtIdleNotificationV1, Stage> for Watch {
    fn event(
        watch: &mut Self,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        stage: &Stage,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_idle_notification_v1::Event;

        match (event, stage) {
            (Event::Idled, Stage::Lock) => {
                if watch.lock.send_blocking(()).is_err() {
                    watch.done = true;
                }
            }
            (Event::Idled, Stage::ScreenOff) => watch.set_screens(false),
            // Somebody is back, or an idle inhibitor showed up.
            (Event::Resumed, Stage::ScreenOff) => watch.set_screens(true),
            _ => {}
        }
    }
}

/// Events nothing is done with.
macro_rules! ignore_events {
    ($($proxy:ty),* $(,)?) => {
        $(
            impl Dispatch<$proxy, ()> for Watch {
                fn event(
                    _: &mut Self,
                    _: &$proxy,
                    _: <$proxy as Proxy>::Event,
                    _: &(),
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {
                }
            }
        )*
    };
}

ignore_events!(
    WlSeat,
    WlOutput,
    ExtIdleNotifierV1,
    ZwlrOutputPowerManagerV1,
    ZwlrOutputPowerV1,
);

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Watch {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
