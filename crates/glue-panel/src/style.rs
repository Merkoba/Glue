//! The panel's stylesheet, generated from the configuration.

use glue_common::config::{Color, Config};

fn alpha(c: Color, a: f64) -> String {
    format!("rgba({}, {}, {}, {a})", c.r, c.g, c.b)
}

/// Blend towards white to get a slightly raised surface for popups.
fn raised(c: Color) -> String {
    let lift = |v: u8| v as u32 + (255 - v as u32) * 5 / 100;
    format!("rgb({}, {}, {})", lift(c.r), lift(c.g), lift(c.b))
}

const TEMPLATE: &str = r#"
window.glue-panel {
  background-color: @BG@;
  color: @FG@;
  font-size: @FONT@px;
  border-top: 1px solid @FG_08@;
}
window.glue-panel button {
  background: none;
  box-shadow: none;
  border: none;
  outline-offset: -2px;
  color: @FG@;
  transition: none;
}
button.task, button.indicator, button.tray-item { min-height: 0; min-width: 0; }
tooltip, tooltip label { font-size: @FONT@px; }

/* Taskbar */
/* The button fills the whole panel height with no gaps between items, so
   the screen corner and edges are clickable; the square highlight is the
   inner body. */
button.task { padding: 0; margin: 0; border-radius: 0; }
button.task, button.task:hover, button.task:active, button.task:checked { background: none; }
.task-body { margin: 4px 2px; border-radius: 0; }
button.task:first-child { min-width: @ITEM_FIRST@px; }
button.task:first-child .task-body { margin-left: 6px; }
button.task:hover .task-body { background-color: @FG_08@; }
button.task.active .task-body { background-color: @ACCENT_22@; }
button.task.active:hover .task-body { background-color: @ACCENT_30@; }
button.task.dragging .task-body { background-color: @ACCENT_22@; }
button.task.dragging image.task-icon { opacity: 0.6; }
.task-line { min-height: 3px; min-width: 0; border-radius: 2px; margin-bottom: 1px; }
button.task.running .task-line { min-width: 12px; background-color: @FG_35@; }
button.task.active .task-line { min-width: 30px; background-color: @ACCENT@; }
.playing-badge {
  color: @ACCENT@;
  background-color: @BG@;
  border-radius: 999px;
  padding: 3px;
  margin: 2px 8px 0 0;
}

/* Right side */
/* As on the taskbar, the buttons fill the whole panel height with no gaps
   between them, so they work with the pointer on the screen edge; the
   highlight is the inner body. */
