# Glue

A fast, opinionated floating desktop for Wayland.

![](img/screenshot.jpg)

- **gluewm** – a window manager for the [river] compositor. Windows float.
  Nothing is tiled automatically, but any window can be snapped to a half or
  a quarter of the screen by dragging it to an edge or with the numpad.
- **glue-panel** – a dark bottom panel: icon-only taskbar, system monitors,
  tray, keyboard layout, Wi-Fi, Bluetooth, battery, clock and volume. It also
  draws the wallpaper.
- **gluectl** – command line control and scripting, and a guide to all of
  it for an AI assistant (`gluectl ai`).
- **glue-calendar** – a calendar window: months, what there is to know
  about a day (week, moon phase, zodiac signs, season) and a note for
  every day.
- **glue-lock** – the lock screen: a ring that answers your typing, and
  buttons for what is playing and the volume.
- **glue-settings** – a settings window: everything in the config file
  with a control of its own, and the key bindings.

No animations, no clock, no start menu. Applications that draw their own
header keep it; the others get a plain title bar (drag to move, double-click
to maximize, buttons to minimize, maximize and close) and edges that can be
dragged to resize. Text and click targets
are deliberately large.

glue is licensed under the GNU General Public License, version 3 only. See
[LICENSE](LICENSE).

[river]: https://codeberg.org/river/river
[crane]: https://github.com/ipetkov/crane

## How it works

river (0.4 or newer) is a compositor that leaves all window management policy
to a separate program. gluewm is that program: river draws and handles input,
gluewm decides where windows go. glue runs on an unmodified river.

This split is also what makes the desktop robust. If gluewm or the panel ever
crashes, river and all your applications keep running, and `glue-session`
restarts the crashed part within a second.

## Using it

### Snapping

