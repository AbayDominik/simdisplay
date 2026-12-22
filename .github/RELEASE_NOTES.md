# Sim Display v1.2.6

### Fixes

- **Auto-recover misplaced primary taskbar after exiting NVIDIA Surround (`src/win_placement.rs`, `src/sys.rs`, `src/engine/restore.rs`, `src/i18n.rs`):** After Surround recovery finishes, checks in the background (zero delay on normal exits) whether Windows 11 left `Shell_TrayWnd` on a different edge than `StuckRects3\Settings[12]`. If the mismatch persists, safely restarts `explorer.exe` (duplicating Explorer's non-elevated token before terminating it when running as administrator so Explorer always comes back de-elevated). Does nothing when the taskbar is already on the configured edge.

### Performance

- **Faster NVIDIA Surround exit (`src/nvapi.rs`):** Removed the redundant unconditional 800 ms sleep in `wait_until_surround_inactive()` (since `disable_surround()` already polls for teardown) and tightened the retry poll interval from 250 ms to 100 ms, cutting exit time by ~0.8 s.
