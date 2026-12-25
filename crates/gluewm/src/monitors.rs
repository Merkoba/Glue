//! Monitor configuration: the `[monitor."..."]` sections of config.toml put
//! to the compositor (wlr-output-management-v1), and the monitors reported
//! over IPC.
//!
//! The compositor describes every monitor it has as a "head" and closes each
//! batch of changes with `done`. That is when the heads are compared with
//! what the configuration asks of them; a difference is sent as one
//! configuration of all heads, which the compositor takes whole or not at
//! all. Monitors without a section are passed on as they are.

use crate::wm::Wm;
use glue_common::config::{self, Monitor, MonitorMode, Rotate};
use glue_common::ipc::{MonitorModeState, MonitorState};
use wayland_client::protocol::wl_output::Transform;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols_wlr::output_management::v1::client::zwlr_output_configuration_head_v1::ZwlrOutputConfigurationHeadV1;
use wayland_protocols_wlr::output_management::v1::client::zwlr_output_configuration_v1::{
    self, ZwlrOutputConfigurationV1,
};
use wayland_protocols_wlr::output_management::v1::client::zwlr_output_head_v1::{
    self, AdaptiveSyncState, ZwlrOutputHeadV1,
};
use wayland_protocols_wlr::output_management::v1::client::zwlr_output_manager_v1::{
    self, ZwlrOutputManagerV1,
};
use wayland_protocols_wlr::output_management::v1::client::zwlr_output_mode_v1::{
    self, ZwlrOutputModeV1,
};

/// How far (in mHz) the refresh rate of a mode may be from the one asked
/// for: "@60" also means the 59.94 Hz a monitor really offers.
const REFRESH_TOLERANCE: i32 = 1000;

/// A resolution and refresh rate (in mHz, 0 when unknown).
type ModeKey = (i32, i32, i32);

/// The monitors as the compositor reports them, and what was asked of it.
#[derive(Default)]
pub struct Monitors {
    pub manager: Option<ZwlrOutputManagerV1>,
    /// Stands for the state the compositor last completed; a configuration
    /// made from an older state is turned down.
    serial: Option<u32>,
    heads: Vec<Head>,
    /// How the monitors changed here were before, by connector: what a
    /// section leaves out, and a monitor whose section is removed, goes
    /// back to it.
    original: Vec<(String, Settings)>,
    /// What the compositor was last asked for. The same thing is not asked
    /// twice, so that a request it turns down or carries out differently
    /// (or another program changing a monitor) does not start a tug of war.
    attempted: Option<String>,
    /// The configuration the compositor has not answered yet.
    pending: Option<ZwlrOutputConfigurationV1>,
    /// Nothing was asked for since the compositor last described the
    /// monitors: how they are is not about to change by our doing.
    settled: bool,
    /// The problems last logged, to log them once.
    warned: Vec<String>,
}

impl Monitors {
    /// Have the configuration applied again even if nothing seems new: it
    /// was read again.
    pub fn forget_attempt(&mut self) {
        self.attempted = None;
    }
}

struct Head {
    proxy: ZwlrOutputHeadV1,
    name: String,
    description: String,
    make: String,
    model: String,
    serial: String,
    physical: (i32, i32),
    modes: Vec<Mode>,
    enabled: bool,
    current_mode: Option<ZwlrOutputModeV1>,
    x: i32,
    y: i32,
    rotate: Rotate,
    scale: f64,
    vrr: Option<bool>,
}

struct Mode {
    proxy: ZwlrOutputModeV1,
    width: i32,
    height: i32,
    refresh: i32,
    preferred: bool,
}

impl Mode {
    fn key(&self) -> ModeKey {
        (self.width, self.height, self.refresh)
    }
}

/// How a monitor is set, or is to be set.
#[derive(Debug, Clone, PartialEq)]
struct Settings {
    enabled: bool,
    /// `None` leaves the choice to the compositor.
    mode: Option<ModeKey>,
    x: i32,
    y: i32,
    rotate: Rotate,
    scale: f64,
    vrr: Option<bool>,
}

impl Settings {
    /// Whether a monitor set like `current` has to change to be like this.
    fn differs_from(&self, current: &Settings) -> bool {
        if self.enabled != current.enabled {
            return true;
        }

        // Nothing else shows on a monitor that is off.
        if !self.enabled {
            return false;
        }

        self.mode.is_some_and(|mode| current.mode != Some(mode))
            || (self.x, self.y, self.rotate) != (current.x, current.y, current.rotate)
            || (self.scale - current.scale).abs() > 0.001
            || matches!((self.vrr, current.vrr), (Some(a), Some(b)) if a != b)
    }
}

