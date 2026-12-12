# Sim Display

Windows utility for saving monitor layouts and switching them automatically when games run, with a system-tray UI and CLI.

## Features
- Capture and apply monitor profiles (resolution, refresh rate, position, and DPI scaling).
- Create uniform or mixed-resolution three-monitor profiles.
- Confirm before replacing or deleting saved display profiles.
- Optionally turn off other monitors when configured games run.
- Resize game windows to span the display layout or a custom rectangle.
- Restore displays on game exit, optionally on Alt-Tab.
- Optional emergency restore hotkey, unbound by default.
- Automatic engine crash recovery and UWP/Xbox process matching.
- Full English and Hungarian localization.
- Built-in GitHub Releases update checker and SHA-256-verified self-updater.

## Download and install

Download `sim-display-setup.exe` or the portable ZIP from the Releases page. SHA-256 checksums are published alongside both files.

Executables are currently unsigned, so Windows may show a SmartScreen warning.

## Command line

`sim-display.exe current | list | capture <name> | sim-triple <name> [hz] [WxH] [sideWxH] | apply <name> | restore | isolate [monitor] | enable-all | run`

Configuration, logs, and recovery state are stored in `%APPDATA%\sim-display\`.

Licensed under GPL-3.0.
