//! Background engine.
//! - Rules: a known game starts -> apply its profile and window rule; restore on exit or alt-tab.
//! - Auto mode: a fullscreen foreground app -> turn other monitors off; restore on alt-tab or exit.
//! - Commands: apply, restore, launch, and test actions from the GUI, tray, and CLI.
use crate::config::{
    self, Config, FullscreenCfg, InstantReplayExitAction, InstantReplayMode, RevertFile, Rule,
};
use crate::display::{self, from_wide, Profile};
use crate::{focus, sys, win_placement, window};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::Write;
use std::mem::{size_of, zeroed};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::HRESULT;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_NO_MORE_FILES, HANDLE, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::{
    CreateEventW, OpenProcess, SetEvent, WaitForMultipleObjects, WaitForSingleObject, INFINITE,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};

const MAX_ENGINE_WAIT: Duration = Duration::from_secs(60);
const MIN_ALT_TAB_SETTLE: Duration = Duration::from_millis(250);
const LAUNCH_FOCUS_GRACE: Duration = Duration::from_secs(10);
const TITLE_RECHECK_WINDOW: Duration = Duration::from_secs(3);
const TITLE_RECHECK_INTERVAL: Duration = Duration::from_millis(250);
const REVERT_MAX_AGE: Duration = Duration::from_secs(12 * 60 * 60);
const FOCUS_POLL_INTERVAL: Duration = Duration::from_millis(500);
const ALT_TAB_POLL_INTERVAL: Duration = Duration::from_millis(100);
const RESTORE_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(60),
];
const MAX_APPLY_FAILURES: u8 = 3;

static FG_HOOK_ACTIVE: AtomicBool = AtomicBool::new(false);
static FG_EVENT_PENDING: AtomicBool = AtomicBool::new(false);
static FG_HOOK_NEEDED: AtomicBool = AtomicBool::new(true);
static LOCATION_WATCH_PID: AtomicU32 = AtomicU32::new(0);
static LOCATION_HOOK_FAILED: AtomicBool = AtomicBool::new(false);
static NAME_WATCH_PID: AtomicU32 = AtomicU32::new(0);
static NAME_HOOK_FAILED: AtomicBool = AtomicBool::new(false);
static PROCESS_EXIT_PENDING: AtomicBool = AtomicBool::new(false);
static IR_EXIT_PENDING: AtomicBool = AtomicBool::new(false);
static CONFIG_SYNC_REQUESTED: AtomicBool = AtomicBool::new(false);
static ENGINE_STOP: AtomicBool = AtomicBool::new(false);
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);
static RESTORE_GENERATION: AtomicU64 = AtomicU64::new(0);
const MAX_LOG_BYTES: u64 = 512 * 1024;

struct LogFileState {
    path: std::path::PathBuf,
    file: std::fs::File,
    len: u64,
}

static LOG_FILE: Mutex<Option<LogFileState>> = Mutex::new(None);
static LOG_PATH: OnceLock<std::path::PathBuf> = OnceLock::new();

fn cached_log_path() -> Option<&'static std::path::Path> {
    if let Some(p) = LOG_PATH.get() {
        return Some(p.as_path());
    }
    let p = config::log_path().ok()?;
    let _ = LOG_PATH.set(p);
    LOG_PATH.get().map(std::path::PathBuf::as_path)
}

fn rotate_log_if_needed(path: &std::path::Path, force: bool) {
    let should_rotate = force
        || std::fs::metadata(path)
            .map(|m| m.len() > MAX_LOG_BYTES)
            .unwrap_or(false);
    if should_rotate {
        let backup = path.with_file_name("log.1.txt");
        let _ = std::fs::remove_file(&backup);
        let _ = std::fs::rename(path, &backup);
    }
}
static ON_IDLE_HOOK: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
static ENGINE_SHARED: OnceLock<SharedRef> = OnceLock::new();

mod restore;
pub use restore::{
    discard_revert, has_unexpired_revert, has_valid_revert, mark_shutting_down, restore_now,
    revert, revert_and_wait, revert_on_shutdown, save_revert_for_cli, RestoreResult,
};
use restore::{
    last_restore_had_missing_monitors, revert_state, revert_with_hook, set_aside_revert, RevertRead,
};
use restore::{lock_display_seq, revert_and_exit_surround, revert_locked};

fn log_display_warnings(sh: &SharedRef) {
    for msg in display::drain_warnings() {
        log(sh, msg);
    }
}

fn bump_restore_generation() -> u64 {
    RESTORE_GENERATION.fetch_add(1, Ordering::AcqRel) + 1
}

fn restore_succeeded(res: RestoreResult) -> bool {
    matches!(
        res,
        RestoreResult::Restored
            | RestoreResult::NoSavedLayout {
                scaling_complete: true
            }
    )
}

fn next_restore_retry(failures: &mut u8, now: Instant) -> Option<Instant> {
    let delay = *RESTORE_RETRY_DELAYS.get(usize::from(*failures))?;
    *failures = failures.saturating_add(1);
    Some(now + delay)
}

enum LeaveAutoMode {
    AltTab,
    Ended,
    Handoff,
}

pub fn set_on_idle_hook(f: impl Fn() + Send + Sync + 'static) {
    let _ = ON_IDLE_HOOK.set(Box::new(f));
}

pub fn set_fg_hook_active(active: bool) {
    FG_HOOK_ACTIVE.store(active, Ordering::Relaxed);
}

pub fn location_watch_pid() -> u32 {
    LOCATION_WATCH_PID.load(Ordering::Acquire)
}

pub fn set_location_hook_failed(failed: bool) {
    LOCATION_HOOK_FAILED.store(failed, Ordering::Release);
}

fn set_location_watch_pid(pid: u32) {
    if LOCATION_WATCH_PID.load(Ordering::Acquire) == pid {
        return;
    }
    // Clear before publishing the new PID so a tray-side failure for the new PID is never overwritten.
    LOCATION_HOOK_FAILED.store(false, Ordering::Release);
    LOCATION_WATCH_PID.store(pid, Ordering::Release);
    crate::tray::refresh_location_watch();
}

pub fn name_watch_pid() -> u32 {
    NAME_WATCH_PID.load(Ordering::Acquire)
}

pub fn set_name_hook_failed(failed: bool) {
    NAME_HOOK_FAILED.store(failed, Ordering::Release);
}

fn set_name_watch_pid(pid: u32) {
    if NAME_WATCH_PID.load(Ordering::Acquire) == pid {
        return;
    }
    // Clear before publishing the new PID so a tray-side failure for the new PID is never overwritten.
    NAME_HOOK_FAILED.store(false, Ordering::Release);
    NAME_WATCH_PID.store(pid, Ordering::Release);
    crate::tray::refresh_name_watch();
}

pub fn request_stop() {
    ENGINE_STOP.store(true, Ordering::Release);
    if let Some(s) = ENGINE_SHARED.get() {
        notify_changed(s);
    }
}

pub fn notify_foreground_changed(s: &SharedRef) {
    if !FG_HOOK_NEEDED.load(Ordering::Acquire) {
        return;
    }
    FG_EVENT_PENDING.store(true, Ordering::Release);
    notify_changed(s);
}

pub fn request_config_sync(s: &SharedRef) {
    CONFIG_SYNC_REQUESTED.store(true, Ordering::Release);
    notify_changed(s);
}

pub enum Cmd {
    /// Apply a saved profile now.
    Apply(String),
    /// Restore the saved layout, or just switch every monitor on if nothing is saved.
    Revert,
    /// Switch the layout for this rule's id or exe and start its launch target.
    Launch(String),
    /// Internal continuation of Launch after an asynchronous pre-launch hook completes.
    FinishLaunch(String),
    /// Re-apply the window rule of this rule id or exe to the running game.
    ApplyWindow(String),
    /// Test: switch every monitor off except this one (None = primary).
    Isolate(Option<String>),
    /// Manually enable NVIDIA Surround (saves revert layout first).
    EnableSurround(crate::config::SurroundRule),
    /// Exit NVIDIA Surround and restore the previous desktop layout if saved.
    DisableSurround,
}

fn same_rule(a: &Rule, b: &Rule) -> bool {
    if !a.id.is_empty() || !b.id.is_empty() {
        return !a.id.is_empty() && a.id == b.id;
    }
    a.exe.trim().eq_ignore_ascii_case(b.exe.trim())
        && a.exe_path == b.exe_path
        && a.window_title == b.window_title
        && a.profile == b.profile
}

fn rule_display_changed(old: &Rule, new: &Rule) -> bool {
    old.profile != new.profile
        || old.isolate != new.isolate
        || old.keep_monitor != new.keep_monitor
        || old.hdr != new.hdr
        || old.surround != new.surround
}

fn has_running_enabled_rule(cfg: &Config, processes: &[(u32, String)]) -> bool {
    cfg.watcher_enabled
        && cfg.rules.iter().filter(|rule| rule.enabled).any(|rule| {
            processes.iter().any(|(pid, name)| {
                sys::process_matches_rule(
                    *pid,
                    name,
                    &rule.exe,
                    rule.exe_path.as_deref(),
                    rule.window_title.as_deref(),
                )
            })
        })
}