button.indicator, button.tray-item { padding: 0; margin: 0; border-radius: 0; }
button.indicator, button.indicator:hover, button.indicator:active, button.indicator:checked,
button.tray-item, button.tray-item:hover, button.tray-item:active, button.tray-item:checked { background: none; }
button.indicator { font-weight: 500; }
.indicator-body { padding: 0 8px; margin: 7px 2px; border-radius: 9px; }
.tray-body { padding: 0 9px; margin: 7px 0; border-radius: 9px; }
button.indicator:hover .indicator-body, button.tray-item:hover .tray-body { background-color: @FG_08@; }
button.indicator.muted label { opacity: 0.55; }
button.indicator.warning { color: #ffb454; }
.tray { margin: 0 4px; }
/* System monitors; tabular digits keep the numbers from shifting. */
.monitor { padding: 0 7px; font-weight: 500; }
.monitor-name { opacity: 0.6; }
.monitor-value { font-feature-settings: "tnum"; }
/* Battery: the colors of the low and the critical warning. */
.battery.low { color: #ffb454; }
.battery.critical { color: #ff7b72; }

/* Popups */
/* The theme clips the background to the padding box, which leaves the
   translucent border over whatever is behind the popup: against a screen
   edge that reads as a pixel of gap. The background goes under the border. */
popover.glue-menu, popover.glue-applet { font-size: @FONT@px; }
popover.glue-menu > contents, popover.glue-applet > contents {
  background-color: @RAISED@;
  background-clip: border-box;
  color: @FG@;
  border-radius: 12px;
  border: 1px solid @FG_12@;
  padding: 6px;
  box-shadow: 0 8px 28px rgba(0, 0, 0, 0.55);
}
popover.glue-applet > contents { padding: 16px; }
popover.glue-menu button, popover.glue-applet button.flat {
  background: none;
  box-shadow: none;
  border: none;
  color: @FG@;
  font-weight: normal;
}
button.menu-item { padding: 10px 16px 10px 14px; border-radius: 8px; }
button.menu-item:hover, .media-button:hover, .workspace-button:hover, .snap-button:hover { background-color: @FG_10@; }
button.menu-item:disabled { opacity: 0.45; }
.menu-header { padding: 10px 14px 4px 14px; font-weight: bold; }
popover.glue-menu separator, popover.glue-applet separator {
  margin: 5px 8px;
  min-height: 1px;
  background-color: @FG_12@;
}
.media-row { padding: 2px 8px 6px 8px; }
popover.glue-menu button.media-button { min-width: 56px; min-height: 46px; padding: 0; border-radius: 8px; }
.media-volume { padding: 0 16px 8px 16px; }
popover.glue-menu scale trough { background-color: @FG_12@; }
popover.glue-menu scale highlight { background-color: @ACCENT@; }
.workspace-row { padding: 4px 8px 4px 14px; }
popover.glue-menu button.workspace-button { min-width: 42px; min-height: 40px; padding: 0; border-radius: 8px; }
popover.glue-menu button.workspace-button.current { background-color: @ACCENT_30@; opacity: 1; }
.snap-grid { padding: 4px 14px 10px 14px; }
popover.glue-menu button.snap-button { min-width: 64px; min-height: 46px; padding: 0; border-radius: 8px; }
popover.glue-menu button.snap-button.current { background-color: @ACCENT_30@; }

.applet-title { font-size: @FONT_BIG@px; font-weight: bold; }
button.applet-row { padding: 11px 12px; border-radius: 8px; }
.strong { font-weight: bold; }
.row-status { opacity: 0.6; font-size: @FONT_SMALL@px; }
popover.glue-applet button.row-extra { min-width: 44px; min-height: 44px; padding: 0; border-radius: 8px; opacity: 0.75; }
/* What the pointer is over lights up, and darkens while pressed. These name
   the popup so that they outweigh the reset of flat buttons above. */
popover.glue-applet button.applet-row,
popover.glue-applet button.row-extra,
popover.glue-applet button.clock-now,
popover.glue-applet button.notify-close {
  transition: background-color 120ms ease-out, opacity 120ms ease-out, color 120ms ease-out;
}
popover.glue-applet button.applet-row:hover,
popover.glue-applet button.row-extra:hover,
popover.glue-applet button.clock-now:hover,
popover.glue-applet button.notify-close:hover { background-color: @FG_10@; opacity: 1; }
popover.glue-applet button.applet-row:active,
popover.glue-applet button.row-extra:active,
popover.glue-applet button.clock-now:active,
popover.glue-applet button.notify-close:active { background-color: @FG_18@; }
popover.glue-applet button.row-extra.danger:hover { background-color: rgba(255, 123, 114, 0.16); color: #ff7b72; }
popover.glue-applet button.row-extra.danger:active { background-color: rgba(255, 123, 114, 0.30); }
/* What a click on the row does, as a pill that takes the place of the
   status text while the pointer is over the row. */
.row-status, .row-action { transition: opacity 120ms ease-out, background-color 120ms ease-out; }
.row-action {
  opacity: 0;
  padding: 3px 12px;
  border-radius: 999px;
  background-color: @ACCENT_30@;
  font-size: @FONT_SMALL@px;
  font-weight: 500;
}
button.applet-row.has-action:hover .row-status { opacity: 0; }
button.applet-row:hover .row-action { opacity: 1; }
button.applet-row:active .row-action { background-color: @ACCENT@; }
.applet-note { opacity: 0.65; padding: 6px 4px; }
.applet-error { color: #ff7b72; padding: 6px 4px; }

/* Main menu; tabular digits keep it from changing width every second. */
.clock-time { font-size: @FONT_HUGE@px; font-weight: bold; font-feature-settings: "tnum"; padding: 0 12px; }
.clock-date { opacity: 0.75; padding: 0 12px 2px 12px; }
.more-head { margin-bottom: 4px; }
/* The icons beside the date and time: a little smaller than other row
   buttons, for two rows of them to be about as high as the date and time. */
popover.glue-applet button.more-corner { min-width: 38px; min-height: 38px; }
/* The margin sets the date and time apart from the icons on either side, a
   little further than the icons are from each other. */
button.clock-now { padding: 6px 4px; margin: 0 8px; border-radius: 8px; }
/* The way out, at the bottom of the main menu: "Exit", filled in red so
   that it reads as a button, and the ways out it turns into, which only go
   red under the pointer. Those are kept narrow, for the five of them to fit
   the width of the popup. These name the popup so that they outweigh the
   reset of flat buttons above. */
.exit-row { margin-top: 8px; }
popover.glue-applet button.exit-toggle,
popover.glue-applet button.exit-option {
  border-radius: 8px;
  transition: background-color 120ms ease-out, color 120ms ease-out;
}
popover.glue-applet button.exit-toggle {
  padding: 9px 8px;
  font-weight: bold;
  font-size: @FONT_MID@px;
  color: #ff7b72;
  background-color: rgba(255, 123, 114, 0.14);
}
popover.glue-applet button.exit-option { padding: 10px 2px; min-width: 0; font-size: @FONT@px; font-weight: 500; }
popover.glue-applet button.exit-option:hover { color: #ff7b72; background-color: rgba(255, 123, 114, 0.16); }
popover.glue-applet button.exit-toggle:hover { background-color: rgba(255, 123, 114, 0.26); }
popover.glue-applet button.exit-toggle:active,
popover.glue-applet button.exit-option:active { background-color: rgba(255, 123, 114, 0.38); }

/* Notifications: the popups, and the history in the main menu */
window.glue-notify { background: transparent; font-size: @FONT@px; color: @FG@; }
window.glue-notify button {
  background: none;
  box-shadow: none;
  border: none;
  color: @FG@;
  font-weight: normal;
  transition: none;
}
.notify-card {
  background-color: @RAISED@;
  border-radius: 12px;
  border: 1px solid @FG_12@;
  padding: 8px;
}
.notify-card.critical { border-color: #ff7b72; }
button.notify-main { padding: 6px; border-radius: 8px; }
button.notify-main:hover, button.notify-close:hover { background-color: @FG_10@; }
window.glue-notify button.notify-close, popover.glue-applet button.notify-close {
  min-width: 32px;
  min-height: 32px;
  padding: 0;
  border-radius: 8px;
  opacity: 0.75;
}
window.glue-notify button.notify-action {
  padding: 8px 12px;
  border-radius: 8px;
  background-color: @FG_08@;
}
window.glue-notify button.notify-action:hover { background-color: @ACCENT_30@; }
.notify-app { opacity: 0.6; font-size: @FONT_SMALL@px; }
.notify-summary { font-weight: bold; }
.notify-body { opacity: 0.85; }
.notify-history { margin-top: 8px; }
.notify-row { padding: 0 4px 0 0; border-radius: 8px; }
.notify-row:hover { background-color: @FG_08@; }
/* The whole entry is the button; the row does the highlighting. */
popover.glue-applet .notify-row button.notify-main,
popover.glue-applet .notify-row button.notify-main:hover { padding: 8px 4px 8px 8px; background: none; }
popover.glue-applet .notify-row button.notify-close { margin: 8px 0; }

/* What the menu of a window hangs on when a title bar asks for it */
/* Painted, if too faintly to see: like the picker's backdrop, which is the
   surface known to get the clicks that land on it. */
window.glue-window-menu { background-color: rgba(0, 0, 0, 0.01); }

/* Desktop: the button in its corner that chooses a wallpaper. Its own
   colors, not the panel's: it sits on whatever the wallpaper is. */
button.desktop-pick {
  min-width: 36px;
  min-height: 36px;
  padding: 0;
  margin: 14px;
  border: none;
  border-radius: 999px;
  box-shadow: none;
  background: rgba(0, 0, 0, 0.45);
  color: #ffffff;
  opacity: 0.3;
  transition: opacity 150ms;
}
button.desktop-pick:hover, button.desktop-pick:active { opacity: 0.9; }

/* Workspace switch indicator */
window.glue-osd { background: transparent; }
.osd-box {
  background-color: @RAISED@;
  border-radius: 12px;
  border: 1px solid @FG_12@;
  padding: 9px;
}
.osd-cell {
  min-width: 48px;
  min-height: 48px;
  margin: 0 3px;
  border-radius: 8px;
  font-size: @FONT_LARGE@px;
  font-weight: bold;
  color: @FG_35@;
}
.osd-cell.current { background-color: @ACCENT@; color: @FG@; }

/* Window switcher (Alt+Tab) */
window.glue-switcher { background: transparent; font-size: @FONT@px; color: @FG@; }
.switcher-box {
  background-color: @RAISED@;
  border-radius: 16px;
  border: 1px solid @FG_12@;
  padding: 10px;
}
.switcher-cell { padding: 14px 10px 10px 10px; border-radius: 10px; }
.switcher-cell.current { background-color: @ACCENT_30@; }

/* Pickers (application launcher, clipboard history): a dimmed backdrop over
   the monitor with the box on it */
window.glue-picker { background-color: rgba(0, 0, 0, 0.38); font-size: @FONT@px; color: @FG@; }
.picker-box {
  background-color: @RAISED@;
  border-radius: 16px;
  border: 1px solid @FG_12@;
  box-shadow: 0 0 0 1px rgba(0, 0, 0, 0.35), 0 24px 70px rgba(0, 0, 0, 0.6);
}
.picker-search { padding: 18px 22px; }
.picker-search image { color: @FG_35@; }
entry.picker-entry {
  background: none;
  border: none;
  box-shadow: none;
  outline: none;
  min-height: 0;
  padding: 0;
  color: @FG@;
  caret-color: @ACCENT@;
  font-size: @FONT_LARGE@px;
}
entry.picker-entry placeholder { color: @FG_35@; }
entry.picker-entry selection { background-color: @ACCENT_30@; color: @FG@; }
.picker-box separator { min-height: 1px; margin: 0; background-color: @FG_08@; }
.picker-box scrolledwindow, listview.picker-list { background: none; color: @FG@; }
/* The row itself is bare; the highlight is the box inside it, which leaves
   a gap between two rows. */
listview.picker-list > row,
listview.picker-list > row:hover,
listview.picker-list > row:active,
listview.picker-list > row:selected {
  padding: 0;
  margin: 0;
  background: none;
  box-shadow: none;
  outline: none;
  color: @FG@;
}
.picker-row { padding: 0 14px; border-radius: 10px; }
listview.picker-list > row:hover > .picker-row { background-color: @FG_08@; }
listview.picker-list > row:selected > .picker-row { background-color: @ACCENT_22@; }
listview.picker-list > row:selected:hover > .picker-row { background-color: @ACCENT_30@; }
.launcher-name { font-weight: 500; }
.launcher-about { opacity: 0.5; }
.picker-hint { opacity: 0; font-size: @FONT_SMALL@px; }
listview.picker-list > row:selected .picker-hint { opacity: 0.5; }
.picker-empty { opacity: 0.55; padding: 26px; }
.picker-footer { opacity: 0.45; padding: 10px 22px; font-size: @FONT_SMALL@px; }
.clip-text, .clip-title { font-size: @FONT_BIG@px; }
.clip-title { opacity: 0.5; }
/* The mark of a row is drawn in the color of its kind */
.clip-mark.clip-line { color: #57c785; }
.clip-mark.clip-lines { color: #ef6b73; }
.clip-mark.clip-link { color: @ACCENT@; }
.clip-about { opacity: 0.5; }

/* Password prompt */
window.glue-dialog { background: transparent; font-size: @FONT@px; color: @FG@; }
.dialog-box {
  background-color: @RAISED@;
  border-radius: 12px;
  border: 1px solid @FG_12@;
  padding: 18px;
}
.dialog-box entry, .dialog-box button { min-height: 44px; font-size: @FONT@px; }
.dialog-box button { padding: 0 20px; border-radius: 8px; }

/* About: a card over the dimmed monitor, with a glow in the accent color
   that slowly comes and goes while it is up. The glow is a layer of its own
   behind the card, and only its opacity is animated: a shadow whose size
   changes has to be blurred anew on every frame, which did not stay smooth. */
@keyframes about-in { from { opacity: 0; } to { opacity: 1; } }
@keyframes about-glow { from { opacity: 0; } 50% { opacity: 1; } to { opacity: 0; } }
window.glue-about { background-color: rgba(0, 0, 0, 0.55); font-size: @FONT@px; color: @FG@; animation: about-in 220ms ease-out; }
.about-box {
  background-color: @RAISED@;
  border-radius: 18px;
  border: 1px solid @FG_12@;
  box-shadow: 0 0 0 1px rgba(0, 0, 0, 0.35), 0 24px 70px rgba(0, 0, 0, 0.6), 0 0 50px @ACCENT_22@;
}
.about-glow {
  border-radius: 18px;
  box-shadow: 0 0 110px @ACCENT_30@;
  animation: about-glow 6s ease-in-out infinite;
}
/* The lower edge of the picture melts into the card. */
.about-fade { background-image: linear-gradient(to bottom, transparent, @RAISED@); }
.about-title { padding: 0 22px 14px 22px; }
.about-name { font-size: @FONT_HUGE@px; font-weight: 800; letter-spacing: 2px; }
.about-tagline { opacity: 0.8; }
.about-chip {
  padding: 5px 14px;
  border-radius: 999px;
  background-color: @ACCENT_30@;
  border: 1px solid @ACCENT@;
  font-weight: bold;
  font-feature-settings: "tnum";
}
button.about-close {
  min-width: 34px;
  min-height: 34px;
  margin: 12px;
  padding: 0;
  border-radius: 999px;
  border: 1px solid @FG_18@;
  background: rgba(0, 0, 0, 0.5);
  color: @FG@;
  box-shadow: none;
}
button.about-close:hover { background: rgba(0, 0, 0, 0.75); }
.about-line { min-height: 2px; background-image: linear-gradient(to right, transparent, @ACCENT@, transparent); }
.about-body { padding: 18px 22px 20px 22px; }
.about-tile { padding: 14px 10px; border-radius: 12px; background-color: @FG_08@; border: 1px solid @FG_08@; }
.about-tile-value { font-size: @FONT_LARGE@px; font-weight: bold; font-feature-settings: "tnum"; color: @ACCENT@; }
.about-tile-name, .about-key { opacity: 0.6; font-size: @FONT_SMALL@px; }
.about-heading { font-size: @FONT_SMALL@px; font-weight: bold; letter-spacing: 2px; color: @ACCENT@; }
.about-parts { opacity: 0.45; font-size: @FONT_SMALL@px; }
.about-body button { min-height: 40px; padding: 0 18px; border-radius: 8px; }
"#;

pub fn css(cfg: &Config) -> String {
    let panel = &cfg.panel;
    let fg = panel.foreground;
    let accent = panel.accent;

    TEMPLATE
        .replace("@BG@", &panel.background.css())
        .replace("@RAISED@", &raised(panel.background))
        .replace("@FG_08@", &alpha(fg, 0.08))
        .replace("@FG_10@", &alpha(fg, 0.10))
        .replace("@FG_12@", &alpha(fg, 0.12))
        .replace("@FG_18@", &alpha(fg, 0.18))
        .replace("@FG_35@", &alpha(fg, 0.35))
        .replace("@FG@", &fg.css())
        .replace("@ACCENT_22@", &alpha(accent, 0.22))
        .replace("@ACCENT_30@", &alpha(accent, 0.30))
        .replace("@ACCENT@", &accent.css())
        .replace("@FONT_HUGE@", &(panel.font_size * 2).to_string())
        .replace("@FONT_LARGE@", &(panel.font_size * 3 / 2).to_string())
        .replace("@FONT_BIG@", &(panel.font_size + 3).to_string())
        .replace("@FONT_MID@", &(panel.font_size + 1).to_string())
        .replace("@FONT_SMALL@", &(panel.font_size - 2).max(8).to_string())
        .replace("@FONT@", &panel.font_size.to_string())
        .replace("@ITEM_FIRST@", &(panel.item_width + 4).to_string())
}
