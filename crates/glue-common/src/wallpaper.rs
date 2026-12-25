//! The wallpaper that comes with glue, and what a wallpaper name of the
//! `[desktop]` section stands for.

use std::path::{Path, PathBuf};

/// The wallpaper shipped with glue, compiled in so that it needs no data
/// directory and is there however glue was installed. Only the programs
/// that show it carry it: the linker leaves an unused static out.
pub static BUILTIN: &[u8] = include_bytes!("../../../img/wallpaper.jpg");

/// Name that selects [`BUILTIN`] in place of a file.
const BUILTIN_NAME: &str = "default";

/// Where the image of a wallpaper name comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// No image: the plain desktop color.
    None,
    /// The wallpaper that comes with glue.
    Builtin,
    File(PathBuf),
}

/// What a wallpaper name stands for: nothing when empty, the built-in
/// wallpaper for `default`, a file otherwise. `~/` is the home directory.
pub fn source(name: &str) -> Source {
    if name.is_empty() {
        return Source::None;
    }

    if name == BUILTIN_NAME {
        return Source::Builtin;
    }

    Source::File(match name.strip_prefix("~/") {
        Some(rest) => crate::config::home_dir().join(rest),
        None => PathBuf::from(name),
    })
}

/// The wallpaper name the config gets for an image file: with `~/` for the
/// home directory. `None` for a path that is not text, which a name cannot
/// hold.
pub fn name_of(path: &Path) -> Option<String> {
    match path.strip_prefix(crate::config::home_dir()) {
        Ok(rest) => rest.to_str().map(|rest| format!("~/{rest}")),
        Err(_) => path.to_str().map(str::to_string),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(source(""), Source::None);
        assert_eq!(source("default"), Source::Builtin);
        assert_eq!(source("/a/b.png"), Source::File("/a/b.png".into()));

        assert_eq!(
            source("~/b.png"),
            Source::File(crate::config::home_dir().join("b.png"))
        );

        let home = crate::config::home_dir().join("b.png");
        assert_eq!(source(&name_of(&home).unwrap()), Source::File(home));
    }
}
