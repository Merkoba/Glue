I can't write files from this side question (no tools here), so here is the plan as text. Save it as `plan.md` yourself, or ask in the main conversation and it will be written to disk there.

Nothing below has been built or tested yet; the only files in the repo so far are `flake.nix` and `.gitignore`.

```markdown
# glue — implementation plan

## Decisions (confirmed with user)
- gluewm is a window-manager client on **stock river 0.5.2** (river-window-management-v1), not a fork.
- **Rust** everywhere; panel is **GTK4 + gtk4-layer-shell**.
- Snap shortcuts: **numpad keys only** (Win+KP_1..9), regardless of NumLock.
- Launching: **rofi** on a shortcut, plus **pinned apps** on the taskbar.
- Taskbar shows the **current workspace only** (per monitor), plus all-workspace windows.
- **No workspace indicator**, no clock, no start menu.
- **Borders on windows, except maximized** ones. No titlebars.
- Backends (detected on this NixOS/KDE machine): NetworkManager, BlueZ, PipeWire/WirePlumber (pipewire-pulse active), playerctl present.
- GPLv3. Config at `~/.config/glue/config.toml`, overrides over documented defaults.
- Bigger fonts and hit targets throughout.

## Environment
- NixOS, nix 2.35, flakes. `flake.nix` exists: dev shell (rustc 1.99, cargo, pkg-config, gtk4 4.24, gtk4-layer-shell 1.3, libxkbcommon, libpulseaudio, river, grim, wlr-randr, foot) and a package output.
- `git init` done (flakes need tracked files); nothing committed. `git add` new files so the flake sees them.
- River source and protocol XML are in the nix store (`nix build nixpkgs#river.src`). Copy the needed XML into `protocols/`.
- Crate versions: wayland-client 0.31, wayland-scanner 0.31, wayland-protocols 0.32, gtk4 0.11, gtk4-layer-shell 0.9, zbus 6, libpulse-binding 2.30, xkbcommon 0.9, toml 1, serde, serde_json.

## Layout
    Cargo.toml              workspace
    protocols/              river-window-management-v1, river-xkb-bindings-v1,
                            river-layer-shell-v1, river-xkb-config-v1,
                            river-input-management-v1 (+ libinput-config if done)
    crates/glue-common/     config (defaults + TOML overrides), IPC types
    crates/gluewm/          the window manager
    crates/glue-panel/      the panel
    crates/gluectl/         small CLI over the IPC socket
    session/glue-session    runs `river -c` to start gluewm + glue-panel
    session/glue.desktop    wayland-session entry
    docs/CONFIG.md          every default, documented
    README.md, LICENSE (GPL-3.0)

## gluewm
Protocol facts that shape the design:
- All window-management state changes happen inside a manage sequence (`manage_start` → requests → `manage_finish`); rendering state (position, z-order, borders, show/hide) in manage or render sequences. External triggers (IPC) call `manage_dirty`.
- New windows are invisible until `propose_dimensions`; positions go through `river_node_v1.set_position`; z-order via `place_top/above/below`.
- Interactive move/resize: `op_start_pointer`, cumulative `op_delta`, `op_release`, `op_end`. Pointer position arrives via `pointer_position`.
- Keys: `river_xkb_bindings_v1.get_xkb_binding(seat, keysym, mods)` + `enable`. Pointer bindings via `get_pointer_binding`.
- Usable area: `river_layer_shell_output_v1.non_exclusive_area` (the WM must bind river_layer_shell_v1 or layer surfaces — the panel — are refused).
- Keyboard layouts: build an xkb keymap (e.g. `us,latam`) with xkbcommon, pass a sealed fd to `river_xkb_config_v1.create_keymap`, `set_keymap` per keyboard, toggle with `set_layout_by_index`.
- River exposes single-pixel-buffer + viewporter: use them for the snap preview rectangle on a `river_shell_surface_v1`.

