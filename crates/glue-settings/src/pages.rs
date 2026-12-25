//! What the window shows: the pages, their groups and the settings in them,
//! each with the config key it edits and the kind of control it gets.

use crate::store::{Store, Value};

/// Values a setting chooses from, each with the text shown for it.
pub type Options = &'static [(&'static str, &'static str)];

/// The control of a setting.
pub enum Kind {
    Switch,
    /// A whole number in a range.
    Number {
        min: i64,
        max: i64,
        step: i64,
    },
    /// A number with decimals in a range.
    Slider {
        min: f64,
        max: f64,
    },
    /// One of several values.
    Choice(Options),
    Text,
    /// A list written on one line, with commas between its entries.
    Words,
    /// A list with one entry per line.
    Lines,
    /// Any of several values.
    Flags(Options),
    Color {
        alpha: bool,
    },
    /// An image file.
    File,
}

pub struct Setting {
    pub section: &'static str,
    pub key: String,
    pub label: String,
    pub hint: String,
    pub kind: Kind,
}

/// Settings under one heading.
pub struct Group {
    pub title: &'static str,
    /// Said under the heading, when there is something to say.
    pub note: &'static str,
    pub settings: Vec<Setting>,
    /// A button under the settings: its text and the command it runs.
    pub button: Option<(&'static str, &'static str)>,
}

pub enum Body {
    Groups(Vec<Group>),
    /// The key bindings (bindings.rs).
    Bindings,
    /// The monitors (displays.rs).
    Displays,
    /// About the program and its file (window.rs).
    About,
}

pub struct Page {
    /// Names the page on the command line.
    pub id: &'static str,
    pub title: &'static str,
    pub body: Body,
}

const MODIFIERS: Options = &[
    ("Super", "Super"),
    ("Alt", "Alt"),
    ("Ctrl", "Ctrl"),
    ("Shift", "Shift"),
];

const CORNERS: Options = &[
    ("top-left", "Top left"),
    ("top-right", "Top right"),
    ("bottom-left", "Bottom left"),
    ("bottom-right", "Bottom right"),
];

const WALLPAPER_MODES: Options = &[
    ("fill", "Fill (crop what does not fit)"),
    ("fit", "Fit (whole image, with bars)"),
    ("stretch", "Stretch"),
];

const WEEKDAYS: Options = &[
    ("monday", "Mon"),
    ("tuesday", "Tue"),
    ("wednesday", "Wed"),
    ("thursday", "Thu"),
    ("friday", "Fri"),
    ("saturday", "Sat"),
    ("sunday", "Sun"),
];

const FIRST_DAYS: Options = &[
    ("monday", "Monday"),
    ("tuesday", "Tuesday"),
    ("wednesday", "Wednesday"),
    ("thursday", "Thursday"),
    ("friday", "Friday"),
    ("saturday", "Saturday"),
    ("sunday", "Sunday"),
];

const HEMISPHERES: Options = &[("north", "North"), ("south", "South")];

/// Said on the groups glue-panel reads once.
const PANEL_NOTE: &str = "Shown after the panel restarts.";

fn setting(section: &'static str, key: &str, label: &str, hint: &str, kind: Kind) -> Setting {
    Setting {
        section,
        key: key.to_string(),
        label: label.to_string(),
        hint: hint.to_string(),
        kind,
    }
}

fn number(min: i64, max: i64) -> Kind {
    Kind::Number { min, max, step: 1 }
}

fn group(title: &'static str, note: &'static str, settings: Vec<Setting>) -> Group {
    Group {
        title,
        note,
        settings,
        button: None,
    }
}