fn has_enabled_fullscreen_target(cfg: &FullscreenCfg) -> bool {
    cfg.enabled
        && (!cfg.only_selected
            || cfg.include.iter().any(|entry| !entry.trim().is_empty())
            || cfg
                .rules
                .iter()
                .any(|rule| rule.enabled && !rule.exe.trim().is_empty()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FullscreenTarget {
    Ignored,
    TitleRule,
    Allowed,
}

fn classify_fullscreen_target(cfg: &FullscreenCfg, pid: u32, exe: &str) -> FullscreenTarget {
    if !cfg.enabled {
        return FullscreenTarget::Ignored;
    }
    if !cfg.only_selected {
        return if cfg
            .exclude
            .iter()
            .any(|entry| entry.eq_ignore_ascii_case(exe))
        {
            FullscreenTarget::Ignored
        } else {
            FullscreenTarget::Allowed
        };
    }
    // Check the short rules/include lists before the exclude list in only_selected mode.
    let mut matched = cfg
        .include
        .iter()
        .any(|entry| entry.eq_ignore_ascii_case(exe));
    let mut has_title_rule = false;
    if !matched {
        for rule in &cfg.rules {
            if !rule.enabled || !exe.eq_ignore_ascii_case(rule.exe.trim()) {
                continue;
            }
            if !sys::process_matches_rule(pid, exe, &rule.exe, rule.exe_path.as_deref(), None) {
                continue;
            }
            let title = rule
                .window_title
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty());
            match title {
                None => {
                    matched = true;
                    break;
                }
                Some(expected) => {
                    has_title_rule = true;
                    if window::process_has_window_title(pid, expected) {
                        matched = true;
                        break;
                    }
                }
            }
        }
    }
    if !matched && !has_title_rule {
        return FullscreenTarget::Ignored;
    }
    if cfg
        .exclude
        .iter()
        .any(|entry| entry.eq_ignore_ascii_case(exe))
    {
        return FullscreenTarget::Ignored;
    }
    if matched {
        FullscreenTarget::Allowed
    } else {
        FullscreenTarget::TitleRule
    }
}

struct WakeEvent(HANDLE);

unsafe impl Send for WakeEvent {}
unsafe impl Sync for WakeEvent {}

impl WakeEvent {
    fn new() -> Option<Self> {
        let h = unsafe { CreateEventW(None, false, false, None).ok()? };
        (!h.is_invalid()).then_some(Self(h))
    }
    fn signal(&self) {
        unsafe {
            let _ = SetEvent(self.0);
        }
    }
    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for WakeEvent {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub struct Shared {
    pub cfg: Arc<Config>,
    pub log: VecDeque<String>,
    pub log_count: u64,
    pub status: String,
    pub cmds: VecDeque<Cmd>,
    pub elevated: bool,
    wake: Option<WakeEvent>,
    wake_revision: u64,
    pub config_saved_revision: u64,
    pub display_revision: u64,
}
pub type SharedRef = Arc<Mutex<Shared>>;

pub fn lock(s: &SharedRef) -> MutexGuard<'_, Shared> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn new_shared() -> SharedRef {
    if let Some(p) = cached_log_path() {
        let mut guard = LOG_FILE.lock().unwrap_or_else(|e| e.into_inner());
        *guard = None;
        rotate_log_if_needed(p, false);
    }
    let (cfg, load_error) = match config::load() {
        Ok(cfg) => (cfg, None),
        Err(e) => (Config::default(), Some(format!("{e:#}"))),
    };
    let shared = Arc::new(Mutex::new(Shared {
        cfg: Arc::new(cfg),
        log: VecDeque::new(),
        log_count: 0,
        status: "idle".into(),
        cmds: VecDeque::new(),
        elevated: sys::is_elevated(),
        wake: WakeEvent::new(),
        wake_revision: 0,
        config_saved_revision: 0,
        display_revision: 0,
    }));
    let _ = ENGINE_SHARED.set(Arc::clone(&shared));
    if let Some(error) = load_error {
        log(
            &shared,
            format!("configuration load failed; defaults are in use: {error}"),
        );
    }
    shared
}

pub fn send(s: &SharedRef, c: Cmd) {
    let mut g = lock(s);
    g.cmds.push_back(c);
    notify_changed_locked(&mut g);
}

pub fn notify_changed(s: &SharedRef) {
    notify_changed_locked(&mut lock(s));
}

static POWER_RESUME_PENDING: AtomicBool = AtomicBool::new(false);

pub fn notify_display_changed(s: &SharedRef) {
    display::invalidate_refresh_cache();
    let mut shared = lock(s);
    shared.display_revision = shared.display_revision.wrapping_add(1);
    notify_changed_locked(&mut shared);
}

pub fn notify_power_resumed(s: &SharedRef) {
    POWER_RESUME_PENDING.store(true, Ordering::Release);
    notify_display_changed(s);
}

fn notify_changed_locked(shared: &mut Shared) {
    shared.wake_revision = shared.wake_revision.wrapping_add(1);
    if let Some(wake) = &shared.wake {
        wake.signal();
    }
}

pub fn log(s: &SharedRef, msg: impl AsRef<str>) {
    let mut line = format!("{}  {}", config::timestamp(), msg.as_ref());
    if let Some(p) = cached_log_path() {
        let mut guard = LOG_FILE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(st) = guard.as_ref() {
            if st.path != p {
                *guard = None;
            } else if st.len > MAX_LOG_BYTES {
                *guard = None;
                rotate_log_if_needed(p, true);
            }
        }
        if guard.is_none() {
            rotate_log_if_needed(p, false);
            if let Ok(file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(p)
            {
                let len = file.metadata().map(|m| m.len()).unwrap_or(0);
                *guard = Some(LogFileState {
                    path: p.to_path_buf(),
                    file,
                    len,
                });
            }
        }
        if let Some(st) = guard.as_mut() {
            line.push('\n');
            if st.file.write_all(line.as_bytes()).is_ok() {
                st.len = st.len.saturating_add(line.len() as u64);
            } else {
                *guard = None;
            }
            line.pop();
        }
    }
    let mut g = lock(s);
    g.log.push_back(line);
    g.log_count += 1;
    while g.log.len() > 300 {
        g.log.pop_front();
    }
}

fn set_status(s: &SharedRef, st: impl AsRef<str>) {
    let next = st.as_ref();
    let became_idle = {
        let mut g = lock(s);
        if g.status == next {
            return;
        }
        let changed_to_idle = next == "idle";
        g.status.clear();
        g.status.push_str(next);
        changed_to_idle
    };
    if became_idle {
        if let Some(hook) = ON_IDLE_HOOK.get() {
            hook();
        }
    }
}

struct OwnedProcess {
    handle: HANDLE,
}

impl OwnedProcess {
    fn open(pid: u32) -> Option<Self> {
        if pid == 0 {
            return None;
        }
        let handle = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                pid,
            )
            .ok()?
        };
        Some(Self { handle })
    }
    fn is_alive(&self) -> bool {
        unsafe { WaitForSingleObject(self.handle, 0) == WAIT_TIMEOUT }
    }
}

impl Drop for OwnedProcess {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

struct IrActive {
    pid: u32,
    exe: String,
    exe_utf16_lower: Vec<u16>,
    proc_handle: Option<OwnedProcess>,
}

fn run_ir_set(sh: &SharedRef, target: bool) {
    let label = if target { "ON" } else { "OFF" };
    match crate::instant_replay::set_enabled(target) {
        Ok(true) => log(sh, format!("NVIDIA Instant Replay turned {label}")),
        Ok(false) => {}
        Err(e) => log(sh, format!("NVIDIA Instant Replay ({label}) failed: {e:#}")),
    }
}

fn queue_ir_set(sh: &SharedRef, enable: bool) {
    static IR_TX: OnceLock<std::sync::mpsc::Sender<(bool, SharedRef)>> = OnceLock::new();
    let tx = IR_TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<(bool, SharedRef)>();
        let _ = thread::Builder::new()
            .name("sim-display-ir".into())
            .spawn(move || {
                while let Ok((target, sh)) = rx.recv() {
                    run_ir_set(&sh, target);
                }
            });
        tx
    });
    let _ = tx.send((enable, sh.clone()));
}

fn exe_in_ir_list(apps: &[String], exe: &str) -> bool {
    apps.iter().any(|entry| entry.eq_ignore_ascii_case(exe))
}

struct Active {
    exe: String,
    exe_utf16_lower: Vec<u16>,
    exe_utf16_is_ascii: bool,
    pid: u32,
    proc_handle: Option<OwnedProcess>,
    rule: Rule,
    since: Instant,
    applies: u8,
    last_window_attempt: Option<Instant>,
    last_enforce_check: Option<Instant>,
    /// display changes for this game are currently in effect
    entered: bool,
    /// Keep a manual restore from being undone until this process exits.
    manually_reverted: bool,
    window_rule_failed: bool,
    seen_focus: bool,
    focus_state: bool,
    focus_since: Instant,
    launch_grace_until: Option<Instant>,
    restore_failures: u8,
    restore_retry_at: Option<Instant>,
    apply_failures: u8,
}

impl Active {
    fn needs_window_scan(&self) -> bool {
        self.entered
            && !self.window_rule_failed
            && self.rule.window.as_ref().is_some_and(|w| {
                self.applies < 2
                    || (w.enforce_for_s > 0
                        && self.since.elapsed()
                            <= Duration::from_millis(w.delay_ms)
                                + Duration::from_secs(u64::from(w.enforce_for_s)))
            })
    }

    fn next_window_scan_deadline(&self) -> Option<Instant> {
        if !self.needs_window_scan() {
            return None;
        }
        let w = self.rule.window.as_ref()?;
        let delay = Duration::from_millis(w.delay_ms);
        let ready_at = self.since + delay;
        let now = Instant::now();
        if now < ready_at {
            return Some(ready_at);
        }
        let mut earliest: Option<Instant> = None;
        if self.applies < 2 {
            let next_initial = match self.last_window_attempt {
                Some(t) => t + Duration::from_secs(3),
                None => now,
            };
            earliest = Some(next_initial);
        }
        if w.enforce_for_s > 0 {
            let enforce_deadline = ready_at + Duration::from_secs(u64::from(w.enforce_for_s));
            if now <= enforce_deadline {
                let next_enforce = match self.last_enforce_check {
                    Some(t) => t + Duration::from_millis(1500),
                    None => now,
                };
                if next_enforce <= enforce_deadline {
                    earliest = Some(match earliest {
                        Some(cur) => cur.min(next_enforce),
                        None => next_enforce,
                    });
                }
            }
        }
        earliest
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActiveFocusAction {
    Restore,
    Reapply,
}

fn active_focus_action(
    active: &Active,
    focused: bool,
    delay_elapsed: bool,
    now: Instant,
) -> Option<ActiveFocusAction> {
    if !active.rule.restore_on_alt_tab || active.rule.surround_enabled() || active.manually_reverted
    {
        return None;
    }
    if active.entered && !focused {
        if let Some(retry_at) = active.restore_retry_at {
            return (now >= retry_at).then_some(ActiveFocusAction::Restore);
        }
        RESTORE_RETRY_DELAYS.get(usize::from(active.restore_failures))?;
        if active.seen_focus {
            if delay_elapsed {
                return Some(ActiveFocusAction::Restore);
            }
        } else if active.launch_grace_until.is_some_and(|until| now >= until) {
            return Some(ActiveFocusAction::Restore);
        }
    } else if !active.entered && focused && delay_elapsed {
        return (active.apply_failures < MAX_APPLY_FAILURES).then_some(ActiveFocusAction::Reapply);
    }
    None
}

fn layout_matches_rule_for_recovery(
    rule: &Rule,
    profiles: &BTreeMap<String, Profile>,
    current: &[display::MonitorState],
) -> bool {
    if current.is_empty() {
        return false;
    }
    if rule
        .hdr
        .is_some_and(|want| current.iter().filter_map(|m| m.hdr).any(|h| h != want))
    {
        return false;
    }
    if rule.isolate {
        if current.len() != 1 {
            return false;
        }
        return match rule.keep_monitor.as_deref() {
            Some(keep) if !keep.is_empty() => current[0].device_path == keep,
            _ => true,
        };
    }
    if !rule.profile.is_empty() {
        let Some(profile) = profiles.get(&rule.profile) else {
            return false;
        };
        let Ok((wanted, _)) = crate::layout::normalize_primary_origin(&profile.monitors) else {
            return false;
        };
        return crate::layout::same_layout_mode(current, &wanted, true, true, rule.hdr.is_none());
    }
    rule.hdr.is_some()
}

const ISOLATED_DESKTOP_SETTLE: Duration = Duration::from_millis(400);

struct AutoIso {
    exe: String,
    exe_utf16_lower: Vec<u16>,
    exe_utf16_is_ascii: bool,
    pid: u32,
    proc_handle: Option<OwnedProcess>,
    away_since: Option<Instant>,
    desktop_mode: Option<display::DesktopMode>,
    manually_reverted: bool,
    restore_failures: u8,
    restore_retry_at: Option<Instant>,
}

fn auto_needs_desktop_restore(cfg: &Config, au: &AutoIso) -> bool {
    !au.manually_reverted && !cfg.fullscreen.restore_on_alt_tab && au.desktop_mode.is_some()
}

struct Cand {
    pid: u32,
    exe: String,
    gdi: String,
    since: Instant,
}

#[derive(Clone)]
struct Pending {
    rule: Rule,
    since: Instant,
    manually_reverted: bool,
}

fn encode_lower_utf16(s: &str) -> Vec<u16> {
    s.to_lowercase().encode_utf16().collect()
}

fn wide_eq_lower_utf16_with_ascii(
    wide_buf: &[u16],
    target_lower: &[u16],
    target_is_ascii: bool,
) -> bool {
    let mut len = 0usize;
    while len < wide_buf.len() && wide_buf[len] != 0 {
        len += 1;
    }
    let slice = &wide_buf[..len];
    if target_is_ascii && slice.iter().all(|&c| c < 0x80) {
        if len != target_lower.len() {
            return false;
        }
        for i in 0..len {
            let mut c = slice[i];
            if (b'A' as u16..=b'Z' as u16).contains(&c) {
                c += 32;
            }
            if c != target_lower[i] {
                return false;
            }
        }
        return true;
    }
    let folded = char::decode_utf16(slice.iter().copied())
        .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
        .flat_map(char::to_lowercase)
        .flat_map(|c| {
            let mut buf = [0u16; 2];
            let len = c.encode_utf16(&mut buf).len();
            (0..len).map(move |idx| buf[idx])
        });
    folded.eq(target_lower.iter().copied())
}

#[cfg(test)]
fn wide_eq_lower_utf16(wide_buf: &[u16], target_lower: &[u16]) -> bool {
    wide_eq_lower_utf16_with_ascii(
        wide_buf,
        target_lower,
        target_lower.iter().all(|&c| c < 0x80),
    )
}

struct ProcessSnapshot {
    snap: HANDLE,
    entry: PROCESSENTRY32W,
    started: bool,
}

impl Drop for ProcessSnapshot {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.snap) };
    }
}

impl ProcessSnapshot {
    fn open() -> Result<Self> {
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
            .context("CreateToolhelp32Snapshot")?;
        let mut entry: PROCESSENTRY32W = unsafe { zeroed() };
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        Ok(Self {
            snap,
            entry,
            started: false,
        })
    }

    fn next_entry(&mut self) -> Result<Option<&PROCESSENTRY32W>> {
        let (res, ctx) = if !self.started {
            self.started = true;
            (
                unsafe { Process32FirstW(self.snap, &mut self.entry) },
                "Process32FirstW",
            )
        } else {
            (
                unsafe { Process32NextW(self.snap, &mut self.entry) },
                "Process32NextW",
            )
        };
        match res {
            Ok(()) => Ok(Some(&self.entry)),
            Err(e) if e.code() == HRESULT::from_components(1, 7, ERROR_NO_MORE_FILES.0) => Ok(None),
            Err(e) => Err(e).context(ctx),
        }
    }
}

enum IdleScanMatch {
    Pending(u32),
    Rule(usize, u32),
}

/// Single zero-allocation process snapshot scan checking `pending` and enabled rules together.
fn find_pending_or_rule_in_snapshot(
    pending: Option<&Rule>,
    rules: &[Rule],
    rule_exes_utf16: &[(usize, Vec<u16>, bool)],
) -> Result<Option<IdleScanMatch>> {
    let pending_target = pending.and_then(|rule| {
        let exe_trimmed = rule.exe.trim();
        let target_utf16 = encode_lower_utf16(exe_trimmed);
        if target_utf16.is_empty() {
            return None;
        }
        let is_ascii = target_utf16.iter().all(|&c| c < 0x80);
        Some((rule, exe_trimmed, target_utf16, is_ascii))
    });
    if pending_target.is_none() && rule_exes_utf16.is_empty() {
        return Ok(None);
    }
    let mut snap = ProcessSnapshot::open()?;
    let mut best: Option<(usize, u32)> = None;
    while let Some(e) = snap.next_entry()? {
        if let Some((rule, exe_trimmed, target_utf16, is_ascii)) = &pending_target {
            if wide_eq_lower_utf16_with_ascii(&e.szExeFile, target_utf16, *is_ascii)
                && sys::process_matches_rule(
                    e.th32ProcessID,
                    exe_trimmed,
                    &rule.exe,
                    rule.exe_path.as_deref(),
                    rule.window_title.as_deref(),
                )
            {
                return Ok(Some(IdleScanMatch::Pending(e.th32ProcessID)));
            }
        }
        for (rule_idx, target_utf16, is_ascii) in rule_exes_utf16 {
            if best.is_some_and(|(bi, _)| *rule_idx >= bi) {
                break;
            }
            if wide_eq_lower_utf16_with_ascii(&e.szExeFile, target_utf16, *is_ascii) {
                let rule = &rules[*rule_idx];
                if sys::process_matches_rule(
                    e.th32ProcessID,
                    rule.exe.trim(),
                    &rule.exe,
                    rule.exe_path.as_deref(),
                    rule.window_title.as_deref(),
                ) {
                    best = Some((*rule_idx, e.th32ProcessID));
                    if pending_target.is_none() && *rule_idx == rule_exes_utf16[0].0 {
                        return Ok(Some(IdleScanMatch::Rule(*rule_idx, e.th32ProcessID)));
                    }
                    break;
                }
            }
        }
    }
    Ok(best.map(|(rule_idx, pid)| IdleScanMatch::Rule(rule_idx, pid)))
}

/// Zero-allocation process snapshot query returning PIDs whose exe matches `target_lower`.
fn find_pids_for_exe_utf16(
    target_lower: &[u16],
    target_is_ascii: bool,
    exclude_pid: u32,
) -> Result<Vec<u32>> {
    let mut snap = ProcessSnapshot::open()?;
    let mut pids = Vec::new();
    while let Some(e) = snap.next_entry()? {
        if e.th32ProcessID != exclude_pid
            && wide_eq_lower_utf16_with_ascii(&e.szExeFile, target_lower, target_is_ascii)
        {
            pids.push(e.th32ProcessID);
        }
    }
    Ok(pids)
}

fn process_exists_in_snapshot_with_ascii(
    pid: u32,
    expected_exe_utf16_lower: Option<&[u16]>,
    target_is_ascii: bool,
) -> bool {
    let Ok(mut snap) = ProcessSnapshot::open() else {
        return false;
    };
    while let Ok(Some(e)) = snap.next_entry() {
        if e.th32ProcessID == pid {
            return expected_exe_utf16_lower.is_none_or(|target| {
                wide_eq_lower_utf16_with_ascii(&e.szExeFile, target, target_is_ascii)
            });
        }
    }
    false
}

fn processes_into(out: &mut Vec<(u32, String)>) -> Result<()> {
    let mut snap = ProcessSnapshot::open()?;
    out.clear();
    while let Some(e) = snap.next_entry()? {
        out.push((e.th32ProcessID, from_wide(&e.szExeFile)));
    }
    Ok(())
}

fn rule_exe_already_running(sh: &SharedRef, rule: &Rule) -> bool {
    match processes() {
        Ok(list)
            if list.iter().any(|(pid, n)| {
                sys::process_matches_rule(
                    *pid,
                    n,
                    &rule.exe,
                    rule.exe_path.as_deref(),
                    rule.window_title.as_deref(),
                )
            }) =>
        {
            log(sh, format!("{} is already running", rule.exe));
            true
        }
        Ok(_) => false,
        Err(e) => {
            log(
                sh,
                format!("could not check whether {} is running: {e:#}", rule.exe),
            );
            true
        }
    }
}

fn processes() -> Result<Vec<(u32, String)>> {
    let mut out = Vec::new();
    processes_into(&mut out)?;
    Ok(out)
}

/// Single snapshot check returning `(pid_alive, other_matching_pids)` when `OpenProcess` fails.
fn check_pid_and_find_replacements(
    pid: u32,
    target_lower: &[u16],
    target_is_ascii: bool,
) -> (bool, Vec<u32>) {
    let Ok(mut snap) = ProcessSnapshot::open() else {
        return (false, Vec::new());
    };
    let mut others = Vec::new();
    while let Ok(Some(e)) = snap.next_entry() {
        if wide_eq_lower_utf16_with_ascii(&e.szExeFile, target_lower, target_is_ascii) {
            if e.th32ProcessID == pid {
                return (true, Vec::new());
            }
            others.push(e.th32ProcessID);
        }
    }
    (false, others)
}

fn pid_is_alive_with_exe_ascii(
    pid: u32,
    expected_exe_utf16_lower: Option<&[u16]>,
    target_is_ascii: bool,
) -> bool {
    if pid == 0 {
        return false;
    }
    if let Some(p) = OwnedProcess::open(pid) {
        return p.is_alive();
    }
    // Fallback for elevated or anti-cheat protected processes where OpenProcess fails.
    process_exists_in_snapshot_with_ascii(pid, expected_exe_utf16_lower, target_is_ascii)
}