Features:
1. Event loop: poll over wayland fd + IPC listener + IPC clients + signals. No async runtime.
2. Outputs, each with its own current workspace (1–4) and work area.
3. Windows: floating; new windows centered (on parent if a dialog), sized by the client, clamped to the work area. `use_ssd` so no client titlebars where possible.
4. Focus on click (`window_interaction`), raise on focus, focus restoration on close/workspace switch.
5. Borders: 2px, muted normally, accent on focus, none when maximized/fullscreen.
6. Snapping: 8 zones + maximize. Keyboard via Win+KP_n (bind both KP_digit and KP_navigation keysyms so NumLock does not matter); Win+KP_5 toggles maximize. Snapping again or dragging away restores the previous floating geometry.
7. Drag snapping: edge/corner detection with comfortable corner zones (config, default roughly 12% of the shorter screen side, clamped), translucent preview, applied on release.
8. Win+left-drag move, Win+right-drag resize; honor client `pointer_move_requested` / `pointer_resize_requested`.
9. Fullscreen requests honored; maximize requests honored.
10. Workspaces: Win+Left/Right switch on the focused output; Win+Shift+Left/Right move the window. Hidden with `hide`/`show`.
11. Flags: always-above (kept in a top z-band), all-workspaces (sticky).
12. Bindings: configurable action table; defaults include close, rofi, terminal, snaps, workspaces, flags, layout toggle, volume keys (wpctl), media keys (playerctl).
13. IPC: Unix socket in `$XDG_RUNTIME_DIR`, JSON lines. WM pushes state (windows with id/app_id/title/pid/output/workspace/flags/focused, outputs, keyboard layout); clients send commands (activate, close, snap, toggle flags, move to workspace, switch workspace, next layout, reload config).
14. Robustness: never panic on protocol events, handle output/seat removal, clamp windows back on-screen when outputs change, survive panel absence.
15. Optional: tap-to-click / natural scroll via river-libinput-config-v1 (`[input]` section).

## glue-panel
- One bottom layer-shell bar per monitor, exclusive zone, dark theme via CSS, large height/fonts (config).
- Taskbar: icon-only, wider buttons, pinned apps + windows of that monitor's current workspace, focused indicator, click to activate/minimize-free toggle, middle-click to close or launch new.
- Playing indicator: MPRIS players matched to windows by desktop entry / pid; small overlay icon.
- Context menu: desktop-file actions, MPRIS controls (prev/play-pause/next) where applicable, pin/unpin, always above, all workspaces, move to workspace 1–4, close.
- Tray (right): StatusNotifierWatcher + host over D-Bus (zbus), with dbusmenu menus.
- Volume: text `Vol: 88%`, libpulse subscription for live updates, wheel to change, click to mute.
- Wi-Fi applet: NetworkManager D-Bus — list networks with signal/security, connect (password prompt), disconnect, toggle radio. Layer surface needs on-demand keyboard for the password entry.
- Bluetooth applet: BlueZ D-Bus — power toggle, paired/nearby devices, connect/disconnect, scan.
- Keyboard layout: text button (`us` → `lat`), click toggles via WM IPC.
- Pinned list persisted in a state file; can also be seeded from config.

## Config and docs
- `glue-common` holds a single `Config` struct with `Default`; user TOML is deserialized as partial overrides and merged.
- `docs/CONFIG.md` documents every key with its default; keep it generated from or tested against the defaults so it cannot drift.

## Order of work
1. Workspace scaffold, protocols, glue-common (config + IPC types).
2. gluewm core: connect, outputs, windows, focus, borders, placement.
3. Snapping (keys), maximize, workspaces, flags, bindings, spawn.
4. Pointer move/resize, drag snapping + preview.
5. IPC + gluectl; keyboard layouts.
6. Panel shell + taskbar + pinning + context menu.
7. Volume, layout button, MPRIS.
8. Tray, Wi-Fi, Bluetooth.
9. Session script, desktop entry, README, CONFIG.md, LICENSE.

## Testing
- Headless: `WLR_BACKENDS=headless river -c ...` inside `nix develop`, spawn `foot` clients, drive and assert through `gluectl`, screenshot with `grim`.
- Nested: run `river` inside the current KDE Wayland session for manual checks.
- Multi-monitor cannot be tested on real hardware here; use multiple headless outputs.

## Notes
- River upstream has a strict no-LLM policy for contributions, including bug reports. That does not affect building a separate WM, but do not file AI-written issues or patches there.
```