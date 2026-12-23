//! Index of installed applications (.desktop files) and the pinned list.

use gtk::glib;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct DesktopAction {
    pub name: String,
    pub exec: String,
}

#[derive(Debug, Clone)]
pub struct App {
    /// Desktop file id without the ".desktop" suffix.
    pub id: String,
    pub name: String,
    pub icon: String,
    pub exec: String,
    pub wm_class: String,
    pub actions: Vec<DesktopAction>,
}

impl App {
    pub fn launch(&self) {
        if !self.exec.is_empty() {
            glue_common::process::spawn_shell(&self.exec);
        }
    }
}

/// Remove the %f, %U, ... placeholders of the Desktop Entry spec.
fn strip_field_codes(exec: &str) -> String {
    let mut out = String::with_capacity(exec.len());
    let mut chars = exec.chars();

    while let Some(c) = chars.next() {
        if c == '%' {
            if let Some('%') = chars.next() {
                out.push('%');
            }
        } else {
            out.push(c);
        }
    }

    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Read one .desktop file; `None` unless it describes an application.
fn parse_desktop_file(path: &Path, id: &str) -> Option<App> {
    const GROUP: &str = "Desktop Entry";
    let kf = glib::KeyFile::new();
    kf.load_from_file(path, glib::KeyFileFlags::NONE).ok()?;

    if kf.string(GROUP, "Type").ok()?.as_str() != "Application" {
        return None;
    }

    let exec = kf
        .string(GROUP, "Exec")
        .map(|s| strip_field_codes(&s))
        .unwrap_or_default();

    let mut actions = Vec::new();

    if let Ok(list) = kf.string_list(GROUP, "Actions") {
        for action in list.iter() {
            let group = format!("Desktop Action {}", action.as_str());
            let name = kf.locale_string(&group, "Name", None);
            let exec = kf.string(&group, "Exec");

            if let (Ok(name), Ok(exec)) = (name, exec) {
                actions.push(DesktopAction {
                    name: name.to_string(),
                    exec: strip_field_codes(&exec),
                });
            }
        }
    }

    Some(App {
        id: id.to_string(),
        name: kf
            .locale_string(GROUP, "Name", None)
            .map(|s| s.to_string())
            .unwrap_or_else(|_| id.to_string()),
        icon: kf
            .string(GROUP, "Icon")
            .map(|s| s.to_string())
            .unwrap_or_default(),
        exec,
        wm_class: kf
            .string(GROUP, "StartupWMClass")
            .map(|s| s.to_string())
            .unwrap_or_default(),
        actions,
    })
}

/// The directories that hold .desktop files, most important first.
fn application_dirs() -> Vec<PathBuf> {
    let data_home = glue_common::config::xdg_dir("XDG_DATA_HOME", ".local/share");

    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());

    let mut dirs = vec![data_home.join("applications")];

    dirs.extend(
        data_dirs
            .split(':')
            .filter(|d| !d.is_empty())
            .map(|d| Path::new(d).join("applications")),
    );

    dirs
}

/// Add the applications found in `dir` and its sub directories to `out`.
fn scan_dir(dir: &Path, prefix: &str, out: &mut HashMap<String, Rc<App>>, depth: u32) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();

        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };

        if path.is_dir() {
            // Sub directories become part of the id: kde/foo.desktop -> kde-foo.
            if depth < 3 {
                scan_dir(&path, &format!("{prefix}{name}-"), out, depth + 1);
            }
        } else if let Some(stem) = name.strip_suffix(".desktop") {
            let id = format!("{prefix}{stem}");

            // Earlier directories take precedence, as the spec says.
            if let std::collections::hash_map::Entry::Vacant(slot) = out.entry(id) {
                if let Some(app) = parse_desktop_file(&path, slot.key()) {
                    slot.insert(Rc::new(app));
                }
            }
        }
    }
}

struct Index {
    apps: HashMap<String, Rc<App>>,
    scanned: Instant,
    /// app_id -> desktop id, including negative results.
    resolved: HashMap<String, Option<String>>,
}

fn build_index() -> Index {
    let mut apps = HashMap::new();

    for dir in application_dirs() {
        scan_dir(&dir, "", &mut apps, 0);
    }

    Index {
        apps,
        scanned: Instant::now(),
        resolved: HashMap::new(),
    }
}

pub struct Apps {
    index: RefCell<Index>,
    pinned: RefCell<Vec<String>>,
    pub pinned_changed: crate::util::Signal,
}

fn pinned_path() -> PathBuf {
    glue_common::config::state_dir().join("pinned")
}

