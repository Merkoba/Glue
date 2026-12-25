//! The clipboard history: the texts that were copied, newest first, kept in
//! the state directory; which copies are kept at all, and the titles of the
//! web pages whose links were copied.

use crate::clipboard_watch::{self, Clip, Setter};
use crate::util::Signal;
use glue_common::config;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

/// How much of a web page is read, at most, to find its title.
const TITLE_BYTES: usize = 3 * 1024 * 1024;

/// What ends the title of a page, in lower case.
const TITLE_END: &[u8] = b"</title";

/// Seconds a web page may take to answer.
const TITLE_TIMEOUT: &str = "6";

/// Longest title that is kept, in characters.
const TITLE_LENGTH: usize = 200;

/// Some sites turn away what does not look like a browser.
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64)";

/// A text that was copied.
pub struct Item {
    /// Tells the items apart while the panel runs; not saved.
    pub id: u64,
    pub text: String,
    /// When it was last copied, in seconds since 1970.
    pub date: u64,
    /// Title of the web page, when the text is a link and it has one.
    pub title: String,
    /// Text and title in lower case, which is what a search looks through.
    folded: String,
}

/// An item as it is saved. Clipton's `items.json` reads as this too.
#[derive(Serialize, Deserialize)]
struct Saved {
    text: String,
    #[serde(default)]
    date: u64,
    #[serde(default)]
    title: String,
}

/// The history of the session.
pub struct History {
    cfg: config::Clipboard,
    items: RefCell<Vec<Rc<Item>>>,
    next_id: Cell<u64>,
    /// Puts texts on the clipboard; `None` when that could not be set up.
    setter: Option<Setter>,
    /// Titles that were looked up arrive through this.
    titles: async_channel::Sender<(String, String)>,
    /// An item was added, changed or removed.
    pub changed: Signal,
}

fn history_path() -> PathBuf {
    config::state_dir().join("clipboard.json")
}

/// Seconds since 1970.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The saved items of a file; none when it is not there or not readable.
fn read_items(path: &Path) -> Vec<Saved> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };

    serde_json::from_str(&text).unwrap_or_else(|e| {
        log::warn!("cannot read {}: {e}", path.display());
        Vec::new()
    })
}

/// Write the history, by way of a second file so that it is never half
/// there. Only for the user to read: what is copied can be private.
fn write_items(path: &Path, items: &[Saved]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }

    let partial = path.with_extension("json.tmp");

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&partial)?;

    file.write_all(&serde_json::to_vec(items)?)?;
    std::fs::rename(&partial, path)
}

/// Whether a text is a link to a web page and nothing else.
pub fn is_link(text: &str) -> bool {
    (text.starts_with("http://") || text.starts_with("https://"))
        && !text.contains(char::is_whitespace)
}

/// Take the white space off the ends: off both of a single line, off the
/// end only of several lines, whose first one may be indented on purpose.
fn trim(text: &str) -> &str {
    if text.trim().contains('\n') {
        text.trim_end()
    } else {
        text.trim()
    }
}

impl History {
    /// Load the history and keep it up from now on with what is copied.
    pub fn start(cfg: &config::Clipboard) -> Rc<History> {
        let (clips_tx, clips) = async_channel::unbounded::<Clip>();
        let (titles_tx, titles) = async_channel::unbounded::<(String, String)>();

        // A character takes up to four bytes.
        let max_bytes = cfg.max_length as usize * 4;

        let setter = clipboard_watch::start(clips_tx, max_bytes)
            .inspect_err(|e| log::warn!("cannot watch the clipboard: {e}"))
            .ok();

        let history = Rc::new(History {
            cfg: cfg.clone(),
            items: RefCell::default(),
            next_id: Cell::new(1),
            setter,
            titles: titles_tx,
            changed: Signal::default(),
        });

        history.load();
        let weak = Rc::downgrade(&history);

        crate::util::spawn(async move {
            while let Ok(clip) = clips.recv().await {
                let Some(history) = weak.upgrade() else { break };
                history.copied(clip);
            }
        });

        let weak = Rc::downgrade(&history);

        crate::util::spawn(async move {
            while let Ok((text, title)) = titles.recv().await {
                let Some(history) = weak.upgrade() else { break };
                history.set_title(&text, title);
            }
        });

        history
    }

