//! Rectangles and the snapping math. Pure functions, no Wayland.

use glue_common::SnapZone;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    pub fn center(&self) -> (i32, i32) {
        (self.x + self.w / 2, self.y + self.h / 2)
    }

    /// Shrink by `n` on every side, never below 1x1.
    pub fn inset(&self, n: i32) -> Rect {
        let w = (self.w - 2 * n).max(1);
        let h = (self.h - 2 * n).max(1);
        Rect::new(self.x + n, self.y + n, w, h)
    }

    /// Cut `n` off the top, never below a height of 1.
    pub fn shrink_top(&self, n: i32) -> Rect {
        let n = n.min(self.h - 1).max(0);
        Rect::new(self.x, self.y + n, self.w, self.h - n)
    }

    /// Squared distance from a point to the rectangle (0 when inside).
    pub fn distance_sq(&self, x: i32, y: i32) -> i64 {
        let dx = (self.x - x).max(0).max(x - (self.right() - 1)) as i64;
        let dy = (self.y - y).max(0).max(y - (self.bottom() - 1)) as i64;
        dx * dx + dy * dy
    }
}

impl From<Rect> for glue_common::ipc::Rect {
    fn from(r: Rect) -> Self {
        glue_common::ipc::Rect {
            x: r.x,
            y: r.y,
            width: r.w,
            height: r.h,
        }
    }
}

/// The part of `area` covered by a snap zone. Halves and quarters share
/// their split lines exactly, so neighbouring snapped windows tile without
/// overlap or a one pixel hole when the area has an odd size.
pub fn zone_rect(area: Rect, zone: SnapZone) -> Rect {
    let lw = area.w / 2;
    let rw = area.w - lw;
    let th = area.h / 2;
    let bh = area.h - th;
    let mx = area.x + lw;
    let my = area.y + th;

    match zone {
        SnapZone::TopLeft => Rect::new(area.x, area.y, lw, th),
        SnapZone::Top => Rect::new(area.x, area.y, area.w, th),
        SnapZone::TopRight => Rect::new(mx, area.y, rw, th),
        SnapZone::Left => Rect::new(area.x, area.y, lw, area.h),
        SnapZone::Right => Rect::new(mx, area.y, rw, area.h),
        SnapZone::BottomLeft => Rect::new(area.x, my, lw, bh),
        SnapZone::Bottom => Rect::new(area.x, my, area.w, bh),
        SnapZone::BottomRight => Rect::new(mx, my, rw, bh),
    }
}

/// Which screen edges may trigger a snap. An edge shared with a neighbouring
/// monitor is not "open": dragging a window across it must not snap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenEdges {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
}

#[cfg(test)]
impl OpenEdges {
    pub const ALL: OpenEdges = OpenEdges {
        top: true,
        bottom: true,
        left: true,
        right: true,
    };
}

/// Result of dragging a window to a screen edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragTarget {
    Zone(SnapZone),
    Maximize,
}

/// Decide what dragging to pointer position (`px`, `py`) on a monitor means.
///
/// `screen` is the area the zones lie along: the work area of the monitor,
/// so that the bottom zone starts above the panel instead of under it.
/// `edge` is how close to an edge of it the pointer must be. `corner` is how
/// far along an edge, measured from a screen corner, still counts as that
/// corner. A corner is reported whenever the pointer touches one open edge
/// within the corner span, so both "slide along the top into the corner" and
/// "slide down the side into the corner" work.
pub fn drag_target(
    screen: Rect,
    px: i32,
    py: i32,
    edge: i32,
    corner: i32,
    open: OpenEdges,
    top_maximizes: bool,
) -> Option<DragTarget> {
    // Never let the two corner spans of one edge overlap on small screens.
    let corner_x = corner.min(screen.w / 3);
    let corner_y = corner.min(screen.h / 3);

    let at_left = open.left && px < screen.x + edge;
    let at_right = open.right && px >= screen.right() - edge;
    let at_top = open.top && py < screen.y + edge;
    let at_bottom = open.bottom && py >= screen.bottom() - edge;

    if !(at_left || at_right || at_top || at_bottom) {
        return None;
    }

    let near_left = px < screen.x + corner_x;
    let near_right = px >= screen.right() - corner_x;
    let near_top = py < screen.y + corner_y;
    let near_bottom = py >= screen.bottom() - corner_y;

    let zone = if (at_top && near_left) || (at_left && near_top) {
        SnapZone::TopLeft
    } else if (at_top && near_right) || (at_right && near_top) {
        SnapZone::TopRight
    } else if (at_bottom && near_left) || (at_left && near_bottom) {
        SnapZone::BottomLeft
    } else if (at_bottom && near_right) || (at_right && near_bottom) {
        SnapZone::BottomRight
    } else if at_top {
        if top_maximizes {
            return Some(DragTarget::Maximize);
        }

        SnapZone::Top
    } else if at_bottom {
        SnapZone::Bottom
    } else if at_left {
        SnapZone::Left
    } else {
        SnapZone::Right
    };

    Some(DragTarget::Zone(zone))
}

