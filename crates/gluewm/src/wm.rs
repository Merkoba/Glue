//! Window management policy.
//!
//! Event handlers (see `dispatch.rs`) only mutate the model in this file.
//! River then starts a manage sequence, in which `Wm::manage` runs queued
//! actions and sends the difference between the model and what river was
//! last told; a render sequence follows, in which `Wm::render` does the same
//! for positions, borders, visibility and stacking. Nothing is ever sent to
//! river outside those two functions, which is what the protocol demands.

use crate::deco::{Deco, Globals, Look, PointerState};
use crate::geom::{self, DragTarget, OpenEdges, Rect};
use crate::ipc_server::IpcServer;
use crate::keys;
use crate::protocol::input::river_input_device_v1::RiverInputDeviceV1;
use crate::protocol::input::river_input_manager_v1::RiverInputManagerV1;
use crate::protocol::layer_shell::river_layer_shell_output_v1::RiverLayerShellOutputV1;
use crate::protocol::layer_shell::river_layer_shell_seat_v1::RiverLayerShellSeatV1;
use crate::protocol::layer_shell::river_layer_shell_v1::RiverLayerShellV1;
use crate::protocol::libinput::river_libinput_config_v1::RiverLibinputConfigV1;
use crate::protocol::libinput::river_libinput_device_v1::RiverLibinputDeviceV1;
use crate::protocol::wm::river_node_v1::RiverNodeV1;
use crate::protocol::wm::river_output_v1::RiverOutputV1;
use crate::protocol::wm::river_pointer_binding_v1::RiverPointerBindingV1;
use crate::protocol::wm::river_seat_v1::{Modifiers, RiverSeatV1};
use crate::protocol::wm::river_shell_surface_v1::RiverShellSurfaceV1;
use crate::protocol::wm::river_window_manager_v1::RiverWindowManagerV1;
use crate::protocol::wm::river_window_v1::{Capabilities, Edges, RiverWindowV1};
use crate::protocol::xkb_bindings::river_xkb_binding_v1::RiverXkbBindingV1;
use crate::protocol::xkb_bindings::river_xkb_bindings_v1::RiverXkbBindingsV1;
use crate::protocol::xkb_config::river_xkb_config_v1::RiverXkbConfigV1;
use crate::protocol::xkb_config::river_xkb_keyboard_v1::RiverXkbKeyboardV1;
use crate::protocol::xkb_config::river_xkb_keymap_v1::RiverXkbKeymapV1;
use glue_common::config::Color;
use glue_common::ipc;
use glue_common::{process, Action, Config, Direction, SnapZone};
use std::os::fd::OwnedFd;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_pointer::WlPointer;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::QueueHandle;
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{
    Shape, WpCursorShapeDeviceV1,
};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1;
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

pub type Id = u64;

// Linux input event codes of the mouse buttons.
pub const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

// river_window_v1.edges
pub const EDGE_TOP: u32 = 1;
pub const EDGE_BOTTOM: u32 = 2;
pub const EDGE_LEFT: u32 = 4;
pub const EDGE_RIGHT: u32 = 8;
pub const EDGE_ALL: u32 = EDGE_TOP | EDGE_BOTTOM | EDGE_LEFT | EDGE_RIGHT;

/// Pointer travel before dragging a snapped window pulls it loose.
const UNSNAP_DISTANCE: i32 = 12;

/// Offset between windows that would otherwise open exactly on top of each other.
const CASCADE_STEP: i32 = 36;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Floating,
    Snapped(SnapZone),
    Maximized,
}

pub struct Output {
    pub id: Id,
    pub proxy: RiverOutputV1,
    pub layer: Option<RiverLayerShellOutputV1>,
    pub wl_name: Option<u32>,
    pub rect: Rect,
    /// Area left over by panels, as reported by river's layer shell.
    pub work: Option<Rect>,
    pub workspace: u32,
}

impl Output {
    pub fn new(id: Id, proxy: RiverOutputV1) -> Output {
        Output {
            id,
            proxy,
            layer: None,
            wl_name: None,
            rect: Rect::default(),
            work: None,
            workspace: 0,
        }
    }

    pub fn work_area(&self) -> Rect {
        match self.work {
            Some(w) if w.w > 0 && w.h > 0 => w,
            _ => self.rect,
        }
    }

    fn usable(&self) -> bool {
        self.rect.w > 0 && self.rect.h > 0
    }
}

/// What river was last told about a window, so only changes are sent.
#[derive(Default)]
pub struct Sent {
    pub init: bool,
    pub bounds: Option<(i32, i32)>,
    pub proposed: Option<(i32, i32)>,
    pub fullscreen: Option<Id>,
    pub maximized: bool,
    pub tiled: u32,
    pub resizing: bool,
    pub pos: Option<(i32, i32)>,
    /// Edges, width and color.
    pub border: Option<(u32, i32, Color)>,
    pub shown: Option<bool>,
}

pub struct Window {
    pub id: Id,
    pub proxy: RiverWindowV1,
    pub node: RiverNodeV1,
    pub app_id: String,
    pub title: String,
    pub pid: i32,
    pub parent: Option<Id>,
    /// min_w, min_h, max_w, max_h; 0 means no preference.
    pub hints: (i32, i32, i32, i32),
    pub output: Option<Id>,
    pub workspace: u32,
    /// Geometry of the window content when floating. Also what the window
    /// returns to when it is unsnapped or unmaximized.
    pub float: Rect,
    pub mode: Mode,
    pub fullscreen: bool,
    pub minimized: bool,
    pub above: bool,
    pub sticky: bool,
    /// False until the window reported its first size and was positioned.
    pub placed: bool,
    /// Content size last reported by river.
    pub actual: Option<(i32, i32)>,
    /// Edges being dragged by an interactive resize, if one is running.
    pub resize_edges: Option<u32>,
    /// The client leaves its title bar to us (see `Wm::titlebar`).
    pub wants_titlebar: bool,
    pub deco: Option<Deco>,
    pub sent: Sent,
}

impl Window {
    fn new(id: Id, proxy: RiverWindowV1, node: RiverNodeV1) -> Window {
        Window {
            id,
            proxy,
            node,
            app_id: String::new(),
            title: String::new(),
            pid: 0,
            parent: None,
            hints: (0, 0, 0, 0),
            output: None,
            workspace: 0,
            float: Rect::default(),
            mode: Mode::Floating,
            fullscreen: false,
            minimized: false,
            above: false,
            sticky: false,
            placed: false,
            actual: None,
            resize_edges: None,
            wants_titlebar: false,
            deco: None,
            sent: Sent::default(),
        }
    }

