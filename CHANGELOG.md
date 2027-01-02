## [1.4.5] - 2027-01-01

### Fixed
- Preserve `restarted_adapter: true` when NVIDIA scaling registry verification or state cleanup fails after restarting the display adapter (both elevated and via the scheduled scaling helper), so Sim Display waits for monitors to return before applying the saved layout instead of hitting `SetDisplayConfig`/`QueryDisplayConfig` errors (`31` / `0x80070057`), blind scaling retries, and the 5-second retry backoff.
- Poll `ScalingConfig` registry verification briefly with direct Win32 reads (`0, 50, 100, 150, 250, 400, 500×6` ms, up to 4.0 s max) after `pnputil /restart-device` so transient driver re-initialization no longer fails verification at 0 ms and triggers a second unnecessary adapter restart.
- Keep `wait_for_displays = false` inside the elevated Session 0 scaling helper so it never stalls waiting on desktop monitor enumeration.
- Track `restarted_after_apply` in `ScalingRestoreOutcome` and invalidate the refresh-rate cache after adapter restarts so the previous layout is always re-applied if an immediate scaling retry performs a second restart.

### Changed
- Read saved `ScalingConfig` values directly with `RegOpenKeyExW` / `RegQueryValueExW` during restore instead of spawning `reg.exe query /s` twice.
- Tighten one-shot teardown/restore wait intervals (no background polling): monitor stabilization wait `100 → 40 ms` (keeping the 3-sample stability check), Surround teardown wait `100 → 50 ms` (keeping the 4 s timeout), and scaling-helper result wait `100 → 25–100 ms` backoff.
- Add unit test coverage for `first_mismatched_scaling_key` (match, mismatch, and missing key).

## [1.4.4] - 2027-01-01

### Fixed
- Qualify `anyhow::anyhow!` in `src/engine/restore.rs` so the crate compiles without importing the macro.
- Clear pending exit-restore state when fullscreen automation engages so overdue retry deadlines cannot trigger a 1 ms CPU spin loop while keeping `revert.json` intact.
- Only adopt an unexpired `revert.json` on rule start when the current display layout already matches the rule instead of skipping profile application on stale recovery files.
- Stop retrying failing profile applies after 3 consecutive attempts per active rule (resetting on success or config change) and guard countdown wakeups to prevent retry spin loops.
- Clear or postpone overdue auto-mode `restore_retry_at` deadlines when alt-tab restore is turned off or an ignored overlay holds focus.
- Validate imported config files require `schema_version`, `profiles`, or `rules` and reject future schema versions so unrelated JSON cannot wipe settings.
- Strip UTF-8 BOMs before parsing `config.json` and imported configs, and atomically persist normalized configs on load so missing rule IDs are not regenerated every run.
- Apply exact rational refresh rates from `refresh_exact` when retiming displays (e.g. preserving 239.76 Hz instead of rounding to 240 Hz).
- Track `last_enforce_check` separately from `last_window_attempt` so window enforcement checks do not delay the second window-rule apply.
- Allow `TaskbarCreated` through `ChangeWindowMessageFilterEx` so the elevated tray icon recovers after Explorer restarts.
- Hold `lock_display_seq()` around `display::enable_all()` in `Cmd::Revert`, clear cached `ir_active` state when Instant Replay mode changes, and pass `window_title` when checking if a rule executable is already running.
- Save and restore foreground focus if restoring a maximized window (`SW_SHOWMAXIMIZED`) steals focus.
- Track a `wake_requested` flag under the update worker mutex so idle notifications cannot be missed.
- Stop retrying `ipc_call` on read failures or malformed responses so commands cannot execute twice.
- Launch `cmd.exe` using the full `%SystemRoot%\System32\cmd.exe` path when spawning de-elevated batches.

### Changed
- Move `sys::startup_enabled()` into the startup probe thread and move profile capture, triple creation, refresh-rate lookups (`Hz` edits and `Max`), and EDID compatibility checks off the UI thread with per-monitor edit sequencing and async queueing.
- Check whether missing wanted monitors are physically connected (`targetAvailable`) before calling `enable_all_unlocked()` or rolling back, avoiding unnecessary screen blinks when a monitor is unplugged.
- Cache `supported_refresh` results across applies and clear the cache automatically when `display_revision` changes or an apply fails.
- Reuse cached `self.has_title_rule` and `self.has_fs_target` flags, extract `Engine::current_scan_interval()`, try `a.pid` before enumerating other PIDs during window scans, and consolidate idle/fallback process checks into a single snapshot pass per scan.
- Back off `wait_until_displays` polling from 25 ms up to 100 ms (clamped to the deadline), cache the log path with a single zero-allocation `write_all` syscall, return early in `set_status` when unchanged, compare shell window class names in UTF-16 without allocating per window, keep a newline scan cursor in `OverlappedServerConn::read_line_timeout`, and return `env!("CARGO_PKG_VERSION")` directly from `config::app_version()`.
- Remove 12 unused helper functions across `sys`, `display`, `dpi`, `nvapi`, and `layout`, and replace redundant `.clone()` assignments in the GUI with `.clone_from()`.

## [1.4.3] - 2026-12-30

### Fixed
- Avoid retrying or restarting the NVIDIA adapter when a saved display is missing or powered off during scaling restore; keep the recovery snapshot and return a distinct missing-display result.
- Write a `nvapi-surround-released` marker after confirmed Surround disable (when a snapshot exists) so leftover snapshots do not claim later manually-enabled Surround sessions; clear it on the next enable or once snapshots are removed.
- Store estimated boot time (`SystemTime::now() - GetTickCount64()`) with a 30-second tolerance in the `restart-pending` marker so rebooting skips redundant adapter restarts when registry values already match; upgrade legacy plain markers with the boot timestamp.
- Read display configuration before capturing `ScalingConfig` in `snapshot_display_modes`, propagate `read_display_config` and `store_saved_modes` errors, and update the in-memory cache only after the disk write succeeds.
- Fix missing `exe_utf16_is_ascii` field in both `Active` test initializers in `src/engine/tests.rs`.
- Preserve `WPF_RESTORETOMAXIMIZED` and set `WPF_ASYNCWINDOWPLACEMENT` during window placement restore so maximized state is kept and a hung window cannot stall restoring the rest of the desktop (backward-compatible `SavedWindow.flags`).
- Match edited game rules by stable `rule.id` instead of list index (falling back to index when no ID is present) to avoid overwriting the wrong rule if the list shifts.
- Flush settings drafts and wait for pending IPC config saves before admin restart/exit, avoid overwriting the hotkey draft while edits or saves are pending, and close the Instant Replay session cleanly on GUI/updater/admin restart exit.
- Avoid repeated Extend retries while the same monitor remains disconnected by tracking missing-monitor state across restores (`apply_best_effort_detailed` / `skip_missing_monitor_retry`).
- Only log monitor refresh errors that persist across two consecutive refreshes instead of logging transient driver path rebuilds, and refresh the EDID compatibility report after applying or clearing overrides.
- Track restore failure backoff, keep `revert.json` when applying a replacement rule layout directly without restoring first, and refine Instant Replay exit/polling handling.

