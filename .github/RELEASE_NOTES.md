# Sim Display v1.2.5

### Fixes

- **Game rules move arrows:** Replaced the missing `↑` / `↓` Unicode glyphs (which rendered as empty boxes) with painted vector arrow buttons.
- **Update banner & Hungarian UI glyphs:** Replaced the `✓` glyph in the "Updated to vX.Y.Z" banner with a painted checkmark, and replaced `→` with `->` in the Hungarian fullscreen automation header.
- **PID-reuse false positive:** Added a Toolhelp snapshot executable-name fallback when `OpenProcess` fails, so elevated Sim Display instances stay protected while unrelated protected/anti-cheat processes reusing an old PID no longer block recovery.
- **CLI recovery checks:** Routed `sim-display apply` / `isolate` through the same hardened `revert.json` validation as the engine so corrupt or expired recovery files no longer block CLI switching.
- **Multi-monitor wake wait:** `enable_all()` now waits for all available connected targets (`QDC_ALL_PATHS`) rather than the pre-extend active count, avoiding early return while monitors are still re-attaching.
- **Atomic EDID override writes:** `apply_surround_edid_match()` now rolls back earlier `EDID_OVERRIDE` writes if patching a subsequent monitor fails.
- **Clean IPC quit & installer quoting:** Flushed `IpcResponse::Ack` before exiting on non-tray quit requests, and escaped single quotes in the PowerShell scheduled-task migration command.

### UI & Polish

- Removed the duplicate "Game rules" heading and subtitle on the Game rules page.
- Stretched Window sizing profile cards to a uniform full width.
- Added a subtle note on the Fullscreen automation page clarifying that Game rules and fullscreen game rules are configured separately (with Hungarian translation).
- Updated `startup_enabled()` to check the Task Scheduler COM API first before falling back to `schtasks.exe`, and slowed the one-time scaling-recovery setup poll from 500 ms to 1500 ms.
- Ignored local `release-*.sh` helper scripts in `.gitignore`.
