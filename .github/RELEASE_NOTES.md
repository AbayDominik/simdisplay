## Sim Display v1.2.1

### Hotfix — Restore SYSTEM Scaling Recovery Helper

- **Fixed `Access is denied` (`A hozzáférés megtagadva.`) when restoring NVIDIA ScalingConfig (`src/sys.rs`):** v1.2.0 switched the on-demand `SimDisplayScalingRestore` task from `NT AUTHORITY\SYSTEM` (`S-1-5-18`) to `InteractiveToken`, which cannot write the SYSTEM-protected `ScalingConfig` registry key even when elevated. The helper now runs as `SYSTEM` (`TASK_LOGON_SERVICE_ACCOUNT`) again while keeping the protected user-scoped SDDL (only you, Administrators, and SYSTEM can trigger it) and protected `%ProgramData%\sim-display\scaling-ipc` ACLs.
- **Session 0 reliability (`src/nvapi.rs`):** Removed redundant NVAPI Surround-state checks from inside the `SYSTEM` helper (the interactive caller already verifies Surround is inactive before invoking it) and added an empty-list fallback when waiting for monitors to return after adapter restart.
- **Helper protocol bumped to `6`:** Click **Set up once** once after updating from v1.2.0 to replace the `InteractiveToken` task with the fixed `SYSTEM` helper.

**Full Changelog:** https://github.com/AbayDominik/simdisplay/compare/v1.2.0...v1.2.1
