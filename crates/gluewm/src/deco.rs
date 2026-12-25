//! Title bars for windows that leave decoration to the window manager.
//!
//! Each one is a river decoration surface above its window, drawn here with
//! cairo into a shared memory buffer, plus an invisible frame surface around
//! the window that sticks out on all sides as a grip for resizing. This file
//! owns how a title bar looks, where its buttons and grips are, and what
//! pointer input on them does; `wm.rs` decides which windows have one and
//! accounts for its height in the geometry.

use crate::protocol::wm::river_decoration_v1::RiverDecorationV1;
use crate::protocol::wm::river_window_v1::RiverWindowV1;
use crate::wm::{
    resize_cursor, Id, Wm, BTN_LEFT, BTN_RIGHT, EDGE_BOTTOM, EDGE_LEFT, EDGE_RIGHT, EDGE_TOP,
};
use glue_common::config::{Appearance, Color};
use glue_common::Action;
use std::io::Write;
use std::os::fd::{AsFd, FromRawFd};
use std::time::{Duration, Instant};
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_shm::{Format, WlShm};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::QueueHandle;
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::Shape;
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

/// Two presses on the title this close together maximize the window.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// How far the invisible resize grip reaches beyond the window's border.
const GRIP: i32 = 8;

/// Along an edge, this close to its end the grip resizes the corner.
const CORNER: f64 = 32.0;

/// Fill of the close button under the pointer.
const CLOSE_HOVER: Color = Color {
    r: 0xe5,
    g: 0x48,
    b: 0x4d,
    a: 0xff,
};

/// Marks the buffers made here, which are destroyed once river releases them.
pub struct ShmBuffer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Minimize,
    Maximize,
    Close,
}

/// Everything that decides what a title bar looks like; it is redrawn only
/// when this changes.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    /// Width of the window content.
    pub width: i32,
    /// Height of the bar itself.
    pub height: i32,
    /// Border drawn around the bar's top, left and right; 0 for none.
    pub border: i32,
    pub border_color: Color,
    pub scale: i32,
    pub title: String,
    pub focused: bool,
    pub maximized: bool,
    pub hover: Option<Button>,
    pub pressed: Option<Button>,
    pub font: String,
    pub background: Color,
    pub foreground: Color,
}

impl Look {
    /// The parts of the look that come from the configuration and the
    /// window; pointer state is filled in by `update`.
    #[allow(clippy::too_many_arguments)] // One flat list of plain values.
    pub fn new(
        cfg: &Appearance,
        width: i32,
        border: i32,
        border_color: Color,
        scale: i32,
        title: &str,
        focused: bool,
        maximized: bool,
    ) -> Look {
        Look {
            width,
            height: cfg.titlebar_height,
            border,
            border_color,
            scale: scale.max(1),
            title: title.to_string(),
            focused,
            maximized,
            hover: None,
            pressed: None,
            font: cfg.titlebar_font.clone(),
            background: cfg.titlebar_background,
            foreground: cfg.titlebar_foreground,
        }
    }

    /// Size of the whole surface, border included.
    fn size(&self) -> (i32, i32) {
        (self.width + 2 * self.border, self.height + self.border)
    }

    fn button_width(&self) -> i32 {
        self.height * 3 / 2
    }

    /// Left edge of each button, in surface coordinates. They sit at the
    /// right end; a window too narrow for them loses the leftmost first.
    fn buttons(&self) -> [(Button, i32); 3] {
        let bw = self.button_width();
        let right = self.border + self.width;

        [
            (Button::Minimize, right - 3 * bw),
            (Button::Maximize, right - 2 * bw),
            (Button::Close, right - bw),
        ]
    }

    /// The button at a surface position, if any.
    fn button_at(&self, x: f64, y: f64) -> Option<Button> {
        if y < self.border as f64 || y >= (self.border + self.height) as f64 {
            return None;
        }

        let bw = self.button_width() as f64;

        self.buttons()
            .into_iter()
            .find(|(_, left)| {
                let left = *left as f64;
                left >= self.border as f64 && x >= left && x < left + bw
            })
            .map(|(b, _)| b)
    }
}

