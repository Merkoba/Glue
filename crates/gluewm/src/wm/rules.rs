//! Window rules: what rules.toml asks of new windows, changing the rules
//! over IPC, and the floating geometry remembered for the applications
//! whose rule asks for that (kept in the state directory).

use super::{Id, Mode, Output, Window, Wm};
use glue_common::rules::{Rule, RuleMode, RuleSet};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Position and size of a floating window: x, y, width, height. The position
/// counts from the top left corner of what the window may fill on its output.
type Geometry = (i32, i32, i32, i32);

/// The floating geometry the last window of each application was closed
/// with, by app id. Only kept for applications with a rule that asks for it.
pub struct Geometries {
    by_app: BTreeMap<String, Geometry>,
}

fn geometries_path() -> PathBuf {
    glue_common::config::state_dir().join("window-geometry")
}

/// One line of the file: "<x> <y> <width> <height> <app id>". A line with
/// a size that no window can have is dropped: river takes a negative size
/// proposed to a window for a protocol error and disconnects us, each time
/// that application opens a window.
fn parse_geometry(line: &str) -> Option<(String, Geometry)> {
    let mut parts = line.splitn(5, ' ');
    let mut number = || parts.next()?.parse::<i32>().ok();
    let geometry = (number()?, number()?, number()?, number()?);

    if geometry.2 < 1 || geometry.3 < 1 {
        return None;
    }

    let app_id = parts.next().filter(|id| !id.is_empty())?;
    Some((app_id.to_string(), geometry))
}

impl Geometries {
    /// The geometries as they were saved; none when there is no file yet.
    pub fn load() -> Geometries {
        let text = std::fs::read_to_string(geometries_path()).unwrap_or_default();

        Geometries {
            by_app: text.lines().filter_map(parse_geometry).collect(),
        }
    }

    fn get(&self, app_id: &str) -> Option<Geometry> {
        self.by_app.get(app_id).copied()
    }

    /// Note the geometry a window of the application was closed with, and
    /// save that if it is news.
    fn set(&mut self, app_id: &str, geometry: Geometry) {
        if self.get(app_id) == Some(geometry) {
            return;
        }

        self.by_app.insert(app_id.to_string(), geometry);

        let lines: String = self
            .by_app
            .iter()
            .map(|(app_id, (x, y, w, h))| format!("{x} {y} {w} {h} {app_id}\n"))
            .collect();

        let path = geometries_path();

        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }

        if let Err(e) = std::fs::write(&path, lines) {
            log::warn!("cannot save window geometry to {}: {e}", path.display());
        }
    }
}

fn mode_of(mode: RuleMode) -> Mode {
    match mode {
        RuleMode::Floating => Mode::Floating,
        RuleMode::Maximized => Mode::Maximized,
        RuleMode::Snapped(zone) => Mode::Snapped(zone),
    }
}

impl Wm {
    /// Look up the rules for windows that are new, and open them the way
    /// the rules say. Runs in the manage sequence before the focus is
    /// settled, since a rule can take a new window out of sight.
    pub(super) fn apply_rules(&mut self) {
        for i in 0..self.windows.len() {
            let w = &self.windows[i];

            // Rules go by the app id, which a window only has once river
            // passed it on.
            if w.ruled.looked_up || w.app_id.is_empty() {
                continue;
            }

            let (id, placed) = (w.id, w.placed);
            let rule = self.rule_for(w);
            self.windows[i].ruled.looked_up = true;
            let Some(rule) = rule else { continue };
            self.note_rule(i, Some(&rule));

            // A window that is on screen already would jump.
            if !placed {
                self.open_by_rule(id, &rule);
            }
        }
    }

    /// What the rules ask of a window, if any is for it. Dialogs are left
    /// out: they share the app id of their main window and belong with it.
    fn rule_for(&self, w: &Window) -> Option<Rule> {
        if w.parent.is_some() {
            return None;
        }

        self.rules.matching(&w.app_id, &w.title)
    }

    /// Keep the parts of a rule that hold for as long as the window lives,
    /// not only while it opens.
    fn note_rule(&mut self, index: usize, rule: Option<&Rule>) {
        let ruled = &mut self.windows[index].ruled;
        ruled.titlebar = rule.and_then(|r| r.titlebar);
        ruled.mode = rule.is_some_and(|r| r.mode.is_some());
        ruled.remember_geometry = rule.is_some_and(|r| r.remember_geometry == Some(true));
    }

    /// The rules changed: windows that are open follow in what holds for as
    /// long as they live (see `note_rule`), and stay where they are.
    fn refresh_rules(&mut self) {
        for i in 0..self.windows.len() {
            if self.windows[i].ruled.looked_up {
                let rule = self.rule_for(&self.windows[i]);
                self.note_rule(i, rule.as_ref());
            }
        }
    }

