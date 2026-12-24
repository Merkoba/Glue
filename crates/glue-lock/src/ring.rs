//! The ring in the middle of the lock screen, which stands in for a visible
//! password field: every key lights up an arc somewhere on it, so typing is
//! seen without telling how much was typed. It also shows a check running
//! (an arc going round) and a refused password (red, with a shake).
//!
//! It is drawn with cairo and animated by the frame clock only while there
//! is something moving; a ring at rest costs nothing.

use glue_common::config::{Color, Config};
use gtk::prelude::*;
use gtk::{cairo, glib};
use std::cell::{Cell, RefCell};
use std::f64::consts::{PI, TAU};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Width and height of the widget, in pixels.
const SIZE: i32 = 220;

/// Width of the ring's line.
const THICKNESS: f64 = 6.0;

/// Room left around the ring, for the shake and the round ends of the arcs.
const MARGIN: f64 = 18.0;

/// Length of the arc a key lights up, as an angle.
const KEY_SPAN: f64 = PI / 3.0;

/// How long the arc of a key takes to fade away.
const KEY_FADE: Duration = Duration::from_millis(220);

/// Most arcs kept at once; a held key would add them without end.
const MAX_ARCS: usize = 24;

/// Length of the arc that goes round during a check, and the time it takes
/// to go round once.
const SPINNER_SPAN: f64 = PI / 2.0;
const SPINNER_TURN: Duration = Duration::from_millis(1100);

/// How long the ring takes to go back from the color of a flash to its own.
const WRONG_FADE: Duration = Duration::from_millis(700);
const CLEARED_FADE: Duration = Duration::from_millis(250);

/// The shake after a refused password: how long, how far, how many swings.
const SHAKE_TIME: Duration = Duration::from_millis(450);
const SHAKE_REACH: f64 = 10.0;
const SHAKE_SWINGS: f64 = 3.0;

/// Red, green and blue, each 0.0 to 1.0.
type Rgb = (f64, f64, f64);

/// What a key did to the password.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Key {
    Typed,
    Erased,
}

/// The arc a key lit up.
struct Arc {
    /// Where its middle is on the ring.
    angle: f64,
    key: Key,
    born: Instant,
}

/// The ring taking another color for a moment.
struct Flash {
    color: Rgb,
    since: Instant,
    fade: Duration,
}

#[derive(Default)]
struct State {
    arcs: Vec<Arc>,
    /// Since when a password is being checked.
    verifying: Option<Instant>,
    flash: Option<Flash>,
    /// Since when the ring shakes.
    shake: Option<Instant>,
}

/// The colors the ring is drawn in.
struct Palette {
    background: Rgb,
    foreground: Rgb,
    accent: Rgb,
    erase: Rgb,
    wrong: Rgb,
}

pub struct Ring {
    pub area: gtk::DrawingArea,
    palette: Palette,
    state: RefCell<State>,
    /// The frame clock is redrawing the ring.
    ticking: Cell<bool>,
}

fn rgb(c: Color) -> Rgb {
    (c.r as f64 / 255.0, c.g as f64 / 255.0, c.b as f64 / 255.0)
}

/// The color `t` of the way from `a` to `b`.
fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let part = |a: f64, b: f64| a + (b - a) * t;
    (part(a.0, b.0), part(a.1, b.1), part(a.2, b.2))
}

/// How far `since` is through `span`, from 0.0 to 1.0 when it is over.
fn progress(since: Instant, span: Duration, now: Instant) -> f64 {
    let elapsed = now.saturating_duration_since(since).as_secs_f64();
    (elapsed / span.as_secs_f64()).clamp(0.0, 1.0)
}

impl Ring {
    pub fn new(cfg: &Config) -> Rc<Ring> {
        let area = gtk::DrawingArea::new();
        area.set_content_width(SIZE);
        area.set_content_height(SIZE);
        area.set_halign(gtk::Align::Center);

        let ring = Rc::new(Ring {
            area,
            palette: Palette {
                background: rgb(cfg.panel.background),
                foreground: rgb(cfg.panel.foreground),
                accent: rgb(cfg.panel.accent),
                erase: (0.94, 0.64, 0.37),
                wrong: (1.0, 0.48, 0.45),
            },
            state: RefCell::default(),
            ticking: Cell::new(false),
        });

        let weak = Rc::downgrade(&ring);

        ring.area.set_draw_func(move |_, cr, width, height| {
            if let Some(ring) = weak.upgrade() {
                ring.draw(cr, width as f64, height as f64);
            }
        });

        ring
    }

    /// A key added to the password.
    pub fn typed(self: &Rc<Self>) {
        self.key(Key::Typed);
    }

    /// A key took something off the password.
    pub fn erased(self: &Rc<Self>) {
        self.key(Key::Erased);
    }

    /// What was typed is gone, all of it at once.
    pub fn cleared(self: &Rc<Self>) {
        let mut state = self.state.borrow_mut();
        state.arcs.clear();

        state.flash = Some(Flash {
            color: self.palette.erase,
            since: Instant::now(),
            fade: CLEARED_FADE,
        });

        drop(state);
        self.animate();
    }

