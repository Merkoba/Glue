//! The render sequence: first placement of new windows, then positions,
//! borders, title bars, visibility, stacking and the snap preview.

use super::{keep_reachable, Id, Mode, Window, Wm, EDGE_ALL, EDGE_LEFT, EDGE_TOP};
use crate::deco::{Deco, Globals, Look};
use crate::geom::Rect;
use crate::protocol::wm::river_window_v1::Edges;

/// Offset between windows that would otherwise open exactly on top of each other.
const CASCADE_STEP: i32 = 36;

impl Wm {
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
}