impl Head {
    fn new(proxy: ZwlrOutputHeadV1) -> Head {
        Head {
            proxy,
            name: String::new(),
            description: String::new(),
            make: String::new(),
            model: String::new(),
            serial: String::new(),
            physical: (0, 0),
            modes: Vec::new(),
            enabled: false,
            current_mode: None,
            x: 0,
            y: 0,
            rotate: Rotate::Normal,
            scale: 1.0,
            vrr: None,
        }
    }

    fn current_mode(&self) -> Option<&Mode> {
        let current = self.current_mode.as_ref()?;
        self.modes.iter().find(|mode| mode.proxy == *current)
    }

    fn settings(&self) -> Settings {
        Settings {
            enabled: self.enabled,
            mode: self.current_mode().map(Mode::key),
            x: self.x,
            y: self.y,
            rotate: self.rotate,
            scale: self.scale,
            vrr: self.vrr,
        }
    }

    /// The width a monitor set like `settings` takes among the others: that
    /// of its mode, scaled and turned. 0 when its mode is not known.
    fn width_of(&self, settings: &Settings) -> i32 {
        let mode = settings.mode.or(self.current_mode().map(Mode::key));

        let Some((width, height, _)) = mode else {
            return 0;
        };

        let side = if settings.rotate.is_sideways() {
            height
        } else {
            width
        };

        (side as f64 / settings.scale.max(config::MONITOR_SCALE_RANGE.0)).ceil() as i32
    }

    /// The name of the config.toml section that means this monitor wherever
    /// it is plugged in.
    fn identity(&self) -> String {
        config::monitor_identity(&self.make, &self.model, &self.serial)
            .unwrap_or_else(|| self.name.clone())
    }

    /// The mode of the monitor that `wanted` means. A monitor that lists no
    /// modes (a window of a nested session) takes any size.
    fn pick_mode(&self, wanted: &MonitorMode) -> Result<ModeKey, String> {
        if self.modes.is_empty() {
            let refresh = wanted.refresh.map_or(0, |hz| (hz * 1000.0).round() as i32);
            return Ok((wanted.width, wanted.height, refresh));
        }

        let sized = self
            .modes
            .iter()
            .filter(|mode| (mode.width, mode.height) == (wanted.width, wanted.height));

        let best = match wanted.refresh {
            Some(hz) => {
                let target = (hz * 1000.0).round() as i32;

                sized
                    .min_by_key(|mode| (mode.refresh - target).abs())
                    .filter(|mode| (mode.refresh - target).abs() <= REFRESH_TOLERANCE)
            }
            // The size alone means the rate the monitor prefers for it, or
            // else the fastest.
            None => sized.max_by_key(|mode| (mode.preferred, mode.refresh)),
        };

        best.map(Mode::key)
            .ok_or_else(|| format!("{} has no mode {wanted}; its mode is left alone", self.name))
    }
}

/// The transform of the protocol for a rotation of the configuration.
fn transform_of(rotate: Rotate) -> Transform {
    match rotate {
        Rotate::Normal => Transform::Normal,
        Rotate::R90 => Transform::_90,
        Rotate::R180 => Transform::_180,
        Rotate::R270 => Transform::_270,
        Rotate::Flipped => Transform::Flipped,
        Rotate::Flipped90 => Transform::Flipped90,
        Rotate::Flipped180 => Transform::Flipped180,
        Rotate::Flipped270 => Transform::Flipped270,
    }
}

fn rotate_of(transform: Transform) -> Rotate {
    match transform {
        Transform::_90 => Rotate::R90,
        Transform::_180 => Rotate::R180,
        Transform::_270 => Rotate::R270,
        Transform::Flipped => Rotate::Flipped,
        Transform::Flipped90 => Rotate::Flipped90,
        Transform::Flipped180 => Rotate::Flipped180,
        Transform::Flipped270 => Rotate::Flipped270,
        _ => Rotate::Normal,
    }
}

