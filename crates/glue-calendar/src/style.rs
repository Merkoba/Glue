//! The calendar's stylesheet, generated from the configuration: the colors
//! and the text size of the panel around the light sheets of the months.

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
window.glue-calendar {
  background-color: @BG@;
  color: @FG@;
  font-size: @FONT@px;
}
window.glue-calendar button {
  background: none;
  box-shadow: none;
  border: none;
  outline: none;
  color: @FG@;
  font-weight: normal;
  min-height: 0;
  min-width: 0;
  transition: none;
}
.cal-root { padding: 28px 30px; }

/* Above the month */
.cal-side { margin-left: 26px; }

/* Above each half; the same height on both, so that what is under them
   starts on one line. */
.cal-bar { min-height: 48px; margin-bottom: 14px; }
.cal-title { font-size: @FONT_BIG@px; font-weight: bold; padding-left: 4px; }
window.glue-calendar button.cal-nav { padding: 8px 16px; border-radius: 10px; }
window.glue-calendar button.cal-nav.cal-today {
  border: 1px solid @FG_18@;
  border-radius: 999px;
  padding: 0 18px;
  margin: 7px 10px 7px 0;
}
window.glue-calendar button.cal-nav.cal-arrow {
  font-size: @FONT_ARROW@px;
  min-width: 46px;
  min-height: 46px;
  padding: 0 4px;
}
window.glue-calendar button.cal-nav:hover { background-color: @FG_10@; }
window.glue-calendar button.cal-nav:active { background-color: @FG_18@; }

/* Months: light sheets on the dark window, with the names of the weekdays
   on a band across the top. Tabular digits keep the columns straight. */
.month {
  background-color: @PAPER@;
  color: @INK@;
  border-radius: 10px;
  font-size: @FONT_DAY@px;
  font-feature-settings: "tnum";
}
.month.small { font-size: @FONT@px; }
.small-months { margin-top: 22px; }
.month-title { opacity: 0.8; padding: 4px 0 8px 0; }
.weekday-name {
  background-color: @BAND@;
  color: @INK_60@;
  padding: 10px 0;
  font-size: @FONT@px;
  font-weight: 600;
}
.month.small .weekday-name { padding: 6px 0; font-size: @FONT_SMALL@px; }
.weekday-name.weekend { color: @WEEKEND@; }
.week-number { color: @INK_45@; font-size: @FONT_SMALL@px; }
window.glue-calendar button.day {
  color: @INK@;
  padding: 6px 0;
  margin: 3px;
  border-radius: 8px;
}
.month.small button.day { padding: 2px 0; margin: 1px; }
window.glue-calendar button.day.weekend { color: @WEEKEND@; }
window.glue-calendar button.day.other-month { opacity: 0.3; }
window.glue-calendar button.day:hover { background-color: @INK_08@; }
window.glue-calendar button.day.today { box-shadow: inset 0 0 0 2px @ACCENT@; font-weight: bold; }
window.glue-calendar button.day.selected { background-color: @ACCENT_30@; opacity: 1; }
/* A day with a note has a dot under its number. */
window.glue-calendar button.day.noted {
  background-image: radial-gradient(circle, @ACCENT@ 0, @ACCENT@ 2.5px, transparent 3px);
  background-repeat: no-repeat;
  background-size: 8px 8px;
  background-position: 50% 92%;
  font-weight: bold;
}

/* What there is to know about the day */
.info {
  background-color: @RAISED@;
  border: 1px solid @FG_12@;
  border-radius: 10px;
  padding: 18px 20px;
  margin-bottom: 20px;
}
.info-name { opacity: 0.6; }
.info-value { font-feature-settings: "tnum"; }
.moon-disc { color: #ece8d8; }

/* Notes */
.notes-bar { padding: 0 4px 8px 4px; }
.notes-title { font-weight: bold; }
.notes-hint { opacity: 0.5; font-size: @FONT_SMALL@px; }
.notes-frame { border-radius: 10px; border: 1px solid @FG_12@; background-color: @RAISED@; }
textview.notes, textview.notes text { background: none; color: @FG@; }
textview.notes { padding: 14px 16px; }
.cal-error { color: #ff7b72; padding: 8px 4px 0 4px; }
"#;

/// The stylesheet for a configuration.
pub fn css(cfg: &Config) -> String {
    let p = &cfg.panel;
    let font = p.font_size;

    let replacements = [
        ("@BG@", p.background.css()),
        ("@FG@", p.foreground.css()),
        ("@ACCENT@", p.accent.css()),
        ("@ACCENT_30@", alpha(p.accent, 0.30)),
        ("@FG_10@", alpha(p.foreground, 0.10)),
        ("@FG_12@", alpha(p.foreground, 0.12)),
        ("@FG_18@", alpha(p.foreground, 0.18)),
        ("@RAISED@", raised(p.background)),
        // The sheets of the months have colors of their own: they stay
        // light whatever the panel's colors are.
        ("@PAPER@", "#f3f4f6".to_string()),
        ("@INK_08@", "rgba(32, 35, 42, 0.08)".to_string()),
        ("@INK_45@", "rgba(32, 35, 42, 0.45)".to_string()),
        ("@INK_60@", "rgba(32, 35, 42, 0.60)".to_string()),
        ("@INK@", "#20232a".to_string()),
        ("@BAND@", "#e1e4ea".to_string()),
        ("@WEEKEND@", "#16824a".to_string()),
        ("@FONT_ARROW@", (font * 2).to_string()),
        ("@FONT_DAY@", (font * 5 / 4).to_string()),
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
