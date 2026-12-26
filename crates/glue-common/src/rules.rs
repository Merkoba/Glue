//! Window rules: how the windows of an application open. Kept in
//! `rules.toml` next to `config.toml`, as a list of `[[rule]]` tables that
//! gluewm applies to new windows; written by hand or by gluewm itself when
//! the panel's window menu sets one.

use crate::SnapZone;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What gluewm puts at the top of the file when it writes it.
const HEADER: &str = "\
# Window rules of glue: how the windows of an application open.
# The window menu (right click on a title bar or a taskbar icon) writes this
# file, and drops comments when it does. See docs/CONFIG.md for the keys.
# After an edit by hand, `gluectl check` says whether there is a mistake in
# it. An AI assistant that helps with this file should run `gluectl ai` first.
";

/// The mode a rule opens windows in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum RuleMode {
    Floating,
    Maximized,
    Snapped(SnapZone),
}

impl RuleMode {
    pub fn name(self) -> &'static str {
        match self {
            RuleMode::Floating => "floating",
            RuleMode::Maximized => "maximized",
            RuleMode::Snapped(zone) => zone.name(),
        }
    }
}

impl TryFrom<String> for RuleMode {
    type Error = String;

    fn try_from(s: String) -> Result<RuleMode, String> {
        match s.as_str() {
            "floating" => Ok(RuleMode::Floating),
            "maximized" => Ok(RuleMode::Maximized),
            zone => SnapZone::parse(zone).map(RuleMode::Snapped).ok_or_else(|| {
                format!("unknown mode '{zone}', expected floating, maximized or a snap zone")
            }),
        }
    }
}

impl From<RuleMode> for String {
    fn from(mode: RuleMode) -> String {
        mode.name().to_string()
    }
}

/// One rule: the windows it is for, and what it sets on them when they
/// open. Properties left out are not touched.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Application id of the windows, as `gluectl state` shows it.
    pub app_id: String,
    /// Narrows the rule to windows with this title; `*` stands for any text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Workspace to open on, counted from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<u32>,
    /// Connector name ("DP-1") of the monitor to open on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<RuleMode>,
    /// Width and height of the window content while floating.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<(i32, i32)>,
    /// Where the window opens while floating, from the top left corner of
    /// the monitor's work area.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<(i32, i32)>,
    /// Open with the floating size and position the last window of the
    /// application was closed with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remember_geometry: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub above: Option<bool>,
    /// Shown on all workspaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sticky: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fullscreen: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimized: Option<bool>,
    /// `false` takes the title bar gluewm draws away, `true` asks for it
    /// from a client that would rather draw its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub titlebar: Option<bool>,
    /// `false` opens the window without giving it the focus.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<bool>,
}

impl Rule {
    /// A rule for all windows of an application that sets nothing yet.
    pub fn for_app(app_id: &str) -> Rule {
        Rule {
            app_id: app_id.to_string(),
            ..Rule::default()
        }
    }

    /// Whether the rule sets nothing.
    pub fn is_empty(&self) -> bool {
        let blank = Rule {
            app_id: self.app_id.clone(),
            title: self.title.clone(),
            ..Rule::default()
        };

        *self == blank
    }

    fn matches(&self, app_id: &str, title: &str) -> bool {
        self.app_id == app_id && self.title.as_deref().is_none_or(|p| glob(p, title))
    }

    /// Take over every property `other` sets.
    fn merge(&mut self, other: &Rule) {
        // Written out per field so that a new one cannot be forgotten: the
        // destructuring stops compiling until it is handled here.
        let Rule {
            app_id: _,
            title: _,
            workspace,
            output,
            mode,
            size,
            position,
            remember_geometry,
            above,
            sticky,
            fullscreen,
            minimized,
            titlebar,
            focus,
        } = other;

        self.workspace = workspace.or(self.workspace);
        self.output = output.clone().or(self.output.take());
        self.mode = mode.or(self.mode);
        self.size = size.or(self.size);
        self.position = position.or(self.position);
        self.remember_geometry = remember_geometry.or(self.remember_geometry);
        self.above = above.or(self.above);
        self.sticky = sticky.or(self.sticky);
        self.fullscreen = fullscreen.or(self.fullscreen);
        self.minimized = minimized.or(self.minimized);
        self.titlebar = titlebar.or(self.titlebar);
        self.focus = focus.or(self.focus);
    }

    /// What is wrong with the values of the rule, if anything.
    fn check(&self) -> Result<(), String> {
        if self.app_id.is_empty() {
            return Err("a rule needs an app_id".into());
        }

        if self.workspace == Some(0) {
            return Err(format!(
                "rule for '{}': workspaces are counted from 1",
                self.app_id
            ));
        }

        if self.size.is_some_and(|(w, h)| w < 1 || h < 1) {
            return Err(format!("rule for '{}': size must be positive", self.app_id));
        }

        Ok(())
    }
}

/// Whether `text` matches `pattern`, in which `*` stands for any run of
/// characters and everything else for itself.
fn glob(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');

    // Without a `*` the whole text has to be the pattern.
    let Some(first) = parts.next() else {
        return text.is_empty();
    };

    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };

    let mut parts: Vec<&str> = parts.collect();

    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };

    // The pieces between two stars are found leftmost, one after the other;
    // the last piece has to end the text.
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }

    rest.ends_with(last)
}

/// The shape of `rules.toml`.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleFile {
    #[serde(default)]
    rule: Vec<Rule>,
}

/// The rules of `rules.toml`, in the order of the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleSet {
    rules: Vec<Rule>,
}

