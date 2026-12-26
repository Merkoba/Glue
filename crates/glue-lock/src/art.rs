//! Album art of the track on the media card: reading the picture a player
//! points at, and telling whether it is one worth showing.
//!
//! A player says where its art is in `mpris:artUrl`, and says so loosely:
//! the file may be gone, be no picture, or be a blank stand-in for a track
//! that has none. All of those count as no art, and the card then looks
//! the way it does for a player that names none.

use gtk::gdk_pixbuf::{InterpType, Pixbuf};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

/// Side of the art on the card, in logical pixels.
pub const SIDE: i32 = 56;

/// Side of the texture that is kept: enough for the card on a monitor
/// scaled four times over.
const TEXTURE_SIDE: i32 = SIDE * 4;

/// A picture with a side shorter than this is an icon or a stand-in pixel,
/// not a cover.
const SMALLEST: i32 = 32;

/// How far apart two color values may be and still count as the same, when
/// looking for a picture that is one flat color (JPEG noise is within it).
const FLAT_TOLERANCE: u8 = 8;

/// Whether a player's art URL is one that is read. Local files, and what a
/// streaming player links to; anything else (`data:` and the like) is not.
pub fn readable(url: &str) -> bool {
    ["file://", "https://", "http://"]
        .iter()
        .any(|scheme| url.starts_with(scheme))
}

/// Whether a picture is one flat color all over: what some players hand
/// out for a track without art. Looks at a grid of pixels, not all of them.
fn flat(pixbuf: &Pixbuf) -> bool {
    const GRID: usize = 16;
    let (width, height) = (pixbuf.width() as usize, pixbuf.height() as usize);
    let channels = pixbuf.n_channels() as usize;
    let rowstride = pixbuf.rowstride() as usize;
    let bytes = pixbuf.read_pixel_bytes();

    if pixbuf.bits_per_sample() != 8 || channels == 0 {
        return false;
    }

    let mut first: Option<&[u8]> = None;

    for row in 0..GRID {
        for column in 0..GRID {
            let x = column * (width - 1) / (GRID - 1);
            let y = row * (height - 1) / (GRID - 1);
            let at = y * rowstride + x * channels;

            let Some(pixel) = bytes.get(at..at + channels) else {
                return false;
            };

            let same = first.get_or_insert(pixel);
            let differs = |(a, b): (&u8, &u8)| a.abs_diff(*b) > FLAT_TOLERANCE;

            if pixel.iter().zip(same.iter()).any(differs) {
                return false;
            }
        }
    }

    true
}

/// Read the picture at `url` and make the card's square of it: the middle
/// of the picture, scaled down. `None` when it is not worth showing.
/// Blocks, so it runs on a worker thread.
fn read(url: &str, cancel: &gio::Cancellable) -> Result<Option<gdk::Texture>, glib::Error> {
    let stream = gio::File::for_uri(url).read(Some(cancel))?;
    let pixbuf = Pixbuf::from_stream(&stream, Some(cancel))?;
    let pixbuf = pixbuf.apply_embedded_orientation().unwrap_or(pixbuf);
    let (width, height) = (pixbuf.width(), pixbuf.height());
    let side = width.min(height);

    if side < SMALLEST {
        return Ok(None);
    }

    // The middle square: a cover is square already, and the wide thumbnail
    // of a video has what matters in its middle.
    let square = pixbuf.new_subpixbuf((width - side) / 2, (height - side) / 2, side, side);

    let square = if side > TEXTURE_SIDE {
        square.scale_simple(TEXTURE_SIDE, TEXTURE_SIDE, InterpType::Bilinear)
    } else {
        Some(square)
    };

    Ok(square
        .filter(|square| !flat(square))
        .map(|square| gdk::Texture::for_pixbuf(&square)))
}

/// The art at `url`, or `None` when there is none to show: nothing there,
/// no picture, a stand-in, or `cancel` was cancelled meanwhile.
pub async fn load(url: String, cancel: gio::Cancellable) -> Option<gdk::Texture> {
    let asked = url.clone();
    let read = gio::spawn_blocking(move || read(&url, &cancel)).await;

    match read {
        Ok(Ok(texture)) => texture,
        Ok(Err(e)) => {
            if !e.matches(gio::IOErrorEnum::Cancelled) {
                log::debug!("art: {asked} is not shown: {e}");
            }

            None
        }
        Err(_) => {
            log::warn!("art: reading {asked} failed");
            None
        }
    }
}
