# Sim Display v1.2.3

### Fixes & Performance

- **Updater no longer resets displays on exit (`src/bin/sim-display-gui/update_worker.rs`):** Switched the updater shutdown call to `tray::request_quit_without_revert()` so updating never triggers an unwanted display revert or adapter restart.
- **Faster, cleaner Surround exit (`src/engine.rs`):** Deferred desktop layout application until after NVIDIA scaling recovery finishes when a scaling snapshot is present (eliminating the redundant pre-restart mode switch and reducing Explorer taskbar/display-change churn), and moved post-restore window-settle delays onto a background thread.
