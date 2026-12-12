## [0.8.0] - 2026-12-12

### Added
- **Display Orientation, Exact Refresh Rates & HDR:** Captures and restores display rotation (`0°`, `90°`, `180°`, `270°`), exact refresh rate fractions, and Windows Advanced Color (HDR) state (`sim-display hdr on|off` and per-rule `hdr` overrides).
- **Expanded Global Hotkey Parser & Default Shortcut:** Added support for arrow keys, numpad keys (`Numpad0`–`Numpad9`, `NumpadAdd`, etc.), punctuation keys, and `PrintScreen`, with `Ctrl+Alt+Shift+R` configured as the default restore hotkey.
- **Schema v2 & Stable Rule IDs:** Automatic migration from v1 configs with unique rule IDs, normalized profile keys, and structured `RevertFile` session metadata.

### Changed
- **Windows Known Folder & Exclusive Config Locking:** Resolves `%APPDATA%\sim-display` via `SHGetKnownFolderPath(FOLDERID_RoamingAppData)` and serializes concurrent reads/writes using `LockFileEx` on `config.lock` with 5-attempt atomic rename retries.
- **Installer & Manifest Polish:** Updated `app.manifest` with Common Controls v6, `PerMonitorV2` DPI awareness, `longPathAware`, and Windows 10/11 `supportedOS` compatibility IDs; added optional startup autostart task, `CloseApplications`/`RestartApplications`, and optional `%APPDATA%\sim-display` cleanup on uninstall in `setup.iss`.
- **CI, Supply Chain & Release Automation:** Added `cargo-deny` (`deny.toml`), Dependabot weekly updates, GitHub build provenance attestations, and automatic `CHANGELOG.md` release note extraction.

### Fixed
- **Thread-Safety Bounds for Named Pipe IPC:** Passed raw Windows handles across `std::thread::spawn` boundaries safely and implemented `Send`/`Sync` for `SecurityDescriptor`.
- **Cross-Platform Pure Unit Tests:** Decoupled pure `config` and `layout` logic from Win32 APIs so core configuration, migration, and geometry tests run natively on Linux CI as well as Windows.
