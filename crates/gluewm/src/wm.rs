//! Window management policy.
//!
//! Event handlers (see `dispatch.rs`) only mutate the model, which is the
//! `Wm` struct in this file (its data types are in `model.rs`). River then
//! starts a manage sequence, in which `Wm::manage` runs queued actions and
//! sends the difference between the model and what river was last told; a
//! render sequence follows, in which `Wm::render` does the same for
//! positions, borders, visibility and stacking. Nothing is ever sent to
//! river outside those two functions, which is what the protocol demands.

mod actions;
mod manage;
mod model;
mod pointer;
mod remember;
mod render;
mod rules;

pub use model::*;
pub use pointer::resize_cursor;

use crate::geom::{self, Rect};
use crate::ipc_server::IpcServer;
use crate::monitors::Monitors;
use crate::protocol::input::river_input_device_v1::RiverInputDeviceV1;
use crate::protocol::input::river_input_manager_v1::RiverInputManagerV1;
use crate::protocol::layer_shell::river_layer_shell_v1::RiverLayerShellV1;
use crate::protocol::libinput::river_libinput_config_v1::RiverLibinputConfigV1;
use crate::protocol::wm::river_output_v1::RiverOutputV1;
use crate::protocol::wm::river_seat_v1::RiverSeatV1;
use crate::protocol::wm::river_window_manager_v1::RiverWindowManagerV1;
use crate::protocol::wm::river_window_v1::RiverWindowV1;
use crate::protocol::xkb_bindings::river_xkb_bindings_v1::RiverXkbBindingsV1;
use crate::protocol::xkb_config::river_xkb_config_v1::RiverXkbConfigV1;
use glue_common::ipc;
use glue_common::rules::RuleSet;
use glue_common::{Action, Config, SnapZone};
use std::time::Instant;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::QueueHandle;
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1;
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

pub type Id = u64;

// Linux input event codes of the mouse buttons.
pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;

// river_window_v1.edges
pub const EDGE_TOP: u32 = 1;
pub const EDGE_BOTTOM: u32 = 2;
pub const EDGE_LEFT: u32 = 4;
pub const EDGE_RIGHT: u32 = 8;
pub const EDGE_ALL: u32 = EDGE_TOP | EDGE_BOTTOM | EDGE_LEFT | EDGE_RIGHT;

pub struct Wm {
    pub qh: QueueHandle<Wm>,
    pub cfg: Config,
    pub config_error: Option<String>,
    /// Number of config reloads so far, reported over IPC.
    pub config_serial: u32,
    pub running: bool,
    /// An IPC client holds the key bindings off (ipc.rs `hold-keys`).
    pub keys_held: bool,

    // Globals.
    pub wm: Option<RiverWindowManagerV1>,
    pub xkb_bindings: Option<RiverXkbBindingsV1>,
    pub layer_shell: Option<RiverLayerShellV1>,
    pub xkb_config: Option<RiverXkbConfigV1>,
    pub input_manager: Option<RiverInputManagerV1>,
    pub libinput_config: Option<RiverLibinputConfigV1>,
    pub compositor: Option<WlCompositor>,
    pub shm: Option<WlShm>,
    pub single_pixel: Option<WpSinglePixelBufferManagerV1>,
    pub viewporter: Option<WpViewporter>,
    pub cursor_shapes: Option<WpCursorShapeManagerV1>,
    pub wl_seats: Vec<WlSeatEntry>,
    pub wl_outputs: Vec<WlOutputEntry>,
    /// The monitors and their configuration (monitors.rs).
    pub monitors: Monitors,

