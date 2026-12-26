//! The card at the bottom of the lock screen: what is playing (with its
//! album art, when it has any), previous / play / next, and the volume of
//! the default output.
//!
//! Nothing in it takes the keyboard focus, which stays with the password
//! field whatever is clicked.

use crate::art;
use crate::Shared;
use glue_services::audio::Audio;
use glue_services::mpris::{Mpris, Player};
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long after the user moved the volume slider it is left alone: the
/// audio server reports every step of a drag a moment later, and following
/// those reports would pull the slider back under the pointer.
const SLIDER_HOLD: Duration = Duration::from_millis(400);

pub struct Media {
    pub root: gtk::Box,
    /// Title, artist and the buttons; hidden while nothing plays.
    player_box: gtk::Box,
    /// The album art, in the frame that rounds its corners; the frame is
    /// hidden while the track has none.
    art_frame: gtk::Box,
    art: gtk::Image,
    title: gtk::Label,
    artist: gtk::Label,
    previous: gtk::Button,
    play: gtk::Button,
    play_icon: gtk::Image,
    next: gtk::Button,
    volume_row: gtk::Box,
    mute_icon: gtk::Image,
    slider: gtk::Scale,
    value: gtk::Label,
    mpris: Rc<Mpris>,
    audio: Option<Rc<Audio>>,
    /// Bus name of the player that is shown, which the buttons act on.
    shown: RefCell<Option<String>>,
    /// The art that is shown or being read: its URL and the track it is of.
    art_key: RefCell<Option<ArtKey>>,
    /// Stops the read of art that is no longer asked for.
    art_cancel: RefCell<Option<gio::Cancellable>>,
    /// Set while the slider is moved to follow the audio server, so that
    /// the move is not taken for the user's and sent back.
    following: Cell<bool>,
    /// When the user last moved the slider.
    touched: Cell<Option<Instant>>,
    /// A look at the volume is scheduled for when the slider is let go.
    resync: Cell<bool>,
}

/// What tells one track's art from another's: the URL, and the title and
/// artist with it, as some players write every track's art to the same file.
type ArtKey = (String, String, String);

/// A round button showing an icon, that never takes the keyboard focus.
fn icon_button(icon: &str, size: i32, class: Option<&str>) -> (gtk::Button, gtk::Image) {
    let image = gtk::Image::from_icon_name(icon);
    image.set_pixel_size(size);
    let button = gtk::Button::new();
    button.set_child(Some(&image));
    button.add_css_class("lock-button");
    button.set_focusable(false);
    button.set_focus_on_click(false);
    button.set_valign(gtk::Align::Center);

    if let Some(class) = class {
        button.add_css_class(class);
    }

    (button, image)
}

/// A line of text that is cut short with an ellipsis when it is long.
fn line(class: &str) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.add_css_class(class);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(34);

    // Whatever a player calls its track: a title with line breaks in it
    // would otherwise make the card as tall as it likes.
    label.set_single_line_mode(true);

    label
}

/// The player to show: one that is playing, the one shown before over
/// others, or else whichever is there. Players that take no commands are
/// left out, as the buttons would do nothing.
fn pick(players: &[Player], shown: Option<&str>) -> Option<Player> {
    let usable = || players.iter().filter(|p| p.can_control);
    let was_shown = |p: &&Player| shown == Some(p.bus.as_str());

    usable()
        .find(|p| p.playing() && was_shown(p))
        .or_else(|| usable().find(|p| p.playing()))
        .or_else(|| usable().find(was_shown))
        .or_else(|| usable().next())
        .cloned()
}

/// Icon for a volume in percent.
fn volume_icon(volume: u32, muted: bool) -> &'static str {
    match volume {
        _ if muted => "audio-volume-muted-symbolic",
        0 => "audio-volume-muted-symbolic",
        1..=33 => "audio-volume-low-symbolic",
        34..=66 => "audio-volume-medium-symbolic",
        _ => "audio-volume-high-symbolic",
    }
}

impl Media {
    pub fn new(shared: &Shared, mpris: &Rc<Mpris>) -> Rc<Media> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("lock-media");
        root.set_halign(gtk::Align::Center);
        root.set_size_request(400, -1);