fn general() -> Vec<Group> {
    vec![
        group(
            "Workspaces",
            "",
            vec![
                setting(
                    "general",
                    "workspaces",
                    "Workspaces",
                    "On every monitor; each monitor switches on its own.",
                    number(1, 32),
                ),
                setting(
                    "general",
                    "wrap_workspaces",
                    "Wrap around",
                    "Going past the last workspace leads to the first, and back.",
                    Kind::Switch,
                ),
            ],
        ),
        group(
            "Windows",
            "",
            vec![setting(
                "general",
                "remember_windows",
                "Remember how windows were left",
                "New windows open maximized or snapped when the last one of the application was.",
                Kind::Switch,
            )],
        ),
        group(
            "Session",
            "",
            vec![
                setting(
                    "general",
                    "autostart",
                    "Start with the session",
                    "Commands run once when the session starts, one per line.",
                    Kind::Lines,
                ),
                setting(
                    "general",
                    "cursor_theme",
                    "Cursor theme",
                    "Empty leaves the compositor's own.",
                    Kind::Text,
                ),
                setting("general", "cursor_size", "Cursor size", "", number(8, 256)),
            ],
        ),
    ]
}

fn appearance() -> Vec<Group> {
    vec![
        group(
            "Borders",
            "",
            vec![
                setting(
                    "appearance",
                    "border_width",
                    "Border width",
                    "Pixels around a window; 0 for none.",
                    number(0, 64),
                ),
                setting(
                    "appearance",
                    "border_focused",
                    "Focused window",
                    "",
                    Kind::Color { alpha: true },
                ),
                setting(
                    "appearance",
                    "border_unfocused",
                    "Other windows",
                    "",
                    Kind::Color { alpha: true },
                ),
                setting(
                    "appearance",
                    "gap",
                    "Gap",
                    "Empty pixels around snapped windows.",
                    number(0, 256),
                ),
            ],
        ),
        group(
            "Title bars",
            "For the windows that do not draw their own.",
            vec![
                setting(
                    "appearance",
                    "titlebar_height",
                    "Height",
                    "In pixels, from 16; 0 turns title bars off.",
                    number(0, 96),
                ),
                setting(
                    "appearance",
                    "titlebar_font",
                    "Font",
                    "A font name, with a size or not: \"Inter\", \"Noto Sans Bold 11\".",
                    Kind::Text,
                ),
                setting(
                    "appearance",
                    "titlebar_background",
                    "Background",
                    "",
                    Kind::Color { alpha: true },
                ),
                setting(
                    "appearance",
                    "titlebar_foreground",
                    "Text",
                    "",
                    Kind::Color { alpha: true },
                ),
            ],
        ),
    ]
}

fn windows() -> Vec<Group> {
    vec![
        group(
            "Snapping",
            "",
            vec![
                setting(
                    "snap",
                    "edge_threshold",
                    "Edge distance",
                    "Dragging a window with the pointer this close to a screen edge snaps it there.",
                    number(1, 400),
                ),
                setting(
                    "snap",
                    "corner_size",
                    "Corner size",
                    "At an edge and this close to a corner, a window snaps to the quarter.",
                    number(1, 2000),
                ),
                setting(
                    "snap",
                    "top_maximizes",
                    "Top edge maximizes",
                    "Off, the top edge gives the top half.",
                    Kind::Switch,
                ),
                setting(
                    "snap",
                    "magnet",
                    "Sticky edges",
                    "Window edges stick to the screen edges and the panel from this many pixels; 0 for never.",
                    number(0, 200),
                ),
                setting(
                    "snap",
                    "preview_color",
                    "Preview color",
                    "Fills the place a dragged window would snap to.",
                    Kind::Color { alpha: true },
                ),
            ],
        ),
        group(
            "Moving and resizing",
            "",
            vec![setting(
                "mouse",
                "modifier",
                "Modifier key",
                "Held, the left button moves a window and the right button resizes it.",
                Kind::Choice(MODIFIERS),
            )],
        ),
    ]
}

