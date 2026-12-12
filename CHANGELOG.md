## [0.8.1] - 2026-12-12

### Security & Dependency Updates

- **Ed25519 Dependency Upgrade:** Upgraded `ed25519-dalek` from 2.x to 3.x, updating the underlying Curve25519 dependency from 4.1.3 to 5.1.0 and removing the previously flagged version from the dependency graph.
- **GUI Framework Upgrade:** Updated `eframe` and its matching `egui` components from 0.29 to 0.38.
- **Font Dependency Cleanup:** Removed the legacy `ab_glyph` and `ttf-parser` dependency chain in favor of the newer font stack, eliminating the unmaintained-crate warning previously reported by `cargo audit`.

### GUI & Framework Compatibility

- **Updated Application Lifecycle:** Migrated the GUI from the older `App::update` interface to the separate `App::logic` and `App::ui` methods required by the newer eframe API.
- **Updated Panel Rendering:** Migrated navigation and central-panel rendering to the newer egui panel API, including updated sizing and UI handling.
- **Updated Drawing API:** Adapted monitor-map rectangle rendering to the newer `StrokeKind` API.
- **Viewport Handling:** Updated GUI sizing logic to use the newer content-rectangle API.

### Windows Display & Runtime Fixes

- **Exact Refresh Rate Capture:** Improved active-monitor enumeration by retaining the Windows display target identifiers and exact refresh-rate numerator and denominator.
- **HDR Target Association:** Updated HDR state capture to use the correct display target information instead of relying on unavailable intermediate data.
- **Windows COM Support:** Added the required Win32 COM API feature for Windows display functionality.
- **Detached Process Launching:** Added a Windows helper for starting detached child processes.
- **Profile Capture Metadata:** Updated GUI and CLI profile creation to initialize the profile confirmation state consistently.
- **Compatibility Updates:** Updated rule, monitor, and application test fixtures to match the current data structures.

### Build & Validation

- **Linux Development Environment Support:** Enabled X11 and Wayland backend features so the GUI dependencies can compile in Linux-hosted development and test environments. Sim Display itself remains a Windows application.
- **Windows Cross-Compilation:** Verified all targets with the `x86_64-pc-windows-gnu` target.
- **Code Quality:** Passed formatting checks and Clippy with warnings denied.
- **Unit Tests:** All 7 library tests passed.
- **Dependency Audit:** `cargo audit` completed without reported security advisories or unmaintained-crate warnings.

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