impl Wm {
    /// The section of config.toml for a monitor: the one named after the
    /// monitor itself before the one named after its connector.
    fn monitor_section(&self, head: &Head) -> Option<&Monitor> {
        let sections = &self.cfg.monitor;
        sections.get(&head.identity()).or(sections.get(&head.name))
    }

    /// How a monitor should be set: its section over how it was before
    /// anything was changed here. Also says what cannot be done, and
    /// whether the monitor has no place yet: it comes on from being off,
    /// when the compositor has none for it, and its section gives none.
    fn wanted_settings(&self, head: &Head, problems: &mut Vec<String>) -> (Settings, bool) {
        let original = &self.monitors.original;
        let before = original.iter().find(|(name, _)| *name == head.name);
        let mut wanted = before.map_or_else(|| head.settings(), |(_, s)| s.clone());
        let was_off = !wanted.enabled;

        let Some(section) = self.monitor_section(head) else {
            return (wanted, false);
        };

        wanted.enabled = section.enabled.unwrap_or(wanted.enabled);
        wanted.scale = section.scale.unwrap_or(wanted.scale);
        wanted.rotate = section.rotate.unwrap_or(wanted.rotate);

        if let Some(position) = section.position {
            (wanted.x, wanted.y) = (position.x, position.y);
        }

        if let Some(mode) = &section.mode {
            match head.pick_mode(mode) {
                Ok(key) => wanted.mode = Some(key),
                Err(problem) => problems.push(problem),
            }
        }

        if let Some(vrr) = section.vrr {
            // Only a compositor that reports it can be asked for it.
            if head.vrr.is_some() {
                wanted.vrr = Some(vrr);
            } else {
                problems.push(format!(
                    "{}: vrr cannot be set on this compositor",
                    head.name
                ));
            }
        }

        let unplaced = was_off && wanted.enabled && section.position.is_none();
        (wanted, unplaced)
    }

    /// Compare the monitors with config.toml and ask the compositor for
    /// what differs. Called whenever either may have changed.
    pub fn reconcile_monitors(&mut self) {
        let (Some(manager), Some(serial)) = (self.monitors.manager.clone(), self.monitors.serial)
        else {
            return;
        };

        // One request at a time; this runs again when it is answered.
        if self.monitors.pending.is_some() {
            return;
        }

        let mut problems = Vec::new();

        let (mut wanted, unplaced): (Vec<Settings>, Vec<bool>) = self
            .monitors
            .heads
            .iter()
            .map(|head| self.wanted_settings(head, &mut problems))
            .unzip();

        let heads = &self.monitors.heads;

        // A monitor without a place goes to the right of the others, not on
        // top of the one at 0,0, which is where no place would put it.
        for index in 0..wanted.len() {
            if !unplaced[index] {
                continue;
            }

            let right_edge = |(i, (head, settings)): (usize, (&Head, &Settings))| {
                (i != index && settings.enabled).then(|| settings.x + head.width_of(settings))
            };

            let right = heads.iter().zip(&wanted).enumerate().filter_map(right_edge);
            wanted[index].x = right.max().unwrap_or(0);
            wanted[index].y = 0;
        }

        let changes = |(head, wanted): (&Head, &Settings)| wanted.differs_from(&head.settings());

        if !heads.iter().zip(&wanted).any(changes) {
            // A monitor without a section that is back the way it was found
            // is nobody's business here again: whatever else sets it next is
            // not to be undone.
            // Not judged by how the monitors were before a request that
            // was just carried out, which is what is known until `done`.
            let settled = self.monitors.settled;

            let released: Vec<String> = heads
                .iter()
                .filter(|head| settled && self.monitor_section(head).is_none())
                .map(|head| head.name.clone())
                .collect();

            let original = &mut self.monitors.original;
            original.retain(|(name, _)| !released.contains(name));
            self.warn_monitors(problems);
            return;
        }

        // A typo must not leave the user in front of black screens.
        if !wanted.iter().any(|settings| settings.enabled) {
            problems.push("config.toml turns every monitor off; they are left alone".into());
            self.warn_monitors(problems);
            return;
        }

        // What is asked for is what is wanted of the monitors that have a
        // section, or are being put back. The others are passed on as they
        // are, and a change of theirs is no reason to ask again.
        let ours = |(head, _): &(&Head, &Settings)| {
            let original = &self.monitors.original;
            self.monitor_section(head).is_some() || original.iter().any(|(n, _)| *n == head.name)
        };

        let asked: Vec<(&str, &Settings)> = heads
            .iter()
            .zip(&wanted)
            .filter(ours)
            .map(|(head, wanted)| (head.name.as_str(), wanted))
            .collect();

        let attempt = format!("{asked:?}");

        if self.monitors.attempted.as_ref() == Some(&attempt) {
            self.warn_monitors(problems);
            return;
        }

        let configuration = manager.create_configuration(serial, &self.qh, ());
        let mut changed = Vec::new();

        // Every head has to be in the configuration, changed or not.
        for (head, wanted) in heads.iter().zip(&wanted) {
            if wanted.differs_from(&head.settings()) {
                log::info!("monitor {}: {:?}", head.name, wanted);
                changed.push((head.name.clone(), head.settings()));
            }

            if !wanted.enabled {
                configuration.disable_head(&head.proxy);
                continue;
            }

            let setup = configuration.enable_head(&head.proxy, &self.qh, ());

            if let Some(key) = wanted.mode {
                // A size that is not one of the monitor's modes was only
                // taken for a monitor without any (see `pick_mode`).
                match head.modes.iter().find(|mode| mode.key() == key) {
                    Some(mode) => setup.set_mode(&mode.proxy),
                    None => setup.set_custom_mode(key.0, key.1, key.2),
                }
            }

            setup.set_position(wanted.x, wanted.y);
            setup.set_transform(transform_of(wanted.rotate));
            setup.set_scale(wanted.scale);

            if let (Some(vrr), true) = (wanted.vrr, setup.version() >= 4) {
                setup.set_adaptive_sync(if vrr {
                    AdaptiveSyncState::Enabled
                } else {
                    AdaptiveSyncState::Disabled
                });
            }
        }

        configuration.apply();

        // Remember how the changed monitors were, the first time only.
        for (name, settings) in changed {
            if !self.monitors.original.iter().any(|(n, _)| *n == name) {
                self.monitors.original.push((name, settings));
            }
        }

        self.monitors.pending = Some(configuration);
        self.monitors.settled = false;
        self.monitors.attempted = Some(attempt);
        self.warn_monitors(problems);
    }

