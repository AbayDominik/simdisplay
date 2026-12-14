## [0.9.1] - 2026-12-14

### Display Switching, HDR & Triple-Monitor Stability

- **Post-Exit Mode Re-Verification:** Re-verifies live monitor resolutions and positions after committing a display change and performs a single re-commit if an exclusive-fullscreen game resets the desktop mode late during exit.
- **HDR Settle Polling & Non-Persistent Display Config:** Polls HDR state transitions until settled instead of returning immediately, and stops writing transient profile switches into the Windows display database (`SDC_SAVE_TO_DATABASE`).
- **Identical Monitor Fallback & Rotated Refresh Rates:** Matches identical monitor models by position without detaching configured displays, preserves original per-monitor DPI scaling when building 3-monitor layouts, and matches refresh-rate tables across rotated (`90°`/`270°`) orientations.

### Engine, Tray & Process Safety

- **PID Reuse Protection & Unconfirmed Profile Auto-Revert:** Tracks process handles and creation timestamps (`OwnedProcess`) to avoid PID-reuse false positives, and automatically reverts unconfirmed display profiles after 15 seconds unless confirmed.
- **Debounced Config Reloads & Idle CPU Reduction:** Debounces external `config.json` reloads with retry validation for malformed mid-write states, lowers background polling frequency when idle with an active foreground hook, and skips unsafe unquoted shell metacharacters in pre-launch/post-exit hooks.
- **Tray Icon, UIPI & Graceful Shutdown:** Loads the embedded `assets/icon.ico` resource for the system tray icon, allows cross-privilege tray IPC messages (`ChangeWindowMessageFilterEx`), listens for `WM_DISPLAYCHANGE`, and waits cleanly for tray shutdown before exit.

### Updater & IPC Security

- **Named-Pipe Readiness & Log Sanitization:** Waits for named-pipe server readiness (`WaitNamedPipeW`) before connecting and strips control characters from IPC log messages.
- **Signed Checksum Version Binding & Atomic Rollback:** Verifies that the signed `sim-display-checksums.sha256` header matches the target release version, enforces strict Ed25519 signature verification (`verify_strict`), bounds HTTP response/asset download sizes, adds ETag caching for GitHub release checks, backs up and rolls back portable updates on failure, and cleans up stale staging directories on startup.

## [0.9.0] - 2026-12-13

### Window Placement & Session Restore

- **Desktop Window Placement Save & Restore:** Captures visible desktop window positions, sizes, and maximized/minimized states alongside the active display layout in structured `revert.json` snapshots and restores them automatically on game exit or via `sim-display restore`.
- **Window Validity Checks:** Verifies window handles with `IsWindow` before restoring placements so windows closed during a session are skipped cleanly.

### Rule Matching, Window Control & Lifecycle Hooks

- **Exact Executable Path Matching:** Game and fullscreen rules can now match full executable paths (`exe_path`) in addition to executable filenames.
- **Window Title Filtering:** Added optional `window_title` substring matching so multi-window applications and launchers resize and track the intended window.
- **Continuous Window Placement Enforcement:** Re-checks and re-applies configured window bounds and borderless styles if a game resets its window geometry after startup.
- **Launch Arguments & Pre/Post Hooks:** Added per-rule `launch_args`, `pre_launch`, and `post_exit` commands with argument parsing and shell-metacharacter validation.
- **Advanced Rule UI & Localization:** Added an expandable **Advanced rule options** section in the GUI with full Hungarian translations.

### Display Profiles & HDR

- **Display Orientation Support:** Captures and restores per-monitor screen orientation (`DM_DISPLAYORIENTATION`) when applying profiles.
- **Refresh-Rate Snapping:** Snaps target refresh rates within ±2 Hz to the closest driver-supported frequency instead of failing on fractional rate differences.
- **Per-Monitor HDR Overrides:** Added per-monitor HDR state overrides (**Unchanged** / **Force On** / **Force Off**) applied via display target IDs only when the current HDR state differs.

### Updater, Config & Reliability

- **Portable Self-Updater Daemon Handling:** `run_zip` now stops and waits for the background daemon before extracting updates, checks copy completion, and writes `updated_version.txt` so the post-update banner displays reliably.
- **Config Normalization & Corrupt-File Recovery:** Clamps polling/timeout/Alt-Tab delay bounds, deduplicates rule IDs, trims optional strings, and backs up malformed configs to `config.json.corrupt.<timestamp>.bak` before falling back to defaults.
- **IPC & Startup Hardening:** Enforced a 256 KiB IPC line limit, validated startup registry executable paths against quotes/control characters, and ensured clean message-loop exit.
- **CI Manifest Parity Check:** Added automated `assets/app.manifest` version parity verification and updater unit tests to the build workflow.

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