/// `$XDG_CONFIG_HOME/glue/rules.toml`, next to `config.toml`.
pub fn rules_path() -> PathBuf {
    crate::config::config_path().with_file_name("rules.toml")
}

impl RuleSet {
    pub fn parse(text: &str) -> Result<RuleSet, String> {
        let file: RuleFile = toml::from_str(text).map_err(|e| e.to_string())?;

        for rule in &file.rule {
            rule.check()?;
        }

        Ok(RuleSet { rules: file.rule })
    }

    /// The rules of the file, and what is wrong with it if it cannot be
    /// used (there are no rules then). No file means no rules.
    pub fn load() -> (RuleSet, Option<String>) {
        let path = rules_path();

        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return (RuleSet::default(), None)
            }
            Err(e) => {
                return (
                    RuleSet::default(),
                    Some(format!("cannot read {}: {e}", path.display())),
                )
            }
        };

        match RuleSet::parse(&text) {
            Ok(rules) => (rules, None),
            Err(e) => (RuleSet::default(), Some(format!("{}: {e}", path.display()))),
        }
    }

    /// Write the rules to the file, replacing it in one step.
    pub fn save(&self) -> Result<(), String> {
        let file = RuleFile {
            rule: self.rules.clone(),
        };

        let body = toml::to_string(&file).map_err(|e| format!("cannot encode the rules: {e}"))?;
        // A link is written through, to the file it points at.
        let path = rules_path();
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        let io = |e: std::io::Error| format!("cannot write {}: {e}", path.display());

        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }

        // Never leave half a file behind: it is the user's configuration.
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, format!("{HEADER}\n{body}")).map_err(io)?;
        std::fs::rename(&tmp, &path).map_err(io)
    }

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    /// What the rules ask of a window, taken together; `None` when no rule
    /// is for it. Rules for all windows of the application count first, so
    /// that those for a title override them; among equals the later wins.
    pub fn matching(&self, app_id: &str, title: &str) -> Option<Rule> {
        let mut found: Option<Rule> = None;

        for titled in [false, true] {
            for rule in &self.rules {
                if rule.title.is_some() == titled && rule.matches(app_id, title) {
                    found
                        .get_or_insert_with(|| Rule::for_app(app_id))
                        .merge(rule);
                }
            }
        }

        found
    }

    /// Put `rule` in the place of the one for the same windows (same app id
    /// and title), or add it. A rule that sets nothing only removes.
    pub fn set(&mut self, rule: Rule) -> Result<(), String> {
        rule.check()?;
        let same = |r: &Rule| r.app_id == rule.app_id && r.title == rule.title;
        let at = self.rules.iter().position(same);

        match (at, rule.is_empty()) {
            (Some(at), true) => {
                self.rules.remove(at);
            }
            (Some(at), false) => self.rules[at] = rule,
            (None, true) => {}
            (None, false) => self.rules.push(rule),
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob("Unlock*", "Unlock database"));
        assert!(glob("*", ""));
        assert!(glob("*Firefox", "Mozilla Firefox"));
        assert!(glob("a*b*c", "a--b--c"));
        assert!(glob("exact", "exact"));
        assert!(!glob("exact", "exactly"));
        assert!(!glob("a*b", "a--c"));
        assert!(!glob("a*a", "a"));
    }

    #[test]
    fn rules_parse_and_merge() {
        let rules = RuleSet::parse(
            r#"
            [[rule]]
            app_id = "mpv"
            title = "* - mpv"
            mode = "top-right"

            [[rule]]
            app_id = "mpv"
            above = true
            mode = "maximized"
            size = [1280, 720]
            "#,
        )
        .unwrap();

        let rule = rules.matching("mpv", "film - mpv").unwrap();
        assert_eq!(rule.above, Some(true));
        assert_eq!(rule.size, Some((1280, 720)));
        assert_eq!(rule.mode, Some(RuleMode::Snapped(SnapZone::TopRight)));
        let rule = rules.matching("mpv", "other").unwrap();
        assert_eq!(rule.mode, Some(RuleMode::Maximized));
        assert!(rules.matching("foot", "film - mpv").is_none());
    }

    #[test]
    fn bad_rules_are_errors() {
        assert!(RuleSet::parse("[[rule]]\nabove = true").is_err());
        assert!(RuleSet::parse("[[rule]]\napp_id = \"a\"\nworkspace = 0").is_err());
        assert!(RuleSet::parse("[[rule]]\napp_id = \"a\"\nmode = \"tiled\"").is_err());
        assert!(RuleSet::parse("[[rule]]\napp_id = \"a\"\nopacity = 1").is_err());
        assert!(RuleSet::parse("").unwrap().rules().is_empty());
    }

    #[test]
    fn set_replaces_and_removes() {
        let mut rules = RuleSet::default();
        let mut rule = Rule::for_app("foot");
        rule.workspace = Some(2);
        rules.set(rule.clone()).unwrap();
        rule.workspace = Some(3);
        rules.set(rule).unwrap();
        assert_eq!(rules.rules().len(), 1);
        assert_eq!(rules.rules()[0].workspace, Some(3));
        rules.set(Rule::for_app("foot")).unwrap();
        assert!(rules.rules().is_empty());
    }

    #[test]
    fn rules_survive_a_round_trip() {
        let mut rules = RuleSet::default();
        let mut rule = Rule::for_app("foot");
        rule.mode = Some(RuleMode::Snapped(SnapZone::Left));
        rule.position = Some((10, 20));
        rules.set(rule).unwrap();

        let file = RuleFile {
            rule: rules.rules.clone(),
        };

        let text = toml::to_string(&file).unwrap();
        assert_eq!(RuleSet::parse(&text).unwrap(), rules);
    }
}