    // Model.
    pub outputs: Vec<Output>,
    pub windows: Vec<Window>,
    pub seats: Vec<Seat>,
    /// Window ids from bottom to top, before the always-above split.
    pub stack: Vec<Id>,
    pub stack_dirty: bool,
    pub focus: Option<Id>,
    /// Window ids by how recently they were focused, most recent first.
    /// Windows passed through by a focus cycle are not recorded, only the
    /// one it ends on.
    focus_history: Vec<Id>,
    /// The focus cycle in progress, if any.
    focus_cycle: Option<FocusCycle>,
    /// Focus moved since the last manage sequence; see `manage`.
    focus_changed: bool,
    pub active_output: Option<Id>,
    pub default_layer_output: Option<Id>,
    /// Actions to run in the next manage sequence: on which window if not
    /// the focused one, and the modifiers of the key binding they come from.
    pub pending_actions: Vec<(Action, Option<Id>, Option<Held>)>,
    pub pending_close: Vec<Id>,
    pub preview: Preview,
    /// Modes new windows open in, by application.
    remembered: remember::Remembered,
    /// The window rules of rules.toml.
    rules: RuleSet,
    /// What is wrong with rules.toml, if anything (no rules are in use then).
    rules_error: Option<String>,
    /// Floating geometry new windows open with, by application.
    geometries: rules::Geometries,
    /// When the manage sequence in progress began and when our part of it
    /// was sent, for the slow sequence report in `render`.
    sequence: Option<(Instant, Instant)>,
    /// When a stalled sequence was last reported, to not flood the log.
    stall_reported: Option<Instant>,
    next_id: Id,

    // Input configuration.
    pub keyboards: Vec<XkbKeyboard>,
    /// The keymap the keyboards are given: the last one river accepted.
    pub keymap: Option<Keymap>,
    /// A keymap sent to river that it has not answered yet.
    pub keymap_pending: Option<Keymap>,
    pub input_devices: Vec<RiverInputDeviceV1>,
    pub libinput_devices: Vec<LibinputDevice>,
    pub layout: u32,

    pub ipc: IpcServer,
    last_state: Option<ipc::State>,
}

impl Wm {
    pub fn new(
        qh: QueueHandle<Wm>,
        cfg: Config,
        config_error: Option<String>,
        ipc: IpcServer,
    ) -> Wm {
        let (rules, rules_error) = RuleSet::load();

        if let Some(e) = &rules_error {
            log::error!("rules: {e}");
        }

        Wm {
            qh,
            cfg,
            config_error,
            config_serial: 0,
            running: true,
            keys_held: false,
            wm: None,
            xkb_bindings: None,
            layer_shell: None,
            xkb_config: None,
            input_manager: None,
            libinput_config: None,
            compositor: None,
            shm: None,
            single_pixel: None,
            viewporter: None,
            cursor_shapes: None,
            wl_seats: Vec::new(),
            wl_outputs: Vec::new(),
            monitors: Monitors::default(),
            outputs: Vec::new(),
            windows: Vec::new(),
            seats: Vec::new(),
            stack: Vec::new(),
            stack_dirty: false,
            focus: None,
            focus_history: Vec::new(),
            focus_cycle: None,
            focus_changed: false,
            active_output: None,
            default_layer_output: None,
            pending_actions: Vec::new(),
            pending_close: Vec::new(),
            preview: Preview::default(),
            remembered: remember::Remembered::load(),
            rules,
            rules_error,
            geometries: rules::Geometries::load(),
            sequence: None,
            stall_reported: None,
            next_id: 1,
            keyboards: Vec::new(),
            keymap: None,
            keymap_pending: None,
            input_devices: Vec::new(),
            libinput_devices: Vec::new(),
            layout: 0,
            ipc,
            last_state: None,
        }
    }

    pub fn alloc_id(&mut self) -> Id {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Ask river for a manage sequence, e.g. after an IPC request.
    pub fn dirty(&self) {
        if let Some(wm) = &self.wm {
            wm.manage_dirty();
        }
    }

    /// Take over whether an IPC client holds the key bindings off; they are
    /// turned off and on in the next manage sequence (wm/manage.rs).
    pub fn sync_key_hold(&mut self) {
        let held = self.ipc.keys_held();

        if held != self.keys_held {
            self.keys_held = held;
            self.dirty();
        }
    }

    // ----- lookups -------------------------------------------------------

    pub fn window(&self, id: Id) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }

    pub fn window_mut(&mut self, id: Id) -> Option<&mut Window> {
        self.windows.iter_mut().find(|w| w.id == id)
    }