    /// Log what cannot be done about the monitors, once per problem.
    fn warn_monitors(&mut self, problems: Vec<String>) {
        for problem in &problems {
            if !self.monitors.warned.contains(problem) {
                log::warn!("monitors: {problem}");
            }
        }

        self.monitors.warned = problems;
    }

    /// The monitors for IPC clients.
    pub fn ipc_monitors(&self) -> Vec<MonitorState> {
        let heads = &self.monitors.heads;

        let state = |head: &Head| {
            let current = head.current_mode().map(Mode::key);
            let identity = head.identity();

            // Two monitors that say the same of themselves (the same model,
            // no serial number) can only be told apart by their connectors.
            let twins = heads.iter().filter(|h| h.identity() == identity).count() > 1;

            let modes = head.modes.iter().map(|mode| MonitorModeState {
                width: mode.width,
                height: mode.height,
                refresh: mode.refresh,
                preferred: mode.preferred,
                current: Some(mode.key()) == current,
            });

            MonitorState {
                name: head.name.clone(),
                description: head.description.clone(),
                make: head.make.clone(),
                model: head.model.clone(),
                serial: head.serial.clone(),
                identity: if twins { head.name.clone() } else { identity },
                configured: self.monitor_section(head).is_some(),
                enabled: head.enabled,
                modes: modes.collect(),
                x: head.x,
                y: head.y,
                scale: head.scale,
                rotate: head.rotate,
                vrr: head.vrr,
                physical_width: head.physical.0,
                physical_height: head.physical.1,
            }
        };

        heads.iter().map(state).collect()
    }
}

impl Dispatch<ZwlrOutputManagerV1, ()> for Wm {
    fn event(
        state: &mut Self,
        _: &ZwlrOutputManagerV1,
        event: zwlr_output_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_manager_v1::Event;

        match event {
            Event::Head { head } => {
                state.monitors.heads.push(Head::new(head));

                // A monitor that is plugged in again comes back the way the
                // compositor sets a new one, and what its section asks of it
                // is then word for word what was asked the last time.
                state.monitors.forget_attempt();
            }
            Event::Done { serial } => {
                state.monitors.serial = Some(serial);
                state.monitors.settled = true;
                state.reconcile_monitors();
            }
            // Nothing asked of this manager is answered any more, and
            // nothing known through it holds for another one.
            Event::Finished => state.monitors = Monitors::default(),
            _ => {}
        }
    }

