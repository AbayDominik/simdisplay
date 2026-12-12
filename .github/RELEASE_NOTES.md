Major performance, latency, and reliability pass across the background engine, display switcher, system tray, and GUI, plus a fix for in-app GitHub Releases updates.

### What's Improved
- **Near-Zero Gameplay Overhead:** Replaces full process-table snapshots during active gameplay with O(1) process handle checks, caches configuration snapshots instead of cloning on every poll tick, and prevents premature restores when fullscreen games spawn child renderer processes.
- **Faster Display & Profile Switching:** Skips redundant `ChangeDisplaySettingsExW` commits and refresh-rate scans when monitors are already at their target resolution and position, and resolves the primary display directly via `QueryDisplayConfig`.
- **Reliable Emergency Hotkey & Event-Driven Tray:** Handles the emergency restore hotkey directly in the tray window procedure so it works even while the tray context menu is open, and replaces the 10-second background tray polling timer with on-hover tooltip updates.
- **Snappier GUI & Startup:** Eliminates hidden-tray main-thread sleeps and full config clones, caches Activity log entries, switches Windows startup entries to native Win32 Registry calls without spawning `reg.exe`, and lazy-loads `config.json` in CLI commands.
- **Self-Updater Fix:** Decodes binary `byte[]` responses from GitHub `.sha256` checksum assets and strips UTF-8 BOM headers so in-app updates verify cleanly.
