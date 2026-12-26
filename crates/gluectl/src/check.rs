//! `gluectl check`: whether config.toml and rules.toml can be used, without
//! a session. The same parsing gluewm does, on the files as they are on disk.

use glue_common::config::{self, Config};
use glue_common::rules::{self, RuleSet};

/// What is wrong with config.toml and with rules.toml, one entry per file
/// that has a mistake; each names its file.
pub fn problems() -> Vec<String> {
    [Config::load().1, RuleSet::load().1]
        .into_iter()
        .flatten()
        .collect()
}

/// What `gluectl check` prints when nothing is wrong: a line per file. With
/// a mistake, the problems instead, as the error the command fails with.
pub fn run() -> Result<String, String> {
    let problems = problems();

    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }

    let mut out = String::new();

    for path in [config::config_path(), rules::rules_path()] {
        let verdict = if path.exists() {
            "ok"
        } else {
            "not there, which is fine"
        };

        out.push_str(&format!("{}: {verdict}\n", path.display()));
    }

    Ok(out)
}