    wayland_client::event_created_child!(Wm, ZwlrOutputManagerV1, [
        zwlr_output_manager_v1::EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, ()),
    ]);
}

impl Dispatch<ZwlrOutputHeadV1, ()> for Wm {
    fn event(
        state: &mut Self,
        proxy: &ZwlrOutputHeadV1,
        event: zwlr_output_head_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_head_v1::Event;
        let monitors = &mut state.monitors;

        let Some(index) = monitors.heads.iter().position(|h| h.proxy == *proxy) else {
            return;
        };

        let head = &mut monitors.heads[index];

        match event {
            Event::Name { name } => head.name = name,
            Event::Description { description } => head.description = description,
            Event::Make { make } => head.make = make,
            Event::Model { model } => head.model = model,
            Event::SerialNumber { serial_number } => head.serial = serial_number,
            Event::PhysicalSize { width, height } => head.physical = (width, height),
            Event::Mode { mode } => head.modes.push(Mode {
                proxy: mode,
                width: 0,
                height: 0,
                refresh: 0,
                preferred: false,
            }),
            Event::Enabled { enabled } => head.enabled = enabled != 0,
            Event::CurrentMode { mode } => head.current_mode = Some(mode),
            Event::Position { x, y } => (head.x, head.y) = (x, y),
            Event::Transform {
                transform: WEnum::Value(transform),
            } => head.rotate = rotate_of(transform),
            Event::Scale { scale } => head.scale = scale,
            Event::AdaptiveSync { state } => {
                head.vrr = Some(matches!(state, WEnum::Value(AdaptiveSyncState::Enabled)));
            }
            Event::Finished => {
                let head = monitors.heads.remove(index);
                monitors.original.retain(|(name, _)| *name != head.name);

                // The same as for a monitor that comes (see `Event::Head` of
                // the manager): the others may have to move for it.
                monitors.attempted = None;

                // Objects from before version 3 cannot be let go of.
                for mode in &head.modes {
                    if mode.proxy.version() >= 3 {
                        mode.proxy.release();
                    }
                }

                if head.proxy.version() >= 3 {
                    head.proxy.release();
                }
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(Wm, ZwlrOutputHeadV1, [
        zwlr_output_head_v1::EVT_MODE_OPCODE => (ZwlrOutputModeV1, ()),
    ]);
}

impl Dispatch<ZwlrOutputModeV1, ()> for Wm {
    fn event(
        state: &mut Self,
        proxy: &ZwlrOutputModeV1,
        event: zwlr_output_mode_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_mode_v1::Event;

        let found = state.monitors.heads.iter_mut().find_map(|head| {
            let index = head.modes.iter().position(|m| m.proxy == *proxy)?;
            Some((head, index))
        });

        let Some((head, index)) = found else {
            return;
        };

        let mode = &mut head.modes[index];

        match event {
            Event::Size { width, height } => (mode.width, mode.height) = (width, height),
            Event::Refresh { refresh } => mode.refresh = refresh,
            Event::Preferred => mode.preferred = true,
            Event::Finished => {
                let mode = head.modes.remove(index);

                if head.current_mode.as_ref() == Some(&mode.proxy) {
                    head.current_mode = None;
                }

                if mode.proxy.version() >= 3 {
                    mode.proxy.release();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputConfigurationV1, ()> for Wm {
    fn event(
        state: &mut Self,
        proxy: &ZwlrOutputConfigurationV1,
        event: zwlr_output_configuration_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_configuration_v1::Event;

        match event {
            Event::Succeeded => log::info!("monitors: configuration applied"),
            Event::Failed => {
                log::error!("monitors: the compositor turned the [monitor] settings down");

                // Nothing changed, so how the monitors are is still known.
                state.monitors.settled = true;
            }
            // The monitors changed while it was on its way: what is wanted
            // is worked out again from how they are now.
            Event::Cancelled => state.monitors.forget_attempt(),
            _ => return,
        }

        proxy.destroy();

        if state.monitors.pending.as_ref() == Some(proxy) {
            state.monitors.pending = None;
        }

        // The configuration may have been read again in the meantime.
        state.reconcile_monitors();
    }
}

wayland_client::delegate_noop!(Wm: ZwlrOutputConfigurationHeadV1);