/// The Wayland globals title bars are made with.
pub struct Globals<'a> {
    pub compositor: &'a WlCompositor,
    pub shm: &'a WlShm,
    pub single_pixel: Option<&'a WpSinglePixelBufferManagerV1>,
    pub viewporter: Option<&'a WpViewporter>,
    pub qh: &'a QueueHandle<Wm>,
}

/// Which of a window's two decoration surfaces the pointer is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Bar,
    Frame,
}

/// Geometry of the resize frame: the window with its title bar and border,
/// grown by the grip on every side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FrameGeom {
    /// Size of the window content.
    content: (i32, i32),
    bar: i32,
    /// Border plus grip.
    margin: i32,
}

impl FrameGeom {
    fn size(&self) -> (i32, i32) {
        (
            self.content.0 + 2 * self.margin,
            self.content.1 + self.bar + 2 * self.margin,
        )
    }

    fn offset(&self) -> (i32, i32) {
        (-self.margin, -(self.bar + self.margin))
    }

    /// Edges a press at a frame position resizes.
    fn edges_at(&self, x: f64, y: f64) -> u32 {
        let (w, h) = self.size();
        grip_edges(x, y, w as f64, h as f64, self.margin as f64)
    }
}

/// Edges to resize for a point on a `w` x `h` box whose outer `margin` is
/// the grip. Near the end of an edge the neighbouring edge joins in.
fn grip_edges(x: f64, y: f64, w: f64, h: f64, margin: f64) -> u32 {
    let near = margin + CORNER;
    let (left, right) = (x < margin, x >= w - margin);
    let (top, bottom) = (y < margin, y >= h - margin);
    let mut edges = 0;

    if left || ((top || bottom) && x < near) {
        edges |= EDGE_LEFT;
    } else if right || ((top || bottom) && x >= w - near) {
        edges |= EDGE_RIGHT;
    }

    if top || ((left || right) && y < near) {
        edges |= EDGE_TOP;
    } else if bottom || ((left || right) && y >= h - near) {
        edges |= EDGE_BOTTOM;
    }

    edges
}

/// The invisible surface over a window whose rim is the resize grip.
///
/// It has to sit above the window: river draws the borders over everything
/// below them and they swallow pointer input, which would leave the visible
/// border, the obvious thing to grab, dead. Its input region is only the
/// rim, so the window and its title bar still get their own input.
struct Frame {
    surface: WlSurface,
    proxy: RiverDecorationV1,
    viewport: WpViewport,
    buffer: WlBuffer,
    /// What is currently mapped, if anything.
    shown: Option<FrameGeom>,
    offset: Option<(i32, i32)>,
}

impl Frame {
    fn new(window: &RiverWindowV1, g: &Globals) -> Option<Frame> {
        let (single_pixel, viewporter) = (g.single_pixel?, g.viewporter?);
        let surface = g.compositor.create_surface(g.qh, ());

        Some(Frame {
            proxy: window.get_decoration_above(&surface, g.qh, ()),
            viewport: viewporter.get_viewport(&surface, g.qh, ()),
            buffer: single_pixel.create_u32_rgba_buffer(0, 0, 0, 0, g.qh, ()),
            surface,
            shown: None,
            offset: None,
        })
    }

    fn destroy(self) {
        self.viewport.destroy();
        self.proxy.destroy();
        self.surface.destroy();
        self.buffer.destroy();
    }

