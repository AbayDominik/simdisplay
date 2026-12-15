## Sim Display v0.9.6

### What's Changed

- **Fixed In-App Self-Updater:** Replaced the broken `cmd.exe` quoting wrapper from v0.9.4/v0.9.5 with direct SystemRoot `powershell.exe -File` scripts (`upd-setup.ps1` / `upd-zip.ps1`), proper `%TEMP%` working directory, `UPD_*` environment cleanup before relaunch, and error logging to `%APPDATA%\sim-display\log.txt`. *(Note: users currently on v0.9.4/v0.9.5 should install v0.9.6 manually once to pick up the fixed updater.)*
- **Engine & Fullscreen Reliability:** Respawned `ProcessExitWatcher` when fullscreen-isolated games switch PIDs, ensured an initial focus check runs on startup/enable with the WinEvent hook active, and added a 5-second TTL on the PID-to-exe cache against Windows PID reuse.
- **Further Performance & Test Refinements:** Eliminated unnecessary `Config` cloning on non-config IPC command responses, hardened synchronous `GetOverlappedResult` completion, skipped already-settled displays in exact-refresh fallback, and added unit tests for GitHub HTTPS host pinning and `.ico` entry parsing.

**Full Changelog:** https://github.com/AbayDominik/simdisplay/compare/v0.9.5...v0.9.6
