//! Background engine.
//! - Rules: a known game starts -> apply its profile and window rule; restore on exit or alt-tab.
//! - Auto mode: a fullscreen foreground app -> turn other monitors off; restore on alt-tab or exit.
//! - Commands: apply, restore, launch, and test actions from the GUI, tray, and CLI.
use crate::config::{self, Config, FullscreenCfg, RevertFile, Rule};
use crate::display::{self, from_wide, Profile};
use crate::{focus, sys, win_placement, window};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::Write;
use std::mem::{size_of, zeroed};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use windows::core::HRESULT;
use windows::Win32::Foundation::{
    CloseHandle, DuplicateHandle, DUPLICATE_SAME_ACCESS, ERROR_NO_MORE_FILES, FILETIME, HANDLE,
    HWND, STILL_ACTIVE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetExitCodeProcess, GetProcessTimes, OpenProcess, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE,
};

const MAX_ENGINE_WAIT: Duration = Duration::from_secs(60);
const IDLE_SCAN_INTERVAL: Duration = Duration::from_millis(5000);
const MIN_ALT_TAB_SETTLE: Duration = Duration::from_millis(250);
const LAUNCH_FOCUS_GRACE: Duration = Duration::from_secs(10);
const TITLE_RECHECK_WINDOW: Duration = Duration::from_secs(3);
const TITLE_RECHECK_INTERVAL: Duration = Duration::from_millis(250);
const CFG_RELOAD_DEBOUNCE: Duration = Duration::from_millis(400);
const REVERT_MAX_AGE: Duration = Duration::from_secs(12 * 60 * 60);
const PROFILE_CONFIRM_TIMEOUT: Duration = Duration::from_secs(15);
const FOCUS_POLL_INTERVAL: Duration = Duration::from_millis(500);
const ALT_TAB_POLL_INTERVAL: Duration = Duration::from_millis(100);

static FG_HOOK_ACTIVE: AtomicBool = AtomicBool::new(false);
static FG_EVENT_PENDING: AtomicBool = AtomicBool::new(false);
static PROCESS_EXIT_PENDING: AtomicBool = AtomicBool::new(false);
static CONFIG_SYNC_REQUESTED: AtomicBool = AtomicBool::new(false);
static ENGINE_STOP: AtomicBool = AtomicBool::new(false);
static RESTORE_GENERATION: AtomicU64 = AtomicU64::new(0);
static LOG_FILE_LOCK: Mutex<()> = Mutex::new(());
static ON_IDLE_HOOK: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
static ENGINE_SHARED: OnceLock<SharedRef> = OnceLock::new();

fn bump_restore_generation() -> u64 {
    RESTORE_GENERATION.fetch_add(1, Ordering::AcqRel) + 1
}

pub fn set_on_idle_hook(f: impl Fn() + Send + Sync + 'static) {
    let _ = ON_IDLE_HOOK.set(Box::new(f));
}

pub fn set_fg_hook_active(active: bool) {
    FG_HOOK_ACTIVE.store(active, Ordering::Relaxed);
}

pub fn request_stop() {
    ENGINE_STOP.store(true, Ordering::Release);
    if let Some(s) = ENGINE_SHARED.get() {
        notify_changed(s);
    }
}