    /// Read the saved history. The first time there is none, the one of
    /// clipton is taken over if there is one.
    fn load(&self) {
        let path = history_path();

        let saved = if path.exists() {
            read_items(&path)
        } else {
            read_items(&config::xdg_dir("XDG_CONFIG_HOME", ".config").join("clipton/items.json"))
        };

        let items = saved
            .into_iter()
            // Clipton's note of what a text was before it converted it.
            .filter(|s| !s.text.is_empty() && !s.text.starts_with("Original :: "))
            .take(self.cfg.max_items as usize)
            .map(|s| self.item(s.text, s.date, s.title))
            .collect();

        *self.items.borrow_mut() = items;
    }

    fn save(&self) {
        let saved: Vec<Saved> = self
            .items
            .borrow()
            .iter()
            .map(|item| Saved {
                text: item.text.clone(),
                date: item.date,
                title: item.title.clone(),
            })
            .collect();

        let path = history_path();

        if let Err(e) = write_items(&path, &saved) {
            log::warn!(
                "cannot save the clipboard history to {}: {e}",
                path.display()
            );
        }
    }

    /// A new item, with an id of its own.
    fn item(&self, text: String, date: u64, title: String) -> Rc<Item> {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        let folded = format!("{text}\n{title}").to_lowercase();

        Rc::new(Item {
            id,
            text,
            date,
            title,
            folded,
        })
    }

    pub fn by_id(&self, id: u64) -> Option<Rc<Item>> {
        self.items.borrow().iter().find(|i| i.id == id).cloned()
    }

    /// How many items there are.
    pub fn count(&self) -> usize {
        self.items.borrow().len()
    }

    /// The items with every word of `query` in their text or title, newest
    /// first; all of them for an empty query.
    pub fn search(&self, query: &str) -> Vec<Rc<Item>> {
        let query = query.to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();

        self.items
            .borrow()
            .iter()
            .filter(|item| words.iter().all(|word| item.folded.contains(word)))
            .cloned()
            .collect()
    }

    /// Something was copied somewhere: keep it if it is a text to keep.
    fn copied(&self, clip: Clip) {
        // Copied files come as text too.
        if clip.text.starts_with("file://") {
            return;
        }

        let text = if self.cfg.trim {
            trim(&clip.text)
        } else {
            &clip.text
        };

        if text.is_empty() || text.chars().count() > self.cfg.max_length as usize {
            return;
        }

        // What is pasted is to be what the history shows. A copy that comes
        // in other forms as well (rich text, an image) is left alone: those
        // would be lost.
        if text != clip.text && clip.plain {
            self.set_clipboard(text);
        }

        self.add(text);
    }

    /// Put a text at the top of the history, which it may be in already.
    fn add(&self, text: &str) {
        {
            let mut items = self.items.borrow_mut();

            // Copied again while it is the newest: nothing new.
            if items.first().is_some_and(|item| item.text == text) {
                return;
            }

            // An older copy of it moves up, with the title it has.
            let title = match items.iter().position(|item| item.text == text) {
                Some(position) => items.remove(position).title.clone(),
                None => String::new(),
            };

            items.insert(0, self.item(text.to_string(), now(), title));
            items.truncate(self.cfg.max_items as usize);
        }

        self.save();
        self.changed.emit();
        self.find_title(text);
    }

    /// Make a text what is pasted, and the newest item of the history.
    pub fn copy(&self, text: &str) {
        self.set_clipboard(text);
        self.add(text);
    }

    fn set_clipboard(&self, text: &str) {
        if let Some(setter) = &self.setter {
            setter.set(text);
        }
    }

    /// Forget an item.
    pub fn delete(&self, id: u64) {
        self.items.borrow_mut().retain(|item| item.id != id);
        self.save();
        self.changed.emit();
    }

    /// Forget everything.
    pub fn clear(&self) {
        self.items.borrow_mut().clear();
        self.save();
        self.changed.emit();
    }

    /// Look up the title of the page a copied link leads to, if it has none
    /// yet. It arrives later, by `set_title`.
    fn find_title(&self, text: &str) {
        let known = self
            .items
            .borrow()
            .iter()
            .any(|item| item.text == text && !item.title.is_empty());

        if !self.cfg.titles || known || !is_link(text) {
            return;
        }

        let (url, titles) = (text.to_string(), self.titles.clone());

        let spawned = std::thread::Builder::new()
            .name("clipboard-title".into())
            .spawn(move || match fetch_title(&url) {
                Ok(Some(title)) => {
                    let _ = titles.send_blocking((url, title));
                }
                Ok(None) => {}
                Err(e) => log::warn!("cannot run curl for the title of a link: {e}"),
            });

        if let Err(e) = spawned {
            log::warn!("cannot look up the title of a link: {e}");
        }
    }