    pub fn output(&self, id: Id) -> Option<&Output> {
        self.outputs.iter().find(|o| o.id == id)
    }

    pub fn output_mut(&mut self, id: Id) -> Option<&mut Output> {
        self.outputs.iter_mut().find(|o| o.id == id)
    }

    pub fn seat(&self, id: Id) -> Option<&Seat> {
        self.seats.iter().find(|s| s.id == id)
    }

    pub fn seat_mut(&mut self, id: Id) -> Option<&mut Seat> {
        self.seats.iter_mut().find(|s| s.id == id)
    }

    /// The seat river made for the `wl_seat` global with this name.
    pub fn seat_by_wl_name(&mut self, wl_name: u32) -> Option<&mut Seat> {
        self.seats.iter_mut().find(|s| s.wl_name == Some(wl_name))
    }

    /// The output a window is on, if it still exists.
    fn output_of(&self, w: &Window) -> Option<&Output> {
        w.output.and_then(|o| self.output(o))
    }

    /// The `wl_output` global river says an output belongs to.
    fn wl_output_of(&self, o: &Output) -> Option<&WlOutputEntry> {
        let name = o.wl_name?;
        self.wl_outputs.iter().find(|e| e.name == name)
    }

    fn output_at(&self, x: i32, y: i32) -> Option<Id> {
        self.outputs
            .iter()
            .filter(|o| o.usable())
            .min_by_key(|o| o.rect.distance_sq(x, y))
            .map(|o| o.id)
    }

    fn fallback_output(&self) -> Option<Id> {
        self.active_output
            .filter(|id| self.output(*id).is_some())
            .or_else(|| self.outputs.first().map(|o| o.id))
    }

    fn is_visible(&self, w: &Window) -> bool {
        if w.minimized {
            return false;
        }

        self.output_of(w)
            .is_some_and(|o| w.sticky || w.workspace == o.workspace)
    }

    fn visible_id(&self, id: Id) -> bool {
        self.window(id).is_some_and(|w| self.is_visible(w))
    }

    fn is_ancestor(&self, ancestor: Id, of: Id) -> bool {
        let mut cur = self.window(of).and_then(|w| w.parent);
        let mut guard = 0;

        while let Some(id) = cur {
            if id == ancestor {
                return true;
            }

            guard += 1;

            if guard > 64 {
                break;
            }

            cur = self.window(id).and_then(|w| w.parent);
        }

        false
    }

    fn root_of(&self, id: Id) -> Id {
        let mut cur = id;

        for _ in 0..64 {
            match self.window(cur).and_then(|w| w.parent) {
                Some(p) if self.window(p).is_some() => cur = p,
                _ => break,
            }
        }

        cur
    }

    fn effective_above(&self, id: Id) -> bool {
        self.window(self.root_of(id)).is_some_and(|w| w.above)
            || self.window(id).is_some_and(|w| w.above)
    }

    /// Ids bottom to top as they should be rendered.
    fn render_order(&self) -> Vec<Id> {
        let (above, mut order): (Vec<Id>, Vec<Id>) =
            self.stack.iter().partition(|id| self.effective_above(**id));

        order.extend(above);
        order
    }

    fn top_visible_on(&self, output: Id) -> Option<Id> {
        self.render_order().into_iter().rev().find(|id| {
            self.window(*id)
                .is_some_and(|w| w.output == Some(output) && self.is_visible(w))
        })
    }

    /// Height of the title bar we draw above a window's content, 0 if it
    /// has none. Only clients that hand decoration over get one; the others
    /// draw their own header, or want none. A window rule can take it away.
    fn titlebar(&self, w: &Window) -> i32 {
        if w.fullscreen {
            0
        } else {
            self.float_titlebar(w)
        }
    }

    /// Height of the title bar a window has whenever it is not fullscreen,
    /// which is the one its floating geometry leaves room for.
    fn float_titlebar(&self, w: &Window) -> i32 {
        if w.has_titlebar() {
            self.cfg.appearance.titlebar_height
        } else {
            0
        }
    }

    fn titlebar_of(&self, id: Id) -> i32 {
        self.window(id).map_or(0, |w| self.titlebar(w))
    }

