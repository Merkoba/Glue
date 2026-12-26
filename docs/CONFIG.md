# glue configuration reference

glue reads `~/.config/glue/config.toml` (or `$XDG_CONFIG_HOME/glue/config.toml`).
The file is optional and only needs the settings you want to change: it is
merged over the built-in defaults table by table, key by key.

```toml
# A complete, valid config.toml that changes two things:
[appearance]
border_width = 3

[panel]
font_size = 19
```

- `glue-settings` (**Super + ,**, the settings button in the main menu, which a click on the
  clock at the right end of the panel opens, or
  "Glue Settings" in the launcher) is a window that edits this file: a control
  for every key below, a search, and a page for the key bindings. It applies
  changes as they are made, writes only what differs from the defaults, and
  keeps the comments and the order of what you wrote. `glue-settings <page>`
  opens it on a page: `general`, `appearance`, `windows`, `displays`, `input`,
  `bindings`, `panel`, `desktop`, `pickers`, `notifications`, `lock`, `calendar`, `about`.
  A click on the panel's **Config** warning opens it too.
- Run `gluectl default-config` to print the full default file, with comments.
- Run `gluectl check` after an edit by hand: it says whether this file or
  `rules.toml` has a mistake (exit status 1 if so), without a session.
- An AI assistant that helps with the file should run `gluectl ai` first: a
  guide to glue, its commands and actions, and the files of this machine.
- Unknown keys are reported as errors, so typos do not go unnoticed. When the
  file has an error, glue uses the defaults for everything and the panel shows
  a **Config** warning whose tooltip names the problem. Logs say the same.
- Apply changes: `gluectl reload` or **Super + Shift + R** for the window
  manager, the desktop (`[desktop]`: wallpapers, color) and the idle times
  (`[idle]`). Panel settings
  (`[panel]`, `[launcher]`, `[clipboard]`) need a panel restart: `pkill glue-panel` (the session starts
  it again). `[calendar]` is read when the calendar starts, `[lock]` every
  time the screen is locked.

Colors are written `"#rrggbb"` or `"#rrggbbaa"` (the last pair is opacity).

---

## `[general]`