    /// A check of the password started, or is over.
    pub fn set_verifying(self: &Rc<Self>, verifying: bool) {
        let mut state = self.state.borrow_mut();

        if verifying == state.verifying.is_some() {
            return;
        }

        state.verifying = verifying.then(Instant::now);
        state.arcs.clear();
        drop(state);
        self.animate();
    }

    /// The password was refused.
    pub fn wrong(self: &Rc<Self>) {
        let now = Instant::now();
        let mut state = self.state.borrow_mut();
        state.shake = Some(now);

        state.flash = Some(Flash {
            color: self.palette.wrong,
            since: now,
            fade: WRONG_FADE,
        });

        drop(state);
        self.animate();
    }

    /// Light up an arc for a key, at a place that says nothing about it.
    fn key(self: &Rc<Self>, key: Key) {
        let mut state = self.state.borrow_mut();

        if state.arcs.len() >= MAX_ARCS {
            state.arcs.remove(0);
        }

        state.arcs.push(Arc {
            angle: glib::random_double_range(0.0, TAU),
            key,
            born: Instant::now(),
        });

        drop(state);
        self.animate();
    }

    /// Redraw, and keep redrawing with the frame clock until all is at rest.
    fn animate(self: &Rc<Self>) {
        self.area.queue_draw();

        if self.ticking.replace(true) {
            return;
        }

        let weak = Rc::downgrade(self);

        self.area.add_tick_callback(move |area, _| {
            let Some(ring) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };

            area.queue_draw();

            if ring.settle(Instant::now()) {
                return glib::ControlFlow::Continue;
            }

            ring.ticking.set(false);
            glib::ControlFlow::Break
        });
    }

    /// Forget what has run its course. True while something is still moving.
    fn settle(&self, now: Instant) -> bool {
        let mut state = self.state.borrow_mut();
        state
            .arcs
            .retain(|arc| progress(arc.born, KEY_FADE, now) < 1.0);

        if state
            .flash
            .as_ref()
            .is_some_and(|f| progress(f.since, f.fade, now) >= 1.0)
        {
            state.flash = None;
        }

        if state
            .shake
            .is_some_and(|since| progress(since, SHAKE_TIME, now) >= 1.0)
        {
            state.shake = None;
        }

        !state.arcs.is_empty()
            || state.verifying.is_some()
            || state.flash.is_some()
            || state.shake.is_some()
    }

    /// Paint the ring as it is right now.
    fn draw(&self, cr: &cairo::Context, width: f64, height: f64) {
        let now = Instant::now();
        let state = self.state.borrow();
        let palette = &self.palette;
        let radius = (width.min(height) / 2.0 - MARGIN).max(1.0);

        // The shake swings sideways and dies down.
        let offset = state.shake.map_or(0.0, |since| {
            let t = progress(since, SHAKE_TIME, now);
            SHAKE_REACH * (t * TAU * SHAKE_SWINGS).sin() * (1.0 - t)
        });

        let (x, y) = (width / 2.0 + offset, height / 2.0);

        // Cairo reports drawing errors through its results. There is
        // nothing to do about one here, and the next frame draws again.
        let fill = |color: Rgb, alpha: f64| {
            cr.set_source_rgba(color.0, color.1, color.2, alpha);
            let _ = cr.fill();
        };

        let stroke = |color: Rgb, alpha: f64, from: f64, to: f64| {
            cr.set_source_rgba(color.0, color.1, color.2, alpha);
            cr.new_path();
            cr.arc(x, y, radius, from, to);
            let _ = cr.stroke();
        };

        // A dark disc, so that the ring reads on any wallpaper.
        cr.new_path();
        cr.arc(x, y, radius, 0.0, TAU);
        fill(palette.background, 0.45);

        cr.set_line_width(THICKNESS);
        cr.set_line_cap(cairo::LineCap::Round);

        // The ring itself: dim at rest, in the accent color during a check,
        // and on its way back from the color of a flash.
        let (rest, rest_alpha) = match state.verifying {
            Some(_) => (palette.accent, 0.35),
            None => (palette.foreground, 0.22),
        };

        let (color, alpha) = match &state.flash {
            Some(flash) => {
                let t = progress(flash.since, flash.fade, now);
                (mix(flash.color, rest, t), 1.0 + (rest_alpha - 1.0) * t)
            }
            None => (rest, rest_alpha),
        };

        stroke(color, alpha, 0.0, TAU);

        // The keys, each fading where it landed.
        for arc in &state.arcs {
            let color = match arc.key {
                Key::Typed => palette.accent,
                Key::Erased => palette.erase,
            };

            let left = 1.0 - progress(arc.born, KEY_FADE, now);
            let (from, to) = (arc.angle - KEY_SPAN / 2.0, arc.angle + KEY_SPAN / 2.0);
            stroke(color, left, from, to);
        }

        // The check: an arc going round, starting at the top.
        if let Some(since) = state.verifying {
            let turns =
                now.saturating_duration_since(since).as_secs_f64() / SPINNER_TURN.as_secs_f64();
            let from = turns.fract() * TAU - PI / 2.0;
            stroke(palette.accent, 1.0, from, from + SPINNER_SPAN);
        }
    }
}
