## Sim Display v1.2.9

- Removed the 30 s `config.json` polling timer and the 6-hour background update check so the daemon blocks indefinitely with zero timer wakeups when idle (updates now run once on startup or manually, matching the checkbox label).
- Skipped foreground hook mutex locks and engine wakeups completely when watching is not needed (lock-free `FG_HOOK_NEEDED` guard).
- Reordered fullscreen checks in `fg_tick()` so normal desktop windows never trigger `OpenProcess`, cache lookups, or rule matching every 500 ms.
- Eliminated unnecessary heap allocations in `refresh_cached_cfg()`, `check_foreground_rule()`, `process_exe_name()`, and `process_full_path()`.
- Prevented redundant working-set trims and updater wakes when already idle, and reduced `ProcessExitWatcher` reserved stack size from 2 MB to 64 KB.
