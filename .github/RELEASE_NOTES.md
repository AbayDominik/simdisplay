# Sim Display v1.2.0

### Desktop Restore, Surround Recovery & Reliability

- **Reliable NVIDIA Surround scaling recovery (`src/sys.rs`, `src/nvapi.rs`, `src/engine.rs`):** Restored the on-demand `NT AUTHORITY\SYSTEM` scaling helper (`SimDisplayScalingRestore`, protocol `7`) with hardened user-scoped ACLs, moved the post-restart display-return wait out of Session 0 into the interactive user session, and ordered exit recovery cleanly (`ScalingConfig` restore & adapter restart → apply saved layout once → verify `NV_SCALING` with retries).
- **Updater no longer resets displays (`src/bin/sim-display-gui/update_worker.rs`):** Switched the updater exit call to `tray::request_quit_without_revert()` so updating never triggers a display revert or adapter restart.
- **Protect Windows taskbars & faster window restore (`src/win_placement.rs`, `src/engine.rs`):** Explorer taskbar and shell windows are skipped during window capture/restore, and post-restore window-settle delays run off the main revert path.
- **Safer helper setup & diagnostics (`src/sys.rs`, `src/config.rs`, `src/updater.rs`):** Fail-closed reparse-point checks, protected IPC/helper validation, future config schema protection, and visible updater failure logs.
- **Note:** Reapprove **Set up once** once in Surround settings if upgrading from `v1.1.x`.
