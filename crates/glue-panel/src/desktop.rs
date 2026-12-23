//! The desktop behind all windows: one background layer surface per monitor
//! showing the wallpaper of the monitor's workspace, or a plain color.
//!
//! The surface belongs to the panel on purpose: a click on the empty
//! desktop is then a click outside an open panel menu, which closes it.

use crate::ui;
use crate::util::Signal;
use crate::wmclient::{connector_of, output_of, WmClient};
use glue_common::config::{Desktop, WallpaperMode};
use gtk::gdk;
use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::rc::Rc;

/// The decoded `[desktop]` settings.
struct Look {
    mode: WallpaperMode,
    /// Wallpaper of every workspace without one of its own.
    global: Option<gdk::Texture>,
    /// Wallpapers of single workspaces (zero-based); `None` is the plain color.
    overrides: BTreeMap<u32, Option<gdk::Texture>>,
}

/// What the desktop surfaces of all monitors show. Unlike the rest of the
/// panel's configuration it can be replaced while running, see [`reload`].
///
/// [`reload`]: Backdrop::reload
pub struct Backdrop {
    look: RefCell<Look>,
    /// Holds the desktop color; reloaded in place.
    css: gtk::CssProvider,
    pub changed: Signal,
}

/// The wallpaper shipped with glue, compiled in so that it needs no data
/// directory and is there however the panel was installed.
static BUILTIN_WALLPAPER: &[u8] = include_bytes!("../../../img/wallpaper.jpg");

/// Name that selects [`BUILTIN_WALLPAPER`] in place of a file.
const BUILTIN_NAME: &str = "default";

/// Decode the built-in wallpaper.
fn builtin_texture() -> Option<gdk::Texture> {
    let bytes = gtk::glib::Bytes::from_static(BUILTIN_WALLPAPER);

    match gdk::Texture::from_bytes(&bytes) {
        Ok(texture) => Some(texture),
        Err(e) => {
            log::error!("cannot load the built-in wallpaper: {e}");
            None
        }
    }
}

/// Decode an image file, or the built-in wallpaper for `default`. `~/` is
/// the home directory.
fn load_texture(file: &str) -> Option<gdk::Texture> {
    if file.is_empty() {
        return None;
    }

    if file == BUILTIN_NAME {
        return builtin_texture();
    }

    let path = match file.strip_prefix("~/") {
        Some(rest) => glue_common::config::home_dir().join(rest),
        None => PathBuf::from(file),
    };

    match gdk::Texture::from_filename(&path) {
        Ok(texture) => Some(texture),
        Err(e) => {
            log::error!("cannot load wallpaper {}: {e}", path.display());
            None
        }
    }
}

/// Load all configured wallpapers, each file once.
fn load_look(cfg: &Desktop) -> Look {
    let mut cache: HashMap<String, Option<gdk::Texture>> = HashMap::new();

    let mut load = |file: &str| {
        cache
            .entry(file.to_string())
            .or_insert_with(|| load_texture(file))
            .clone()
    };

    let global = load(&cfg.wallpaper);

    let overrides = cfg
        .workspace_wallpapers
        .iter()
        .map(|(workspace, file)| {
            // A file that cannot be loaded leaves the workspace with the
            // global wallpaper; only an empty name asks for the plain color.
            let texture = if file.is_empty() {
                None
            } else {
                load(file).or_else(|| global.clone())
            };

            (*workspace, texture)
        })
        .collect();

    Look {
        mode: cfg.wallpaper_mode,
        global,
        overrides,
    }
}

fn color_css(cfg: &Desktop) -> String {
    format!(
        "window.glue-desktop {{ background-color: {}; }}",
        cfg.color.css()
    )
}

impl Backdrop {
    pub fn new(display: &gdk::Display, cfg: &Desktop) -> Rc<Backdrop> {
        let css = gtk::CssProvider::new();
        css.load_from_string(&color_css(cfg));

        gtk::style_context_add_provider_for_display(
            display,
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );

        Rc::new(Backdrop {
            look: RefCell::new(load_look(cfg)),
            css,
            changed: Signal::default(),
        })
    }

    /// Switch to new `[desktop]` settings.
    pub fn reload(&self, cfg: &Desktop) {
        self.css.load_from_string(&color_css(cfg));
        *self.look.borrow_mut() = load_look(cfg);
        self.changed.emit();
    }

    /// Wallpaper of a workspace, or the global one while it is not known.
    fn texture(&self, workspace: Option<u32>) -> Option<gdk::Texture> {
        let look = self.look.borrow();

        match workspace.and_then(|w| look.overrides.get(&w)) {
            Some(texture) => texture.clone(),
            None => look.global.clone(),
        }
    }
}

/// The desktop surface of one monitor.
pub struct DesktopView {
    pub window: gtk::ApplicationWindow,
    picture: gtk::Picture,
    /// Connector name of the monitor.
    output: Option<String>,
    backdrop: Rc<Backdrop>,
    wm: Rc<WmClient>,
}

impl DesktopView {
    pub fn new(
        app: &gtk::Application,
        backdrop: &Rc<Backdrop>,
        wm: &Rc<WmClient>,
        monitor: &gdk::Monitor,
    ) -> Rc<DesktopView> {
        let window = gtk::ApplicationWindow::new(app);
        ui::init_layer(&window, "glue-desktop", Layer::Background, Some(monitor));

        for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            window.set_anchor(edge, true);
        }

        // Cover the whole monitor, also behind the panel.
        window.set_exclusive_zone(-1);

        window.set_keyboard_mode(KeyboardMode::None);
        let picture = gtk::Picture::new();

        // The monitor decides the size, not the image.
        picture.set_can_shrink(true);

        window.set_child(Some(&picture));

        let view = Rc::new(DesktopView {
            window,
            picture,
            output: connector_of(monitor),
            backdrop: backdrop.clone(),
            wm: wm.clone(),
        });

        for signal in [&wm.changed, &backdrop.changed] {
            signal.connect_weak(&view, |view| view.update());
        }

        view.update();
        view.window.present();
        view
    }

    /// Show the wallpaper of the workspace the monitor is on.
    fn update(&self) {
        let workspace = output_of(&self.wm.state(), &self.output).map(|o| o.workspace);

        self.picture
            .set_content_fit(match self.backdrop.look.borrow().mode {
                WallpaperMode::Fill => gtk::ContentFit::Cover,
                WallpaperMode::Fit => gtk::ContentFit::Contain,
                WallpaperMode::Stretch => gtk::ContentFit::Fill,
            });

        // Setting the texture already shown is a no-op in GTK.
        self.picture
            .set_paintable(self.backdrop.texture(workspace).as_ref());
    }
}
