//! Index of installed applications (.desktop files) and the pinned list.

use gtk::glib;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Instant, SystemTime};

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
    /// The command that starts it, ready to run.
    pub exec: String,
    pub wm_class: String,
    pub actions: Vec<DesktopAction>,
    /// What kind of program it is ("Web Browser"); may be empty.
    pub generic_name: String,
    /// What it is for, in a sentence; may be empty.
    pub comment: String,
    /// More words it is found by.
    pub keywords: Vec<String>,
    /// File name of the program it starts.
    pub program: String,
    /// Whether application menus show it. The others are still known, so
    /// that their windows get a name and an icon.
    pub listed: bool,
}

/// What reading a .desktop file depends on besides the file itself.
struct Context {
    /// Command that programs for a terminal are run with; may be empty.
    terminal: String,
    /// The names this desktop goes by (`$XDG_CURRENT_DESKTOP`).
    desktops: Vec<String>,
}

impl Context {
    fn new(terminal: &str) -> Context {
        let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();

        Context {
            terminal: terminal.trim().to_string(),
            desktops: desktops
                .split(':')
                .filter(|d| !d.is_empty())
                .map(String::from)
                .collect(),
        }
    }

    /// The command to run for an `Exec` line.
    fn command(&self, exec: &str, in_terminal: bool) -> String {
        let exec = strip_field_codes(exec);

        if in_terminal && !exec.is_empty() && !self.terminal.is_empty() {
            format!("{} {exec}", self.terminal)
        } else {
            exec
        }
    }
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

/// The main group of a .desktop file.
const GROUP: &str = "Desktop Entry";

/// Whether `program` can be run: an executable file, looked for in `$PATH`
/// unless it is given with its directory.
fn is_runnable(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;

    let executable = |path: &Path| {
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };

    if program.contains('/') {
        return executable(Path::new(program));
    }

    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| executable(&dir.join(program))))
}

/// Whether application menus are to show an entry, going by the keys of the
/// Desktop Entry spec that hide one.
fn is_listed(kf: &glib::KeyFile, desktops: &[String]) -> bool {
    let flag = |key: &str| kf.boolean(GROUP, key).unwrap_or(false);

    if flag("NoDisplay") || flag("Hidden") {
        return false;
    }

    // Whether the list in `key` names this desktop; `None` without the key.
    let names_us = |key: &str| {
        let list = kf.string_list(GROUP, key).ok()?;

        Some(
            list.iter()
                .any(|d| desktops.iter().any(|own| own == d.as_str())),
        )
    };

    if names_us("OnlyShowIn") == Some(false) || names_us("NotShowIn") == Some(true) {
        return false;
    }

    // An entry can name a program that tells whether it is installed at all.
    match kf.string(GROUP, "TryExec") {
        Ok(program) if !program.is_empty() => is_runnable(&program),
        _ => true,
    }
}

/// Read one .desktop file; `None` unless it describes an application.
fn parse_desktop_file(path: &Path, id: &str, context: &Context) -> Option<App> {
    let kf = glib::KeyFile::new();
    kf.load_from_file(path, glib::KeyFileFlags::NONE).ok()?;

    if kf.string(GROUP, "Type").ok()?.as_str() != "Application" {
        return None;
    }

    let in_terminal = kf.boolean(GROUP, "Terminal").unwrap_or(false);
    let raw_exec = kf.string(GROUP, "Exec").unwrap_or_default();
    let exec = context.command(&raw_exec, in_terminal);

    // Optional text in the user's language.
    let text = |key: &str| {
        kf.locale_string(GROUP, key, None)
            .map(|s| s.to_string())
            .unwrap_or_default()
    };

    let program = strip_field_codes(&raw_exec)
        .split_whitespace()
        .next()
        .and_then(|first| first.rsplit('/').next())
        .unwrap_or_default()
        .to_string();

    let keywords = kf
        .locale_string_list(GROUP, "Keywords", None)
        .map(|list| list.iter().map(|k| k.as_str().to_string()).collect())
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
                    exec: context.command(&exec, in_terminal),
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
        wm_class: kf
            .string(GROUP, "StartupWMClass")
            .map(|s| s.to_string())
            .unwrap_or_default(),
        actions,
        generic_name: text("GenericName"),
        comment: text("Comment"),
        keywords,
        program,
        listed: !exec.is_empty() && is_listed(&kf, &context.desktops),
        exec,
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
fn scan_dir(
    dir: &Path,
    prefix: &str,
    out: &mut HashMap<String, Rc<App>>,
    depth: u32,
    context: &Context,
) {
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
                scan_dir(&path, &format!("{prefix}{name}-"), out, depth + 1, context);
            }
        } else if let Some(stem) = name.strip_suffix(".desktop") {
            let id = format!("{prefix}{stem}");

            // Earlier directories take precedence, as the spec says.
            if let std::collections::hash_map::Entry::Vacant(slot) = out.entry(id) {
                if let Some(app) = parse_desktop_file(&path, slot.key(), context) {
                    slot.insert(Rc::new(app));
                }
            }
        }
    }
}

