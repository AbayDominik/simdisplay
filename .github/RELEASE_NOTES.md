## Sim Display v1.2.0

### Desktop Restore & Recovery Reliability

- **Protect Windows taskbars during restore (`src/win_placement.rs`):** Explorer taskbar and desktop shell windows are no longer captured or moved as ordinary application windows, preventing Sim Display from restoring them onto the wrong monitor.
- **Faster adapter-restart recovery (`src/nvapi.rs`, `src/display.rs`):** Replaced the unconditional three-second post-restart wait with a bounded wait for displays to become active and stable.
- **Accurate NVIDIA restore status (`src/engine.rs`, `src/nvapi.rs`):** Report incomplete scaling recovery honestly and retain recovery state instead of logging full success when NVIDIA scaling could not be restored.
- **Safer scaling helper setup & upgrade migration (`src/sys.rs`):** Verify the protected helper and scheduled-task action before reporting setup as ready; refuse to replace a machine-wide task owned by another Windows account (including on unexpected `GetTask` errors); migrate legacy v1.1.8 IPC files cleanly so upgrades never stall on ACL checks; tighten elevated startup task XML ACLs to Administrators and SYSTEM only.
- **Hardened file & reparse-point safety (`src/nvapi.rs`, `src/sys.rs`, `src/updater.rs`, `src/engine.rs`, `src/config.rs`):** Fail closed on non-`NotFound` metadata errors across scaling recovery, task removal, updater staging, `revert.json`, and `config.json` saves; avoid following symlinks for saved modes and avoid deleting active update stage dirs on skewed timestamps.
- **Headless helper reliability & diagnostics (`src/bin/sim-display-gui/main.rs`, `src/nvapi.rs`):** Log `--nvidia-scaling-helper` failures to `helper.log` and return a non-zero exit code instead of blocking Task Scheduler with a modal dialog; record setup start time before launching elevation and remove the 1-second stale-error window so cancelled UAC attempts never show old errors.
- **Visible updater failures (`src/updater.rs`, `src/bin/sim-display-gui/main.rs`):** Report installer and portable-update failures in the activity log after the app relaunches.
- **Rule editor & uninstaller polish (`src/bin/sim-display-gui/main.rs`, `setup.iss`, `README.md`):** Clear stale exact executable paths when editing the game executable name manually; skip the elevated uninstall cleanup prompt when scaling recovery was never set up; document the `--features cpu-diag` build requirement.

**Full Changelog:** https://github.com/AbayDominik/simdisplay/compare/v1.1.8...v1.2.0