fn input() -> Vec<Group> {
    vec![
        group(
            "Keyboard layouts",
            "",
            vec![
                setting(
                    "keyboard",
                    "layouts",
                    "Layouts",
                    "XKB layout names with commas between them: us, latam, de.",
                    Kind::Words,
                ),
                setting(
                    "keyboard",
                    "labels",
                    "Labels",
                    "What the panel shows for each layout, in the same order.",
                    Kind::Words,
                ),
                setting(
                    "keyboard",
                    "variants",
                    "Variants",
                    "One per layout, in the same order.",
                    Kind::Words,
                ),
                setting(
                    "keyboard",
                    "options",
                    "Options",
                    "XKB options, such as caps:escape.",
                    Kind::Text,
                ),
                setting("keyboard", "model", "Model", "", Kind::Text),
            ],
        ),
        group(
            "Typing",
            "",
            vec![
                setting(
                    "keyboard",
                    "repeat_rate",
                    "Repeat rate",
                    "Keys per second while a key is held.",
                    number(0, 200),
                ),
                setting(
                    "keyboard",
                    "repeat_delay",
                    "Repeat delay",
                    "Milliseconds before a held key repeats.",
                    Kind::Number {
                        min: 0,
                        max: 5000,
                        step: 10,
                    },
                ),
                setting(
                    "keyboard",
                    "numlock",
                    "NumLock on at start",
                    "",
                    Kind::Switch,
                ),
            ],
        ),
        group(
            "Mouse and touchpad",
            "",
            vec![
                setting(
                    "input",
                    "pointer_speed",
                    "Pointer speed",
                    "0 is what the device does by itself.",
                    Kind::Slider {
                        min: -1.0,
                        max: 1.0,
                    },
                ),
                setting("input", "tap_to_click", "Tap to click", "", Kind::Switch),
                setting(
                    "input",
                    "natural_scroll",
                    "Natural scrolling",
                    "The content follows the fingers.",
                    Kind::Switch,
                ),
                setting(
                    "input",
                    "disable_while_typing",
                    "Touchpad off while typing",
                    "",
                    Kind::Switch,
                ),
            ],
        ),
    ]
}

fn panel() -> Vec<Group> {
    vec![
        group(
            "Sizes",
            PANEL_NOTE,
            vec![
                setting("panel", "height", "Height", "", number(24, 200)),
                setting("panel", "font_size", "Text size", "", number(8, 64)),
                setting("panel", "icon_size", "Icon size", "Of the taskbar.", number(12, 180)),
                setting(
                    "panel",
                    "item_width",
                    "Item width",
                    "Of a taskbar item; at least a little wider than its icon.",
                    number(16, 400),
                ),
                setting("panel", "tray_icon_size", "Tray icon size", "", number(12, 128)),
            ],
        ),
        group(
            "Colors",
            "The calendar and the lock screen use them too.",
            vec![
                setting("panel", "accent", "Accent", "", Kind::Color { alpha: true }),
                setting(
                    "panel",
                    "background",
                    "Background",
                    "",
                    Kind::Color { alpha: true },
                ),
                setting("panel", "foreground", "Text", "", Kind::Color { alpha: true }),
            ],
        ),
        group(
            "Content",
            PANEL_NOTE,
            vec![
                setting(
                    "panel",
                    "modules",
                    "Modules",
                    "The right side, in order: cpu, ram, temp, net-down, net-up, tray, layout, wifi, bluetooth, battery, clock.",
                    Kind::Words,
                ),
                setting(
                    "panel",
                    "pinned",
                    "Pinned applications",
                    "Desktop file names without \".desktop\". Pinning from the taskbar's menu takes over from this list.",
                    Kind::Words,
                ),
                setting(
                    "panel",
                    "workspace_indicator",
                    "Workspace indicator",
                    "Shows the workspace in the middle of the monitor on a switch.",
                    Kind::Switch,
                ),
                setting(
                    "panel",
                    "window_switcher",
                    "Window switcher",
                    "Shows the windows that Alt+Tab steps through while the keys are held.",
                    Kind::Switch,
                ),
            ],
        ),
        group(
            "Volume",
            PANEL_NOTE,
            vec![
                setting(
                    "panel",
                    "volume_step",
                    "Wheel step",
                    "Percent per notch of the wheel over the clock.",
                    number(1, 50),
                ),
                setting(
                    "panel",
                    "volume_max",
                    "Loudest",
                    "In percent; above 100 amplifies.",
                    number(10, 200),
                ),
                setting(
                    "panel",
                    "mixer_command",
                    "Mixer",
                    "Command behind the mixer button; empty leaves the button out.",
                    Kind::Text,
                ),
            ],
        ),
        group(
            "Monitors and battery",
            PANEL_NOTE,
            vec![
                setting(
                    "panel",
                    "monitor_interval",
                    "Update every",
                    "Seconds between two updates of the system monitors and the battery.",
                    number(1, 60),
                ),
                setting(
                    "panel",
                    "monitor_command",
                    "System monitor",
                    "Command run by a click on cpu, ram or temp.",
                    Kind::Text,
                ),
                setting(
                    "panel",
                    "network_command",
                    "Network monitor",
                    "Command run by a click on the network rates.",
                    Kind::Text,
                ),
                setting(
                    "panel",
                    "screenshot_command",
                    "Screenshot",
                    "Command behind the screenshot button; empty leaves the button out.",
                    Kind::Text,
                ),
                setting(
                    "panel",
                    "battery_low",
                    "Low battery warning",
                    "At this charge in percent; 0 for none.",
                    number(0, 100),
                ),
                setting(
                    "panel",
                    "battery_critical",
                    "Critical battery warning",
                    "At this charge in percent; 0 for none.",
                    number(0, 100),
                ),
            ],
        ),
    ]
}