### Changed
- Share a single `NvApiSession` per NVAPI operation instead of reloading and reinitializing NVAPI in each helper.
- Restart only connected NVIDIA display adapters (`VEN_10DE&`) during scaling recovery and EDID override application.
- Write `ScalingConfig` registry values directly with `RegSetValueExW` instead of spawning `reg.exe` per value.
- Cache supported refresh rates during batched exact-rate display updates (`force_exact_rates_batched`) and add `connected_target_count()`.
- Sample the foreground window once per engine wake, cache `has_enabled_fullscreen_target` and `has_title_rule` on config changes, and return `Arc<str>` from `exe_for_pid`.
- Normalize `exe_path` once at config load, precompute the ASCII fast-path flag for UTF-16 rule matching, check window area before reading titles during window enumeration, and filter by PID before allocating window class names in placement capture.
- Keep the log file handle open across writes instead of checking metadata and reopening per line, remove `trim_working_set`, drop redundant hotkey re-registration on `SyncConfig`, and pre-create the next IPC pipe instance before spawning the client thread.
- Track pending GUI IPC modifications with a `Mutex`/`Condvar` (`has_pending_modifies`, `wait_pending_modifies`) instead of a bare atomic counter.
- Consolidate duplicated SID and token helpers in `src/win_acl.rs`.

## [1.4.2] - 2026-12-29

### Fixes
- **Close NVIDIA App MCP sessions on exit:** Exposed `instant_replay::close_session()` and called it when the daemon stops and via a `Drop` guard when the GUI window closes, sending best-effort `DELETE /mcp` so repeated GUI reopens and restarts never exhaust NVIDIA App's active session limit.

## [1.4.1] - 2026-12-29

### Fixes
- **NVIDIA App MCP session reuse & HTTP 503 fix:** Reuses one cached `Mcp-Session-Id` per process instead of opening a new session on every click or game switch, re-initializes once on `400`/`404`/`410`, sends best-effort `DELETE /mcp` cleanup for expired, displaced, or failed-init sessions, and retries once after 250 ms on HTTP `503`.
- **HTTP & SSE response parsing:** Finishes immediately on empty `204`/`304` and `202` `notifications/initialized` responses instead of waiting for timeout, prevents false chunked terminator matches inside payloads, truncates to exact `Content-Length`, and prefers JSON-RPC `result`/`error` events over earlier SSE notifications.

### Performance
- **Lower per-request overhead:** Parses HTTP response headers once per reply with zero-allocation header and chunked checks instead of re-scanning and lowercasing on every read chunk, reducing repeated Instant Replay checks from 3 HTTP requests to 1.

## [1.4.0] - 2026-12-29

### Added
- **NVIDIA Instant Replay automation (Extras):** Added a new **EXTRAS** sidebar section (moving **Fullscreen automation** out of **WORKSPACE**) with an **Instant Replay** page controlled via the local NVIDIA App MCP server (`127.0.0.1:13508/mcp`) — no hotkeys, no polling, and works with Desktop Capture off. Supports enabling or disabling Instant Replay for listed games, three exit actions (turn on, turn off, or do nothing), live status and toggle buttons, zero idle threads, and Hungarian translations.
- **Shutdown restore handling:** Handles `WM_QUERYENDSESSION` and `ShutdownBlockReasonCreate` so display restoration can finish cleanly during Windows shutdown or sign-out.
- **Foreground hook fallback warning:** Logs a one-time startup warning if `EVENT_SYSTEM_FOREGROUND` fails to install and falls back to `poll_ms` scanning.

### Fixes
- **Fullscreen countdown & exclude list sync:** Clears pending focus countdown state when fullscreen automation or watching is disabled (preventing a 1 ms busy loop), and releases active auto-isolation when exclude list edits disqualify the running app.
- **Manual Surround exit restore:** Routes **Exit Surround / Restore** through `revert_and_exit_surround()` so permanent Surround exits cleanly.
- **Config save race & stale revert:** Serializes tray **Watch for games** saves with `config::lock_save()` without holding the engine lock, and removes a newly created `revert.json` if CLI `isolate` fails early on `primary_device_path()`.
- **GUI responsiveness & polish:** Moves GUI IPC off the UI thread, defers drag-control saves until release (`delay_s`, `hz`), surfaces the active-game update-blocked warning in the top banner, resets stale window bounds when editing a rule with `rect: None`, aligns app log timestamps with local time, and adds missing Hungarian status strings (`(restore pending)`, `restore failed`).

### Performance
- **Lower overhead & binary size:** Replaced watcher threads with direct `WaitForMultipleObjects` handles, moved the tray loop onto the main thread, loaded the tray icon from the executable resource instead of embedding it twice, cached `config::dir()`, simplified `OwnedProcess::is_alive()` and `read_revert_state()`, avoided double `serde_json::Value` parsing with a minimal `schema_version` struct, reused display queries in `engage_auto`, and switched the activity log to `ScrollArea::show_rows`.
- **Removed `config.json` directory watching:** Dropped `ConfigDirNotify` and its 400 ms debounce so config updates come strictly from the GUI and CLI sync requests.

## [1.3.5] - 2026-12-26

### Fixes
- **Keep side monitors off on Alt-Tab:** Restored `SDC_SAVE_TO_DATABASE` (with non-DB and legacy detach fallbacks) in `display::isolate()` so Windows no longer re-enables side monitors when tabbing out of exclusive fullscreen games.
- **Native desktop resolution on Alt-Tab with zero flash:** For games listed under Fullscreen game rules (`only_selected`), side monitors now disconnect immediately on foreground focus while the desktop is still at native resolution. If a game still changes mode before isolation runs, a one-shot Alt-Tab settle pass restores and saves the registry desktop resolution once, then turns the focus hook off completely (zero polling and zero in-match overhead).
- **Hungarian activity log match:** Fixed the stale translation key for `"pending rule for {} was disabled or removed"`.

### Performance
- **Faster restore readiness check:** Lowered the blind minimum wait in `enable_all_unlocked()` from 500 ms to 150 ms while keeping the full display-count and stability checks intact.
- **Skip unused location hooks:** Avoided attaching location hooks for `only_selected` fullscreen games that isolate immediately on foreground switch.

## [1.3.4] - 2026-12-26

### Fixes
- **Preserve desktop resolution on Alt-Tab:** Removed `SDC_SAVE_TO_DATABASE` from `display::isolate()` so games running in fullscreen at a lower resolution (such as CS2 at 1280x960) no longer overwrite Windows' saved 1-monitor desktop resolution.
- **Instant Overview & Layouts monitor refresh:** Exposed `display_revision` in the IPC `UiSnapshot` and notified the GUI immediately after restore finishes, refreshing the live monitor map the moment displays or status change instead of waiting up to 60 seconds.
- **Restore windows back to secondary monitors:** Runs non-blocking background `win_placement::restore_all()` settle passes (0 ms, 250 ms, 850 ms) for non-Surround restores too, catching windows that Explorer finishes moving onto the primary monitor after side monitors wake up.

### Performance
- **Faster display switches & restores:** Cut `wait_until_displays()` polling from 100 ms + a blind 120 ms delay to 25 ms with zero post-ready sleep, reduced `display::isolate()` to a single `SetDisplayConfig` call, polled briefly (25 ms steps up to 200 ms) before triggering a second full mode commit in `apply_inner()`, and moved post-restore window placement off the blocking path.

## [1.3.3] - 2026-12-26