    /// Content rectangle a window should currently occupy.
    fn target_rect(&self, w: &Window) -> Rect {
        let Some(out) = self.output_of(w) else {
            return w.float;
        };

        let work = out.work_area();
        let bar = self.titlebar(w);

        match w.mode {
            Mode::Floating => w.float,
            Mode::Maximized => work.shrink_top(bar),
            Mode::Snapped(zone) => self.snapped_rect(work, zone).shrink_top(bar),
        }
    }

    fn snapped_rect(&self, work: Rect, zone: SnapZone) -> Rect {
        let gap = self.cfg.appearance.gap;
        let half = gap / 2;

        geom::zone_rect(work.inset(gap - half), zone)
            .inset(half)
            .inset(self.cfg.appearance.border_width)
    }

    /// The area a floating window with a title bar of height `bar` may fill
    /// on an output: the work area without the room for border and bar.
    fn float_area(&self, out: &Output, bar: i32) -> Rect {
        out.work_area()
            .inset(self.cfg.appearance.border_width)
            .shrink_top(bar)
    }

    // ----- model changes -------------------------------------------------

    pub fn add_output(&mut self, proxy: RiverOutputV1) {
        let id = self.alloc_id();
        self.outputs.push(Output::new(id, proxy));

        if self.active_output.is_none() {
            self.active_output = Some(id);
        }
    }

    pub fn add_seat(&mut self, proxy: RiverSeatV1) {
        let id = self.alloc_id();
        self.seats.push(Seat::new(id, proxy));
    }

    pub fn add_window(&mut self, proxy: RiverWindowV1) {
        let id = self.alloc_id();
        let node = proxy.get_node(&self.qh, ());
        let mut window = Window::new(id, proxy, node);
        window.output = self.fallback_output();
        window.workspace = self.output_of(&window).map_or(0, |o| o.workspace);
        self.windows.push(window);
        self.stack.push(id);
        self.stack_dirty = true;
        self.set_focus(Some(id));

        // A popup of the panel that is open now holds a grab on the input,
        // which keeps the keyboard from the new window: typing into a
        // password dialog that just came up would go to the window used
        // before it.
        self.ipc.broadcast(&ipc::Reply::Dismiss);
    }

    pub fn remove_window(&mut self, id: Id) {
        let Some(pos) = self.windows.iter().position(|w| w.id == id) else {
            return;
        };

        // Ended while the window it is on is still known, so that one is
        // recorded as used even if it is the window going away.
        self.end_focus_cycle();

        let w = self.windows.remove(pos);
        self.remember_closed(&w);
        self.remember_geometry(&w);
        self.focus_history.retain(|x| *x != id);

        if let Some(deco) = w.deco {
            deco.destroy();
        }

        w.node.destroy();
        w.proxy.destroy();
        self.stack.retain(|x| *x != id);
        self.pending_close.retain(|x| *x != id);

        for other in &mut self.windows {
            if other.parent == Some(id) {
                other.parent = w.parent;
            }
        }

        for seat in &mut self.seats {
            if seat.hovered == Some(id) {
                seat.hovered = None;
            }

            if seat.op.as_ref().is_some_and(|op| op.window() == id) {
                seat.op = None;
                seat.op_end_pending = true;
            }

            if seat.sent_focus == Some(Some(id)) {
                seat.sent_focus = None;
            }
        }

        if self.preview.want.is_some_and(|(_, win)| win == id) {
            self.preview.want = None;
        }

        if self.focus == Some(id) {
            // Prefer handing focus back to the parent of a closed dialog.
            self.focus = w.parent.filter(|p| self.visible_id(*p));

            if let Some(p) = self.focus {
                self.touch_focus_history(p);
                self.raise(p);
            }

            self.invalidate_focus();
        }

        self.stack_dirty = true;
    }

