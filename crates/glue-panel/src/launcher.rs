//! What the launcher offers: the applications matching what was typed, best
//! first, and the record of how often each one was started.

use crate::apps::App;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

/// A count this high halves all of them, so that what was used a lot long
/// ago does not stay ahead for good.
const COUNT_LIMIT: u32 = 100;

/// How often each application was started from the launcher, by desktop id.
/// Kept in the state directory.
pub struct Usage {
    counts: RefCell<HashMap<String, u32>>,
}

fn usage_path() -> PathBuf {
    glue_common::config::state_dir().join("launcher-usage")
}

impl Usage {
    /// The counts as they were saved; none when there is no file yet.
    pub fn load() -> Usage {
        let text = std::fs::read_to_string(usage_path()).unwrap_or_default();

        // One "<count> <id>" per line.
        let counts = text
            .lines()
            .filter_map(|line| {
                let (count, id) = line.trim().split_once(' ')?;
                Some((id.to_string(), count.parse().ok()?))
            })
            .collect();

        Usage {
            counts: RefCell::new(counts),
        }
    }

    pub fn count(&self, id: &str) -> u32 {
        self.counts.borrow().get(id).copied().unwrap_or(0)
    }

    /// Note that an application was started, and save that.
    pub fn bump(&self, id: &str) {
        let mut counts = self.counts.borrow_mut();
        let count = counts.entry(id.to_string()).or_insert(0);
        *count += 1;

        if *count >= COUNT_LIMIT {
            counts.values_mut().for_each(|c| *c /= 2);
            counts.retain(|_, c| *c > 0);
        }

        let mut lines: Vec<String> = counts.iter().map(|(id, c)| format!("{c} {id}\n")).collect();
        lines.sort();
        let path = usage_path();

        if let Err(e) = crate::util::write_state(&path, &lines.concat()) {
            log::warn!("cannot save launcher usage to {}: {e}", path.display());
        }
    }
}

/// How a typed word is found in a text, best last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Hit {
    /// Its letters appear in this order, with others in between ("frfx").
    Loose,
    /// Somewhere inside a word.
    Inside,
    /// It is how the first letters of the words begin ("vsc").
    Initials,
    /// A word that is not the first one begins with it.
    WordStart,
    /// The text begins with it.
    Prefix,
    /// It is the whole text.
    Exact,
}

/// The words of a text: its runs of letters and digits.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
}

/// Whether the characters of `word` appear in `text` in the same order.
fn is_scattered_in(word: &str, text: &str) -> bool {
    let mut rest = text.chars();
    word.chars().all(|c| rest.any(|t| t == c))
}

/// How `word` is found in `text`, both in lower case; `None` if it is not.
fn find(text: &str, word: &str) -> Option<Hit> {
    if text == word {
        return Some(Hit::Exact);
    }

    if text.starts_with(word) {
        return Some(Hit::Prefix);
    }

    if words(text).any(|w| w.starts_with(word)) {
        return Some(Hit::WordStart);
    }

    // Short words would be found in far too many texts by the looser rules.
    let length = word.chars().count();
    let initials: String = words(text).filter_map(|w| w.chars().next()).collect();

    if length >= 2 && initials.starts_with(word) {
        return Some(Hit::Initials);
    }

    if text.contains(word) {
        return Some(Hit::Inside);
    }

    (length >= 3 && is_scattered_in(word, text)).then_some(Hit::Loose)
}

/// The texts an application is found by, in lower case.
struct Texts {
    name: String,
    /// Kind of program, program file name and keywords: they find the
    /// application too, but count for less than its name.
    others: Vec<String>,
}

impl Texts {
    fn of(app: &App) -> Texts {
        let others = [&app.generic_name, &app.program]
            .into_iter()
            .chain(&app.keywords)
            .filter(|t| !t.is_empty())
            .map(|t| t.to_lowercase())
            .collect();

        Texts {
            name: app.name.to_lowercase(),
            others,
        }
    }

    /// Points for one typed word; `None` when nothing has it.
    fn points(&self, word: &str) -> Option<u32> {
        let by_name = find(&self.name, word).map(|hit| match hit {
            Hit::Exact => 110,
            Hit::Prefix => 90,
            Hit::WordStart => 82,
            Hit::Initials => 70,
            Hit::Inside => 60,
            Hit::Loose => 20,
        });

        // The loose kinds of match would bring up unrelated applications
        // here. Each text is rated on its own: one found loosely does not
        // hide another that has the word inside.
        let by_others = self
            .others
            .iter()
            .filter_map(|text| match find(text, word)? {
                Hit::Exact | Hit::Prefix | Hit::WordStart => Some(50),
                Hit::Inside => Some(40),
                Hit::Initials | Hit::Loose => None,
            })
            .max();

        by_name.max(by_others)
    }
}

