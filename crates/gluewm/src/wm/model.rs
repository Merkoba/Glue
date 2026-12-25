//! The model's data types: outputs, windows and seats with what river was
//! last told about them, plus the Wayland and input objects kept per global.

use super::Id;
use crate::deco::{Deco, PointerState};
use crate::geom::{DragTarget, Rect};
use crate::protocol::layer_shell::river_layer_shell_output_v1::RiverLayerShellOutputV1;
use crate::protocol::layer_shell::river_layer_shell_seat_v1::RiverLayerShellSeatV1;
use crate::protocol::libinput::river_libinput_device_v1::RiverLibinputDeviceV1;
use crate::protocol::wm::river_node_v1::RiverNodeV1;
use crate::protocol::wm::river_output_v1::RiverOutputV1;
use crate::protocol::wm::river_pointer_binding_v1::RiverPointerBindingV1;
use crate::protocol::wm::river_seat_v1::RiverSeatV1;
use crate::protocol::wm::river_shell_surface_v1::RiverShellSurfaceV1;
use crate::protocol::wm::river_window_v1::RiverWindowV1;
use crate::protocol::xkb_bindings::river_xkb_binding_v1::RiverXkbBindingV1;
use crate::protocol::xkb_bindings::river_xkb_bindings_seat_v1::RiverXkbBindingsSeatV1;
use crate::protocol::xkb_config::river_xkb_keyboard_v1::RiverXkbKeyboardV1;
use crate::protocol::xkb_config::river_xkb_keymap_v1::RiverXkbKeymapV1;
use glue_common::config::Color;
use glue_common::SnapZone;
use std::os::fd::OwnedFd;
use std::time::Instant;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_pointer::WlPointer;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{
    Shape, WpCursorShapeDeviceV1,
};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;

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
    /// Where the output was when the floating geometry of its windows was
    /// last brought in line with it (see `Wm::follow_outputs`); `None`
    /// until its position and size are known.
    pub fitted: Option<Rect>,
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
            fitted: None,
            workspace: 0,
        }
    }

    pub fn work_area(&self) -> Rect {
        match self.work {
            Some(w) if w.w > 0 && w.h > 0 => w,
            _ => self.rect,
        }
    }

    pub(super) fn usable(&self) -> bool {
        self.rect.w > 0 && self.rect.h > 0
    }
}

/// What river was last told about a window, so only changes are sent.
#[derive(Default)]
pub struct Sent {
    pub init: bool,
    /// Server side decoration (our title bar) was asked for, rather than the client's own.
    pub ssd: Option<bool>,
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

/// What the window rules ask of a window (see `rules.rs`).
#[derive(Default)]
pub struct Ruled {
    /// The rules were looked up; `false` until the window said what it is.
    pub looked_up: bool,
    /// A rule takes our title bar away (`false`) or asks for it (`true`).
    pub titlebar: Option<bool>,
    /// A rule says which mode the window opens in, so the mode it is left
    /// in is not remembered for its application.
    pub mode: bool,
    /// The floating geometry the window closes with is the one the next
    /// window of the application opens with.
    pub remember_geometry: bool,
    /// Size of the content the window opens with while floating.
    pub size: Option<(i32, i32)>,
    /// Where it opens, from the top left corner of what a floating window
    /// may fill on its output.
    pub position: Option<(i32, i32)>,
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
    /// The mode last looked up or saved for the window's application;
    /// `None` until it was looked up (see `remember.rs`).
    pub remembered_mode: Option<Mode>,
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
    /// The client would leave its title bar to us; `ssd` says whether it
    /// is asked to.
    pub wants_titlebar: bool,
    pub ruled: Ruled,
    pub deco: Option<Deco>,
    pub sent: Sent,
}

impl Window {
    pub(super) fn new(id: Id, proxy: RiverWindowV1, node: RiverNodeV1) -> Window {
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
            remembered_mode: None,
            fullscreen: false,
            minimized: false,
            above: false,
            sticky: false,
            placed: false,
            actual: None,
            resize_edges: None,
            wants_titlebar: false,
            ruled: Ruled::default(),
            deco: None,
            sent: Sent::default(),
        }
    }