/// Pull a window at `pos` with `size` flush against the edges of `area`
/// when one of its edges is within `strength` px of the matching edge.
pub fn magnet(pos: (i32, i32), size: (i32, i32), area: Rect, strength: i32) -> (i32, i32) {
    if strength <= 0 {
        return pos;
    }

    let axis = |p: i32, len: i32, lo: i32, hi: i32| {
        if (p - lo).abs() <= strength {
            lo
        } else if (p + len - hi).abs() <= strength {
            hi - len
        } else {
            p
        }
    };

    (
        axis(pos.0, size.0, area.x, area.right()),
        axis(pos.1, size.1, area.y, area.bottom()),
    )
}

/// Pull a single window edge at coordinate `edge` onto `lo` or `hi` (the two
/// edges of the area on that axis) when it is within `strength` px of one.
/// Used while resizing, where only the dragged edge may move.
pub fn magnet_edge(edge: i32, lo: i32, hi: i32, strength: i32) -> i32 {
    if strength <= 0 {
        edge
    } else if (edge - lo).abs() <= strength {
        lo
    } else if (edge - hi).abs() <= strength {
        hi
    } else {
        edge
    }
}

/// Clamp a window size to the client's min/max hints (0 = no hint) and to a
/// sane lower bound so a window can never be resized into nothing.
pub fn clamp_size(w: i32, h: i32, hints: (i32, i32, i32, i32)) -> (i32, i32) {
    const FLOOR: i32 = 64;
    let (min_w, min_h, max_w, max_h) = hints;
    let mut w = w.max(min_w.max(FLOOR));
    let mut h = h.max(min_h.max(FLOOR));

    if max_w > 0 {
        w = w.min(max_w.max(1));
    }

    if max_h > 0 {
        h = h.min(max_h.max(1));
    }

    (w.max(1), h.max(1))
}