struct Index {
    apps: HashMap<String, Rc<App>>,
    scanned: Instant,
    /// What the directories looked like when they were read.
    stamp: Stamp,
    /// app_id -> desktop id, including negative results.
    resolved: HashMap<String, Option<String>>,
}

/// Where each of the application directories really is, and when it last
/// changed.
type Stamp = Vec<(PathBuf, Option<SystemTime>)>;

/// What the application directories look like now. It differs from an
/// earlier one when applications were installed or removed: the files of a
/// directory changed, or (Nix profiles) a link now leads to another one.
/// Sub directories are not looked into.
fn stamp(dirs: &[PathBuf]) -> Stamp {
    dirs.iter()
        .map(|dir| {
            let real = dir.canonicalize().unwrap_or_else(|_| dir.clone());
            let changed = real.metadata().and_then(|m| m.modified()).ok();
            (real, changed)
        })
        .collect()
}

fn build_index(context: &Context) -> Index {
    let mut apps = HashMap::new();
    let dirs = application_dirs();
    let stamp = stamp(&dirs);

    for dir in &dirs {
        scan_dir(dir, "", &mut apps, 0, context);
    }

    Index {
        apps,
        scanned: Instant::now(),
        stamp,
        resolved: HashMap::new(),
    }
}

pub struct Apps {
    context: Context,
    index: RefCell<Index>,
    pinned: RefCell<Vec<String>>,
    pub pinned_changed: crate::util::Signal,
}

fn pinned_path() -> PathBuf {
    glue_common::config::state_dir().join("pinned")
}

impl Apps {
    /// `terminal` is the command that programs for a terminal are run with.
    pub fn new(default_pinned: &[String], terminal: &str) -> Rc<Apps> {
        let pinned = match std::fs::read_to_string(pinned_path()) {
            Ok(text) => text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect(),
            Err(_) => default_pinned.to_vec(),
        };

        let context = Context::new(terminal);

        Rc::new(Apps {
            index: RefCell::new(build_index(&context)),
            context,
            pinned: RefCell::new(pinned),
            pinned_changed: Default::default(),
        })
    }

    pub fn by_id(&self, id: &str) -> Option<Rc<App>> {
        self.index.borrow().apps.get(id).cloned()
    }

    /// Read the applications again if some were installed or removed.
    pub fn refresh(&self) {
        let now = stamp(&application_dirs());
        let mut index = self.index.borrow_mut();

        if index.stamp != now {
            *index = build_index(&self.context);
        }
    }

    /// The applications that application menus show, in no particular order.
    pub fn listed(&self) -> Vec<Rc<App>> {
        let index = self.index.borrow();
        index.apps.values().filter(|a| a.listed).cloned().collect()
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
            *index = build_index(&self.context);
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

/// Show an icon, given by name or as an absolute path, in `image`.
pub fn set_icon(image: &gtk::Image, icon: &str) {
    if icon.starts_with('/') {
        image.set_from_file(Some(icon));
    } else if icon.is_empty() {
        image.set_icon_name(Some("application-x-executable"));
    } else {
        image.set_icon_name(Some(icon));
    }
}

/// An image widget for an icon name or an absolute icon path.
pub fn icon_image(icon: &str, size: i32) -> gtk::Image {
    let image = gtk::Image::new();
    set_icon(&image, icon);
    image.set_pixel_size(size);
    image
}

#[cfg(test)]
mod tests {
    #[test]
    fn terminal_programs() {
        let context = super::Context {
            terminal: "alacritty -e".into(),
            desktops: Vec::new(),
        };

        assert_eq!(context.command("htop %U", true), "alacritty -e htop");
        assert_eq!(context.command("htop %U", false), "htop");
        assert_eq!(context.command("", true), "");
    }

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