    /// Whether the client is asked to leave its decoration to us: when it
    /// would rather not draw it itself, or a rule wants our title bar.
    pub(super) fn ssd(&self) -> bool {
        self.wants_titlebar || self.ruled.titlebar == Some(true)
    }

    /// Whether the window has our title bar while it is not fullscreen
    /// (see `Wm::titlebar`).
    pub(super) fn has_titlebar(&self) -> bool {
        self.ssd() && self.ruled.titlebar != Some(false)
    }

    /// Where the window content is on screen right now, as far as river has
    /// been told and has reported; `None` before both are known.
    pub(super) fn shown_rect(&self) -> Option<Rect> {
        let (pos, size) = (self.sent.pos?, self.actual?);
        Some(Rect::new(pos.0, pos.1, size.0, size.1))
    }

    /// Like `shown_rect`, with the floating geometry standing in for
    /// whatever is not known yet.
    pub(super) fn shown_or_float_rect(&self) -> Rect {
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
        /// No grip said which edges to drag, so they follow from where the
        /// pointer is: picked again once that is known for sure, when the
        /// operation starts (see `Wm::settle_op_start`).
        auto_edges: bool,
    },
}

impl Op {
    pub(super) fn window(&self) -> Id {
        match self {
            Op::Move { window, .. } | Op::Resize { window, .. } => *window,
        }
    }
}

pub struct Seat {
    pub id: Id,
    pub proxy: RiverSeatV1,
    pub layer: Option<RiverLayerShellSeatV1>,
    /// Tells when modifiers are pressed and let go; `None` with a river
    /// that cannot.
    pub xkb: Option<RiverXkbBindingsSeatV1>,
    /// The modifiers river was last asked to watch (0 for none).
    pub sent_watch: u32,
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
    /// The key bindings were left or turned off for an IPC client that
    /// holds them (`Wm::keys_held`), as of the last manage sequence.
    pub keys_off: bool,
    pub cursor: Option<Shape>,
    pub theme_sent: bool,
}

impl Seat {
    pub fn new(id: Id, proxy: RiverSeatV1) -> Seat {
        Seat {
            id,
            proxy,
            layer: None,
            xkb: None,
            sent_watch: 0,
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
            keys_off: false,
            cursor: None,
            theme_sent: false,
        }
    }

    /// Whether a move or resize may begin: none is running, and river was
    /// told that the last one is over. River ignores a start while it still
    /// has an operation, and the end of that one is only sent in the next
    /// manage sequence: a press arriving before it (a double click queued up
    /// behind a slow sequence) would begin an operation here that river
    /// never starts, while its own, released long ago, never ends.
    pub(super) fn can_start_op(&self) -> bool {
        self.op.is_none() && !self.op_end_pending
    }

    /// Take the seat's key and pointer bindings back from river.
    pub(super) fn destroy_bindings(&mut self) {
        for b in self.key_bindings.drain(..) {
            b.destroy();
        }

        for b in self.pointer_bindings.drain(..) {
            b.destroy();
        }
    }
}

/// The modifiers of a key binding, which are down on its seat when it is
/// pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Held {
    pub seat: Id,
    /// river_seat_v1.modifiers
    pub modifiers: u32,
}

/// A run of `focus-next` / `focus-prev` in progress; see `Wm::cycle_focus`.
pub struct FocusCycle {
    /// The output whose windows are being cycled.
    pub output: Id,
    /// The windows in the order they are stepped through, frozen when the
    /// cycle began: most recently focused first.
    pub order: Vec<Id>,
    /// Index in `order` of the window the cycle is on.
    pub pos: usize,
    /// When the last step was taken.
    pub last: Instant,
    /// The modifiers that keep the cycle going until they are let go; a
    /// cycle without any ends after a pause instead.
    pub held: Option<Held>,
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
