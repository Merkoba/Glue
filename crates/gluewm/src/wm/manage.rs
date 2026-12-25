//! The manage sequence: runs queued actions, then sends river the
//! difference in focus, bindings and window state.

use super::{Held, LayerFocus, Mode, PointerAction, Wm, BTN_LEFT, BTN_RIGHT, EDGE_ALL};
use crate::keys;
use crate::protocol::wm::river_seat_v1::Modifiers;
use crate::protocol::wm::river_window_v1::{Capabilities, Edges};
use glue_common::Action;
use std::time::Instant;
use wayland_client::Proxy;

impl Wm {
    pub fn manage(&mut self) {
        let Some(wm) = self.wm.clone() else { return };
        let started = Instant::now();
        self.ensure_layer_objects();
        self.ensure_modifier_objects();
        self.follow_outputs();
        self.adopt_orphans();
        self.apply_rules();
        let actions = std::mem::take(&mut self.pending_actions);

        for (action, window, held) in actions {
            self.run_action(action, window, held);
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
        self.remember_modes();
        self.manage_windows();
        wm.manage_finish();
        self.sequence = Some((started, Instant::now()));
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

    /// Get the object of each seat that tells when modifiers are let go,
    /// which is how a focus cycle ends. River has it since version 3 of the
    /// key bindings protocol; cycles end after a pause without it.
    fn ensure_modifier_objects(&mut self) {
        let Some(xkb) = self.xkb_bindings.clone().filter(|x| x.version() >= 3) else {
            return;
        };

        for s in &mut self.seats {
            if s.xkb.is_none() {
                s.xkb = Some(xkb.get_seat(&s.proxy, &self.qh, s.id));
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

                let held = Held {
                    seat: seat.id,
                    modifiers: parsed.modifiers,
                };

                for sym in parsed.keysyms {
                    keys_made.push(xkb.get_xkb_binding(
                        &seat.proxy,
                        sym,
                        Modifiers::from_bits_truncate(parsed.modifiers),
                        &self.qh,
                        (held, action.clone()),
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

            // The pointer position of this sequence has arrived by now.
            if self.seats[i].op_start_pending {
                self.settle_op_start(i);
            }

            let focus = self.focus;

            let focus_proxy = focus
                .and_then(|id| self.window(id))
                .map(|w| w.proxy.clone());

            let theme = self.cfg.general.cursor_theme.clone();
            let cursor_size = self.cfg.general.cursor_size;
            let keys_held = self.keys_held;

            // The modifiers a focus cycle is held with are watched until it
            // ends, whatever ends it.
            let watch = self
                .focus_cycle
                .as_ref()
                .and_then(|c| c.held)
                .filter(|h| h.seat == self.seats[i].id)
                .map_or(0, |h| h.modifiers);

            let seat = &mut self.seats[i];

            if let Some(xkb) = seat.xkb.as_ref().filter(|_| seat.sent_watch != watch) {
                xkb.modifiers_watch(Modifiers::from_bits_truncate(watch));
                seat.sent_watch = watch;
            }

            // New bindings start disabled. The key bindings stay that way
            // while an IPC client holds them off, and follow it after that.
            if !seat.bindings_enabled {
                for b in &seat.pointer_bindings {
                    b.enable();
                }

                if !keys_held {
                    for b in &seat.key_bindings {
                        b.enable();
                    }
                }

                seat.bindings_enabled = true;
                seat.keys_off = keys_held;
            } else if seat.keys_off != keys_held {
                for b in &seat.key_bindings {
                    if keys_held {
                        b.disable();
                    } else {
                        b.enable();
                    }
                }

                seat.keys_off = keys_held;
            }

            if !seat.theme_sent {
                if !theme.is_empty() {
                    seat.proxy.set_xcursor_theme(theme, cursor_size);
                }

                seat.theme_sent = true;
            }

            if seat.op_start_pending {
                seat.op_start_pending = false;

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

            // Tell the client who draws the title bar, again whenever its
            // preference (see the decoration_hint handler) or a rule changes.
            let ssd = w.ssd();

            if w.sent.ssd != Some(ssd) {
                if ssd {
                    w.proxy.use_ssd();
                } else {
                    w.proxy.use_csd();
                }

                w.sent.ssd = Some(ssd);
            }

            if !w.sent.init {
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
                // A new floating window picks its own size first (0x0),
                // unless a rule has one for it.
                let want = if !w.placed && w.mode == Mode::Floating {
                    w.ruled.size.unwrap_or((0, 0))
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
}
