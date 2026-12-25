//! The desktop behind all windows: one background layer surface per monitor
//! showing the wallpaper of the monitor's workspace, or a plain color. An
//! image dropped on it, or chosen with the button in its corner, becomes
//! the wallpaper: written to config.toml, which gluewm is told to reload.
//!
//! The surface belongs to the panel on purpose: a click on the empty
//! desktop is then a click outside an open panel menu, which closes it.

use crate::ui;
use crate::util::Signal;
use crate::wmclient::{connector_of, output_of, WmClient};
use glue_common::config::{Desktop, WallpaperMode};
use glue_common::config_edit;
use glue_common::wallpaper::{self, Source};
use gtk::prelude::*;
use gtk::{gdk, gdk_pixbuf, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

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

/// Decode the wallpaper a name of the `[desktop]` section stands for; `None`
/// for the plain color, and when the image cannot be loaded.
fn load_texture(file: &str) -> Option<gdk::Texture> {
    let loaded = match wallpaper::source(file) {
        Source::None => return None,
        Source::Builtin => {
            gdk::Texture::from_bytes(&gtk::glib::Bytes::from_static(wallpaper::BUILTIN))
        }
        Source::File(path) => gdk::Texture::from_filename(&path),
    };

    match loaded {
        Ok(texture) => Some(texture),
        Err(e) => {
            log::error!("cannot load wallpaper {file:?}: {e}");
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

    /// Whether a workspace has a wallpaper (or the plain color) of its own
    /// instead of the global one.
    fn has_own(&self, workspace: u32) -> bool {
        self.look.borrow().overrides.contains_key(&workspace)
    }
}

/// Whether a file is an image the wallpaper can be loaded from. Only its
/// first bytes are read, not the whole picture.
fn is_image(path: &Path) -> bool {
    let known = gdk_pixbuf::Pixbuf::file_info(path).is_some();

    if !known {
        log::warn!("{} is not an image, not used as wallpaper", path.display());
    }

    known
}

/// How often the pointer is looked at while a menu waits for the left
/// button to be let go (`once_released`).
const RELEASE_POLL: Duration = Duration::from_millis(15);

/// How long a menu waits for the left button while the pointer is on none
/// of the panel's surfaces, where nothing tells whether it is held: long
/// enough for the second click of a double click to end.
const RELEASE_UNSEEN: Duration = Duration::from_millis(200);

/// How long a menu waits at most for a button that is reported as held. The
/// release of a press on a window that closed under it may never be told.
const RELEASE_LIMIT: Duration = Duration::from_millis(1000);

/// Whether the left pointer button is held, as far as the panel's surfaces
/// know: `None` while the pointer is on none of them.
fn left_held() -> Option<bool> {
    let pointer = gdk::Display::default()?.default_seat()?.pointer()?;

    gtk::Window::list_toplevels().iter().find_map(|window| {
        let surface = window.native()?.surface()?;
        let (.., held) = surface.device_position(&pointer)?;
        Some(held.contains(gdk::ModifierType::BUTTON1_MASK))
    })
}

/// Run `f` once the left pointer button is up, for a menu that follows a
/// click somewhere else: one that opens while the button is still down
/// takes the pointer mid-press, and the compositor closes it again when the
/// button is let go.
fn once_released(f: impl FnOnce() + 'static) {
    if left_held() == Some(false) {
        f();
        return;
    }

    let mut f = Some(f);
    let mut waited = Duration::ZERO;

    glib::timeout_add_local(RELEASE_POLL, move || {
        waited += RELEASE_POLL;

        let wait = match left_held() {
            Some(false) => false,
            Some(true) => waited < RELEASE_LIMIT,
            None => waited < RELEASE_UNSEEN,
        };

        if wait {
            return glib::ControlFlow::Continue;
        }

        if let Some(f) = f.take() {
            f();
        }

        glib::ControlFlow::Break
    });
}

/// The button in the desktop's top right corner that chooses a wallpaper:
/// faint until the pointer is on it (see the stylesheet).
fn pick_button() -> gtk::Button {
    let button = gtk::Button::from_icon_name(ui::pick_icon(&[
        "preferences-desktop-wallpaper-symbolic",
        "image-x-generic-symbolic",
        "insert-image-symbolic",
    ]));

    button.add_css_class("desktop-pick");
    button.set_tooltip_text(Some("Choose a wallpaper"));
    button.set_halign(gtk::Align::End);
    button.set_valign(gtk::Align::Start);
    button.set_focusable(false);
    button
}

/// The desktop surface of one monitor.
pub struct DesktopView {
    pub window: gtk::ApplicationWindow,
    picture: gtk::Picture,
    /// Holds the picture and the button over it; the menu that asks where
    /// a new wallpaper goes hangs on it.
    overlay: gtk::Overlay,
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

        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&picture));
        let pick = pick_button();
        overlay.add_overlay(&pick);
        window.set_child(Some(&overlay));

        let view = Rc::new(DesktopView {
            window,
            picture,
            overlay,
            output: connector_of(monitor),
            backdrop: backdrop.clone(),
            wm: wm.clone(),
        });

        for signal in [&wm.changed, &backdrop.changed] {
            signal.connect_weak(&view, |view| view.update());
        }

        let weak = Rc::downgrade(&view);

        pick.connect_clicked(move |button| {
            if let Some(view) = weak.upgrade() {
                view.pick(button);
            }
        });

        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        let weak = Rc::downgrade(&view);

        drop.connect_drop(move |_, value, x, y| {
            let path = value
                .get::<gdk::FileList>()
                .ok()
                .and_then(|list| list.files().into_iter().find_map(|file| file.path()));

            let Some(path) = path.filter(|path| is_image(path)) else {
                return false;
            };

            let weak = weak.clone();

            // Once the drop is over: a menu opened from inside of it would
            // come up while the drag still holds the pointer.
            glib::idle_add_local_once(move || {
                if let Some(view) = weak.upgrade() {
                    view.ask(path, gdk::Rectangle::new(x as i32, y as i32, 1, 1));
                }
            });

            true
        });

        view.overlay.add_controller(drop);
        view.update();
        view.window.present();
        view
    }

    /// Where the corner button is on the desktop, for a menu that comes up
    /// at it.
    fn place_of(&self, button: &gtk::Button) -> gdk::Rectangle {
        match button.compute_bounds(&self.overlay) {
            Some(b) => gdk::Rectangle::new(
                b.x() as i32,
                b.y() as i32,
                b.width() as i32,
                b.height() as i32,
            ),
            None => gdk::Rectangle::new(0, 0, 1, 1),
        }
    }

    /// A click on the corner button: straight to choosing a file, unless
    /// the workspace this monitor is on has a wallpaper of its own. A menu
    /// then offers to go back to the global one as well.
    fn pick(self: &Rc<Self>, button: &gtk::Button) {
        let own = self
            .workspace()
            .filter(|workspace| self.backdrop.has_own(*workspace));

        let Some(workspace) = own else {
            self.choose_file(button);
            return;
        };

        let number = workspace + 1;
        let menu = ui::Menu::new(&self.overlay);
        menu.popover.set_position(gtk::PositionType::Bottom);
        menu.popover.set_pointing_to(Some(&self.place_of(button)));
        menu.header(&format!("Wallpaper of workspace {number}"));
        let (weak, from) = (Rc::downgrade(self), button.downgrade());

        menu.item("Choose a wallpaper…", None, move || {
            if let (Some(view), Some(button)) = (weak.upgrade(), from.upgrade()) {
                view.choose_file(&button);
            }
        });

        let weak = Rc::downgrade(self);

        menu.item("Use the global wallpaper", None, move || {
            if let Some(view) = weak.upgrade() {
                view.clear_wallpaper(number);
            }
        });

        menu.popup();
    }

    /// Have an image file chosen, then ask where it goes (`ask`).
    fn choose_file(self: &Rc<Self>, button: &gtk::Button) {
        let images = gtk::FileFilter::new();
        images.set_name(Some("Images"));
        images.add_pixbuf_formats();
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&images);
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Choose a wallpaper");
        dialog.set_filters(Some(&filters));
        let (weak, button) = (Rc::downgrade(self), button.downgrade());

        // No parent window: the desktop is a layer surface, which a dialog
        // cannot be made a child of.
        dialog.open(gtk::Window::NONE, gio::Cancellable::NONE, move |chosen| {
            // An error is the dialog being closed without a choice.
            let Some(path) = chosen.ok().and_then(|file| file.path()) else {
                return;
            };

            // A double click on the file chooses it with the second press,
            // so the button may still be down here.
            once_released(move || {
                let (Some(view), Some(button)) = (weak.upgrade(), button.upgrade()) else {
                    return;
                };

                if !is_image(&path) {
                    return;
                }

                // The menu comes up at the button the choice started from.
                view.ask(path, view.place_of(&button));
            });
        });
    }

    /// Ask with a menu at `at` whether the image becomes the wallpaper of
    /// all workspaces or only of the one this monitor is on, and make it so.
    fn ask(self: &Rc<Self>, path: PathBuf, at: gdk::Rectangle) {
        let Some(name) = wallpaper::name_of(&path) else {
            log::warn!("{} cannot be written as a wallpaper name", path.display());
            return;
        };

        let menu = ui::Menu::new(&self.overlay);
        menu.popover.set_position(gtk::PositionType::Bottom);
        menu.popover.set_pointing_to(Some(&at));
        menu.header("Use as wallpaper");
        let (weak, file) = (Rc::downgrade(self), name.clone());

        menu.item("On all workspaces", None, move || {
            if let Some(view) = weak.upgrade() {
                view.set_wallpaper("wallpaper", &file);
            }
        });

        // Not known while gluewm is away; all workspaces it is, then.
        if let Some(workspace) = self.workspace() {
            let number = workspace + 1;
            let weak = Rc::downgrade(self);

            menu.item(&format!("On workspace {number} only"), None, move || {
                if let Some(view) = weak.upgrade() {
                    view.set_wallpaper(&format!("wallpaper_{number}"), &name);
                }
            });
        }

        menu.popup();
    }

    /// Write a wallpaper name to a key of `[desktop]` and have the session
    /// read the configuration again, which is what brings the new wallpaper
    /// to the desktops of all monitors (main.rs `config_reloader`).
    fn set_wallpaper(&self, key: &str, name: &str) {
        match config_edit::set_text("desktop", key, name) {
            Ok(()) => self.wm.action("reload", None),
            Err(e) => log::error!("cannot set the wallpaper: {e}"),
        }
    }

    /// Take the wallpaper of a single workspace (counted from one, as in
    /// the config) out of `[desktop]`, which leaves it with the global one.
    fn clear_wallpaper(&self, number: u32) {
        match config_edit::remove("desktop", &format!("wallpaper_{number}")) {
            Ok(()) => self.wm.action("reload", None),
            Err(e) => log::error!("cannot remove the wallpaper of workspace {number}: {e}"),
        }
    }

    /// The workspace (zero-based) the monitor is on, when gluewm told.
    fn workspace(&self) -> Option<u32> {
        output_of(&self.wm.state(), &self.output).map(|o| o.workspace)
    }

    /// Show the wallpaper of the workspace the monitor is on.
    fn update(&self) {
        let workspace = self.workspace();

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