    /// Map the frame with the given geometry, or unmap it.
    fn update(&mut self, want: Option<FrameGeom>, g: &Globals) {
        if let Some(geom) = want {
            let offset = geom.offset();

            if self.offset != Some(offset) {
                self.proxy.set_offset(offset.0, offset.1);
                self.offset = Some(offset);
            }
        }

        if self.shown == want {
            return;
        }

        match want {
            Some(geom) => {
                let (w, h) = geom.size();
                let (cw, ch) = (geom.content.0, geom.content.1 + geom.bar);
                let region = g.compositor.create_region(g.qh, ());
                region.add(0, 0, w, h);
                region.subtract(geom.margin, geom.margin, cw, ch);
                self.surface.set_input_region(Some(&region));
                region.destroy();
                self.surface.attach(Some(&self.buffer), 0, 0);
                self.viewport.set_destination(w.max(1), h.max(1));
                self.surface.damage_buffer(0, 0, 1, 1);
            }
            None => self.surface.attach(None, 0, 0),
        }

        self.proxy.sync_next_commit();
        self.surface.commit();
        self.shown = want;
    }
}

/// The title bar of one window.
pub struct Deco {
    surface: WlSurface,
    proxy: RiverDecorationV1,
    drawn: Option<Look>,
    offset: Option<(i32, i32)>,
    hover: Option<Button>,
    pressed: Option<Button>,
    frame: Option<Frame>,
}

impl Button {
    /// What a click on the button does to its window.
    fn action(self) -> Action {
        match self {
            Button::Minimize => Action::Minimize,
            Button::Maximize => Action::Maximize,
            Button::Close => Action::Close,
        }
    }
}

impl Deco {
    pub fn new(window: &RiverWindowV1, g: &Globals) -> Deco {
        let surface = g.compositor.create_surface(g.qh, ());
        let proxy = window.get_decoration_above(&surface, g.qh, ());

        Deco {
            surface,
            proxy,
            drawn: None,
            offset: None,
            hover: None,
            pressed: None,
            frame: Frame::new(window, g),
        }
    }

    pub fn destroy(self) {
        if let Some(frame) = self.frame {
            frame.destroy();
        }

        self.proxy.destroy();
        self.surface.destroy();
    }

    /// Which part of this decoration a surface is, if it belongs to it.
    fn part_of(&self, surface: &WlSurface) -> Option<Part> {
        if self.surface == *surface {
            Some(Part::Bar)
        } else if self.frame.as_ref().is_some_and(|f| f.surface == *surface) {
            Some(Part::Frame)
        } else {
            None
        }
    }

    /// Edges a press at this position starts resizing; 0 for none.
    fn resize_edges(&self, part: Part, x: f64, y: f64) -> u32 {
        match part {
            Part::Frame => self
                .frame
                .as_ref()
                .and_then(|f| f.shown)
                .map_or(0, |geom| geom.edges_at(x, y)),
            Part::Bar => match &self.drawn {
                // The border drawn around the bar is part of the grip.
                Some(look) if !look.maximized && look.border > 0 => {
                    let (w, h) = look.size();

                    // Tall enough that the bottom of the bar is no edge.
                    let h = (h + 2 * look.border) as f64 + 2.0 * CORNER;

                    grip_edges(x, y, w as f64, h, look.border as f64)
                }
                _ => 0,
            },
        }
    }

    /// Bring the surfaces in line with `look` and the height of the window
    /// content. Must run inside a manage or render sequence.
    pub fn update(&mut self, mut look: Look, content_height: i32, g: &Globals) {
        let (shm, qh) = (g.shm, g.qh);
        look.hover = self.hover;
        look.pressed = self.pressed;

        // A maximized window cannot be resized, and its grip would stick
        // out onto the panel and the neighbouring monitor.
        let geom = (!look.maximized).then_some(FrameGeom {
            content: (look.width, content_height),
            bar: look.height,
            margin: look.border + GRIP,
        });

        if let Some(frame) = &mut self.frame {
            frame.update(geom, g);
        }

        // The bar sits on top of the window content, wrapped by its border.
        let offset = (-look.border, -(look.height + look.border));

        if self.offset != Some(offset) {
            self.proxy.set_offset(offset.0, offset.1);
            self.offset = Some(offset);
        }

        if self.drawn.as_ref() == Some(&look) {
            return;
        }

        match draw(&look).and_then(|image| make_buffer(image, shm, qh)) {
            Ok(buffer) => {
                self.surface.set_buffer_scale(look.scale);
                self.surface.attach(Some(&buffer), 0, 0);
                self.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
                self.proxy.sync_next_commit();
                self.surface.commit();
            }
            Err(e) => log::warn!("cannot draw a title bar: {e}"),
        }

        // Also after a failure, so a broken font is not retried every frame.
        self.drawn = Some(look);
    }
}