| Key               | Default | Meaning |
|-------------------|---------|---------|
| `workspaces`      | `4`     | Workspaces per monitor (1–32). Every monitor switches independently. |
| `wrap_workspaces` | `true` | Going past the last workspace wraps around to the first, and back. |
| `remember_windows` | `true` | New windows open maximized or snapped if the last window of the same application was left that way. Dialogs are not affected. A [window rule](#window-rules) that sets `mode` comes first. |
| `autostart`       | `[]`    | Shell commands run once per session, e.g. `["nm-applet", "mako"]`. Not run again when gluewm restarts. |
| `cursor_theme`    | `""`    | XCursor theme name. Empty leaves river's default. |
| `cursor_size`     | `24`    | Cursor size, used together with `cursor_theme`. |

## `[appearance]`

| Key                | Default     | Meaning |
|--------------------|-------------|---------|
| `border_width`     | `2`         | Border around windows in pixels; `0` disables borders. Maximized and fullscreen windows never have one, nor do floating windows that draw their own title bar. |
| `border_focused`   | `"#4c9df3"` | Border color of the focused window. |
| `border_unfocused` | `"#3b3f47"` | Border color of all other windows. |
| `gap`              | `0`         | Space in pixels around snapped windows (between them and around the screen edge). |
| `titlebar_height`  | `30`        | Height in pixels of the title bar drawn for windows that leave decoration to the desktop (programs that ask to draw their own title bar keep it); `0` turns title bars off. |
| `titlebar_font`    | `"sans-serif"` | Title font as a Pango font description, e.g. `"Inter"` or `"Noto Sans Bold 11"`. Without a size the text scales with the height. |
| `titlebar_background` | `"#17191d"` | Title bar color. |
| `titlebar_foreground` | `"#e8eaed"` | Title and button color; dimmed on unfocused windows. |

Applications are asked not to draw a header of their own. Those that comply
(most Qt applications, terminals, mpv, ...) get the title bar: drag it to move
the window, double-click it to maximize or restore, and use its buttons to
minimize, maximize and close. Drag the window's edges or corners to resize it. Applications that insist on their own header
(GTK/GNOME ones, for example) keep it and get no second bar.

## `[snap]`

| Key              | Default       | Meaning |
|------------------|---------------|---------|
| `edge_threshold` | `16`          | How close (px) the pointer must get to a screen edge (the panel's edge at the bottom) during a drag to snap. |
| `corner_size`    | `200`         | How far (px) from a screen corner, along either edge, still means "corner" (quarter) rather than "half". |
| `preview_color`  | `"#4c9df340"` | Fill of the rectangle previewing where the window will land. |
| `magnet`         | `12`          | While moving or resizing a window, its edges stick to the screen edges and the panel when within this many px. `0` turns it off. |
| `top_maximizes`  | `false`       | `true`: dragging to the top edge maximizes instead of snapping to the top half. |

Edges shared with a neighbouring monitor do not snap, so windows can be
dragged across to the other monitor.

## `[mouse]`

| Key        | Default   | Meaning |
|------------|-----------|---------|
| `modifier` | `"Super"` | Hold it and drag with the left button to move a window, with the right button to resize it. With it held, the mouse wheel over the panel grows (up) or shrinks (down) the focused window around the middle of the screen, like the `grow` and `shrink` actions. One of `Super`, `Alt`, `Ctrl`, `Shift`. |

## `[keyboard]`

| Key            | Default            | Meaning |
|----------------|--------------------|---------|
| `layouts`      | `["us", "latam"]`  | XKB layouts, in switching order. |
| `labels`       | `["us", "lat"]`    | Text the panel shows for each layout. Missing entries show the layout name. |
| `variants`     | `[]`               | XKB variant per layout (`""` for none), e.g. `["", "deadtilde"]`. |
| `options`      | `""`               | XKB options, e.g. `"caps:escape,compose:ralt"`. |
| `model`        | `""`               | XKB keyboard model; empty for the default. |
| `repeat_rate`  | `30`               | Key repeats per second (0 disables repeat). |
| `repeat_delay` | `300`              | Milliseconds before a held key starts repeating. |
| `numlock`      | `true`             | Turn NumLock on at startup. |

Switch layouts by clicking the panel indicator, with **Super + Backspace**,
or with the `next-layout` / `layout N` actions. If the layout list cannot be
compiled (e.g. a misspelled layout), the error is logged and the previous
keymap stays active.

## `[input]`

| Key                    | Default | Meaning |
|------------------------|---------|---------|
| `tap_to_click`         | `true`  | Touchpads: tap to click. |
| `natural_scroll`       | `false` | Touchpads: content follows the fingers. |
| `disable_while_typing` | `true`  | Touchpads: ignore the touchpad while typing. |
| `pointer_speed`        | `0.0`   | Mice and touchpads: −1.0 (slowest) to 1.0 (fastest); 0.0 is the device default. |

## `[bindings]`

Each entry is `"Keys" = "action"`.

**Keys** are modifiers and a key joined with `+`: `"Super+Shift+Left"`,
`"Alt+F4"`, `"XF86AudioMute"`.

- Modifiers: `Super` (also `Win`, `Logo`), `Alt`, `Ctrl`, `Shift`.
- Keys are XKB keysym names: letters (`q`), `Return`, `space`, `BackSpace`,
  `Tab`, `Left`, `F1`, `XF86AudioPlay`, ... Run `xkbcli interactive-wayland`
  and press a key to see its name.
- `KP_0` … `KP_9` are the numpad digits; they match with NumLock on or off.

Your entries are added to the defaults. To remove a default binding, bind
its keys to `"none"`. An entry for the keys of a default binding replaces
it however the keys are spelled (`"super+Q"` for `"Super+q"`).

**Actions**

| Action | Effect |
|--------|--------|
| `snap <zone>` | Snap the focused window. Zones: `top-left`, `top`, `top-right`, `left`, `right`, `bottom-left`, `bottom`, `bottom-right`. |
| `maximize` | Toggle maximize. |
| `fullscreen` | Toggle fullscreen. |
| `minimize` | Hide the window; bring it back from the panel. |
| `close` | Ask the window to close. |
| `center` | Un-snap and center the window on its monitor. |
| `grow [N]`, `shrink [N]` | Un-snap and center the window, and make it larger or smaller by `N` percent of the monitor's work area in each dimension (5 without a number). It stops at the full work area and at the window's smallest size. |
| `toggle-above` | Keep the window above all others (or stop doing so). |
| `toggle-sticky` | Show the window on all workspaces (or stop doing so). |
| `workspace <prev\|next\|N>` | Switch the current monitor's workspace. |
| `move-to-workspace <prev\|next\|N>` | Move the focused window there, and follow it. |
| `move-to-output <prev\|next>` | Move the focused window to another monitor. |
| `focus-next`, `focus-prev` | Cycle focus through the windows on the current workspace, most recently used first. With the modifier of the binding held (Alt of Alt+Tab), every further press goes on through the list, which the window switcher shows in the middle of the monitor (`window_switcher` in `[panel]`); letting go picks the window, so a single press switches between the last two. Run from `gluectl` or bound to a key without modifiers, the list is gone through by repeating the action within a second instead. |
| `show-desktop` | Minimize every window on the current workspace except the focused one; run again (or with nothing focused) it minimizes that one too. A focused window that is maximized or fullscreen covers the others anyway, so everything is minimized at once. What a right click on the clock does. |
| `window-menu` | Show the menu of the window at its top left corner: the one a right click on its title bar or its taskbar icon shows, with the places to snap the window to and the [window rules](#window-rules). |
| `activate` | Show and focus a window (used with `gluectl -w ID`). |
| `next-layout`, `layout N` | Switch keyboard layout. |
| `spawn <command>` | Run a shell command. |
| `launcher` | Show the panel's application launcher, or hide it when it is up. See [`[launcher]`](#launcher). |
| `clipboard` | Show the panel's clipboard history, or hide it when it is up. See [`[clipboard]`](#clipboard). |
| `reload` | Re-read `config.toml`. |
| `exit` | End the session. |
| `none` | Nothing (removes a default binding). |

**Default bindings**

| Keys | Action |
|------|--------|
| Super + KP_7 / KP_8 / KP_9 | `snap top-left` / `snap top` / `snap top-right` |
| Super + KP_4 / KP_5 / KP_6 | `snap left` / `maximize` / `snap right` |
| Super + KP_1 / KP_2 / KP_3 | `snap bottom-left` / `snap bottom` / `snap bottom-right` |
| Super + KP_0 | `center` |
| Super + KP_Add / KP_Subtract, Super + = / - | `grow` / `shrink` |
| Super + Left / Right | `workspace prev` / `workspace next` |
| Super + Shift + Left / Right | `move-to-workspace prev` / `next` |
| Super + Ctrl + Left / Right | `move-to-output prev` / `next` |
| Super + q, Alt + F4 | `close` |
| Super + f | `fullscreen` |
| Super + m | `minimize` |
| Super + d | `show-desktop` |
| Super + a | `toggle-above` |
| Super + s | `toggle-sticky` |
| Alt + Tab / Alt + Shift + Tab | `focus-next` / `focus-prev` |
| Super + space | `launcher` |
| Super + Return | `spawn alacritty` |
| Super + comma | `spawn glue-settings` (the settings window) |
| Print | `spawn jabo region` (screenshot of a region) |
| Ctrl + Print | `spawn jabo window` (screenshot of a window) |
| Ctrl + Shift + Print | `spawn jabo monitor` (screenshot of a monitor) |
| Ctrl + grave (the `` ` `` key) | `clipboard` (clipboard history) |
| Super + BackSpace | `maximize` |
| Super + Shift + BackSpace | `next-layout` |
| XF86AudioRaiseVolume / LowerVolume | `spawn wpctl set-volume ... 1%+` / `1%-` |
| XF86AudioMute, XF86AudioMicMute | `spawn wpctl set-mute ... toggle` |
| XF86AudioPlay / Pause / Next / Prev / Stop | `spawn playerctl ...` |
| XF86MonBrightnessUp / Down | `spawn brightnessctl ... set 5%+` / `5%-` (screen brightness) |
| Super + l | `spawn glue-lock` (lock the screen, see [`[lock]`](#lock); any other ext-session-lock client works too: `spawn swaylock -f -c 000000`, hyprlock, gtklock, ...) |
| Super + Shift + r | `reload` |
| Super + Shift + p | `spawn pkill -x glue-panel` (restart the panel) |
| Super + Shift + e | `exit` |

## `[panel]`

| Key              | Default | Meaning |
|------------------|---------|---------|
| `height`         | `48`    | Panel height in pixels. |
| `font_size`      | `16`    | Text size in pixels for the panel and its popups. |
| `icon_size`      | `32`    | Taskbar icon size. |
| `item_width`     | `66`    | Width of each taskbar item (wider than the icon for easier clicking). |
| `tray_icon_size` | `22`    | Tray icon size. |
| `pinned`         | `[]`    | Desktop file ids (file name without `.desktop`, e.g. `"firefox"`, `"org.kde.dolphin"`) pinned to the taskbar. Once you pin or unpin from the panel, the list is kept in `~/.local/state/glue/pinned` and that file takes precedence; delete it to go back to this setting. |
| `volume_step`    | `1`     | Percent per mouse-wheel notch on the clock, which shows the volume. |
| `volume_max`     | `100`   | Highest volume the wheel goes to, in percent (up to 200 to allow amplification). |
| `mixer_command`  | `"pwvucontrol"` | Shell command behind the mixer button left of the date and time in the main menu: `"pwvucontrol"`, `"pavucontrol"`, `"alacritty -e wiremix"`, ... `""` leaves the button out. |
| `screenshot_command` | `"jabo region"` | Shell command behind the screenshot button right of the date and time in the main menu, run once the popup has closed. `""` leaves the button out. |
| `modules`        | `["cpu", "ram", "temp", "net-down", "net-up", "tray", "layout", "wifi", "bluetooth", "battery", "clock"]` | What appears on the right side, in order. Remove entries to hide them. Available: `cpu`, `ram`, `temp`, `net-down`, `net-up`, `tray`, `layout`, `wifi`, `bluetooth`, `battery`, `clock`. The clock also shows the volume (`Vol: 88%`): scroll to change it, middle click to mute, right click to show the desktop, click for the **main menu** (the date and time, the buttons around them, the notification history and the way out of the session). `volume`, once a module of its own, still stands for the clock in a list without one. |
| `monitor_interval` | `3`   | Seconds between two updates of the system monitors and of the battery (1 to 60). |
| `monitor_command` | `"alacritty -e htop"` | Shell command run on a click on `cpu`, `ram` or `temp`, and behind the system monitor button right of the date and time in the main menu. `""` for nothing, and no button. A program for a terminal needs the terminal in front, as here. |
| `network_command` | `"alacritty -e nethogs"` | The same for `net-down` and `net-up`, and for the network monitor button right of the system monitor one in the main menu. nethogs must be allowed to capture packets without being root (NixOS: `programs.nethogs.enable`). |
| `battery_low`    | `15`    | Battery charge in percent at which a notification warns that the battery is low. `0` for no warning. |
| `battery_critical` | `5`   | The same for a second warning, which stays up until dismissed and shows through do-not-disturb. `0` for no warning. |
| `workspace_indicator` | `true` | Briefly show the workspace numbers, with the new one highlighted, in the middle of the monitor when its workspace changes. |
| `window_switcher` | `true` | Show the windows that Alt+Tab (`focus-next`, `focus-prev`) steps through, in the middle of the monitor, with the one it is on highlighted, while the keys are held. |
| `accent`         | `"#4c9df3"` | Accent color (active task, highlights). |
| `background`     | `"#17191d"` | Panel background. |
| `foreground`     | `"#e8eaed"` | Panel text and icons. |

The layout indicator hides itself when only one layout is configured. The
Wi-Fi and Bluetooth indicators are always shown. `wifi` is the network
indicator: its icon shows the connection in use, Ethernet and VPNs included,
so it is of use on machines without Wi-Fi too. `bluetooth` shows whether it
is off, on or has a device connected; remove it from `modules` on machines
without Bluetooth.
Both hear of changes from NetworkManager / BlueZ and poll nothing.

`battery` shows the charge of a laptop's battery: an icon for the level and
the percentage, colored once it is low. Hover it for the state and the time
left. It hides itself on a machine without a battery, so it can stay in the
list; a `modules` list of your own from before it existed needs it added.
Wireless mice and the like are not counted, and two batteries are shown as
one. The warnings (`battery_low`, `battery_critical`) are only given while
the module is on the panel, and are taken down when the charger is plugged
in. Needs nothing but the kernel (`/sys/class/power_supply`), no UPower.

`cpu`, `ram`, `temp`, `net-down` and `net-up` are the system monitors, shown
as text: CPU and memory use in percent, the CPU temperature in °C, and the
download and upload rate in Mbps. The rates are those of the connection in
use, i.e. the interface of the default route (Wi-Fi or Ethernet; VPN tunnels
such as Tailscale are not counted), and show `–` while offline. Hover a
monitor for details (interface, memory in GiB, sensor); click one for
`monitor_command` or `network_command`. `temp` hides itself
when no CPU temperature sensor is found. Without any of them in `modules`
nothing is sampled at all.

## `[launcher]`

The `launcher` action (**Super + space**) shows glue-panel's application
launcher on the focused monitor: a search field over the list of installed
applications.

| Key        | Default          | Meaning |
|------------|------------------|---------|
| `width`    | `640`            | Width in pixels (320 to 2000). |
| `rows`     | `8`              | Applications shown at once (1 to 30); the list scrolls beyond that. |
| `terminal` | `"alacritty -e"` | Command that runs the programs that need a terminal (`Terminal=true` in their desktop file: htop, vim, ...). The program's own command is added at its end, so write it the way your terminal takes one: `"foot"`, `"kitty"`, `"xterm -e"`, `"gnome-terminal --"`. Also used for such programs when pinned to the taskbar. Its first word is the terminal behind the terminal button in the main menu; `""` leaves that button out. |

| Keys | Effect |
|------|--------|
| typing | Search. Every word has to be found in the application's name, in what kind of program it is ("browser"), in its keywords or in the name of its program. Initials work too (`vsc` finds Visual Studio Code). |
| Down / Up, Tab / Shift + Tab, Ctrl + N / P, Ctrl + J / K | Next / previous application. |
| Page Down / Page Up | A page further / back. |
| Enter, or a click on an application | Start it. |
| Escape, a click beside the launcher, or the `launcher` action again | Close it. |

With nothing typed, all applications are listed: the ones started most often
from the launcher first, the rest by name. While searching, a better match
comes first, and among matches that are about as good, the one started more
often. The counts are kept in `~/.local/state/glue/launcher-usage`; delete
the file to start over.

The list is what application menus of other desktops show: desktop files in
`applications/` under `$XDG_DATA_HOME` and `$XDG_DATA_DIRS`, without the
entries marked `NoDisplay` or `Hidden`, the ones meant for other desktops
(`OnlyShowIn`, `NotShowIn`; glue's name is `glue`) and the ones whose
`TryExec` program is not installed. Newly installed applications are there
the next time the launcher opens.

The launcher needs the panel running. To use another one, bind the keys to
it instead: `"Super+space" = "spawn rofi -show drun"`. Like the rest of the
panel, this section is read when the panel starts.

## `[clipboard]`

glue-panel keeps the texts that are copied, and the `clipboard` action
(**Ctrl + `**) lists them on the focused monitor, newest first, under a
search field. A mark in front of each says what it is: a green bar for a
single line, a red stack of bars for several lines, a globe for a link.
Picking one makes it what is pasted again. The main menu
has a button that opens the same list.

| Key          | Default | Meaning |
|--------------|---------|---------|
| `enabled`    | `true`  | Keep the history. `false` leaves the job to another clipboard manager. |
| `width`      | `900`   | Width in pixels (320 to 4000). |
| `rows`       | `10`    | Items shown at once (1 to 30); the list scrolls beyond that. |
| `max_items`  | `1000`  | Items kept (1 to 10000); the oldest ones go when there are more. |
| `max_length` | `50000` | Texts longer than this many characters are not kept. |
| `trim`       | `true`  | Take the white space off the ends of what is copied: off both ends of a single line, off the end only of several lines. The clipboard itself is rewritten too, so that what is pasted is what the history shows, but only when the copy is plain text and nothing else (a copy that also comes as rich text keeps its formatting). |
| `titles`     | `true`  | Look up the title of the web pages whose links are copied, and show it next to the link. Every copied link is fetched once, with `curl`, which has to be installed. |

| Keys | Effect |
|------|--------|
| typing | Search. Every word has to be somewhere in the text or in the title of its page; upper and lower case are the same. |
| Down / Up, Tab / Shift + Tab, Ctrl + N / P, Ctrl + J / K | Next / previous item. |
| Page Down / Page Up | A page further / back. |
| Enter, or a click on an item | Copy it again. It becomes the newest item. |
| Shift + Enter, or Shift + click | Copy the title of the link's page instead. |
| Shift + Delete | Forget the selected item. |
| Ctrl + Shift + Delete, twice | Forget all items. |
| Escape, a click beside the list, or the `clipboard` action again | Close it. |

Only text is kept. Images, copied files, texts longer than `max_length`
and what password managers mark as secret (KeePassXC and others do) are
left out. A text that is copied again moves to the top instead of being
listed twice. What is selected with the mouse (the primary selection) is
not followed.

The history is saved in `~/.local/state/glue/clipboard.json`, readable by
you only, and is there again after a restart. The first time, the history
of [clipton](https://github.com/madprops/clipton) is taken over if there is
one. What the panel put on the clipboard is gone when the panel stops.

This needs the panel running and a compositor with the
`ext-data-control-v1` protocol, which river has. Like the rest of the
panel, this section is read when the panel starts.

## `[notifications]`

glue-panel is the session's notification service
(`org.freedesktop.Notifications`): it shows what applications and
`notify-send` send as popups, and keeps a history.

| Key           | Default          | Meaning |
|---------------|------------------|---------|
| `enabled`     | `true`           | Show notifications. Set to `false` to use another daemon (mako, dunst, ...). |
| `position`    | `"bottom-right"` | Corner of the focused monitor the popups stack in: `top-left`, `top-right`, `bottom-left` or `bottom-right`. |
| `timeout`     | `6`              | Seconds a popup stays up when the application does not ask for a time of its own (0 to 3600). `0` keeps popups until they are clicked. |
| `max_visible` | `4`              | Most popups shown at once (1 to 20). With more, the oldest ones leave; they stay in the history. |
| `width`       | `400`            | Popup width in pixels (240 to 1000). |
| `history`     | `50`             | Notifications kept in the history (0 to 500; `0` keeps none). |

A click on a popup brings up the window the notification came from, runs
the notification's default action in its application if it has one, and
closes the popup. The window is the sender's own, or the one it runs in (the
terminal, for a program in one); failing that, a window whose app id or title
names the application. The cross closes the popup without doing anything. A click on an entry of
the history brings up its window in the same way. Buttons the
application added are shown below the text. Critical notifications have a red
outline and stay until clicked.

The history is in the main menu, newest first, so it needs `clock` in
the panel's `modules`. It is kept in memory only: nothing is written to disk
and it starts empty when the panel does. Notifications marked transient by
their application (volume changes and the like) are not kept. The same popup
has the **do not disturb** switch: while it is on, only critical
notifications pop up; the others go straight to the history. It is off again
after a panel restart.

If another notification service is already running when the panel starts,
the panel leaves notifications to it, says so in the main menu, and takes
over by itself when that service exits. Like
the rest of the panel, this section is read when the panel starts.

## `[polkit]`

glue-panel is the session's polkit authentication agent: when a program needs
administrator rights (`pkexec`, disk and network tools, package managers,
...), the panel asks for the password in a dialog in the middle of the
focused monitor.

| Key       | Default | Meaning |
|-----------|---------|---------|
| `enabled` | `true`  | Ask for passwords. Set to `false` to use another agent (polkit-gnome, lxqt-policykit, ...), which you then start yourself, for example from `autostart`. |

The dialog takes the keyboard while it is up; **Enter** sends the password
and **Escape** cancels. After a wrong password it asks again. When polkit
accepts more than one user (several administrators), a list chooses whose
password is asked for, starting with your own. Requests that arrive while a
dialog is up wait for their turn.

The password is checked by polkit's own helper (`polkit-agent-helper-1`),
through its systemd socket where there is one and by starting the setuid
program otherwise; the panel only passes on what is typed. If another agent
is already registered for the session when the panel starts, that one keeps
the job. Like the rest of the panel, this section is read when the panel
starts.

## `[desktop]`

| Key              | Default     | Meaning |
|------------------|-------------|---------|
| `wallpaper`      | `"default"` | Image file shown on every monitor (PNG, JPEG, WebP, SVG, ... whatever gdk-pixbuf can load). `~/` is your home directory. `"default"` is the wallpaper that comes with glue (built into glue-panel and glue-lock). Empty shows the plain `color`. |
| `wallpaper_<N>`  | not set     | Wallpaper of workspace N only, e.g. `wallpaper_3 = "~/Pictures/forest.jpg"`; the other workspaces keep `wallpaper`. `""` gives that workspace the plain `color`. |
| `wallpaper_mode` | `"fill"`    | `fill`: cover the monitor, cropping what does not fit. `fit`: show the whole image, with bars in `color`. `stretch`: distort it to the monitor's shape. |
| `color`          | `"#101216"` | Desktop color without a wallpaper, and behind one that leaves bars. |

The desktop is drawn by glue-panel. A click on it closes any open panel menu.
This section is re-read on `reload` (and when gluewm restarts), so changing
a wallpaper needs no panel restart.

An image file dropped on the desktop becomes the wallpaper, and so does one
picked with the faint button in the desktop's top right corner. A menu asks
where it goes: **On all workspaces** sets `wallpaper` (workspaces with a
`wallpaper_<N>` of their own keep that), **On workspace N only** sets
`wallpaper_<N>` of the workspace that monitor is on. The choice is written to
`config.toml`, comments and all else left alone, and applied with a `reload`.
A config file with an error in it is not written to.

On a workspace that has a `wallpaper_<N>`, the button first shows a menu:
**Choose a wallpaper…** goes on as above, **Use the global wallpaper** takes
`wallpaper_<N>` out of the file, so the workspace shows `wallpaper` again.

### Further styling

`~/.config/glue/panel.css` is loaded after the built-in style, so any GTK CSS
there wins. Useful selectors: `window.glue-panel`, `button.task`,
`button.task.active`, `button.indicator`, `button.indicator.volume`,
`button.indicator.clock`, `.clock-time`, `.clock-date`, `button.clock-now`, `.more-head`, `button.more-corner`, `button.tray-item`, `popover.glue-menu`, `popover.glue-applet`,
`window.glue-desktop`, `button.desktop-pick` (the wallpaper button; `opacity: 0` hides it), `window.glue-dialog`, `.dialog-box`, `window.glue-about`, `.about-box`, `window.glue-picker` (the dimmed backdrop of the launcher and of the clipboard history; `window.glue-launcher` and `window.glue-clipboard` for one of them), `.picker-box`, `.picker-entry`, `.picker-row`, `.picker-footer`, `.launcher-name`, `.launcher-about`, `.clip-text`, `.clip-title`, `.clip-about`, `window.glue-notify`, `.notify-card`, `.notify-card.critical`, `.notify-summary`,
`.notify-body`, `.notify-row`.

## `[calendar]`

`glue-calendar` is a program of its own: a window with the month of the
selected day, what there is to know about that day, and a note for every
day. A click on the date and time in the main menu starts it, the launcher lists it,
and a binding can start it too:

```toml
[bindings]
"Super+c" = "spawn glue-calendar"
```

The keys of such a binding are named in the tooltip of the date and time there.
Starting the calendar while it is up brings its window to the front.

| Key            | Default                  | Meaning |
|----------------|--------------------------|---------|
| `first_day`    | `"monday"`               | The day the weeks start with: `"monday"` to `"sunday"`. |
| `weekend`      | `["saturday", "sunday"]` | The days shown as the weekend. |
| `week_numbers` | `true`                   | Show the number of each week (ISO 8601) in front of it. With weeks that do not start on Monday it is the number of the week most of the row is in. |
| `hemisphere`   | `"north"`                | `"north"` or `"south"`: the names of the seasons, and the side the moon is lit on. |

| Key | What it does |
|-----|--------------|
| Left / Right, Up / Down | The day before or after; a week back or on. |
| Page Up / Page Down | A month back or on; with Shift, a year. The mouse wheel over the months does the same. |
| Home | Today. |
| Enter | Write the note of the day. A click in the box does the same, and a click on a day while writing moves on to that day's note. |
| Escape | From the note back to the days; from the days, close the window. |

The names of months and weekdays follow the locale; the rest is English.
The moon's phase, the signs and the season are computed for the time zone
of the system, to within a few minutes.

Notes are kept in `~/.local/share/glue/calendar-notes.json` (one text per
day, readable by you only) and written as you type. A note emptied of its
text is removed. If the file cannot be read, the calendar says so and does
not let notes be written, so that the file is not replaced.

The calendar uses the colors and the text size of `[panel]`, around months
that are always light sheets with dark text.
`~/.config/glue/calendar.css` is loaded after its built-in style. Useful
selectors: `window.glue-calendar`, `.cal-title`, `button.cal-nav`, `.month`,
`.month.small`, `.weekday-name`, `button.cal-arrow`, `button.cal-today`, `.info`, `button.day`, `button.day.today`, `button.day.selected`,
`button.day.weekend`, `button.day.noted`, `button.day.other-month`,
`.week-number`, `.info-name`, `.info-value`, `.moon-disc`, `.notes-frame`,
`textview.notes`.

## `[lock]`

`glue-lock` is a program of its own: the lock screen, started by the
**Super + L** binding (`spawn glue-lock`). It locks the session through the
compositor, shows a ring over the wallpaper that lights up as the password
is typed, and unlocks when the password is right. This section is read every time
the screen is locked.

| Key         | Default        | Meaning |
|-------------|----------------|---------|
| `wallpaper` | `true`         | Show the wallpaper of `[desktop]` behind it all, blurred and dimmed: the one of the workspace each monitor is on. `false` gives the plain `background` color of `[panel]`, and so does a workspace without a wallpaper. |
| `media`     | `true`         | Show a card with what is playing (title, artist and album art, **previous / play / next**) and the volume of the default output (slider, mute button). `false` leaves it out, which also keeps titles and covers off a locked screen. The slider goes up to `volume_max` of `[panel]`. |
| `on_sleep`  | `true`         | Lock the screen before the computer sleeps (suspend, hibernate), so that it wakes up asking for the password. glue-panel does this: it starts `glue-lock` when logind announces the sleep and holds the sleep back until the screen is locked. Takes effect at the next sleep, without a restart. |
| `sleep_button` | `true`      | Show a **Sleep** button in the bottom right corner of the lock screen, which suspends the computer without unlocking it first. It is reached with the pointer only, never with the keyboard. Where logind would want a password before it suspends (another user is logged in, say), the lock screen says that the computer could not be put to sleep. |

| Key | What it does |
|-----|--------------|
| Enter | Check the password. |
| Escape | Forget what was typed and start over. |

`glue-lock --preview` shows the lock screen in an ordinary window, without
locking anything; the right password closes it.

## `[idle]`

What happens when nobody touches the computer: no key pressed, the pointer
not moved. glue-panel does this, so no `swayidle` is needed. Times are in
minutes, and a reload (**Super + Shift + R**) applies changes.

| Key          | Default | Meaning |
|--------------|---------|---------|
| `lock`       | `10`    | Lock the screen with `glue-lock` after this many minutes. `0` never locks it. |
| `screen_off` | `15`    | Turn the screens off after this many minutes; the first key or pointer movement turns them back on. Windows stay where they are. `0` leaves the screens on. |

The two are independent: with `screen_off` below `lock` the screens go dark
before the session is locked, with `lock = 0` they go dark and nothing is
locked.

The time does not count while a program asks for the screen to stay on:

- a window that is shown holds a Wayland idle inhibitor (mpv, Firefox
  playing a video, most players and games), or
- a program asked `org.freedesktop.ScreenSaver` on the session bus
  (`Inhibit`), as browsers and games often do. glue-panel is that service
  unless another one already is. When the last such program lets go or
  exits, the time starts over from zero.

Music alone does not keep the screen on.

The password is checked by PAM with the service `glue-lock`
(`/etc/pam.d/glue-lock`). Without that service the one of `swaylock` is
used, then the one of `login`; without any of them glue-lock logs an error
and does not lock. A wrong password takes a moment to be turned down, which
is PAM's delay against guessing.

A security key can unlock the screen with a touch, nothing typed, where the
PAM service `glue-lock-key` (`/etc/pam.d/glue-lock-key`) is set up: pam_u2f
and nothing that asks for a password (`session/glue-lock-key.pam` is an
example). It is checked next to the password, from the moment a key is
pressed or the pointer moves until half a minute after the last of that.
With `cue` among the options of pam_u2f, the line under the ring says when
to touch the key. Rules that ask for a password after all are given up on,
with a warning in the log.

The lock screen uses the colors and the text size of `[panel]`; the ring is
drawn in them too (`foreground` at rest, `accent` for keys and the check),
and is not reached by CSS.
`~/.config/glue/lock.css` is loaded after its built-in style. Useful
selectors: `window.glue-lock`, `.lock-icon`, `.lock-status`, `.lock-status.error`, `.lock-media`,
`.lock-art`, `.lock-track-title`, `.lock-track-artist`, `button.lock-button`,
`button.lock-button.play`, `scale.lock-slider`, `.lock-volume-value`,
`button.lock-sleep`.

## `[monitor."..."]`

Resolution, refresh rate, scale, place and rotation of the monitors. There is
one section per monitor, and gluewm sets what it says when it starts, on a
reload (**Super + Shift + R**) and whenever a monitor is plugged in. The
Displays page of `glue-settings` writes these sections, and asks whether to
keep each change: without an answer within 15 seconds it is taken back, so a
mode the monitor cannot show does no harm.

A section is named after the monitor: its make, model and serial number,
which follow it to whatever socket it is plugged into, or its connector
(`"DP-1"`). `gluectl monitors` prints both for the monitors there are
(`identity` and `name`), with the modes each one offers. When both kinds of
section fit a monitor, the one named after the monitor itself is used.

```toml
[monitor."Dell Inc. DELL U2720Q 7XK2F"]
mode = "3840x2160@60"
scale = 1.5
position = "1920,0"

[monitor."eDP-1"]
scale = 1.25
```

| Key        | Meaning |
|------------|---------|
| `enabled`  | `false` turns the monitor off and takes it out of the desktop; its windows move to another one. A configuration that turns every monitor off is not applied. |
| `mode`     | `"2560x1440@144"`: resolution and refresh rate in Hz, which may be rounded (`@60` also means 59.94). `"2560x1440"` takes the rate the monitor prefers for that size, or else its fastest. A mode the monitor does not offer is not applied (see `gluewm.log`). |
| `scale`    | How large everything is drawn, `0.5` to `4`; fractions such as `1.25` and `1.5` work. |
| `position` | `"x,y"`: the top left corner of the monitor among the others, in the pixels windows are placed in, which are the monitor's pixels divided by its scale. A 3840x2160 monitor at scale 1.5 is 2560x1440 there, so the monitor to its right goes at `"2560,0"`. |
| `rotate`   | `"normal"`, `"90"`, `"180"`, `"270"` (clockwise), or mirrored: `"flipped"`, `"flipped-90"`, `"flipped-180"`, `"flipped-270"`. |
| `vrr`      | Variable refresh rate (adaptive sync), `true` or `false`. |

All of it is optional. What a section leaves out, and a monitor without a
section, is left the way it is: to river's defaults, or to a tool such as
`wlr-randr` or `kanshi`. Use one or the other for a given monitor, not both:
gluewm asks for its settings once per change of the monitors or of the file
and does not fight over them, so whoever comes last wins.

A monitor that is turned on from being off, with no `position` in its
section, is placed to the right of the others. While config.toml has an
error, the monitor sections last read stay in use.

A key or a section that is removed puts the monitor back the way gluewm
found it, for as long as that gluewm runs; after a restart of gluewm alone,
it is the next login that does.

Title bars are drawn for the next whole scale and shown smaller on a monitor
with a fractional one, like every program that does not know fractional
scales; the panel, the lock screen and the other GTK programs draw at the
exact scale.

---

## Window rules

How the windows of an application open is set by rules, kept in their own
file: `~/.config/glue/rules.toml`. There are two ways to make one:

- **From the window menu.** Right click a title bar or a taskbar icon and
  choose **Window rules…**. Arrange the window the way it should open, then
  tick what should stick: the workspace it is on, its mode (maximized,
  snapped to a zone, floating), remembering its size and position, keeping it
  above others, showing it on all workspaces, or having no title bar. A
  ticked entry shows what the rule holds; choosing it again takes it out.
  **Forget these rules** removes the rule.
- **By hand**, for everything the menu does not offer:

```toml
[[rule]]
app_id = "firefox"
workspace = 2
mode = "maximized"

[[rule]]
app_id = "mpv"
above = true
sticky = true
size = [1280, 720]
position = [40, 40]

[[rule]]
app_id = "org.keepassxc.KeePassXC"
title = "Unlock*"
focus = false
```

| Key | Meaning |
|-----|---------|
| `app_id` | Required. The application id of the windows, exactly as `gluectl state` shows it. |
| `title` | Only windows with this title, as it is when they open. `*` stands for any text; without one the whole title has to match. |
| `workspace` | Workspace to open on, counted from 1. The view does not follow: a window sent to another workspace opens there in the background. |
| `output` | Connector name of the monitor to open on (`"DP-1"`, see `gluectl state`). Ignored while that monitor is not connected. |
| `mode` | `"floating"`, `"maximized"` or a snap zone (`"left"`, `"top-right"`, …). Comes before what the window asks for itself and before `remember_windows`. |
| `size` | `[width, height]` of the window content while floating. Applications with a fixed or minimum size have the last word. |
| `position` | `[x, y]` of the window content while floating, from the top left corner of the monitor's work area. |
| `remember_geometry` | `true` opens the window with the floating size and position the last window of the application was closed with. `size` and `position` come first when given too. |
| `above` | Keep the window above others. |
| `sticky` | Show the window on all workspaces. |
| `fullscreen` | Open fullscreen. |
| `minimized` | Open minimized. |
| `titlebar` | `false` takes away the title bar glue draws (the border stays); `true` asks an application that prefers its own title bar for glue's instead, which not all of them honor. The only key that also changes windows that are already open. |
| `focus` | `false` opens the window without giving it the focus. |

Every rule that matches a window counts, and each key is taken from the last
one that sets it; rules with a `title` come after those without, so they
override them. Rules apply once, when a window opens, and dialogs are left
alone. Unknown keys are an error, shown on the panel like a mistake in
`config.toml`; no rules are in use until it is fixed, and the menu does not
write the file meanwhile.

`gluectl reload` reads the file again, and `gluectl rules` prints the rules
in use. When the menu changes a rule the file is written anew: comments in
it are lost, hand-written rules are kept.

---

## Files

| Path | Purpose |
|------|---------|
| `~/.config/glue/config.toml` | Your settings, written by hand or by `glue-settings`. |
| `~/.config/glue/rules.toml` | [Window rules](#window-rules), written by hand or by the window menu. |
| `~/.config/glue/panel.css` | Optional extra panel CSS. |
| `~/.config/glue/calendar.css` | Optional extra calendar CSS. |
| `~/.config/glue/lock.css` | Optional extra lock screen CSS. |
| `~/.config/glue/settings.css` | Optional extra CSS for the settings window (`window.glue-settings`). |
| `~/.local/share/glue/calendar-notes.json` | The notes of the days, written by the calendar. |
| `~/.local/state/glue/window-geometry` | Size and position of the windows whose rule has `remember_geometry`, written by gluewm. |
| `~/.local/state/glue/pinned` | Pinned applications, written by the panel. |
| `~/.local/state/glue/launcher-usage` | How often each application was started from the launcher, written by the panel. |
| `~/.local/state/glue/clipboard.json` | The clipboard history, written by the panel. |
| `~/.local/state/glue/*.log` | Logs of river, gluewm and glue-panel (previous session in `*.log.old`). |
| `$XDG_RUNTIME_DIR/glue-$WAYLAND_DISPLAY.sock` | IPC socket of gluewm. |

Set `GLUE_LOG=debug` in the environment for more detailed logs, or
`GLUE_LOG=warn` / `GLUE_LOG=error` for fewer.