        // What is playing.
        let player_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let track = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        track.set_halign(gtk::Align::Center);

        // The frame clips the picture to its rounded corners.
        let art_frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        art_frame.add_css_class("lock-art");
        art_frame.set_overflow(gtk::Overflow::Hidden);
        art_frame.set_valign(gtk::Align::Center);
        art_frame.set_visible(false);

        let art = gtk::Image::new();
        art.set_pixel_size(art::SIDE);
        art_frame.append(&art);
        let names = gtk::Box::new(gtk::Orientation::Vertical, 2);
        names.set_valign(gtk::Align::Center);
        let title = line("lock-track-title");
        let artist = line("lock-track-artist");
        names.append(&title);
        names.append(&artist);
        track.append(&art_frame);
        track.append(&names);
        player_box.append(&track);

        let transport = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        transport.add_css_class("lock-transport");
        transport.set_halign(gtk::Align::Center);
        let (previous, _) = icon_button("media-skip-backward-symbolic", 20, None);
        let (play, play_icon) = icon_button("media-playback-start-symbolic", 24, Some("play"));
        let (next, _) = icon_button("media-skip-forward-symbolic", 20, None);
        transport.append(&previous);
        transport.append(&play);
        transport.append(&next);
        player_box.append(&transport);
        root.append(&player_box);