/// Set a cairo source color.
fn source(cr: &cairo::Context, c: Color, alpha: f64) {
    cr.set_source_rgba(
        c.r as f64 / 255.0,
        c.g as f64 / 255.0,
        c.b as f64 / 255.0,
        c.a as f64 / 255.0 * alpha,
    );
}

/// Render a title bar into an image of `look.size()` times the scale.
fn draw(look: &Look) -> Result<cairo::ImageSurface, String> {
    let err = |e: cairo::Error| e.to_string();
    let (w, h) = look.size();
    let (b, bar) = (look.border as f64, look.height as f64);

    let image = cairo::ImageSurface::create(
        cairo::Format::ARgb32,
        (w * look.scale).max(1),
        (h * look.scale).max(1),
    )
    .map_err(err)?;

    let cr = cairo::Context::new(&image).map_err(err)?;
    cr.scale(look.scale as f64, look.scale as f64);
    cr.set_operator(cairo::Operator::Source);
    source(&cr, look.border_color, 1.0);
    cr.paint().map_err(err)?;
    source(&cr, look.background, 1.0);
    cr.rectangle(b, b, look.width as f64, bar);
    cr.fill().map_err(err)?;
    cr.set_operator(cairo::Operator::Over);
    let dim = if look.focused { 1.0 } else { 0.5 };
    let bw = look.button_width() as f64;
    let mut buttons_left = b + look.width as f64;

    for (button, left) in look.buttons() {
        let left = left as f64;

        if left < b {
            continue;
        }

        buttons_left = buttons_left.min(left);
        let hover = look.hover == Some(button);
        let pressed = look.pressed == Some(button);
        let close = button == Button::Close;

        if hover || pressed {
            match (close, pressed) {
                (true, true) => source(&cr, CLOSE_HOVER, 0.75),
                (true, false) => source(&cr, CLOSE_HOVER, 1.0),
                (false, true) => source(&cr, look.foreground, 0.2),
                (false, false) => source(&cr, look.foreground, 0.1),
            }

            cr.rectangle(left, b, bw, bar);
            cr.fill().map_err(err)?;
        }

        // Glyphs are drawn on half pixels so one-pixel lines stay crisp.
        let (cx, cy) = (
            (left + bw / 2.0).floor() + 0.5,
            (b + bar / 2.0).floor() + 0.5,
        );
        let r = (bar / 6.0).round().max(3.0);
        cr.set_line_width(1.0);

        if close && hover {
            cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        } else {
            source(&cr, look.foreground, if hover { 1.0 } else { dim });
        }

        match button {
            Button::Minimize => {
                cr.move_to(cx - r, cy);
                cr.line_to(cx + r, cy);
            }
            Button::Maximize if look.maximized => {
                // Two overlapping squares: "restore".
                let s = 2.0;
                cr.rectangle(cx - r, cy - r + s, 2.0 * r - s, 2.0 * r - s);
                cr.move_to(cx - r + s, cy - r + s);
                cr.line_to(cx - r + s, cy - r);
                cr.line_to(cx + r, cy - r);
                cr.line_to(cx + r, cy + r - s);
                cr.line_to(cx + r - s, cy + r - s);
            }
            Button::Maximize => cr.rectangle(cx - r, cy - r, 2.0 * r, 2.0 * r),
            Button::Close => {
                cr.move_to(cx - r, cy - r);
                cr.line_to(cx + r, cy + r);
                cr.move_to(cx + r, cy - r);
                cr.line_to(cx - r, cy + r);
            }
        }

        cr.stroke().map_err(err)?;
    }

    // The title is centered on the whole bar, and only moves off center
    // when it would otherwise run into the buttons.
    let pad = (bar / 3.0).round();
    let room = buttons_left - b - 2.0 * pad;

    if room > bar && !look.title.is_empty() {
        let layout = pangocairo::functions::create_layout(&cr);
        let mut font = pango::FontDescription::from_string(&look.font);

        if font.size() == 0 {
            font.set_absolute_size(bar * 0.45 * pango::SCALE as f64);
        }

        layout.set_font_description(Some(&font));
        layout.set_single_paragraph_mode(true);
        layout.set_ellipsize(pango::EllipsizeMode::End);
        layout.set_width((room * pango::SCALE as f64) as i32);
        layout.set_text(&look.title);
        let (tw, th) = layout.pixel_size();
        let centered = b + (look.width as f64 - tw as f64) / 2.0;
        let x = centered.min(buttons_left - pad - tw as f64).max(b + pad);
        source(&cr, look.foreground, dim);
        cr.move_to(x.round(), (b + (bar - th as f64) / 2.0).round());
        pangocairo::functions::show_layout(&cr, &layout);
    }

    drop(cr);
    image.flush();
    Ok(image)
}

