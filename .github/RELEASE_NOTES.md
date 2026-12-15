## Sim Display v0.9.7

### What's Changed

- **Logo on All EXEs & Branded Installer:** Regenerated `assets/icon.ico` in standard Windows hybrid format (32-bit BGRA DIB for 16–128 px + PNG for 256 px) and matching `assets/icon-64.rgba` so the logo renders crisply on `sim-display-setup.exe`, `sim-display-gui.exe`, `sim-display.exe` (installed and portable), shortcuts, taskbar, and tray; added branded Inno Setup wizard artwork, full installer `VersionInfo` metadata, and automated CI `RT_GROUP_ICON` verification on all three EXEs.
- **Self-Updater Polish:** Installer upgrades now pass `/DIR` to preserve custom install folders; portable `.zip` upgrades wait for both GUI and CLI binaries and retry file moves/copies against brief antivirus file locks.
- **Settings Backup & Diagnostics:** Added **Open data folder**, **Export config**, validated **Import config**, and **Copy diagnostics** buttons (fully localized in English and Hungarian).

**Full Changelog:** https://github.com/AbayDominik/simdisplay/compare/v0.9.6...v0.9.7