/// The desktop page; a row for the wallpaper of every workspace there is.
fn desktop(store: &Store) -> Vec<Group> {
    let workspaces = match store.get("general", "workspaces") {
        Some(Value::Int(n)) => n.clamp(1, 32),
        _ => 4,
    };

    let single = (1..=workspaces)
        .map(|n| {
            setting(
                "desktop",
                &format!("wallpaper_{n}"),
                &format!("Workspace {n}"),
                "",
                Kind::File,
            )
        })
        .collect();

    vec![
        group(
            "Wallpaper",
            "",
            vec![
                setting(
                    "desktop",
                    "wallpaper",
                    "Image",
                    "\"default\" is the one that comes with glue; empty shows the plain color.",
                    Kind::File,
                ),
                setting(
                    "desktop",
                    "wallpaper_mode",
                    "Fit",
                    "",
                    Kind::Choice(WALLPAPER_MODES),
                ),
                setting(
                    "desktop",
                    "color",
                    "Color",
                    "Without a wallpaper, and behind one that leaves bars.",
                    Kind::Color { alpha: false },
                ),
            ],
        ),
        group(
            "Single workspaces",
            "An image of their own; the others keep the one above.",
            single,
        ),
    ]
}

fn pickers() -> Vec<Group> {
    vec![
        group(
            "Launcher",
            PANEL_NOTE,
            vec![
                setting("launcher", "width", "Width", "In pixels.", number(320, 2000)),
                setting(
                    "launcher",
                    "rows",
                    "Rows",
                    "Applications shown at once.",
                    number(1, 30),
                ),
                setting(
                    "launcher",
                    "terminal",
                    "Terminal",
                    "Runs the programs that need one; their command goes at its end: \"alacritty -e\", \"foot\".",
                    Kind::Text,
                ),
            ],
        ),
        group(
            "Clipboard history",
            PANEL_NOTE,
            vec![
                setting(
                    "clipboard",
                    "enabled",
                    "Keep what is copied",
                    "Off, to use another clipboard manager.",
                    Kind::Switch,
                ),
                setting("clipboard", "width", "Width", "In pixels.", number(320, 4000)),
                setting("clipboard", "rows", "Rows", "Items shown at once.", number(1, 30)),
                setting(
                    "clipboard",
                    "max_items",
                    "Items kept",
                    "",
                    Kind::Number {
                        min: 1,
                        max: 10000,
                        step: 50,
                    },
                ),
                setting(
                    "clipboard",
                    "max_length",
                    "Longest text kept",
                    "In characters.",
                    Kind::Number {
                        min: 1,
                        max: 1_000_000,
                        step: 1000,
                    },
                ),
                setting(
                    "clipboard",
                    "trim",
                    "Trim white space",
                    "Off the ends of what is copied.",
                    Kind::Switch,
                ),
                setting(
                    "clipboard",
                    "titles",
                    "Look up link titles",
                    "Every copied link is fetched once.",
                    Kind::Switch,
                ),
            ],
        ),
    ]
}

