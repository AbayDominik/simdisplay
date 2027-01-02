//! Saved-layout recovery: the one restore path shared by the engine, tray, GUI and CLI.
use super::*;
use std::time::SystemTime;

static LAST_RESTORE_HAD_MISSING_MONITORS: AtomicBool = AtomicBool::new(false);

pub(super) fn last_restore_had_missing_monitors() -> bool {
    LAST_RESTORE_HAD_MISSING_MONITORS.load(Ordering::Acquire)
}

fn apply_best_effort_for_restore(profile: &Profile) -> Result<bool> {
    match display::apply_best_effort_detailed(profile) {
        Ok((changed, missing)) if missing.is_empty() => {
            LAST_RESTORE_HAD_MISSING_MONITORS.store(false, Ordering::Release);
            Ok(changed)
        }
        Ok((_, missing)) => {
            LAST_RESTORE_HAD_MISSING_MONITORS.store(true, Ordering::Release);
            Err(anyhow::anyhow!(
                "partially restored; missing monitor(s): {}",
                missing.join(", ")
            ))
        }
        Err(e) => {
            LAST_RESTORE_HAD_MISSING_MONITORS.store(false, Ordering::Release);
            Err(e)
        }
    }
}

pub(super) enum RevertRead {
    Valid(RevertFile),
    OwnedByOther(u32),
    Expired,
    Missing,
    Unreadable,
    Corrupt,
}

pub(super) fn read_revert_state(enforce_max_age: bool) -> RevertRead {
    let Ok(p) = config::revert_path() else {
        return RevertRead::Missing;
    };
    let meta = match std::fs::symlink_metadata(&p) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return RevertRead::Missing,
        Err(_) => return RevertRead::Unreadable,
    };
    if enforce_max_age && !meta.file_type().is_symlink() {
        if let Ok(modified) = meta.modified() {
            if modified.elapsed().is_ok_and(|age| age > REVERT_MAX_AGE) {
                return RevertRead::Expired;
            }
        }
    }
    let Ok(bytes) = std::fs::read(&p) else {
        return RevertRead::Unreadable;
    };
    let Some(rf) = config::parse_revert_bytes(&bytes) else {
        return RevertRead::Corrupt;
    };
    // Windows reuses PIDs, so a live PID only counts if it is still Sim Display.
    // Fall back to a Toolhelp snapshot when OpenProcess fails so elevated Sim Display
    // stays protected while unrelated anti-cheat/protected processes do not false-match.
    if rf.pid != 0 && rf.pid != std::process::id() && pid_is_alive(rf.pid) {
        let exe_name = sys::process_exe_name(rf.pid).or_else(|| {
            processes().ok().and_then(|list| {
                list.into_iter()
                    .find(|(pid, _)| *pid == rf.pid)
                    .map(|(_, name)| name)
            })
        });
        if exe_name.is_some_and(|name| name.to_ascii_lowercase().starts_with("sim-display")) {
            return RevertRead::OwnedByOther(rf.pid);
        }
    }
    RevertRead::Valid(rf)
}

/// Keeps a recovery file that can no longer be used, under a new name.
pub(super) fn set_aside_revert(sh: &SharedRef, reason: &str) -> bool {
    let Ok(path) = config::revert_path() else {
        return false;
    };
    let secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let backup = path.with_file_name(format!("revert.json.{reason}-{secs}.bak"));
    match std::fs::rename(&path, &backup) {
        Ok(()) => {
            log(
                sh,
                format!("recovery file is {reason}; moved to {}", backup.display()),
            );
            true
        }
        Err(e) => {
            log(sh, format!("could not move {reason} recovery file: {e:#}"));
            false
        }
    }
}

/// Like `read_revert_state`, but moves a corrupt file out of the way.
pub(super) fn revert_state(sh: &SharedRef, enforce_max_age: bool) -> RevertRead {
    match read_revert_state(enforce_max_age) {
        RevertRead::Corrupt if set_aside_revert(sh, "corrupt") => RevertRead::Missing,
        RevertRead::Corrupt => RevertRead::Unreadable,
        other => other,
    }
}

