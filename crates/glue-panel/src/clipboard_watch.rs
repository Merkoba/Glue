//! The clipboard as the compositor has it: a thread with a Wayland
//! connection of its own that speaks ext-data-control-v1, tells about every
//! text that is copied and puts texts on the clipboard. GTK cannot do this
//! for the panel: its clipboard only hears of copies while one of its
//! windows has the keyboard.

use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wayland_client::backend::WaylandError;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::{self, ExtDataControlOfferV1},
    ext_data_control_source_v1::{self, ExtDataControlSourceV1},
};

/// The types a text is asked for as, most wanted first.
const TEXT_TYPES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];

/// Offered along with our own texts, which is how they are told apart from
/// what others copy.
const OWN_TYPE: &str = "application/x-glue-clipboard";

/// Password managers offer this with what they copy, to keep it out of
/// clipboard histories.
const SECRET_TYPE: &str = "x-kde-passwordManagerHint";

/// How long a program may take to hand over what was copied from it.
const READ_TIMEOUT: Duration = Duration::from_secs(2);

/// A text that was copied somewhere.
pub struct Clip {
    pub text: String,
    /// It was offered as plain text and nothing else (no rich text, no
    /// image): putting the text back on the clipboard would lose nothing.
    pub plain: bool,
}

/// Puts texts on the clipboard, through the watching thread.
pub struct Setter {
    texts: mpsc::Sender<String>,
    /// A byte written here wakes the thread up.
    wake: UnixStream,
}

impl Setter {
    /// Make `text` what is pasted from now on. Nothing happens when the
    /// thread is gone (no compositor support).
    pub fn set(&self, text: &str) {
        if self.texts.send(text.to_string()).is_ok() {
            // A full socket means it is about to wake up anyway.
            let _ = (&self.wake).write(&[1]);
        }
    }
}

/// Watch the clipboard: every text copied from now on arrives on `clips`,
/// for as long as its receiver exists. `max_bytes` is the longest text that
/// is read at all.
pub fn start(clips: async_channel::Sender<Clip>, max_bytes: usize) -> std::io::Result<Setter> {
    let (wake, woken) = UnixStream::pair()?;
    wake.set_nonblocking(true)?;
    woken.set_nonblocking(true)?;
    let (texts, to_set) = mpsc::channel();

    std::thread::Builder::new()
        .name("clipboard".into())
        .spawn(move || {
            if let Err(e) = run(clips, max_bytes, to_set, woken) {
                log::warn!("clipboard history: {e}");
            }
        })?;

    Ok(Setter { texts, wake })
}

/// What the thread keeps between events.
struct Watch {
    clips: async_channel::Sender<Clip>,
    max_bytes: usize,
    connection: Connection,
    /// The receiver of `clips` is gone, or the seat is: time to stop.
    done: bool,
}

/// The types an offer comes in, collected as they are announced.
type Types = Mutex<Vec<String>>;

/// The thread: forward what is copied, and put on the clipboard what
/// arrives on `to_set`, until the connection or the receiver is gone.
fn run(
    clips: async_channel::Sender<Clip>,
    max_bytes: usize,
    to_set: mpsc::Receiver<String>,
    mut woken: UnixStream,
) -> Result<(), String> {
    let connection =
        Connection::connect_to_env().map_err(|e| format!("no Wayland connection: {e}"))?;

    let (globals, mut queue): (_, EventQueue<Watch>) =
        registry_queue_init(&connection).map_err(|e| format!("no Wayland globals: {e}"))?;

    let handle = queue.handle();

    let manager: ExtDataControlManagerV1 = globals
        .bind(&handle, 1..=1, ())
        .map_err(|e| format!("the compositor has no ext-data-control-v1: {e}"))?;

    let seat: WlSeat = globals
        .bind(&handle, 1..=1, ())
        .map_err(|e| format!("no seat: {e}"))?;

    // Tells what is on the clipboard now, and then of every change.
    let device = manager.get_data_device(&seat, &handle, ());

    let mut watch = Watch {
        clips,
        max_bytes,
        connection: connection.clone(),
        done: false,
    };

    while !watch.done {
        queue
            .dispatch_pending(&mut watch)
            .map_err(|e| format!("Wayland dispatch failed: {e}"))?;

        let flush_blocked = match queue.flush() {
            Ok(()) => false,
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => true,
            Err(e) => return Err(format!("lost connection to the compositor: {e}")),
        };

        let Some(guard) = queue.prepare_read() else {
            continue;
        };

        let out = if flush_blocked { libc::POLLOUT } else { 0 };

        let mut fds = [
            pollfd(guard.connection_fd(), libc::POLLIN | out),
            pollfd(woken.as_fd(), libc::POLLIN),
        ];

        if let Err(e) = poll(&mut fds, -1) {
            return Err(format!("poll failed: {e}"));
        }

        if fds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(format!("lost connection to the compositor: {e}")),
            }
        } else {
            drop(guard);
        }

        if fds[1].revents != 0 {
            let mut bytes = [0; 64];

            // Only there to wake the thread; what it says does not matter.
            // Its end means nobody is left to set anything, or to listen.
            loop {
                match woken.read(&mut bytes) {
                    Ok(0) => return Ok(()),
                    Ok(_) => {}
                    Err(_) => break,
                }
            }

            // Of several texts only the last one would stay.
            if let Some(text) = to_set.try_iter().last() {
                let source = manager.create_data_source(&handle, Arc::<str>::from(text));

                for mime in TEXT_TYPES.into_iter().chain([OWN_TYPE]) {
                    source.offer(mime.to_string());
                }

                device.set_selection(Some(&source));
            }
        }
    }

    Ok(())
}