    /// The title of a link was found: note it on the item, if it is still
    /// there.
    fn set_title(&self, text: &str, title: String) {
        {
            let mut items = self.items.borrow_mut();

            let Some(position) = items.iter().position(|item| item.text == text) else {
                return;
            };

            // The same item as before, as far as the list on screen goes.
            let old = &items[position];
            let folded = format!("{text}\n{title}").to_lowercase();

            items[position] = Rc::new(Item {
                id: old.id,
                text: old.text.clone(),
                date: old.date,
                title,
                folded,
            });
        }

        self.save();
        self.changed.emit();
    }
}

/// Fetch the start of a web page with `curl` and find its title. `None`
/// when it has none, or cannot be had; an error when curl cannot run.
fn fetch_title(url: &str) -> std::io::Result<Option<String>> {
    // Without --globoff curl takes braces and brackets in a link for a
    // pattern, and fetches every address it stands for.
    let mut curl = Command::new("curl")
        .args(["--silent", "--location", "--compressed", "--globoff"])
        .args(["--max-time", TITLE_TIMEOUT, "--max-redirs", "5"])
        .args(["--proto", "=http,https", "--proto-redir", "=http,https"])
        .args(["--user-agent", USER_AGENT])
        .args(["--header", "Accept: text/html", "--", url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;

    let mut page = Vec::new();

    if let Some(mut stdout) = curl.stdout.take() {
        let mut chunk = [0u8; 16 * 1024];

        // Read until the title has ended, and not the rest of a long page.
        // A small fixed amount is not enough: some sites (YouTube) have
        // most of a megabyte of scripts above the title.
        while page.len() < TITLE_BYTES {
            let read = match stdout.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => read,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };

            // The end of the title may be split between two reads.
            let from = page.len().saturating_sub(TITLE_END.len());

            page.extend_from_slice(&chunk[..read]);

            let ended = page[from..]
                .windows(TITLE_END.len())
                .any(|window| window.eq_ignore_ascii_case(TITLE_END));

            if ended {
                break;
            }
        }
    }

    let _ = curl.kill();
    let _ = curl.wait();
    Ok(title_of(&String::from_utf8_lossy(&page)))
}

/// The text of the first `<title>` element of a page.
fn title_of(page: &str) -> Option<String> {
    // Same length as the page, so positions in one are positions in the other.
    let lower = page.to_ascii_lowercase();

    let tag = lower.find("<title")?;
    let start = tag + lower[tag..].find('>')? + 1;
    let end = start + lower[start..].find("</title")?;
    let words: Vec<&str> = page[start..end].split_whitespace().collect();
    let title: String = unescape(&words.join(" "))
        .chars()
        .take(TITLE_LENGTH)
        .collect();
    (!title.is_empty()).then_some(title)
}

/// Replace the character references of HTML (`&amp;`, `&#39;`, `&#x27;`)
/// that titles commonly have; others stay as they are.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];

        // A reference ends with a semicolon a few characters on.
        let end = rest.find(';').filter(|end| *end <= 10);
        let name = end.map_or("", |end| &rest[1..end]);

        let character = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "ndash" => Some('–'),
            "mdash" => Some('—'),
            "hellip" => Some('…'),
            "middot" => Some('·'),
            "raquo" => Some('»'),
            "laquo" => Some('«'),
            _ => name
                .strip_prefix('#')
                .and_then(|number| match number.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => number.parse().ok(),
                })
                .and_then(char::from_u32),
        };

        match (character, end) {
            (Some(character), Some(end)) => {
                out.push(character);
                rest = &rest[end + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }

    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links() {
        assert!(is_link("https://example.com/a?b=c"));
        assert!(is_link("http://example.com"));
        assert!(!is_link("https://example.com and more"));
        assert!(!is_link("example.com"));
    }

    #[test]
    fn trimming() {
        assert_eq!(trim("  one line \n"), "one line");
        assert_eq!(trim("  first\n  second\n\n"), "  first\n  second");
        assert_eq!(trim(" \n "), "");
    }

    #[test]
    fn titles() {
        let page =
            "<html><HEAD><Title lang=\"en\">\n  Tom &amp; Jerry&#39;s &#x2014; page\n</TITLE>";
        assert_eq!(title_of(page).as_deref(), Some("Tom & Jerry's — page"));
        assert_eq!(title_of("<title></title>"), None);
        assert_eq!(title_of("<p>no title</p>"), None);
        assert_eq!(unescape("a &unknown; b & c &lt;"), "a &unknown; b & c <");
    }
}