/// Copy an image into a new `wl_buffer`. Each buffer gets a small shared
/// memory file of its own, which river keeps alive for as long as it needs.
fn make_buffer(
    mut image: cairo::ImageSurface,
    shm: &WlShm,
    qh: &QueueHandle<Wm>,
) -> Result<WlBuffer, String> {
    let (width, height, stride) = (image.width(), image.height(), image.stride());
    let data = image.data().map_err(|e| e.to_string())?;

    // SAFETY: the name is a valid NUL-terminated string, and the returned
    // descriptor is checked before use.
    let fd = unsafe { libc::memfd_create(c"glue-titlebar".as_ptr(), libc::MFD_CLOEXEC) };

    if fd < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }

    // SAFETY: `fd` was just created and is owned by nothing else.
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };

    file.write_all(&data).map_err(|e| e.to_string())?;
    let pool = shm.create_pool(file.as_fd(), stride * height, qh, ());

    // Cairo's ARGB32 is premultiplied and native-endian, exactly this format.
    let buffer = pool.create_buffer(0, width, height, stride, Format::Argb8888, qh, ShmBuffer);

    pool.destroy();
    Ok(buffer)
}

/// Where a seat's pointer is, when it is on a title bar or resize grip.
#[derive(Default)]
pub struct PointerState {
    /// Window whose decoration the pointer is on, and where on which part.
    over: Option<(Id, Part, f64, f64)>,
    /// Last press on a title (not a button), to detect double clicks.
    last_press: Option<(Id, Instant)>,
}

/// Pointer input on title bars; `wl_seat` is the global name of the seat
/// the events came from.
impl Wm {
    fn pointer_state(&mut self, wl_seat: u32) -> Option<&mut PointerState> {
        self.wl_seats
            .iter_mut()
            .find(|e| e.name == wl_seat)
            .map(|e| &mut e.deco_pointer)
    }

    fn deco_mut(&mut self, window: Id) -> Option<&mut Deco> {
        self.window_mut(window).and_then(|w| w.deco.as_mut())
    }

    /// Recompute what of `window`'s decoration is under the pointer, and
    /// show it: the hovered button is redrawn, a grip changes the cursor.
    /// Returns the button and the resize edges at that position.
    fn deco_hover(
        &mut self,
        wl_seat: u32,
        window: Id,
        at: Option<(Part, f64, f64)>,
    ) -> (Option<Button>, u32) {
        let Some(deco) = self.deco_mut(window) else {
            return (None, 0);
        };

        let edges = at.map_or(0, |(part, x, y)| deco.resize_edges(part, x, y));

        let hover = match (at, &deco.drawn) {
            (Some((Part::Bar, x, y)), Some(look)) if edges == 0 => look.button_at(x, y),
            _ => None,
        };

        if deco.hover != hover {
            deco.hover = hover;

            // A press only counts while the pointer stays on its button.
            if deco.pressed != hover {
                deco.pressed = None;
            }

            self.dirty();
        }

        let seat = self.seat_by_wl_name(wl_seat).map(|s| s.id);

        // On our own surfaces the cursor is up to us.
        if let (Some(seat), Some(_)) = (seat, at) {
            let shape = if edges != 0 {
                resize_cursor(edges)
            } else {
                Shape::Default
            };

            self.set_cursor(seat, Some(shape));
        }

        (hover, edges)
    }

