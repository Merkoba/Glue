//! What is behind the lock screen: the wallpaper of the workspace each
//! monitor is on, blurred and dimmed.
//!
//! The image is decoded small, blurred there and left to GTK to stretch
//! over the monitor: a strong blur has no detail that the small size could
//! lose, and it costs next to nothing that way.

use glue_common::config::Desktop;
use glue_common::ipc::{self, OutputState, Reply, Request};
use glue_common::wallpaper::{self, Source};
use gtk::gdk_pixbuf::Pixbuf;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// Width in pixels the wallpaper is decoded to.
const WIDTH: i32 = 384;

/// Reach of one blur pass, in pixels of the small image.
const RADIUS: usize = 6;

/// Box blurs applied in each direction; three come close to a Gaussian.
const PASSES: usize = 3;

/// How bright the wallpaper is left, in percent, so that the text on it
/// reads well.
const BRIGHTNESS: u32 = 55;

/// How long gluewm may take to say which workspaces are shown.
const WM_TIMEOUT: Duration = Duration::from_millis(200);

pub struct Backdrop {
    desktop: Desktop,
    /// The outputs as gluewm had them when the screen was locked; empty
    /// when it could not be asked.
    outputs: Vec<OutputState>,
    /// The wallpapers prepared so far, by their name in the configuration.
    prepared: RefCell<HashMap<String, Option<gdk::Texture>>>,
}

/// Ask gluewm for its outputs, for the workspace each one shows.
fn ask_outputs() -> std::io::Result<Vec<OutputState>> {
    let mut stream = UnixStream::connect(ipc::socket_path())?;
    stream.set_write_timeout(Some(WM_TIMEOUT))?;
    stream.set_read_timeout(Some(WM_TIMEOUT))?;
    stream.write_all(&ipc::to_line(&Request::Get)?)?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply)?;

    match serde_json::from_str::<Reply>(&reply) {
        Ok(Reply::State(state)) => Ok(state.outputs),
        _ => Ok(Vec::new()),
    }
}

/// One pass of a box blur over RGB pixels, along lines: every sample
/// becomes the mean of those up to [`RADIUS`] before and after it on its
/// line, with the ends of the line repeated beyond them.
///
/// There are `lines` lines of `len` pixels; a line starts `line_step` bytes
/// after the one before, and its pixels are `step` bytes apart. That way
/// the same loop blurs along the rows and along the columns.
fn blur_lines(src: &[u8], dst: &mut [u8], lines: usize, len: usize, line_step: usize, step: usize) {
    let window = (2 * RADIUS + 1) as u32;

    for line in 0..lines {
        for channel in 0..3 {
            let start = line * line_step + channel;
            let at = |i: usize| src[start + i.min(len - 1) * step] as u32;

            // The sum of the window around the first pixel, then moved
            // along the line one pixel at a time.
            let mut sum: u32 = (0..=2 * RADIUS).map(|k| at(k.saturating_sub(RADIUS))).sum();

            for i in 0..len {
                dst[start + i * step] = ((sum + window / 2) / window) as u8;
                sum += at(i + RADIUS + 1);
                sum -= at(i.saturating_sub(RADIUS));
            }
        }
    }
}

/// Blur and dim tightly packed RGB pixels in place.
fn frost(pixels: &mut [u8], width: usize, height: usize) {
    let stride = width * 3;
    let mut scratch = vec![0u8; pixels.len()];

    for _ in 0..PASSES {
        blur_lines(pixels, &mut scratch, height, width, stride, 3);
        blur_lines(&scratch, pixels, width, height, 3, stride);
    }

    for value in pixels.iter_mut() {
        *value = (*value as u32 * BRIGHTNESS / 100) as u8;
    }
}