fn pid_is_alive_with_exe(pid: u32, expected_exe_utf16_lower: Option<&[u16]>) -> bool {
    let is_ascii = expected_exe_utf16_lower.is_some_and(|t| t.iter().all(|&c| c < 0x80));
    pid_is_alive_with_exe_ascii(pid, expected_exe_utf16_lower, is_ascii)
}

fn pid_is_alive(pid: u32) -> bool {
    pid_is_alive_with_exe(pid, None)
}

/// Capture `[x, y, width, height]` from the first visible window of any running process matching `exe`.
pub fn capture_exe_window_rect(exe: &str) -> Result<Option<[i32; 4]>> {
    let procs = processes()?;
    for (pid, name) in procs {
        if name.eq_ignore_ascii_case(exe) {
            if let Some(rect) = window::capture_window_rect(pid) {
                return Ok(Some(rect));
            }
        }
    }
    Ok(None)
}

fn has_unsafe_batch_chars(s: &str) -> bool {
    s.contains(['&', '|', ';', '<', '>', '%', '^', '!', '\r', '\n', '"'])
}

fn split_hook_command(raw: &str) -> Option<(String, Vec<String>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains(['\r', '\n', '\0', '`']) {
        return None;
    }
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut had_quotes = false;
    for ch in trimmed.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                had_quotes = true;
            }
            '&' | '|' | ';' | '<' | '>' if !in_quotes => {
                return None;
            }
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() || had_quotes {
                    parts.push(std::mem::take(&mut current));
                    had_quotes = false;
                }
            }
            c => current.push(c),
        }
    }
    if in_quotes {
        return None;
    }
    if !current.is_empty() || had_quotes {
        parts.push(current);
    }
    let program = parts.first()?.clone();
    if program.is_empty() {
        return None;
    }
    let args = parts.into_iter().skip(1).collect();
    Some((program, args))
}

fn run_hook_command_with_wait(
    sh: &SharedRef,
    label: &str,
    raw: Option<&str>,
    wait_timeout: Option<std::time::Duration>,
) {
    let Some(cmd_line) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    let Some((program, args)) = split_hook_command(cmd_line) else {
        log(sh, format!("Skipped unsafe {label} hook command"));
        return;
    };
    log(sh, format!("Running {label} hook: {program}"));
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let lower_prog = program.to_ascii_lowercase();
    let norm_prog = lower_prog.trim_end_matches(['.', ' ']);
    let is_cmd_exe = norm_prog == "cmd.exe"
        || norm_prog == "cmd"
        || norm_prog.ends_with("\\cmd.exe")
        || norm_prog.ends_with("/cmd.exe")
        || norm_prog.ends_with("\\cmd")
        || norm_prog.ends_with("/cmd");
    let is_batch_script = norm_prog.ends_with(".cmd") || norm_prog.ends_with(".bat");
    if (is_batch_script || is_cmd_exe)
        && (has_unsafe_batch_chars(&program) || arg_refs.iter().any(|a| has_unsafe_batch_chars(a)))
    {
        log(
            sh,
            format!("Skipped unsafe {label} batch command or argument"),
        );
        return;
    }
    let res = if is_batch_script {
        sys::spawn_batch_de_elevated(&program, &arg_refs, None, wait_timeout)
    } else {
        sys::spawn_de_elevated(&program, &arg_refs, None, wait_timeout)
    };
    if let Err(e) = res {
        log(sh, format!("{label} hook failed: {e:#}"));
    }
}

fn run_hook_command(sh: &SharedRef, label: &str, raw: Option<&str>) {
    run_hook_command_with_wait(sh, label, raw, None);
}

enum SaveRevertResult {
    Created,
    AlreadyPresent,
    Failed,
}

fn save_revert_detailed(
    sh: &SharedRef,
    replace_stale: bool,
    exclude_pid: Option<u32>,
) -> SaveRevertResult {
    let p = match config::revert_path() {
        Ok(p) => p,
        Err(e) => {
            log(sh, format!("could not locate recovery file: {e:#}"));
            return SaveRevertResult::Failed;
        }
    };
    match revert_state(sh, true) {
        RevertRead::Valid(_) => {
            if !replace_stale || !set_aside_revert(sh, "stale") {
                return SaveRevertResult::AlreadyPresent;
            }
        }
        RevertRead::OwnedByOther(pid) => {
            log(
                sh,
                format!(
                    "existing revert.json is owned by running process {pid}; refusing to change the display layout"
                ),
            );
            return SaveRevertResult::Failed;
        }
        RevertRead::Unreadable | RevertRead::Corrupt => {
            log(
                sh,
                "existing revert.json is unreadable; refusing to change the display layout",
            );
            return SaveRevertResult::Failed;
        }
        RevertRead::Expired => {
            set_aside_revert(sh, "expired");
        }
        RevertRead::Missing => {}
    }
    match display::capture_for_revert() {
        Ok(m) => {
            let prev = Profile {
                name: "previous".into(),
                monitors: m,
                confirmed: true,
            };
            let windows = win_placement::capture_all_excluding(exclude_pid);
            match config::write_revert(&p, std::process::id(), "engine", prev, windows) {
                Ok(()) => SaveRevertResult::Created,
                Err(e) => {
                    log(sh, format!("could not save current layout: {e:#}"));
                    SaveRevertResult::Failed
                }
            }
        }
        Err(e) => {
            log(sh, format!("could not read current layout: {e:#}"));
            SaveRevertResult::Failed
        }
    }
}

fn remove_revert_file() {
    if let Ok(path) = config::revert_path() {
        let _ = std::fs::remove_file(path);
    }
}

fn isolate_keep(sh: &SharedRef, keep: Option<String>) -> bool {
    let keep = match keep {
        Some(k) => Ok(k),
        None => display::primary_device_path(),
    };
    match keep.and_then(|k| display::isolate(&k)) {
        Ok(()) => {
            log(sh, "other monitors switched off");
            true
        }
        Err(e) => {
            log(sh, format!("could not switch monitors off: {e:#}"));
            false
        }
    }
}

struct Engine {
    sh: SharedRef,
    cfg: Arc<Config>,
    enabled_rule_exes: Vec<(usize, Vec<u16>, bool)>,
    has_fs_target: bool,
    has_title_rule: bool,
    observed_cfg_rev: u64,
    active: Option<Active>,
    auto: Option<AutoIso>,
    cand: Option<Cand>,
    pending: Option<Pending>,
    launching_rules: Vec<String>,
    names: HashMap<u32, (Arc<str>, Instant)>,
    fg_title_watch: bool,
    fg_recheck_pid: Option<u32>,
    initial_fg_checked: bool,
    fg_recheck_until: Option<Instant>,
    last_fg_recheck: Option<Instant>,
    last_scan: Option<Instant>,
    last_fg: Instant,
    retry_after: Option<Instant>,
    observed_saved_rev: u64,
    stale_revert: bool,
    pending_exit_restore: Option<(String, u8, Instant)>,
    missing_retry_monitors: Option<usize>,
    ir_active: Option<IrActive>,
    ir_initial_checked: bool,
    last_ir_poll: Option<Instant>,
}

fn build_enabled_rule_exes(cfg: &Config) -> Vec<(usize, Vec<u16>, bool)> {
    cfg.rules
        .iter()
        .enumerate()
        .filter(|(_, r)| r.enabled && !r.exe.trim().is_empty())
        .map(|(i, r)| {
            let trimmed = r.exe.trim();
            (i, encode_lower_utf16(trimmed), trimmed.is_ascii())
        })
        .collect()
}

fn config_has_title_rule(cfg: &Config) -> bool {
    cfg.rules.iter().any(|r| {
        r.enabled
            && r.window_title
                .as_deref()
                .is_some_and(|title| !title.trim().is_empty())
    })
}

fn sample_fg(cache: &mut Option<Option<(HWND, u32)>>) -> Option<(HWND, u32)> {
    *cache.get_or_insert_with(focus::foreground)
}

fn should_poll_focus(
    cfg: &Config,
    active_rule_restores_on_alt_tab: Option<bool>,
    pending: bool,
    auto_active: bool,
    has_fs_target: bool,
) -> bool {
    if !cfg.watcher_enabled {
        return false;
    }
    if let Some(restore_on_alt_tab) = active_rule_restores_on_alt_tab {
        return restore_on_alt_tab;
    }
    if pending {
        return false;
    }
    if auto_active {
        return cfg.fullscreen.restore_on_alt_tab;
    }
    has_fs_target
}

fn focus_poll_interval_inner(
    cfg: &Config,
    active_rule_restores_on_alt_tab: Option<bool>,
    pending: bool,
    auto_active: bool,
    has_fs_target: bool,
    fg_hook_active: bool,
    location_poll_needed: bool,
) -> Option<Duration> {
    if !should_poll_focus(
        cfg,
        active_rule_restores_on_alt_tab,
        pending,
        auto_active,
        has_fs_target,
    ) {
        return None;
    }

    // With WinEvent hooks active, sleep until an event or exact countdown deadline fires.
    // Poll only when a focused fullscreen target lacks a working location hook or uses title matching.
    if fg_hook_active {
        if has_fs_target
            && active_rule_restores_on_alt_tab.is_none()
            && !pending
            && !auto_active
            && location_poll_needed
        {
            return Some(FOCUS_POLL_INTERVAL);
        }
        return None;
    }

    let restoring_on_alt_tab = active_rule_restores_on_alt_tab == Some(true)
        || (auto_active && cfg.fullscreen.restore_on_alt_tab);
    Some(if restoring_on_alt_tab {
        ALT_TAB_POLL_INTERVAL
    } else {
        FOCUS_POLL_INTERVAL
    })
}

fn focus_poll_interval(
    cfg: &Config,
    active_rule_restores_on_alt_tab: Option<bool>,
    pending: bool,
    auto_active: bool,
    has_fs_target: bool,
    location_poll_needed: bool,
) -> Option<Duration> {
    focus_poll_interval_inner(
        cfg,
        active_rule_restores_on_alt_tab,
        pending,
        auto_active,
        has_fs_target,
        FG_HOOK_ACTIVE.load(Ordering::Relaxed),
        location_poll_needed,
    )
}

#[allow(clippy::too_many_arguments)]
fn effective_process_interval_inner(
    cfg: &Config,
    has_enabled_rules: bool,
    has_title_rule: bool,
    active_handled_by_watcher: bool,
    auto_handled_by_watcher: bool,
    pending: bool,
    auto_active: bool,
    active_present: bool,
    fg_hook_active: bool,
) -> Option<Duration> {
    if active_present && active_handled_by_watcher && !pending {
        return None;
    }
    if auto_active && auto_handled_by_watcher && !pending && (!has_enabled_rules || fg_hook_active)
    {
        return None;
    }
    if !active_present && !pending && !auto_active && !has_enabled_rules {
        // Pure fullscreen automation mode: no process snapshots needed while idle.
        return None;
    }
    if !active_present && !pending && !auto_active && !has_title_rule && fg_hook_active {
        return None;
    }
    Some(Duration::from_millis(cfg.poll_ms.max(250)))
}

impl Engine {
    fn new(sh: SharedRef) -> Self {
        let _ = ENGINE_SHARED.set(Arc::clone(&sh));
        let (cfg, saved_rev, wake_rev) = {
            let g = lock(&sh);
            (Arc::clone(&g.cfg), g.config_saved_revision, g.wake_revision)
        };
        let enabled_rule_exes = build_enabled_rule_exes(&cfg);
        let has_fs_target = has_enabled_fullscreen_target(&cfg.fullscreen);
        let has_title_rule = config_has_title_rule(&cfg);
        let now = Instant::now();
        Engine {
            sh,
            cfg,
            enabled_rule_exes,
            has_fs_target,
            has_title_rule,
            observed_cfg_rev: wake_rev,
            active: None,
            auto: None,
            cand: None,
            pending: None,
            launching_rules: Vec::new(),
            names: HashMap::with_capacity(64),
            fg_title_watch: false,
            fg_recheck_pid: None,
            initial_fg_checked: false,
            fg_recheck_until: None,
            last_fg_recheck: None,
            last_scan: None,
            last_fg: now,
            retry_after: None,
            observed_saved_rev: saved_rev,
            stale_revert: false,
            pending_exit_restore: None,
            missing_retry_monitors: None,
            ir_active: None,
            ir_initial_checked: false,
            last_ir_poll: None,
        }
    }

    fn exe_for_pid(&mut self, pid: u32) -> Option<Arc<str>> {
        const PID_CACHE_TTL: Duration = Duration::from_secs(5);
        if let Some((name, cached_at)) = self.names.get(&pid) {
            if cached_at.elapsed() < PID_CACHE_TTL {
                return Some(Arc::clone(name));
            }
        }
        let n: Arc<str> = Arc::from(sys::process_exe_name(pid)?);
        if self.names.len() >= 64 {
            self.names.retain(|_, (_, t)| t.elapsed() < PID_CACHE_TTL);
            if self.names.len() >= 64 {
                self.names.clear();
            }
        }
        self.names.insert(pid, (Arc::clone(&n), Instant::now()));
        Some(n)
    }

    fn should_scan_processes(&self, cfg: &Config, tracked_work: bool) -> bool {
        cfg.watcher_enabled
            && (tracked_work || self.has_fs_target || !self.enabled_rule_exes.is_empty())
    }

    fn current_scan_interval(&self, cfg: &Config) -> Option<Duration> {
        let active_handled_by_watcher = self
            .active
            .as_ref()
            .is_some_and(|a| a.proc_handle.is_some() && !a.needs_window_scan());
        let auto_handled_by_watcher = self
            .auto
            .as_ref()
            .is_some_and(|au| au.proc_handle.is_some());
        let fg_hook_active = FG_HOOK_ACTIVE.load(Ordering::Relaxed);
        if self.active.is_none()
            && self.pending.is_none()
            && self.auto.is_none()
            && !self.has_title_rule
            && fg_hook_active
        {
            None
        } else {
            effective_process_interval_inner(
                cfg,
                !self.enabled_rule_exes.is_empty(),
                self.has_title_rule,
                active_handled_by_watcher,
                auto_handled_by_watcher,
                self.pending.is_some(),
                self.auto.is_some(),
                self.active.is_some(),
                fg_hook_active,
            )
        }
    }

    fn focus_rule_state(&self) -> Option<bool> {
        if let Some(active) = &self.active {
            return Some(
                active.rule.restore_on_alt_tab
                    && !active.rule.surround_enabled()
                    && !active.manually_reverted,
            );
        }
        if let Some(au) = &self.auto {
            if au.manually_reverted {
                return Some(false);
            }
            if !self.cfg.fullscreen.restore_on_alt_tab && au.desktop_mode.is_some() {
                return Some(true);
            }
        }
        None
    }