        // The volume.
        let volume_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        volume_row.add_css_class("lock-volume");
        let (mute, mute_icon) = icon_button("audio-volume-high-symbolic", 18, Some("small"));
        let max = shared.cfg.panel.volume_max as f64;
        let slider = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, max, 1.0);
        slider.add_css_class("lock-slider");
        slider.set_increments(shared.cfg.panel.volume_step as f64, 5.0);
        slider.set_round_digits(0);
        slider.set_draw_value(false);
        slider.set_hexpand(true);
        slider.set_focusable(false);
        let value = gtk::Label::new(None);
        value.add_css_class("lock-volume-value");
        value.set_width_chars(5);
        value.set_xalign(1.0);
        volume_row.append(&mute);
        volume_row.append(&slider);
        volume_row.append(&value);
        root.append(&volume_row);

        let media = Rc::new(Media {
            root,
            player_box,
            art_frame,
            art,
            title,
            artist,
            previous,
            play,
            play_icon,
            next,
            volume_row,
            mute_icon,
            slider,
            value,
            mpris: mpris.clone(),
            audio: shared.audio.clone(),
            shown: RefCell::default(),
            art_key: RefCell::default(),
            art_cancel: RefCell::default(),
            following: Cell::new(false),
            touched: Cell::new(None),
            resync: Cell::new(false),
        });

        let buttons = [
            (&media.previous, "Previous"),
            (&media.play, "PlayPause"),
            (&media.next, "Next"),
        ];

        for (button, method) in buttons {
            let weak = Rc::downgrade(&media);

            button.connect_clicked(move |_| {
                let Some(media) = weak.upgrade() else { return };
                let shown = media.shown.borrow().clone();

                if let Some(bus) = shown {
                    media.mpris.control(&bus, method);
                }
            });
        }

        mpris
            .changed
            .connect_weak(&media, |media| media.update_player());

        if let Some(audio) = &media.audio {
            audio
                .changed
                .connect_weak(&media, |media| media.update_volume());

            let a = audio.clone();
            mute.connect_clicked(move |_| a.toggle_mute());
            let weak = Rc::downgrade(&media);

            media.slider.connect_value_changed(move |slider| {
                if let Some(media) = weak.upgrade() {
                    media.slider_moved(slider.value().round() as u32);
                }
            });
        }

        media.update_player();
        media.update_volume();
        media
    }

    /// Show the player there is to show, or hide that part of the card.
    fn update_player(self: &Rc<Self>) {
        let player = pick(&self.mpris.players(), self.shown.borrow().as_deref());

        if let Some(player) = &player {
            // A player that names no track shows as itself.
            let (title, artist) = if player.title.is_empty() {
                (player.identity.as_str(), "")
            } else if player.artist.is_empty() {
                (player.title.as_str(), player.identity.as_str())
            } else {
                (player.title.as_str(), player.artist.as_str())
            };

            self.title.set_text(title);
            self.artist.set_text(artist);
            self.artist.set_visible(!artist.is_empty());
            self.previous.set_sensitive(player.can_previous);
            self.next.set_sensitive(player.can_next);

            self.play_icon.set_icon_name(Some(if player.playing() {
                "media-playback-pause-symbolic"
            } else {
                "media-playback-start-symbolic"
            }));
        }

        self.update_art(player.as_ref());
        self.player_box.set_visible(player.is_some());
        *self.shown.borrow_mut() = player.map(|p| p.bus);
        self.update_visibility();
    }

    /// Follow the art of the track that is shown. Art that is being read
    /// leaves the card as it is until it is known whether there is any, so
    /// that going from one track to the next does not make the card jump.
    fn update_art(self: &Rc<Self>, player: Option<&Player>) {
        let key = player
            .filter(|p| art::readable(&p.art_url))
            .map(|p| (p.art_url.clone(), p.title.clone(), p.artist.clone()));

        if *self.art_key.borrow() == key {
            return;
        }

        if let Some(cancel) = self.art_cancel.take() {
            cancel.cancel();
        }

        *self.art_key.borrow_mut() = key.clone();

        let Some(key) = key else {
            self.show_art(None);
            return;
        };

        let cancel = gio::Cancellable::new();
        *self.art_cancel.borrow_mut() = Some(cancel.clone());
        let weak = Rc::downgrade(self);

        glib::spawn_future_local(async move {
            let texture = art::load(key.0.clone(), cancel).await;
            let Some(media) = weak.upgrade() else { return };

            // Another track came up while this one's art was read.
            if media.art_key.borrow().as_ref() != Some(&key) {
                return;
            }

            media.art_cancel.take();
            media.show_art(texture.as_ref());
        });
    }

    /// Show a track's art next to its title, or the title alone in the
    /// middle of the card.
    fn show_art(&self, texture: Option<&gtk::gdk::Texture>) {
        let xalign = if texture.is_some() { 0.0 } else { 0.5 };
        self.art.set_paintable(texture);
        self.art_frame.set_visible(texture.is_some());
        self.title.set_xalign(xalign);
        self.artist.set_xalign(xalign);
    }

    /// Show the volume there is, or hide its row without an audio server.
    fn update_volume(&self) {
        let volume = self.audio.as_ref().and_then(|a| a.volume());
        let muted = self.audio.as_ref().is_some_and(|a| a.muted());
        self.volume_row.set_visible(volume.is_some());
        self.update_visibility();
        let Some(volume) = volume else { return };
        let icon = volume_icon(volume, muted);
        self.mute_icon.set_icon_name(Some(icon));
        self.value.set_text(&format!("{volume}%"));

        if muted {
            self.slider.add_css_class("muted");
        } else {
            self.slider.remove_css_class("muted");
        }

        if !self.held() {
            self.following.set(true);
            self.slider.set_value(volume as f64);
            self.following.set(false);
        }
    }

    /// The card shows only while there is something in it.
    fn update_visibility(&self) {
        // `get_visible`, the part's own flag: `is_visible` is also false
        // while the card around it is hidden, and would keep it hidden.
        let filled = self.player_box.get_visible() || self.volume_row.get_visible();

        self.root.set_visible(filled);
    }

    /// Whether the user moved the slider a moment ago.
    fn held(&self) -> bool {
        self.touched
            .get()
            .is_some_and(|t| t.elapsed() < SLIDER_HOLD)
    }

    /// The slider is at `percent` now. When that was the user's doing, set
    /// the volume to it.
    fn slider_moved(self: &Rc<Self>, percent: u32) {
        let Some(audio) = &self.audio else { return };

        if self.following.get() {
            return;
        }

        self.touched.set(Some(Instant::now()));

        if audio.volume() != Some(percent) {
            audio.set_volume(percent);
        }

        // Reports that came in while the slider was held were not followed;
        // look again once it is let go, in case one of them still holds.
        if self.resync.replace(true) {
            return;
        }

        let weak = Rc::downgrade(self);

        glib::timeout_add_local(SLIDER_HOLD, move || {
            let Some(media) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };

            if media.held() {
                return glib::ControlFlow::Continue;
            }

            media.resync.set(false);
            media.update_volume();
            glib::ControlFlow::Break
        });
    }
}
