//! The window's stylesheet, generated from the configuration: the colors
//! and the text size of the panel, like the calendar and the lock screen.

use glue_common::config::{Color, Config};

fn alpha(c: Color, a: f64) -> String {
    format!("rgba({}, {}, {}, {a})", c.r, c.g, c.b)
}

/// Blend towards white to get a slightly raised surface.
fn raised(c: Color) -> String {
    let lift = |v: u8| v as u32 + (255 - v as u32) * 5 / 100;
    format!("rgb({}, {}, {})", lift(c.r), lift(c.g), lift(c.b))
}

const TEMPLATE: &str = r#"
window.glue-settings {
  background-color: @BG@;
  color: @FG@;
  font-size: @FONT@px;
}

/* The pages, on the left */
.sidebar {
  background-color: @RAISED@;
  border-right: 1px solid @FG_12@;
  padding: 14px 10px;
  min-width: 230px;
}
.sidebar entry { margin-bottom: 10px; }
.sidebar list { background: none; }
.sidebar row { padding: 9px 12px; border-radius: 8px; color: @FG@; }
.sidebar row:hover { background-color: @FG_10@; }
.sidebar row:selected { background-color: @ACCENT_30@; }

/* A page: groups of settings, each group on a card */
.page { padding: 24px 30px 30px 30px; }
.page-title { font-size: @FONT_BIG@px; font-weight: bold; margin-bottom: 4px; }
.group { margin-top: 18px; }
.group-title { font-weight: bold; opacity: 0.85; margin-bottom: 6px; }
.group-note { opacity: 0.6; font-size: @FONT_SMALL@px; margin-bottom: 8px; }
.group-button { margin-top: 10px; }
.card {
  background-color: @RAISED@;
  border: 1px solid @FG_12@;
  border-radius: 10px;
}
.setting { padding: 10px 14px; min-height: 38px; }
.setting + .setting { border-top: 1px solid @FG_12@; }
.setting-hint { opacity: 0.6; font-size: @FONT_SMALL@px; }
.lines-frame { border: 1px solid @FG_18@; border-radius: 6px; }
textview.lines { padding: 6px 8px; }

/* Key bindings */
.binding-add { padding: 10px; margin-bottom: 10px; }
.binding-filter { margin-bottom: 10px; }
/* The margin is on what the line shows, so that an empty one takes no room. */
.binding-status > * { margin: 0 4px 10px 4px; }
.binding-status label { color: #ffb86b; }
.binding-status button label { color: @FG@; }
.binding { padding: 6px 10px; }
.binding-keys { font-family: monospace; min-width: 230px; }
.binding-off { opacity: 0.5; }

/* Displays */
.display { margin-top: 18px; }
.display-name { font-weight: bold; }
.display-status { opacity: 0.6; margin-top: 18px; }
.brightness-problem { color: #ffb86b; font-size: @FONT_SMALL@px; margin: 6px 4px 0 4px; }
.trial-bar {
  background-color: @ACCENT_30@;
  border-radius: 10px;
  padding: 8px 14px;
  margin-top: 12px;
}

/* What the store has to say */
.problem { background-color: rgba(255, 123, 114, 0.15); color: #ff7b72; padding: 10px 16px; }
.restart-bar { background-color: @ACCENT_30@; padding: 8px 16px; }
"#;

/// The stylesheet for a configuration.
pub fn css(cfg: &Config) -> String {
    let p = &cfg.panel;
    let font = p.font_size;

    let replacements = [
        ("@BG@", p.background.css()),
        ("@FG@", p.foreground.css()),
        ("@ACCENT_30@", alpha(p.accent, 0.30)),
        ("@FG_10@", alpha(p.foreground, 0.10)),
        ("@FG_12@", alpha(p.foreground, 0.12)),
        ("@FG_18@", alpha(p.foreground, 0.18)),
        ("@RAISED@", raised(p.background)),
        ("@FONT_BIG@", (font * 3 / 2).to_string()),
        ("@FONT_SMALL@", (font * 7 / 8).to_string()),
        ("@FONT@", font.to_string()),
    ];

    let mut css = TEMPLATE.to_string();

    for (token, value) in replacements {
        css = css.replace(token, &value);
    }

    css
}
