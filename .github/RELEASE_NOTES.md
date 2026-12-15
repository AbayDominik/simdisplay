## Sim Display v0.9.5

### What's Changed

- **Zero-Poll Gameplay Monitoring:** Active games now wait directly on the OS process handle via `WaitForMultipleObjects` for 0 polls/sec during gameplay and <1 ms display restoration on exit.
- **Zero-Allocation Process Scanning & Event-Driven Focus:** Compares enabled rules directly in UTF-16 with zero heap allocations per scan, skips snapshots when idle without rules, matches foreground games immediately on `EVENT_SYSTEM_FOREGROUND`, and removes 250–500 ms focus polling while the WinEvent hook is active.
- **Faster Display Switching:** Batches exact-refresh retiming across all monitors into a single `SetDisplayConfig` call, reuses pre-enumerated display lists, skips redundant DPI/HDR queries during post-commit checks, and settles HDR displays in parallel.
- **Overlapped IPC, Delta Snapshots & Lower RAM:** Switched Named Pipe server I/O to true Overlapped I/O (0 idle wakeups/sec), made `UiSnapshot` config transfers delta-only via `since_cfg_rev`, stored `Arc<Config>` in shared engine state, and trimmed the resident working set after GUI closes and update checks.

**Full Changelog:** https://github.com/AbayDominik/simdisplay/compare/v0.9.4...v0.9.5