    pub fn remove_output(&mut self, id: Id) {
        let Some(pos) = self.outputs.iter().position(|o| o.id == id) else {
            return;
        };

        let out = self.outputs.remove(pos);

        if let Some(layer) = out.layer {
            layer.destroy();
        }

        out.proxy.destroy();

        if self.active_output == Some(id) {
            self.active_output = self.outputs.first().map(|o| o.id);
        }

        if self.default_layer_output == Some(id) {
            self.default_layer_output = None;
        }

        for seat in &mut self.seats {
            if seat.pointer_output == Some(id) {
                seat.pointer_output = None;
            }
        }

        // Windows are rehomed by `adopt_orphans` in the next manage sequence.
    }

    pub fn remove_seat(&mut self, id: Id) {
        let Some(pos) = self.seats.iter().position(|s| s.id == id) else {
            return;
        };

        let mut seat = self.seats.remove(pos);
        seat.destroy_bindings();

        // Nobody is left to let go of the keys a focus cycle is held with.
        if self
            .focus_cycle
            .as_ref()
            .and_then(|c| c.held)
            .map(|h| h.seat)
            == Some(id)
        {
            self.end_focus_cycle();
        }

        // Its move or resize ends with it: no release will ever come, and
        // the window would count as being resized, or the snap preview stay
        // on screen, for good.
        match seat.op.take() {
            Some(Op::Move { .. }) => self.preview.want = None,
            Some(Op::Resize { window, .. }) => {
                if let Some(w) = self.window_mut(window) {
                    w.resize_edges = None;
                }
            }
            None => {}
        }

        if let Some(layer) = seat.layer {
            layer.destroy();
        }

        if let Some(xkb) = seat.xkb {
            xkb.destroy();
        }

        seat.proxy.destroy();
    }

    fn invalidate_focus(&mut self) {
        for seat in &mut self.seats {
            seat.sent_focus = None;
        }
    }

    /// Change the focused window. Always re-sends focus to river, which also
    /// takes keyboard focus back from a non-exclusive layer surface.
    pub fn set_focus(&mut self, id: Option<Id>) {
        self.end_focus_cycle();

        if let Some(id) = id {
            self.touch_focus_history(id);
        }

        self.focus_silently(id);
    }

    /// `set_focus` without recording the window as used: the steps of a
    /// focus cycle, which must not reorder the windows still to come.
    fn focus_silently(&mut self, id: Option<Id>) {
        self.focus = id;

        if let Some(out) = id.and_then(|id| self.window(id)).and_then(|w| w.output) {
            self.active_output = Some(out);
        }

        self.invalidate_focus();
        self.focus_changed = true;
    }

    /// Move a window to the front of the focus history.
    fn touch_focus_history(&mut self, id: Id) {
        if self.focus_history.first() == Some(&id) {
            return;
        }

        self.focus_history.retain(|x| *x != id);
        self.focus_history.insert(0, id);
    }

    /// End the focus cycle in progress, if any: the window it stopped on
    /// becomes the most recently used one, the ones passed on the way keep
    /// their place.
    pub fn end_focus_cycle(&mut self) {
        if self.focus_cycle.take().is_none() {
            return;
        }

        if let Some(id) = self.focus {
            self.touch_focus_history(id);
        }
    }

    /// River renders a fullscreen window above everything else on its
    /// output, so a window focused "over" it would be invisible. Focusing
    /// something else on the same output therefore ends fullscreen, unless
    /// the newly focused window is a dialog of the fullscreen one.
    fn leave_fullscreen_of_others(&mut self, focused: Id) {
        let Some(out) = self.window(focused).and_then(|w| w.output) else {
            return;
        };

        let ids: Vec<Id> = self
            .windows
            .iter()
            .filter(|w| {
                w.id != focused && w.fullscreen && w.output == Some(out) && self.is_visible(w)
            })
            .map(|w| w.id)
            .collect();

        for id in ids {
            if !self.is_ancestor(id, focused) {
                if let Some(w) = self.window_mut(id) {
                    w.fullscreen = false;
                }
            }
        }
    }

    /// Move a window, its parents and its dialogs to the top of the stack.
    pub fn raise(&mut self, id: Id) {
        let root = self.root_of(id);

        let group: Vec<Id> = self
            .stack
            .iter()
            .copied()
            .filter(|x| *x == root || self.is_ancestor(root, *x))
            .collect();

        if self.stack.ends_with(&group) {
            return;
        }

        self.stack.retain(|x| !group.contains(x));
        self.stack.extend(group);
        self.stack_dirty = true;
    }

