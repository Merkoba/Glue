//! Changes to the user's config.toml that keep what is written in it: the
//! comments, the order, everything the change is not about. glue-settings
//! builds its editing on these; glue-panel sets or removes a single value
//! with them (the wallpaper chosen on the desktop).

use crate::config::{config_path, Config};
use std::io::Write;
use std::path::Path;
use toml_edit::{DocumentMut, Item, Table};

/// The table of a section of the document, made when it is not there.
pub fn section_table<'a>(
    doc: &'a mut DocumentMut,
    section: &str,
) -> Result<&'a mut dyn toml_edit::TableLike, String> {
    if !doc.contains_key(section) {
        let mut table = Table::new();

        // Comments at the end of the file (all of it, in a file of comments
        // only) are what the document ends with, and would end up under the
        // new section instead of staying where they are.
        let comments = doc.trailing().as_str().unwrap_or_default().to_string();

        if !comments.trim().is_empty() {
            let gap = if doc.is_empty() { "" } else { "\n" };
            table.decor_mut().set_prefix(format!("{comments}{gap}"));
            doc.set_trailing("");
        }

        doc.insert(section, Item::Table(table));
    }

    doc.get_mut(section)
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| format!("`{section}` in config.toml is not a section"))
}

/// Put a value into the document, making the section when it is not there.
pub fn put(
    doc: &mut DocumentMut,
    section: &str,
    key: &str,
    mut value: toml_edit::Value,
) -> Result<(), String> {
    let table = section_table(doc, section)?;

    // What is around the old value stays: a comment at the end of its line.
    if let Some(old) = table.get(key).and_then(Item::as_value) {
        *value.decor_mut() = old.decor().clone();
    }

    table.insert(key, Item::Value(value));
    Ok(())
}

/// Replace the file in one step, so that no program reads half of it.
pub fn write_file(path: &Path, text: &str) -> std::io::Result<()> {
    // A link is written through, to the file it points at.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());

    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)?;
    }

    let temporary = target.with_extension("toml.tmp");

    let replace = || {
        let mut file = std::fs::File::create(&temporary)?;

        // The new file is the user's old one to everybody else: one
        // that was made private stays private.
        if let Ok(old) = std::fs::metadata(&target) {
            let _ = file.set_permissions(old.permissions());
        }

        file.write_all(text.as_bytes())?;

        // On disk before it takes the place of the old file, which a
        // crash would otherwise leave empty.
        file.sync_all()?;

        std::fs::rename(&temporary, &target)
    };

    replace().inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

/// `text` after `change` was made to it, when the programs would load the
/// result.
fn changed(
    text: &str,
    change: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
) -> Result<String, String> {
    let mut doc = text.parse::<DocumentMut>().map_err(|e| e.to_string())?;
    change(&mut doc)?;
    let changed = doc.to_string();
    Config::from_user_str(&changed)?;
    Ok(changed)
}

/// `text` with `key` of `section` set to the string `value`.
fn with_text(text: &str, section: &str, key: &str, value: &str) -> Result<String, String> {
    changed(text, |doc| put(doc, section, key, value.into()))
}

/// `text` without `key` of `section`, which goes with the comment lines
/// right above it. Nothing changes when it is not there.
fn without_key(text: &str, section: &str, key: &str) -> Result<String, String> {
    changed(text, |doc| {
        if let Some(table) = doc.get_mut(section).and_then(Item::as_table_like_mut) {
            table.remove(key);
        }

        Ok(())
    })
}

/// Set one string value of the user's config.toml and write the file. A
/// file that cannot be read or would not load afterwards (it is broken
/// already, say) is left as it is. The programs still have to be told to
/// read it again (the `reload` action).
pub fn set_text(section: &str, key: &str, value: &str) -> Result<(), String> {
    rewrite(|text| with_text(text, section, key, value))
}

/// Take one key out of the user's config.toml, which leaves the default
/// (or nothing, for a key without one) in its place, and write the file.
/// The rest is as with [`set_text`].
pub fn remove(section: &str, key: &str) -> Result<(), String> {
    rewrite(|text| without_key(text, section, key))
}

/// Read the user's config.toml, have `change` make a new text of it and
/// write that, unless it is the same.
fn rewrite(change: impl FnOnce(&str) -> Result<String, String>) -> Result<(), String> {
    let path = config_path();

    // A file that is there and cannot be read must not be taken for an
    // empty one: all that is in it would be written over.
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };

    let changed = change(&text).map_err(|e| format!("{}: {e}", path.display()))?;

    if changed == text {
        return Ok(());
    }

    write_file(&path, &changed).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_set_and_the_rest_stays() {
        let before = "# mine\n[desktop]\nwallpaper = \"a.png\" # old\n\n[idle]\nlock = 5\n";
        let text = with_text(before, "desktop", "wallpaper", "/b.png").unwrap();
        let cfg = Config::from_user_str(&text).expect(&text);
        assert_eq!(cfg.desktop.wallpaper, "/b.png");
        assert!(text.contains("# mine") && text.contains("# old"), "{text}");
        assert!(text.contains("lock = 5"), "{text}");
        let text = with_text("", "desktop", "wallpaper_2", "/c.png").unwrap();
        let cfg = Config::from_user_str(&text).expect(&text);
        assert_eq!(cfg.desktop.wallpaper_for(1), "/c.png");
    }

    #[test]
    fn a_key_is_removed_and_the_rest_stays() {
        let before = "# mine\n[desktop]\nwallpaper = \"a.png\" # all\nwallpaper_2 = \"b.png\"\n\n[idle]\nlock = 5\n";
        let text = without_key(before, "desktop", "wallpaper_2").unwrap();
        let cfg = Config::from_user_str(&text).expect(&text);
        assert_eq!(cfg.desktop.wallpaper_for(1), "a.png");
        assert!(text.contains("# mine") && text.contains("# all"), "{text}");
        assert!(text.contains("lock = 5"), "{text}");
        assert_eq!(without_key(&text, "desktop", "wallpaper_2").unwrap(), text);
        assert_eq!(without_key("", "desktop", "wallpaper_2").unwrap(), "");
    }

    #[test]
    fn a_broken_file_is_refused() {
        assert!(with_text("[desktop\n", "desktop", "wallpaper", "/b.png").is_err());
        assert!(with_text("[idle]\nnope = 1\n", "desktop", "wallpaper", "/b.png").is_err());
        assert!(with_text("", "desktop", "walpaper", "/b.png").is_err());
    }
}