Drag a window (hold **Super** and drag anywhere in it with the left mouse
button, or use the application's own header bar) until the pointer reaches a
screen edge:

| Drag the pointer to | Result              |
|---------------------|---------------------|
| top edge            | top half            |
| bottom edge         | bottom half         |
| left / right edge   | left / right half   |
| near a corner       | that quarter        |

A translucent rectangle shows where the window will land before you let go.
A corner counts when the pointer touches an edge within 200 px of the corner,
so you can slide into it along either edge. While moving or resizing, window
edges stick lightly to the screen edges and the panel. Dragging a snapped or maximized
window pulls it loose at its previous floating size.

Maximized and snapped are remembered per application: a new window opens the
way the last window of that application was left (`remember_windows` in
`[general]` turns this off). A [window rule](#window-rules) says it once
and for all.

The numpad does the same from the keyboard, laid out like the screen:

```
Super + 7  top-left      Super + 8  top half      Super + 9  top-right
Super + 4  left half     Super + 5  maximize      Super + 6  right half
Super + 1  bottom-left   Super + 2  bottom half   Super + 3  bottom-right
Super + 0  center (and un-snap)
Super + +  grow, centered           Super + -  shrink, centered
```

`Super + 5` toggles: press it again to restore. The bindings work with
NumLock on or off. `Super + +` and `Super + -` (numpad, or `=` and `-` on the
main block) put the window in the middle of the screen and make it a step
larger or smaller each time, until it is comfortable. So does the mouse
wheel over the panel while **Super** is held: up grows the focused window,
down shrinks it.

### Windows

| Keys                         | Action                                   |
|------------------------------|------------------------------------------|
| Super + left drag            | move window                              |
| Super + right drag           | resize from the nearest corner           |
| Super + Q, Alt + F4          | close                                    |
| Super + Backspace            | maximize / restore                       |
| Super + F                    | fullscreen                               |
| Super + M                    | minimize (click its panel icon to return)|
| Super + D                    | show the desktop                         |
| Super + A                    | keep above other windows                 |
| Super + S                    | show on all workspaces                   |
| Alt + Tab, Alt + Shift + Tab | window switcher: hold Alt, let go to pick |

Windows have a thin border, accent colored on the focused one. Maximized and
fullscreen windows have none, and neither do floating windows that draw their
own title bar and shadow. Focus follows clicks.

### Window menu

A right click on a title bar, or on a window's icon on the panel, opens the
menu of the window. **Snap…** in it shows the places the numpad bindings put
a window at, as small pictures of the screen to click on: the halves and
quarters around, and the middle, which floats the window centered.

### Window rules

**Window rules…** in the menu of a window sets how the windows of that
application open from now on: put the window where and how you want it, then
tick what should stick.

- **Open on workspace N**: the workspace the window is on.
- **Open maximized / snapped … / floating**: the mode it is in.
- **Remember size and position**: open where the last window was closed.
- **Keep above others**, **Show on all workspaces**.
- **No title bar**.

The rules are kept in `~/.config/glue/rules.toml`, where more can be written
by hand: a monitor, a fixed size and position, fullscreen, minimized, not
taking the focus, and rules for windows with a certain title. See
[docs/CONFIG.md](docs/CONFIG.md#window-rules).

### Workspaces

There are four. Every monitor has its own current workspace and switches
independently of the others.

| Keys                          | Action                                     |
|-------------------------------|--------------------------------------------|
| Super + Left / Right          | previous / next workspace                  |
| Super + Shift + Left / Right  | take the focused window along              |
| Super + Ctrl + Left / Right   | move the focused window to another monitor |

Keyboard actions apply to the monitor that has the focused window, or the
one the pointer is on if you moved the pointer to another monitor since.

### Programs and session

| Keys               | Action                         |
|--------------------|--------------------------------|
| Super + Space      | application launcher           |
| Super + Return     | terminal (`alacritty`)         |
| Super + ,          | settings (`glue-settings`)     |
| Print              | screenshot of a region (`jabo region`) |
| Ctrl + Print       | screenshot of a window (`jabo window`) |
| Ctrl + Shift + Print | screenshot of a monitor (`jabo monitor`) |
| Ctrl + `           | clipboard history              |
| Super + Shift + Backspace | next keyboard layout    |
| Super + L          | lock the screen (`glue-lock`)  |
| Super + Shift + R  | reload `config.toml`           |
| Super + Shift + P  | restart the panel              |
| Super + Shift + E  | end the session                |

Volume and media keys work out of the box (through `wpctl` and `playerctl`),
and so do the brightness keys of a laptop (through `brightnessctl`); the
brightness also has a slider on the Displays page of the settings window.

#### Monitor brightness

The Displays page also has a brightness slider on the card of every monitor
that can be asked for it over DDC/CI, which is how a monitor on a cable is
dimmed. It runs `ddcutil`, and takes the `i2c-dev` kernel module loaded and
`/dev/i2c-*` open to your user: ddcutil's udev rule (`60-ddcutil-i2c.rules`)
does that for whoever is logged in, as does membership of the `i2c` group
where the distribution has one. The NixOS module sets all of it up
(`programs.glue.monitorBrightness`, on by default). `ddcutil getvcp 10` tells
whether a monitor answers; some need DDC/CI turned on in their own menu.

### The panel

- **Taskbar** – the windows of the workspace shown on that monitor. Click to
  bring a window to the front, click the active one to minimize it, middle
  click to close it. A small speaker marks applications that are
  playing audio.
- **Right click on a taskbar icon** – media controls (for MPRIS players such
  as music players and browsers) with a slider for the player's own volume
  when it has one, the application's own actions from its
  desktop file, pin/unpin, *keep above others*, *show on all workspaces*,
  move to workspace, maximize, minimize, close.
- **Show desktop** – **Super + D**, or a right click on the clock and volume
  at the right end of the panel. The first time minimizes every window
  except the focused one, the second time that one too. With the focused
  window maximized or fullscreen, which hides the others anyway, everything
  is minimized at once. Also the `show-desktop` action.
- **Pinned applications** stay on the panel when closed and start with a double click.
  Drag one sideways to change their order.
- **Wallpaper** – glue comes with one. Set `wallpaper` in the `[desktop]`
  section of the config for your own (or `""` for a plain color), and
  `wallpaper_3` and the like for a different one on single workspaces.
  Or drop an image file on the desktop, or pick one with the faint button
  in its top right corner: a menu asks whether it is for all workspaces or
  only the current one, and the choice is written to the config. On a
  workspace with a wallpaper of its own, the button also offers to go back
  to the global one.
  Clicking the empty desktop closes any open panel menu.
- **System monitors** – plain text, updated every 3 seconds: `CPU 12%`,
  `RAM 41%`, the CPU temperature (`48°`), and the download and upload rate in
  Mbps (`↓ 12.4`, `↑ 0.3`) of the connection in use (Wi-Fi or Ethernet, not
  VPN tunnels). Hover one for details; click one for `htop` in a
  terminal, or `nethogs` on the network ones (`monitor_command` and
  `network_command` in the config). Each is a module of its own (`cpu`,
  `ram`, `temp`, `net-down`, `net-up`), so any of them can be removed.
- **Tray** – StatusNotifier items with their menus.
- **Keyboard layout** – click to switch (`us` / `lat` by default).
- **Wi-Fi** (the network indicator) – an icon that shows the connection:
  Wi-Fi, Ethernet, a VPN, connecting, no internet, or not connected. Hover for which network or VPN. Click for the list of Wi-Fi
  networks, click one to connect or disconnect. Saved networks can be
  forgotten with the bin icon. Uses NetworkManager.
- **Bluetooth** – an icon that shows whether it is off, on or has a device
  connected; hover for which. Click for devices, click one to pair, connect or disconnect. Uses
  BlueZ.
- The two icons follow NetworkManager and BlueZ through change
  notifications, so nothing is polled: the panel only hears from them when
  a connection comes or goes. Networks and devices are only scanned for and
  listed while a popup is open.
- **Battery** – on laptops, an icon and the percentage; hover for the time
  left. A notification warns at 15% and again at 5% (`battery_low` and
  `battery_critical` in the config). Hidden on machines without a battery.
- **Clock and volume** – one element at the end of the panel, which shows
  no time but the volume (`Vol: 88%`). Click it for the **main menu**: the date
  and the time, down to the second (`26th October 2026`, `1:32:33 pm`), and
  for what has no place of its own on the panel: click the date and time
  for the calendar; left of them are the launcher, the clipboard history
  and show desktop, and under those the settings, a mixer (`mixer_command`,
  `pwvucontrol` by default) and the lock; right of them are your files, a
  terminal (the one of `[launcher] terminal`) and a screenshot
  (`screenshot_command`, `jabo region` by default), and under those a system
  monitor (`monitor_command`, `htop` by default), a network monitor
  (`network_command`, `nethogs` by default) and **About**, which shows the version,
  the windows, workspace and uptime as they change, and what the machine
  is (system, kernel, processor, memory, disk, displays), with a button
  that copies all of it for a bug report, and a reminder of `gluectl ai`
  (see [gluectl](#gluectl)); below them is the
  notification history, and at the bottom **Exit**: click it for Lock,
  Log out, Sleep, Reboot and Shut down (the last three need logind). Scroll over it to change the
  volume, middle click to mute, right click to show the desktop. When it is
  the last module, it reaches into the screen corner, and scrolling
  anywhere in the bottom-right corner (right of its left edge) changes the
  volume too. Uses the PulseAudio API, which PipeWire provides.
- **Launcher** – **Super + Space** puts a search field in the middle of the
  focused monitor: type a few letters of an application's name (or of what
  it is, like "browser"), pick with Up/Down and start it with Enter. Escape
  or a click beside it closes it. Applications you start often come first.
  See `[launcher]` in the config.
- **Clipboard history** – the panel keeps the texts you copy. **Ctrl + `**
  (or the button in the main menu) lists them, newest first: type to search, Enter to copy one again,
  Shift + Delete to forget one. Links show the title of their page, which
  Shift + Enter copies. Images, files and what password managers mark as
  secret are not kept. See `[clipboard]` in the config; `enabled = false`
  leaves the job to another clipboard manager.
- **Notifications** – the panel is the session's notification service
  (`org.freedesktop.Notifications`), so `notify-send` and applications just
  work, with no other daemon. Popups appear in a corner of the focused
  monitor: click one to go to the window it came from, the
  cross to dismiss it. Past notifications are listed in the main menu,
  next to a do-not-disturb switch (critical notifications still pop up).
  See `[notifications]` in the config; `enabled = false` leaves the job to
  mako, dunst or another daemon.
- **Password prompts** – the panel is the session's polkit authentication
  agent, so `pkexec` and programs that need administrator rights get a
  password dialog with no other agent installed. It needs polkit itself,
  which practically every distribution has running. See `[polkit]` in the
  config; `enabled = false` leaves the job to another agent.

### The calendar

`glue-calendar` opens with a click on the date and time in the main menu, from
the launcher, or from a binding of your own (`"Super+c" = "spawn glue-calendar"`).
Starting it again brings the window that is up to the front.

- The month of the selected day, with the month before and the month after
  below it. Today has a ring, weekends are green, days with a note have a dot.
  Month and weekday names follow your locale.
- **Arrow keys** move by day and week, **Page Up / Page Down** by month
  (with **Shift** by year), **Home** goes to today; the mouse wheel over
  the months turns them, and a click picks a day.
- For the selected day: the day of the year and the days left in it, the
  ISO week, the distance from today, the moon (drawn, with its phase and how
  much of it is lit), the next new and full moon, the zodiac signs the sun
  and the moon are in, the season, and the next equinox or solstice. All of
  it is computed for your time zone; times are good to a few minutes, so a
  phase that falls right at midnight can show on the neighbouring day.
- **Notes**: click a day and type in the box (or press **Enter**; **Escape**
  goes back to the days, and closes the window from there). Notes are saved
  as you type, in `~/.local/share/glue/calendar-notes.json`. Emptying a
  note removes it.

See `[calendar]` in the config for the first day of the week, the weekend
days, the week numbers and the hemisphere.

### The lock screen

**Super + L** locks the session with `glue-lock`: the wallpaper of the
desktop, blurred and dimmed, with a ring in the middle. There is no visible
password field: just type. Every key lights up an arc somewhere on the ring
(orange for a key that erases), which shows that the typing arrives without
showing how much was typed. Press **Enter** to unlock; while the password is
checked an arc goes round, and a wrong one turns the ring red and shakes it.
**Escape** starts over.

- At the bottom is what is playing, with **previous / play / next**, and the
  **volume** of the default output (drag the slider or turn the wheel over
  it; the speaker mutes). Music can be paused, skipped and turned down
  without unlocking. Any player that speaks MPRIS shows up there, the same
  ones the taskbar has media buttons for. The **album art** of the track is
  next to its title when the player has one for it; a track without art
  (or with a blank stand-in for it) shows its title alone.
- Every monitor shows the lock screen, and the password can be typed on any.
- `glue-lock --preview` shows it in an ordinary window and locks nothing: to
  look at it, and to see that it takes your password before you rely on it.

The password is checked by PAM, by the rules of the service `glue-lock`
(see [Installing](#installing)); where that one is not set up, by those of
`swaylock` or of `login`. With none of them glue-lock does not lock at all,
rather than lock a screen that nobody could unlock.

A **security key** (a YubiKey, anything pam_u2f takes) can unlock the screen
too, with a touch and nothing typed. That is a second PAM service,
`glue-lock-key`, which is optional (see [Installing](#installing)). The key
is asked for once somebody is at the lock screen (a key pressed, the pointer
moved) and for half a minute after they last did something, so it does not
blink at an empty room; the line under the ring then says to touch it. The
password works all the while, each of the two checked by its own rules.

It is the compositor that keeps the session locked, not glue-lock: should
the lock screen ever die, the screen stays locked. To get back in, log in on
a TTY (Ctrl + Alt + F3) and start another one on the session's display,
`WAYLAND_DISPLAY=wayland-1 glue-lock` (the name is that of the `wayland-N`
socket in `$XDG_RUNTIME_DIR`), then unlock as usual.

The screen is also locked before the computer sleeps, so that it wakes up
asking for the password (`on_sleep` in `[lock]` turns that off). The
**Sleep** button in the corner of the lock screen suspends the computer
without unlocking it first (`sleep_button` turns it off).

After ten minutes without a key pressed or the pointer moved the screen
locks by itself, and after fifteen the screens are turned off, unless
something asks for the screen to stay on (a video that is playing, a call).
`[idle]` in the config sets the times, or turns either off.

See `[lock]` in the config to leave out the wallpaper or the media buttons.

## Installing

### Requirements

At run time: [river] 0.4 or newer, and for the full experience
[`jabo`](#recommended-software) (screenshots), `curl` (titles of copied links), `wpctl` (WirePlumber), `playerctl`, `brightnessctl` (laptops), `ddcutil` (monitor brightness), NetworkManager and BlueZ. An icon theme
with symbolic icons (Adwaita, Breeze, Papirus, ...) should be installed.

Password prompts need polkit running as a system service, with its
`polkit-agent-helper-1` (setuid, or started through its systemd socket).
Most distributions set that up already; it cannot come from the glue
package, since the helper needs root. Without polkit the panel logs a
warning and everything else works.

The lock screen checks the password with PAM and wants a service of its
own, `/etc/pam.d/glue-lock` (below for NixOS and for other distributions).
Unlocking with a security key takes a second one, `/etc/pam.d/glue-lock-key`,
and pam_u2f set up for your user.

To build: Rust 1.93 or newer, pkg-config, and the development files of
wayland, libxkbcommon, GTK 4, gtk4-layer-shell (1.2 or newer, for its
session lock library), libpulse and PAM.

### NixOS / Nix

The repository is a flake.

```sh
nix build            # builds ./result with gluewm, glue-panel, gluectl, glue-calendar, glue-lock, glue-settings, glue-session
nix flake check      # runs the tests
nix develop          # shell with everything needed for `cargo build`
```

The package is built in steps ([crane]): the dependencies are compiled once
and kept in the store until `Cargo.lock` or a `Cargo.toml` changes, so a
rebuild after a change only compiles glue's own crates, and a change to the
session files or the docs compiles nothing.

While hacking, `cargo build --profile quick` gives optimized binaries in
`target/quick/` that rebuild in about a second (`--release` takes longer,
with fewer codegen units and no incremental compilation). The dev shell
links with `mold`.

To try your changes, run `scripts/dev-session [debug|quick|release]` from a
TTY (or inside another session, where river opens as a window). It enters
the dev shell, builds, and starts a session using the fresh binaries with
debug logging. After rebuilding, `pkill glue-panel` or `pkill gluewm` makes
the session restart that part with the new binary.

To get a "glue" entry in your display manager, add the flake as an input of
your system configuration and enable its module:

```nix
# flake.nix:  inputs.glue.url = "path:/path/to/gluewm";   (or a git URL)
{ inputs, ... }:
{
  imports = [ inputs.glue.nixosModules.default ];
  programs.glue.enable = true;
  # Optional: unlock with a touch of a security key (security.pam.u2f set
  # up, with `cue` for the hint on the lock screen).
  # programs.glue.securityKeyUnlock = true;
}
```

That installs the package (and `playerctl` and `brightnessctl`, for the media and brightness keys), registers
the session and `glue-session.target`, adds the lock screen's PAM service,
and enables polkit, the portal backends of the session and screen sharing.
Screen sharing (OBS, browsers) goes through xdg-desktop-portal-wlr, set to
share the first monitor without asking; to pick a monitor instead, set
`xdg.portal.wlr.settings.screencast.chooser_type` (and a picker: slurp,
wofi, rofi, ...), or turn the portal off with
`programs.glue.screenSharing = false`. It also sets up the
[brightness of monitors](#monitor-brightness) (`ddcutil`, `i2c-dev`, access
to the i2c buses), unless `programs.glue.monitorBrightness = false`. `programs.glue.package` takes another
build of glue.

<details>
<summary>The same without the module</summary>

```nix
{ inputs, pkgs, ... }:
let glue = inputs.glue.packages.${pkgs.stdenv.hostPlatform.system}.default; in
{
  environment.systemPackages = [ glue pkgs.playerctl pkgs.brightnessctl ];
  services.displayManager.sessionPackages = [ glue ];
  # glue-lock needs a PAM service to check the password.
  security.pam.services.glue-lock = { };
  # Optional: unlock with a security key. Key only: no password module.
  # security.pam.services.glue-lock-key = { u2f.enable = true; unixAuth = false; };
  # The panel's password prompts need the polkit daemon and its helper.
  security.polkit.enable = true;
  # Portal backends of the session (glue-portals.conf), wallet included.
  xdg.portal.configPackages = [ glue ];
  xdg.portal.extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
  # Screen sharing, sharing the first monitor without asking.
  xdg.portal.wlr.enable = true;
  xdg.portal.wlr.settings.screencast.chooser_type = "none";
  # glue-session.target, which brings up graphical-session.target (the
  # portal service and other session services only start with it).
  systemd.packages = [ glue ];
}
```

</details>

To see the password dialog, run this in a terminal of the session (the
syntax is for bash; in fish the shell's process is `$fish_pid`):

```sh
pkcheck --action-id org.freedesktop.policykit.exec --process $$ --allow-user-interaction
```

### Other distributions

```sh
cargo build --release
sudo install -Dm755 target/release/gluewm target/release/glue-panel \
    target/release/gluectl target/release/glue-calendar target/release/glue-lock \
    target/release/glue-settings session/glue-session -t /usr/local/bin
sudo install -Dm644 session/glue-lock.pam /etc/pam.d/glue-lock
# Optional, to unlock with a security key (read the file first):
# sudo install -Dm644 session/glue-lock-key.pam /etc/pam.d/glue-lock-key
sudo install -Dm644 session/org.glue.Calendar.desktop session/org.glue.Settings.desktop \
    -t /usr/local/share/applications
sudo install -Dm644 img/org.glue.Calendar.svg img/org.glue.Settings.svg \
    -t /usr/local/share/icons/hicolor/scalable/apps
sudo install -Dm644 session/glue.desktop -t /usr/local/share/wayland-sessions
sudo install -Dm644 session/glue-portals.conf -t /etc/xdg/xdg-desktop-portal
sudo install -Dm644 session/glue-session.target -t /usr/local/lib/systemd/user
```

`glue-session.target` is what starts systemd's `graphical-session.target`
for the session. Without it `xdg-desktop-portal` does not start, so there
are no portals (file dialogs and screen sharing of sandboxed applications)
and GTK/libadwaita applications ignore a dark color scheme.

Screen sharing needs `xdg-desktop-portal-wlr` installed, and one of the
pickers it knows (slurp, wmenu, wofi, rofi, bemenu) in the `PATH` of its
service, or `chooser_type = none` under `[screencast]` in its configuration
(see `xdg-desktop-portal-wlr(5)`).

### Wallet

glue has no password store of its own; it uses the one you install.
Browsers, mail clients and anything else that saves passwords talk to it
over D-Bus (`org.freedesktop.secrets`), sandboxed applications through the
Secret portal, which `glue-portals.conf` points at KWallet, or at
gnome-keyring when KWallet is not installed.

With **KWallet** (the `kwallet` and `kwallet-pam` packages), the wallet is
opened with your login password when the display manager's PAM
configuration loads `pam_kwallet5.so`, and `glue-session` then tells the
wallet daemon about the session, as Plasma would. On NixOS that is

```nix
security.pam.services.sddm.kwallet.enable = true;   # or your display manager
```

which a system with Plasma enabled already has. It only works when the
wallet is named `kdewallet`, has the same password as your login, and you
log in by typing that password (not with autologin, a fingerprint or a
security key). Otherwise, or when starting from a TTY, the wallet asks for
its password the first time something needs it.

Applications that are not from KDE reach KWallet through `ksecretd`, which
the PAM module starts. Without the PAM module, start it with the session:
`autostart = ["ksecretd"]` in the config.

To check, in a terminal of the session (`secret-tool` is part of
libsecret):

```sh
secret-tool store --label=test glue test    # asks for a value to store
secret-tool lookup glue test                # prints it, with no prompt
secret-tool clear glue test
```

### Starting

Pick **glue** in your display manager, or run `glue-session` from a TTY.
To try it inside an existing Wayland or X11 session, run `glue-session`
there: river opens as a window.

Logs are written to `~/.local/state/glue/` (`river.log`, `gluewm.log`,
`glue-panel.log`).

## Recommended software

glue is a desktop, not a set of applications. These are separate programs
made to be used with it; none is required.

| Program | What it is |
|---------|------------|
| [Jabo](https://github.com/Merkoba/Jabo) | Screenshots of a region, a window or a monitor, saved and copied with no window in between. The Print keys and the screenshot button in the main menu run it by default, and it asks gluewm where the windows are. |
| [Timba](https://github.com/Merkoba/Timba) | A small, fast image viewer: one window per image, native Wayland, animated GIFs. |

### KDE applications

glue brings no file manager, editor or archiver, and is set up so that
KDE's fit in: [Dolphin](https://apps.kde.org/dolphin/) and the rest of the
KDE applications look and behave here as they do in Plasma. What the
session does for them:

- **Title bars.** KDE and Qt applications leave their decoration to the
  desktop, and gluewm draws it: the same title bar and resize edges on
  every one of them. Applications that draw their own header keep it.
- **Look.** `glue-session` loads the KDE platform theme for Qt
  (`QT_QPA_PLATFORMTHEME=kde`, unless you set another), so Qt applications
  take their colors, icons and fonts from `~/.config/kdeglobals`, e.g.
  Breeze Dark. It needs the `plasma-integration` package; without it Qt
  falls back to its plain light look.
- **File dialogs.** The file chooser is KDE's when
  `xdg-desktop-portal-kde` is installed, so opening and saving a file
  looks like Dolphin in every application that asks the portal; the GTK
  one is used otherwise.
- **Passwords.** KWallet is the preferred password store, opened with
  your login password as in Plasma (see [Wallet](#wallet)).
- **Tray.** The panel's tray speaks StatusNotifierItem, the protocol of
  Plasma's tray, with the menus of the items.
- **Clipboard.** What a password manager marks as secret the KDE way
  (`x-kde-passwordManagerHint`) is kept out of the clipboard history.

None of it needs Plasma itself installed, only the packages named above.

## Configuration

Everything works without a config file. To change something, open the
settings window: **Super + ,**, the settings button in the main menu, or
"Glue Settings" in the launcher (`glue-settings`). It has a control for
every setting and a search over all of them, and a page for the key
bindings, where a binding gets new keys by pressing them. Changes apply as
you make them. It writes `~/.config/glue/config.toml` for you: only what
differs from the defaults, with the comments you put in the file left alone.
Changes to the panel show after a panel restart, which the window offers.
Its Displays page sets the resolution, refresh rate, scale, rotation and
place of each monitor (the `[monitor."..."]` sections), and takes a change
back unless it is confirmed, so no `wlr-randr` or `kanshi` is needed.

The file can be written by hand just as well, containing only the settings
you want to override, for example:

```toml
[appearance]
border_width = 3

[bindings]
"Super+Return" = "spawn konsole"
"Super+q" = "none"          # remove a default binding

[panel]
pinned = ["firefox", "org.kde.dolphin"]
```

All settings and their defaults are documented in
[docs/CONFIG.md](docs/CONFIG.md). `gluectl default-config` prints the
complete default file. A mistake in the file never breaks the session: glue
falls back to the defaults and shows a warning with the reason on the panel.
`gluectl check` names the mistake too, and works without a session.

Apply changes with `gluectl reload` (or Super + Shift + R); that includes
the wallpaper and the [window rules](#window-rules) of `rules.toml`. Panel settings need a panel restart: `pkill glue-panel`.

The panel's look can be adjusted further with GTK CSS in
`~/.config/glue/panel.css`.

## gluectl

```sh
gluectl snap left                # any action from config.toml works
gluectl workspace 3
gluectl -w 12 toggle-above       # act on a specific window id
gluectl state                    # windows, monitors, workspaces as JSON
gluectl watch                    # one JSON line per change, for scripts
gluectl layout                   # where the monitors and the windows on screen are, as JSON
gluectl rules                    # the window rules in use, as JSON
gluectl monitors                 # the monitors, the modes they offer and how they are set, as JSON
gluectl check                    # whether config.toml and rules.toml have a mistake (exit status 1 if so)
gluectl ai                       # a guide to glue for an AI assistant
```

The same socket (`$XDG_RUNTIME_DIR/glue-$WAYLAND_DISPLAY.sock`, one JSON
object per line) is what the panel uses; see
`crates/glue-common/src/ipc.rs` for the message format.

### With an AI assistant

When an AI assistant helps you with glue (changing a setting, writing a
window rule, scripting with `gluectl`), start with:

> Run `gluectl ai` first.

It prints a guide written for the assistant, from the version that is
installed: what glue is made of, how settings are changed and what applies
them, every command and action, how to read `gluectl state`, what to be
careful with (ending the session, acting on the focused window), and where
the files of this machine are. `gluectl check` is what the assistant, or
you, runs after an edit by hand: it names a mistake in `config.toml` or
`rules.toml` and fails when there is one, without needing a session.

## Status and limits

- Developed and tested on a single monitor. The multi-monitor code paths
  (independent workspaces, a panel per monitor, moving windows between
  monitors, hot-plugging, the monitor settings of several monitors) are
  written but have not been exercised on real hardware yet. Monitors are
  placed by typing coordinates; there is no picture to drag them around in.
- Bluetooth pairing covers devices that need no PIN or only a confirmation
  (headphones, speakers, mice, most keyboards). Confirmations are accepted
  automatically for pairings you start from the panel.
- Wi-Fi supports open, WPA2 and WPA3 personal networks. Enterprise (802.1X)
  networks must be created once with `nmtui` or `nm-connection-editor`;
  afterwards they connect from the panel like any saved network.
- Window positions are not remembered across a restart of gluewm itself;
  windows are re-centered in that case.

## Repository layout

```
crates/glue-common   configuration (with the embedded defaults), action grammar, IPC types
crates/gluewm        the window manager
crates/glue-services what the GTK programs share: D-Bus helpers, media players, volume
crates/glue-panel    the panel
crates/gluectl       command line client
crates/glue-calendar the calendar
crates/glue-lock     the lock screen
crates/glue-settings the settings window
protocols/           river's Wayland protocol definitions (MIT licensed, from river)
session/             glue-session launcher, display manager entry, PAM services of the lock screen
docs/CONFIG.md       configuration reference
```

Note for contributors: the river project does not accept AI-assisted
contributions or bug reports. glue was written with AI assistance, so please
verify and report river issues yourself rather than forwarding generated text.