    /// Where on the screen a point of a window's decoration is.
    ///
    /// River reports the pointer position only in manage sequences, so
    /// what `Seat::pointer_pos` holds is out of date by the time a press on
    /// a decoration arrives; this is the exact position instead.
    fn deco_to_global(&self, window: Id, part: Part, x: f64, y: f64) -> Option<(i32, i32)> {
        let w = self.window(window)?;
        let deco = w.deco.as_ref()?;
        let pos = w.sent.pos?;

        let offset = match part {
            Part::Bar => deco.offset?,
            Part::Frame => deco.frame.as_ref()?.offset?,
        };

        Some((pos.0 + offset.0 + x as i32, pos.1 + offset.1 + y as i32))
    }

    pub fn deco_pointer_enter(&mut self, wl_seat: u32, surface: &WlSurface, x: f64, y: f64) {
        let found = self.windows.iter().find_map(|w| {
            let part = w.deco.as_ref()?.part_of(surface)?;
            Some((w.id, part))
        });

        // Not on a decoration any more, whatever was noted before: no leave
        // comes for a surface that was destroyed under the pointer.
        let Some((window, part)) = found else {
            if let Some(p) = self.pointer_state(wl_seat) {
                p.over = None;
            }

            return;
        };

        if let Some(p) = self.pointer_state(wl_seat) {
            p.over = Some((window, part, x, y));
        }

        // Whatever cursor the previous surface had set is still showing.
        if let Some(seat) = self.seat_by_wl_name(wl_seat) {
            seat.cursor = None;
        }

        self.deco_hover(wl_seat, window, Some((part, x, y)));
    }

    pub fn deco_pointer_leave(&mut self, wl_seat: u32) {
        let over = self.pointer_state(wl_seat).and_then(|p| p.over.take());

        if let Some((window, ..)) = over {
            self.deco_hover(wl_seat, window, None);
        }
    }

    pub fn deco_pointer_motion(&mut self, wl_seat: u32, x: f64, y: f64) {
        let Some(p) = self.pointer_state(wl_seat) else {
            return;
        };

        let Some(over) = &mut p.over else { return };
        (over.2, over.3) = (x, y);
        let (window, part) = (over.0, over.1);
        self.deco_hover(wl_seat, window, Some((part, x, y)));
    }