impl Apps {
    pub fn new(default_pinned: &[String]) -> Rc<Apps> {
        let pinned = match std::fs::read_to_string(pinned_path()) {
            Ok(text) => text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect(),
            Err(_) => default_pinned.to_vec(),
        };

        Rc::new(Apps {
            index: RefCell::new(build_index()),
            pinned: RefCell::new(pinned),
            pinned_changed: Default::default(),
        })
    }

    pub fn by_id(&self, id: &str) -> Option<Rc<App>> {
        self.index.borrow().apps.get(id).cloned()
    }

    /// The desktop id matching a Wayland app id: exactly, then ignoring
    /// case, by `StartupWMClass`, and by the last part of a reverse-DNS name.
    fn resolve_in(index: &Index, app_id: &str) -> Option<String> {
        if index.apps.contains_key(app_id) {
            return Some(app_id.to_string());
        }

        let lower = app_id.to_lowercase();
        let short = |id: &str| id.rsplit('.').next().unwrap_or(id).to_lowercase();

        index
            .apps
            .values()
            .find(|a| a.id.to_lowercase() == lower)
            .or_else(|| {
                index
                    .apps
                    .values()
                    .find(|a| !a.wm_class.is_empty() && a.wm_class.to_lowercase() == lower)
            })
            .or_else(|| index.apps.values().find(|a| short(&a.id) == lower))
            .or_else(|| {
                index
                    .apps
                    .values()
                    .find(|a| a.id.to_lowercase() == short(app_id))
            })
            .map(|a| a.id.clone())
    }

    /// Find the application a window belongs to, by its Wayland app id.
    pub fn for_window(&self, app_id: &str) -> Option<Rc<App>> {
        if app_id.is_empty() {
            return None;
        }

        let mut index = self.index.borrow_mut();

        if let Some(found) = index.resolved.get(app_id) {
            if found.is_some() || index.scanned.elapsed().as_secs() < 20 {
                return found.as_ref().and_then(|id| index.apps.get(id).cloned());
            }
        }

        let mut found = Self::resolve_in(&index, app_id);

        if found.is_none() && index.scanned.elapsed().as_secs() >= 20 {
            // Maybe it was installed after the panel started.
            *index = build_index();
            found = Self::resolve_in(&index, app_id);
        }

        index.resolved.insert(app_id.to_string(), found.clone());
        found.and_then(|id| index.apps.get(&id).cloned())
    }

    pub fn pinned(&self) -> Vec<String> {
        self.pinned.borrow().clone()
    }

    pub fn is_pinned(&self, id: &str) -> bool {
        self.pinned.borrow().iter().any(|p| p == id)
    }

    pub fn set_pinned(&self, id: &str, pinned: bool) {
        {
            let mut list = self.pinned.borrow_mut();
            let present = list.iter().any(|p| p == id);

            if pinned && !present {
                list.push(id.to_string());
            } else if !pinned && present {
                list.retain(|p| p != id);
            } else {
                return;
            }

            save_pinned(&list);
        }

        self.pinned_changed.emit();
    }

    /// Move a pinned app to the place `to` has in the list right now.
    pub fn move_pinned(&self, id: &str, to: usize) {
        {
            let mut list = self.pinned.borrow_mut();

            let Some(from) = list.iter().position(|p| p == id) else {
                return;
            };

            if from == to || to >= list.len() {
                return;
            }

            let entry = list.remove(from);
            list.insert(to, entry);
            save_pinned(&list);
        }

        self.pinned_changed.emit();
    }
}

/// Write the pinned list to the state directory.
fn save_pinned(list: &[String]) {
    let path = pinned_path();

    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }

    let mut text = list.join("\n");
    text.push('\n');

    if let Err(e) = std::fs::write(&path, text) {
        log::warn!("cannot save pinned apps to {}: {e}", path.display());
    }
}

/// An image widget for an icon name or an absolute icon path.
pub fn icon_image(icon: &str, size: i32) -> gtk::Image {
    let image = if icon.starts_with('/') {
        gtk::Image::from_file(icon)
    } else if icon.is_empty() {
        gtk::Image::from_icon_name("application-x-executable")
    } else {
        gtk::Image::from_icon_name(icon)
    };

    image.set_pixel_size(size);
    image
}

#[cfg(test)]
mod tests {
    #[test]
    fn field_codes() {
        assert_eq!(
            super::strip_field_codes("firefox --name x %U"),
            "firefox --name x"
        );

        assert_eq!(
            super::strip_field_codes("sh -c 'echo 100%%' %f"),
            "sh -c 'echo 100%'"
        );
    }
}
