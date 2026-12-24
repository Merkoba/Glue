//! Remembered window modes: whether the windows of an application open
//! maximized or snapped, by app id. Kept in the state directory.

use super::{Mode, Window, Wm};
use glue_common::SnapZone;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// How a maximized window is written in the file; snapped ones are written
/// as the name of their zone.
const MAXIMIZED: &str = "maximized";

/// The mode the windows of each application were last left in, by app id.
/// Applications left floating have no entry.
pub struct Remembered {
    modes: BTreeMap<String, Mode>,
}

fn remembered_path() -> PathBuf {
    glue_common::config::state_dir().join("window-modes")
}

fn parse_mode(s: &str) -> Option<Mode> {
    if s == MAXIMIZED {
        Some(Mode::Maximized)
    } else {
        SnapZone::parse(s).map(Mode::Snapped)
    }
}

impl Remembered {
    /// The modes as they were saved; none when there is no file yet.
    pub fn load() -> Remembered {
        let text = std::fs::read_to_string(remembered_path()).unwrap_or_default();

        // One "<mode> <app id>" per line.
        let modes = text
            .lines()
            .filter_map(|line| {
                let (mode, app_id) = line.split_once(' ')?;
                Some((app_id.to_string(), parse_mode(mode)?))
            })
            .collect();

        Remembered { modes }
    }

    /// The mode a new window of the application opens in.
    fn get(&self, app_id: &str) -> Mode {
        self.modes.get(app_id).copied().unwrap_or(Mode::Floating)
    }

    /// Note the mode a window of the application was left in, and save that
    /// if it is news.
    fn set(&mut self, app_id: &str, mode: Mode) {
        if self.get(app_id) == mode {
            return;
        }

        if mode == Mode::Floating {
            self.modes.remove(app_id);
        } else {
            self.modes.insert(app_id.to_string(), mode);
        }

        self.save();
    }

    fn save(&self) {
        let lines: String = self
            .modes
            .iter()
            .map(|(app_id, mode)| match mode {
                Mode::Maximized => format!("{MAXIMIZED} {app_id}\n"),
                Mode::Snapped(zone) => format!("{} {app_id}\n", zone.name()),
                Mode::Floating => String::new(),
            })
            .collect();

        let path = remembered_path();

        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }

        if let Err(e) = std::fs::write(&path, lines) {
            log::warn!("cannot save window modes to {}: {e}", path.display());
        }
    }
}

/// Whether the mode of a window is remembered for its application. Dialogs
/// are left out: they share the app id of their main window, and closing one
/// would overwrite what is remembered for it. So are windows a rule gives
/// their mode: the rule decides, each time.
fn eligible(w: &Window) -> bool {
    w.parent.is_none() && !w.ruled.mode && !w.app_id.is_empty() && !w.app_id.contains('\n')
}

impl Wm {
    /// Give new windows the mode remembered for their application, and
    /// remember the mode of windows that changed theirs. Runs in the manage
    /// sequence, before window state is sent.
    pub(super) fn remember_modes(&mut self) {
        if !self.cfg.general.remember_windows {
            return;
        }

        for i in 0..self.windows.len() {
            let w = &self.windows[i];

            if !eligible(w) {
                continue;
            }

            match w.remembered_mode {
                None => {
                    let saved = self.remembered.get(&w.app_id);
                    let w = &mut self.windows[i];

                    // Only before the window is first shown, so it does not
                    // jump, and not when the client asked for a mode itself.
                    if !w.placed && w.mode == Mode::Floating {
                        w.mode = saved;
                    }

                    w.remembered_mode = Some(w.mode);
                }
                Some(known) if known != w.mode && w.placed => {
                    // A window being dragged loose from its zone floats only
                    // until it is dropped; wait for where it ends up.
                    let dragged = self
                        .seats
                        .iter()
                        .any(|s| s.op.as_ref().is_some_and(|op| op.window() == w.id));

                    if !dragged {
                        let (app_id, mode) = (w.app_id.clone(), w.mode);
                        self.remembered.set(&app_id, mode);
                        self.windows[i].remembered_mode = Some(mode);
                    }
                }
                Some(_) => {}
            }
        }
    }

    /// Remember the mode of a window that is going away, so that with
    /// several windows of an application the one closed last decides.
    pub(super) fn remember_closed(&mut self, w: &Window) {
        if self.cfg.general.remember_windows && eligible(w) && w.placed {
            self.remembered.set(&w.app_id, w.mode);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_parse() {
        assert_eq!(parse_mode("maximized"), Some(Mode::Maximized));
        assert_eq!(
            parse_mode("top-left"),
            Some(Mode::Snapped(SnapZone::TopLeft))
        );
        assert_eq!(parse_mode("floating"), None);
    }
}
