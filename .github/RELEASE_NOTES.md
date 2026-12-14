## What's Changed

### Security & Update Integrity
- **Release Tag Validation & Signed Version Binding:** Strictly validates release tags as `^\d+\.\d+\.\d+$`, removes shell `echo %UPD_VER%` interpolation from the portable update batch helper, and binds `# version: <version>` inside the Minisign-signed `sim-display-checksums.sha256` file using `verify_strict` to prevent command injection and cross-version replay/downgrade attacks.
- **De-Elevated Game & Hook Launches:** When Sim Display runs elevated, game launches and `pre_launch` / `post_exit` hooks now duplicate the desktop shell's medium-integrity token (`CreateProcessWithTokenW`) so games and external tools do not inherit administrator privileges.
- **Elevated Staging Parent ACL & Ownership Check:** Creates `%ProgramData%\sim-display` with an `Administrators`/`SYSTEM`-only DACL and verifies directory ownership before staging elevated updates, plus cleans up stale `update-*` directories at startup.
- **Downloader Hardening & Rollback:** Enforces response size caps (`1 MiB` metadata, `100 MiB` assets), uses `If-None-Match` ETag caching for GitHub Releases API checks, backs up portable files before extracting updates, and restores them on copy failure.

### Display Layer & Stretched Alt-Tab Restoration
- **Stretched Fullscreen Alt-Tab Restore Fix (CS2 / Exclusive Fullscreen):** Stopped `display::isolate` from saving temporary single-monitor/stretched states into the Windows display database (`SDC_SAVE_TO_DATABASE`), added a minimum DXGI exclusive-fullscreen settle window on Alt-Tab focus loss, and added post-commit layout verification with automatic retry so stretched resolutions (such as `1280x960` on a `2560x1440` panel) reliably restore native desktop resolution on Alt-Tab.
- **Resolved-Index Detach & Queue Rollback:** Detaches only display indices outside the resolved monitor index set (fixing fallback-matched monitors being detached right after configuration) and flushes queued `CDS_NORESET` registry entries on apply failure.
- **DPI, HDR, Rotation & Multi-Monitor Fixes:** Preserves unknown DPI scales instead of overwriting monitors with `100%`, logs DPI/HDR errors and waits for async HDR transitions, matches rotated (`90°`/`270°`) resolutions in `supported_refresh`, tolerates failing virtual display paths during enumeration, waits reliably for slow NVIDIA monitor bring-up in `enable_all`, and supports `sim-triple` layouts on setups with more than 3 connected monitors.

### Engine, Tray, Installer & CI
- **Process Handle Tracking & Instant Exit Detection:** Holds `SYNCHRONIZE` handles with creation-time checks to prevent PID reuse bugs and detect game exits immediately, plus adds a 15-second auto-revert confirmation timer for unconfirmed profiles.
- **Rule & Hook Reliability:** Honors `revert_on_exit = false` without writing stale `revert.json` files, validates `revert.json` age/PID, allows quoted `&` paths in hooks, waits with timeout on `pre_launch` hooks, debounces and pre-validates hot-reloaded `config.json` edits without quarantining mid-write saves, rotates `log.txt` to `log.1.txt`, and supports `32,768`-char long paths.
- **Tray, Scheduled Task & Installer:** Allows UIPI window messages (`ChangeWindowMessageFilterEx`) to an elevated tray, refreshes display state immediately on `WM_DISPLAYCHANGE`, embeds `assets/icon.ico` for the tray icon, creates scheduled tasks via XML (`ExecutionTimeLimit=PT0S`, battery stops disabled), waits for graceful tray revert before auto-update exit, adds Hungarian language support to `setup.iss`, and removes elevated scheduled tasks on uninstall.
- **Hardened CI & Release Pipeline:** Scopes write/OIDC permissions to the `publish` job only, pins GitHub Actions to commit SHAs, installs prebuilt `cargo-deny`, and runs `--all-features` checks and full unit test suites.

**Full Changelog:** https://github.com/AbayDominik/simdisplay/compare/v0.9.0...v0.9.2