/// A window of `size` grown by `percent` of `area` in each dimension
/// (shrunk when negative) and centered in `area`. Stepping by the area's
/// own proportions takes a window of any shape towards the shape of the
/// screen as it grows, until it fills the area; the same steps back undo it.
pub fn grow_centered(
    size: (i32, i32),
    area: Rect,
    percent: i32,
    hints: (i32, i32, i32, i32),
) -> Rect {
    let grown = |len: i32, of: i32| (len + of * percent / 100).min(of);

    // The client's limits win over the area: a window cannot get smaller
    // than its minimum even on a screen that is too small for it.
    let (w, h) = clamp_size(grown(size.0, area.w), grown(size.1, area.h), hints);

    Rect::new(area.x + (area.w - w) / 2, area.y + (area.h - h) / 2, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect::new(0, 0, 1920, 1080);

    fn target(px: i32, py: i32) -> Option<DragTarget> {
        drag_target(SCREEN, px, py, 16, 140, OpenEdges::ALL, false)
    }

    #[test]
    fn zones_tile_exactly() {
        for area in [Rect::new(0, 0, 1920, 1024), Rect::new(7, 3, 1367, 767)] {
            let tl = zone_rect(area, SnapZone::TopLeft);
            let tr = zone_rect(area, SnapZone::TopRight);
            let bl = zone_rect(area, SnapZone::BottomLeft);
            let br = zone_rect(area, SnapZone::BottomRight);
            assert_eq!(tl.right(), tr.x);
            assert_eq!(tl.bottom(), bl.y);
            assert_eq!(tr.right(), area.right());
            assert_eq!(br.bottom(), area.bottom());
            assert_eq!(tl.w + tr.w, area.w);
            assert_eq!(tl.h + bl.h, area.h);
            assert_eq!(zone_rect(area, SnapZone::Left).w, tl.w);

            assert_eq!(
                zone_rect(area, SnapZone::Right),
                Rect::new(tr.x, area.y, tr.w, area.h)
            );

            assert_eq!(zone_rect(area, SnapZone::Top).h, tl.h);
            assert_eq!(zone_rect(area, SnapZone::Bottom).y, bl.y);
        }
    }

    #[test]
    fn drag_edges() {
        assert_eq!(target(960, 540), None);
        assert_eq!(target(960, 0), Some(DragTarget::Zone(SnapZone::Top)));
        assert_eq!(target(960, 1079), Some(DragTarget::Zone(SnapZone::Bottom)));
        assert_eq!(target(0, 540), Some(DragTarget::Zone(SnapZone::Left)));
        assert_eq!(target(1919, 540), Some(DragTarget::Zone(SnapZone::Right)));
        assert_eq!(target(960, 16), None);
        assert_eq!(target(960, 15), Some(DragTarget::Zone(SnapZone::Top)));
    }

    #[test]
    fn drag_corners() {
        assert_eq!(target(0, 0), Some(DragTarget::Zone(SnapZone::TopLeft)));
        assert_eq!(target(100, 5), Some(DragTarget::Zone(SnapZone::TopLeft)));
        assert_eq!(target(5, 100), Some(DragTarget::Zone(SnapZone::TopLeft)));
        assert_eq!(target(141, 5), Some(DragTarget::Zone(SnapZone::Top)));

        assert_eq!(
            target(1919, 1079),
            Some(DragTarget::Zone(SnapZone::BottomRight))
        );

        assert_eq!(
            target(1800, 1075),
            Some(DragTarget::Zone(SnapZone::BottomRight))
        );

        assert_eq!(
            target(1915, 100),
            Some(DragTarget::Zone(SnapZone::TopRight))
        );

        assert_eq!(
            target(3, 1000),
            Some(DragTarget::Zone(SnapZone::BottomLeft))
        );
    }

    #[test]
    fn closed_edges_do_not_snap() {
        let open = OpenEdges {
            right: false,
            ..OpenEdges::ALL
        };

        assert_eq!(drag_target(SCREEN, 1919, 540, 16, 140, open, false), None);

        // The corner is still reachable through the open top edge.
        assert_eq!(
            drag_target(SCREEN, 1919, 0, 16, 140, open, false),
            Some(DragTarget::Zone(SnapZone::TopRight))
        );
    }

    #[test]
    fn top_can_maximize() {
        assert_eq!(
            drag_target(SCREEN, 960, 0, 16, 140, OpenEdges::ALL, true),
            Some(DragTarget::Maximize)
        );

        assert_eq!(
            drag_target(SCREEN, 10, 0, 16, 140, OpenEdges::ALL, true),
            Some(DragTarget::Zone(SnapZone::TopLeft))
        );
    }

    #[test]
    fn magnetism() {
        let area = Rect::new(0, 0, 1920, 1032);
        assert_eq!(magnet((8, 500), (400, 300), area, 12), (0, 500));
        assert_eq!(magnet((40, 500), (400, 300), area, 12), (40, 500));
        assert_eq!(magnet((1515, 725), (400, 300), area, 12), (1520, 732));
        assert_eq!(magnet((-10, -5), (400, 300), area, 12), (0, 0));
        assert_eq!(magnet((8, 8), (400, 300), area, 0), (8, 8));
    }

    #[test]
    fn edge_magnetism() {
        assert_eq!(magnet_edge(1910, 0, 1920, 12), 1920);
        assert_eq!(magnet_edge(1930, 0, 1920, 12), 1920);
        assert_eq!(magnet_edge(-7, 0, 1920, 12), 0);
        assert_eq!(magnet_edge(1900, 0, 1920, 12), 1900);
        assert_eq!(magnet_edge(1910, 0, 1920, 0), 1910);
    }

    #[test]
    fn size_clamping() {
        assert_eq!(clamp_size(10, 10, (0, 0, 0, 0)), (64, 64));
        assert_eq!(clamp_size(500, 500, (200, 200, 400, 0)), (400, 500));
        assert_eq!(clamp_size(100, 100, (200, 300, 0, 0)), (200, 300));
    }

    #[test]
    fn growing_centered() {
        let area = Rect::new(0, 40, 2000, 1000);
        let none = (0, 0, 0, 0);

        assert_eq!(
            grow_centered((400, 300), area, 5, none),
            Rect::new(750, 365, 500, 350)
        );

        assert_eq!(
            grow_centered((500, 350), area, -5, none),
            Rect::new(800, 390, 400, 300)
        );

        // Never larger than the area, never smaller than the minimum.
        assert_eq!(grow_centered((1990, 400), area, 100, none), area);
        assert_eq!(grow_centered((400, 300), area, -100, none).w, 64);
        assert_eq!(grow_centered((400, 300), area, -5, (400, 0, 0, 0)).w, 400);
    }
}