    fn output_named(&self, name: &str) -> Option<&Output> {
        self.outputs.iter().find(|o| {
            self.wl_output_of(o)
                .and_then(|e| e.connector.as_deref())
                .is_some_and(|connector| connector == name)
        })
    }

    /// Set up a window that was not shown yet the way its rule says.
    fn open_by_rule(&mut self, id: Id, rule: &Rule) {
        let count = self.cfg.general.workspaces;

        let output = rule
            .output
            .as_deref()
            .and_then(|name| self.output_named(name))
            .map(|o| (o.id, o.workspace));

        let remembered = self
            .window(id)
            .filter(|_| rule.remember_geometry == Some(true))
            .and_then(|w| self.geometries.get(&w.app_id));

        let Some(w) = self.window_mut(id) else { return };

        // On another monitor the window opens on the workspace shown there.
        if let Some((out, shown)) = output {
            w.output = Some(out);
            w.workspace = shown;
        }

        if let Some(n) = rule.workspace {
            w.workspace = n.saturating_sub(1).min(count.saturating_sub(1));
        }

        // Whatever the client asked for itself gives way to the rule.
        if let Some(mode) = rule.mode {
            w.mode = mode_of(mode);
        }

        w.fullscreen = rule.fullscreen.unwrap_or(w.fullscreen);
        w.minimized = rule.minimized.unwrap_or(w.minimized);
        w.above = rule.above.unwrap_or(w.above);
        w.sticky = rule.sticky.unwrap_or(w.sticky);

        // A size and position of the rule itself come before remembered ones.
        w.ruled.size = rule.size.or(remembered.map(|(_, _, w, h)| (w, h)));
        w.ruled.position = rule.position.or(remembered.map(|(x, y, ..)| (x, y)));

        self.stack_dirty = true;

        // Every window is given the focus when it is created. One that the
        // rule took out of sight loses it in `manage`.
        if self.focus != Some(id) || !self.visible_id(id) {
            return;
        }

        if rule.focus == Some(false) {
            let previous = self
                .focus_history
                .iter()
                .copied()
                .find(|other| *other != id && self.visible_id(*other));

            if let Some(previous) = previous {
                self.focus_and_raise(previous);
            }
        } else {
            // Keyboard actions follow the window to the monitor it was sent to.
            self.active_output = self.window(id).and_then(|w| w.output);
        }
    }

    /// Remember the floating geometry of a window that is going away, if a
    /// rule asks for that, so that with several windows of an application
    /// the one closed last decides.
    pub(super) fn remember_geometry(&mut self, w: &Window) {
        let named = !w.app_id.is_empty() && !w.app_id.contains('\n');

        if !w.ruled.remember_geometry || !w.placed || !named {
            return;
        }

        let Some(out) = self.output_of(w) else { return };

        // The bar the window has when it floats, which a fullscreen one
        // does not show right now.
        let area = self.float_area(out, self.float_titlebar(w));
        let geometry = (w.float.x - area.x, w.float.y - area.y, w.float.w, w.float.h);
        self.geometries.set(&w.app_id, geometry);
    }

    /// Read rules.toml again.
    pub(super) fn reload_rules(&mut self) {
        let (rules, error) = RuleSet::load();

        if let Some(e) = &error {
            log::error!("rules: {e}");
        }

        self.rules = rules;
        self.rules_error = error;
        self.refresh_rules();
    }

    /// The rules, for IPC.
    pub fn ipc_rules(&self) -> Vec<Rule> {
        self.rules.rules().to_vec()
    }

    /// Put a rule in the place of the one for the same windows and save
    /// the rules (see `RuleSet::set`), as asked over IPC.
    pub fn set_rule(&mut self, rule: Rule) -> Result<(), String> {
        // Start from the file as it is now: it may have been edited by hand
        // since it was read.
        self.reload_rules();
        self.dirty();

        // Saving would replace a file that cannot be read with what little
        // is known here, and lose what the user wrote.
        if let Some(e) = &self.rules_error {
            return Err(format!(
                "{e}; the rules are not changed until that is fixed"
            ));
        }

        let mut rules = self.rules.clone();
        rules.set(rule)?;
        rules.save()?;
        self.rules = rules;
        self.refresh_rules();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_lines_parse() {
        assert_eq!(
            parse_geometry("10 -20 800 600 org.app with space"),
            Some(("org.app with space".to_string(), (10, -20, 800, 600)))
        );

        assert_eq!(parse_geometry("10 20 800 app"), None);
        assert_eq!(parse_geometry("10 20 800 600 "), None);
        assert_eq!(parse_geometry("10 20 -800 600 app"), None);
        assert_eq!(parse_geometry("10 20 800 0 app"), None);
    }
}