pub fn notify_foreground_changed(s: &SharedRef) {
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
    /// Confirm an unconfirmed profile so it is not reverted after 15 seconds.
    ConfirmProfile(String),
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

fn fullscreen_process_allowed(cfg: &FullscreenCfg, pid: u32, exe: &str) -> bool {
    if cfg
        .exclude
        .iter()
        .any(|entry| entry.eq_ignore_ascii_case(exe))
    {
        return false;
    }
    if !cfg.only_selected {
        return true;
    }
    cfg.rules.iter().any(|rule| {
        rule.enabled
            && sys::process_matches_rule(
                pid,
                exe,
                &rule.exe,
                rule.exe_path.as_deref(),
                rule.window_title.as_deref(),
            )
    }) || cfg
        .include
        .iter()
        .any(|entry| entry.eq_ignore_ascii_case(exe))
}

pub struct Shared {
    pub cfg: Arc<Config>,
    pub log: VecDeque<String>,
    pub log_count: u64,
    pub status: String,
    pub cmds: VecDeque<Cmd>,
    pub elevated: bool,
    pub pending_confirm: Option<(String, Instant)>,
    wake: Arc<Condvar>,
    wake_revision: u64,
    pub config_saved_revision: u64,
    pub display_revision: u64,
}
pub type SharedRef = Arc<Mutex<Shared>>;

fn wait_until_changed(s: &SharedRef, observed_revision: u64) {
    if ENGINE_STOP.load(Ordering::Acquire) {
        return;
    }
    let shared = lock(s);
    if ENGINE_STOP.load(Ordering::Acquire) {
        return;
    }
    if shared.wake_revision == observed_revision {
        let wake = Arc::clone(&shared.wake);
        drop(wake.wait(shared).unwrap_or_else(|e| e.into_inner()));
    }
}

fn wait_until_changed_or_timeout(s: &SharedRef, observed_revision: u64, timeout: Duration) {
    if ENGINE_STOP.load(Ordering::Acquire) {
        return;
    }
    let shared = lock(s);
    if ENGINE_STOP.load(Ordering::Acquire) {
        return;
    }
    if shared.wake_revision == observed_revision {
        let wake = Arc::clone(&shared.wake);
        let (shared, _) = wake
            .wait_timeout(shared, timeout)
            .unwrap_or_else(|e| e.into_inner());
        drop(shared);
    }
}

pub fn lock(s: &SharedRef) -> MutexGuard<'_, Shared> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn new_shared() -> SharedRef {
    if let Ok(p) = config::log_path() {
        let _file_guard = LOG_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if std::fs::metadata(&p)
            .map(|m| m.len() > 512 * 1024)
            .unwrap_or(false)
        {
            let backup = p.with_file_name("log.1.txt");
            let _ = std::fs::remove_file(&backup);
            let _ = std::fs::rename(&p, &backup);
        }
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
        pending_confirm: None,
        wake: Arc::new(Condvar::new()),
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

pub fn notify_display_changed(s: &SharedRef) {
    let mut shared = lock(s);
    shared.display_revision = shared.display_revision.wrapping_add(1);
    notify_changed_locked(&mut shared);
}

fn notify_changed_locked(shared: &mut Shared) {
    shared.wake_revision = shared.wake_revision.wrapping_add(1);
    shared.wake.notify_all();
}

pub fn log(s: &SharedRef, msg: impl AsRef<str>) {
    let line = format!("{}  {}", config::timestamp(), msg.as_ref());
    if let Ok(p) = config::log_path() {
        let _file_guard = LOG_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if std::fs::metadata(&p)
            .map(|m| m.len() > 512 * 1024)
            .unwrap_or(false)
        {
            let backup = p.with_file_name("log.1.txt");
            let _ = std::fs::remove_file(&backup);
            let _ = std::fs::rename(&p, &backup);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
        {
            let _ = writeln!(f, "{line}");
        }
    }
    let mut g = lock(s);
    g.log.push_back(line);
    g.log_count += 1;
    while g.log.len() > 300 {
        g.log.pop_front();
    }
}

fn set_status(s: &SharedRef, st: impl Into<String>) {
    let next = st.into();
    let became_idle = next == "idle";
    lock(s).status = next;
    if became_idle {
        let _ = sys::trim_working_set();
        if let Some(hook) = ON_IDLE_HOOK.get() {
            hook();
        }
    }
}

struct OwnedProcess {
    handle: HANDLE,
    created_at: u64,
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
        let created_at = process_creation_time(handle).unwrap_or(0);
        Some(Self { handle, created_at })
    }

    fn is_alive(&self) -> bool {
        let wait = unsafe { WaitForSingleObject(self.handle, 0) };
        if wait != WAIT_TIMEOUT {
            return false;
        }
        let mut code = 0u32;
        let ok = unsafe { GetExitCodeProcess(self.handle, &mut code) }.is_ok();
        if !ok || code != STILL_ACTIVE.0 as u32 {
            return false;
        }
        if self.created_at != 0 {
            if let Some(now_created) = process_creation_time(self.handle) {
                if now_created != self.created_at {
                    return false;
                }
            }
        }
        true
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

/// Waits on a duplicated process handle + manual-reset cancel event so game exits wake
/// the engine in <1ms without periodic polling during gameplay.
struct ProcessExitWatcher {
    cancel_event: HANDLE,
    exited: Arc<AtomicBool>,
}

impl ProcessExitWatcher {
    fn spawn(proc_handle: HANDLE, sh: SharedRef) -> Option<Self> {
        let cur_proc = unsafe { GetCurrentProcess() };
        let mut dup_proc = HANDLE::default();
        unsafe {
            DuplicateHandle(
                cur_proc,
                proc_handle,
                cur_proc,
                &mut dup_proc,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )
            .ok()?;
        }
        let cancel_event = match unsafe { CreateEventW(None, true, false, None) } {
            Ok(ev) => ev,
            Err(_) => {
                unsafe {
                    let _ = CloseHandle(dup_proc);
                }
                return None;
            }
        };
        let mut dup_cancel = HANDLE::default();
        if unsafe {
            DuplicateHandle(
                cur_proc,
                cancel_event,
                cur_proc,
                &mut dup_cancel,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )
        }
        .is_err()
        {
            unsafe {
                let _ = CloseHandle(dup_proc);
                let _ = CloseHandle(cancel_event);
            }
            return None;
        }

        let exited = Arc::new(AtomicBool::new(false));
        let exited_bg = Arc::clone(&exited);
        let raw_proc = dup_proc.0 as usize;
        let raw_cancel = dup_cancel.0 as usize;
        let spawned = thread::Builder::new()
            .name("sim-display-proc-wait".into())
            .spawn(move || {
                let h_proc = HANDLE(raw_proc as *mut std::ffi::c_void);
                let h_cancel = HANDLE(raw_cancel as *mut std::ffi::c_void);
                let handles = [h_proc, h_cancel];
                let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                if wait == WAIT_OBJECT_0 {
                    exited_bg.store(true, Ordering::Release);
                    PROCESS_EXIT_PENDING.store(true, Ordering::Release);
                    notify_changed(&sh);
                }
                unsafe {
                    let _ = CloseHandle(h_proc);
                    let _ = CloseHandle(h_cancel);
                }
            });
        if spawned.is_err() {
            unsafe {
                let _ = CloseHandle(dup_proc);
                let _ = CloseHandle(dup_cancel);
                let _ = CloseHandle(cancel_event);
            }
            return None;
        }

        Some(Self {
            cancel_event,
            exited,
        })
    }

    fn has_exited(&self) -> bool {
        self.exited.load(Ordering::Acquire)
    }
}

impl Drop for ProcessExitWatcher {
    fn drop(&mut self) {
        if !self.cancel_event.is_invalid() {
            unsafe {
                let _ = SetEvent(self.cancel_event);
                let _ = CloseHandle(self.cancel_event);
            }
        }
    }
}

struct Active {
    exe: String,
    exe_utf16_lower: Vec<u16>,
    pid: u32,
    proc_handle: Option<OwnedProcess>,
    exit_watcher: Option<ProcessExitWatcher>,
    rule: Rule,
    since: Instant,
    applies: u8,
    last_window_attempt: Option<Instant>,
    /// display changes for this game are currently in effect
    entered: bool,
    /// Keep a manual restore from being undone until this process exits.
    manually_reverted: bool,
    window_rule_failed: bool,
    seen_focus: bool,
    focus_state: bool,
    focus_since: Instant,
    launch_grace_until: Option<Instant>,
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
                let next_enforce = match self.last_window_attempt {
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
        if active.seen_focus {
            if delay_elapsed {
                return Some(ActiveFocusAction::Restore);
            }
        } else if active.launch_grace_until.is_some_and(|until| now >= until) {
            return Some(ActiveFocusAction::Restore);
        }
    } else if !active.entered && focused && delay_elapsed {
        return Some(ActiveFocusAction::Reapply);
    }
    None
}

struct AutoIso {
    exe: String,
    exe_utf16_lower: Vec<u16>,
    pid: u32,
    proc_handle: Option<OwnedProcess>,
    exit_watcher: Option<ProcessExitWatcher>,
    away_since: Option<Instant>,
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

fn wide_eq_lower_utf16(wide_buf: &[u16], target_lower: &[u16]) -> bool {
    let mut len = 0usize;
    while len < wide_buf.len() && wide_buf[len] != 0 {
        len += 1;
    }
    let slice = &wide_buf[..len];
    if slice.iter().all(|&c| c < 0x80) && target_lower.iter().all(|&c| c < 0x80) {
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

/// Zero-allocation process snapshot scan matching enabled rules in UTF-16.
fn find_matching_rule_in_snapshot(
    rules: &[Rule],
    rule_exes_utf16: &[(usize, Vec<u16>)],
) -> Result<Option<(usize, u32)>> {
    if rule_exes_utf16.is_empty() {
        return Ok(None);
    }
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .context("CreateToolhelp32Snapshot")?;
    let mut best: Option<(usize, u32)> = None;
    let result = (|| -> Result<()> {
        let mut e: PROCESSENTRY32W = unsafe { zeroed() };
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        match unsafe { Process32FirstW(snap, &mut e) } {
            Ok(()) => {}
            Err(e) if e.code() == HRESULT::from_components(1, 7, ERROR_NO_MORE_FILES.0) => {
                return Ok(());
            }
            Err(e) => return Err(e).context("Process32FirstW"),
        }
        loop {
            for (rule_idx, target_utf16) in rule_exes_utf16 {
                if best.is_some_and(|(bi, _)| *rule_idx >= bi) {
                    break;
                }
                if wide_eq_lower_utf16(&e.szExeFile, target_utf16) {
                    let rule = &rules[*rule_idx];
                    if sys::process_matches_rule(
                        e.th32ProcessID,
                        rule.exe.trim(),
                        &rule.exe,
                        rule.exe_path.as_deref(),
                        rule.window_title.as_deref(),
                    ) {
                        best = Some((*rule_idx, e.th32ProcessID));
                        if *rule_idx == rule_exes_utf16[0].0 {
                            return Ok(());
                        }
                        break;
                    }
                }
            }
            match unsafe { Process32NextW(snap, &mut e) } {
                Ok(()) => {}
                Err(e) if e.code() == HRESULT::from_components(1, 7, ERROR_NO_MORE_FILES.0) => {
                    break
                }
                Err(e) => return Err(e).context("Process32NextW"),
            }
        }
        Ok(())
    })();
    let _ = unsafe { CloseHandle(snap) };
    result?;
    Ok(best)
}

fn find_process_for_rule(rule: &Rule) -> Result<Option<u32>> {
    let target_utf16 = encode_lower_utf16(rule.exe.trim());
    if target_utf16.is_empty() {
        return Ok(None);
    }
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .context("CreateToolhelp32Snapshot")?;
    let mut matched_pid = None;
    let result = (|| -> Result<()> {
        let mut e: PROCESSENTRY32W = unsafe { zeroed() };
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        match unsafe { Process32FirstW(snap, &mut e) } {
            Ok(()) => {}
            Err(e) if e.code() == HRESULT::from_components(1, 7, ERROR_NO_MORE_FILES.0) => {
                return Ok(());
            }
            Err(e) => return Err(e).context("Process32FirstW"),
        }
        loop {
            if wide_eq_lower_utf16(&e.szExeFile, &target_utf16)
                && sys::process_matches_rule(
                    e.th32ProcessID,
                    rule.exe.trim(),
                    &rule.exe,
                    rule.exe_path.as_deref(),
                    rule.window_title.as_deref(),
                )
            {
                matched_pid = Some(e.th32ProcessID);
                break;
            }
            match unsafe { Process32NextW(snap, &mut e) } {
                Ok(()) => {}
                Err(e) if e.code() == HRESULT::from_components(1, 7, ERROR_NO_MORE_FILES.0) => {
                    break
                }
                Err(e) => return Err(e).context("Process32NextW"),
            }
        }
        Ok(())
    })();
    let _ = unsafe { CloseHandle(snap) };
    result?;
    Ok(matched_pid)
}

/// Zero-allocation process snapshot query returning PIDs whose exe matches `target_lower`.
fn find_pids_for_exe_utf16(target_lower: &[u16], exclude_pid: u32) -> Result<Vec<u32>> {
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .context("CreateToolhelp32Snapshot")?;
    let mut pids = Vec::new();
    let result = (|| -> Result<()> {
        let mut e: PROCESSENTRY32W = unsafe { zeroed() };
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        match unsafe { Process32FirstW(snap, &mut e) } {
            Ok(()) => {}
            Err(e) if e.code() == HRESULT::from_components(1, 7, ERROR_NO_MORE_FILES.0) => {
                return Ok(());
            }
            Err(e) => return Err(e).context("Process32FirstW"),
        }
        loop {
            if e.th32ProcessID != exclude_pid && wide_eq_lower_utf16(&e.szExeFile, target_lower) {
                pids.push(e.th32ProcessID);
            }
            match unsafe { Process32NextW(snap, &mut e) } {
                Ok(()) => {}
                Err(e) if e.code() == HRESULT::from_components(1, 7, ERROR_NO_MORE_FILES.0) => {
                    break
                }
                Err(e) => return Err(e).context("Process32NextW"),
            }
        }
        Ok(())
    })();
    let _ = unsafe { CloseHandle(snap) };
    result?;
    Ok(pids)
}

fn process_exists_in_snapshot(pid: u32, expected_exe_utf16_lower: Option<&[u16]>) -> bool {
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return false;
    };
    let mut found = false;
    let mut e: PROCESSENTRY32W = unsafe { zeroed() };
    e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    if unsafe { Process32FirstW(snap, &mut e) }.is_ok() {
        loop {
            if e.th32ProcessID == pid {
                found = expected_exe_utf16_lower
                    .is_none_or(|target| wide_eq_lower_utf16(&e.szExeFile, target));
                break;
            }
            if unsafe { Process32NextW(snap, &mut e) }.is_err() {
                break;
            }
        }
    }
    let _ = unsafe { CloseHandle(snap) };
    found
}

fn processes_into(out: &mut Vec<(u32, String)>) -> Result<()> {
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .context("CreateToolhelp32Snapshot")?;
    out.clear();
    let result = (|| {
        let mut e: PROCESSENTRY32W = unsafe { zeroed() };
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        match unsafe { Process32FirstW(snap, &mut e) } {
            Ok(()) => {}
            Err(e) if e.code() == HRESULT::from_components(1, 7, ERROR_NO_MORE_FILES.0) => {
                return Ok(());
            }
            Err(e) => return Err(e).context("Process32FirstW"),
        }
        loop {
            out.push((e.th32ProcessID, from_wide(&e.szExeFile)));
            match unsafe { Process32NextW(snap, &mut e) } {
                Ok(()) => {}
                Err(e) if e.code() == HRESULT::from_components(1, 7, ERROR_NO_MORE_FILES.0) => {
                    break
                }
                Err(e) => return Err(e).context("Process32NextW"),
            }
        }
        Ok(())
    })();
    let _ = unsafe { CloseHandle(snap) };
    result
}

fn processes() -> Result<Vec<(u32, String)>> {
    let mut out = Vec::new();
    processes_into(&mut out)?;
    Ok(out)
}

fn process_creation_time(handle: HANDLE) -> Option<u64> {
    let mut created = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe {
        GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user).ok()?;
    }
    Some((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

fn pid_is_alive_with_exe(pid: u32, expected_exe_utf16_lower: Option<&[u16]>) -> bool {
    if pid == 0 {
        return false;
    }
    if let Some(p) = OwnedProcess::open(pid) {
        return p.is_alive();
    }
    // Fallback for elevated or anti-cheat protected processes where OpenProcess fails.
    process_exists_in_snapshot(pid, expected_exe_utf16_lower)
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

enum RevertRead {
    Valid(RevertFile),
    OwnedByOther(u32),
    Expired,
    Missing,
    Unreadable,
}

fn read_revert_state(enforce_max_age: bool) -> RevertRead {
    let Ok(p) = config::revert_path() else {
        return RevertRead::Missing;
    };
    match std::fs::symlink_metadata(&p) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return RevertRead::Missing,
        Err(_) => return RevertRead::Unreadable,
    }
    if enforce_max_age {
        if let Ok(meta) = std::fs::metadata(&p) {
            if let Ok(modified) = meta.modified() {
                if modified.elapsed().is_ok_and(|age| age > REVERT_MAX_AGE) {
                    return RevertRead::Expired;
                }
            }
        }
    }
    let Ok(bytes) = std::fs::read(&p) else {
        return RevertRead::Unreadable;
    };
    let Some(rf) = config::parse_revert_bytes(&bytes) else {
        return RevertRead::Unreadable;
    };
    if rf.pid != 0 && rf.pid != std::process::id() && pid_is_alive(rf.pid) {
        return RevertRead::OwnedByOther(rf.pid);
    }
    RevertRead::Valid(rf)
}

pub fn has_valid_revert() -> bool {
    matches!(read_revert_state(false), RevertRead::Valid(_))
}

#[derive(Clone, Copy)]
struct ScalingRestoreOutcome {
    restarted_adapter: bool,
    complete: bool,
}

fn finish_scaling_restore(
    sh: &SharedRef,
    restarted_adapter: bool,
    scaling_config_restored: bool,
    display_scaling_restored: bool,
) -> ScalingRestoreOutcome {
    let config_restored = if scaling_config_restored || !restarted_adapter {
        scaling_config_restored
    } else {
        match crate::nvapi::restore_scaling_config() {
            Ok(true) => {
                log(
                    sh,
                    "restored NVIDIA Display/GPU scaling selection from the pre-Surround snapshot",
                );
                true
            }
            Ok(false) => false,
            Err(e) => {
                log(
                    sh,
                    format!("could not restore NVIDIA Display/GPU scaling selection: {e:#}"),
                );
                false
            }
        }
    };
    ScalingRestoreOutcome {
        restarted_adapter,
        complete: display_scaling_restored && config_restored,
    }
}

fn restore_display_scaling_once() -> anyhow::Result<bool> {
    crate::nvapi::restore_display_scaling()?.ok_or_else(|| {
        anyhow::anyhow!("the NVIDIA driver does not expose a display scaling setter")
    })
}

fn restore_nvapi_scaling_config(sh: &SharedRef) -> (bool, bool) {
    match crate::nvapi::restore_scaling_config() {
        Ok(true) => {
            log(
                sh,
                "restored NVIDIA Display/GPU scaling selection from the pre-Surround snapshot",
            );
            (true, true)
        }
        Ok(false) => (false, true),
        Err(e) => {
            log(
                sh,
                format!("could not restore NVIDIA Display/GPU scaling selection: {e:#}"),
            );
            (false, false)
        }
    }
}

fn restore_nvapi_display_scaling(
    sh: &SharedRef,
    restarted_adapter: bool,
    scaling_config_restored: bool,
) -> ScalingRestoreOutcome {
    let mut last_err = None;
    for attempt in 0..5 {
        match restore_display_scaling_once() {
            Ok(true) => {
                log(sh, "restored NVIDIA display scaling mode");
                return finish_scaling_restore(
                    sh,
                    restarted_adapter,
                    scaling_config_restored,
                    true,
                );
            }
            Ok(false) => {
                return finish_scaling_restore(sh, restarted_adapter, scaling_config_restored, true)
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
        return finish_scaling_restore(sh, restarted_adapter, scaling_config_restored, false);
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
        return finish_scaling_restore(sh, true, scaling_config_restored, false);
    }
    if !sys::is_elevated() {
        log(
            sh,
            "scaling stuck on GPU; run elevated so Sim Display can restart the display adapter",
        );
        return finish_scaling_restore(sh, false, scaling_config_restored, false);
    }
    let expected_monitors = display::enumerate().map(|v| v.len()).unwrap_or(1).max(1);
    log(
        sh,
        "restarting display adapter to clear stuck GPU scaling ...",
    );
    if let Err(e) = crate::edid::restart_nvidia_display_adapters() {
        log(sh, format!("display adapter restart failed: {e:#}"));
        return finish_scaling_restore(sh, false, scaling_config_restored, false);
    }
    // Wait for displays to return and stabilize before touching scaling again.
    if !display::wait_for_active_monitor_count(expected_monitors, Duration::from_secs(15)) {
        log(
            sh,
            "timed out waiting for displays to stabilize after adapter restart; retrying scaling restore",
        );
    }
    for attempt in 0..4 {
        match restore_display_scaling_once() {
            Ok(true) => {
                log(
                    sh,
                    "restored NVIDIA display scaling mode (after adapter restart)",
                );
                return finish_scaling_restore(sh, true, scaling_config_restored, true);
            }
            Ok(false) => return finish_scaling_restore(sh, true, scaling_config_restored, true),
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
    finish_scaling_restore(sh, true, scaling_config_restored, false)
}

/// Restores NVIDIA display scaling mode and reports adapter restart and completion separately.
fn restore_nvapi_scaling(sh: &SharedRef) -> ScalingRestoreOutcome {
    let (restarted_adapter, scaling_config_restored) = restore_nvapi_scaling_config(sh);
    restore_nvapi_display_scaling(sh, restarted_adapter, scaling_config_restored)
}

/// Restore the layout saved before the last switch (turns monitors back on first if needed).
pub(crate) fn revert_with_hook(sh: &SharedRef, post_exit: Option<&str>) {
    revert(sh);
    run_hook_command(sh, "post-exit", post_exit);
}

pub fn revert(sh: &SharedRef) {
    let gen = bump_restore_generation();
    let mut exited_surround = false;
    match crate::nvapi::disable_surround() {
        Ok(true) => {
            log(sh, "exiting NVIDIA Surround...");
            if let Err(e) = crate::nvapi::wait_until_surround_inactive(Duration::from_secs(10)) {
                log(
                    sh,
                    format!(
                        "could not confirm NVIDIA Surround is inactive; keeping recovery state: {e:#}"
                    ),
                );
                return;
            }
            exited_surround = true;
            log(sh, "NVIDIA Surround disabled");
        }
        Ok(false) => {}
        Err(e) => {
            if crate::nvapi::is_surround_active() {
                log(
                    sh,
                    format!("could not exit NVIDIA Surround; keeping recovery state: {e:#}"),
                );
                return;
            }
        }
    }
    let should_restore_scaling = exited_surround || crate::nvapi::has_scaling_config_snapshot();
    let Ok(path) = config::revert_path() else {
        if should_restore_scaling {
            let _ = restore_nvapi_scaling(sh);
        }
        return;
    };
    match read_revert_state(false) {
        RevertRead::Valid(rf) => {
            log(sh, "restoring previous layout...");
            let (restarted_adapter, scaling_config_restored) = if should_restore_scaling {
                restore_nvapi_scaling_config(sh)
            } else {
                (false, true)
            };
            let mut apply_res = display::apply_best_effort(&rf.profile);
            if let Err(e) = &apply_res {
                log(sh, format!("restore failed: {e:#} (revert.json kept)"));
            }
            let scaling_outcome = if should_restore_scaling {
                restore_nvapi_display_scaling(sh, restarted_adapter, scaling_config_restored)
            } else {
                ScalingRestoreOutcome {
                    restarted_adapter: false,
                    complete: true,
                }
            };
            if scaling_outcome.restarted_adapter && !restarted_adapter {
                apply_res = display::apply_best_effort(&rf.profile);
                if let Err(e) = &apply_res {
                    log(
                        sh,
                        format!("re-applying layout after adapter restart failed: {e:#}"),
                    );
                }
            }
            if apply_res.is_ok() {
                if !rf.windows.is_empty() {
                    if should_restore_scaling {
                        // Give Explorer/DWM a moment to relocate the taskbar back to the
                        // primary display, then restore windows twice to beat late WM_DISPLAYCHANGE clamping.
                        let settle_ms = if scaling_outcome.restarted_adapter {
                            600
                        } else {
                            400
                        };
                        let followup_ms = if scaling_outcome.restarted_adapter {
                            1600
                        } else {
                            1000
                        };
                        let saved_windows = rf.windows;
                        thread::spawn(move || {
                            thread::sleep(Duration::from_millis(settle_ms));
                            if RESTORE_GENERATION.load(Ordering::Acquire) == gen {
                                let _ = win_placement::restore_all(&saved_windows);
                            }
                            thread::sleep(Duration::from_millis(followup_ms));
                            if RESTORE_GENERATION.load(Ordering::Acquire) == gen {
                                let _ = win_placement::restore_all(&saved_windows);
                            }
                        });
                    } else {
                        let _ = win_placement::restore_all(&rf.windows);
                    }
                }
                if scaling_outcome.complete {
                    log(sh, "previous layout restored");
                    match std::fs::remove_file(&path) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => log(sh, format!("could not remove recovery file: {e:#}")),
                    }
                } else {
                    log(
                        sh,
                        "previous layout restored, but NVIDIA scaling recovery is incomplete; recovery state retained",
                    );
                }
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
        }
        RevertRead::Expired | RevertRead::Missing => {
            if should_restore_scaling {
                let _ = restore_nvapi_scaling(sh);
            }
        }
        RevertRead::Unreadable => {
            log(sh, "revert.json unreadable");
            if should_restore_scaling {
                let _ = restore_nvapi_scaling(sh);
            }
        }
    }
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
        let mut cmd_args = vec!["/C", program.as_str()];
        cmd_args.extend(arg_refs);
        sys::spawn_de_elevated("cmd.exe", &cmd_args, None, wait_timeout)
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

fn save_revert_detailed(sh: &SharedRef) -> SaveRevertResult {
    let p = match config::revert_path() {
        Ok(p) => p,
        Err(e) => {
            log(sh, format!("could not locate recovery file: {e:#}"));
            return SaveRevertResult::Failed;
        }
    };
    match read_revert_state(false) {
        RevertRead::Valid(_) => return SaveRevertResult::AlreadyPresent,
        RevertRead::OwnedByOther(pid) => {
            log(
                sh,
                format!(
                    "existing revert.json is owned by running process {pid}; refusing to change the display layout"
                ),
            );
            return SaveRevertResult::Failed;
        }
        RevertRead::Unreadable => {
            log(
                sh,
                "existing revert.json is unreadable; refusing to change the display layout",
            );
            return SaveRevertResult::Failed;
        }
        RevertRead::Expired | RevertRead::Missing => {}
    }
    match display::capture() {
        Ok(m) => {
            let prev = Profile {
                name: "previous".into(),
                monitors: m,
                confirmed: true,
            };
            let windows = win_placement::capture_all();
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

fn save_revert(sh: &SharedRef) -> bool {
    !matches!(save_revert_detailed(sh), SaveRevertResult::Failed)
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

fn config_file_sig() -> Option<(SystemTime, u64)> {
    config::config_path()
        .ok()
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| Some((m.modified().ok()?, m.len())))
}

const CFG_MTIME_CHECK_INTERVAL: Duration = Duration::from_secs(30);

struct Engine {
    sh: SharedRef,
    cfg: Arc<Config>,
    enabled_rule_exes: Vec<(usize, Vec<u16>)>,
    observed_cfg_rev: u64,
    active: Option<Active>,
    auto: Option<AutoIso>,
    cand: Option<Cand>,
    pending: Option<Pending>,
    launching_rules: Vec<String>,
    pending_confirm: Option<(String, Instant)>,
    names: HashMap<u32, (String, Instant)>,
    initial_fg_checked: bool,
    fg_recheck_until: Option<Instant>,
    last_fg_recheck: Option<Instant>,
    last_scan: Option<Instant>,
    last_fg: Instant,
    last_mtime_check: Instant,
    retry_after: Option<Instant>,
    last_cfg_sig: Option<(SystemTime, u64)>,
    pending_cfg_sig: Option<(SystemTime, u64, Instant)>,
    observed_saved_rev: u64,
}

fn build_enabled_rule_exes(cfg: &Config) -> Vec<(usize, Vec<u16>)> {
    cfg.rules
        .iter()
        .enumerate()
        .filter(|(_, r)| r.enabled && !r.exe.trim().is_empty())
        .map(|(i, r)| (i, encode_lower_utf16(r.exe.trim())))
        .collect()
}

fn should_scan_processes(cfg: &Config, tracked_work: bool) -> bool {
    cfg.watcher_enabled
        && (tracked_work || cfg.fullscreen.enabled || cfg.rules.iter().any(|rule| rule.enabled))
}

fn should_poll_focus(
    cfg: &Config,
    active_rule_restores_on_alt_tab: Option<bool>,
    pending: bool,
    auto_active: bool,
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
    cfg.fullscreen.enabled
}

fn focus_poll_interval(
    cfg: &Config,
    active_rule_restores_on_alt_tab: Option<bool>,
    pending: bool,
    auto_active: bool,
) -> Option<Duration> {
    if !should_poll_focus(cfg, active_rule_restores_on_alt_tab, pending, auto_active) {
        return None;
    }

    // When the Windows foreground event hook is active, active countdowns compute exact deadlines.
    // Keep a light poll only while waiting for an already-focused window to enter fullscreen.
    if FG_HOOK_ACTIVE.load(Ordering::Relaxed) {
        if cfg.fullscreen.enabled
            && active_rule_restores_on_alt_tab.is_none()
            && !pending
            && !auto_active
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

fn effective_process_interval(
    cfg: &Config,
    has_enabled_rules: bool,
    active_handled_by_watcher: bool,
    auto_handled_by_watcher: bool,
    pending: bool,
    auto_active: bool,
    active_present: bool,
) -> Option<Duration> {
    if active_present && active_handled_by_watcher && !pending {
        return Some(MAX_ENGINE_WAIT);
    }
    if auto_active && auto_handled_by_watcher && !pending && !has_enabled_rules {
        return Some(MAX_ENGINE_WAIT);
    }
    if !active_present && !pending && !auto_active && !has_enabled_rules {
        // Pure fullscreen automation mode: no process snapshots needed while idle.
        return None;
    }
    let mut process_interval = Duration::from_millis(cfg.poll_ms.max(250));
    if !active_present && !pending && !auto_active && FG_HOOK_ACTIVE.load(Ordering::Relaxed) {
        process_interval = process_interval.max(IDLE_SCAN_INTERVAL);
    }
    Some(process_interval)
}

impl Engine {
    fn new(sh: SharedRef) -> Self {
        let _ = ENGINE_SHARED.set(Arc::clone(&sh));
        let (cfg, saved_rev, wake_rev) = {
            let g = lock(&sh);
            (Arc::clone(&g.cfg), g.config_saved_revision, g.wake_revision)
        };
        let enabled_rule_exes = build_enabled_rule_exes(&cfg);
        let now = Instant::now();
        Engine {
            sh,
            cfg,
            enabled_rule_exes,
            observed_cfg_rev: wake_rev,
            active: None,
            auto: None,
            cand: None,
            pending: None,
            launching_rules: Vec::new(),
            pending_confirm: None,
            names: HashMap::with_capacity(64),
            initial_fg_checked: false,
            fg_recheck_until: None,
            last_fg_recheck: None,
            last_scan: None,
            last_fg: now,
            last_mtime_check: now,
            retry_after: None,
            last_cfg_sig: config_file_sig(),
            pending_cfg_sig: None,
            observed_saved_rev: saved_rev,
        }
    }

    fn exe_for_pid(&mut self, pid: u32) -> Option<String> {
        const PID_CACHE_TTL: Duration = Duration::from_secs(5);
        if let Some((name, cached_at)) = self.names.get(&pid) {
            if cached_at.elapsed() < PID_CACHE_TTL {
                return Some(name.clone());
            }
        }
        let n = sys::process_exe_name(pid)?;
        if self.names.len() >= 64 {
            self.names.retain(|_, (_, t)| t.elapsed() < PID_CACHE_TTL);
            if self.names.len() >= 64 {
                self.names.clear();
            }
        }
        self.names.insert(pid, (n.clone(), Instant::now()));
        Some(n)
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
        if let Some(c) = &self.cand {
            consider(c.since + Duration::from_secs(cfg.fullscreen.delay_s as u64));
        }
        if let Some(au) = &self.auto {
            if cfg.fullscreen.restore_on_alt_tab {
                if let Some(away) = au.away_since {
                    consider(away + alt_tab_delay);
                }
            }
        }
        if let Some(a) = &self.active {
            if a.rule.restore_on_alt_tab && !a.rule.surround_enabled() && !a.manually_reverted {
                if a.entered && !a.focus_state {
                    if a.seen_focus {
                        consider(a.focus_since + alt_tab_delay);
                    } else if let Some(until) = a.launch_grace_until {
                        consider(until);
                    }
                } else if !a.entered && a.focus_state {
                    consider(a.focus_since + alt_tab_delay);
                }
            }
        }
        earliest
    }

    fn reconcile_tracked_rules(&mut self) {
        if !self.cfg.watcher_enabled {
            self.launching_rules.clear();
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
                if window_changed {
                    a.applies = 0;
                    a.last_window_attempt = None;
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
                        self.set_pending_confirm(None);
                        revert(&self.sh);
                    }
                    if !a.manually_reverted
                        && (!a.rule.restore_on_alt_tab
                            || a.rule.surround_enabled()
                            || a.focus_state)
                    {
                        a.entered = self.enter(&a.rule, &cfg.profiles);
                        a.since = Instant::now();
                        a.applies = 0;
                        a.last_window_attempt = None;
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
                    a.entered = self.enter(&a.rule, &cfg.profiles);
                    a.since = Instant::now();
                    a.applies = 0;
                    a.last_window_attempt = None;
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
                    self.set_pending_confirm(None);
                    revert(&self.sh);
                }
                set_status(&self.sh, "idle");
            }
        }
        if let Some(p) = &self.pending {
            let still_exists = self.cfg.rules.iter().any(|r| same_rule(r, &p.rule));
            if !still_exists {
                if let Some(removed) = self.pending.take() {
                    log(
                        &self.sh,
                        format!("pending rule for {} was removed", removed.rule.exe),
                    );
                    if removed.rule.wants_revert() && self.active.is_none() {
                        self.set_pending_confirm(None);
                        revert(&self.sh);
                    }
                    if self.active.is_none() {
                        set_status(&self.sh, "idle");
                    }
                }
            }
        }
    }

    fn refresh_cached_cfg(&mut self) {
        let old_hotkey = self.cfg.restore_hotkey.clone();
        let mut cfg_updated = false;
        let saved_rev = {
            let g = lock(&self.sh);
            self.observed_cfg_rev = g.wake_revision;
            if g.config_saved_revision != self.observed_saved_rev {
                self.cfg = Arc::clone(&g.cfg);
                self.enabled_rule_exes = build_enabled_rule_exes(&self.cfg);
                self.initial_fg_checked = false;
                cfg_updated = true;
            }
            g.config_saved_revision
        };
        if saved_rev != self.observed_saved_rev {
            self.observed_saved_rev = saved_rev;
            self.last_cfg_sig = config_file_sig();
            self.pending_cfg_sig = None;
            self.last_mtime_check = Instant::now();
            if cfg_updated {
                if old_hotkey != self.cfg.restore_hotkey {
                    crate::tray::reload_hotkey();
                }
                self.reconcile_tracked_rules();
            }
            return;
        }
        let sync_requested = CONFIG_SYNC_REQUESTED.swap(false, Ordering::AcqRel);
        if sync_requested {
            self.last_cfg_sig = None;
            self.pending_cfg_sig = None;
        }
        if !sync_requested
            && self.pending_cfg_sig.is_none()
            && self.last_mtime_check.elapsed() < CFG_MTIME_CHECK_INTERVAL
        {
            return;
        }
        self.last_mtime_check = Instant::now();
        let Some(current_sig) = config_file_sig() else {
            if self
                .pending_cfg_sig
                .is_some_and(|(_, _, since)| since.elapsed() >= Duration::from_secs(5))
            {
                self.pending_cfg_sig = None;
            }
            return;
        };
        if Some(current_sig) == self.last_cfg_sig {
            self.pending_cfg_sig = None;
            return;
        }
        match self.pending_cfg_sig {
            Some((mtime, len, since)) if (mtime, len) == current_sig => {
                if !sync_requested && since.elapsed() < CFG_RELOAD_DEBOUNCE {
                    return;
                }
            }
            _ => {
                if !sync_requested {
                    self.pending_cfg_sig = Some((current_sig.0, current_sig.1, Instant::now()));
                    return;
                }
            }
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
        self.last_cfg_sig = Some(current_sig);
        self.pending_cfg_sig = None;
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
        self.cfg = arc_reloaded;
        self.enabled_rule_exes = build_enabled_rule_exes(&self.cfg);
        self.observed_cfg_rev = g.wake_revision;
        self.observed_saved_rev = g.config_saved_revision;
        self.initial_fg_checked = false;
        drop(g);
        if old_hotkey != self.cfg.restore_hotkey {
            crate::tray::reload_hotkey();
        }
        self.reconcile_tracked_rules();
        log(&self.sh, "reloaded config.json after external change");
    }

    fn set_pending_confirm(&mut self, value: Option<(String, Instant)>) {
        self.pending_confirm = value.clone();
        lock(&self.sh).pending_confirm = value;
    }

    /// Switch to the game layout: save the current one, apply the profile, HDR, and monitor isolation.
    fn enter(&mut self, rule: &Rule, profiles: &BTreeMap<String, Profile>) -> bool {
        let sh = self.sh.clone();
        let created_revert = if rule.wants_revert() {
            match save_revert_detailed(&sh) {
                SaveRevertResult::Created => true,
                SaveRevertResult::AlreadyPresent => false,
                SaveRevertResult::Failed => return false,
            }
        } else {
            false
        };
        self.set_pending_confirm(None);
        let mut unconfirmed = false;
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
                if let Err(e) = display::set_hdr_for_all(want_hdr) {
                    log(&sh, format!("could not set HDR state: {e:#}"));
                }
            }
            return true;
        }
        if !rule.profile.is_empty() {
            match profiles.get(&rule.profile) {
                Some(p) => match display::apply(p) {
                    Ok(true) => {
                        bump_restore_generation();
                        layout_changed = true;
                        unconfirmed = !p.confirmed;
                        log(&sh, format!("applied '{}'", rule.profile));
                    }
                    Ok(false) => log(&sh, format!("'{}' was already active", rule.profile)),
                    Err(e) => {
                        if created_revert {
                            remove_revert_file();
                        }
                        log(&sh, format!("apply failed: {e:#}"));
                        return false;
                    }
                },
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
            match display::set_hdr_for_all(want_hdr) {
                Ok(_) => layout_changed = true,
                Err(e) => log(&sh, format!("could not set HDR state: {e:#}")),
            }
        }
        if rule.isolate {
            if !isolate_keep(&sh, rule.keep_monitor.clone()) {
                if rule.wants_revert() {
                    self.set_pending_confirm(None);
                    revert(&sh);
                }
                return false;
            }
            bump_restore_generation();
            layout_changed = true;
        }
        if created_revert && !layout_changed {
            remove_revert_file();
        }
        if unconfirmed {
            self.set_pending_confirm(Some((
                rule.profile.clone(),
                Instant::now() + PROFILE_CONFIRM_TIMEOUT,
            )));
            log(
                &sh,
                "profile unconfirmed - reverting in 15 s unless confirmed",
            );
        }
        true
    }

    fn leave_auto(&mut self) {
        self.set_pending_confirm(None);
        revert(&self.sh);
        self.auto = None;
        self.cand = None;
        set_status(&self.sh, "idle");
    }

    fn clear_tracked_on_watcher_disabled(&mut self) {
        let should_revert = self
            .active
            .as_ref()
            .is_some_and(|a| a.entered && a.rule.wants_revert())
            || self.auto.is_some()
            || self.pending.as_ref().is_some_and(|p| p.rule.wants_revert());
        self.active = None;
        self.auto = None;
        self.cand = None;
        self.pending = None;
        self.launching_rules.clear();
        self.fg_recheck_until = None;
        self.last_fg_recheck = None;
        if should_revert {
            self.set_pending_confirm(None);
            revert(&self.sh);
        }
        set_status(&self.sh, "idle");
    }

    fn recover(&mut self) {
        match read_revert_state(true) {
            RevertRead::Expired => {
                remove_revert_file();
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
                            self.set_pending_confirm(None);
                            revert(&self.sh);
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
            RevertRead::OwnedByOther(_) | RevertRead::Missing | RevertRead::Unreadable => {}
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
                self.set_pending_confirm(None);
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
            self.leave_auto();
        }
        self.cand = None;
        log(
            &sh,
            format!("launching {}: switching displays first", rule.exe),
        );
        if !self.enter(&rule, &cfg.profiles) {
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
                    self.set_pending_confirm(None);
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
                    let had_unconfirmed = self.pending_confirm.is_some();
                    let created_revert = if !p.confirmed && !has_valid_revert() {
                        matches!(save_revert_detailed(&sh), SaveRevertResult::Created)
                    } else {
                        false
                    };
                    log(&sh, format!("applying '{name}'..."));
                    match display::apply(p) {
                        Ok(true) => {
                            bump_restore_generation();
                            log(&sh, format!("applied '{name}'"));
                            if !p.confirmed {
                                self.set_pending_confirm(Some((
                                    name.clone(),
                                    Instant::now() + PROFILE_CONFIRM_TIMEOUT,
                                )));
                                log(
                                    &sh,
                                    "profile unconfirmed - reverting in 15 s unless confirmed",
                                );
                            } else {
                                if had_unconfirmed
                                    && self.active.is_none()
                                    && self.auto.is_none()
                                    && self.pending.is_none()
                                {
                                    remove_revert_file();
                                }
                                self.set_pending_confirm(None);
                            }
                        }
                        Ok(false) => {
                            if created_revert {
                                remove_revert_file();
                            }
                            if p.confirmed {
                                if had_unconfirmed
                                    && self.active.is_none()
                                    && self.auto.is_none()
                                    && self.pending.is_none()
                                {
                                    remove_revert_file();
                                }
                                self.set_pending_confirm(None);
                            }
                            log(&sh, format!("'{name}' was already active"));
                        }
                        Err(e) => {
                            if created_revert {
                                remove_revert_file();
                            }
                            log(&sh, format!("apply failed: {e:#}"));
                        }
                    }
                }
                None => log(&sh, format!("no profile '{name}'")),
            },
            Cmd::ConfirmProfile(name) => {
                let mut candidate_cfg = (*self.cfg).clone();
                let Some(p) = candidate_cfg.profiles.get_mut(&name) else {
                    log(&sh, format!("no profile '{name}'"));
                    return;
                };
                p.confirmed = true;
                if let Err(e) = config::save(&candidate_cfg) {
                    log(&sh, format!("could not save confirmed profile: {e:#}"));
                    return;
                }
                let arc_cfg = Arc::new(candidate_cfg);
                {
                    let mut g = lock(&sh);
                    g.cfg = Arc::clone(&arc_cfg);
                    g.config_saved_revision = g.config_saved_revision.wrapping_add(1);
                    self.observed_saved_rev = g.config_saved_revision;
                    self.observed_cfg_rev = g.wake_revision;
                }
                self.cfg = arc_cfg;
                self.last_cfg_sig = config_file_sig();
                if self
                    .pending_confirm
                    .as_ref()
                    .is_some_and(|(prof, _)| prof == &name)
                {
                    self.set_pending_confirm(None);
                }
                if self.active.is_none() && self.auto.is_none() && self.pending.is_none() {
                    remove_revert_file();
                }
                log(&sh, format!("confirmed '{name}'"));
            }
            Cmd::Revert => {
                self.set_pending_confirm(None);
                if has_valid_revert()
                    || crate::nvapi::is_surround_active()
                    || crate::nvapi::has_scaling_config_snapshot()
                {
                    revert(&sh);
                } else {
                    log(&sh, "no saved layout - switching all monitors on");
                    match display::enable_all() {
                        Ok(()) => log(&sh, "all monitors on"),
                        Err(e) => log(&sh, format!("failed: {e:#}")),
                    }
                }
                self.auto = None;
                self.cand = None;
                self.retry_after = Some(Instant::now() + Duration::from_secs(30));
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
                } else {
                    set_status(&sh, "idle");
                }
            }
            Cmd::Isolate(keep) => {
                if matches!(display::enumerate(), Ok(ref m) if m.len() <= 1) {
                    log(&sh, "only one monitor is active");
                    return;
                }
                let created = save_revert_detailed(&sh);
                if matches!(created, SaveRevertResult::Failed) {
                    return;
                }
                if !isolate_keep(&sh, keep) {
                    if matches!(created, SaveRevertResult::Created) {
                        remove_revert_file();
                    }
                } else {
                    self.set_pending_confirm(None);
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
                match processes() {
                    Ok(processes)
                        if processes.iter().any(|(pid, n)| {
                            sys::process_matches_rule(
                                *pid,
                                n,
                                &rule.exe,
                                rule.exe_path.as_deref(),
                                None,
                            )
                        }) =>
                    {
                        return log(&sh, format!("{} is already running", rule.exe));
                    }
                    Ok(_) => {}
                    Err(e) => {
                        return log(
                            &sh,
                            format!("could not check whether {} is running: {e:#}", rule.exe),
                        );
                    }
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
                match processes() {
                    Ok(processes)
                        if processes.iter().any(|(pid, n)| {
                            sys::process_matches_rule(
                                *pid,
                                n,
                                &rule.exe,
                                rule.exe_path.as_deref(),
                                None,
                            )
                        }) =>
                    {
                        return log(&sh, format!("{} is already running", rule.exe));
                    }
                    Ok(_) => {}
                    Err(e) => {
                        return log(
                            &sh,
                            format!("could not check whether {} is running: {e:#}", rule.exe),
                        );
                    }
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
                let created = save_revert_detailed(&sh);
                if matches!(created, SaveRevertResult::Failed) {
                    return;
                }
                self.auto = None;
                self.cand = None;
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
                        self.set_pending_confirm(None);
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
                self.set_pending_confirm(None);
                revert(&sh);
                self.auto = None;
                self.cand = None;
                self.retry_after = Some(Instant::now() + Duration::from_secs(30));
                if let Some(pending) = &mut self.pending {
                    pending.manually_reverted = true;
                }
                if let Some(a) = &mut self.active {
                    a.entered = false;
                    a.manually_reverted = true;
                    a.launch_grace_until = None;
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
        if self.auto.is_some() {
            self.leave_auto();
        }
        self.cand = None;
        self.fg_recheck_until = None;
        self.last_fg_recheck = None;

        let pending_manual_revert = self
            .pending
            .as_ref()
            .filter(|pending| same_rule(&pending.rule, r))
            .map(|pending| pending.manually_reverted);
        let launched_by_us = pending_manual_revert.is_some();
        if launched_by_us {
            self.pending = None;
        }
        let manually_reverted = pending_manual_revert.unwrap_or(false);
        let mut entered = launched_by_us && !manually_reverted;
        if !entered && !manually_reverted && (!r.restore_on_alt_tab || r.surround_enabled()) {
            entered = self.enter(r, &cfg.profiles);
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
        let exit_watcher = proc_handle
            .as_ref()
            .and_then(|p| ProcessExitWatcher::spawn(p.handle, sh.clone()));
        self.initial_fg_checked = false;
        self.active = Some(Active {
            exe: r.exe.clone(),
            exe_utf16_lower: encode_lower_utf16(r.exe.trim()),
            pid,
            proc_handle,
            exit_watcher,
            rule: r.clone(),
            since: Instant::now(),
            applies: 0,
            last_window_attempt: None,
            entered,
            manually_reverted,
            window_rule_failed: false,
            seen_focus: false,
            focus_state: false,
            focus_since: Instant::now(),
            launch_grace_until,
        });
    }

    /// Instant foreground rule detection on EVENT_SYSTEM_FOREGROUND (0ms latency without full process scan).
    fn check_foreground_rule(&mut self, cfg: &Config) -> bool {
        if self.active.is_some() || (self.enabled_rule_exes.is_empty() && self.pending.is_none()) {
            return false;
        }
        let Some((_, fpid)) = focus::foreground() else {
            return false;
        };
        if fpid == 0 || fpid == std::process::id() {
            return false;
        }
        let Some(exe) = self.exe_for_pid(fpid) else {
            return false;
        };
        if let Some(p) = self.pending.clone() {
            if sys::process_matches_rule(
                fpid,
                &exe,
                &p.rule.exe,
                p.rule.exe_path.as_deref(),
                p.rule.window_title.as_deref(),
            ) {
                self.start(&p.rule, fpid, cfg);
                return true;
            }
        }
        let matched = cfg.rules.iter().find(|r| {
            r.enabled
                && sys::process_matches_rule(
                    fpid,
                    &exe,
                    &r.exe,
                    r.exe_path.as_deref(),
                    r.window_title.as_deref(),
                )
        });
        if let Some(rule) = matched.cloned() {
            self.start(&rule, fpid, cfg);
            return true;
        }
        // If the exe matches an enabled rule (or pending rule) that filters by window_title,
        // re-check briefly in case the title is populated after EVENT_SYSTEM_FOREGROUND.
        let exe_has_title_rule = cfg.rules.iter().any(|r| {
            r.enabled && r.window_title.is_some() && r.exe.trim().eq_ignore_ascii_case(exe.trim())
        }) || self.pending.as_ref().is_some_and(|p| {
            p.rule.window_title.is_some() && p.rule.exe.trim().eq_ignore_ascii_case(exe.trim())
        });
        if exe_has_title_rule && self.fg_recheck_until.is_none() {
            let now = Instant::now();
            self.fg_recheck_until = Some(now + TITLE_RECHECK_WINDOW);
            self.last_fg_recheck = Some(now);
        }
        false
    }

    /// Zero-allocation process detection: start/stop detection, window rule + enforce_for_s.
    fn scan(&mut self, cfg: &Config) {
        let sh = self.sh.clone();

        if let Some(p) = &self.pending {
            if p.since.elapsed() > Duration::from_secs(cfg.launch_timeout_s) {
                let wants = p.rule.wants_revert();
                log(&sh, format!("{} did not start in time", p.rule.exe));
                self.pending = None;
                if wants && self.active.is_none() {
                    self.set_pending_confirm(None);
                    revert(&sh);
                }
                if self.active.is_none() {
                    set_status(&sh, "idle");
                }
            }
        }

        if let Some(mut a) = self.active.take() {
            let watcher_signaled = a
                .exit_watcher
                .as_ref()
                .is_some_and(ProcessExitWatcher::has_exited);
            let same_instance_alive = !watcher_signaled
                && a.proc_handle.as_ref().map_or_else(
                    || pid_is_alive_with_exe(a.pid, Some(&a.exe_utf16_lower)),
                    OwnedProcess::is_alive,
                );
            if !same_instance_alive {
                let replacement = find_pids_for_exe_utf16(&a.exe_utf16_lower, a.pid)
                    .ok()
                    .and_then(|pids| {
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
                    a.exit_watcher = a
                        .proc_handle
                        .as_ref()
                        .and_then(|p| ProcessExitWatcher::spawn(p.handle, sh.clone()));
                    a.since = Instant::now();
                    a.applies = 0;
                    a.window_rule_failed = false;
                    a.last_window_attempt = None;
                    self.active = Some(a);
                    return;
                }
                log(&sh, format!("{} exited", a.exe));
                if a.entered && a.rule.wants_revert() {
                    self.set_pending_confirm(None);
                    revert_with_hook(&sh, a.rule.post_exit.as_deref());
                } else {
                    run_hook_command(&sh, "post-exit", a.rule.post_exit.as_deref());
                }
                set_status(&sh, "idle");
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
                        && a.last_window_attempt
                            .is_none_or(|t| t.elapsed() >= Duration::from_millis(1500));
                    let enforcing =
                        enforce_check_due && !window::is_window_positioned(a.pid, &a.rule);
                    if enforce_check_due && !enforcing {
                        a.last_window_attempt = Some(Instant::now());
                    }
                    let initial_due = a.applies < 2
                        && ready
                        && a.last_window_attempt
                            .is_none_or(|t| t.elapsed() >= Duration::from_secs(3));
                    if initial_due || enforcing {
                        a.last_window_attempt = Some(Instant::now());
                        let mut candidate_pids = vec![a.pid];
                        if let Ok(other_pids) = find_pids_for_exe_utf16(&a.exe_utf16_lower, a.pid) {
                            for pid in other_pids {
                                if sys::process_matches_rule(
                                    pid,
                                    &a.exe,
                                    &a.exe,
                                    a.rule.exe_path.as_deref(),
                                    a.rule.window_title.as_deref(),
                                ) {
                                    candidate_pids.push(pid);
                                }
                            }
                        }
                        let mut applied_pid = None;
                        let mut apply_err = None;
                        for pid in candidate_pids {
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
                        if let Some(pid) = applied_pid {
                            if pid != a.pid {
                                a.proc_handle = OwnedProcess::open(pid);
                                a.exit_watcher = a
                                    .proc_handle
                                    .as_ref()
                                    .and_then(|p| ProcessExitWatcher::spawn(p.handle, sh.clone()));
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
            let watcher_signaled = au
                .exit_watcher
                .as_ref()
                .is_some_and(ProcessExitWatcher::has_exited);
            let same_instance_alive = !watcher_signaled
                && au.proc_handle.as_ref().map_or_else(
                    || pid_is_alive_with_exe(au.pid, Some(&au.exe_utf16_lower)),
                    OwnedProcess::is_alive,
                );
            if !same_instance_alive {
                let replacement = find_pids_for_exe_utf16(&au.exe_utf16_lower, au.pid)
                    .ok()
                    .and_then(|pids| {
                        pids.into_iter()
                            .find(|&pid| window::capture_window_rect(pid).is_some())
                    });
                if let Some(new_pid) = replacement {
                    au.pid = new_pid;
                    au.proc_handle = OwnedProcess::open(new_pid);
                    au.exit_watcher = au
                        .proc_handle
                        .as_ref()
                        .and_then(|p| ProcessExitWatcher::spawn(p.handle, sh.clone()));
                    self.auto = Some(au);
                } else {
                    log(&sh, "fullscreen game closed");
                    self.leave_auto();
                }
            } else {
                self.auto = Some(au);
            }
        }

        if let Some(p) = self.pending.clone() {
            match find_process_for_rule(&p.rule) {
                Ok(Some(pid)) => {
                    self.start(&p.rule, pid, cfg);
                    return;
                }
                Ok(None) => {}
                Err(e) => log(&sh, format!("process list failed: {e:#}")),
            }
        }

        if self.enabled_rule_exes.is_empty() {
            return;
        }
        match find_matching_rule_in_snapshot(&cfg.rules, &self.enabled_rule_exes) {
            Ok(Some((rule_idx, pid))) => {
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
    fn fg_tick(&mut self, cfg: &Config) {
        let sh = self.sh.clone();
        let fg = focus::foreground();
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
                        self.active = Some(a);
                        return;
                    }
                    if same_exe {
                        if fpid != a.pid {
                            a.proc_handle = OwnedProcess::open(fpid);
                            a.exit_watcher = a
                                .proc_handle
                                .as_ref()
                                .and_then(|p| ProcessExitWatcher::spawn(p.handle, sh.clone()));
                        }
                        a.pid = fpid;
                        a.seen_focus = true;
                        a.launch_grace_until = None;
                    }
                    if same_exe != a.focus_state {
                        a.focus_state = same_exe;
                        a.focus_since = now;
                    }
                    match active_focus_action(&a, same_exe, a.focus_since.elapsed() >= delay, now) {
                        Some(ActiveFocusAction::Restore) => {
                            let reason = if a.seen_focus {
                                format!("{} lost focus - restoring layout", a.exe)
                            } else {
                                format!(
                                    "{} did not take foreground focus - restoring layout",
                                    a.exe
                                )
                            };
                            log(&sh, reason);
                            revert_needed = true;
                            a.entered = false;
                            a.launch_grace_until = None;
                            set_status(&sh, format!("{} in background", a.exe));
                        }
                        Some(ActiveFocusAction::Reapply) => {
                            log(
                                &sh,
                                format!("{} has focus again - switching display", a.exe),
                            );
                            if self.enter(&a.rule, &cfg.profiles) {
                                a.entered = true;
                                a.since = Instant::now();
                                a.applies = 0;
                                a.last_window_attempt = None;
                                set_status(&sh, format!("game running: {}", a.exe));
                            } else {
                                a.focus_since = Instant::now() + Duration::from_secs(5);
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
                        let reason = if a.seen_focus {
                            format!("{} lost focus - restoring layout", a.exe)
                        } else {
                            format!("{} did not take foreground focus - restoring layout", a.exe)
                        };
                        log(&sh, reason);
                        revert_needed = true;
                        a.entered = false;
                        a.launch_grace_until = None;
                        set_status(&sh, format!("{} in background", a.exe));
                    }
                }
            }
            if revert_needed {
                self.set_pending_confirm(None);
                revert(&sh);
            }
            self.active = Some(a);
            return;
        }
        if self.pending.is_some() {
            return;
        }

        if !cfg.fullscreen.enabled {
            if self.auto.is_some() {
                self.leave_auto();
            }
            self.cand = None;
            return;
        }

        if let Some(mut au) = self.auto.take() {
            if cfg.fullscreen.restore_on_alt_tab {
                match fg {
                    Some((hwnd, fpid)) => {
                        let same_exe = if fpid == au.pid {
                            true
                        } else {
                            self.exe_for_pid(fpid)
                                .is_some_and(|n| n.eq_ignore_ascii_case(&au.exe))
                        };
                        if !same_exe && self.is_ignored_overlay(cfg, hwnd, fpid) {
                            self.auto = Some(au);
                            return;
                        }
                        if same_exe {
                            if fpid != au.pid {
                                au.proc_handle = OwnedProcess::open(fpid);
                                au.exit_watcher = au
                                    .proc_handle
                                    .as_ref()
                                    .and_then(|p| ProcessExitWatcher::spawn(p.handle, sh.clone()));
                            }
                            au.pid = fpid;
                            au.away_since = None;
                        } else {
                            let since = *au.away_since.get_or_insert_with(Instant::now);
                            if since.elapsed() >= delay {
                                log(&sh, "left the fullscreen game - monitors back on");
                                self.auto = Some(au);
                                self.leave_auto();
                                return;
                            }
                        }
                    }
                    None => {
                        let since = *au.away_since.get_or_insert_with(Instant::now);
                        if since.elapsed() >= delay {
                            log(&sh, "left the fullscreen game - monitors back on");
                            self.auto = Some(au);
                            self.leave_auto();
                            return;
                        }
                    }
                }
            }
            self.auto = Some(au);
            return;
        }

        if matches!(self.retry_after, Some(t) if Instant::now() < t) {
            return;
        }
        let Some((hwnd, pid)) = fg else { return };
        if pid == std::process::id() {
            self.cand = None;
            return;
        }
        let Some(exe) = self.exe_for_pid(pid) else {
            self.cand = None;
            return;
        };
        if !fullscreen_process_allowed(&cfg.fullscreen, pid, &exe) {
            self.cand = None;
            return;
        }
        let Some(gdi) = focus::fullscreen_monitor(hwnd) else {
            self.cand = None;
            return;
        };
        let ready = match &self.cand {
            Some(c) if c.pid == pid && c.gdi == gdi => {
                c.since.elapsed() >= Duration::from_secs(cfg.fullscreen.delay_s as u64)
            }
            _ => {
                self.cand = Some(Cand {
                    pid,
                    exe,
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
    }

    fn engage_auto(&mut self, cfg: &Config, c: Cand) {
        let sh = self.sh.clone();
        match display::enumerate() {
            Ok(monitors) if monitors.len() < 2 => {
                self.retry_after = Some(Instant::now() + Duration::from_secs(10));
                return;
            }
            Ok(_) => {}
            Err(e) => {
                log(
                    &sh,
                    format!("could not enumerate displays for fullscreen automation: {e:#}"),
                );
                self.retry_after = Some(Instant::now() + Duration::from_secs(60));
                return;
            }
        }
        let keep = match cfg.fullscreen.keep.clone() {
            Some(k) => Some(k),
            None => match display::device_for_gdi(&c.gdi) {
                Ok(keep) => keep,
                Err(e) => {
                    log(&sh, format!("could not identify the game display: {e:#}"));
                    self.retry_after = Some(Instant::now() + Duration::from_secs(60));
                    return;
                }
            },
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
        if !save_revert(&sh) {
            self.retry_after = Some(Instant::now() + Duration::from_secs(60));
            return;
        }
        match display::isolate(&keep) {
            Ok(()) => {
                self.set_pending_confirm(None);
                bump_restore_generation();
                set_status(&sh, format!("fullscreen: {}", c.exe));
                let proc_handle = OwnedProcess::open(c.pid);
                let exit_watcher = proc_handle
                    .as_ref()
                    .and_then(|p| ProcessExitWatcher::spawn(p.handle, sh.clone()));
                self.auto = Some(AutoIso {
                    exe_utf16_lower: encode_lower_utf16(&c.exe),
                    exe: c.exe,
                    pid: c.pid,
                    proc_handle,
                    exit_watcher,
                    away_since: None,
                });
            }
            Err(e) => {
                log(&sh, format!("could not switch monitors off: {e:#}"));
                self.set_pending_confirm(None);
                revert(&sh);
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
            if let Some((prof_name, deadline)) = self.pending_confirm.clone() {
                if Instant::now() >= deadline {
                    self.set_pending_confirm(None);
                    if self
                        .cfg
                        .profiles
                        .get(&prof_name)
                        .is_some_and(|p| !p.confirmed)
                    {
                        log(
                            &self.sh,
                            "profile confirmation timed out - reverting layout",
                        );
                        revert(&self.sh);
                        self.auto = None;
                        self.cand = None;
                        if let Some(a) = &mut self.active {
                            a.entered = false;
                            a.launch_grace_until = None;
                            let status = if a.manually_reverted {
                                format!("{} paused", a.exe)
                            } else if a.rule.restore_on_alt_tab {
                                format!("waiting for {} focus", a.exe)
                            } else {
                                format!("{} (profile timed out)", a.exe)
                            };
                            set_status(&self.sh, status);
                        } else if self.pending.is_none() {
                            set_status(&self.sh, "idle");
                        }
                    }
                }
            }
            let observed_revision = self.observed_cfg_rev;
            let tracked_work =
                self.active.is_some() || self.auto.is_some() || self.pending.is_some();
            if !self.cfg.watcher_enabled && tracked_work {
                self.clear_tracked_on_watcher_disabled();
            }
            let tracked_work =
                self.active.is_some() || self.auto.is_some() || self.pending.is_some();
            let cfg = Arc::clone(&self.cfg);
            let confirm_deadline = self.pending_confirm.as_ref().map(|(_, d)| *d);
            let cfg_debounce_deadline = self
                .pending_cfg_sig
                .map(|(_, _, since)| since + CFG_RELOAD_DEBOUNCE);
            let cfg_mtime_deadline = self.last_mtime_check + CFG_MTIME_CHECK_INTERVAL;
            if should_scan_processes(&cfg, tracked_work) {
                let proc_exited = PROCESS_EXIT_PENDING.swap(false, Ordering::AcqRel);
                let fg_woken = FG_EVENT_PENDING.swap(false, Ordering::AcqRel);

                // Instant 0ms foreground rule match on WinEvent without full process scan.
                if fg_woken
                    && self.active.is_none()
                    && (!self.enabled_rule_exes.is_empty() || self.pending.is_some())
                {
                    self.check_foreground_rule(&cfg);
                }

                if let Some(until) = self.fg_recheck_until {
                    let now = Instant::now();
                    if self.active.is_some() || now >= until {
                        self.fg_recheck_until = None;
                        self.last_fg_recheck = None;
                    } else if self
                        .last_fg_recheck
                        .is_none_or(|t| t.elapsed() >= TITLE_RECHECK_INTERVAL)
                    {
                        self.last_fg_recheck = Some(now);
                        if self.check_foreground_rule(&cfg) {
                            self.fg_recheck_until = None;
                            self.last_fg_recheck = None;
                        }
                    }
                }

                let active_handled_by_watcher = self
                    .active
                    .as_ref()
                    .is_some_and(|a| a.exit_watcher.is_some() && !a.needs_window_scan());
                let auto_handled_by_watcher = self
                    .auto
                    .as_ref()
                    .is_some_and(|au| au.exit_watcher.is_some());
                let scan_interval = effective_process_interval(
                    &cfg,
                    !self.enabled_rule_exes.is_empty(),
                    active_handled_by_watcher,
                    auto_handled_by_watcher,
                    self.pending.is_some(),
                    self.auto.is_some(),
                    self.active.is_some(),
                );
                let scan_elapsed = self.last_scan.map(|t| t.elapsed()).unwrap_or_default();
                let window_scan_due = self
                    .active
                    .as_ref()
                    .and_then(Active::next_window_scan_deadline)
                    .is_some_and(|d| Instant::now() >= d);
                let due = proc_exited
                    || window_scan_due
                    || scan_interval.is_some_and(|interval| {
                        self.last_scan.is_none() || scan_elapsed >= interval
                    });
                if due {
                    self.scan(&cfg);
                    self.last_scan = Some(Instant::now());
                }

                let active_rule_restores_on_alt_tab = self.active.as_ref().map(|active| {
                    active.rule.restore_on_alt_tab
                        && !active.rule.surround_enabled()
                        && !active.manually_reverted
                });
                let want_focus = should_poll_focus(
                    &cfg,
                    active_rule_restores_on_alt_tab,
                    self.pending.is_some(),
                    self.auto.is_some(),
                );
                let focus_interval = focus_poll_interval(
                    &cfg,
                    active_rule_restores_on_alt_tab,
                    self.pending.is_some(),
                    self.auto.is_some(),
                );
                let countdown_due = self
                    .next_focus_countdown_deadline(&cfg)
                    .is_some_and(|d| Instant::now() >= d);
                let run_fg = want_focus
                    && (!self.initial_fg_checked
                        || fg_woken
                        || countdown_due
                        || focus_interval
                            .is_some_and(|interval| self.last_fg.elapsed() >= interval || due));
                if run_fg {
                    self.initial_fg_checked = true;
                    self.fg_tick(&cfg);
                    self.last_fg = Instant::now();
                }

                // Compute exact sleep duration: only wake for the earliest real deadline.
                let mut wait_for: Option<Duration> = None;
                let mut consider_wait = |d: Duration| {
                    wait_for = Some(match wait_for {
                        Some(cur) => cur.min(d),
                        None => d,
                    });
                };

                let active_handled_after = self
                    .active
                    .as_ref()
                    .is_some_and(|a| a.exit_watcher.is_some() && !a.needs_window_scan());
                let auto_handled_after = self
                    .auto
                    .as_ref()
                    .is_some_and(|au| au.exit_watcher.is_some());
                if let Some(interval) = effective_process_interval(
                    &cfg,
                    !self.enabled_rule_exes.is_empty(),
                    active_handled_after,
                    auto_handled_after,
                    self.pending.is_some(),
                    self.auto.is_some(),
                    self.active.is_some(),
                ) {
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
                if let Some(until) = self.fg_recheck_until {
                    let now = Instant::now();
                    if until > now {
                        let next_recheck = self
                            .last_fg_recheck
                            .map_or(now, |t| t + TITLE_RECHECK_INTERVAL)
                            .min(until);
                        consider_wait(next_recheck.saturating_duration_since(now));
                    }
                }
                if let Some(f_interval) = focus_poll_interval(
                    &cfg,
                    self.active.as_ref().map(|active| {
                        active.rule.restore_on_alt_tab
                            && !active.rule.surround_enabled()
                            && !active.manually_reverted
                    }),
                    self.pending.is_some(),
                    self.auto.is_some(),
                ) {
                    consider_wait(f_interval.saturating_sub(self.last_fg.elapsed()));
                }
                if let Some(deadline) = self.next_focus_countdown_deadline(&cfg) {
                    consider_wait(deadline.saturating_duration_since(Instant::now()));
                }
                if let Some(retry) = self.retry_after {
                    let now = Instant::now();
                    if retry > now {
                        consider_wait(retry.duration_since(now));
                    }
                }
                if let Some((_, deadline)) = &self.pending_confirm {
                    consider_wait(deadline.saturating_duration_since(Instant::now()));
                }
                if let Some(deadline) = cfg_debounce_deadline {
                    consider_wait(deadline.saturating_duration_since(Instant::now()));
                }
                consider_wait(cfg_mtime_deadline.saturating_duration_since(Instant::now()));

                match wait_for {
                    Some(delay) => {
                        let clamped = delay.max(Duration::from_millis(1)).min(MAX_ENGINE_WAIT);
                        wait_until_changed_or_timeout(&self.sh, observed_revision, clamped);
                    }
                    None => {
                        wait_until_changed(&self.sh, observed_revision);
                    }
                }
            } else {
                let mut earliest_idle_deadline = cfg_mtime_deadline;
                if let Some(a) = confirm_deadline {
                    earliest_idle_deadline = earliest_idle_deadline.min(a);
                }
                if let Some(b) = cfg_debounce_deadline {
                    earliest_idle_deadline = earliest_idle_deadline.min(b);
                }
                let rem = earliest_idle_deadline
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_millis(10));
                wait_until_changed_or_timeout(&self.sh, observed_revision, rem);
            }
        }
    }
}

/// Runs the engine on its own thread; if it ever panics it is logged and restarted.
pub fn spawn(sh: SharedRef) {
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
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_eq_lower_utf16_matches_case_insensitively() {
        let target = encode_lower_utf16("iRacingSim64DX11.exe");
        let mut wide = [0u16; 64];
        for (i, u) in "IRACINGSIM64DX11.EXE".encode_utf16().enumerate() {
            wide[i] = u;
        }
        assert!(wide_eq_lower_utf16(&wide, &target));
        wide[0] = b'X' as u16;
        assert!(!wide_eq_lower_utf16(&wide, &target));

        let unicode_target = encode_lower_utf16("über_sim.exe");
        let mut unicode_wide = [0u16; 64];
        for (i, u) in "ÜBER_SIM.EXE".encode_utf16().enumerate() {
            unicode_wide[i] = u;
        }
        assert!(wide_eq_lower_utf16(&unicode_wide, &unicode_target));
    }

    #[test]
    fn split_hook_command_allows_quoted_ampersand_and_blocks_unquoted_shell_ops() {
        let parsed = split_hook_command(r#""C:\Tom & Jerry\tool.exe" --flag "a & b""#).unwrap();
        assert_eq!(parsed.0, r"C:\Tom & Jerry\tool.exe");
        assert_eq!(parsed.1, vec!["--flag", "a & b"]);

        let empty_arg = split_hook_command(r#"C:\tool.exe "" --flag"#).unwrap();
        assert_eq!(empty_arg.0, r"C:\tool.exe");
        assert_eq!(empty_arg.1, vec!["", "--flag"]);

        assert!(split_hook_command(r"C:\tool.exe & calc.exe").is_none());
        assert!(split_hook_command(r"C:\tool.exe | calc.exe").is_none());
        assert!(split_hook_command(r#""C:\unclosed.exe"#).is_none());
        assert!(has_unsafe_batch_chars("%COMSPEC%"));
        assert!(has_unsafe_batch_chars("a & b"));
        assert!(!has_unsafe_batch_chars("--profile=sim"));
    }

    #[test]
    fn active_focus_action_transitions_correctly() {
        let now = Instant::now();
        let mut a = Active {
            exe: "cs2.exe".into(),
            exe_utf16_lower: encode_lower_utf16("cs2.exe"),
            pid: 100,
            proc_handle: None,
            exit_watcher: None,
            rule: Rule {
                restore_on_alt_tab: true,
                ..Default::default()
            },
            since: now,
            applies: 0,
            last_window_attempt: None,
            entered: true,
            manually_reverted: false,
            window_rule_failed: false,
            seen_focus: true,
            focus_state: false,
            focus_since: now,
            launch_grace_until: None,
        };
        assert_eq!(
            active_focus_action(&a, false, true, now),
            Some(ActiveFocusAction::Restore)
        );
        a.entered = false;
        assert_eq!(
            active_focus_action(&a, true, true, now),
            Some(ActiveFocusAction::Reapply)
        );
        a.manually_reverted = true;
        assert_eq!(active_focus_action(&a, true, true, now), None);

        // Launched rule with restore_on_alt_tab that never gained focus restores after grace.
        a.manually_reverted = false;
        a.entered = true;
        a.seen_focus = false;
        a.launch_grace_until = Some(now + Duration::from_secs(5));
        assert_eq!(active_focus_action(&a, false, false, now), None);
        assert_eq!(
            active_focus_action(&a, false, false, now + Duration::from_secs(5)),
            Some(ActiveFocusAction::Restore)
        );
    }
}