/// The frosted picture of a decoded image.
fn texture_of(pixbuf: &Pixbuf) -> Option<gdk::Texture> {
    let (width, height) = (pixbuf.width() as usize, pixbuf.height() as usize);
    let channels = pixbuf.n_channels() as usize;
    let rowstride = pixbuf.rowstride() as usize;

    if width == 0 || height == 0 || channels < 3 || pixbuf.bits_per_sample() != 8 {
        return None;
    }

    let source = pixbuf.read_pixel_bytes();
    let stride = width * 3;
    let mut pixels = vec![0u8; stride * height];

    // Tightly packed RGB: without the padding at the end of the rows, and
    // without the alpha channel a wallpaper has no use for.
    for y in 0..height {
        for x in 0..width {
            let from = y * rowstride + x * channels;
            let to = y * stride + x * 3;
            pixels[to..to + 3].copy_from_slice(source.get(from..from + 3)?);
        }
    }

    frost(&mut pixels, width, height);

    let texture = gdk::MemoryTexture::new(
        width as i32,
        height as i32,
        gdk::MemoryFormat::R8g8b8,
        &glib::Bytes::from_owned(pixels),
        stride,
    );

    Some(texture.upcast())
}

/// Decode the wallpaper a name of the `[desktop]` section stands for, small,
/// and frost it. `None` for the plain color and when it cannot be loaded.
fn prepare(name: &str) -> Option<gdk::Texture> {
    let decoded = match wallpaper::source(name) {
        Source::None => return None,
        Source::Builtin => {
            let bytes = glib::Bytes::from_static(wallpaper::BUILTIN);
            let stream = gio::MemoryInputStream::from_bytes(&bytes);
            Pixbuf::from_stream_at_scale(&stream, WIDTH, -1, true, gio::Cancellable::NONE)
        }
        Source::File(path) => Pixbuf::from_file_at_scale(&path, WIDTH, -1, true),
    };

    match decoded {
        Ok(pixbuf) => texture_of(&pixbuf),
        Err(e) => {
            log::warn!("cannot load wallpaper {name:?}: {e}");
            None
        }
    }
}

impl Backdrop {
    pub fn new(desktop: &Desktop) -> Backdrop {
        let outputs = ask_outputs().unwrap_or_else(|e| {
            log::debug!("cannot ask gluewm for the workspaces shown: {e}");
            Vec::new()
        });

        Backdrop {
            desktop: desktop.clone(),
            outputs,
            prepared: RefCell::default(),
        }
    }

    /// The frosted wallpaper under a name, prepared once.
    fn prepared(&self, name: &str) -> Option<gdk::Texture> {
        self.prepared
            .borrow_mut()
            .entry(name.to_string())
            .or_insert_with(|| prepare(name))
            .clone()
    }

    /// What to show behind the lock screen of a monitor (all of them
    /// without one, for the preview): the frosted wallpaper of the workspace
    /// it is on, or `None` for a plain background.
    pub fn texture(&self, monitor: Option<&gdk::Monitor>) -> Option<gdk::Texture> {
        let connector = monitor.and_then(|m| m.connector());

        let output = self
            .outputs
            .iter()
            .find(|o| connector.is_some() && o.name.as_deref() == connector.as_deref())
            .or_else(|| self.outputs.first());

        let name = match output {
            Some(output) => self.desktop.wallpaper_for(output.workspace),
            None => &self.desktop.wallpaper,
        };

        // Like on the desktop, a workspace whose own wallpaper cannot be
        // loaded has the general one; only an empty name is the plain color.
        match self.prepared(name) {
            None if !name.is_empty() => self.prepared(&self.desktop.wallpaper),
            texture => texture,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_keeps_a_plain_image_plain() {
        let (width, height) = (9, 5);
        let mut pixels: Vec<u8> = [200u8, 100, 40].repeat(width * height);
        frost(&mut pixels, width, height);

        for pixel in pixels.chunks(3) {
            assert_eq!(pixel, [110, 55, 22]);
        }
    }

    #[test]
    fn blur_spreads_a_dot() {
        let (width, height) = (31, 31);
        let mut pixels = vec![0u8; width * height * 3];
        let middle = (15 * width + 15) * 3;
        pixels[middle..middle + 3].copy_from_slice(&[255, 255, 255]);
        let mut scratch = vec![0u8; pixels.len()];
        blur_lines(&pixels, &mut scratch, height, width, width * 3, 3);
        blur_lines(&scratch, &mut pixels, width, height, 3, width * 3);

        // One pass each way turns the dot into a square of its window.
        let lit = pixels.chunks(3).filter(|p| p[0] > 0).count();
        assert_eq!(lit, (2 * RADIUS + 1) * (2 * RADIUS + 1));
    }
}
