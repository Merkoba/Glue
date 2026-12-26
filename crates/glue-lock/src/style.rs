//! The lock screen's stylesheet, generated from the configuration: the
//! colors and the text size of the panel.

use glue_common::config::{Color, Config};

fn alpha(c: Color, a: f64) -> String {
    format!("rgba({}, {}, {}, {a})", c.r, c.g, c.b)
}

const TEMPLATE: &str = r#"
window.glue-lock {
  background-color: @BG@;
  color: @FG@;
  font-size: @FONT@px;
}

/* The padlock in the middle of the ring, and the line under the ring. The
   ring itself is drawn by the program, in the colors of the panel. */
.lock-icon { opacity: 0.75; }
.lock-status {
  margin-top: 4px;
  font-size: @FONT_SMALL@px;
  opacity: 0.7;
  text-shadow: 0 1px 8px rgba(0, 0, 0, 0.35);
}
.lock-status.error { color: @ERROR@; opacity: 1; }

/* What is playing and the volume, in a card at the bottom. */
.lock-media {
  margin-bottom: 56px;
  padding: 18px 24px 12px 24px;
  border-radius: 18px;
  border: 1px solid @FG_10@;
  background-color: @BG_55@;
}
.lock-art { border-radius: 8px; }
.lock-track-title { font-weight: 600; }
.lock-track-artist { font-size: @FONT_SMALL@px; opacity: 0.65; }
.lock-transport { margin-top: 12px; }
window.glue-lock button.lock-button {
  background: none;
  box-shadow: none;
  border: none;
  outline: none;
  color: @FG@;
  min-width: 44px;
  min-height: 44px;
  padding: 0;
  border-radius: 999px;
  transition: background-color 120ms;
}
window.glue-lock button.lock-button:hover { background-color: @FG_10@; }
window.glue-lock button.lock-button:active { background-color: @FG_18@; }
window.glue-lock button.lock-button:disabled { opacity: 0.35; }
window.glue-lock button.lock-button.play {
  min-width: 52px;
  min-height: 52px;
  background-color: @FG_10@;
}
window.glue-lock button.lock-button.play:hover { background-color: @FG_18@; }
window.glue-lock button.lock-button.play:active { background-color: @FG_28@; }
window.glue-lock button.lock-button.small { min-width: 36px; min-height: 36px; }
.lock-volume { margin-top: 6px; }
.lock-volume-value {
  font-size: @FONT_SMALL@px;
  font-feature-settings: "tnum";
  opacity: 0.65;
}

/* The Sleep button, in the bottom right corner. */
window.glue-lock button.lock-sleep {
  margin: 24px;
  padding: 8px 18px;
  background: none;
  box-shadow: none;
  border: none;
  outline: none;
  color: @FG@;
  font-size: @FONT_SMALL@px;
  border-radius: 999px;
  opacity: 0.7;
  text-shadow: 0 1px 8px rgba(0, 0, 0, 0.35);
  transition: background-color 120ms, opacity 120ms;
}
window.glue-lock button.lock-sleep:hover { background-color: @FG_10@; opacity: 1; }
window.glue-lock button.lock-sleep:active { background-color: @FG_18@; }

/* A thin line with a round knob; the knob is taller than the line, so it
   is pulled back over it by its margin. */
window.glue-lock scale.lock-slider { padding: 12px 8px; min-height: 0; }
window.glue-lock scale.lock-slider trough {
  min-height: 4px;
  border: none;
  border-radius: 999px;
  background-color: @FG_18@;
  box-shadow: none;
  outline: none;
}
window.glue-lock scale.lock-slider highlight {
  min-height: 4px;
  border: none;
  border-radius: 999px;
  background-color: @FG@;
}
window.glue-lock scale.lock-slider slider {
  min-width: 14px;
  min-height: 14px;
  margin: -5px;
  border: none;
  border-radius: 999px;
  background-color: @FG@;
  box-shadow: none;
  outline: none;
}
window.glue-lock scale.lock-slider.muted highlight,
window.glue-lock scale.lock-slider.muted slider { background-color: @FG_45@; }
"#;

/// The stylesheet for a configuration.
pub fn css(cfg: &Config) -> String {
    let p = &cfg.panel;
    let font = p.font_size;

    let replacements = [
        ("@BG@", p.background.css()),
        ("@BG_55@", alpha(p.background, 0.55)),
        ("@FG@", p.foreground.css()),
        ("@FG_10@", alpha(p.foreground, 0.10)),
        ("@FG_18@", alpha(p.foreground, 0.18)),
        ("@FG_28@", alpha(p.foreground, 0.28)),
        ("@FG_45@", alpha(p.foreground, 0.45)),
        ("@ERROR@", "#ff7b72".to_string()),
        ("@FONT_SMALL@", (font * 7 / 8).to_string()),
        ("@FONT@", font.to_string()),
    ];

    let mut css = TEMPLATE.to_string();

    for (token, value) in replacements {
        css = css.replace(token, &value);
    }

    css
}
