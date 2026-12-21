# Sim Display v1.2.3

### Security

- **Administrator startup only from a protected folder:** the elevated startup task is now created only when Sim Display is installed under Program Files. A task from an earlier version that points at a user-writable folder is removed the next time Sim Display runs as administrator, and replaced with a normal startup entry.
- **Install for all users:** the installer now lets you choose between a per-user install and an all-users install in Program Files. To get administrator startup back, uninstall, run the new installer, choose "Install for all users", then tick "Start with Windows" while running as administrator.

### Fixes

- A restore hotkey containing non-ASCII characters no longer crashes the app.
- A reused process ID no longer makes `revert.json` look owned by another running copy.
- A corrupt `revert.json` is moved to a backup instead of blocking display switching.
- An expired `revert.json` is kept as a backup instead of being deleted.
- `sim-display enable-all` keeps `revert.json` when another running copy owns it.
- Ctrl+C or closing the window during `sim-display run` restores your displays.
- Quitting waits for window positions to be restored before the app exits.

### Internal

- The command line, engine, tray and GUI now share one restore path.
- Split the GUI pages and engine recovery code into separate files.
- Removed the duplicate dependency audit from CI.
