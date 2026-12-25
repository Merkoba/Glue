//! Pointer operations: interactive move and resize, drag-to-snap targets
//! and the cursor shape.

use super::{Id, Mode, Op, Wm, EDGE_BOTTOM, EDGE_LEFT, EDGE_RIGHT, EDGE_TOP};
use crate::geom::{self, DragTarget, OpenEdges, Rect};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::Shape;

/// Pointer travel before dragging a snapped window pulls it loose.
const UNSNAP_DISTANCE: i32 = 12;

/// Edges a resize started with the pointer at `pos` over a window at `rect`
/// drags, when no grip says which.
///
/// The window is a 3x3 grid of thirds: a corner cell resizes diagonally, the
/// cell in the middle of a side resizes that side, and the centre cell
/// resizes the side the pointer is nearest to, relative to the window's size.
/// The cells scale with the window and have no pixel limit, because a pointer
/// binding is pressed without aiming: a small corner makes most presses a
/// side resize where a diagonal one was meant.
fn edges_near(rect: Rect, pos: (i32, i32)) -> u32 {
    let (w, h) = (f64::from(rect.w.max(1)), f64::from(rect.h.max(1)));
    let (x, y) = (f64::from(pos.0 - rect.x), f64::from(pos.1 - rect.y));
    let horizontal = if x < w / 2.0 { EDGE_LEFT } else { EDGE_RIGHT };
    let vertical = if y < h / 2.0 { EDGE_TOP } else { EDGE_BOTTOM };

    // Distance to the nearest side on each axis.
    let near_x = x.min(w - x);
    let near_y = y.min(h - y);

    // Whether the pointer is in an outer third on each axis.
    let outer_x = near_x < w / 3.0;
    let outer_y = near_y < h / 3.0;

    match (outer_x, outer_y) {
        (true, true) => horizontal | vertical,
        (true, false) => horizontal,
        (false, true) => vertical,
        (false, false) if near_x / w < near_y / h => horizontal,
        (false, false) => vertical,
    }
}

impl Wm {
    pub fn start_move(&mut self, seat_id: Id, window: Id) {
        let Some(w) = self.window(window) else { return };

        if w.fullscreen || !w.placed {
            return;
        }

        let start_rect = w.shown_or_float_rect();

        let Some(seat) = self.seat_mut(seat_id) else {
            return;
        };

        if !seat.can_start_op() {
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

        if !seat.can_start_op() {
            return;
        }

        // Without a grip the edges are a first guess, see `settle_op_start`.
        let given = edges.filter(|e| *e != 0);

        let edges = given.unwrap_or_else(|| edges_near(start, seat.pointer_pos));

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
                auto_edges: given.is_none(),
            });

            seat.op_start_pending = true;
        }

        self.focus_and_raise(window);
        self.set_cursor(seat_id, Some(resize_cursor(edges)));
    }

    /// River starts the pending move or resize of the seat at `index` in
    /// this manage sequence: bring it in line with where the pointer is now.
    ///
    /// River measures the deltas from where the pointer is at this moment,
    /// and only now is `Seat::pointer_pos` sure to be current. What
    /// `start_move` and `start_resize` saw can be older: the press of a
    /// pointer binding and a client's own move request arrive before this
    /// sequence's pointer position, and the one before it may date from
    /// when the pointer entered the window. A snapped window would be
    /// pulled loose around a spot the pointer left long ago, and a resize
    /// would drag the edges that were nearest to that spot.
    pub(super) fn settle_op_start(&mut self, index: usize) {
        let Some(seat) = self.seats.get_mut(index) else {
            return;
        };

        let (seat_id, pos) = (seat.id, seat.pointer_pos);

        let (window, edges) = match &mut seat.op {
            Some(Op::Move { start_ptr, .. }) => {
                *start_ptr = pos;
                return;
            }
            Some(Op::Resize {
                window,
                edges,
                start,
                auto_edges: true,
            }) => {
                *edges = edges_near(*start, pos);
                (*window, *edges)
            }
            _ => return,
        };

        if let Some(w) = self.window_mut(window) {
            w.resize_edges = Some(edges);
        }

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
                ..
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
        // monitor the dragged edge or corner is on (the nearest one when it
        // is off every screen).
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

        // Size used for magnetism: the floating one, which is the size a
        // floating window has. The size on screen lags behind it for a few
        // frames after pulling loose, while the client still shows the
        // window as large as its zone, and edges would stick in the wrong
        // places until it has caught up.
        let size = (w.float.w, w.float.h);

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

        // The zones are measured from the work area, not the monitor: the
        // edge a window can be dragged to is the panel's, and a zone hidden
        // under the panel would only be reached with the title bar behind it.
        // Whether an edge is open is still a matter of the monitor itself.
        geom::drag_target(
            out.work_area(),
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
