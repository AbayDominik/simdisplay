# Sim Display

Windows utility for saving monitor layouts and switching them automatically when games run, with a system-tray UI and CLI.

## Features
- Capture and apply monitor profiles (resolution, refresh rate, position, and DPI scaling).
- Create uniform or **mixed-resolution** three-monitor profiles (e.g., 1440p center + 1080p sides), or test single-monitor isolation before saving a rule.
- Confirm before replacing or deleting a saved display profile, and prevent deleting a profile while a game rule still uses it.
- Optionally turn off other monitors for a configured game or detected fullscreen app, with customizable allowlists and exceptions.
- Resize a game window to span the display layout or a custom rectangle, capture coordinates directly from a running game window, or trigger **Resize window now**.
- Restore displays on game exit, optionally on Alt-Tab, or via an optional global emergency restore hotkey (unbound/disabled by default).
- Automatic engine crash recovery, UWP/Xbox process matching, and full English & Hungarian (`Magyar`) localization.
- Built-in GitHub Releases update checker and SHA-256-verified self-updater (with optional idle auto-update).

## Download and install
Download **`sim-display-setup.exe`** (or the portable ZIP) from the **Releases** page; a SHA-256 checksum is published alongside both files. Executables are currently unsigned, so Windows may show a SmartScreen warning on first run.

## Command line
`sim-display.exe current | list | capture <name> | sim-triple <name> [hz] [WxH] [sideWxH] | apply <name> | restore | isolate [monitor] | enable-all | run`

Configuration, logs, and recovery state are stored in `%APPDATA%\sim-display\`. Licensed under GPL-3.0.
