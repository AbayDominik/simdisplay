## [0.8.0] - 2026-12-12

### Added
- **Per-Profile & Expanded Global Hotkeys:** Added support for arrow keys, numpad keys, punctuation keys, and `PrintScreen` in `parse_hotkey`, alongside a default `Ctrl+Alt+Shift+R` restore shortcut and per-profile hotkey/audio fields.
- **Display Orientation, Exact Refresh Rates & HDR:** `MonitorState` now captures and restores display rotation (`DMDO_DEFAULT`/`90`/`180`/`270`), exact refresh rate numerator/denominator fractions, and Windows Advanced Color (HDR) state (`sim-display hdr <on|off>` plus per-rule HDR overrides).
- **Pre-Launch & Post-Exit Rule Hooks:** Rules support `pre_launch` and `post_exit` commands, `launch_args`, `exe_path`, `window_title`, and `enforce_for_s` window enforcement options.
- **Schema v2 & Stable Rule IDs:** Automatic migration from v1 configs with unique rule IDs, normalized profile keys, and structured `RevertFile` session metadata.

### Changed
- **Windows Known Folder & Exclusive Config Locking:** Config storage resolves `%APPDATA%` via `SHGetKnownFolderPath(FOLDERID_RoamingAppData)` and serializes concurrent reads/writes using `LockFileEx` on `config.lock` with 5-attempt atomic rename retries.
- **Installer & Manifest Polish:** Updated `app.manifest` with Common Controls v6, `PerMonitorV2` DPI awareness, `longPathAware`, and Windows 10/11 `supportedOS` compatibility IDs; added optional startup autostart task, `CloseApplications`/`RestartApplications`, and optional `%APPDATA%\sim-display` cleanup on uninstall in `setup.iss`.
- **CI, Supply Chain & Release Automation:** Added `cargo-deny` (`deny.toml`), Dependabot weekly updates, GitHub build provenance attestations, and automatic `CHANGELOG.md` release note extraction.

### Fixed
- **Thread-Safety Bounds for Named Pipe IPC:** Passed raw Windows handles across `std::thread::spawn` boundaries safely and implemented `Send`/`Sync` for `SecurityDescriptor`.
- **Cross-Platform Pure Unit Tests:** Removed Windows-only API coupling from `src/config.rs` and `src/layout.rs` so core configuration, migration, and geometry tests run natively on Linux CI as well as Windows.