    pub fn focus_and_raise(&mut self, id: Id) {
        self.set_focus(Some(id));
        self.raise(id);
    }

    fn set_mode(&mut self, id: Id, mode: Mode) {
        if let Some(w) = self.window_mut(id) {
            w.fullscreen = false;
            w.mode = mode;
        }
    }

    /// Put a window on another output, on the workspace shown there, with
    /// its floating geometry at the same spot of that output's work area.
    pub fn move_window_to_output(&mut self, id: Id, to: Id) {
        let Some(new) = self.output(to) else { return };
        let (new_work, new_ws) = (new.work_area(), new.workspace);

        let old_work = self
            .window(id)
            .and_then(|w| self.output_of(w))
            .map(|o| o.work_area());

        let border = self.cfg.appearance.border_width;
        let bar = self.titlebar_of(id);
        let Some(w) = self.window_mut(id) else { return };

        if w.output == Some(to) {
            return;
        }

        if let Some(old) = old_work {
            w.float.x += new_work.x - old.x;
            w.float.y += new_work.y - old.y;
        }

        w.float = keep_reachable(w.float, new_work.shrink_top(bar), border);
        w.output = Some(to);
        w.workspace = new_ws;

        // River needs a fresh fullscreen request naming the new output.
        w.sent.fullscreen = None;
    }

    /// Take the windows of an output along when it moved or changed size (a
    /// monitor set to another mode, scale or position, or one next to it
    /// that went away). Floating geometry is in global coordinates: left
    /// alone, the windows would stay behind on whatever is at their old
    /// spot now, or off every screen, while still counting as windows of
    /// this output. Runs in the manage sequence, before orphans are adopted:
    /// those are fitted to the output as it is now.
    fn follow_outputs(&mut self) {
        let border = self.cfg.appearance.border_width;

        for i in 0..self.outputs.len() {
            let o = &self.outputs[i];

            if !o.usable() {
                continue;
            }

            let (id, rect, work) = (o.id, o.rect, o.work_area());

            let Some(old) = self.outputs[i].fitted.replace(rect) else {
                continue;
            };

            if old == rect {
                continue;
            }

            let (dx, dy) = (rect.x - old.x, rect.y - old.y);
            let resized = (rect.w, rect.h) != (old.w, old.h);

            for j in 0..self.windows.len() {
                let w = &self.windows[j];

                if w.output != Some(id) || !w.placed {
                    continue;
                }

                let bar = self.float_titlebar(w);
                let w = &mut self.windows[j];
                w.float.x += dx;
                w.float.y += dy;

                // An output that only moved leaves a window where the user
                // put it, hanging off an edge included.
                if resized {
                    w.float = keep_reachable(w.float, work.shrink_top(bar), border);
                }
            }
        }
    }

    /// Give windows whose output vanished (or never existed) a new home.
    fn adopt_orphans(&mut self) {
        let Some(fallback) = self.fallback_output().and_then(|o| self.output(o)) else {
            return;
        };

        let (fallback, work, ws) = (fallback.id, fallback.work_area(), fallback.workspace);
        let border = self.cfg.appearance.border_width;
        let count = self.cfg.general.workspaces;

        let orphans: Vec<Id> = self
            .windows
            .iter()
            .filter(|w| w.output.is_none_or(|o| self.output(o).is_none()))
            .map(|w| w.id)
            .collect();

        for id in orphans {
            let work = work.shrink_top(self.titlebar_of(id));

            if let Some(w) = self.window_mut(id) {
                let had_output = w.output.is_some();
                w.output = Some(fallback);

                // Keep the workspace number a window had on the lost monitor.
                if !had_output || w.workspace >= count {
                    w.workspace = ws;
                }

                if w.placed {
                    w.float = keep_reachable(w.float, work, border);
                }

                w.sent.fullscreen = None;
            }
        }
    }

    // ----- IPC -----------------------------------------------------------

