## What's Changed

### Security
* **Authenticated Local IPC**: Added a per-session random authentication token between the background service and UI process, capped incoming IPC line lengths, and rejected HTTP `GET`/`POST` probes.
* **Hardened Self-Update Staging**: Moved update staging out of world-writable `%TEMP%` into ACL-locked `%ProgramData%` / `%LOCALAPPDATA%` and re-verified the downloaded asset's SHA-256 checksum inside the update helper right before installation.

### Bug Fixes
* **Best-Effort DPI & Safe Layout Restore**: Prevented DisplayConfig DPI read/write failures from aborting layout switches or triggering unnecessary resolution rollbacks, and ensured failed restores fall back to Windows Extend instead of re-isolating monitors.
* **Triple-Screen Span & Identical Monitor Matching**: Ignored borderless windows spanning across multiple monitors during fullscreen auto-detection and added left-to-right position fallback when multiple identical monitors share the same model name.
* **Daemon / GUI Config Sync & IPC Resilience**: Kept `config_saved_revision` synchronized across tray toggles and external config reloads, triggered immediate mtime checks on external sync notifications, released the engine lock before disk writes, and tolerated transient IPC timeouts.
* **Restore Displays on Quit & Overlay Filtering**: Restored previous monitor layouts when quitting via tray/GUI or Windows shutdown (`WM_ENDSESSION`), dispatched tray messages directly to the tray `HWND` so modal menus never drop them, ignored floating HUD/overlay windows (Game Bar, SimHub, RTSS, Discord/NVIDIA overlays) during focus checks, and woke auto-updates immediately when returning to idle.