### Fixes
- **Mid-game restart recovery:** Adopts an unexpired `revert.json` when restarting Sim Display while a `restore_on_alt_tab` rule is already running, so exiting the game without refocusing still restores the desktop layout.
- **Retried failed restores:** Keeps active/auto session state when an alt-tab or fullscreen exit restore fails or is incomplete, retrying with capped backoff (5 s, 15 s, 60 s) instead of dropping state and leaving the layout stuck.
- **Stale `revert.json` protection:** Enforces the 12-hour max age inside `save_revert_detailed()` and sets aside a stale file left behind by an earlier failed restore when a new session starts (while preserving active, mid-game restart, manual Isolate, and CLI recovery files).
- **Pending rule sync & cleanup:** Checks `r.enabled` and refreshes edited rule settings for pending launches in `reconcile_tracked_rules()`, and prevents a timed-out or removed pending launch from being skipped when another active rule does not own a revert.
- **External `config.json` reloads:** Watches the config directory with a zero-CPU kernel wait (`ConfigDirWatcher`) and re-enables the 400 ms debounce so hand edits to `config.json` reload cleanly without polling or being overwritten by the next GUI save.
- **Display switching & capture accuracy:** Tries `SDC_SAVE_TO_DATABASE | SDC_ALLOW_CHANGES` first in `display::isolate()` (with fallbacks to `SDC_ALLOW_CHANGES` and legacy detach), and captures `ENUM_REGISTRY_SETTINGS` for revert snapshots so games using temporary resolutions do not corrupt the saved desktop mode.
- **Cross-process safety & sleep/resume:** Serializes display operations across CLI and tray with a named mutex (`Local\SimDisplayDisplayOp`) and handles `WM_POWERBROADCAST` resume events to reset stale scan/Alt-Tab timers cleanly after sleep.
- **Focus & rule normalization:** Excludes the game PID from `capture_all_excluding()`, skips unchanged windows and uses non-activating show commands in `restore_all()` to avoid stealing focus on Alt-Tab, and clears `isolate`/`keep_monitor` when normalizing Surround-enabled rules.

### Refactoring & Tests
- Replaced repeated `TH32CS_SNAPPROCESS` loops with an RAII `ProcessSnapshot`, shared `rule_exe_already_running()`, `constant_time_eq()`, and display detach/commit helpers.
- Added unit tests for revert-capture selection, window placement filtering, Surround normalization, and restore retry backoff/exhaustion.

### Notes
- No new dependencies, no extra logging, and no extra disk writes.

## [1.3.2] - 2026-12-25

### Performance
- **Event-only game & fullscreen detection:** Eliminated periodic idle scans (5 s), fullscreen polling (500 ms), title recheck timers (250 ms), and the 60 s in-game safety wake when WinEvent hooks and the process exit watcher are active.
- **Zero hooks on desktop apps:** Window move/resize (`EVENT_OBJECT_LOCATIONCHANGE`) and temporary title (`EVENT_OBJECT_NAMECHANGE`) hooks are now attached only to matching target PIDs (respecting `only_selected`, `rules`, `include`, and `exclude`) with a 200 ms trailing-edge debounce, and are immediately removed once fullscreen, unfocused, or exited.
- **Lower per-switch overhead:** Reuses the foreground window sample inside each engine cycle and classifies fullscreen targets in a single pass, checking short `rules`/`include` lists before `exclude` in `only_selected` mode.
- **Safe fallbacks & lifecycle:** Falls back to light polling automatically if a WinEvent hook fails to install, wakes immediately on failure, clears stale retry/watch state cleanly on config reload or shutdown, and adds unit tests for the scheduling and target-matching logic.

### Notes
- No new dependencies, no extra logging, and no extra disk writes.
- Background-only game launches (windows that never take focus) are detected once focused when the foreground hook is active; games with non-empty `window_title` rules keep background rule scanning so unfocused title changes are still caught.

## [1.3.1] - 2026-12-25

### Fixes
- Upgraded existing `SimDisplay` scheduled startup tasks from priority `> 5` to Normal (`5`) during installer `ssPostInstall` for all upgraders (not only pre-1.2.4 per-user migrations).
- Changed `display::set_hdr_for_all()` to return `Result<bool>` and emit partial failures via `record_warning` so `revert.json` is kept when some monitors changed HDR state before another failed.
- Added coarse `DISPLAY_SEQ_LOCK` serialization across full display/Surround/scaling/restore sequences (with `revert_locked()` for internal rollbacks) to eliminate races between the engine and tray shutdown recovery.
- Quoted all `cmd.exe` metacharacters (`&`, `|`, `^`, `(`, `)`, `<`, `>`, `;`, `,`, `=`, `%`, `!`, whitespace) and unconditionally quoted batch script paths in `build_cmd_c_args()`, with unit test coverage.
- Added a dismissible GUI error banner (`config_error` / `last_config_error`) when a `ModifyConfig` save is rejected as outdated or fails to write to disk.

## [1.3.0] - 2026-12-25

