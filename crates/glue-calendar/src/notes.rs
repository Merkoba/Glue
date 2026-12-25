//! The notes of the days: one text per day, kept in one file in the data
//! directory.

use crate::date::Date;
use glue_common::config;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// The notes, by the key of their day (`2026-12-23`).
pub struct Notes {
    path: PathBuf,
    texts: RefCell<BTreeMap<String, String>>,
    /// There are changes the file does not have yet.
    unsaved: Cell<bool>,
    /// The file is there but could not be read: it is left alone, as writing
    /// would replace what it holds.
    blocked: bool,
}

/// The notes of a file: none when it is not there or empty, an error when
/// it is there and cannot be read.
fn read(path: &Path) -> Result<BTreeMap<String, String>, String> {
    match std::fs::read_to_string(path) {
        // An empty file holds nothing that writing could replace.
        Ok(text) if text.trim().is_empty() => Ok(BTreeMap::new()),
        Ok(text) => serde_json::from_str(&text).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e.to_string()),
    }
}

/// Write the notes, by way of a second file so that they are never half
/// there. Only for the user to read: notes can be private.
fn write(path: &Path, texts: &BTreeMap<String, String>) -> std::io::Result<()> {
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

    file.write_all(&serde_json::to_vec_pretty(texts)?)?;
    file.sync_all()?;
    std::fs::rename(&partial, path)
}

impl Notes {
    /// The notes of the user's file. The error says why they cannot be kept,
    /// if so.
    pub fn load() -> (Notes, Option<String>) {
        let path = config::data_dir().join("calendar-notes.json");

        let (texts, error) = match read(&path) {
            Ok(texts) => (texts, None),
            Err(e) => {
                log::error!("cannot read {}: {e}", path.display());

                let error = format!(
                    "Notes are not saved: {} cannot be read ({e})",
                    path.display()
                );

                (BTreeMap::new(), Some(error))
            }
        };

        let notes = Notes {
            path,
            texts: RefCell::new(texts),
            unsaved: Cell::new(false),
            blocked: error.is_some(),
        };

        (notes, error)
    }

    /// The note of a day; empty when it has none.
    pub fn get(&self, date: Date) -> String {
        self.texts
            .borrow()
            .get(&date.key())
            .cloned()
            .unwrap_or_default()
    }

    /// Whether a day has a note.
    pub fn has(&self, date: Date) -> bool {
        self.texts.borrow().contains_key(&date.key())
    }

    /// Give a day its note, or take it away with a text of nothing but white
    /// space. Says whether the day now has a note when it had none before,
    /// or the other way round. The file is written by `save`.
    pub fn set(&self, date: Date, text: &str) -> bool {
        let mut texts = self.texts.borrow_mut();
        let key = date.key();
        let had = texts.contains_key(&key);

        let empty = text.trim().is_empty();

        // Nothing to write when nothing changed.
        if (empty && !had) || texts.get(&key).is_some_and(|old| old == text) {
            return false;
        }

        if empty {
            texts.remove(&key);
        } else {
            texts.insert(key, text.to_string());
        }

        self.unsaved.set(true);
        had == empty
    }

    /// Write what changed since the last time; nothing when nothing did.
    pub fn save(&self) -> Result<(), String> {
        if self.blocked || !self.unsaved.get() {
            return Ok(());
        }

        match write(&self.path, &self.texts.borrow()) {
            Ok(()) => {
                self.unsaved.set(false);
                Ok(())
            }
            Err(e) => {
                log::error!("cannot write {}: {e}", self.path.display());
                Err(format!("Notes are not saved: {e}"))
            }
        }
    }
}
