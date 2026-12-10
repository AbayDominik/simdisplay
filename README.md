# Sim Display

Sim Display is a Windows utility for saving monitor layouts and switching them
automatically when configured games run. It includes a system-tray app and a
command-line tool.

## Features

- Capture and apply monitor profiles, including resolution, refresh rate,
  position, and scaling.
- Create a three-monitor side-by-side profile for a sim-racing setup.
- Optionally turn off other monitors for a configured game or detected
  fullscreen app.
- Resize a game window to span the display layout or a custom rectangle.
- Restore the previous display configuration when a game exits or loses focus.

Display-mode changes can cause the screens to blink briefly. Keep the recovery
option in the tray menu available while testing a new profile.

## Download and install

For a stable build, download `sim-display-windows-x64.zip` from the repository's
**Releases** page and extract it. The archive includes the GUI, command-line
tool, this guide, and the license. A SHA-256 checksum is published alongside
the archive. Pushing a version tag such as `v0.2.0` triggers the release
workflow.

For an unreleased development build, download the `sim-display` artifact from a
successful build in the **Actions** tab. Builds are for 64-bit Windows.

## First run

1. Start `sim-display-gui.exe`. The Overview page shows the current monitor
   arrangement; hover over a display for its full details.
2. Open **Display layouts** and capture your normal layout as `desktop`.
3. If you have three monitors, create a triple profile such as `sim`. Choose a
   resolution and refresh rate supported by all three, then check its preview.
4. Open **Game rules** and add a rule using the process name shown in Task
   Manager's **Details** tab. Select a layout and configure window spanning or
   monitor isolation if needed.
5. Test the rule before relying on it. Use **Restore displays** in the header or
   the tray menu to recover the saved layout.

If a game runs as administrator, Sim Display may also need to be restarted as
administrator to control its window.

## Command line

```text
sim-display.exe current
sim-display.exe list
sim-display.exe capture <name>
sim-display.exe sim-triple <name> [hz] [WxH]
sim-display.exe apply <name>
sim-display.exe isolate [monitor]
sim-display.exe enable-all
sim-display.exe run
```

For example, `sim-display.exe apply sim` applies the saved `sim` profile.

## Files and recovery

Configuration, logs, and the saved recovery layout are stored in
`%APPDATA%\sim-display\` (`config.json`, `log.txt`, and `revert.json`). If an
automatic switch is interrupted, restart Sim Display; it checks for a saved
recovery layout on startup. You can also use **Enable all monitors / restore
layout** to restore the saved layout or re-enable all monitors.

Sim Display runs alongside games; it does not inject into a game or install an
overlay. By default, process checks run once per second and focus checks twice
per second. The GUI redraws at most once per second while focused and less
often when unfocused. It uses OpenGL to draw its own window, not game frames.
Like any running app, it still uses some CPU and memory; zero overhead cannot
be guaranteed.

The app is licensed under GPL-3.0. Display mode changes may briefly blank or
rearrange screens. Keep a recovery path available and test profiles before
using them automatically.

## Build

Install the stable Rust toolchain, then run:

```text
cargo fmt --all -- --check
cargo test --locked
cargo build --release --locked
```

The app uses Windows display-configuration APIs and is intended to run on
Windows.