### Fixes
- Kept `revert.json` when display restore is incomplete (missing monitors or fallback to Extend) instead of treating a partial restore as fully successful.
- Made emergency restore (`Cmd::Revert`) pause fullscreen automation until the active game process exits rather than only 30 seconds.
- Trimmed default overlay exclusions to 5 overlay-only executables (removing `discord.exe`, `simhubwpf.exe`, `rtss.exe`, `rtsshooksloader64.exe`, and `msiafterburner.exe`) with automatic migration for existing configs using the legacy default list.
- Fixed a ~1 ms CPU busy wake loop in `fg_tick()` when Alt-Tabbing to an ignored overlay before the restore delay expires.
- Serialized display operations with `DISPLAY_OP_LOCK` so shutdown recovery cannot race an active engine apply, and stopped the engine before tray quit recovery.
- Surfaced DPI scaling and HDR toggle errors to the activity log instead of silently dropping them or writing only to stderr.
- Removed the unreachable 15 s profile confirmation flow.
- De-elevated `.bat`/`.cmd` hooks, URLs (such as `steam://`), and `.lnk` launches when running as administrator, and fixed `cmd /C` quoting for batch paths with spaces plus quoted arguments.
- Blocked automatic updates while a non-rule fullscreen game is active.
- Preserved Surround monitor order when editing an existing Surround rule.
- Added revision checking (`base_rev`) and a save lock to `ModifyConfig` so the GUI cannot overwrite newer config revisions.
- Used `SWP_ASYNCWINDOWPOS` on `SetWindowPos` calls so hung game windows are less likely to freeze the engine.
- Hardened portable ZIP updates: derive backup/rollback targets dynamically from the archive (rejecting empty archives), wrap backup moves and copies in a shared rollback block, handle directory rollbacks safely, and preserve the backup directory if rollback fails.
- Bumped `SCALING_RESTORE_TASK_PROTOCOL` from `7` to `8` so existing installations refresh the elevated scaling helper (including v1.2.8's `3010` retry). Users with the helper enabled will be prompted to click **Set up once** once after updating.
- Set admin autostart scheduled task priority to Normal (`<Priority>5</Priority>`) in both `set_startup()` and installer migration instead of Task Scheduler's default Below Normal (`7`).
- Fixed `patch_edid_for_timing()` to patch matching resolution+Hz DTDs in base block `0` as well as extension blocks, recomputing each modified block's checksum once.
- Deferred Settings numeric `DragValue` saves (`poll_ms`, `alt_tab_delay_s`, `launch_timeout_s`) until drag release or blur using a shared helper without optimistic `cached_cfg` mutation, and coalesced/flushed any pending edits on window close.

## [1.2.9] - 2026-12-24

- Removed the 30 s `config.json` polling timer; config updates remain immediate via GUI IPC and CLI `notify_tray_sync()`, allowing the idle engine to block indefinitely with zero wakeups.
- Removed the 6-hour periodic background update check so "Check for updates on startup" checks once at startup or on manual request and then blocks indefinitely.
- Added a lock-free `FG_HOOK_NEEDED` guard so `EVENT_SYSTEM_FOREGROUND` skips mutex locks and thread wakeups completely when foreground watching is not needed.
- Reordered `focus::fullscreen_monitor()` before `exe_for_pid()` and `fullscreen_process_allowed()` in `fg_tick()` to skip `OpenProcess`, cache lookups, and rule checks on normal desktop windows.
- Eliminated the unconditional `restore_hotkey` `String` clone in `refresh_cached_cfg()` on every engine wakeup.
- Only called `K32EmptyWorkingSet()` and the idle updater hook on an actual transition into `"idle"` to avoid redundant soft page faults and wakeups.
- Avoided cloning `Pending` on non-matching Alt-Tabs and merged `check_foreground_rule()` into a single pass over `cfg.rules`.
- Sliced raw UTF-16 paths in `process_exe_name()` and lowercased in-place with `make_ascii_lowercase()` to drop from 3 heap allocations to 1 (and 2 to 1 in `process_full_path()`).
- Reduced `ProcessExitWatcher` reserved thread stack size from 2 MB to 64 KB.

## [1.2.8] - 2026-12-24

- Made Windows shutdown (`WM_ENDSESSION`) recovery safe: skips expired `revert.json` files, defers NVIDIA scaling helper (`schtasks.exe`) and GPU adapter restarts until the next startup, avoids unnecessary display re-applies when Surround is not active, and skips Explorer restarts during shutdown.
- Retried `pnputil /restart-device` once after 1.5 s on exit code `3010` during NVIDIA scaling recovery and clarified the reboot-required error message instead of mentioning `EDID_OVERRIDE`.
- Replaced the misleading "run elevated" log message when the automatic NVIDIA scaling helper ran and did not finish, while keeping the elevated direct adapter-restart fallback.
- Reused `clean_env_block()` in `spawn_with_shell_token()`, tightened the scaling helper IPC poll interval from 200 ms to 100 ms, and added Hungarian translations for the new recovery log messages.

## [1.2.7] - 2026-12-22
- Fixed Explorer auto-recovery opening a File Explorer window by waiting for Windows (`winlogon AutoRestartShell`) to restart the shell before falling back to a manual launch.
- Hardened primary taskbar edge detection (`IsWindowVisible`, full-edge span check, `u32` `StuckRects3` parsing, longer background settle with matching double-check) and logged mismatch coordinates when triggered.
- Fixed a declined or failed automatic update retrying in a loop after restart.

## [1.2.6] - 2026-12-22

### Fixes

- **Auto-recover misplaced primary taskbar after exiting NVIDIA Surround (`src/win_placement.rs`, `src/sys.rs`, `src/engine/restore.rs`, `src/i18n.rs`):** After Surround recovery finishes, checks in the background (zero delay on normal exits) whether Windows 11 left `Shell_TrayWnd` on a different edge than `StuckRects3\Settings[12]`. If the mismatch persists, safely restarts `explorer.exe` (duplicating Explorer's non-elevated token before terminating it when running as administrator so Explorer always comes back de-elevated). Does nothing when the taskbar is already on the configured edge.

### Performance

- **Faster NVIDIA Surround exit (`src/nvapi.rs`):** Removed the redundant unconditional 800 ms sleep in `wait_until_surround_inactive()` (since `disable_surround()` already polls for teardown) and tightened the retry poll interval from 250 ms to 100 ms, cutting exit time by ~0.8 s.

## [1.2.5] - 2026-12-22

### Fixes

- **Game rules move arrows:** Replaced the missing `↑` / `↓` Unicode glyphs (which rendered as empty boxes) with painted vector arrow buttons.
- **Update banner & Hungarian UI glyphs:** Replaced the `✓` glyph in the "Updated to vX.Y.Z" banner with a painted checkmark, and replaced `→` with `->` in the Hungarian fullscreen automation header.
- **PID-reuse false positive:** Added a Toolhelp snapshot executable-name fallback when `OpenProcess` fails, so elevated Sim Display instances stay protected while unrelated protected/anti-cheat processes reusing an old PID no longer block recovery.
- **CLI recovery checks:** Routed `sim-display apply` / `isolate` through the same hardened `revert.json` validation as the engine so corrupt or expired recovery files no longer block CLI switching.
- **Multi-monitor wake wait:** `enable_all()` now waits for all available connected targets (`QDC_ALL_PATHS`) rather than the pre-extend active count, avoiding early return while monitors are still re-attaching.
- **Atomic EDID override writes:** `apply_surround_edid_match()` now rolls back earlier `EDID_OVERRIDE` writes if patching a subsequent monitor fails.
- **Clean IPC quit & installer quoting:** Flushed `IpcResponse::Ack` before exiting on non-tray quit requests, and escaped single quotes in the PowerShell scheduled-task migration command.

### UI & Polish

- Removed the duplicate "Game rules" heading and subtitle on the Game rules page.
- Stretched Window sizing profile cards to a uniform full width.
- Added a subtle note on the Fullscreen automation page clarifying that Game rules and fullscreen game rules are configured separately (with Hungarian translation).
- Updated `startup_enabled()` to check the Task Scheduler COM API first before falling back to `schtasks.exe`, and slowed the one-time scaling-recovery setup poll from 500 ms to 1500 ms.
- Ignored local `release-*.sh` helper scripts in `.gitignore`.

## [1.2.4] - 2026-12-22

### Installer

- **No more "all users or just me" question.** The installer always installs to Program Files, so starting with Windows as administrator works without extra steps.
- **Old per-user copies are removed** during installation or update. Profiles, rules and logs are kept, and shortcuts and the startup entry are moved to the new copy.
- Installing and updating now show one Windows administrator prompt.

## [1.2.3] - 2026-12-21

### Security

- **Administrator startup only from a protected folder:** the elevated startup task is now created only when Sim Display is installed under Program Files. A task from an earlier version that points at a user-writable folder is removed the next time Sim Display runs as administrator, and replaced with a normal startup entry.
- **Install for all users:** the installer now lets you choose between a per-user install and an all-users install in Program Files. To get administrator startup back, uninstall, run the new installer, choose "Install for all users", then tick "Start with Windows" while running as administrator.

### Fixes

- A restore hotkey containing non-ASCII characters no longer crashes the app.
- A reused process ID no longer makes `revert.json` look owned by another running copy.
- A corrupt `revert.json` is moved to a backup instead of blocking display switching.
- An expired `revert.json` is kept as a backup instead of being deleted.
- `sim-display enable-all` keeps `revert.json` when another running copy owns it.
- Ctrl+C or closing the window during `sim-display run` restores your displays.
- Quitting waits for window positions to be restored before the app exits.

### Internal

- The command line, engine, tray and GUI now share one restore path.
- Split the GUI pages and engine recovery code into separate files.
- Removed the duplicate dependency audit from CI.

## [1.2.2] - 2026-12-19

### Polish & Fixes

- **Overview status indicator & monitor summary (`src/bin/sim-display-gui/main.rs`):** Replaced the missing `●` glyph next to `idle` with a painted status dot and added a `|` separator between monitors in the Overview spec summary.
- **Locale-independent startup task check (`src/sys.rs`):** Replaced English stderr matching in `task_query_state()` with Task Scheduler COM `GetTask()` `HRESULT` checks so non-English Windows locales detect elevated startup tasks accurately.
- **Complete Hungarian activity log translations (`src/i18n.rs`):** Added Hungarian translations for newer Surround, scaling recovery, hook, launch, and `revert.json` log messages.

## [1.2.1] - 2026-12-19

### Superseded

- Intermediate build containing an earlier attempt at the `v1.2.2` fixes; superseded by `v1.2.2` after a GitHub release tag collision left the previous build attached to `v1.2.1`.

## [1.2.0] - 2026-12-19

### Desktop Restore, Surround Recovery & Reliability

- **Reliable NVIDIA Surround scaling recovery (`src/sys.rs`, `src/nvapi.rs`, `src/engine.rs`):** Restored the on-demand `NT AUTHORITY\SYSTEM` scaling helper (`SimDisplayScalingRestore`, protocol `7`) with hardened user-scoped ACLs, moved the post-restart display-return wait out of Session 0 into the interactive user session, and ordered exit recovery cleanly (`ScalingConfig` restore & adapter restart → apply saved layout once → verify `NV_SCALING` with retries).
- **Updater no longer resets displays (`src/bin/sim-display-gui/update_worker.rs`):** Switched the updater exit call to `tray::request_quit_without_revert()` so updating never triggers a display revert or adapter restart.
- **Protect Windows taskbars & faster window restore (`src/win_placement.rs`, `src/engine.rs`):** Explorer taskbar and shell windows are skipped during window capture/restore, and post-restore window-settle delays run off the main revert path.
- **Safer helper setup & diagnostics (`src/sys.rs`, `src/config.rs`, `src/updater.rs`):** Fail-closed reparse-point checks, protected IPC/helper validation, future config schema protection, and visible updater failure logs.
- **Note:** Reapprove **Set up once** once in Surround settings if upgrading from `v1.1.x`.

## [1.1.8] - 2026-12-18

### Hotfix

- Updated the one-time NVIDIA scaling recovery helper to run as SYSTEM for protected registry restoration and adapter recovery. Reapprove setup once after reinstall; recovery stays on-demand.

## [1.1.7] - 2026-12-16

### Complete Engine Overhaul & State-Machine Fixes

- **Full Background Engine & State-Machine Overhaul ( `src/engine.rs` ):** Fixed concurrency, timer-scheduling, process-tracking, and display-state bugs across the entire background engine (`src/engine.rs`) so profile switches, window rules, and desktop restores execute reliably without getting stuck.
- **Zero Busy-Spin Loops & Idle CPU Fixes ( `src/engine.rs` ):** Eliminated a 1,000 Hz busy-spin loop when `restore_on_alt_tab` and NVIDIA Surround were both enabled, and ensured every window scan and focus retry advances its deadline cleanly.
- **Live Rule Edits & Alt-Tab Restore Fixes ( `src/engine.rs` ):** Reconciled mid-session rule edits immediately (including toggling `restore_on_alt_tab` on or off while a game is unfocused, or removing profiles/isolation from a running rule) and added a startup focus grace timeout for launched games that open minimized or behind a launcher.
- **Fast Window-Title Matching & Reliable Config Reloads ( `src/engine.rs` ):** Added a bounded post-focus re-check window so games that set their window title after taking focus are detected immediately instead of waiting 5 seconds, ensured explicit config syncs reload on same-tick writes, and hardened Win32 handle lifetimes and hook validation.

## [1.1.6] - 2026-12-16

### Stuck GPU Scaling Fix & Transient Display Query Errors

- **Automatic Display Adapter Restart When Scaling Restore Fails (`src/engine.rs`):** On setups where the center monitor uses an `EDID_OVERRIDE` (needed for 240+ Hz Surround), the NVIDIA driver could stay locked on **GPU** scaling after Surround exit. `NvAPI_DISP_SetDisplayConfig` then failed with `-1` for every variant and the NVIDIA App greyed out the **Display (Megjelenítő)** option until a reboot or an EDID rematch. If the normal scaling restore fails and Sim Display is elevated, it now restarts the display adapter (`pnputil /restart-device`, the same step EDID matching uses), waits for the driver to re-enumerate and retries the scaling restore. The EDID override is left untouched.
- **Clear Log When Not Elevated (`src/engine.rs`):** If the restore fails without admin rights, the log now says that running elevated is required to restart the display adapter, instead of silently leaving scaling on GPU.
- **Fixed `monitor refresh failed: QueryDisplayConfig ... (0x8007001F)` (`src/display.rs`, `src/bin/sim-display-gui/main.rs`):** `QueryDisplayConfig` and `GetDisplayConfigBufferSizes` now retry `ERROR_GEN_FAILURE` for up to about 1.2 seconds while the GPU driver rebuilds display paths (Surround enter/exit, adapter restart, mode switches) instead of failing on the first attempt, which also makes layout switches more reliable. The GUI additionally only logs a monitor refresh failure if the same error persists across two refreshes, so transient driver hiccups no longer show up in the activity log.

## [1.1.5] - 2026-12-15

### Reliable Surround Exit & Automatic NVIDIA Display Scaling Restore

- **Fixed Wrong `NvAPI_Mosaic_EnableCurrentTopo` Interface ID (`src/nvapi.rs`):** Earlier v1.1.5 builds resolved `0x5B1EE971` instead of NVIDIA's official `0x5F1AA66C`, so the native Control Panel disable path was never called and Surround exit always fell back to `SetDisplayGrids`, failing with `-149` (`NVAPI_TOPO_NOT_POSSIBLE`) and leaving desktop restore stuck on `SetDisplayConfig(extend) failed: 31`. The correct ID is now resolved and invoked first, polling up to 4 seconds for Surround to become inactive before falling back.
- **Layered Surround Exit Fallbacks (`src/nvapi.rs`):** If the native disable call fails or does not tear down Surround, `disable_surround()` now tries a `1×1` split with each monitor's saved native mode, then the active Surround grid's known-valid mode, then a single-display `1×1` reset, reporting every attempt's exact status if all fail.
- **Automatic Restoration of Display (Megjelenítő) Scaling (`src/nvapi.rs`, `src/engine.rs`):** Before enabling Surround, Sim Display snapshots each monitor's native mode and `NV_SCALING` value (`NvAPI_DISP_GetDisplayConfig`, using the documented three-pass protocol) and never overwrites that snapshot with an already-active Surround topology. After exiting Surround and restoring the desktop layout, `restore_display_scaling()` replays the scaling choice (e.g. Display/Balanced instead of GPU scaling forced by Surround) through `NvAPI_DISP_SetDisplayConfig` with `NV_DISPLAYCONFIG_SAVE_TO_PERSISTENCE`, validates first, verifies the read-back value, retries with sanitized/target-only fallbacks if the driver rejects fields, and retries after transient driver busy states. It now runs even if `revert.json` is missing/expired or layout restore fails, is also invoked by the CLI `restore` command, and the snapshot is persisted next to `revert.json` so crash recovery restores scaling as well.

## [1.1.4] - 2026-12-15

### Fixed NVIDIA Display Scaling Restore (`NVAPI_ERROR -1`)

- **Fixed `NvAPI_DISP_SetDisplayConfig(restore scaling) failed (-1)` (`src/nvapi.rs`):** Cleared output-only fields returned by `NvAPI_DISP_GetDisplayConfig` (`timing`, `timing_override = CURRENT`, `connector`, `tv_format`, `source_mode_info.color_format = Unknown`, `os_adapter_luid = NULL`) and pre-validated with `NV_DISPLAYCONFIG_VALIDATE_ONLY` before committing `NV_DISPLAYCONFIG_SAVE_TO_PERSISTENCE` (removing `DRIVER_RELOAD_ALLOWED`), so high-refresh DSC / DisplayID monitors safely restore **Display (Megjelenítő)** scaling without `-1` or disturbing NVIDIA App options. Also added a target-only fallback (`source_mode_info = NULL`) and preserved the pre-Surround Display-scaling snapshot if an earlier restore fails.

## [1.1.3] - 2026-12-15

### Locale-Independent GPU Restart & NVAPI Polish

- **Fixed Non-English Windows GPU Driver Restart (`src/edid.rs`):** `restart_display_adapters()` previously matched English `"Instance ID:"` in `pnputil.exe` output, which failed on Hungarian and other non-English Windows installations (`Példányazonosító:`). Added locale-independent PnP Instance ID parsing (`parse_pnputil_display_instance_ids`) backed by English and Hungarian unit tests.
- **Clean Atomic `EDID_OVERRIDE` Writes (`src/edid.rs`):** Clears any pre-existing `EDID_OVERRIDE` tree before writing new blocks so stale higher-index blocks cannot linger after re-patching.
- **Faster Single-Session NVAPI Settle & Scaling Retry (`src/nvapi.rs`, `src/engine.rs`):** Eliminated redundant `nvapi64.dll` load/unload cycles during `engine::revert()` and Surround exit settling (`wait_until_surround_inactive`), and added a `NV_DISPLAYCONFIG_DRIVER_RELOAD_ALLOWED` fallback retry in `restore_display_scaling()`.
- **Minor Allocation Cleanups (`src/config.rs`):** Reused existing string buffers with `clone_from()` during config normalization.

## [1.1.2] - 2026-12-15

### Surround Exit Primary Display & Window Placement Fix

- **Automatic NVIDIA Display Scaling Restore (`src/nvapi.rs`, `src/engine.rs`):** Snapshots each monitor's `NV_SCALING` mode (`NvAPI_DISP_GetDisplayConfig`) before enabling Surround and automatically restores it (`NvAPI_DISP_SetDisplayConfig`) after exiting Surround so NVIDIA's scaling device (*Perform scaling on / Méretező eszköz*) automatically returns to **Display (Megjelenítő)** instead of staying stuck on **GPU**.
- **Primary-First Surround Exit (`src/nvapi.rs`):** Remembers the Windows primary monitor's NVAPI `displayId` before enabling Surround and places it first in the `1×1` split grid array when disabling Surround, so NVIDIA brings up your main center monitor as primary immediately instead of temporarily dumping the taskbar and windows onto a side monitor.
- **Cross-Monitor Maximized Window Restoration (`src/win_placement.rs`):** Fixed a Win32 `SetWindowPlacement` quirk where maximized windows stayed stranded on another monitor by restoring them in two steps (`SW_SHOWNORMAL` onto the saved monitor rect, then `SW_SHOWMAXIMIZED`).
- **Post-Surround Window Re-Verification (`src/engine.rs`):** After exiting Surround and restoring your desktop layout, waits 600 ms for Windows Explorer to settle the taskbar before restoring desktop window placements, followed by a second background verification pass 1.2 s later to beat late `WM_DISPLAYCHANGE` clamping.

## [1.1.1] - 2026-12-15

### Hotfix — Exiting NVIDIA Surround

- **Fixed `NVAPI_INVALID_ARGUMENT (-5)` When Exiting Surround (`src/nvapi.rs`):** `disable_surround()` previously passed zeroed `displaySettings` (`0x0 @ 0 Hz`) when splitting Surround back into `1×1` grids, which NVAPI rejects with `-5`. It now preserves valid non-zero `displaySettings` from the active Surround grid, and adds layered fallbacks to `NvAPI_Mosaic_EnableCurrentTopo(0)` and single-display `1×1` reset so exiting Surround always succeeds.
- **DisplayConfig Settle Wait After Surround Exit (`src/engine.rs`):** After disabling Surround, `engine::revert` now waits up to 4 seconds until `QueryDisplayConfig` succeeds cleanly before applying `revert.json`, preventing transient `SetDisplayConfig` error `31` (`ERROR_GEN_FAILURE`) while the NVIDIA driver rebuilds independent display paths.

## [1.1.0] - 2026-12-15

### NVIDIA Surround Automation & EDID Timing Matcher

- **Direct NVIDIA Surround Control (`src/nvapi.rs`):** Dynamically loads `nvapi64.dll` (zero impact on AMD/Intel systems) and controls NVIDIA Surround/Mosaic topologies directly via `NvAPI_Mosaic_SetDisplayGrids` / `NvAPI_Mosaic_EnumDisplayGrids` so Windows sees a single logical display (`5760x1080 @ 240 Hz`, etc.) and **G-Sync remains active across all three monitors**.
- **Built-In Surround EDID Timing Matcher (`src/edid.rs`):** Parses live monitor EDID 1.4 / CTA-861 Detailed Timing Descriptors, automatically detects sync polarity and pixel-clock mismatches across mixed monitors (such as `1440p 300 Hz` center + `1080p 240 Hz` side monitors where NVIDIA Surround would otherwise cap to `120 Hz`), writes reversible Windows `EDID_OVERRIDE` entries while preserving native `1440p 300 Hz` and DisplayID/VRR blocks verbatim, restarts the GPU display adapter via `pnputil.exe`, and provides 1-click **Reset EDID overrides**.
- **Per-Game Surround Rules:** Added **"Use NVIDIA Surround (enables G-Sync across triples)"** to Game Rules (`SurroundRule` with per-monitor resolution, refresh rate, and optional bezel correction). Automatically disables Alt-Tab restore during Surround mode, saves your normal desktop layout before switching, and exits Surround + restores your exact desktop layout (including DPI and window positions) when the game closes or via the emergency restore hotkey.
- **Layouts Surround Panel & Localization:** Added the **NVIDIA Surround & EDID Timing Matcher** card under **Layouts** with live per-monitor compatibility diagnostics, one-click **Match EDID timings**, **Reset EDID overrides**, **Enable Surround now**, and **Exit Surround / Restore** controls—fully localized in English and Hungarian and backed by real-hardware EDID unit tests.
- **Optional Restore Hotkey:** The emergency restore hotkey is now **unbound (disabled) by default** and remains optionally configurable in **Settings**.

## [1.0.0] - 2026-12-15

### First Stable Release — Sim Display v1.0.0

Sim Display **v1.0.0** is the first stable release of the automatic Windows monitor layout manager for gaming, sim racing, and multi-monitor workstations.

#### Core Capabilities
- **Multi-Monitor Display Profiles:** Capture, save, and switch monitor layouts including resolution, exact refresh rate (batched single-pass `SetDisplayConfig`), orientation, per-monitor DPI scaling, primary monitor, HDR state (parallel settlement), and mixed-resolution triple-screen setups.
- **Zero-Poll Event-Driven Automation:** Automatically switches layouts when configured games launch or when fullscreen apps run, isolates your active monitor by turning off other displays, handles optional Alt-Tab restore/re-apply, and waits directly on the game's Windows process handle (`WaitForMultipleObjects`) for **0 polls/sec** during gameplay and sub-millisecond restoration on exit.
- **Window Sizing & Desktop Recovery:** Span game windows across multiple monitors or apply custom borderless/windowed rectangles, restore desktop window placements safely (verified by PID + window class), recover automatically after unexpected interruptions (`revert.json`), and restore instantly with the customizable global emergency hotkey (`Ctrl+Alt+Shift+R`).
- **System Tray, Backup & Localization:** Lightweight resident tray daemon with a separate on-demand GUI process that exits cleanly when closed, **Settings > Backup & diagnostics** (Open data folder, Export/Import validated JSON config, Copy diagnostics), full **English & Hungarian** localization, and a companion CLI (`sim-display.exe`).
- **Branded Installer & Cryptographic Self-Updater:** Branded Windows installer (`sim-display-setup.exe`) and portable archive (`sim-display-portable-windows-x64.zip`) with crisp Windows-standard hybrid icons across all EXEs, plus an automatic updater enforcing GitHub HTTPS host pinning, **Minisign (Ed25519)** signed checksums, and **SHA-256** verification.

#### Final Hardening & Changes Since `v0.9.7`
- **Native Windows Clipboard Fix:** Enabled `eframe`'s `clipboard` feature so **Copy diagnostics**, **Copy log**, and `Ctrl+C` / `Ctrl+V` write directly to the native Windows OS clipboard instead of egui's in-app fallback.
- **Zero `.unwrap()` / `.expect()` Across All Production Code:** Replaced the remaining production `.unwrap()` in `updater::download_and_install` and `.expect()` in `ipc::generate_ipc_token` with explicit error propagation, moved the 64 KiB download buffer off the worker thread stack, hardened download file creation with `create_new(true)`, removed redundant clones, and tightened mutex scoping before `Condvar::notify_all()`.
- **Up-to-Date, Leaner Dependencies:** Updated all Cargo crates to the latest versions (`eframe`/`egui` `0.38.1`, `windows` `0.101`, `ureq` `3.6`, `rfd` `0.18`, `ed25519-dalek` `3.0`, `sha2` `0.11`, `tracing` `0.1.45`), moved Windows-only `eframe` and `windows` under `[target.'cfg(windows)'.dependencies]`, and removed unused `wgpu`, `x11`, and `wayland` features.
- **Updated Documentation:** Refreshed `README.md` and `SECURITY.md` to reflect the v1.0.0 event-driven architecture, Overlapped Named Pipe IPC, Backup & Diagnostics tools, and full updater security model.

#### Downloads
- **`sim-display-setup.exe`** — Recommended Windows x64 installer (no admin required, preserves settings on upgrade).
- **`sim-display-portable-windows-x64.zip`** — Self-contained portable archive (`sim-display-gui.exe` + `sim-display.exe`).
- **`sim-display-checksums.sha256` / `.minisig`** — SHA-256 checksums signed with Minisign (Ed25519).

## [0.9.7] - 2026-12-15

### Windows App Icons & Branded Installer

- **Crisp Windows-Standard Icons Across All EXEs:** Regenerated `assets/icon.ico` in standard Windows hybrid format (uncompressed 32-bit BGRA BMP/DIB for `16x16` through `128x128` + PNG for `256x256`) with a properly centered rounded-square emblem and updated `assets/icon-64.rgba` to match—ensuring the Sim Display logo displays crisply on `sim-display-setup.exe`, `sim-display-gui.exe`, `sim-display.exe` (both installed and portable), taskbar, tray, and Start Menu / Desktop shortcuts.
- **Automated CI Icon Verification:** Added a Windows CI check (`Verify embedded EXE icons`) that inspects `RT_GROUP_ICON` resources in `sim-display-gui.exe`, `sim-display.exe`, and `dist/sim-display-setup.exe` on every build.
- **Branded Inno Setup Installer:** Added custom dark-slate wizard sidebar (`assets/wizard-sidebar.bmp`) and header (`assets/wizard-small.bmp`) artwork, full PE `VersionInfo` metadata on `sim-display-setup.exe`, and explicit icon indices on shortcuts and `UninstallDisplayIcon`.

### Self-Updater Hardening

- **Preserve Custom Install Folders:** Silent installer self-updates now pass `/DIR="<current install folder>"` so upgrades always install into the active application directory.
- **Resilient Portable Upgrades:** Portable `.zip` updates now wait for both `sim-display-gui` and `sim-display` processes to exit and retry file moves/copies up to 3 times with backoff to handle transient antivirus file scans cleanly.

### Backup & Diagnostics Tools (Settings)

- **Open Data Folder:** One-click button to open `%APPDATA%\sim-display` in File Explorer (de-elevated safely when running as Administrator).
- **Export / Import Configuration:** Native JSON save/load dialogs with full schema validation (`config::parse_and_normalize`) before applying imported backups.
- **Copy Diagnostics:** Copies a privacy-safe troubleshooting summary (app version, elevation/tray state, connected display modes/DPI/HDR, automation settings, and recent activity log entries) straight to the clipboard, fully localized in English and Hungarian.

## [0.9.6] - 2026-12-15

### Self-Updater Fix

- **Fixed In-App Self-Updater Execution:** Replaced the broken `cmd.exe /C "call \"%UPD_SCRIPT%\""` launcher introduced in v0.9.4 (where Rust's Windows argument escaping caused `cmd.exe` to fail on backslash-escaped quotes) with direct `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File` scripts (`upd-setup.ps1` / `upd-zip.ps1`) resolved from `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe`.
- **Reliable Cleanup & Error Logging:** Set the helper working directory to `%TEMP%` so the staging and install folders are never locked during install/cleanup, cleared `UPD_*` environment variables before relaunching the updated binary, and logged any update error to `%APPDATA%\sim-display\log.txt`.
- *Upgrade note:* If you are updating from **v0.9.4** or **v0.9.5**, download and run the **v0.9.6** installer or portable zip manually once so the fixed updater is installed; future in-app updates from v0.9.6 onward will run automatically.

### Engine, Display & IPC Refinements

- **Fullscreen Auto-Isolation Fixes:** Respawned `ProcessExitWatcher` when an auto-isolated fullscreen game switches to a child/sibling PID, and ran one initial `fg_tick()` on startup or config enable so already-focused fullscreen games are detected immediately even when `EVENT_SYSTEM_FOREGROUND` is active.
- **PID-Reuse Cache Protection:** Added a 5-second TTL to `Engine::exe_for_pid` so recycled Windows PIDs can never return a stale executable name during long uptime.
- **Faster IPC & Batched Exact-Refresh Fallback:** Avoided cloning/serializing `Config` in `SendCmd`, `CheckUpdates`, `InstallUpdate`, and `DismissUpdate` IPC responses, passed `bWait = true` to `GetOverlappedResult` after synchronous overlapped reads/writes, and skipped per-monitor `force_exact_rate` retries for displays that already settled during the batched `SetDisplayConfig` commit.
- **Expanded Unit Tests:** Added unit tests for `updater::ensure_https` GitHub host pinning and `tray::select_ico_image` 32x32 `.ico` parsing.

## [0.9.5] - 2026-12-15

### Background Engine & Gaming Performance

- **Zero-Poll Gameplay Monitoring (`WaitForMultipleObjects`):** Active game rules and fullscreen-isolated games now wait directly on the game's OS process handle via `ProcessExitWatcher`, dropping background polling to **0 polls/sec** during steady gameplay while restoring your desktop layout in **<1 ms** upon game exit.
- **Zero-Allocation UTF-16 Process Scanning:** Pre-encodes enabled rule executable names to lowercase UTF-16 when configuration changes and compares `PROCESSENTRY32W.szExeFile` in place—eliminating hundreds of per-scan `String` allocations and `HashMap` rebuilds. Skips `CreateToolhelp32Snapshot` completely while idle when no game rules are enabled.
- **Instant Foreground Rule Detection & Event-Driven Focus:** Matches newly focused game windows on `EVENT_SYSTEM_FOREGROUND` with 0 ms latency (allowing the fallback idle scan interval to relax to 5 s) and eliminates 250 ms–500 ms periodic focus polling when the foreground WinEvent hook is active unless an Alt-Tab or fullscreen countdown is actively ticking.
- **Zero-Clone Config Sharing:** Stored `Arc<Config>` inside `engine::Shared` so window-focus wakeups and status checks never deep-clone `Config`, and relaxed idle `config.json` stat checks from 2 s to 30 s while preserving instant reload on `TRAY_SYNC_CONFIG_MESSAGE`.

### Faster Display Switching

- **Single Batched `SetDisplayConfig` Exact-Refresh Commit:** Retimes all monitors needing exact refresh rates (e.g. 300.00 Hz vs. 299.95 Hz) in one shared `query_paths` + `query_all_paths` + `SetDisplayConfig` commit instead of separate mode-sets per monitor, falling back per-monitor only if a display does not settle.
- **Reduced Win32 Display Queries & Parallel HDR Settlement:** Reused pre-enumerated displays inside `display::apply`, replaced post-commit full `capture()` with lightweight geometry-only verification (skipping redundant DPI/HDR queries), combined HDR support and state into a single `DisplayConfigGetDeviceInfo` call, and waited for all toggled HDR displays to settle under one shared 600 ms deadline.

### Leaner GUI IPC & Memory Footprint

- **Overlapped Named Pipe I/O:** Replaced the 15 ms `PeekNamedPipe` polling loop with true Windows Overlapped I/O (`FILE_FLAG_OVERLAPPED` + `WaitForSingleObject` + `CancelIoEx`), eliminating ~66 timer wakeups/sec while the GUI is open and delivering 0 ms request latency.
- **Delta-Only `UiSnapshot` Transfers:** Added `since_cfg_rev` to `GetState` so unchanged polls return `cfg: None` instead of cloning and serializing the full `Config` every 500 ms.
- **Proactive Working-Set Trimming:** Trims resident memory (`sys::trim_working_set`) when all GUI clients disconnect, after background update checks finish, and when returning to idle after a game exits.

## [0.9.4] - 2026-12-15

### Security & Memory Safety

- **Hardened Elevated Startup Task Staging:** Elevated "Start with Windows" task registration now stages its temporary task XML inside a protected Administrators/SYSTEM-only directory (`%ProgramData%\sim-display`) with random filenames and `create_new` instead of `%TEMP%`.
- **Hardened Batch Hook Validation:** `.bat`/`.cmd` pre-launch and post-exit hooks now reject shell metacharacters across all arguments in addition to the program path.
- **No Silent Elevated Fallback:** De-elevated game and hook launching no longer falls back to launching child processes as Administrator if Explorer token duplication fails, and strips internal IPC tokens from child environments.
- **Updater Host Pinning & Hardening:** Pinned update downloads to official GitHub HTTPS hosts with `https_only` redirects, enforced protected Admins+SYSTEM DACLs on elevated staging directories, guarded stale stage cleanup against reparse points, and fixed batch script invocation for usernames containing spaces or special characters.
- **Win32 ACL Alignment Fix:** Fixed `TOKEN_USER` buffer alignment in `win_acl::SecurityDescriptor::current_user_only` using an 8-byte aligned buffer and native wide-path encoding.

### Display, Tray & Engine Reliability

- **Eliminated Double Display Flicker:** `display::apply` now verifies mode/position commit independently of DPI scale, exact refresh rational, and HDR before retrying, aligns `same_layout` refresh tolerance (`0.1 Hz`) with `display.rs`, removes a redundant exact-refresh pass, and stops synthesizing artificial exact rationals.
- **High-Bandwidth & DisplayConfig Robustness:** Added an `ERROR_INSUFFICIENT_BUFFER` retry loop to `QueryDisplayConfig`, fixed `synth_target_mode` `u32` overflow on >4.29 GHz pixel clocks (e.g., 8K@120Hz / 4K@240Hz), avoided 600ms HDR stalls on SDR displays, and flushed pending registry changes on `legacy_detach` errors.
- **Native `.ico` Parsing & Reliable Tray Events:** Replaced `LookupIconIdFromDirectoryEx` misuse on raw `.ico` bytes with a proper `ICONDIR` parser selecting the crisp 32x32 icon, replaced `PostThreadMessageW` forwarding with an event queue so tray messages are never dropped while the popup menu is open, added FFI panic guards, reloaded hotkeys on external config sync, and preserved active display layouts during "Restart as administrator".
- **Window Matching & Placement Safety:** Title-filtered game window rules no longer fall back to resizing an unrelated window when the target window hasn't opened yet; window placement restoration now verifies PID and window class name to prevent recycled `HWND` teleportation; added `CoreWindow`/`DesktopShellWindow` to fullscreen shell exclusions.
- **Engine & Recovery Fixes:** Fixed the 15-second unconfirmed-profile rollback timer when the watcher is idle/off and added an in-app **Confirm layout / Revert now** banner; prevented 12h `revert.json` expiry from deleting active recovery files during long sessions; cleaned up stale `revert.json` on no-op/failed applies; made WinEvent foreground notifications run immediately; fixed multi-rule disambiguation by `exe_path`/`window_title` and `rule.id`; ran `pre_launch` hooks asynchronously so emergency restore hotkeys stay responsive; stopped repeated window-rule failure log spam; synchronized log rotation; and acquired `config.lock` during `config::load()`.
- **Hotkey & Installer Fixes:** Fixed parsing of `+` and `Numpad+` hotkeys (e.g. `Ctrl+Alt++`, `Ctrl+Alt+Numpad+`), improved non-elevated detection of elevated scheduled tasks during startup disable and uninstall, and guarded the uninstall data-deletion prompt during silent uninstalls.

### Performance, GUI & Maintainability

- **Dramatically Lower GUI Idle & Interaction Overhead:** Throttled daemon IPC polling from every mouse/UI frame to 500ms (with instant refresh on mutations), switched Activity log fetching to incremental deltas, added a 30s idle timeout to Named Pipe IPC client threads, eliminated per-drag-frame DisplayConfig queries while adjusting refresh rates, replaced `display::capture()` in window span checks with lightweight GDI `EnumDisplayMonitors`, and stack-buffered `process_full_path()`.
- **UI Polish & Localization:** Added startup synchronization for tray initialization, replaced silent exit on transient IPC errors with an auto-reconnecting banner, guarded DPI-change resizing while minimized, refreshed `hotkey_draft` on external config reload, fixed dynamic localization of update status messages and untranslated labels, properly gated the `cpu-diag` Cargo feature and truthy env var parsing, and modularized `sim-display-gui` into focused `ipc`, `update_worker`, `monitor_map`, and `main` modules.

## [0.9.3] - 2026-12-14

### Exact Refresh Rate Selection (300 Hz vs. 299.95 Hz)

- **Exact Refresh Rational Matching:** Queries `QueryDisplayConfig(QDC_ALL_PATHS)` to resolve the exact `Numerator / Denominator` refresh rate closest to the requested Hz (e.g., `300000/1000` instead of `299.95 Hz`), clears stale target `modeInfoIdx` entries, and applies it via `SetDisplayConfig`.

## [0.9.2] - 2026-12-14

### Per-Monitor Max Refresh Rate & Profile Hz Controls

- **Max Hz per Monitor in Triple-Screen Builder:** Added a `Max Hz per monitor` option (enabled by default) when creating 3-monitor layouts, automatically selecting each display's highest supported refresh rate at its target resolution (e.g., 240 Hz on side monitors and 300 Hz on the center monitor at 1920x1080).
- **Custom Center & Side Refresh Rates:** When `Max Hz per monitor` is unchecked in mixed-resolution triple mode, center and side refresh rates can be configured independently.
- **Per-Monitor Refresh Editing on Saved Profiles:** Added inline Hz adjustment and a one-click `Max` button for each monitor inside saved profiles under Display layouts.

## [0.9.1] - 2026-12-14

### What's Changed

- Improved display switching and restoration, including HDR, DPI, and multi-monitor handling.
- Improved game detection, profile confirmation, and automatic revert behavior.
- Hardened the auto-updater with signed version validation, safer staging, and rollback.
- Improved tray reliability, startup handling, and installer support.
- Updated CI and build workflows.

**Full Changelog:** https://github.com/AbayDominik/simdisplay/compare/v0.9.0...v0.9.1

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