fn notifications() -> Vec<Group> {
    vec![
        group(
            "Notifications",
            PANEL_NOTE,
            vec![
                setting(
                    "notifications",
                    "enabled",
                    "Show notifications",
                    "Off, to use another notification service.",
                    Kind::Switch,
                ),
                setting(
                    "notifications",
                    "position",
                    "Corner",
                    "Of the focused monitor.",
                    Kind::Choice(CORNERS),
                ),
                setting(
                    "notifications",
                    "timeout",
                    "Stay for",
                    "Seconds, when the application does not say; 0 until clicked.",
                    number(0, 3600),
                ),
                setting(
                    "notifications",
                    "max_visible",
                    "Shown at once",
                    "",
                    number(1, 20),
                ),
                setting(
                    "notifications",
                    "width",
                    "Width",
                    "In pixels.",
                    number(240, 1000),
                ),
                setting(
                    "notifications",
                    "history",
                    "Kept in the history",
                    "",
                    number(0, 500),
                ),
            ],
        ),
        group(
            "Password prompts",
            PANEL_NOTE,
            vec![setting(
                "polkit",
                "enabled",
                "Ask for the password",
                "When a program needs administrator rights. Off, to use another polkit agent.",
                Kind::Switch,
            )],
        ),
    ]
}

fn lock() -> Vec<Group> {
    vec![
        group(
            "When nobody is there",
            "The time does not count while something keeps the screen on: a video, a call.",
            vec![
                setting(
                    "idle",
                    "lock",
                    "Lock the screen after",
                    "Minutes; 0 for never.",
                    number(0, 1440),
                ),
                setting(
                    "idle",
                    "screen_off",
                    "Turn the screens off after",
                    "Minutes; 0 for never.",
                    number(0, 1440),
                ),
            ],
        ),
        Group {
            title: "Lock screen",
            note: "",
            settings: vec![
                setting(
                    "lock",
                    "on_sleep",
                    "Lock before sleep",
                    "The computer wakes up asking for the password.",
                    Kind::Switch,
                ),
                setting(
                    "lock",
                    "wallpaper",
                    "Wallpaper",
                    "Blurred and dimmed behind it all; off for the plain panel color.",
                    Kind::Switch,
                ),
                setting(
                    "lock",
                    "media",
                    "Media controls",
                    "What is playing, its buttons and the volume.",
                    Kind::Switch,
                ),
                setting("lock", "sleep_button", "Sleep button", "", Kind::Switch),
            ],
            button: Some(("Preview the lock screen", "glue-lock --preview")),
        },
    ]
}

fn calendar() -> Vec<Group> {
    vec![group(
        "Calendar",
        "Shown the next time the calendar starts.",
        vec![
            setting(
                "calendar",
                "first_day",
                "Weeks start on",
                "",
                Kind::Choice(FIRST_DAYS),
            ),
            setting("calendar", "weekend", "Weekend", "", Kind::Flags(WEEKDAYS)),
            setting("calendar", "week_numbers", "Week numbers", "", Kind::Switch),
            setting(
                "calendar",
                "hemisphere",
                "Hemisphere",
                "Decides the names of the seasons and the side the moon is lit on.",
                Kind::Choice(HEMISPHERES),
            ),
        ],
    )]
}

/// Every page, in the order of the sidebar.
pub fn pages(store: &Store) -> Vec<Page> {
    let groups = |id, title, groups| Page {
        id,
        title,
        body: Body::Groups(groups),
    };

    vec![
        groups("general", "General", general()),
        groups("appearance", "Appearance", appearance()),
        groups("windows", "Windows", windows()),
        Page {
            id: "displays",
            title: "Displays",
            body: Body::Displays,
        },
        groups("input", "Keyboard and mouse", input()),
        Page {
            id: "bindings",
            title: "Key bindings",
            body: Body::Bindings,
        },
        groups("panel", "Panel", panel()),
        groups("desktop", "Desktop", desktop(store)),
        groups("pickers", "Launcher and clipboard", pickers()),
        groups("notifications", "Notifications", notifications()),
        groups("lock", "Lock and idle", lock()),
        groups("calendar", "Calendar", calendar()),
        Page {
            id: "about",
            title: "About",
            body: Body::About,
        },
    ]
}