/// Deletes the recovery file unless another running Sim Display process owns it.
pub fn discard_revert() -> Result<(), u32> {
    if let RevertRead::OwnedByOther(pid) = read_revert_state(false) {
        return Err(pid);
    }
    if let Ok(path) = config::revert_path() {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

pub fn has_valid_revert() -> bool {
    matches!(read_revert_state(false), RevertRead::Valid(_))
}

pub fn has_unexpired_revert() -> bool {
    matches!(read_revert_state(true), RevertRead::Valid(_))
}

pub fn mark_shutting_down() {
    SHUTTING_DOWN.store(true, Ordering::Release);
}

/// Saves `revert.json` for a CLI command using the same recovery checks as the engine.
/// Returns `Ok(true)` if a new file was written or `Ok(false)` if a valid snapshot already existed.
pub fn save_revert_for_cli() -> Result<bool> {
    let sh = new_shared();
    match revert_state(&sh, true) {
        RevertRead::Valid(_) => return Ok(false),
        RevertRead::OwnedByOther(pid) => {
            anyhow::bail!(
                "existing revert.json is owned by running Sim Display process {pid}; refusing to change the display layout"
            );
        }
        RevertRead::Unreadable | RevertRead::Corrupt => {
            anyhow::bail!(
                "existing revert.json is unreadable; refusing to change the display layout"
            );
        }
        RevertRead::Expired => {
            let _ = set_aside_revert(&sh, "expired");
        }
        RevertRead::Missing => {}
    }
    let path = config::revert_path()?;
    let prev = Profile {
        name: "previous".into(),
        monitors: display::capture_for_revert()?,
        confirmed: true,
    };
    let windows = win_placement::capture_all();
    config::write_revert(&path, std::process::id(), "cli", prev, windows)?;
    Ok(true)
}

#[derive(Clone, Copy)]
struct ScalingRestoreOutcome {
    restarted_adapter: bool,
    restarted_after_apply: bool,
    complete: bool,
}

fn finish_scaling_restore(
    sh: &SharedRef,
    restarted_adapter: bool,
    mut restarted_after_apply: bool,
    scaling_config_restored: bool,
    display_scaling_restored: bool,
) -> ScalingRestoreOutcome {
    let (extra_restart, config_restored) = if scaling_config_restored || !restarted_adapter {
        (false, scaling_config_restored)
    } else {
        let outcome = crate::nvapi::restore_scaling_config_detailed();
        if let Some(e) = outcome.error {
            log(
                sh,
                format!("could not restore NVIDIA Display/GPU scaling selection: {e:#}"),
            );
            (outcome.restarted_adapter, false)
        } else if outcome.restored {
            log(
                sh,
                "restored NVIDIA Display/GPU scaling selection from the pre-Surround snapshot",
            );
            (outcome.restarted_adapter, true)
        } else {
            (outcome.restarted_adapter, false)
        }
    };
    restarted_after_apply |= extra_restart;
    ScalingRestoreOutcome {
        restarted_adapter: restarted_adapter || extra_restart,
        restarted_after_apply,
        complete: display_scaling_restored && config_restored,
    }
}

fn restore_nvapi_scaling_config(sh: &SharedRef) -> (bool, bool) {
    let outcome = crate::nvapi::restore_scaling_config_detailed();
    if let Some(e) = outcome.error {
        log(
            sh,
            format!("could not restore NVIDIA Display/GPU scaling selection: {e:#}"),
        );
        (outcome.restarted_adapter, false)
    } else if outcome.restored {
        log(
            sh,
            "restored NVIDIA Display/GPU scaling selection from the pre-Surround snapshot",
        );
        (outcome.restarted_adapter, true)
    } else {
        (outcome.restarted_adapter, true)
    }
}

fn restore_nvapi_display_scaling(
    sh: &SharedRef,
    restarted_adapter: bool,
    scaling_config_restored: bool,
) -> ScalingRestoreOutcome {
    let mut last_err = None;
    for attempt in 0..5 {
        match crate::nvapi::restore_display_scaling() {
            Ok(crate::nvapi::DisplayScalingRestore::Restored) => {
                log(sh, "restored NVIDIA display scaling mode");
                return finish_scaling_restore(
                    sh,
                    restarted_adapter,
                    false,
                    scaling_config_restored,
                    true,
                );
            }
            Ok(crate::nvapi::DisplayScalingRestore::NoChange) => {
                return finish_scaling_restore(
                    sh,
                    restarted_adapter,
                    false,
                    scaling_config_restored,
                    true,
                )
            }
            Ok(crate::nvapi::DisplayScalingRestore::MissingDisplay(detail)) => {
                log(
                    sh,
                    format!(
                        "{detail}; keeping scaling snapshot and skipping retries/adapter restart"
                    ),
                );
                return finish_scaling_restore(
                    sh,
                    restarted_adapter,
                    false,
                    scaling_config_restored,
                    false,
                );
            }
            Ok(crate::nvapi::DisplayScalingRestore::Unsupported) => {
                last_err = Some(anyhow::anyhow!(
                    "the NVIDIA driver does not expose a display scaling setter"
                ));
                if attempt < 4 {
                    thread::sleep(Duration::from_millis(500));
                }
            }
            Err(e) => {
                last_err = Some(e);
                if attempt < 4 {
                    thread::sleep(Duration::from_millis(500));
                }
            }
        }
    }
    let Some(e) = last_err else {
        return finish_scaling_restore(
            sh,
            restarted_adapter,
            false,
            scaling_config_restored,
            false,
        );
    };
    log(sh, format!("could not restore NVIDIA scaling mode: {e:#}"));

    // The driver is stuck on GPU scaling for a target (typically the EDID-overridden center
    // monitor after Surround). A display adapter restart is what clears it (same as the
    // manual "rematch EDID" workaround), so do that and retry once.
    if restarted_adapter {
        log(
            sh,
            "NVIDIA scaling mode is still stuck after restoring the saved scaling state and restarting the adapter",
        );
        return finish_scaling_restore(sh, true, false, scaling_config_restored, false);
    }
    if !sys::is_elevated() {
        if !scaling_config_restored {
            log(
                sh,
                "automatic NVIDIA scaling helper did not finish; scaling recovery will retry after reboot or next restore",
            );
        } else {
            log(
                sh,
                "scaling stuck on GPU; run elevated so Sim Display can restart the display adapter",
            );
        }
        return finish_scaling_restore(sh, false, false, scaling_config_restored, false);
    }
    let expected_monitors = display::enumerate().map(|v| v.len()).unwrap_or(1).max(1);
    log(
        sh,
        "restarting display adapter to clear stuck GPU scaling ...",
    );
    if let Err(e) = crate::edid::restart_nvidia_display_adapters() {
        log(sh, format!("display adapter restart failed: {e:#}"));
        return finish_scaling_restore(sh, false, false, scaling_config_restored, false);
    }
    // Wait for displays to return and stabilize before touching scaling again.
    if !display::wait_for_active_monitor_count(expected_monitors, Duration::from_secs(15)) {
        log(
            sh,
            "timed out waiting for displays to stabilize after adapter restart; retrying scaling restore",
        );
    }
    for attempt in 0..4 {
        match crate::nvapi::restore_display_scaling() {
            Ok(crate::nvapi::DisplayScalingRestore::Restored) => {
                log(
                    sh,
                    "restored NVIDIA display scaling mode (after adapter restart)",
                );
                return finish_scaling_restore(sh, true, true, scaling_config_restored, true);
            }
            Ok(crate::nvapi::DisplayScalingRestore::NoChange) => {
                return finish_scaling_restore(sh, true, true, scaling_config_restored, true)
            }
            Ok(crate::nvapi::DisplayScalingRestore::MissingDisplay(detail)) => {
                log(
                    sh,
                    format!("{detail}; keeping scaling snapshot after adapter restart"),
                );
                return finish_scaling_restore(sh, true, true, scaling_config_restored, false);
            }
            Ok(crate::nvapi::DisplayScalingRestore::Unsupported) => {
                if attempt == 3 {
                    log(
                        sh,
                        concat!(
                            "scaling restore still failing after adapter restart: ",
                            "the NVIDIA driver does not expose a display scaling setter",
                        ),
                    );
                } else {
                    thread::sleep(Duration::from_millis(1000));
                }
            }
            Err(e) => {
                if attempt == 3 {
                    log(
                        sh,
                        format!("scaling restore still failing after adapter restart: {e:#}"),
                    );
                } else {
                    thread::sleep(Duration::from_millis(1000));
                }
            }
        }
    }
    finish_scaling_restore(sh, true, true, scaling_config_restored, false)
}

/// Restores NVIDIA display scaling mode and reports adapter restart and completion separately.
fn restore_nvapi_scaling(sh: &SharedRef) -> ScalingRestoreOutcome {
    let (restarted_adapter, scaling_config_restored) = restore_nvapi_scaling_config(sh);
    restore_nvapi_display_scaling(sh, restarted_adapter, scaling_config_restored)
}

/// Restore the layout saved before the last switch (turns monitors back on first if needed).
pub(super) fn revert_with_hook(sh: &SharedRef, post_exit: Option<&str>) -> RestoreResult {
    let res = revert(sh);
    run_hook_command(sh, "post-exit", post_exit);
    res
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreResult {
    Restored,
    /// Nothing to restore from; `scaling_complete` is false if NVIDIA scaling is still wrong.
    NoSavedLayout {
        scaling_complete: bool,
    },
    Incomplete,
    Failed,
}

static DISPLAY_SEQ_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Serializes full display/Surround/scaling/restore sequences across engine and tray shutdown.
/// Lock order is strictly `DISPLAY_SEQ_LOCK` -> `display::DISPLAY_OP_LOCK` -> `Shared` mutex.
pub(super) fn lock_display_seq() -> std::sync::MutexGuard<'static, ()> {
    DISPLAY_SEQ_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Restore used when the caller already holds `DISPLAY_SEQ_LOCK`.
pub(super) fn revert_locked(sh: &SharedRef) -> RestoreResult {
    restore(sh, false, false, false, false)
}

/// Restore used by the engine, tray and GUI.
pub fn revert(sh: &SharedRef) -> RestoreResult {
    let _seq = lock_display_seq();
    restore(sh, false, false, false, false)
}

/// Explicit user action to exit Surround even if Sim Display did not enable it.
pub fn revert_and_exit_surround(sh: &SharedRef) -> RestoreResult {
    let _seq = lock_display_seq();
    restore(sh, false, false, false, true)
}

/// Like `revert`, but finishes window placement before returning (for quit).
pub fn revert_and_wait(sh: &SharedRef) -> RestoreResult {
    let _seq = lock_display_seq();
    restore(sh, false, true, false, false)
}

/// Restore used during Windows shutdown: skips expired recovery files and defers
/// scaling-helper / adapter-restart / Explorer recovery until the next startup.
pub fn revert_on_shutdown(sh: &SharedRef) -> RestoreResult {
    mark_shutting_down();
    let _seq = lock_display_seq();
    restore(sh, false, true, true, false)
}

/// Restore requested directly by the user from the command line: it overrides
/// another process's ownership and finishes window placement before returning.
pub fn restore_now(sh: &SharedRef) -> RestoreResult {
    let _seq = lock_display_seq();
    restore(sh, true, true, false, false)
}

fn restore(
    sh: &SharedRef,
    take_ownership: bool,
    wait: bool,
    shutting_down: bool,
    force_disable_surround: bool,
) -> RestoreResult {
    let shutting_down = shutting_down || SHUTTING_DOWN.load(Ordering::Acquire);
    LAST_RESTORE_HAD_MISSING_MONITORS.store(false, Ordering::Release);
    let gen = bump_restore_generation();
    let mut exited_surround = false;
    if force_disable_surround || crate::nvapi::has_surround_ownership_hint() {
        match crate::nvapi::exit_surround_and_wait(force_disable_surround, Duration::from_secs(10))
        {
            Ok(true) => {
                exited_surround = true;
                log(sh, "NVIDIA Surround disabled");
            }
            Ok(false) => {}
            Err(e) => {
                log(
                    sh,
                    format!("could not exit NVIDIA Surround; keeping recovery state: {e:#}"),
                );
                return RestoreResult::Failed;
            }
        }
    }
    let scaling_pending = exited_surround || crate::nvapi::has_scaling_config_snapshot();
    let scaling_deferred = shutting_down && scaling_pending;
    let should_restore_scaling = !shutting_down && scaling_pending;
    if scaling_deferred {
        log(
            sh,
            "deferring recovery until next startup (system shutting down)",
        );
    }
    let Ok(path) = config::revert_path() else {
        if should_restore_scaling {
            let _ = restore_nvapi_scaling(sh);
        }
        return RestoreResult::Failed;
    };
    let mut state = revert_state(sh, shutting_down);
    if take_ownership {
        if let RevertRead::OwnedByOther(_) = state {
            state = std::fs::read(&path)
                .ok()
                .and_then(|bytes| config::parse_revert_bytes(&bytes))
                .map_or(RevertRead::Unreadable, RevertRead::Valid);
        }
    }
    match state {
        RevertRead::Valid(rf) => {
            if scaling_deferred && !exited_surround {
                return RestoreResult::Incomplete;
            }
            log(sh, "restoring previous layout...");
            let (restarted_adapter, scaling_config_restored) = if should_restore_scaling {
                restore_nvapi_scaling_config(sh)
            } else {
                (false, true)
            };
            if restarted_adapter {
                display::invalidate_refresh_cache();
            }
            let mut apply_res = apply_best_effort_for_restore(&rf.profile);
            log_display_warnings(sh);
            if let Err(e) = &apply_res {
                log(sh, format!("restore failed: {e:#} (revert.json kept)"));
            }
            let scaling_outcome = if should_restore_scaling {
                restore_nvapi_display_scaling(sh, restarted_adapter, scaling_config_restored)
            } else {
                ScalingRestoreOutcome {
                    restarted_adapter: false,
                    restarted_after_apply: false,
                    complete: !scaling_deferred,
                }
            };
            if scaling_outcome.restarted_after_apply {
                display::invalidate_refresh_cache();
                apply_res = apply_best_effort_for_restore(&rf.profile);
                log_display_warnings(sh);
                if let Err(e) = &apply_res {
                    log(
                        sh,
                        format!("re-applying layout after adapter restart failed: {e:#}"),
                    );
                }
            }
            if apply_res.is_ok() {
                notify_display_changed(sh);
                if should_restore_scaling || !rf.windows.is_empty() {
                    // Run window restoration and taskbar recovery off the critical path so
                    // display restores finish immediately while still catching late moves.
                    let delays: &[u64] = if shutting_down {
                        &[0]
                    } else if should_restore_scaling {
                        if scaling_outcome.restarted_adapter {
                            &[600, 1600]
                        } else {
                            &[400, 1000]
                        }
                    } else {
                        &[0, 250, 850]
                    };
                    let saved_windows = rf.windows;
                    let sh_bg = Arc::clone(sh);
                    let place = move || {
                        for &wait_ms in delays {
                            if wait_ms > 0 {
                                thread::sleep(Duration::from_millis(wait_ms));
                            }
                            if RESTORE_GENERATION.load(Ordering::Acquire) != gen {
                                return;
                            }
                            if !saved_windows.is_empty() {
                                let _ = win_placement::restore_all(&saved_windows);
                            }
                        }
                        if !should_restore_scaling || wait || SHUTTING_DOWN.load(Ordering::Acquire)
                        {
                            return;
                        }
                        // Give Explorer extra time in the background before checking taskbar edge so
                        // slow post-Surround repositioning never triggers an unnecessary restart.
                        thread::sleep(Duration::from_millis(1500));
                        if RESTORE_GENERATION.load(Ordering::Acquire) != gen {
                            return;
                        }
                        let Some(first) = win_placement::primary_taskbar_edge_mismatch() else {
                            return;
                        };
                        thread::sleep(Duration::from_millis(1500));
                        if RESTORE_GENERATION.load(Ordering::Acquire) != gen {
                            return;
                        }
                        let Some(second) = win_placement::primary_taskbar_edge_mismatch() else {
                            return;
                        };
                        if second.actual != first.actual || second.configured != first.configured {
                            return;
                        }
                        log(
                            &sh_bg,
                            format!(
                                "primary taskbar mismatch confirmed: expected {}, found {}, rect {:?} on {:?}",
                                win_placement::taskbar_edge_name(second.configured),
                                win_placement::taskbar_edge_name(second.actual),
                                second.taskbar,
                                second.monitor
                            ),
                        );
                        match sys::restart_explorer_shell() {
                            Ok(()) => log(
                                &sh_bg,
                                "detected misplaced primary taskbar; restarted Windows Explorer",
                            ),
                            Err(e) => log(
                                &sh_bg,
                                format!("could not restart Windows Explorer to fix misplaced taskbar: {e:#}"),
                            ),
                        }
                    };
                    if wait {
                        place();
                    } else {
                        thread::spawn(place);
                    }
                }
                if scaling_outcome.complete {
                    log(sh, "previous layout restored");
                    match std::fs::remove_file(&path) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => log(sh, format!("could not remove recovery file: {e:#}")),
                    }
                    RestoreResult::Restored
                } else {
                    log(
                        sh,
                        "previous layout restored, but NVIDIA scaling recovery is incomplete; recovery state retained",
                    );
                    RestoreResult::Incomplete
                }
            } else {
                RestoreResult::Failed
            }
        }
        RevertRead::OwnedByOther(pid) => {
            log(
                sh,
                format!("revert.json is owned by another running Sim Display process (pid {pid})"),
            );
            if should_restore_scaling {
                let _ = restore_nvapi_scaling(sh);
            }
            RestoreResult::Failed
        }
        RevertRead::Expired | RevertRead::Missing => RestoreResult::NoSavedLayout {
            scaling_complete: !scaling_deferred
                && (!should_restore_scaling || restore_nvapi_scaling(sh).complete),
        },
        RevertRead::Unreadable | RevertRead::Corrupt => {
            log(sh, "revert.json unreadable");
            if should_restore_scaling {
                let _ = restore_nvapi_scaling(sh);
            }
            RestoreResult::Failed
        }
    }
}