    fn active_owns_revert(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|a| a.entered && a.rule.wants_revert())
    }

    fn next_focus_countdown_deadline(&self, cfg: &Config) -> Option<Instant> {
        let mut earliest: Option<Instant> = None;
        let mut consider = |t: Instant| {
            earliest = Some(match earliest {
                Some(cur) => cur.min(t),
                None => t,
            });
        };
        let alt_tab_delay =
            Duration::from_secs(u64::from(cfg.alt_tab_delay_s)).max(MIN_ALT_TAB_SETTLE);
        if cfg.watcher_enabled && self.has_fs_target {
            if let Some(c) = &self.cand {
                consider(c.since + Duration::from_secs(cfg.fullscreen.delay_s as u64));
            }
        }
        if let Some(au) = &self.auto {
            if let Some(retry_at) = au.restore_retry_at {
                if !au.manually_reverted
                    && (!cfg.fullscreen.enabled || cfg.fullscreen.restore_on_alt_tab)
                {
                    consider(retry_at);
                }
            } else if !au.manually_reverted
                && cfg.fullscreen.restore_on_alt_tab
                && RESTORE_RETRY_DELAYS
                    .get(usize::from(au.restore_failures))
                    .is_some()
            {
                if let Some(away) = au.away_since {
                    consider(away + alt_tab_delay);
                }
            } else if auto_needs_desktop_restore(cfg, au) {
                if let Some(away) = au.away_since {
                    consider(away + ISOLATED_DESKTOP_SETTLE);
                }
            }
        }
        if let Some(a) = &self.active {
            if a.rule.restore_on_alt_tab && !a.rule.surround_enabled() && !a.manually_reverted {
                if a.entered && !a.focus_state {
                    if let Some(retry_at) = a.restore_retry_at {
                        consider(retry_at);
                    } else if RESTORE_RETRY_DELAYS
                        .get(usize::from(a.restore_failures))
                        .is_some()
                    {
                        if a.seen_focus {
                            consider(a.focus_since + alt_tab_delay);
                        } else if let Some(until) = a.launch_grace_until {
                            consider(until);
                        }
                    }
                } else if !a.entered && a.focus_state && a.apply_failures < MAX_APPLY_FAILURES {
                    consider(a.focus_since + alt_tab_delay);
                }
            }
        }
        earliest
    }

    fn reconcile_tracked_rules(&mut self) {
        if !self.cfg.watcher_enabled {
            self.launching_rules.clear();
            self.cand = None;
            return;
        }
        let cfg = Arc::clone(&self.cfg);
        if let Some(mut a) = self.active.take() {
            if let Some(updated) = cfg
                .rules
                .iter()
                .find(|r| r.enabled && same_rule(r, &a.rule))
                .cloned()
            {
                let old_wants_revert = a.rule.wants_revert();
                let display_changed = rule_display_changed(&a.rule, &updated);
                let window_changed = a.rule.window != updated.window;
                let alt_tab_toggled_on = !a.rule.restore_on_alt_tab && updated.restore_on_alt_tab;
                let alt_tab_toggled_off = a.rule.restore_on_alt_tab && !updated.restore_on_alt_tab;
                a.rule = updated;
                a.apply_failures = 0;
                if window_changed {
                    a.applies = 0;
                    a.last_window_attempt = None;
                    a.last_enforce_check = None;
                    a.window_rule_failed = false;
                }
                if alt_tab_toggled_on {
                    let focused_now = focus::foreground().is_some_and(|(_, fpid)| {
                        fpid == a.pid
                            || self.exe_for_pid(fpid).is_some_and(|n| {
                                sys::process_matches_rule(
                                    fpid,
                                    &n,
                                    &a.rule.exe,
                                    a.rule.exe_path.as_deref(),
                                    a.rule.window_title.as_deref(),
                                )
                            })
                    });
                    a.focus_state = focused_now;
                    a.focus_since = Instant::now();
                    if focused_now || a.entered {
                        a.seen_focus = true;
                    }
                }
                if alt_tab_toggled_off {
                    a.launch_grace_until = None;
                }
                if display_changed && a.entered {
                    if old_wants_revert {
                        self.stale_revert = !restore_succeeded(revert(&self.sh));
                    }
                    if !a.manually_reverted
                        && (!a.rule.restore_on_alt_tab
                            || a.rule.surround_enabled()
                            || a.focus_state)
                    {
                        a.entered = self.enter(&a.rule, &cfg.profiles, false, Some(a.pid));
                        a.since = Instant::now();
                        a.applies = 0;
                        a.last_window_attempt = None;
                        a.last_enforce_check = None;
                        set_status(
                            &self.sh,
                            if a.entered {
                                format!("game running: {}", a.exe)
                            } else {
                                format!("{} (display switch failed)", a.exe)
                            },
                        );
                    } else {
                        a.entered = false;
                        set_status(
                            &self.sh,
                            if a.manually_reverted {
                                format!("{} paused", a.exe)
                            } else {
                                format!("waiting for {} focus", a.exe)
                            },
                        );
                    }
                } else if alt_tab_toggled_off && !a.entered && !a.manually_reverted {
                    a.entered = self.enter(&a.rule, &cfg.profiles, false, Some(a.pid));
                    a.since = Instant::now();
                    a.applies = 0;
                    a.last_window_attempt = None;
                    a.last_enforce_check = None;
                    set_status(
                        &self.sh,
                        if a.entered {
                            format!("game running: {}", a.exe)
                        } else {
                            format!("{} (display switch failed)", a.exe)
                        },
                    );
                }
                self.active = Some(a);
            } else {
                log(
                    &self.sh,
                    format!(
                        "rule for {} was disabled or removed - restoring layout",
                        a.exe
                    ),
                );
                if a.entered && a.rule.wants_revert() {
                    self.stale_revert = !restore_succeeded(revert(&self.sh));
                }
                set_status(&self.sh, "idle");
            }
        }
        if let Some(mut p) = self.pending.take() {
            if let Some(updated) = self
                .cfg
                .rules
                .iter()
                .find(|r| r.enabled && same_rule(r, &p.rule))
                .cloned()
            {
                p.rule = updated;
                self.pending = Some(p);
            } else {
                log(
                    &self.sh,
                    format!("pending rule for {} was disabled or removed", p.rule.exe),
                );
                if p.rule.wants_revert() && !p.manually_reverted && !self.active_owns_revert() {
                    self.stale_revert = !restore_succeeded(revert(&self.sh));
                }
                if self.active.is_none() {
                    set_status(&self.sh, "idle");
                }
            }
        }
        if !self.has_fs_target
            || self.cand.as_ref().is_some_and(|c| {
                classify_fullscreen_target(&cfg.fullscreen, c.pid, &c.exe)
                    != FullscreenTarget::Allowed
            })
        {
            self.cand = None;
        }
        let release_auto = self.auto.as_ref().is_some_and(|au| {
            !au.manually_reverted
                && (!cfg.fullscreen.enabled
                    || classify_fullscreen_target(&cfg.fullscreen, au.pid, &au.exe)
                        == FullscreenTarget::Ignored)
        });
        if release_auto {
            log(
                &self.sh,
                "fullscreen automation rule excluded or disabled - restoring layout",
            );
            self.leave_auto(LeaveAutoMode::Ended);
        } else if let Some(au) = self.auto.as_mut() {
            if cfg.fullscreen.enabled && !cfg.fullscreen.restore_on_alt_tab {
                au.restore_retry_at = None;
            }
        }
    }

    fn refresh_cached_cfg(&mut self) {
        let mut old_hotkey: Option<String> = None;
        let mut cfg_updated = false;
        let saved_rev = {
            let g = lock(&self.sh);
            self.observed_cfg_rev = g.wake_revision;
            if g.config_saved_revision != self.observed_saved_rev {
                old_hotkey = Some(self.cfg.restore_hotkey.clone());
                if self.cfg.instant_replay.mode != g.cfg.instant_replay.mode {
                    self.ir_active = None;
                    self.last_ir_poll = None;
                }
                self.cfg = Arc::clone(&g.cfg);
                self.enabled_rule_exes = build_enabled_rule_exes(&self.cfg);
                self.has_fs_target = has_enabled_fullscreen_target(&self.cfg.fullscreen);
                self.has_title_rule = config_has_title_rule(&self.cfg);
                self.initial_fg_checked = false;
                self.last_scan = None;
                cfg_updated = true;
                self.ir_initial_checked = false;
            }
            g.config_saved_revision
        };
        if saved_rev != self.observed_saved_rev {
            self.observed_saved_rev = saved_rev;
            if cfg_updated {
                if old_hotkey.as_deref() != Some(self.cfg.restore_hotkey.as_str()) {
                    crate::tray::reload_hotkey();
                }
                self.reconcile_tracked_rules();
            }
            return;
        }
        let sync_requested = CONFIG_SYNC_REQUESTED.swap(false, Ordering::AcqRel);
        if !sync_requested {
            return;
        }
        let Ok(path) = config::config_path() else {
            return;
        };
        let mut reloaded_cfg = None;
        let mut last_err = None;
        for attempt in 0..3 {
            match std::fs::read(&path)
                .map_err(|e| format!("{e}"))
                .and_then(|bytes| config::parse_and_normalize(&bytes).map_err(|e| format!("{e:#}")))
            {
                Ok(cfg) => {
                    reloaded_cfg = Some(cfg);
                    break;
                }
                Err(err) => {
                    last_err = Some(err);
                    if attempt < 2 {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
            }
        }
        let Some(reloaded) = reloaded_cfg else {
            if let Some(err) = last_err {
                log(
                    &self.sh,
                    format!("ignored malformed config.json reload ({err})"),
                );
            }
            return;
        };
        let arc_reloaded = Arc::new(reloaded);
        let mut g = lock(&self.sh);
        g.cfg = Arc::clone(&arc_reloaded);
        g.config_saved_revision = g.config_saved_revision.wrapping_add(1);
        let hotkey_changed = self.cfg.restore_hotkey != arc_reloaded.restore_hotkey;
        if self.cfg.instant_replay.mode != arc_reloaded.instant_replay.mode {
            self.ir_active = None;
            self.last_ir_poll = None;
        }
        self.cfg = arc_reloaded;
        self.enabled_rule_exes = build_enabled_rule_exes(&self.cfg);
        self.has_fs_target = has_enabled_fullscreen_target(&self.cfg.fullscreen);
        self.has_title_rule = config_has_title_rule(&self.cfg);
        self.observed_cfg_rev = g.wake_revision;
        self.observed_saved_rev = g.config_saved_revision;
        self.initial_fg_checked = false;
        self.ir_initial_checked = false;
        self.last_scan = None;
        drop(g);
        if hotkey_changed {
            crate::tray::reload_hotkey();
        }
        self.reconcile_tracked_rules();
        log(&self.sh, "reloaded config.json after external change");
    }

    /// Switch to the game layout: save the current one, apply the profile, HDR, and monitor isolation.
    fn enter(
        &mut self,
        rule: &Rule,
        profiles: &BTreeMap<String, Profile>,
        allow_replace_stale: bool,
        exclude_pid: Option<u32>,
    ) -> bool {
        let _seq = lock_display_seq();
        if ENGINE_STOP.load(Ordering::Acquire) {
            return false;
        }
        let sh = self.sh.clone();
        let created_revert = if rule.wants_revert() {
            match save_revert_detailed(&sh, allow_replace_stale && self.stale_revert, exclude_pid) {
                SaveRevertResult::Created => {
                    self.stale_revert = false;
                    true
                }
                SaveRevertResult::AlreadyPresent => false,
                SaveRevertResult::Failed => return false,
            }
        } else {
            false
        };
        let mut layout_changed = false;
        if let Some(sr) = rule.surround.as_ref().filter(|s| s.enabled) {
            match display::gdi_names_for_device_paths(&sr.monitors).and_then(|gdi| {
                crate::nvapi::enable_surround(&gdi, sr.width, sr.height, sr.refresh, sr.bezel_px)
            }) {
                Ok(()) => {
                    bump_restore_generation();
                    log(
                        &sh,
                        format!(
                            "enabled NVIDIA Surround ({}x{} @ {} Hz per monitor)",
                            sr.width, sr.height, sr.refresh
                        ),
                    );
                }
                Err(e) => {
                    if created_revert {
                        remove_revert_file();
                    }
                    log(&sh, format!("NVIDIA Surround failed: {e:#}"));
                    return false;
                }
            }
            if let Some(want_hdr) = rule.hdr {
                thread::sleep(Duration::from_millis(400));
                let res = display::set_hdr_for_all(want_hdr);
                log_display_warnings(&sh);
                if let Err(e) = res {
                    log(&sh, format!("could not set HDR state: {e:#}"));
                }
            }
            return true;
        }
        if !rule.profile.is_empty() {
            match profiles.get(&rule.profile) {
                Some(p) => {
                    let res = display::apply(p);
                    log_display_warnings(&sh);
                    match res {
                        Ok(true) => {
                            bump_restore_generation();
                            layout_changed = true;
                            log(&sh, format!("applied '{}'", rule.profile));
                        }
                        Ok(false) => log(&sh, format!("'{}' was already active", rule.profile)),
                        Err(e) => {
                            if created_revert {
                                self.stale_revert = true;
                            }
                            log(&sh, format!("apply failed: {e:#}"));
                            return false;
                        }
                    }
                }
                None => {
                    if created_revert {
                        remove_revert_file();
                    }
                    log(&sh, format!("profile '{}' does not exist", rule.profile));
                    return false;
                }
            }
        }
        if let Some(want_hdr) = rule.hdr {
            let res = display::set_hdr_for_all(want_hdr);
            log_display_warnings(&sh);
            match res {
                Ok(true) => {
                    bump_restore_generation();
                    layout_changed = true;
                }
                Ok(false) => {}
                Err(e) => log(&sh, format!("could not set HDR state: {e:#}")),
            }
        }
        if rule.isolate {
            if !isolate_keep(&sh, rule.keep_monitor.clone()) {
                if rule.wants_revert() {
                    revert_locked(&sh);
                }
                return false;
            }
            bump_restore_generation();
            layout_changed = true;
        }
        if created_revert && !layout_changed {
            remove_revert_file();
        }
        true
    }

    fn skip_missing_monitor_retry(&mut self) -> bool {
        let Some(prev_count) = self.missing_retry_monitors else {
            return false;
        };
        let cur_count = display::connected_target_count();
        if cur_count > 0 && cur_count == prev_count {
            return true;
        }
        self.missing_retry_monitors = None;
        false
    }

    fn record_restore_failure(&mut self) {
        if last_restore_had_missing_monitors() {
            let count = display::connected_target_count();
            self.missing_retry_monitors = (count > 0).then_some(count);
        } else {
            self.missing_retry_monitors = None;
        }
    }

    fn leave_auto(&mut self, mode: LeaveAutoMode) -> bool {
        let Some(mut au) = self.auto.take() else {
            self.cand = None;
            return true;
        };
        let skipped = matches!(mode, LeaveAutoMode::Ended)
            && !au.manually_reverted
            && self.skip_missing_monitor_retry();
        if au.manually_reverted || (!skipped && restore_succeeded(revert(&self.sh))) {
            if !au.manually_reverted {
                self.stale_revert = false;
                self.missing_retry_monitors = None;
            }
            self.cand = None;
            set_status(&self.sh, "idle");
            return true;
        }
        if !skipped {
            self.record_restore_failure();
        }
        match mode {
            LeaveAutoMode::Handoff => {
                self.cand = None;
                false
            }
            LeaveAutoMode::AltTab => {
                au.restore_retry_at = next_restore_retry(&mut au.restore_failures, Instant::now());
                if au.restore_retry_at.is_none() {
                    log(
                        &self.sh,
                        format!(
                            "alt-tab restore for {} failed after retries; will retry on exit",
                            au.exe
                        ),
                    );
                }
                set_status(&self.sh, format!("{} (restore pending)", au.exe));
                self.auto = Some(au);
                false
            }
            LeaveAutoMode::Ended => {
                if let Some(retry_at) = next_restore_retry(&mut au.restore_failures, Instant::now())
                {
                    au.proc_handle = None;
                    au.restore_retry_at = Some(retry_at);
                    set_status(&self.sh, format!("{} (restore pending)", au.exe));
                    self.auto = Some(au);
                } else {
                    log(
                        &self.sh,
                        format!(
                            "restore for {} failed after retries; keeping revert.json",
                            au.exe
                        ),
                    );
                    self.stale_revert = true;
                    self.missing_retry_monitors = None;
                    self.cand = None;
                    set_status(&self.sh, "restore failed");
                }
                false
            }
        }
    }

    fn clear_tracked_on_watcher_disabled(&mut self) {
        let should_revert = self
            .active
            .as_ref()
            .is_some_and(|a| a.entered && a.rule.wants_revert())
            || self.auto.as_ref().is_some_and(|au| !au.manually_reverted)
            || self.pending.as_ref().is_some_and(|p| p.rule.wants_revert())
            || self.pending_exit_restore.is_some();
        self.active = None;
        self.auto = None;
        self.cand = None;
        self.pending = None;
        self.pending_exit_restore = None;
        self.missing_retry_monitors = None;
        self.launching_rules.clear();
        self.fg_recheck_pid = None;
        self.fg_recheck_until = None;
        self.last_fg_recheck = None;
        if should_revert {
            self.stale_revert = !restore_succeeded(revert(&self.sh));
        }
        set_status(&self.sh, "idle");
    }

    fn recover(&mut self) {
        match revert_state(&self.sh, true) {
            RevertRead::Expired => {
                set_aside_revert(&self.sh, "expired");
                if crate::nvapi::has_scaling_config_snapshot() {
                    self.recover_scaling_snapshot();
                }
            }
            RevertRead::Valid(_) => {
                let cfg = lock(&self.sh).cfg.clone();
                match processes() {
                    Ok(processes) => {
                        let running = has_running_enabled_rule(&cfg, &processes);
                        if !running {
                            log(
                                &self.sh,
                                "found a saved layout from a previous session, restoring",
                            );
                            self.stale_revert = !restore_succeeded(revert(&self.sh));
                        }
                    }
                    Err(e) => log(
                        &self.sh,
                        format!("could not verify running games; keeping recovery layout: {e:#}"),
                    ),
                }
            }
            RevertRead::Missing if crate::nvapi::has_scaling_config_snapshot() => {
                self.recover_scaling_snapshot();
            }
            RevertRead::OwnedByOther(_)
            | RevertRead::Missing
            | RevertRead::Unreadable
            | RevertRead::Corrupt => {}
        }
    }

    fn recover_scaling_snapshot(&mut self) {
        let cfg = lock(&self.sh).cfg.clone();
        match processes() {
            Ok(processes) if has_running_enabled_rule(&cfg, &processes) => log(
                &self.sh,
                "an enabled game is still running; keeping the NVIDIA scaling recovery snapshot",
            ),
            Ok(_) => {
                log(
                    &self.sh,
                    "found an NVIDIA scaling recovery snapshot from a previous session",
                );
                revert(&self.sh);
            }
            Err(e) => log(
                &self.sh,
                format!(
                    "could not verify running games; keeping NVIDIA scaling recovery snapshot: {e:#}"
                ),
            ),
        }
    }

    fn drain_cmds(&mut self) {
        loop {
            let c = lock(&self.sh).cmds.pop_front();
            match c {
                Some(c) => self.handle(c),
                None => break,
            }
        }
    }

    fn rule_launch_token(rule: &Rule) -> String {
        if !rule.id.trim().is_empty() {
            format!("id:{}", rule.id)
        } else {
            format!("exe:{}", rule.exe.trim().to_ascii_lowercase())
        }
    }

    fn find_rule_for_launch<'a>(cfg: &'a Config, key: &str) -> Option<&'a Rule> {
        if let Some(id) = key.strip_prefix("id:") {
            return cfg.rules.iter().find(|r| r.id == id);
        }
        if let Some(exe) = key.strip_prefix("exe:") {
            return cfg
                .rules
                .iter()
                .find(|r| {
                    r.exe.trim().eq_ignore_ascii_case(exe)
                        && r.launch.as_deref().is_some_and(|t| !t.trim().is_empty())
                })
                .or_else(|| {
                    cfg.rules
                        .iter()
                        .find(|r| r.exe.trim().eq_ignore_ascii_case(exe))
                });
        }
        cfg.rules
            .iter()
            .find(|r| !r.id.is_empty() && r.id == key)
            .or_else(|| {
                cfg.rules.iter().find(|r| {
                    r.exe.trim().eq_ignore_ascii_case(key.trim())
                        && r.launch.as_deref().is_some_and(|t| !t.trim().is_empty())
                })
            })
            .or_else(|| {
                cfg.rules
                    .iter()
                    .find(|r| r.exe.trim().eq_ignore_ascii_case(key.trim()))
            })
    }

    fn finish_launch(&mut self, rule: Rule, cfg: &Config) {
        let sh = self.sh.clone();
        if !cfg.watcher_enabled {
            return log(
                &sh,
                format!(
                    "launch aborted for {}: background watcher is disabled",
                    rule.exe
                ),
            );
        }
        if self.active.is_some() || self.pending.is_some() {
            return log(
                &sh,
                format!(
                    "launch aborted for {}: another game session is already active",
                    rule.exe
                ),
            );
        }
        let Some(target) = rule.launch.clone().filter(|t| !t.trim().is_empty()) else {
            return log(&sh, format!("rule {} has no launch target", rule.exe));
        };
        if self.auto.is_some() {
            self.leave_auto(LeaveAutoMode::Handoff);
        }
        self.pending_exit_restore = None;
        self.cand = None;
        log(
            &sh,
            format!("launching {}: switching displays first", rule.exe),
        );
        if !self.enter(&rule, &cfg.profiles, true, None) {
            return log(
                &sh,
                format!("launch aborted for {}: display switch failed", rule.exe),
            );
        }
        match sys::shell_open_with_args(&target, rule.launch_args.as_deref()) {
            Ok(()) => {
                log(&sh, format!("started {target}"));
                set_status(&sh, format!("waiting for {}", rule.exe));
                self.pending = Some(Pending {
                    rule,
                    since: Instant::now(),
                    manually_reverted: false,
                });
            }
            Err(e) => {
                log(&sh, format!("launch failed: {e:#}"));
                if rule.wants_revert() {
                    revert(&sh);
                }
            }
        }
    }

    fn handle(&mut self, c: Cmd) {
        self.refresh_cached_cfg();
        let sh = self.sh.clone();
        let cfg = Arc::clone(&self.cfg);
        match c {
            Cmd::Apply(name) => match cfg.profiles.get(&name) {
                Some(p) => {
                    let _seq = lock_display_seq();
                    log(&sh, format!("applying '{name}'..."));
                    let res = display::apply(p);
                    log_display_warnings(&sh);
                    match res {
                        Ok(true) => {
                            bump_restore_generation();
                            log(&sh, format!("applied '{name}'"));
                        }
                        Ok(false) => {
                            log(&sh, format!("'{name}' was already active"));
                        }
                        Err(e) => {
                            log(&sh, format!("apply failed: {e:#}"));
                        }
                    }
                }
                None => log(&sh, format!("no profile '{name}'")),
            },
            Cmd::Revert => {
                self.pending_exit_restore = None;
                self.missing_retry_monitors = None;
                if has_valid_revert()
                    || crate::nvapi::owns_active_surround()
                    || crate::nvapi::has_scaling_config_snapshot()
                {
                    self.stale_revert = !restore_succeeded(revert(&sh));
                } else {
                    let _seq = lock_display_seq();
                    log(&sh, "no saved layout - switching all monitors on");
                    match display::enable_all() {
                        Ok(()) => log(&sh, "all monitors on"),
                        Err(e) => log(&sh, format!("failed: {e:#}")),
                    }
                }
                if self.auto.is_none() && self.active.is_none() && self.pending.is_none() {
                    if let Some(c) = self.cand.take() {
                        let proc_handle = OwnedProcess::open(c.pid);
                        self.auto = Some(AutoIso {
                            exe_utf16_lower: encode_lower_utf16(&c.exe),
                            exe_utf16_is_ascii: c.exe.is_ascii(),
                            exe: c.exe,
                            pid: c.pid,
                            proc_handle,
                            away_since: None,
                            desktop_mode: None,
                            manually_reverted: true,
                            restore_failures: 0,
                            restore_retry_at: None,
                        });
                    }
                }
                self.cand = None;
                if let Some(au) = &mut self.auto {
                    au.manually_reverted = true;
                    au.away_since = None;
                    au.restore_failures = 0;
                    au.restore_retry_at = None;
                    log(
                        &sh,
                        format!(
                            "automatic display changes for {} paused until it exits",
                            au.exe
                        ),
                    );
                }
                self.retry_after =
                    if self.active.is_none() && self.pending.is_none() && self.auto.is_none() {
                        Some(Instant::now() + Duration::from_secs(30))
                    } else {
                        None
                    };
                if let Some(pending) = &mut self.pending {
                    pending.manually_reverted = true;
                    log(
                        &sh,
                        format!(
                            "automatic display changes for {} paused until it exits",
                            pending.rule.exe
                        ),
                    );
                }
                if let Some(a) = &mut self.active {
                    a.entered = false;
                    a.manually_reverted = true;
                    a.launch_grace_until = None;
                    a.restore_failures = 0;
                    a.restore_retry_at = None;
                    log(
                        &sh,
                        format!(
                            "automatic display changes for {} paused until it exits",
                            a.exe
                        ),
                    );
                    set_status(&sh, format!("{} paused", a.exe));
                } else if let Some(pending) = &self.pending {
                    set_status(&sh, format!("{} paused", pending.rule.exe));
                } else if let Some(au) = &self.auto {
                    set_status(&sh, format!("{} paused", au.exe));
                } else {
                    set_status(&sh, "idle");
                }
            }
            Cmd::Isolate(keep) => {
                let _seq = lock_display_seq();
                if matches!(display::enumerate(), Ok(ref m) if m.len() <= 1) {
                    log(&sh, "only one monitor is active");
                    return;
                }
                let replace_stale = self.active.is_none()
                    && self.auto.is_none()
                    && self.pending.is_none()
                    && self.stale_revert;
                let created = save_revert_detailed(&sh, replace_stale, None);
                if matches!(created, SaveRevertResult::Created) {
                    self.stale_revert = false;
                }
                if matches!(created, SaveRevertResult::Failed) {
                    return;
                }
                if !isolate_keep(&sh, keep) {
                    if matches!(created, SaveRevertResult::Created) {
                        remove_revert_file();
                    }
                } else {
                    bump_restore_generation();
                }
            }
            Cmd::Launch(key) => {
                if !cfg.watcher_enabled {
                    return log(&sh, "cannot launch rule: background watcher is disabled");
                }
                let Some(rule) = Self::find_rule_for_launch(&cfg, &key).cloned() else {
                    return log(&sh, format!("no rule for {key}"));
                };
                if rule.launch.as_deref().is_none_or(|t| t.trim().is_empty()) {
                    return log(&sh, format!("rule {} has no launch target", rule.exe));
                }
                if self.active.is_some()
                    || self.pending.is_some()
                    || !self.launching_rules.is_empty()
                {
                    return log(
                        &sh,
                        format!(
                            "cannot launch {}: another game session or launch is already in progress",
                            rule.exe
                        ),
                    );
                }
                let token = Self::rule_launch_token(&rule);
                if rule_exe_already_running(&sh, &rule) {
                    return;
                }
                if let Some(pre) = rule
                    .pre_launch
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                {
                    self.launching_rules.push(token.clone());
                    let hook_sh = sh;
                    thread::spawn(move || {
                        run_hook_command_with_wait(
                            &hook_sh,
                            "pre-launch",
                            Some(&pre),
                            Some(Duration::from_secs(15)),
                        );
                        send(&hook_sh, Cmd::FinishLaunch(token));
                    });
                } else {
                    self.finish_launch(rule, &cfg);
                }
            }
            Cmd::FinishLaunch(key) => {
                self.launching_rules.retain(|t| t != &key);
                if !cfg.watcher_enabled {
                    return log(
                        &sh,
                        format!("launch aborted for {key}: background watcher is disabled"),
                    );
                }
                let Some(rule) = Self::find_rule_for_launch(&cfg, &key).cloned() else {
                    return log(&sh, format!("no rule for {key}"));
                };
                if self.active.is_some() || self.pending.is_some() {
                    return log(
                        &sh,
                        format!(
                            "launch aborted for {}: another game session is already active",
                            rule.exe
                        ),
                    );
                }
                if rule_exe_already_running(&sh, &rule) {
                    return;
                }
                self.finish_launch(rule, &cfg);
            }
            Cmd::ApplyWindow(key) => {
                let matching_rules: Vec<Rule> = if !key.is_empty() {
                    if let Some(by_id) = cfg
                        .rules
                        .iter()
                        .find(|r| !r.id.is_empty() && r.id == key && r.window.is_some())
                    {
                        vec![by_id.clone()]
                    } else {
                        cfg.rules
                            .iter()
                            .filter(|r| r.exe.eq_ignore_ascii_case(&key) && r.window.is_some())
                            .cloned()
                            .collect()
                    }
                } else {
                    Vec::new()
                };
                if matching_rules.is_empty() {
                    return log(&sh, format!("rule {key} has no window rule"));
                }
                let procs = match processes() {
                    Ok(processes) => processes,
                    Err(e) => {
                        return log(&sh, format!("could not find {key} process: {e:#}"));
                    }
                };
                let mut any_running = false;
                for rule in &matching_rules {
                    for (pid, n) in &procs {
                        if sys::process_matches_rule(
                            *pid,
                            n,
                            &rule.exe,
                            rule.exe_path.as_deref(),
                            None,
                        ) {
                            any_running = true;
                            match window::apply_rule(*pid, rule) {
                                Ok(true) => return log(&sh, "window rule applied"),
                                Ok(false) => {}
                                Err(e) => return log(&sh, format!("window rule failed: {e:#}")),
                            }
                        }
                    }
                }
                if !any_running {
                    return log(&sh, format!("{key} is not running"));
                }
                log(&sh, "no window found for that process yet");
            }
            Cmd::EnableSurround(sr) => {
                let _seq = lock_display_seq();
                let replace_stale = self.active.is_none()
                    && self.auto.is_none()
                    && self.pending.is_none()
                    && self.stale_revert;
                let created = save_revert_detailed(&sh, replace_stale, None);
                if matches!(created, SaveRevertResult::Created) {
                    self.stale_revert = false;
                }
                if matches!(created, SaveRevertResult::Failed) {
                    return;
                }
                log(
                    &sh,
                    format!(
                        "enabling NVIDIA Surround ({}x{} @ {} Hz per monitor)...",
                        sr.width, sr.height, sr.refresh
                    ),
                );
                match display::gdi_names_for_device_paths(&sr.monitors).and_then(|gdi| {
                    crate::nvapi::enable_surround(
                        &gdi,
                        sr.width,
                        sr.height,
                        sr.refresh,
                        sr.bezel_px,
                    )
                }) {
                    Ok(()) => {
                        self.auto = None;
                        self.cand = None;
                        self.pending_exit_restore = None;
                        self.missing_retry_monitors = None;
                        bump_restore_generation();
                        log(&sh, "NVIDIA Surround enabled");
                        set_status(&sh, "NVIDIA Surround active");
                    }
                    Err(e) => {
                        if matches!(created, SaveRevertResult::Created) {
                            remove_revert_file();
                        }
                        log(&sh, format!("NVIDIA Surround failed: {e:#}"));
                    }
                }
            }
            Cmd::DisableSurround => {
                self.stale_revert = !restore_succeeded(revert_and_exit_surround(&sh));
                self.auto = None;
                self.cand = None;
                self.pending_exit_restore = None;
                self.missing_retry_monitors = None;
                self.retry_after = Some(Instant::now() + Duration::from_secs(30));
                if let Some(pending) = &mut self.pending {
                    pending.manually_reverted = true;
                }
                if let Some(a) = &mut self.active {
                    a.entered = false;
                    a.manually_reverted = true;
                    a.launch_grace_until = None;
                    a.restore_failures = 0;
                    a.restore_retry_at = None;
                    set_status(&sh, format!("{} paused", a.exe));
                } else if let Some(pending) = &self.pending {
                    set_status(&sh, format!("{} paused", pending.rule.exe));
                } else {
                    set_status(&sh, "idle");
                }
            }
        }
    }

    fn start(&mut self, r: &Rule, pid: u32, cfg: &Config) {
        let sh = self.sh.clone();
        log(&sh, format!("detected {} (pid {pid})", r.exe));

        let pending_manual_revert = self
            .pending
            .as_ref()
            .filter(|pending| same_rule(&pending.rule, r))
            .map(|pending| pending.manually_reverted);
        let launched_by_us = pending_manual_revert.is_some();
        let manually_reverted = pending_manual_revert.unwrap_or(false);
        let will_switch_now = !launched_by_us
            && !manually_reverted
            && (!r.profile.is_empty() || r.isolate || r.surround_enabled())
            && (!r.restore_on_alt_tab || r.surround_enabled());
        let mut handed_off_auto = false;
        if self.auto.is_some() {
            if will_switch_now {
                // Keep revert.json and apply the rule layout directly without restoring first.
                self.auto = None;
                self.cand = None;
                handed_off_auto = true;
            } else {
                self.leave_auto(LeaveAutoMode::Handoff);
            }
        }
        self.pending_exit_restore = None;
        self.missing_retry_monitors = None;
        self.cand = None;
        self.fg_recheck_pid = None;
        self.fg_recheck_until = None;
        self.last_fg_recheck = None;

        if launched_by_us {
            self.pending = None;
        }
        let mut entered = launched_by_us && !manually_reverted;
        if !entered
            && !manually_reverted
            && r.wants_revert()
            && r.restore_on_alt_tab
            && !r.surround_enabled()
            && !self.stale_revert
            && has_unexpired_revert()
            && display::capture()
                .is_ok_and(|current| layout_matches_rule_for_recovery(r, &cfg.profiles, &current))
        {
            entered = true;
            log(
                &sh,
                format!("adopted existing recovery layout for {}", r.exe),
            );
        }
        if !entered && !manually_reverted && (!r.restore_on_alt_tab || r.surround_enabled()) {
            entered = self.enter(r, &cfg.profiles, true, Some(pid));
            if handed_off_auto && !entered && has_valid_revert() {
                self.stale_revert = !restore_succeeded(revert(&sh));
            }
        }
        let launch_grace_until =
            if launched_by_us && entered && r.restore_on_alt_tab && !r.surround_enabled() {
                let grace =
                    LAUNCH_FOCUS_GRACE.max(Duration::from_secs(u64::from(cfg.alt_tab_delay_s)));
                Some(Instant::now() + grace)
            } else {
                None
            };
        set_status(
            &sh,
            if entered {
                format!("game running: {}", r.exe)
            } else if manually_reverted {
                format!("{} paused", r.exe)
            } else if r.restore_on_alt_tab {
                format!("waiting for {} focus", r.exe)
            } else {
                format!("{} (display switch failed)", r.exe)
            },
        );
        let proc_handle = OwnedProcess::open(pid);
        self.initial_fg_checked = false;
        self.active = Some(Active {
            exe: r.exe.clone(),
            exe_utf16_lower: encode_lower_utf16(r.exe.trim()),
            exe_utf16_is_ascii: r.exe.trim().is_ascii(),
            pid,
            proc_handle,
            rule: r.clone(),
            since: Instant::now(),
            applies: 0,
            last_window_attempt: None,
            last_enforce_check: None,
            entered,
            manually_reverted,
            window_rule_failed: false,
            seen_focus: false,
            focus_state: false,
            focus_since: Instant::now(),
            launch_grace_until,
            restore_failures: 0,
            restore_retry_at: None,
            apply_failures: 0,
        });
    }

    /// Returns `(location_pid, name_pid, fs_title_watch)` for the current foreground window.
    fn desired_watch_pids(
        &mut self,
        cfg: &Config,
        wake_fg: &mut Option<Option<(HWND, u32)>>,
    ) -> (u32, u32, bool) {
        if !cfg.watcher_enabled
            || !self.has_fs_target
            || self.active.is_some()
            || self.auto.is_some()
            || self.pending.is_some()
            || self.cand.is_some()
            || self.retry_after.is_some()
        {
            return (0, 0, false);
        }
        let fg = sample_fg(wake_fg);
        let Some((_, pid)) = fg else {
            return (0, 0, false);
        };
        if pid == 0 || pid == std::process::id() {
            return (0, 0, false);
        }
        let Some(exe) = self.exe_for_pid(pid) else {
            return (0, 0, false);
        };
        match classify_fullscreen_target(&cfg.fullscreen, pid, &exe) {
            FullscreenTarget::Allowed if cfg.fullscreen.only_selected => (0, 0, false),
            FullscreenTarget::Allowed => (pid, 0, false),
            FullscreenTarget::TitleRule => (0, pid, true),
            FullscreenTarget::Ignored => (0, 0, false),
        }
    }

    /// Instant foreground rule detection on EVENT_SYSTEM_FOREGROUND (0ms latency without full process scan).
    fn check_foreground_rule(
        &mut self,
        cfg: &Config,
        wake_fg: &mut Option<Option<(HWND, u32)>>,
    ) -> bool {
        if self.active.is_some() || (self.enabled_rule_exes.is_empty() && self.pending.is_none()) {
            return false;
        }
        let Some((_, fpid)) = sample_fg(wake_fg) else {
            return false;
        };
        if fpid == 0 || fpid == std::process::id() {
            return false;
        }
        let Some(exe) = self.exe_for_pid(fpid) else {
            return false;
        };
        if let Some(rule) = self
            .pending
            .as_ref()
            .filter(|p| {
                sys::process_matches_rule(
                    fpid,
                    &exe,
                    &p.rule.exe,
                    p.rule.exe_path.as_deref(),
                    p.rule.window_title.as_deref(),
                )
            })
            .map(|p| p.rule.clone())
        {
            self.start(&rule, fpid, cfg);
            return true;
        }
        let exe_trimmed = exe.trim();
        let mut exe_has_title_rule = false;
        for r in &cfg.rules {
            if !r.enabled || !r.exe.trim().eq_ignore_ascii_case(exe_trimmed) {
                continue;
            }
            if sys::process_matches_rule(
                fpid,
                &exe,
                &r.exe,
                r.exe_path.as_deref(),
                r.window_title.as_deref(),
            ) {
                let rule = r.clone();
                self.start(&rule, fpid, cfg);
                return true;
            }
            if r.window_title.is_some() {
                exe_has_title_rule = true;
            }
        }
        // If the exe matches an enabled rule (or pending rule) that filters by window_title,
        // re-check briefly in case the title is populated after EVENT_SYSTEM_FOREGROUND.
        if !exe_has_title_rule {
            exe_has_title_rule = self.pending.as_ref().is_some_and(|p| {
                p.rule.window_title.is_some() && p.rule.exe.trim().eq_ignore_ascii_case(exe_trimmed)
            });
        }
        if exe_has_title_rule {
            if self.fg_recheck_pid != Some(fpid) || self.fg_recheck_until.is_none() {
                let now = Instant::now();
                self.fg_recheck_pid = Some(fpid);
                self.fg_recheck_until = Some(now + TITLE_RECHECK_WINDOW);
                self.last_fg_recheck = Some(now);
            }
        } else if self.fg_recheck_pid.is_some_and(|pid| pid != fpid) {
            self.fg_recheck_pid = None;
            self.fg_recheck_until = None;
            self.last_fg_recheck = None;
        }
        false
    }

    /// Zero-allocation process detection: start/stop detection, window rule + enforce_for_s.
    fn scan(&mut self, cfg: &Config) {
        let sh = self.sh.clone();

        if let Some(p) = &self.pending {
            if p.since.elapsed() > Duration::from_secs(cfg.launch_timeout_s) {
                let wants = p.rule.wants_revert() && !p.manually_reverted;
                log(&sh, format!("{} did not start in time", p.rule.exe));
                self.pending = None;
                if wants && !self.active_owns_revert() {
                    self.stale_revert = !restore_succeeded(revert(&sh));
                }
                if self.active.is_none() {
                    set_status(&sh, "idle");
                }
            }
        }

        if let Some(mut a) = self.active.take() {
            let (same_instance_alive, pre_scanned_pids) = a.proc_handle.as_ref().map_or_else(
                || {
                    if a.pid == 0 {
                        (false, Some(Vec::new()))
                    } else if let Some(p) = OwnedProcess::open(a.pid) {
                        (p.is_alive(), None)
                    } else {
                        let (alive, others) = check_pid_and_find_replacements(
                            a.pid,
                            &a.exe_utf16_lower,
                            a.exe_utf16_is_ascii,
                        );
                        (alive, Some(others))
                    }
                },
                |p| (p.is_alive(), None),
            );
            if !same_instance_alive {
                let candidate_pids = pre_scanned_pids.or_else(|| {
                    find_pids_for_exe_utf16(&a.exe_utf16_lower, a.exe_utf16_is_ascii, a.pid).ok()
                });
                let replacement = candidate_pids.and_then(|pids| {
                    pids.into_iter().find(|&pid| {
                        sys::process_matches_rule(
                            pid,
                            &a.exe,
                            &a.exe,
                            a.rule.exe_path.as_deref(),
                            a.rule.window_title.as_deref(),
                        )
                    })
                });
                if let Some(new_pid) = replacement {
                    log(&sh, format!("{} switched to pid {new_pid}", a.exe));
                    a.pid = new_pid;
                    a.proc_handle = OwnedProcess::open(new_pid);
                    a.since = Instant::now();
                    a.applies = 0;
                    a.window_rule_failed = false;
                    a.last_window_attempt = None;
                    a.last_enforce_check = None;
                    self.active = Some(a);
                    return;
                }
                log(&sh, format!("{} exited", a.exe));
                if a.entered && a.rule.wants_revert() {
                    if restore_succeeded(revert_with_hook(&sh, a.rule.post_exit.as_deref())) {
                        self.stale_revert = false;
                        self.pending_exit_restore = None;
                        self.missing_retry_monitors = None;
                        set_status(&sh, "idle");
                    } else {
                        self.record_restore_failure();
                        let mut failures = 0u8;
                        if let Some(retry_at) = next_restore_retry(&mut failures, Instant::now()) {
                            self.pending_exit_restore = Some((a.exe.clone(), failures, retry_at));
                            set_status(&sh, format!("{} (restore pending)", a.exe));
                        } else {
                            self.stale_revert = true;
                            self.pending_exit_restore = None;
                            self.missing_retry_monitors = None;
                            set_status(&sh, "restore failed");
                        }
                    }
                } else {
                    run_hook_command(&sh, "post-exit", a.rule.post_exit.as_deref());
                    set_status(&sh, "idle");
                }
                return;
            }
            if a.needs_window_scan() {
                if let Some(w) = a.rule.window.clone() {
                    let delay = Duration::from_millis(w.delay_ms);
                    let ready = a.since.elapsed() >= delay;
                    let enforce_deadline = delay + Duration::from_secs(u64::from(w.enforce_for_s));
                    let enforce_window_open =
                        w.enforce_for_s > 0 && ready && a.since.elapsed() <= enforce_deadline;
                    let enforce_check_due = enforce_window_open
                        && a.last_enforce_check
                            .is_none_or(|t| t.elapsed() >= Duration::from_millis(1500));
                    let enforcing =
                        enforce_check_due && !window::is_window_positioned(a.pid, &a.rule);
                    if enforce_check_due && !enforcing {
                        a.last_enforce_check = Some(Instant::now());
                    }
                    let initial_due = a.applies < 2
                        && ready
                        && a.last_window_attempt
                            .is_none_or(|t| t.elapsed() >= Duration::from_secs(3));
                    if initial_due || enforcing {
                        let attempt_now = Instant::now();
                        if initial_due {
                            a.last_window_attempt = Some(attempt_now);
                        }
                        if enforce_check_due {
                            a.last_enforce_check = Some(attempt_now);
                        }
                        let mut applied_pid = None;
                        let mut apply_err = None;
                        match window::apply_rule(a.pid, &a.rule) {
                            Ok(true) => applied_pid = Some(a.pid),
                            Err(e) => apply_err = Some(e),
                            Ok(false) => {
                                if let Ok(other_pids) = find_pids_for_exe_utf16(
                                    &a.exe_utf16_lower,
                                    a.exe_utf16_is_ascii,
                                    a.pid,
                                ) {
                                    for pid in other_pids {
                                        if !sys::process_matches_rule(
                                            pid,
                                            &a.exe,
                                            &a.exe,
                                            a.rule.exe_path.as_deref(),
                                            a.rule.window_title.as_deref(),
                                        ) {
                                            continue;
                                        }
                                        match window::apply_rule(pid, &a.rule) {
                                            Ok(true) => {
                                                applied_pid = Some(pid);
                                                break;
                                            }
                                            Ok(false) => {}
                                            Err(e) => {
                                                apply_err = Some(e);
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if let Some(pid) = applied_pid {
                            if pid != a.pid {
                                a.proc_handle = OwnedProcess::open(pid);
                            }
                            a.pid = pid;
                            if a.applies < 2 {
                                a.applies += 1;
                                log(
                                    &sh,
                                    format!("window rule applied to {} ({}/2)", a.exe, a.applies),
                                );
                            }
                        } else if let Some(e) = apply_err {
                            a.applies = 2;
                            a.window_rule_failed = true;
                            log(&sh, format!("window rule failed: {e:#}"));
                        } else if a.since.elapsed() > delay + Duration::from_secs(90) {
                            a.applies = 2;
                            log(&sh, "gave up: no game window found");
                        }
                    }
                }
            }
            self.active = Some(a);
            return;
        }

        if let Some(mut au) = self.auto.take() {
            if !au.manually_reverted && !cfg.fullscreen.enabled {
                let retry_due = au.restore_retry_at.is_none_or(|t| Instant::now() >= t);
                self.auto = Some(au);
                if retry_due {
                    self.leave_auto(LeaveAutoMode::Ended);
                }
            } else if au.manually_reverted && !cfg.fullscreen.enabled {
                self.cand = None;
                set_status(&sh, "idle");
            } else {
                let (same_instance_alive, pre_scanned_pids) = au.proc_handle.as_ref().map_or_else(
                    || {
                        if au.pid == 0 {
                            (false, Some(Vec::new()))
                        } else if let Some(p) = OwnedProcess::open(au.pid) {
                            (p.is_alive(), None)
                        } else {
                            let (alive, others) = check_pid_and_find_replacements(
                                au.pid,
                                &au.exe_utf16_lower,
                                au.exe_utf16_is_ascii,
                            );
                            (alive, Some(others))
                        }
                    },
                    |p| (p.is_alive(), None),
                );
                if !same_instance_alive {
                    let candidate_pids = pre_scanned_pids.or_else(|| {
                        find_pids_for_exe_utf16(&au.exe_utf16_lower, au.exe_utf16_is_ascii, au.pid)
                            .ok()
                    });
                    let replacement = candidate_pids.and_then(|pids| {
                        pids.into_iter()
                            .find(|&pid| window::capture_window_rect(pid).is_some())
                    });
                    if let Some(new_pid) = replacement {
                        au.pid = new_pid;
                        au.proc_handle = OwnedProcess::open(new_pid);
                        self.auto = Some(au);
                    } else {
                        let retry_due = au.restore_retry_at.is_none_or(|t| Instant::now() >= t);
                        if retry_due && au.restore_failures == 0 {
                            log(&sh, "fullscreen game closed");
                        }
                        au.proc_handle = None;
                        self.auto = Some(au);
                        if retry_due {
                            self.leave_auto(LeaveAutoMode::Ended);
                        }
                    }
                } else {
                    self.auto = Some(au);
                }
            }
        }

        let pending_rule = self.pending.as_ref().map(|p| p.rule.clone());
        match find_pending_or_rule_in_snapshot(
            pending_rule.as_ref(),
            &cfg.rules,
            &self.enabled_rule_exes,
        ) {
            Ok(Some(IdleScanMatch::Pending(pid))) => {
                if let Some(rule) = pending_rule.as_ref() {
                    self.start(rule, pid, cfg);
                }
            }
            Ok(Some(IdleScanMatch::Rule(rule_idx, pid))) => {
                if let Some(r) = cfg.rules.get(rule_idx) {
                    self.start(r, pid, cfg);
                }
            }
            Ok(None) => {}
            Err(e) => log(&sh, format!("process list failed: {e:#}")),
        }
    }

    fn is_ignored_overlay(&mut self, cfg: &Config, hwnd: HWND, fpid: u32) -> bool {
        if focus::is_overlay_window(hwnd) {
            return true;
        }
        self.exe_for_pid(fpid).is_some_and(|name| {
            cfg.overlay_exclude
                .iter()
                .any(|entry| entry.eq_ignore_ascii_case(&name))
        })
    }

    /// Runs on foreground WinEvents (or fallback timer when hook unavailable).
    fn fg_tick(
        &mut self,
        cfg: &Config,
        wake_fg: &mut Option<Option<(HWND, u32)>>,
    ) -> Option<(HWND, u32)> {
        let sh = self.sh.clone();
        let fg = sample_fg(wake_fg);
        let delay = Duration::from_secs(u64::from(cfg.alt_tab_delay_s)).max(MIN_ALT_TAB_SETTLE);
        let now = Instant::now();

        if let Some(mut a) = self.active.take() {
            let mut revert_needed = false;
            match fg {
                Some((hwnd, fpid)) => {
                    let same_exe = if fpid == a.pid {
                        true
                    } else {
                        self.exe_for_pid(fpid).is_some_and(|n| {
                            sys::process_matches_rule(
                                fpid,
                                &n,
                                &a.rule.exe,
                                a.rule.exe_path.as_deref(),
                                a.rule.window_title.as_deref(),
                            )
                        })
                    };
                    if !same_exe && self.is_ignored_overlay(cfg, hwnd, fpid) {
                        a.focus_state = a.entered;
                        a.focus_since = now;
                        self.active = Some(a);
                        return fg;
                    }
                    if same_exe {
                        if fpid != a.pid {
                            a.proc_handle = OwnedProcess::open(fpid);
                        }
                        a.pid = fpid;
                        a.seen_focus = true;
                        a.launch_grace_until = None;
                        a.restore_failures = 0;
                        a.restore_retry_at = None;
                    }
                    if same_exe != a.focus_state {
                        a.focus_state = same_exe;
                        a.focus_since = now;
                    }
                    match active_focus_action(&a, same_exe, a.focus_since.elapsed() >= delay, now) {
                        Some(ActiveFocusAction::Restore) => {
                            if a.restore_failures == 0 {
                                let reason = if a.seen_focus {
                                    format!("{} lost focus - restoring layout", a.exe)
                                } else {
                                    format!(
                                        "{} did not take foreground focus - restoring layout",
                                        a.exe
                                    )
                                };
                                log(&sh, reason);
                            }
                            revert_needed = true;
                        }
                        Some(ActiveFocusAction::Reapply) => {
                            log(
                                &sh,
                                format!("{} has focus again - switching display", a.exe),
                            );
                            if self.enter(&a.rule, &cfg.profiles, false, Some(a.pid)) {
                                a.entered = true;
                                a.since = Instant::now();
                                a.applies = 0;
                                a.last_window_attempt = None;
                                a.last_enforce_check = None;
                                a.restore_failures = 0;
                                a.restore_retry_at = None;
                                a.apply_failures = 0;
                                set_status(&sh, format!("game running: {}", a.exe));
                            } else {
                                a.apply_failures = a.apply_failures.saturating_add(1);
                                if a.apply_failures >= MAX_APPLY_FAILURES {
                                    log(
                                        &sh,
                                        format!(
                                            "display switch for {} failed {} times; pausing retries until config changes",
                                            a.exe, a.apply_failures
                                        ),
                                    );
                                    set_status(&sh, format!("{} (display switch failed)", a.exe));
                                } else {
                                    a.focus_since = Instant::now() + Duration::from_secs(5);
                                }
                            }
                        }
                        None => {}
                    }
                }
                None => {
                    if a.focus_state {
                        a.focus_state = false;
                        a.focus_since = now;
                    }
                    if active_focus_action(&a, false, a.focus_since.elapsed() >= delay, now)
                        == Some(ActiveFocusAction::Restore)
                    {
                        if a.restore_failures == 0 {
                            let reason = if a.seen_focus {
                                format!("{} lost focus - restoring layout", a.exe)
                            } else {
                                format!(
                                    "{} did not take foreground focus - restoring layout",
                                    a.exe
                                )
                            };
                            log(&sh, reason);
                        }
                        revert_needed = true;
                    }
                }
            }
            if revert_needed {
                if restore_succeeded(revert(&sh)) {
                    self.stale_revert = false;
                    a.entered = false;
                    a.launch_grace_until = None;
                    a.restore_failures = 0;
                    a.restore_retry_at = None;
                    set_status(&sh, format!("{} in background", a.exe));
                } else {
                    a.restore_retry_at = next_restore_retry(&mut a.restore_failures, now);
                    if a.restore_retry_at.is_none() {
                        log(
                            &sh,
                            format!(
                                "alt-tab restore for {} failed after retries; will retry on exit",
                                a.exe
                            ),
                        );
                    }
                    set_status(&sh, format!("{} (restore pending)", a.exe));
                }
            }
            self.active = Some(a);
            return fg;
        }
        if self.pending.is_some() {
            return fg;
        }

        if !cfg.fullscreen.enabled {
            if self
                .auto
                .as_ref()
                .is_some_and(|au| au.restore_retry_at.is_none_or(|t| now >= t))
            {
                self.leave_auto(LeaveAutoMode::Ended);
            }
            self.cand = None;
            return fg;
        }

        if let Some(mut au) = self.auto.take() {
            let restore_full = !au.manually_reverted && cfg.fullscreen.restore_on_alt_tab;
            let restore_desktop = auto_needs_desktop_restore(cfg, &au);
            if restore_full || restore_desktop {
                let mut stayed = false;
                if let Some((hwnd, fpid)) = fg {
                    let same_exe = if fpid == au.pid {
                        true
                    } else {
                        self.exe_for_pid(fpid)
                            .is_some_and(|n| n.eq_ignore_ascii_case(&au.exe))
                    };
                    if !same_exe && self.is_ignored_overlay(cfg, hwnd, fpid) {
                        au.away_since = None;
                        if au.restore_retry_at.is_some_and(|t| t <= now) {
                            au.restore_retry_at = Some(now + Duration::from_secs(5));
                        }
                        self.auto = Some(au);
                        return fg;
                    }
                    if same_exe {
                        if fpid != au.pid {
                            au.proc_handle = OwnedProcess::open(fpid);
                        }
                        au.pid = fpid;
                        au.away_since = None;
                        au.restore_failures = 0;
                        au.restore_retry_at = None;
                        stayed = true;
                    }
                }
                if !stayed {
                    if restore_full {
                        let should_leave = if let Some(retry_at) = au.restore_retry_at {
                            now >= retry_at
                        } else {
                            RESTORE_RETRY_DELAYS
                                .get(usize::from(au.restore_failures))
                                .is_some()
                                && au.away_since.get_or_insert(now).elapsed() >= delay
                        };
                        if should_leave {
                            if au.restore_failures == 0 {
                                log(&sh, "left the fullscreen game - monitors back on");
                            }
                            self.auto = Some(au);
                            self.leave_auto(LeaveAutoMode::AltTab);
                            return fg;
                        }
                    } else if au.away_since.get_or_insert(now).elapsed() >= ISOLATED_DESKTOP_SETTLE
                    {
                        au.away_since = None;
                        if let Some(target) = au.desktop_mode.take() {
                            if let Err(e) = display::restore_isolated_desktop_mode(&target) {
                                log(&sh, format!("could not restore desktop resolution: {e:#}"));
                            }
                        }
                    }
                }
            }
            self.auto = Some(au);
            return fg;
        }

        if matches!(self.retry_after, Some(t) if Instant::now() < t) {
            return fg;
        }
        let (hwnd, pid) = fg?;
        if pid == std::process::id() {
            self.cand = None;
            return fg;
        }
        if cfg.fullscreen.only_selected {
            let Some(gdi) = focus::monitor_for_window(hwnd) else {
                self.cand = None;
                return fg;
            };
            let Some(exe) = self.exe_for_pid(pid) else {
                self.cand = None;
                return fg;
            };
            if classify_fullscreen_target(&cfg.fullscreen, pid, &exe) != FullscreenTarget::Allowed {
                self.cand = None;
                return fg;
            }
            self.cand = None;
            self.engage_auto(
                cfg,
                Cand {
                    pid,
                    exe: exe.to_string(),
                    gdi,
                    since: now,
                },
            );
            return fg;
        }
        let Some(gdi) = focus::fullscreen_monitor(hwnd) else {
            self.cand = None;
            return fg;
        };
        let Some(exe) = self.exe_for_pid(pid) else {
            self.cand = None;
            return fg;
        };
        if classify_fullscreen_target(&cfg.fullscreen, pid, &exe) != FullscreenTarget::Allowed {
            self.cand = None;
            return fg;
        }
        let ready = match &self.cand {
            Some(c) if c.pid == pid && c.gdi == gdi => {
                c.since.elapsed() >= Duration::from_secs(cfg.fullscreen.delay_s as u64)
            }
            _ => {
                self.cand = Some(Cand {
                    pid,
                    exe: exe.to_string(),
                    gdi,
                    since: Instant::now(),
                });
                false
            }
        };
        if ready {
            if let Some(c) = self.cand.take() {
                self.engage_auto(cfg, c);
            }
        }
        fg
    }

    fn engage_auto(&mut self, cfg: &Config, c: Cand) {
        let _seq = lock_display_seq();
        if ENGINE_STOP.load(Ordering::Acquire) {
            return;
        }
        let sh = self.sh.clone();
        let monitors = match display::enumerate() {
            Ok(monitors) if monitors.len() < 2 => {
                self.retry_after = Some(Instant::now() + Duration::from_secs(10));
                return;
            }
            Ok(monitors) => monitors,
            Err(e) => {
                log(
                    &sh,
                    format!("could not enumerate displays for fullscreen automation: {e:#}"),
                );
                self.retry_after = Some(Instant::now() + Duration::from_secs(60));
                return;
            }
        };
        let keep = match cfg.fullscreen.keep.clone() {
            Some(k) => Some(k),
            None => monitors
                .iter()
                .find(|m| m.gdi.eq_ignore_ascii_case(&c.gdi))
                .map(|m| m.device_path.clone()),
        };
        let Some(keep) = keep else {
            log(
                &sh,
                "fullscreen game found but its monitor could not be identified",
            );
            self.retry_after = Some(Instant::now() + Duration::from_secs(60));
            return;
        };
        log(
            &sh,
            format!(
                "fullscreen game detected: {} - switching other monitors off",
                c.exe
            ),
        );
        let created = save_revert_detailed(&sh, self.stale_revert, Some(c.pid));
        if matches!(created, SaveRevertResult::Created) {
            self.stale_revert = false;
        }
        if matches!(created, SaveRevertResult::Failed) {
            self.retry_after = Some(Instant::now() + Duration::from_secs(60));
            return;
        }
        let desktop_mode = if cfg.fullscreen.restore_on_alt_tab {
            None
        } else {
            display::capture_desktop_mode_if_temp_in(&monitors, &keep)
        };
        match display::isolate(&keep) {
            Ok(()) => {
                bump_restore_generation();
                self.pending_exit_restore = None;
                self.missing_retry_monitors = None;
                set_status(&sh, format!("fullscreen: {}", c.exe));
                let proc_handle = OwnedProcess::open(c.pid);
                self.auto = Some(AutoIso {
                    exe_utf16_lower: encode_lower_utf16(&c.exe),
                    exe_utf16_is_ascii: c.exe.is_ascii(),
                    exe: c.exe,
                    pid: c.pid,
                    proc_handle,
                    away_since: None,
                    desktop_mode,
                    manually_reverted: false,
                    restore_failures: 0,
                    restore_retry_at: None,
                });
            }
            Err(e) => {
                log(&sh, format!("could not switch monitors off: {e:#}"));
                revert_locked(&sh);
                self.retry_after = Some(Instant::now() + Duration::from_secs(60));
            }
        }
    }

    fn run(mut self) {
        self.recover();
        while !ENGINE_STOP.load(Ordering::Acquire) {
            self.refresh_cached_cfg();
            self.drain_cmds();
            if ENGINE_STOP.load(Ordering::Acquire) {
                break;
            }
            let observed_revision = self.observed_cfg_rev;
            let tracked_work = self.active.is_some()
                || self.auto.is_some()
                || self.pending.is_some()
                || self.pending_exit_restore.is_some();
            if !self.cfg.watcher_enabled && tracked_work {
                self.clear_tracked_on_watcher_disabled();
            }
            let tracked_work = self.active.is_some()
                || self.auto.is_some()
                || self.pending.is_some()
                || self.pending_exit_restore.is_some();
            let cfg = Arc::clone(&self.cfg);
            let mut wake_fg: Option<Option<(HWND, u32)>> = None;
            let ir_exit = IR_EXIT_PENDING.swap(false, Ordering::AcqRel);
            let fg_woken = FG_EVENT_PENDING.swap(false, Ordering::AcqRel);
            self.ir_tick(&cfg, ir_exit, fg_woken, &mut wake_fg);
            if self.should_scan_processes(&cfg, tracked_work) {
                let proc_exited = PROCESS_EXIT_PENDING.swap(false, Ordering::AcqRel);
                if POWER_RESUME_PENDING.swap(false, Ordering::AcqRel) {
                    self.last_scan = None;
                    self.cand = None;
                    self.retry_after = None;
                    if let Some(au) = self.auto.as_mut() {
                        au.away_since = None;
                    }
                    if let Some(a) = self.active.as_mut().filter(|a| a.entered && !a.focus_state) {
                        a.focus_since = Instant::now();
                    }
                }

                // Instant 0ms foreground rule match on WinEvent without full process scan.
                if fg_woken
                    && self.active.is_none()
                    && (!self.enabled_rule_exes.is_empty() || self.pending.is_some())
                {
                    self.check_foreground_rule(&cfg, &mut wake_fg);
                }

                let name_hook_ok = NAME_WATCH_PID.load(Ordering::Acquire) != 0
                    && !NAME_HOOK_FAILED.load(Ordering::Acquire);
                if let Some(until) = self.fg_recheck_until {
                    let now = Instant::now();
                    if self.active.is_some() || now >= until {
                        self.fg_recheck_pid = None;
                        self.fg_recheck_until = None;
                        self.last_fg_recheck = None;
                    } else if !name_hook_ok
                        && self
                            .last_fg_recheck
                            .is_none_or(|t| t.elapsed() >= TITLE_RECHECK_INTERVAL)
                    {
                        self.last_fg_recheck = Some(now);
                        if self.check_foreground_rule(&cfg, &mut wake_fg) {
                            self.fg_recheck_pid = None;
                            self.fg_recheck_until = None;
                            self.last_fg_recheck = None;
                        }
                    }
                }

                let scan_interval = self.current_scan_interval(&cfg);
                let scan_elapsed = self.last_scan.map(|t| t.elapsed()).unwrap_or_default();
                let window_scan_due = self
                    .active
                    .as_ref()
                    .and_then(Active::next_window_scan_deadline)
                    .is_some_and(|d| Instant::now() >= d);
                let auto_retry_due = self
                    .auto
                    .as_ref()
                    .and_then(|au| au.restore_retry_at)
                    .is_some_and(|t| Instant::now() >= t);
                let due = self.last_scan.is_none()
                    || proc_exited
                    || window_scan_due
                    || auto_retry_due
                    || scan_interval.is_some_and(|interval| scan_elapsed >= interval);
                if due {
                    let was_tracking = self.active.is_some() || self.auto.is_some();
                    self.scan(&cfg);
                    self.last_scan = Some(Instant::now());
                    if was_tracking && self.active.is_none() && self.auto.is_none() {
                        self.initial_fg_checked = false;
                        if !self.enabled_rule_exes.is_empty() {
                            self.last_scan = None;
                            notify_changed(&self.sh);
                        }
                    }
                }

                if self.active.is_none() && self.auto.is_none() {
                    if let Some((exe, mut failures, retry_at)) = self.pending_exit_restore.take() {
                        if Instant::now() >= retry_at {
                            let skipped = self.skip_missing_monitor_retry();
                            if !skipped && restore_succeeded(revert(&self.sh)) {
                                self.stale_revert = false;
                                self.missing_retry_monitors = None;
                                if self.pending.is_none() {
                                    set_status(&self.sh, "idle");
                                }
                            } else {
                                if !skipped {
                                    self.record_restore_failure();
                                }
                                if let Some(next_at) =
                                    next_restore_retry(&mut failures, Instant::now())
                                {
                                    self.pending_exit_restore = Some((exe, failures, next_at));
                                } else {
                                    log(
                                        &self.sh,
                                        format!(
                                            "restore for {exe} failed after retries; keeping revert.json"
                                        ),
                                    );
                                    self.stale_revert = true;
                                    self.missing_retry_monitors = None;
                                    if self.pending.is_none() {
                                        set_status(&self.sh, "restore failed");
                                    }
                                }
                            }
                        } else {
                            self.pending_exit_restore = Some((exe, failures, retry_at));
                        }
                    }
                }

                let focus_rule_state = self.focus_rule_state();
                let want_focus = should_poll_focus(
                    &cfg,
                    focus_rule_state,
                    self.pending.is_some(),
                    self.auto.is_some(),
                    self.has_fs_target,
                );
                let ir_fg_needed =
                    cfg.instant_replay.enabled && !cfg.instant_replay.apps.is_empty();
                let fg_needed = want_focus
                    || (self.active.is_none() && !self.enabled_rule_exes.is_empty())
                    || self.pending.is_some()
                    || ir_fg_needed;
                FG_HOOK_NEEDED.store(fg_needed, Ordering::Release);
                let retry_due = self.retry_after.is_some_and(|t| Instant::now() >= t);
                if retry_due {
                    self.retry_after = None;
                }
                let location_poll_needed = (LOCATION_WATCH_PID.load(Ordering::Acquire) != 0
                    && LOCATION_HOOK_FAILED.load(Ordering::Acquire))
                    || (self.fg_title_watch && !name_hook_ok);
                let focus_interval = focus_poll_interval(
                    &cfg,
                    focus_rule_state,
                    self.pending.is_some(),
                    self.auto.is_some(),
                    self.has_fs_target,
                    location_poll_needed,
                );
                let countdown_due = self
                    .next_focus_countdown_deadline(&cfg)
                    .is_some_and(|d| Instant::now() >= d);
                let run_fg = want_focus
                    && (!self.initial_fg_checked
                        || fg_woken
                        || countdown_due
                        || retry_due
                        || focus_interval
                            .is_some_and(|interval| self.last_fg.elapsed() >= interval || due));
                if run_fg {
                    self.initial_fg_checked = true;
                    let _ = self.fg_tick(&cfg, &mut wake_fg);
                    self.last_fg = Instant::now();
                }
                let (watch_pid, fs_name_pid, title_watch) =
                    self.desired_watch_pids(&cfg, &mut wake_fg);
                self.fg_title_watch = title_watch;
                set_location_watch_pid(watch_pid);
                set_name_watch_pid(self.fg_recheck_pid.unwrap_or(fs_name_pid));

                // Compute exact sleep duration: only wake for the earliest real deadline.
                let mut wait_for: Option<Duration> = None;
                let mut consider_wait = |d: Duration| {
                    wait_for = Some(match wait_for {
                        Some(cur) => cur.min(d),
                        None => d,
                    });
                };

                let wait_interval = self.current_scan_interval(&cfg);
                if let Some(interval) = wait_interval {
                    let elapsed = self.last_scan.map(|t| t.elapsed()).unwrap_or_default();
                    consider_wait(interval.saturating_sub(elapsed));
                }
                if let Some(deadline) = self
                    .active
                    .as_ref()
                    .and_then(Active::next_window_scan_deadline)
                {
                    consider_wait(deadline.saturating_duration_since(Instant::now()));
                }
                let name_hook_ok_after = NAME_WATCH_PID.load(Ordering::Acquire) != 0
                    && !NAME_HOOK_FAILED.load(Ordering::Acquire);
                if let Some(until) = self.fg_recheck_until {
                    let now = Instant::now();
                    if until > now {
                        let wake_at = if name_hook_ok_after {
                            until
                        } else {
                            self.last_fg_recheck
                                .map_or(now, |t| t + TITLE_RECHECK_INTERVAL)
                                .min(until)
                        };
                        consider_wait(wake_at.saturating_duration_since(now));
                    }
                }
                let location_poll_after = (LOCATION_WATCH_PID.load(Ordering::Acquire) != 0
                    && LOCATION_HOOK_FAILED.load(Ordering::Acquire))
                    || (self.fg_title_watch && !name_hook_ok_after);
                if let Some(f_interval) = focus_poll_interval(
                    &cfg,
                    self.focus_rule_state(),
                    self.pending.is_some(),
                    self.auto.is_some(),
                    self.has_fs_target,
                    location_poll_after,
                ) {
                    consider_wait(f_interval.saturating_sub(self.last_fg.elapsed()));
                }
                if let Some(deadline) = self.next_focus_countdown_deadline(&cfg) {
                    consider_wait(deadline.saturating_duration_since(Instant::now()));
                }
                if self.has_fs_target
                    && self.active.is_none()
                    && self.auto.is_none()
                    && self.pending.is_none()
                {
                    if let Some(retry) = self.retry_after {
                        let now = Instant::now();
                        if retry > now {
                            consider_wait(retry.duration_since(now));
                        }
                    }
                }
                if let Some((_, _, retry_at)) = &self.pending_exit_restore {
                    consider_wait(retry_at.saturating_duration_since(Instant::now()));
                }
                if let Some(interval) = self.ir_poll_interval(&cfg) {
                    let elapsed = self.last_ir_poll.map(|t| t.elapsed()).unwrap_or_default();
                    consider_wait(interval.saturating_sub(elapsed));
                }
                let timeout =
                    wait_for.map(|d| d.max(Duration::from_millis(1)).min(MAX_ENGINE_WAIT));
                self.wait_for_events(observed_revision, timeout);
            } else {
                let ir_fg_needed =
                    cfg.instant_replay.enabled && !cfg.instant_replay.apps.is_empty();
                FG_HOOK_NEEDED.store(ir_fg_needed, Ordering::Release);
                self.fg_title_watch = false;
                self.fg_recheck_pid = None;
                self.fg_recheck_until = None;
                self.last_fg_recheck = None;
                set_location_watch_pid(0);
                set_name_watch_pid(0);
                let timeout = self.ir_poll_interval(&cfg).map(|interval| {
                    let elapsed = self.last_ir_poll.map(|t| t.elapsed()).unwrap_or_default();
                    interval
                        .saturating_sub(elapsed)
                        .max(Duration::from_millis(1))
                        .min(MAX_ENGINE_WAIT)
                });
                self.wait_for_events(observed_revision, timeout);
            }
        }
        if self.ir_active.is_some() {
            self.apply_ir_exit_action(self.cfg.instant_replay.on_exit, true);
        }
        crate::instant_replay::close_session();
    }

    fn ir_poll_interval(&self, cfg: &Config) -> Option<Duration> {
        let ir = &cfg.instant_replay;
        if !ir.enabled || ir.apps.is_empty() {
            return None;
        }
        let needs_poll = match &self.ir_active {
            Some(active) => active.proc_handle.is_none(),
            None => !FG_HOOK_ACTIVE.load(Ordering::Relaxed),
        };
        needs_poll.then(|| Duration::from_millis(cfg.poll_ms.max(250)))
    }

    fn apply_ir_exit_action(&mut self, action: InstantReplayExitAction, sync: bool) {
        self.ir_active = None;
        let target = match action {
            InstantReplayExitAction::TurnOn => true,
            InstantReplayExitAction::TurnOff => false,
            InstantReplayExitAction::DoNothing => return,
        };
        if sync {
            run_ir_set(&self.sh, target);
        } else {
            queue_ir_set(&self.sh, target);
        }
    }

    fn ir_tick(
        &mut self,
        cfg: &Config,
        ir_exit: bool,
        fg_pending: bool,
        wake_fg: &mut Option<Option<(HWND, u32)>>,
    ) {
        let ir = &cfg.instant_replay;
        if !ir.enabled || ir.apps.is_empty() {
            if self.ir_active.is_some() {
                self.apply_ir_exit_action(ir.on_exit, false);
            }
            self.last_ir_poll = None;
            return;
        }
        let poll_interval = Duration::from_millis(cfg.poll_ms.max(250));
        if let Some(active) = &self.ir_active {
            if !exe_in_ir_list(&ir.apps, &active.exe) {
                self.ir_active = None;
                self.last_ir_poll = None;
                return;
            }
            let alive = match &active.proc_handle {
                Some(handle) => !ir_exit && handle.is_alive(),
                None => {
                    if !ir_exit
                        && self
                            .last_ir_poll
                            .is_some_and(|t| t.elapsed() < poll_interval)
                    {
                        return;
                    }
                    self.last_ir_poll = Some(Instant::now());
                    !ir_exit && pid_is_alive_with_exe(active.pid, Some(&active.exe_utf16_lower))
                }
            };
            if !alive {
                let exited_pid = active.pid;
                self.ir_active = None;
                let replacement = sample_fg(wake_fg)
                    .filter(|&(_, fpid)| fpid != exited_pid)
                    .and_then(|(_, fpid)| {
                        let exe = self.exe_for_pid(fpid)?;
                        if !exe_in_ir_list(&ir.apps, &exe) {
                            return None;
                        }
                        let proc_handle = OwnedProcess::open(fpid);
                        if proc_handle.is_none() {
                            log(
                                &self.sh,
                                format!(
                                    "NVIDIA Instant Replay: could not open {exe} process handle; falling back to poll_ms"
                                ),
                            );
                        }
                        Some(IrActive {
                            pid: fpid,
                            exe_utf16_lower: encode_lower_utf16(&exe),
                            exe: exe.to_string(),
                            proc_handle,
                        })
                    });
                if let Some(next_active) = replacement {
                    self.last_ir_poll = if next_active.proc_handle.is_none() {
                        Some(Instant::now())
                    } else {
                        None
                    };
                    self.ir_active = Some(next_active);
                    return;
                }
                self.last_ir_poll = None;
                self.apply_ir_exit_action(ir.on_exit, false);
            }
            return;
        }
        let fg_hook_ok = FG_HOOK_ACTIVE.load(Ordering::Relaxed);
        let poll_due = !fg_hook_ok
            && self
                .last_ir_poll
                .is_none_or(|t| t.elapsed() >= poll_interval);
        if self.ir_initial_checked && !fg_pending && !poll_due {
            return;
        }
        self.ir_initial_checked = true;
        self.last_ir_poll = if fg_hook_ok {
            None
        } else {
            Some(Instant::now())
        };
        let Some((_, fpid)) = sample_fg(wake_fg) else {
            return;
        };
        let Some(exe) = self.exe_for_pid(fpid) else {
            return;
        };
        if !exe_in_ir_list(&ir.apps, &exe) {
            return;
        }
        let proc_handle = OwnedProcess::open(fpid);
        if proc_handle.is_none() {
            log(
                &self.sh,
                format!(
                    "NVIDIA Instant Replay: could not open {exe} process handle; falling back to poll_ms"
                ),
            );
            self.last_ir_poll = Some(Instant::now());
        } else {
            self.last_ir_poll = None;
        }
        self.ir_active = Some(IrActive {
            pid: fpid,
            exe_utf16_lower: encode_lower_utf16(&exe),
            exe: exe.to_string(),
            proc_handle,
        });
        let target = matches!(ir.mode, InstantReplayMode::EnableForListed);
        queue_ir_set(&self.sh, target);
    }

    fn wait_for_events(&mut self, observed_revision: u64, timeout: Option<Duration>) {
        if ENGINE_STOP.load(Ordering::Acquire) {
            return;
        }
        let wake_handle = {
            let shared = lock(&self.sh);
            if ENGINE_STOP.load(Ordering::Acquire) || shared.wake_revision != observed_revision {
                return;
            }
            shared.wake.as_ref().map(WakeEvent::raw)
        };
        let Some(wake_h) = wake_handle else {
            thread::sleep(timeout.unwrap_or(Duration::from_millis(100)));
            return;
        };
        let mut handles = [wake_h; 4];
        let mut handle_count = 1usize;
        let active_slot = self
            .active
            .as_ref()
            .and_then(|a| a.proc_handle.as_ref())
            .map(|p| {
                let idx = handle_count;
                handles[idx] = p.handle;
                handle_count += 1;
                idx
            });
        let auto_slot = self
            .auto
            .as_ref()
            .and_then(|au| au.proc_handle.as_ref())
            .map(|p| {
                let idx = handle_count;
                handles[idx] = p.handle;
                handle_count += 1;
                idx
            });
        let ir_slot = self
            .ir_active
            .as_ref()
            .and_then(|ir| ir.proc_handle.as_ref())
            .map(|p| {
                let idx = handle_count;
                handles[idx] = p.handle;
                handle_count += 1;
                idx
            });
        let timeout_ms = match timeout {
            Some(d) => d.as_millis().min(u128::from(u32::MAX - 1)) as u32,
            None => INFINITE,
        };
        let wait = unsafe { WaitForMultipleObjects(&handles[..handle_count], false, timeout_ms) };
        let idx = wait.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
        if idx < handle_count {
            if Some(idx) == active_slot || Some(idx) == auto_slot {
                PROCESS_EXIT_PENDING.store(true, Ordering::Release);
            } else if Some(idx) == ir_slot {
                IR_EXIT_PENDING.store(true, Ordering::Release);
            }
        }
    }
}

/// Runs the engine on its own thread; if it ever panics it is logged and restarted.
pub fn spawn(sh: SharedRef) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        crate::cpu_diag::register_current_thread("engine");
        let mut backoff = Duration::from_secs(2);
        loop {
            let s = sh.clone();
            let started = Instant::now();
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                Engine::new(s).run()
            }));
            if r.is_err() {
                if started.elapsed() >= Duration::from_secs(60) {
                    backoff = Duration::from_secs(2);
                }
                log(
                    &sh,
                    format!("engine crashed - restarting in {} s", backoff.as_secs()),
                );
                thread::sleep(backoff);
                backoff = (backoff * 2).min(Duration::from_secs(60));
            } else {
                break;
            }
        }
    })
}

#[cfg(test)]
mod tests;
