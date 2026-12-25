//! Volume of the default output, through the PulseAudio API (which
//! PipeWire provides as well).

use crate::util::Signal;
use gtk::glib;
use libpulse_binding::callbacks::ListResult;
use libpulse_binding::context::introspect::Introspector;
use libpulse_binding::context::subscribe::InterestMaskSet;
use libpulse_binding::context::{Context, FlagSet, State};
use libpulse_binding::volume::{ChannelVolumes, Volume};
use libpulse_glib_binding::Mainloop;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

const SINK: &str = "@DEFAULT_SINK@";

pub struct Audio {
    /// Name the program is known by to the audio server.
    name: String,
    mainloop: Mainloop,
    context: RefCell<Option<Context>>,
    /// Percent of normal volume, `None` while no audio server is reachable.
    volume: Cell<Option<u32>>,
    muted: Cell<bool>,
    channels: Cell<u8>,
    pub changed: Signal,
}

impl Audio {
    /// Connect to the audio server as the program called `name`.
    pub fn new(name: &str) -> Option<Rc<Audio>> {
        let mainloop = Mainloop::new(None)?;

        let audio = Rc::new(Audio {
            name: name.to_string(),
            mainloop,
            context: RefCell::new(None),
            volume: Cell::new(None),
            muted: Cell::new(false),
            channels: Cell::new(2),
            changed: Signal::default(),
        });

        audio.connect();
        Some(audio)
    }

    pub fn volume(&self) -> Option<u32> {
        self.volume.get()
    }

    pub fn muted(&self) -> bool {
        self.muted.get()
    }

    /// Run `f` from the main loop, outside of any libpulse callback, so it
    /// may freely use the context.
    fn later(weak: &Weak<Audio>, f: impl FnOnce(&Rc<Audio>) + 'static) {
        let weak = weak.clone();

        glib::idle_add_local_once(move || {
            if let Some(audio) = weak.upgrade() {
                f(&audio);
            }
        });
    }

    fn connect(self: &Rc<Self>) {
        let Some(mut context) = Context::new(&self.mainloop, &self.name) else {
            return;
        };

        let weak = Rc::downgrade(self);

        context.set_state_callback(Some(Box::new(move || {
            Audio::later(&weak, |a| a.state_changed())
        })));

        // NOFAIL: wait for the audio server instead of giving up.
        if context.connect(None, FlagSet::NOFAIL, None).is_err() {
            self.retry_later();
            return;
        }

        *self.context.borrow_mut() = Some(context);
    }

    fn retry_later(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);

        glib::timeout_add_local_once(Duration::from_secs(3), move || {
            if let Some(audio) = weak.upgrade() {
                audio.connect();
            }
        });
    }

    fn state_changed(self: &Rc<Self>) {
        let state = match self.context.borrow().as_ref() {
            Some(c) => c.get_state(),
            None => return,
        };

        match state {
            State::Ready => {
                if let Some(context) = self.context.borrow_mut().as_mut() {
                    let weak = Rc::downgrade(self);

                    context.set_subscribe_callback(Some(Box::new(move |_, _, _| {
                        Audio::later(&weak, |a| a.query());
                    })));

                    context.subscribe(InterestMaskSet::SINK | InterestMaskSet::SERVER, |_| {});
                }

                self.query();
            }
            State::Failed | State::Terminated => {
                // The server went away (e.g. PipeWire restarted).
                if let Some(mut old) = self.context.borrow_mut().take() {
                    old.set_state_callback(None);
                    old.set_subscribe_callback(None);
                }

                self.volume.set(None);
                self.changed.emit();
                self.retry_later();
            }
            _ => {}
        }
    }

    /// The interface for queries and changes, while there is a connection.
    fn introspect(&self) -> Option<Introspector> {
        self.context.borrow().as_ref().map(|c| c.introspect())
    }

    fn query(self: &Rc<Self>) {
        let Some(introspect) = self.introspect() else {
            return;
        };

        let weak = Rc::downgrade(self);

        introspect.get_sink_info_by_name(SINK, move |result| {
            if let ListResult::Item(info) = result {
                let percent =
                    (info.volume.avg().0 as f64 * 100.0 / Volume::NORMAL.0 as f64).round() as u32;

                let (muted, channels) = (info.mute, info.volume.len());

                Audio::later(&weak, move |a| {
                    let new = (Some(percent), muted);
                    a.channels.set(channels.max(1));

                    if (a.volume.get(), a.muted.get()) != new {
                        a.volume.set(new.0);
                        a.muted.set(new.1);
                        a.changed.emit();
                    }
                });
            }
        });
    }

    pub fn set_volume(&self, percent: u32) {
        let Some(mut introspect) = self.introspect() else {
            return;
        };

        let mut volumes = ChannelVolumes::default();
        let raw = (percent as f64 / 100.0 * Volume::NORMAL.0 as f64).round() as u32;
        volumes.set(self.channels.get(), Volume(raw));
        introspect.set_sink_volume_by_name(SINK, &volumes, None);

        // Show the change right away; the server confirms it shortly after.
        self.volume.set(Some(percent));
        self.changed.emit();
    }

    /// Change the volume by `delta` percent, clamped to 0..=`max`.
    pub fn step(&self, delta: i32, max: u32) {
        let Some(current) = self.volume.get() else {
            return;
        };

        let target = (current as i32 + delta).clamp(0, max.max(current) as i32) as u32;

        // Stay on multiples of the step so 88% + 5 lands on 90%, then 95%.
        let step = delta.unsigned_abs().max(1);

        let snapped = if delta > 0 {
            target / step * step
        } else {
            target.div_ceil(step) * step
        };

        // Snapping must not turn the step around or swallow it: below a
        // limit that is no multiple of the step (96% + 5 up to 98%) it would
        // land on 95%.
        let turned = if delta > 0 {
            snapped <= current
        } else {
            snapped >= current
        };

        let snapped = if turned { target } else { snapped };

        if snapped != current {
            self.set_volume(snapped.min(max.max(current)));
        }
    }

    pub fn toggle_mute(&self) {
        let Some(mut introspect) = self.introspect() else {
            return;
        };

        let muted = !self.muted.get();
        introspect.set_sink_mute_by_name(SINK, muted, None);
        self.muted.set(muted);
        self.changed.emit();
    }
}