    pub fn deco_pointer_button(&mut self, wl_seat: u32, button: u32, pressed: bool) {
        let Some((window, part, x, y)) = self.pointer_state(wl_seat).and_then(|p| p.over) else {
            return;
        };

        // The window closed or lost its title bar with the pointer on it,
        // and this event was already on its way: nothing is left to act on,
        // and focusing a window that is gone would leave it in the focus
        // history for good.
        if self.deco_mut(window).is_none() {
            if let Some(p) = self.pointer_state(wl_seat) {
                p.over = None;
            }

            return;
        }

        // A right click on the title bar asks for the menu of the window,
        // which the panel shows where the click was.
        if button == BTN_RIGHT && pressed && part == Part::Bar {
            self.focus_and_raise(window);
            let at = self.deco_to_global(window, part, x, y);
            self.window_menu(window, at);
            self.dirty();
            return;
        }

        if button != BTN_LEFT {
            return;
        }

        // A release only gets here while river has not started the move or
        // resize its press asked for: once it has, no surface has the
        // pointer and river reports the release itself. It never does for a
        // button let go before that (a quick click, or one queued up behind
        // a slow sequence), and the window would stay stuck to the pointer
        // until the next click. So the operation ends here.
        if !pressed {
            if let Some(seat) = self.seat_by_wl_name(wl_seat).map(|s| s.id) {
                self.op_release(seat);
            }
        }

        let (hit, edges) = self.deco_hover(wl_seat, window, Some((part, x, y)));

        if !pressed {
            let armed = self.deco_mut(window).and_then(|d| d.pressed.take());

            if let Some(armed) = armed.filter(|_| armed == hit) {
                self.queue_action(armed.action(), Some(window));
            }

            self.dirty();
            return;
        }

        self.focus_and_raise(window);
        let global = self.deco_to_global(window, part, x, y);

        // Moves and resizes are measured from where the press happened.
        let seat = self.seat_by_wl_name(wl_seat).map(|seat| {
            seat.pointer_pos = global.unwrap_or(seat.pointer_pos);
            seat.id
        });

        if edges != 0 {
            if let Some(seat) = seat {
                self.start_resize(seat, window, Some(edges));
            }

            self.dirty();
            return;
        }

        if let Some(b) = hit {
            if let Some(deco) = self.deco_mut(window) {
                deco.pressed = Some(b);
            }

            self.dirty();
            return;
        }

        let now = Instant::now();

        let double = self
            .pointer_state(wl_seat)
            .and_then(|p| p.last_press.replace((window, now)))
            .is_some_and(|(w, t)| w == window && now.duration_since(t) <= DOUBLE_CLICK);

        if double {
            if let Some(p) = self.pointer_state(wl_seat) {
                p.last_press = None;
            }

            self.queue_action(Action::Maximize, Some(window));
        } else if let Some(seat) = seat {
            self.start_move(seat, window);
        }

        self.dirty();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(width: i32, border: i32) -> Look {
        let cfg = glue_common::Config::defaults().appearance;
        let color = cfg.border_focused;
        Look::new(&cfg, width, border, color, 1, "title", true, false)
    }

    #[test]
    fn buttons_sit_at_the_right_end() {
        let l = look(400, 2);
        assert_eq!(l.height, 30);
        assert_eq!(l.button_at(401.0, 10.0), Some(Button::Close));
        assert_eq!(l.button_at(340.0, 10.0), Some(Button::Maximize));
        assert_eq!(l.button_at(300.0, 10.0), Some(Button::Minimize));
        assert_eq!(l.button_at(200.0, 10.0), None);

        // The border around the bar belongs to no button.
        assert_eq!(l.button_at(401.0, 1.0), None);
        assert_eq!(l.button_at(403.0, 10.0), None);
    }

    #[test]
    fn narrow_windows_drop_buttons_from_the_left() {
        let l = look(100, 0);
        assert_eq!(l.button_at(90.0, 10.0), Some(Button::Close));
        assert_eq!(l.button_at(40.0, 10.0), Some(Button::Maximize));
        assert_eq!(l.button_at(5.0, 10.0), None);
    }

    #[test]
    fn grips_resize_edges_and_corners() {
        let geom = FrameGeom {
            content: (400, 300),
            bar: 30,
            margin: 8,
        };

        assert_eq!(geom.size(), (416, 346));
        assert_eq!(geom.edges_at(3.0, 150.0), EDGE_LEFT);
        assert_eq!(geom.edges_at(412.0, 150.0), EDGE_RIGHT);
        assert_eq!(geom.edges_at(200.0, 2.0), EDGE_TOP);
        assert_eq!(geom.edges_at(200.0, 343.0), EDGE_BOTTOM);
        assert_eq!(geom.edges_at(3.0, 3.0), EDGE_LEFT | EDGE_TOP);
        assert_eq!(geom.edges_at(20.0, 343.0), EDGE_LEFT | EDGE_BOTTOM);
        assert_eq!(geom.edges_at(412.0, 330.0), EDGE_RIGHT | EDGE_BOTTOM);
    }

    #[test]
    fn draws_at_any_scale() {
        let mut l = look(300, 2);
        l.scale = 2;
        let image = draw(&l).expect("a title bar can be drawn");
        assert_eq!((image.width(), image.height()), (608, 64));
    }
}