/// The applications of `apps` that match `query`, best first: all of them
/// for an empty query, the ones started most often first. `count` tells how
/// often an application (by desktop id) was started.
///
/// Every word of the query has to be found. An application that is started
/// often gets ahead of one that matches a little better, but not of one
/// that matches much better.
pub fn rank(apps: &[Rc<App>], query: &str, count: impl Fn(&str) -> u32) -> Vec<Rc<App>> {
    let query = query.to_lowercase();
    let typed: Vec<&str> = query.split_whitespace().collect();

    let mut found: Vec<(u32, u32, String, &Rc<App>)> = apps
        .iter()
        .filter_map(|app| {
            let used = count(&app.id);
            let texts = Texts::of(app);
            let matched: Option<u32> = typed.iter().map(|word| texts.points(word)).sum();

            // Without a query only the use counts, which is the next thing
            // compared.
            let points = if typed.is_empty() {
                0
            } else {
                matched? + used.saturating_mul(2).min(12)
            };

            Some((points, used, texts.name, app))
        })
        .collect();

    found.sort_by(|a, b| {
        (b.0, b.1)
            .cmp(&(a.0, a.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.id.cmp(&b.3.id))
    });

    found.into_iter().map(|entry| entry.3.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str, generic_name: &str, keywords: &[&str]) -> Rc<App> {
        Rc::new(App {
            id: id.into(),
            name: name.into(),
            icon: String::new(),
            exec: id.into(),
            wm_class: String::new(),
            actions: Vec::new(),
            generic_name: generic_name.into(),
            comment: String::new(),
            keywords: keywords.iter().map(|k| k.to_string()).collect(),
            program: id.into(),
            listed: true,
        })
    }

    fn apps() -> Vec<Rc<App>> {
        vec![
            app("firefox", "Firefox", "Web Browser", &["Internet", "WWW"]),
            app("files", "Files", "File Manager", &["folder"]),
            app("code", "Visual Studio Code", "Text Editor", &[]),
            app("codeblocks", "Code::Blocks", "IDE", &[]),
            app(
                "gimp",
                "GNU Image Manipulation Program",
                "Image Editor",
                &[],
            ),
        ]
    }

    fn names(query: &str, count: impl Fn(&str) -> u32) -> Vec<String> {
        rank(&apps(), query, count)
            .iter()
            .map(|a| a.id.clone())
            .collect()
    }

    #[test]
    fn kinds_of_match() {
        assert_eq!(find("files", "files"), Some(Hit::Exact));
        assert_eq!(find("firefox", "fire"), Some(Hit::Prefix));
        assert_eq!(find("visual studio code", "stu"), Some(Hit::WordStart));
        assert_eq!(find("visual studio code", "vsc"), Some(Hit::Initials));
        assert_eq!(find("firefox", "ref"), Some(Hit::Inside));
        assert_eq!(find("firefox", "frfx"), Some(Hit::Loose));
        assert_eq!(find("firefox", "fx"), None);
        assert_eq!(find("firefox", "xof"), None);
    }

    #[test]
    fn empty_query_lists_everything() {
        let by_name = names("", |_| 0);
        assert_eq!(by_name, ["codeblocks", "files", "firefox", "gimp", "code"]);
        let used = names("  ", |id| if id == "gimp" { 3 } else { 0 });
        assert_eq!(used[0], "gimp");
        assert_eq!(used.len(), 5);
    }

    #[test]
    fn best_match_first() {
        assert_eq!(names("fi", |_| 0), ["files", "firefox"]);
        assert_eq!(names("code", |_| 0), ["codeblocks", "code"]);
        assert_eq!(names("browser", |_| 0), ["firefox"]);
        assert_eq!(names("gimp", |_| 0), ["gimp"]);
        assert_eq!(names("FOLDER", |_| 0), ["files"]);
        assert!(names("zzz", |_| 0).is_empty());
    }

    #[test]
    fn other_texts_are_rated_one_by_one() {
        // "wb" is the initials of the kind of program, which does not count,
        // and inside a keyword, which does.
        let list = [app("x", "Thing", "Web Browser", &["newbie"])];
        assert_eq!(rank(&list, "wb", |_| 0).len(), 1);
        let list = [app("x", "Thing", "Web Browser", &[])];
        assert!(rank(&list, "wb", |_| 0).is_empty());
    }

    #[test]
    fn every_word_must_match() {
        assert_eq!(names("visual code", |_| 0), ["code"]);
        assert!(names("visual firefox", |_| 0).is_empty());
    }

    #[test]
    fn use_breaks_near_ties() {
        let firefox = |id: &str| if id == "firefox" { 9 } else { 0 };
        assert_eq!(names("fi", firefox), ["firefox", "files"]);
        let vscode = |id: &str| if id == "code" { 9 } else { 0 };
        assert_eq!(names("code", vscode), ["code", "codeblocks"]);

        // A much better match stays ahead however often the other is used.
        assert_eq!(names("files", firefox), ["files"]);
        let gimp = |id: &str| if id == "gimp" { 50 } else { 0 };
        assert_eq!(names("im", gimp)[0], "gimp");
    }
}