    fn ipc_outputs(&self) -> Vec<ipc::OutputState> {
        let active = self.fallback_output();

        self.outputs
            .iter()
            .map(|o| ipc::OutputState {
                id: o.id,
                name: self.wl_output_of(o).and_then(|e| e.connector.clone()),
                x: o.rect.x,
                y: o.rect.y,
                width: o.rect.w,
                height: o.rect.h,
                workspace: o.workspace,
                active: Some(o.id) == active,
            })
            .collect()
    }

    /// Where the outputs and the windows on screen are, topmost window
    /// first. Windows that are hidden or were never positioned are left out.
    pub fn ipc_layout(&self) -> ipc::Layout {
        let windows = self
            .render_order()
            .into_iter()
            .rev()
            .filter_map(|id| self.window(id))
            .filter(|w| w.sent.shown == Some(true))
            .filter_map(|w| {
                // river places a fullscreen window itself: over its output.
                let content = if w.fullscreen {
                    self.output_of(w)?.rect
                } else {
                    w.shown_rect()?
                };

                // The width is 0 where no border is drawn. The title bar
                // has the border around its own top.
                let border = w.sent.border.map_or(0, |(_, width, _)| width);
                let top = self.titlebar(w) + border;

                let frame = Rect::new(
                    content.x - border,
                    content.y - top,
                    content.w + 2 * border,
                    content.h + top + border,
                );

                Some(ipc::WindowLayout {
                    id: w.id,
                    output: w.output,
                    focused: self.focus == Some(w.id),
                    frame: frame.into(),
                    content: content.into(),
                })
            })
            .collect();

        ipc::Layout {
            outputs: self.ipc_outputs(),
            windows,
        }
    }

    pub fn ipc_state(&self) -> ipc::State {
        ipc::State {
            outputs: self.ipc_outputs(),
            windows: self
                .windows
                .iter()
                .map(|w| ipc::WindowState {
                    id: w.id,
                    app_id: w.app_id.clone(),
                    title: w.title.clone(),
                    pid: w.pid,
                    output: w.output,
                    workspace: w.workspace,
                    focused: self.focus == Some(w.id),
                    above: w.above,
                    sticky: w.sticky,
                    maximized: w.mode == Mode::Maximized,
                    snap: match w.mode {
                        Mode::Snapped(zone) => Some(zone),
                        Mode::Floating | Mode::Maximized => None,
                    },
                    fullscreen: w.fullscreen,
                    minimized: w.minimized,
                    has_parent: w.parent.is_some(),
                })
                .collect(),
            workspaces: self.cfg.general.workspaces,
            layouts: self.cfg.keyboard.layouts.clone(),
            layout_labels: (0..self.cfg.keyboard.layouts.len())
                .map(|i| self.cfg.keyboard.label(i))
                .collect(),
            layout: self.layout,
            // The panel's warning is for whatever keeps the configuration
            // from being used, rules.toml included.
            config_error: self.config_error.clone().or(self.rules_error.clone()),
            config_serial: self.config_serial,
            switcher: self.focus_cycle.as_ref().and_then(|c| {
                Some(ipc::SwitcherState {
                    output: c.output,
                    // Without the ones closed or hidden since it began.
                    windows: c
                        .order
                        .iter()
                        .copied()
                        .filter(|id| self.visible_id(*id))
                        .collect(),
                    selected: *c.order.get(c.pos)?,
                })
            }),
        }
    }

    pub fn broadcast_state(&mut self) {
        let state = self.ipc_state();

        if self.last_state.as_ref() != Some(&state) {
            self.ipc.broadcast(&ipc::Reply::State(state.clone()));
            self.last_state = Some(state);
        }
    }
}

/// Keep a floating window fully inside `work` (less the room for its
/// border) when it fits, and at least its top-left corner inside when it
/// does not.
fn keep_reachable(mut r: Rect, work: Rect, border: i32) -> Rect {
    let inner = work.inset(border);
    r.x = r.x.min(inner.right() - r.w).max(inner.x);
    r.y = r.y.min(inner.bottom() - r.h).max(inner.y);
    r
}