/// A `pollfd` waiting for `events` on `fd`.
fn pollfd(fd: BorrowedFd, events: libc::c_short) -> libc::pollfd {
    libc::pollfd {
        fd: fd.as_raw_fd(),
        events,
        revents: 0,
    }
}

/// Wait until one of `fds` has something, or `timeout` milliseconds passed
/// (never, when negative). Returns how many have something.
fn poll(fds: &mut [libc::pollfd], timeout: i32) -> std::io::Result<usize> {
    loop {
        // SAFETY: the pointer and length describe `fds`, which outlives the call.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };

        if n >= 0 {
            return Ok(n as usize);
        }

        let error = std::io::Error::last_os_error();

        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

impl Watch {
    /// Something new is on the clipboard, in these types: read it if it is
    /// a text to keep, and pass it on.
    fn copied(&mut self, offer: &ExtDataControlOfferV1, types: &[String]) {
        let has = |wanted: &str| types.iter().any(|t| t == wanted);

        if has(OWN_TYPE) || has(SECRET_TYPE) {
            return;
        }

        let Some(mime) = TEXT_TYPES.into_iter().find(|t| has(t)) else {
            return;
        };

        let text = match self.read(offer, mime) {
            Ok(Some(text)) => text,
            Ok(None) => return,
            Err(e) => {
                log::debug!("cannot read the clipboard: {e}");
                return;
            }
        };

        // Besides the text itself, only what X11 programs list about
        // themselves.
        let plain = types.iter().all(|t| {
            t.starts_with("text/plain")
                || TEXT_TYPES.contains(&t.as_str())
                || [
                    "COMPOUND_TEXT",
                    "TARGETS",
                    "MULTIPLE",
                    "TIMESTAMP",
                    "SAVE_TARGETS",
                ]
                .contains(&t.as_str())
        });

        if self.clips.send_blocking(Clip { text, plain }).is_err() {
            self.done = true;
        }
    }

    /// Ask the program that owns the clipboard for its content as `mime`.
    /// `None` when it is too long, empty or not text after all.
    fn read(&self, offer: &ExtDataControlOfferV1, mime: &str) -> std::io::Result<Option<String>> {
        let (mut reader, writer) = std::io::pipe()?;
        offer.receive(mime.to_string(), writer.as_fd());

        // The program gets the request with the writing end only once it is
        // sent; ours has to be closed for the text to ever end.
        drop(writer);
        self.connection.flush().map_err(std::io::Error::other)?;

        let deadline = Instant::now() + READ_TIMEOUT;
        let mut bytes = Vec::new();
        let mut chunk = [0; 8192];

        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let mut fds = [pollfd(reader.as_fd(), libc::POLLIN)];

            if poll(&mut fds, left.as_millis() as i32)? == 0 {
                return Err(std::io::ErrorKind::TimedOut.into());
            }

            match reader.read(&mut chunk)? {
                0 => break,
                n => bytes.extend_from_slice(&chunk[..n]),
            }

            if bytes.len() > self.max_bytes {
                return Ok(None);
            }
        }

        Ok(String::from_utf8(bytes).ok().filter(|t| !t.is_empty()))
    }
}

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

impl Dispatch<WlSeat, ()> for Watch {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: <WlSeat as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlManagerV1, ()> for Watch {
    fn event(
        _: &mut Self,
        _: &ExtDataControlManagerV1,
        _: <ExtDataControlManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlDeviceV1, ()> for Watch {
    fn event(
        watch: &mut Self,
        _: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_data_control_device_v1::Event;

        match event {
            // The clipboard. An offer is ours to destroy once it was looked at.
            Event::Selection { id: Some(offer) } => {
                let types = offer
                    .data::<Types>()
                    .and_then(|types| types.lock().ok().map(|t| t.clone()))
                    .unwrap_or_default();

                watch.copied(&offer, &types);
                offer.destroy();
            }
            // What is selected with the mouse is of no interest.
            Event::PrimarySelection { id: Some(offer) } => offer.destroy(),
            // The seat is gone, and with it the clipboard.
            Event::Finished => watch.done = true,
            _ => {}
        }
    }

    wayland_client::event_created_child!(Watch, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, Types::default()),
    ]);
}

impl Dispatch<ExtDataControlOfferV1, Types> for Watch {
    fn event(
        _: &mut Self,
        _: &ExtDataControlOfferV1,
        event: ext_data_control_offer_v1::Event,
        types: &Types,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_offer_v1::Event::Offer { mime_type } = event {
            if let Ok(mut types) = types.lock() {
                types.push(mime_type);
            }
        }
    }
}

/// A source carries the text it offers.
impl Dispatch<ExtDataControlSourceV1, Arc<str>> for Watch {
    fn event(
        _: &mut Self,
        source: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        text: &Arc<str>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_data_control_source_v1::Event;

        match event {
            // Somebody pastes. Written from a thread of its own: a program
            // that is slow to read must not hold up the clipboard.
            Event::Send { fd, .. } => {
                let text = text.clone();

                let spawned = std::thread::Builder::new()
                    .name("clipboard-paste".into())
                    .spawn(move || {
                        let _ = std::fs::File::from(fd).write_all(text.as_bytes());
                    });

                if let Err(e) = spawned {
                    log::warn!("cannot hand over the clipboard: {e}");
                }
            }
            // Something else was copied since.
            Event::Cancelled => source.destroy(),
            _ => {}
        }
    }
}