    /// Where the window content is on screen right now, as far as river has
    /// been told and has reported; `None` before both are known.
    fn shown_rect(&self) -> Option<Rect> {
        let (pos, size) = (self.sent.pos?, self.actual?);
        Some(Rect::new(pos.0, pos.1, size.0, size.1))
    }

    /// Like `shown_rect`, with the floating geometry standing in for
    /// whatever is not known yet.
    fn shown_or_float_rect(&self) -> Rect {
        let (x, y) = self.sent.pos.unwrap_or((self.float.x, self.float.y));
        let (w, h) = self.actual.unwrap_or((self.float.w, self.float.h));
        Rect::new(x, y, w, h)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerFocus {
    None,
    NonExclusive,
    Exclusive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerAction {
    Move,
    Resize,
}

pub enum Op {
    Move {
        window: Id,
        /// Window origin and pointer position when the drag started.
        origin: (i32, i32),
        start_ptr: (i32, i32),
        /// Geometry at drag start, used to pull a snapped window loose.
        start_rect: Rect,
        target: Option<DragTarget>,
    },
    Resize {
        window: Id,
        edges: u32,
        start: Rect,
    },
}

impl Op {
    fn window(&self) -> Id {
        match self {
            Op::Move { window, .. } | Op::Resize { window, .. } => *window,
        }
    }
}

pub struct Seat {
    pub id: Id,
    pub proxy: RiverSeatV1,
    pub layer: Option<RiverLayerShellSeatV1>,
    pub wl_name: Option<u32>,
    pub pointer_pos: (i32, i32),
    pub pointer_output: Option<Id>,
    pub hovered: Option<Id>,
    pub op: Option<Op>,
    pub op_start_pending: bool,
    pub op_end_pending: bool,
    pub layer_focus: LayerFocus,
    /// Focus last sent to river; `None` means it must be (re)sent.
    pub sent_focus: Option<Option<Id>>,
    pub key_bindings: Vec<RiverXkbBindingV1>,
    pub pointer_bindings: Vec<RiverPointerBindingV1>,
    pub bindings_built: bool,
    pub bindings_enabled: bool,
    pub cursor: Option<Shape>,
    pub theme_sent: bool,
}

impl Seat {
    pub fn new(id: Id, proxy: RiverSeatV1) -> Seat {
        Seat {
            id,
            proxy,
            layer: None,
            wl_name: None,
            pointer_pos: (0, 0),
            pointer_output: None,
            hovered: None,
            op: None,
            op_start_pending: false,
            op_end_pending: false,
            layer_focus: LayerFocus::None,
            sent_focus: None,
            key_bindings: Vec::new(),
            pointer_bindings: Vec::new(),
            bindings_built: false,
            bindings_enabled: false,
            cursor: None,
            theme_sent: false,
        }
    }

    /// Take the seat's key and pointer bindings back from river.
    fn destroy_bindings(&mut self) {
        for b in self.key_bindings.drain(..) {
            b.destroy();
        }

        for b in self.pointer_bindings.drain(..) {
            b.destroy();
        }
    }
}

pub struct WlSeatEntry {
    pub name: u32,
    pub seat: WlSeat,
    pub pointer: Option<WlPointer>,
    pub shape_device: Option<WpCursorShapeDeviceV1>,
    pub deco_pointer: PointerState,
}

pub struct WlOutputEntry {
    pub name: u32,
    pub output: WlOutput,
    pub connector: Option<String>,
    pub scale: i32,
}

/// The translucent rectangle shown while dragging into a snap zone.
#[derive(Default)]
pub struct Preview {
    pub surface: Option<WlSurface>,
    pub shell: Option<RiverShellSurfaceV1>,
    pub node: Option<RiverNodeV1>,
    pub viewport: Option<WpViewport>,
    pub buffer: Option<WlBuffer>,
    pub buffer_color: Option<Color>,
    /// Rectangle to show and the window it belongs under.
    pub want: Option<(Rect, Id)>,
    pub shown: Option<(Rect, Id)>,
}

pub struct XkbKeyboard {
    pub proxy: RiverXkbKeyboardV1,
    pub configured: bool,
}

#[derive(Default)]
pub struct LibinputCaps {
    pub tap: bool,
    pub natural_scroll: bool,
    pub dwt: bool,
}

pub struct LibinputDevice {
    pub proxy: RiverLibinputDeviceV1,
    pub caps: LibinputCaps,
    pub ready: bool,
}

pub struct Keymap {
    pub proxy: RiverXkbKeymapV1,
    pub ok: bool,
    pub _fd: OwnedFd,
}

pub struct Wm {
    pub qh: QueueHandle<Wm>,
    pub cfg: Config,
    pub config_error: Option<String>,
    /// Number of config reloads so far, reported over IPC.
    pub config_serial: u32,
    pub running: bool,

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

    // Model.
    pub outputs: Vec<Output>,
    pub windows: Vec<Window>,
    pub seats: Vec<Seat>,
    /// Window ids from bottom to top, before the always-above split.
    pub stack: Vec<Id>,
    pub stack_dirty: bool,
    pub focus: Option<Id>,
    /// Focus moved since the last manage sequence; see `manage`.
    focus_changed: bool,
    pub active_output: Option<Id>,
    pub default_layer_output: Option<Id>,
    pub pending_actions: Vec<(Action, Option<Id>)>,
    pub pending_close: Vec<Id>,
    pub preview: Preview,
    next_id: Id,

    // Input configuration.
    pub keyboards: Vec<XkbKeyboard>,
    pub keymap: Option<Keymap>,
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
        Wm {
            qh,
            cfg,
            config_error,
            config_serial: 0,
            running: true,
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
            outputs: Vec::new(),
            windows: Vec::new(),
            seats: Vec::new(),
            stack: Vec::new(),
            stack_dirty: false,
            focus: None,
            focus_changed: false,
            active_output: None,
            default_layer_output: None,
            pending_actions: Vec::new(),
            pending_close: Vec::new(),
            preview: Preview::default(),
            next_id: 1,
            keyboards: Vec::new(),
            keymap: None,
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
    /// draw their own header, or want none.
    fn titlebar(&self, w: &Window) -> i32 {
        if w.wants_titlebar && !w.fullscreen {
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
    }

    pub fn remove_window(&mut self, id: Id) {
        let Some(pos) = self.windows.iter().position(|w| w.id == id) else {
            return;
        };

        let w = self.windows.remove(pos);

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

        if let Some(layer) = seat.layer {
            layer.destroy();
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
        self.focus = id;

        if let Some(out) = id.and_then(|id| self.window(id)).and_then(|w| w.output) {
            self.active_output = Some(out);
        }

        self.invalidate_focus();
        self.focus_changed = true;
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

    fn move_window_to_output(&mut self, id: Id, to: Id) {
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

    fn clamp_workspaces(&mut self) {
        let count = self.cfg.general.workspaces;

        for o in &mut self.outputs {
            o.workspace = o.workspace.min(count - 1);
        }

        for w in &mut self.windows {
            w.workspace = w.workspace.min(count - 1);
        }
    }

    fn resolve_workspace(&self, current: u32, dir: Direction) -> u32 {
        let count = self.cfg.general.workspaces;
        let wrap = self.cfg.general.wrap_workspaces;

        match dir {
            Direction::Index(i) => i.min(count - 1),
            Direction::Next if current + 1 < count => current + 1,
            Direction::Next if wrap => 0,
            Direction::Prev if current > 0 => current - 1,
            Direction::Prev if wrap => count - 1,
            _ => current,
        }
    }

    fn neighbour_output(&self, from: Id, dir: Direction) -> Option<Id> {
        let mut ids: Vec<(i32, i32, Id)> = self
            .outputs
            .iter()
            .map(|o| (o.rect.x, o.rect.y, o.id))
            .collect();

        if ids.len() < 2 {
            return None;
        }

        ids.sort();
        let pos = ids.iter().position(|(_, _, id)| *id == from)?;
        let n = ids.len();

        let next = match dir {
            Direction::Next => (pos + 1) % n,
            Direction::Prev => (pos + n - 1) % n,
            Direction::Index(i) => (i as usize).min(n - 1),
        };

        Some(ids[next].2)
    }

    // ----- actions -------------------------------------------------------

    pub fn queue_action(&mut self, action: Action, window: Option<Id>) {
        self.pending_actions.push((action, window));
    }

    fn run_action(&mut self, action: Action, window: Option<Id>) {
        // Actions on a window apply to the given one, else the focused one.
        let target = window
            .or(self.focus)
            .filter(|id| self.window(*id).is_some());

        match action {
            Action::None => {}
            Action::Workspace(dir) => self.switch_workspace(dir),
            Action::FocusNext => self.cycle_focus(1),
            Action::FocusPrev => self.cycle_focus(-1),
            Action::NextLayout => {
                let n = self.cfg.keyboard.layouts.len() as u32;
                self.set_layout((self.layout + 1) % n.max(1));
            }
            Action::Layout(i) => self.set_layout(i),
            Action::Spawn(cmd) => process::spawn_shell(&cmd),
            Action::Reload => self.reload_config(),
            Action::Exit => {
                if let Some(wm) = &self.wm {
                    wm.exit_session();
                }
            }
            // The rest act on a window and do nothing without one.
            Action::Snap(_)
            | Action::Maximize
            | Action::Fullscreen
            | Action::Minimize
            | Action::Close
            | Action::ToggleAbove
            | Action::ToggleSticky
            | Action::Center
            | Action::MoveToWorkspace(_)
            | Action::MoveToOutput(_)
            | Action::Activate
            | Action::ActivateOrMinimize => {
                if let Some(id) = target {
                    self.run_window_action(action, id);
                }
            }
        }
    }

    /// Run one of the actions that act on a window.
    fn run_window_action(&mut self, action: Action, id: Id) {
        match action {
            Action::Snap(zone) => {
                self.set_mode(id, Mode::Snapped(zone));
                self.raise(id);
            }
            Action::Maximize => {
                let maximized = self.window(id).is_some_and(|w| w.mode == Mode::Maximized);

                self.set_mode(
                    id,
                    if maximized {
                        Mode::Floating
                    } else {
                        Mode::Maximized
                    },
                );

                self.raise(id);
            }
            Action::Fullscreen => {
                if let Some(w) = self.window_mut(id) {
                    w.fullscreen = !w.fullscreen;
                }

                self.focus_and_raise(id);
            }
            Action::Minimize => self.minimize(id),
            Action::Close => {
                if !self.pending_close.contains(&id) {
                    self.pending_close.push(id);
                }
            }
            Action::ToggleAbove => {
                if let Some(w) = self.window_mut(id) {
                    w.above = !w.above;
                    self.stack_dirty = true;
                }
            }
            Action::ToggleSticky => self.toggle_sticky(id),
            Action::Center => self.center(id),
            Action::MoveToWorkspace(dir) => self.move_to_workspace(id, dir),
            Action::MoveToOutput(dir) => {
                let from = self.window(id).and_then(|w| w.output);

                if let Some(to) = from.and_then(|from| self.neighbour_output(from, dir)) {
                    self.move_window_to_output(id, to);
                    self.focus_and_raise(id);
                }
            }
            Action::Activate => self.activate(id),
            Action::ActivateOrMinimize => {
                if self.focus == Some(id) && self.visible_id(id) {
                    self.minimize(id);
                } else {
                    self.activate(id);
                }
            }
            // Not window actions; `run_action` handles them itself.
            Action::None
            | Action::Workspace(_)
            | Action::FocusNext
            | Action::FocusPrev
            | Action::NextLayout
            | Action::Layout(_)
            | Action::Spawn(_)
            | Action::Reload
            | Action::Exit => {}
        }
    }

    /// Show another workspace on the active output.
    fn switch_workspace(&mut self, dir: Direction) {
        let Some(out) = self.fallback_output() else {
            return;
        };

        let current = self.output(out).map_or(0, |o| o.workspace);
        let next = self.resolve_workspace(current, dir);

        if next == current {
            return;
        }

        if let Some(o) = self.output_mut(out) {
            o.workspace = next;
        }

        let top = self.top_visible_on(out);
        self.set_focus(top);
        self.active_output = Some(out);
    }

    /// Send a window to another workspace of its output, and follow it there.
    fn move_to_workspace(&mut self, id: Id, dir: Direction) {
        let Some(w) = self.window(id) else { return };
        let (ws, sticky) = (w.workspace, w.sticky);
        let Some(out) = w.output else { return };
        let shown = self.output(out).map_or(0, |o| o.workspace);

        // Counted from where the window is, which is not the workspace on
        // screen when the request names a window (panel, gluectl -w). A
        // sticky one is on all of them.
        let current = if sticky { shown } else { ws };

        let next = self.resolve_workspace(current, dir);

        if next == current {
            return;
        }

        if let Some(w) = self.window_mut(id) {
            w.workspace = next;
        }

        // Follow the window, as a taskbar-less move would otherwise make it
        // vanish from view.
        if let Some(o) = self.output_mut(out) {
            o.workspace = next;
        }

        self.focus_and_raise(id);
    }

    fn toggle_sticky(&mut self, id: Id) {
        let shown = self
            .window(id)
            .and_then(|w| self.output_of(w))
            .map_or(0, |o| o.workspace);

        if let Some(w) = self.window_mut(id) {
            w.sticky = !w.sticky;

            // A window that stops being sticky stays where it is seen.
            w.workspace = shown;
        }
    }

    /// Float a window in the middle of its output's work area.
    fn center(&mut self, id: Id) {
        self.set_mode(id, Mode::Floating);

        let work = self
            .window(id)
            .and_then(|w| self.output_of(w))
            .map(|o| o.work_area());

        let bar = self.titlebar_of(id);

        if let (Some(work), Some(w)) = (work, self.window_mut(id)) {
            let work = work.shrink_top(bar);
            w.float.x = work.x + (work.w - w.float.w) / 2;
            w.float.y = work.y + (work.h - w.float.h) / 2;
        }

        self.raise(id);
    }

    fn minimize(&mut self, id: Id) {
        let out = self.window(id).and_then(|w| w.output);

        if let Some(w) = self.window_mut(id) {
            w.minimized = true;
            w.fullscreen = false;
        }

        if self.focus == Some(id) {
            let next = out.and_then(|o| self.top_visible_on(o));
            self.set_focus(next);
        }
    }

    fn activate(&mut self, id: Id) {
        let Some(w) = self.window_mut(id) else { return };
        w.minimized = false;
        let (out, ws, sticky) = (w.output, w.workspace, w.sticky);

        if let Some(o) = out.and_then(|o| self.output_mut(o)) {
            if !sticky {
                o.workspace = ws;
            }
        }

        self.focus_and_raise(id);
    }

    fn cycle_focus(&mut self, step: i32) {
        let Some(out) = self.fallback_output() else {
            return;
        };

        let mut ids: Vec<Id> = self
            .windows
            .iter()
            .filter(|w| w.output == Some(out) && self.is_visible(w))
            .map(|w| w.id)
            .collect();

        if ids.is_empty() {
            return;
        }

        ids.sort_unstable();
        let n = ids.len() as i32;

        let next = match self.focus.and_then(|f| ids.iter().position(|id| *id == f)) {
            Some(pos) => (pos as i32 + step).rem_euclid(n) as usize,
            None => 0,
        };

        self.focus_and_raise(ids[next]);
    }

    pub fn reload_config(&mut self) {
        let (cfg, error) = Config::load();

        if let Some(e) = &error {
            log::error!("config: {e}");
        }

        let keyboard_changed = cfg.keyboard != self.cfg.keyboard;
        self.cfg = cfg;
        self.config_error = error;
        self.config_serial = self.config_serial.wrapping_add(1);
        self.clamp_workspaces();

        for seat in &mut self.seats {
            seat.destroy_bindings();
            seat.bindings_built = false;
            seat.bindings_enabled = false;
            seat.theme_sent = false;
        }

        if keyboard_changed {
            self.layout = 0;
            self.rebuild_keymap();
        }

        self.apply_input_config();
        log::info!("configuration reloaded");
    }

    // ----- pointer operations --------------------------------------------

    pub fn start_move(&mut self, seat_id: Id, window: Id) {
        let Some(w) = self.window(window) else { return };

        if w.fullscreen || !w.placed {
            return;
        }

        let start_rect = w.shown_or_float_rect();

        let Some(seat) = self.seat_mut(seat_id) else {
            return;
        };

        if seat.op.is_some() {
            return;
        }

        seat.op = Some(Op::Move {
            window,
            origin: (start_rect.x, start_rect.y),
            start_ptr: seat.pointer_pos,
            start_rect,
            target: None,
        });

        seat.op_start_pending = true;
        self.focus_and_raise(window);
        self.set_cursor(seat_id, Some(Shape::Grabbing));
    }

    pub fn start_resize(&mut self, seat_id: Id, window: Id, edges: Option<u32>) {
        let Some(w) = self.window(window) else { return };

        if w.fullscreen || !w.placed {
            return;
        }

        let Some(start) = w.shown_rect() else { return };

        let Some(seat) = self.seat(seat_id) else {
            return;
        };

        if seat.op.is_some() {
            return;
        }

        let edges = edges.filter(|e| *e != 0).unwrap_or_else(|| {
            // Resize from the corner of the window nearest to the pointer.
            let (cx, cy) = start.center();
            let (px, py) = seat.pointer_pos;

            (if px < cx { EDGE_LEFT } else { EDGE_RIGHT })
                | (if py < cy { EDGE_TOP } else { EDGE_BOTTOM })
        });

        if let Some(w) = self.window_mut(window) {
            w.mode = Mode::Floating;
            w.float = start;
            w.resize_edges = Some(edges);
        }

        if let Some(seat) = self.seat_mut(seat_id) {
            seat.op = Some(Op::Resize {
                window,
                edges,
                start,
            });

            seat.op_start_pending = true;
        }

        self.focus_and_raise(window);
        self.set_cursor(seat_id, Some(resize_cursor(edges)));
    }

    /// The pointer moved by (`dx`, `dy`) since the running move or resize
    /// of a seat started.
    pub fn op_delta(&mut self, seat_id: Id, dx: i32, dy: i32) {
        match self.seat(seat_id).and_then(|s| s.op.as_ref()) {
            Some(&Op::Resize {
                window,
                edges,
                start,
            }) => self.resize_delta(window, edges, start, dx, dy),
            Some(&Op::Move {
                window,
                origin,
                start_ptr,
                start_rect,
                ..
            }) => self.move_delta(seat_id, window, origin, start_ptr, start_rect, (dx, dy)),
            None => {}
        }
    }

    /// Resize `window` from its geometry at the start of the drag.
    fn resize_delta(&mut self, window: Id, edges: u32, start: Rect, dx: i32, dy: i32) {
        // Which edge of each axis is being dragged, if any.
        let drag_right = edges & EDGE_RIGHT != 0;
        let drag_left = !drag_right && edges & EDGE_LEFT != 0;
        let drag_bottom = edges & EDGE_BOTTOM != 0;
        let drag_top = !drag_bottom && edges & EDGE_TOP != 0;

        // Where the dragged edges would land without magnetism; an axis
        // that is not being resized keeps its start edges.
        let mut left = start.x + if drag_left { dx } else { 0 };
        let mut right = start.right() + if drag_right { dx } else { 0 };
        let mut top = start.y + if drag_top { dy } else { 0 };
        let mut bottom = start.bottom() + if drag_bottom { dy } else { 0 };

        // The dragged edges stick to the screen edges and the panel of the
        // monitor the dragged edge or corner is on, falling back to the
        // window's monitor when it is off every screen.
        let (cx, cy) = start.center();

        let probe_x = match (drag_right, drag_left) {
            (true, _) => right,
            (_, true) => left,
            _ => cx,
        };

        let probe_y = match (drag_bottom, drag_top) {
            (true, _) => bottom,
            (_, true) => top,
            _ => cy,
        };

        let bar = self.titlebar_of(window);

        let area = self
            .output_at(probe_x, probe_y)
            .or_else(|| self.output_at(cx, cy))
            .and_then(|o| self.output(o))
            .map(|o| self.float_area(o, bar));

        if let Some(area) = area {
            let strength = self.cfg.snap.magnet;

            if drag_right {
                right = geom::magnet_edge(right, area.x, area.right(), strength);
            } else if drag_left {
                left = geom::magnet_edge(left, area.x, area.right(), strength);
            }

            if drag_bottom {
                bottom = geom::magnet_edge(bottom, area.y, area.bottom(), strength);
            } else if drag_top {
                top = geom::magnet_edge(top, area.y, area.bottom(), strength);
            }
        }

        let Some(w) = self.window_mut(window) else {
            return;
        };

        let mut r = start;
        (r.w, r.h) = geom::clamp_size(right - left, bottom - top, w.hints);

        // The edge opposite to the dragged one stays where it was.
        if edges & EDGE_LEFT != 0 {
            r.x = start.right() - r.w;
        }

        if edges & EDGE_TOP != 0 {
            r.y = start.bottom() - r.h;
        }

        w.float = r;
    }

    /// Move `window` along with the pointer, pulling it loose when it was
    /// snapped or maximized, and work out where dropping it now would snap it.
    fn move_delta(
        &mut self,
        seat_id: Id,
        window: Id,
        mut origin: (i32, i32),
        start_ptr: (i32, i32),
        start_rect: Rect,
        (dx, dy): (i32, i32),
    ) {
        let ptr = (start_ptr.0 + dx, start_ptr.1 + dy);
        let Some(w) = self.window(window) else { return };
        let bar = self.titlebar(w);
        let pulled_loose = w.mode != Mode::Floating;

        if pulled_loose {
            if dx.abs().max(dy.abs()) < UNSNAP_DISTANCE {
                return;
            }

            // Pull the window loose at its floating size, keeping the
            // pointer at the same relative horizontal spot.
            let fw = w.float.w.max(1);
            let fh = w.float.h.max(1);
            let frac = (start_ptr.0 - start_rect.x) as f64 / start_rect.w.max(1) as f64;
            let ox = start_ptr.0 - (frac.clamp(0.0, 1.0) * fw as f64) as i32;
            let mut oy = start_rect.y;

            if start_ptr.1 >= oy + fh {
                oy = start_ptr.1 - fh / 2;
            }

            origin = (ox, oy);
        }

        // Size used for magnetism: after pulling loose the window is about
        // to return to its floating size.
        let size = if pulled_loose {
            (w.float.w, w.float.h)
        } else {
            w.actual.unwrap_or((w.float.w, w.float.h))
        };

        let target = self.drag_target_at(ptr);
        let out = self.output_at(ptr.0, ptr.1).and_then(|o| self.output(o));
        let mut pos = (origin.0 + dx, origin.1 + dy);

        self.preview.want = match (target, out) {
            (Some(DragTarget::Maximize), Some(out)) => Some((out.work_area(), window)),
            (Some(DragTarget::Zone(z)), Some(out)) => {
                Some((self.snapped_rect(out.work_area(), z), window))
            }
            // Away from the snapping edges the window sticks to the edges
            // of the area it may fill instead.
            (None, Some(out)) => {
                pos = geom::magnet(pos, size, self.float_area(out, bar), self.cfg.snap.magnet);
                None
            }
            (_, None) => None,
        };

        if let Some(w) = self.window_mut(window) {
            if pulled_loose {
                w.mode = Mode::Floating;
            }

            w.float.x = pos.0;
            w.float.y = pos.1;
        }

        if let Some(Op::Move {
            origin: o,
            target: t,
            ..
        }) = self.seat_mut(seat_id).and_then(|s| s.op.as_mut())
        {
            *o = origin;
            *t = target;
        }
    }

    fn drag_target_at(&self, ptr: (i32, i32)) -> Option<DragTarget> {
        let out = self.output(self.output_at(ptr.0, ptr.1)?)?;
        let r = out.rect;

        // An edge is open unless another monitor continues right behind it.
        let blocked = |x: i32, y: i32| {
            self.outputs
                .iter()
                .any(|o| o.id != out.id && o.rect.contains(x, y))
        };

        let open = OpenEdges {
            top: !blocked(ptr.0, r.y - 1),
            bottom: !blocked(ptr.0, r.bottom()),
            left: !blocked(r.x - 1, ptr.1),
            right: !blocked(r.right(), ptr.1),
        };

        geom::drag_target(
            r,
            ptr.0,
            ptr.1,
            self.cfg.snap.edge_threshold,
            self.cfg.snap.corner_size,
            open,
            self.cfg.snap.top_maximizes,
        )
    }

    /// All buttons were released: finish whatever was being dragged.
    pub fn op_release(&mut self, seat_id: Id) {
        let Some(seat) = self.seat_mut(seat_id) else {
            return;
        };

        let Some(op) = seat.op.take() else { return };
        seat.op_end_pending = true;
        let ptr = seat.pointer_pos;

        match op {
            Op::Move { window, target, .. } => {
                self.preview.want = None;

                // The pointer position event may lag behind the last delta;
                // the drop monitor is still the one under the pointer.
                if let Some(out) = self.output_at(ptr.0, ptr.1) {
                    self.move_window_to_output_keep_position(window, out);
                }

                match target {
                    Some(DragTarget::Zone(z)) => self.set_mode(window, Mode::Snapped(z)),
                    Some(DragTarget::Maximize) => self.set_mode(window, Mode::Maximized),
                    None => {}
                }
            }
            Op::Resize { window, .. } => {
                if let Some(w) = self.window_mut(window) {
                    w.resize_edges = None;

                    // Settle on what the client actually ended up with.
                    if let Some(rect) = w.shown_rect() {
                        w.float = rect;
                    }
                }
            }
        }

        self.set_cursor(seat_id, Some(Shape::Default));
    }

    /// After a drag the window belongs to the monitor it was dropped on, but
    /// its position was chosen by the user and must not be touched.
    fn move_window_to_output_keep_position(&mut self, id: Id, to: Id) {
        let Some(ws) = self.output(to).map(|o| o.workspace) else {
            return;
        };

        let Some(w) = self.window_mut(id) else { return };

        if w.output != Some(to) {
            w.output = Some(to);
            w.workspace = ws;
            w.sent.fullscreen = None;
        }

        self.active_output = Some(to);
    }

    pub fn set_cursor(&mut self, seat_id: Id, shape: Option<Shape>) {
        let Some(seat) = self.seat_mut(seat_id) else {
            return;
        };

        if seat.cursor == shape {
            return;
        }

        seat.cursor = shape;

        let (Some(shape), Some(name)) = (shape, seat.wl_name) else {
            return;
        };

        let Some(entry) = self.wl_seats.iter_mut().find(|e| e.name == name) else {
            return;
        };

        if entry.shape_device.is_none() {
            if let (Some(mgr), Some(pointer)) = (&self.cursor_shapes, &entry.pointer) {
                entry.shape_device = Some(mgr.get_pointer(pointer, &self.qh, ()));
            }
        }

        if let Some(dev) = &entry.shape_device {
            // River ignores the serial for the window manager's cursor.
            dev.set_shape(0, shape);
        }
    }

    pub fn pointer_moved(&mut self, seat_id: Id, x: i32, y: i32) {
        let out = self.output_at(x, y);

        let Some(seat) = self.seat_mut(seat_id) else {
            return;
        };

        seat.pointer_pos = (x, y);

        if seat.pointer_output != out {
            seat.pointer_output = out;

            if out.is_some() {
                self.active_output = out;
            }
        }
    }

    // ----- manage sequence -----------------------------------------------

    pub fn manage(&mut self) {
        let Some(wm) = self.wm.clone() else { return };
        self.ensure_layer_objects();
        self.adopt_orphans();
        let actions = std::mem::take(&mut self.pending_actions);

        for (action, window) in actions {
            self.run_action(action, window);
        }

        // Focus must point at something the user can see.
        if !self.focus.is_some_and(|id| self.visible_id(id)) {
            let next = self.fallback_output().and_then(|o| self.top_visible_on(o));

            if next != self.focus {
                self.set_focus(next);
            }
        }

        // Only decided here, not when the focus moves: a new window takes the
        // focus before river says whose dialog it is, and a dialog must not
        // throw its own fullscreen parent out of fullscreen.
        if std::mem::take(&mut self.focus_changed) {
            if let Some(id) = self.focus {
                self.leave_fullscreen_of_others(id);
            }
        }

        // New layer surfaces without an output of their own (rofi, menus)
        // open on the active monitor.
        if let Some(active) = self.fallback_output() {
            if self.default_layer_output != Some(active) {
                if let Some(layer) = self.output(active).and_then(|o| o.layer.as_ref()) {
                    layer.set_default();
                    self.default_layer_output = Some(active);
                }
            }
        }

        for id in std::mem::take(&mut self.pending_close) {
            if let Some(w) = self.window(id) {
                w.proxy.close();
            }
        }

        self.manage_seats();
        self.manage_windows();
        wm.manage_finish();
    }

    fn ensure_layer_objects(&mut self) {
        let Some(shell) = self.layer_shell.clone() else {
            return;
        };

        for o in &mut self.outputs {
            if o.layer.is_none() {
                o.layer = Some(shell.get_output(&o.proxy, &self.qh, o.id));
            }
        }

        for s in &mut self.seats {
            if s.layer.is_none() {
                s.layer = Some(shell.get_seat(&s.proxy, &self.qh, s.id));
            }
        }
    }

    /// Create the pointer and key bindings of the seat at `index` from the
    /// configuration.
    fn build_bindings(&mut self, index: usize) {
        let seat = &self.seats[index];
        let modifier = keys::parse_modifier(&self.cfg.mouse.modifier).unwrap_or(keys::MOD_SUPER);
        let mods = Modifiers::from_bits_truncate(modifier);

        let pointer = [
            (BTN_LEFT, PointerAction::Move),
            (BTN_RIGHT, PointerAction::Resize),
        ]
        .map(|(button, action)| {
            seat.proxy
                .get_pointer_binding(button, mods, &self.qh, (seat.id, action))
        });

        let mut keys_made = Vec::new();

        // `none` takes a default binding away, whatever its key is.
        let parse = |spec: &str, action: &str| -> Result<_, String> {
            Ok(match Action::parse(action)? {
                Action::None => None,
                action => Some((keys::parse(spec)?, action)),
            })
        };

        if let Some(xkb) = &self.xkb_bindings {
            for (spec, action) in &self.cfg.bindings {
                let (parsed, action) = match parse(spec, action) {
                    Ok(Some(binding)) => binding,
                    Ok(None) => continue,
                    Err(e) => {
                        log::warn!("binding {spec:?}: {e}");
                        continue;
                    }
                };

                for sym in parsed.keysyms {
                    keys_made.push(xkb.get_xkb_binding(
                        &seat.proxy,
                        sym,
                        Modifiers::from_bits_truncate(parsed.modifiers),
                        &self.qh,
                        action.clone(),
                    ));
                }
            }
        }

        let seat = &mut self.seats[index];

        // Without the xkb global this runs again next sequence; the bindings
        // of the previous attempt must not pile up in river.
        seat.destroy_bindings();

        seat.pointer_bindings = pointer.into();
        seat.key_bindings = keys_made;
        seat.bindings_built = self.xkb_bindings.is_some();
        seat.bindings_enabled = false;
    }

    fn manage_seats(&mut self) {
        for i in 0..self.seats.len() {
            if !self.seats[i].bindings_built {
                self.build_bindings(i);
            }

            let focus = self.focus;

            let focus_proxy = focus
                .and_then(|id| self.window(id))
                .map(|w| w.proxy.clone());

            let theme = self.cfg.general.cursor_theme.clone();
            let cursor_size = self.cfg.general.cursor_size;
            let seat = &mut self.seats[i];

            if !seat.bindings_enabled {
                for b in &seat.pointer_bindings {
                    b.enable();
                }

                for b in &seat.key_bindings {
                    b.enable();
                }

                seat.bindings_enabled = true;
            }

            if !seat.theme_sent {
                if !theme.is_empty() {
                    seat.proxy.set_xcursor_theme(theme, cursor_size);
                }

                seat.theme_sent = true;
            }

            if seat.op_start_pending {
                seat.op_start_pending = false;

                // River measures the deltas from where the pointer is now.
                // What `start_move` saw can be older: a client's own move
                // request arrives before this sequence's pointer position,
                // and a snapped window would be pulled loose around a spot
                // the pointer left long ago.
                if let Some(Op::Move { start_ptr, .. }) = &mut seat.op {
                    *start_ptr = seat.pointer_pos;
                }

                if seat.op.is_some() {
                    seat.proxy.op_start_pointer();
                }
            }

            if seat.op_end_pending {
                seat.op_end_pending = false;

                if seat.op.is_none() {
                    seat.proxy.op_end();
                }
            }

            // While a layer surface holds exclusive focus river ignores focus
            // requests; keep it pending so it is sent once that ends.
            if seat.layer_focus != LayerFocus::Exclusive && seat.sent_focus != Some(focus) {
                match &focus_proxy {
                    Some(p) => seat.proxy.focus_window(p),
                    None => seat.proxy.clear_focus(),
                }

                seat.sent_focus = Some(focus);
            }
        }
    }

    fn manage_windows(&mut self) {
        for i in 0..self.windows.len() {
            let target = self.target_rect(&self.windows[i]);
            let out = self.output_of(&self.windows[i]);
            let out_proxy = out.map(|o| (o.id, o.proxy.clone()));
            let bar = self.titlebar(&self.windows[i]);

            let bounds = out.map(|o| {
                let area = self.float_area(o, bar);
                (area.w, area.h)
            });

            let w = &mut self.windows[i];

            if !w.sent.init {
                // Ask every client that can to drop its own title bar; those
                // that do get ours (see the decoration_hint handler).
                w.proxy.use_ssd();

                w.proxy.set_capabilities(
                    Capabilities::Maximize | Capabilities::Fullscreen | Capabilities::Minimize,
                );

                w.sent.init = true;
            }

            if let Some(b) = bounds {
                if w.sent.bounds != Some(b) {
                    w.proxy.set_dimension_bounds(b.0, b.1);
                    w.sent.bounds = Some(b);
                }
            }

            let want_fullscreen = if w.fullscreen {
                out_proxy.as_ref().map(|o| o.0)
            } else {
                None
            };

            if want_fullscreen != w.sent.fullscreen {
                match (&out_proxy, want_fullscreen) {
                    (Some((_, proxy)), Some(_)) => {
                        w.proxy.fullscreen(proxy);
                        w.proxy.inform_fullscreen();
                    }
                    _ => {
                        w.proxy.exit_fullscreen();
                        w.proxy.inform_not_fullscreen();

                        // Geometry is undefined after leaving fullscreen:
                        // send size and position again.
                        w.sent.proposed = None;
                        w.sent.pos = None;

                        if !w.placed {
                            w.actual = None;
                        }
                    }
                }

                w.sent.fullscreen = want_fullscreen;
            }

            let maximized = w.mode == Mode::Maximized;

            if maximized != w.sent.maximized {
                if maximized {
                    w.proxy.inform_maximized();
                } else {
                    w.proxy.inform_unmaximized();
                }

                w.sent.maximized = maximized;
            }

            // Snapped windows are told they are tiled so client-drawn
            // shadows and rounded corners go away.
            let tiled = if w.mode == Mode::Floating {
                0
            } else {
                EDGE_ALL
            };

            if tiled != w.sent.tiled {
                w.proxy.set_tiled(Edges::from_bits_truncate(tiled));
                w.sent.tiled = tiled;
            }

            let resizing = w.resize_edges.is_some();

            if resizing != w.sent.resizing {
                if resizing {
                    w.proxy.inform_resize_start();
                } else {
                    w.proxy.inform_resize_end();
                }

                w.sent.resizing = resizing;
            }

            if !w.fullscreen {
                // A new floating window picks its own size first (0x0).
                let want = if !w.placed && w.mode == Mode::Floating {
                    (0, 0)
                } else {
                    (target.w.max(1), target.h.max(1))
                };

                if w.sent.proposed != Some(want) {
                    w.proxy.propose_dimensions(want.0, want.1);
                    w.sent.proposed = Some(want);
                }
            }
        }
    }

    // ----- render sequence -----------------------------------------------

    pub fn render(&mut self) {
        let Some(wm) = self.wm.clone() else { return };
        let need_manage = self.place_new_windows();
        let border = self.cfg.appearance.border_width;
        let focused_color = self.cfg.appearance.border_focused;
        let unfocused_color = self.cfg.appearance.border_unfocused;
        let qh = self.qh.clone();
        let (compositor, shm) = (self.compositor.clone(), self.shm.clone());
        let (single_pixel, viewporter) = (self.single_pixel.clone(), self.viewporter.clone());

        // Title bars need these two; the resize grip the other two as well.
        let globals = match (&compositor, &shm) {
            (Some(compositor), Some(shm)) => Some(Globals {
                compositor,
                shm,
                single_pixel: single_pixel.as_ref(),
                viewporter: viewporter.as_ref(),
                qh: &qh,
            }),
            _ => None,
        };

        for i in 0..self.windows.len() {
            let target = self.target_rect(&self.windows[i]);
            let visible = self.is_visible(&self.windows[i]);
            let focused = self.focus == Some(self.windows[i].id);
            let bar = self.titlebar(&self.windows[i]);
            let scale = self.output_scale(self.windows[i].output);
            let w = &mut self.windows[i];
            let ready = w.actual.is_some() && (w.placed || w.fullscreen);
            let show = visible && ready;

            if bar == 0 {
                if let Some(deco) = w.deco.take() {
                    deco.destroy();
                }
            }

            if w.sent.shown != Some(show) {
                if show {
                    w.proxy.show();
                } else {
                    w.proxy.hide();
                }

                w.sent.shown = Some(show);
            }

            if !show {
                continue;
            }

            let (aw, ah) = w.actual.unwrap_or((target.w, target.h));

            if !w.fullscreen {
                let mut pos = (target.x, target.y);

                // While resizing from the left or top, the opposite edge is
                // the one that must stay put, whatever size the client took.
                if let Some(edges) = w.resize_edges {
                    if edges & EDGE_LEFT != 0 {
                        pos.0 = target.right() - aw;
                    }

                    if edges & EDGE_TOP != 0 {
                        pos.1 = target.bottom() - ah;
                    }
                }

                if w.sent.pos != Some(pos) {
                    w.node.set_position(pos.0, pos.1);
                    w.sent.pos = Some(pos);
                }
            }

            let width = if w.fullscreen || w.mode == Mode::Maximized {
                0
            } else {
                border
            };

            let color = if focused {
                focused_color
            } else {
                unfocused_color
            };

            // The title bar draws the top border itself, around its own top.
            let edges = if bar > 0 {
                EDGE_ALL & !EDGE_TOP
            } else {
                EDGE_ALL
            };

            if w.sent.border != Some((edges, width, color)) {
                if width > 0 {
                    let (r, g, b, a) = color.premultiplied_u32();
                    w.proxy
                        .set_borders(Edges::from_bits_truncate(edges), width, r, g, b, a);
                } else {
                    w.proxy.set_borders(Edges::empty(), 0, 0, 0, 0, 0);
                }

                w.sent.border = Some((edges, width, color));
            }

            if let (true, Some(globals)) = (bar > 0, &globals) {
                let look = Look::new(
                    &self.cfg.appearance,
                    aw,
                    width,
                    color,
                    scale,
                    &w.title,
                    focused,
                    w.mode == Mode::Maximized,
                );

                w.deco
                    .get_or_insert_with(|| Deco::new(&w.proxy, globals))
                    .update(look, ah, globals);
            }
        }

        if self.stack_dirty {
            self.stack_dirty = false;

            for id in self.render_order() {
                if let Some(w) = self.window(id) {
                    w.node.place_top();
                }
            }

            // The preview has to be put back under its window.
            self.preview.shown = self.preview.shown.map(|(r, _)| (r, 0));
        }

        self.render_preview();
        wm.render_finish();

        if need_manage {
            wm.manage_dirty();
        }

        self.broadcast_state();
    }

    /// Position windows that just reported their first size. Returns true
    /// if a manage sequence is needed to shrink an oversized window.
    fn place_new_windows(&mut self) -> bool {
        let border = self.cfg.appearance.border_width;
        let mut need_manage = false;

        for i in 0..self.windows.len() {
            let w = &self.windows[i];

            if w.placed || w.fullscreen {
                continue;
            }

            let Some((aw, ah)) = w.actual else { continue };

            let Some(out) = self.output_of(w) else {
                continue;
            };

            let work = out.work_area().shrink_top(self.titlebar(w));
            let inner = work.inset(border);

            let (fw, fh) = if w.mode == Mode::Floating {
                (aw.min(inner.w), ah.min(inner.h))
            } else {
                // Started maximized or snapped: invent a floating size to
                // return to later.
                (inner.w * 2 / 3, inner.h * 2 / 3)
            };

            // Dialogs open centered on their parent, others on the monitor.
            let anchor = w
                .parent
                .and_then(|p| self.window(p))
                .filter(|p| p.placed && self.is_visible(p))
                .map(Window::shown_or_float_rect);

            let has_parent = anchor.is_some();
            let anchor = anchor.unwrap_or(work);

            let mut rect = Rect::new(
                anchor.x + (anchor.w - fw) / 2,
                anchor.y + (anchor.h - fh) / 2,
                fw,
                fh,
            );

            if !has_parent {
                // Do not stack new windows exactly on top of existing ones.
                for _ in 0..16 {
                    let taken = self.windows.iter().any(|o| {
                        o.id != w.id
                            && o.placed
                            && o.output == w.output
                            && o.mode == Mode::Floating
                            && self.is_visible(o)
                            && (o.float.x, o.float.y) == (rect.x, rect.y)
                    });

                    if !taken {
                        break;
                    }

                    rect.x += CASCADE_STEP;
                    rect.y += CASCADE_STEP;
                }
            }

            let w = &mut self.windows[i];
            w.float = keep_reachable(rect, work, border);
            w.placed = true;

            if w.mode == Mode::Floating && (fw, fh) != (aw, ah) {
                need_manage = true;
            }
        }

        need_manage
    }

    fn render_preview(&mut self) {
        if self.preview.want == self.preview.shown {
            return;
        }

        let color = self.cfg.snap.preview_color;

        if self.preview.surface.is_none() {
            let (Some(wm), Some(comp), Some(viewporter)) =
                (&self.wm, &self.compositor, &self.viewporter)
            else {
                return;
            };

            let surface = comp.create_surface(&self.qh, ());

            // Purely decorative: never take pointer input.
            let region = comp.create_region(&self.qh, ());
            surface.set_input_region(Some(&region));
            region.destroy();
            let shell = wm.get_shell_surface(&surface, &self.qh, ());
            self.preview.node = Some(shell.get_node(&self.qh, ()));
            self.preview.viewport = Some(viewporter.get_viewport(&surface, &self.qh, ()));
            self.preview.shell = Some(shell);
            self.preview.surface = Some(surface);
        }

        if self.preview.buffer_color != Some(color) {
            if let Some(old) = self.preview.buffer.take() {
                old.destroy();
            }

            let Some(spb) = &self.single_pixel else {
                return;
            };

            let (r, g, b, a) = color.premultiplied_u32();
            self.preview.buffer = Some(spb.create_u32_rgba_buffer(r, g, b, a, &self.qh, ()));
            self.preview.buffer_color = Some(color);
        }

        let (Some(surface), Some(shell), Some(node), Some(viewport), Some(buffer)) = (
            &self.preview.surface,
            &self.preview.shell,
            &self.preview.node,
            &self.preview.viewport,
            &self.preview.buffer,
        ) else {
            return;
        };

        match self.preview.want {
            Some((rect, below)) => {
                let content_changed =
                    self.preview.shown.map(|(r, _)| (r.w, r.h)) != Some((rect.w, rect.h));

                if content_changed {
                    surface.attach(Some(buffer), 0, 0);
                    viewport.set_destination(rect.w.max(1), rect.h.max(1));
                    surface.damage_buffer(0, 0, 1, 1);
                    shell.sync_next_commit();
                    surface.commit();
                }

                node.set_position(rect.x, rect.y);

                match self.window(below) {
                    Some(w) => node.place_below(&w.node),
                    None => node.place_top(),
                }
            }
            None => {
                surface.attach(None, 0, 0);
                shell.sync_next_commit();
                surface.commit();
            }
        }

        self.preview.shown = self.preview.want;
    }

    /// Integer scale of an output, for drawing title bars sharply.
    fn output_scale(&self, output: Option<Id>) -> i32 {
        output
            .and_then(|o| self.output(o))
            .and_then(|o| self.wl_output_of(o))
            .map_or(1, |e| e.scale)
    }

    // ----- IPC -----------------------------------------------------------

    pub fn ipc_state(&self) -> ipc::State {
        let active = self.fallback_output();

        ipc::State {
            outputs: self
                .outputs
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
                .collect(),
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
            config_error: self.config_error.clone(),
            config_serial: self.config_serial,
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

/// The cursor that shows which edges a resize drags.
pub fn resize_cursor(edges: u32) -> Shape {
    let top = edges & EDGE_TOP != 0;
    let bottom = edges & EDGE_BOTTOM != 0;
    let left = edges & EDGE_LEFT != 0;
    let right = edges & EDGE_RIGHT != 0;

    match (top, bottom, left, right) {
        (true, _, true, _) => Shape::NwResize,
        (true, _, _, true) => Shape::NeResize,
        (_, true, true, _) => Shape::SwResize,
        (_, true, _, true) => Shape::SeResize,
        (true, ..) => Shape::NResize,
        (_, true, ..) => Shape::SResize,
        (_, _, true, _) => Shape::WResize,
        _ => Shape::EResize,
    }
}
