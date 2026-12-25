//! The render sequence: first placement of new windows, then positions,
//! borders, title bars, visibility, stacking and the snap preview.

use super::{keep_reachable, Id, Mode, Window, Wm, EDGE_ALL, EDGE_LEFT, EDGE_TOP};
use crate::deco::{Deco, Globals, Look};
use crate::geom::Rect;
use crate::protocol::wm::river_window_v1::Edges;
use glue_common::SnapZone;
use std::time::{Duration, Instant};

/// Offset between windows that would otherwise open exactly on top of each other.
const CASCADE_STEP: i32 = 36;

/// A manage and render sequence that takes this long is reported in the
/// debug log, see the end of `render`.
const SLOW_SEQUENCE: Duration = Duration::from_millis(8);

/// River gives windows 100 ms to take a new state before it goes on without
/// them; a wait this long between manage and render means it gave up.
const STALLED_SEQUENCE: Duration = Duration::from_millis(90);

/// Stalled sequences come in streaks; say so this often at most.
const STALL_REPORT_INTERVAL: Duration = Duration::from_secs(30);

impl Wm {
    pub fn render(&mut self) {
        let Some(wm) = self.wm.clone() else { return };
        let render_started = Instant::now();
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

                // A snapped window that did not take the size of its zone
                // (its minimum is larger, or it only resizes in steps) stays
                // against the screen edges the zone touches, instead of
                // hanging off the right or the bottom of the screen.
                if let Mode::Snapped(zone) = w.mode {
                    use SnapZone::{Bottom, BottomLeft, BottomRight, Right, TopRight};

                    if matches!(zone, TopRight | Right | BottomRight) {
                        pos.0 = target.right() - aw;
                    }

                    if matches!(zone, BottomLeft | Bottom | BottomRight) {
                        pos.1 = target.bottom() - ah;
                    }
                }

                if w.sent.pos != Some(pos) {
                    w.node.set_position(pos.0, pos.1);
                    w.sent.pos = Some(pos);
                }
            }

            // A floating window that draws its own decoration has its own
            // shadow and usually rounded corners, which river's rectangular
            // border cannot follow: the desktop would show through between
            // the two at every corner. Snapped, it is told it is tiled and
            // squares itself, so the border fits again.
            let own_frame = !w.ssd() && w.mode == Mode::Floating;

            let width = if w.fullscreen || w.mode == Mode::Maximized || own_frame {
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

        // River holds all input back, pointer motion included, from the
        // start of a manage sequence until the render sequence after it is
        // finished, so a slow one is felt as a pointer that sticks. The
        // time between the two halves is river waiting for windows to
        // take their new state.
        if let Some((started, managed)) = self.sequence.take() {
            let total = started.elapsed();
            let waited = render_started.duration_since(managed);

            if waited >= STALLED_SEQUENCE {
                self.report_stall();
            } else if total >= SLOW_SEQUENCE {
                log::debug!(
                    "slow sequence: input held for {} ms, {} ms of it between manage and render",
                    total.as_millis(),
                    waited.as_millis()
                );
            }
        }

        self.broadcast_state();
    }

    /// Warn that river ran into its timeout waiting for a window, which it
    /// does again in every sequence for as long as that window does not
    /// answer: each time, all input is frozen for those 100 ms. Answering
    /// means drawing a new frame, which an application that only draws when
    /// it has something new to show (Tauon while idle, for one) does not do
    /// after losing the focus or being minimized. River does not say which
    /// window it is; those that have never shown anything are named.
    fn report_stall(&mut self) {
        let now = Instant::now();

        if self
            .stall_reported
            .is_some_and(|last| now.duration_since(last) < STALL_REPORT_INTERVAL)
        {
            return;
        }

        self.stall_reported = Some(now);

        let unshown: Vec<String> = self
            .windows
            .iter()
            .filter(|w| w.actual.is_none())
            .map(|w| format!("{:?} ({:?}, pid {:?})", w.app_id, w.title, w.pid))
            .collect();

        let suspects = if unshown.is_empty() {
            "an idle application that has not redrawn its window since it last \
             lost the focus or was minimized, or one that is not responding"
                .to_string()
        } else {
            format!("a window that was never shown: {}", unshown.join(", "))
        };

        log::warn!(
            "river waited 100 ms for a window and froze all input meanwhile; \
             this repeats on every window change until the window redraws or closes. \
             Probably {suspects}"
        );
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
                // Started maximized or snapped: the floating size to return
                // to later is the one a rule has, or an invented one.
                let (rw, rh) = w.ruled.size.unwrap_or((inner.w * 2 / 3, inner.h * 2 / 3));
                (rw.min(inner.w), rh.min(inner.h))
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

            // A rule's position counts from the corner of what the window
            // may fill, so that it means the same on every monitor. It is
            // whatever number the file has: `keep_reachable` brings it back
            // on screen, but the sum must not overflow first.
            if let Some((x, y)) = w.ruled.position {
                (rect.x, rect.y) = (inner.x.saturating_add(x), inner.y.saturating_add(y));
            }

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
}
