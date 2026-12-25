//! Actions: running queued `Action`s on the model, workspace and output
//! navigation, and config reload.

use super::{FocusCycle, Held, Id, Mode, Wm};
use crate::geom;
use crate::keys;
use glue_common::ipc::Reply;
use glue_common::{process, Action, Config, Direction};
use std::time::{Duration, Instant};

/// How long after a `focus-next` / `focus-prev` the next one still continues
/// the same cycle, when there is no held modifier to end it on, as Alt+Tab
/// traditionally does: a step asked for by `gluectl` or by a key without
/// modifiers, or a river that does not tell when modifiers are let go.
const FOCUS_CYCLE_TIMEOUT: Duration = Duration::from_millis(1000);

impl Wm {
    pub fn queue_action(&mut self, action: Action, window: Option<Id>) {
        self.pending_actions.push((action, window, None));
    }

    /// Queue the action of a key binding that was pressed with `held` down.
    pub fn queue_key_action(&mut self, action: Action, held: Held) {
        self.pending_actions.push((action, None, Some(held)));
    }

    /// Run an action queued by a binding, the panel or `gluectl`. `held`
    /// are the modifiers of the key binding it comes from, if it does.
    pub(super) fn run_action(&mut self, action: Action, window: Option<Id>, held: Option<Held>) {
        // Actions on a window apply to the given one, else the focused one.
        let target = window
            .or(self.focus)
            .filter(|id| self.window(*id).is_some());

        match action {
            Action::None => {}
            Action::Workspace(dir) => self.switch_workspace(dir),
            Action::FocusNext => self.cycle_focus(1, held),
            Action::FocusPrev => self.cycle_focus(-1, held),
            Action::ShowDesktop => self.show_desktop(),
            Action::NextLayout => {
                let n = self.cfg.keyboard.layouts.len() as u32;
                self.set_layout((self.layout + 1) % n.max(1));
            }
            Action::Layout(i) => self.set_layout(i),
            Action::Spawn(cmd) => process::spawn_shell(&cmd),
            // The launcher and the clipboard history are the panel's; it hears
            // about them as a subscriber.
            Action::Launcher => self.ipc.broadcast(&Reply::Launcher),
            Action::Clipboard => self.ipc.broadcast(&Reply::Clipboard),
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
            | Action::Grow(_)
            | Action::MoveToWorkspace(_)
            | Action::MoveToOutput(_)
            | Action::Activate
            | Action::ActivateOrMinimize
            | Action::WindowMenu => {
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
            Action::Grow(percent) => self.grow(id, percent),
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
            Action::WindowMenu => self.window_menu(id, None),
            // Not window actions; `run_action` handles them itself.
            Action::None
            | Action::Workspace(_)
            | Action::FocusNext
            | Action::FocusPrev
            | Action::ShowDesktop
            | Action::NextLayout
            | Action::Layout(_)
            | Action::Spawn(_)
            | Action::Launcher
            | Action::Clipboard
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

    /// Float a window in the middle of its output's work area, `percent` of
    /// that area larger in each dimension (smaller when negative).
    fn grow(&mut self, id: Id, percent: i32) {
        let Some(w) = self.window(id) else { return };

        // A new window has no size to grow from until it is placed.
        if !w.placed {
            return;
        }

        // A snapped, maximized or fullscreen window starts from the size it
        // has on screen, not from the floating size it would return to.
        let size = if w.mode == Mode::Floating && !w.fullscreen {
            (w.float.w, w.float.h)
        } else {
            w.actual.unwrap_or((w.float.w, w.float.h))
        };

        let hints = w.hints;
        let Some(out) = self.output_of(w) else { return };

        // Leaving fullscreen brings the title bar back, so its height is
        // not the one the window has now.
        let area = self.float_area(out, self.float_titlebar(w));
        self.set_mode(id, Mode::Floating);

        if let Some(w) = self.window_mut(id) {
            w.float = geom::grow_centered(size, area, percent, hints);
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

    /// Clear the active output's workspace in two steps: the first minimizes
    /// every window but the focused one, the second (nothing else is left on
    /// screen, or nothing has the focus) minimizes the rest. Nothing is
    /// remembered between the two: the step is read off what is on screen.
    /// A focused window that is maximized or fullscreen hides the others
    /// already, so there the first step would show no change and both are
    /// done at once.
    fn show_desktop(&mut self) {
        let Some(out) = self.fallback_output() else {
            return;
        };

        let visible: Vec<Id> = self
            .windows
            .iter()
            .filter(|w| w.output == Some(out) && self.is_visible(w))
            .map(|w| w.id)
            .collect();

        // The focused window stays in the first step, together with the
        // windows it is a dialog of and its own dialogs.
        let kept = self.focus.filter(|id| visible.contains(id));

        let covers = kept
            .and_then(|id| self.window(id))
            .is_some_and(|w| w.fullscreen || w.mode == Mode::Maximized);

        let others: Vec<Id> = visible
            .iter()
            .copied()
            .filter(|&id| {
                !kept.is_some_and(|k| id == k || self.is_ancestor(id, k) || self.is_ancestor(k, id))
            })
            .collect();

        let targets = if others.is_empty() || covers {
            visible
        } else {
            others
        };

        for id in &targets {
            if let Some(w) = self.window_mut(*id) {
                w.minimized = true;
                w.fullscreen = false;
            }
        }

        if self.focus.is_some_and(|id| targets.contains(&id)) {
            let next = self.top_visible_on(out);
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

    /// Step the focus through the windows of the current workspace in the
    /// order they were last used, like a traditional Alt+Tab: the steps
    /// taken while the modifiers of the binding (`held`) stay down walk one
    /// frozen list, so every window is reached. Once they are let go (or
    /// the focus changes in any other way) the window the cycle stopped on
    /// counts as the most recently used and the next step starts over,
    /// which makes a single step toggle between the last two windows.
    /// Without modifiers to wait for, a pause ends the cycle instead.
    ///
    /// The cycle is in the IPC state for as long as it lasts, which is what
    /// the panel's window switcher shows.
    fn cycle_focus(&mut self, step: i32, held: Option<Held>) {
        let Some(out) = self.fallback_output() else {
            return;
        };

        let now = Instant::now();

        // Shift only says which way to go (Alt+Shift+Tab): the cycle goes on
        // without it. And only a seat river reports the modifiers of can
        // end a cycle by letting go of them.
        let held = held
            .map(|h| Held {
                modifiers: h.modifiers & !keys::MOD_SHIFT,
                ..h
            })
            .filter(|h| h.modifiers != 0 && self.seat(h.seat).is_some_and(|s| s.xkb.is_some()));

        // A cycle only continues while the focus is still where it left it.
        let ongoing = self.focus_cycle.take_if(|c| {
            c.output == out
                && (c.held.is_some() || now.duration_since(c.last) < FOCUS_CYCLE_TIMEOUT)
                && self.focus.is_some()
                && c.order.get(c.pos).copied() == self.focus
        });

        let (order, pos, held) = match ongoing {
            // The keys it began with are the ones that end it.
            Some(c) => (c.order, Some(c.pos), c.held.or(held)),
            None => {
                self.end_focus_cycle();
                let order = self.focus_cycle_order(out);
                let pos = self
                    .focus
                    .and_then(|f| order.iter().position(|id| *id == f));
                (order, pos, held)
            }
        };

        let n = order.len() as i32;

        // With no focused window to step from, start at either end.
        let mut next = match pos {
            Some(pos) => (pos as i32 + step).rem_euclid(n.max(1)),
            None if step < 0 => n - 1,
            None => 0,
        };

        // Windows hidden since the cycle began are skipped.
        for _ in 0..n {
            if self.visible_id(order[next as usize]) {
                break;
            }

            next = (next + step).rem_euclid(n);
        }

        let Some(id) = order.get(next as usize).copied() else {
            return;
        };

        if !self.visible_id(id) {
            return;
        }

        self.focus_silently(Some(id));
        self.raise(id);

        self.focus_cycle = Some(FocusCycle {
            output: out,
            order,
            pos: next as usize,
            last: now,
            held,
        });
    }

    /// The modifiers that are down on a seat changed, which river tells
    /// while a focus cycle has them watched (wm/manage.rs): the cycle ends
    /// when the ones it is held with are let go.
    pub fn modifiers_changed(&mut self, seat: Id, modifiers: u32) {
        let let_go = self
            .focus_cycle
            .as_ref()
            .and_then(|c| c.held)
            .is_some_and(|h| h.seat == seat && modifiers & h.modifiers != h.modifiers);

        if let_go {
            self.end_focus_cycle();
        }
    }

    /// When the focus cycle in progress ends by itself: one that no held
    /// modifier keeps going. The main loop wakes up for it, so that the
    /// panel's window switcher goes away without another step being asked.
    pub fn focus_cycle_deadline(&self) -> Option<Instant> {
        self.focus_cycle
            .as_ref()
            .filter(|c| c.held.is_none())
            .map(|c| c.last + FOCUS_CYCLE_TIMEOUT)
    }

    /// End the focus cycle if the pause that ends it has passed.
    pub fn expire_focus_cycle(&mut self) {
        let expired = self
            .focus_cycle_deadline()
            .is_some_and(|deadline| deadline <= Instant::now());

        if expired {
            self.end_focus_cycle();
        }
    }

    /// The visible windows of an output, most recently focused first.
    fn focus_cycle_order(&self, out: Id) -> Vec<Id> {
        let on_output = |id: Id| {
            self.window(id)
                .is_some_and(|w| w.output == Some(out) && self.is_visible(w))
        };

        let mut order: Vec<Id> = self
            .focus_history
            .iter()
            .copied()
            .filter(|id| on_output(*id))
            .collect();

        // Every window is focused when it opens, so none should be missing
        // from the history; a cycle must still reach any that is.
        for w in &self.windows {
            if on_output(w.id) && !order.contains(&w.id) {
                order.push(w.id);
            }
        }

        order
    }

    /// Have the panel show the menu of a window: at `at`, or at the top left
    /// corner of the window.
    pub fn window_menu(&mut self, id: Id, at: Option<(i32, i32)>) {
        let Some(w) = self.window(id) else { return };
        let rect = w.shown_or_float_rect();
        let (x, y) = at.unwrap_or((rect.x, rect.y));
        self.ipc.broadcast(&Reply::WindowMenu { window: id, x, y });
    }

    pub fn reload_config(&mut self) {
        let (mut cfg, error) = Config::load();

        if let Some(e) = &error {
            log::error!("config: {e}");

            // The defaults in use for a broken file have no monitor sections,
            // which would set every monitor back: a typo must not do that.
            cfg.monitor = self.cfg.monitor.clone();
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

        // The layout in use goes back to the first one when river takes the
        // new keymap (input.rs), not before: until then the old one is on.
        if keyboard_changed {
            self.rebuild_keymap();
        }

        self.apply_input_config();
        self.reload_rules();
        self.monitors.forget_attempt();
        self.reconcile_monitors();
        log::info!("configuration reloaded");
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
}
