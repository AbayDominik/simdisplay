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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use windows::core::HRESULT;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_NO_MORE_FILES, FILETIME, HANDLE, HWND, STILL_ACTIVE, WAIT_TIMEOUT,
};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, OpenProcess, WaitForSingleObject,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};

const MAX_ENGINE_WAIT: Duration = Duration::from_secs(60);
const IDLE_SCAN_INTERVAL: Duration = Duration::from_millis(2500);
const MIN_ALT_TAB_SETTLE: Duration = Duration::from_millis(250);
const CFG_RELOAD_DEBOUNCE: Duration = Duration::from_millis(400);
const REVERT_MAX_AGE: Duration = Duration::from_secs(12 * 60 * 60);
const PROFILE_CONFIRM_TIMEOUT: Duration = Duration::from_secs(15);
const FOCUS_POLL_INTERVAL: Duration = Duration::from_millis(500);
const ALT_TAB_POLL_INTERVAL: Duration = Duration::from_millis(100);
const ALT_TAB_HOOK_FALLBACK_INTERVAL: Duration = Duration::from_millis(250);

static FG_HOOK_ACTIVE: AtomicBool = AtomicBool::new(false);
static ON_IDLE_HOOK: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

pub fn set_on_idle_hook(f: impl Fn() + Send + Sync + 'static) {
    let _ = ON_IDLE_HOOK.set(Box::new(f));
}

pub fn set_fg_hook_active(active: bool) {
    FG_HOOK_ACTIVE.store(active, Ordering::Relaxed);
}

pub enum Cmd {
    /// Apply a saved profile now.
    Apply(String),
    /// Restore the saved layout, or just switch every monitor on if nothing is saved.
    Revert,
    /// Switch the layout for this rule's exe and start its launch target.
    Launch(String),
    /// Re-apply the window rule of this exe to the running game.
    ApplyWindow(String),
    /// Test: switch every monitor off except this one (None = primary).
    Isolate(Option<String>),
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
    pub cfg: Config,
    pub log: VecDeque<String>,
    pub log_count: u64,
    pub status: String,
    pub cmds: VecDeque<Cmd>,
    pub elevated: bool,
    wake: Arc<Condvar>,
    wake_revision: u64,
    pub config_saved_revision: u64,
    pub display_revision: u64,
}
pub type SharedRef = Arc<Mutex<Shared>>;

fn wait_until_changed(s: &SharedRef, observed_revision: u64) {
    let shared = lock(s);
    if shared.wake_revision == observed_revision {
        let wake = Arc::clone(&shared.wake);
        drop(wake.wait(shared).unwrap_or_else(|e| e.into_inner()));
    }
}

fn wait_until_changed_or_timeout(s: &SharedRef, observed_revision: u64, timeout: Duration) {
    let shared = lock(s);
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
        cfg,
        log: VecDeque::new(),
        log_count: 0,
        status: "idle".into(),
        cmds: VecDeque::new(),
        elevated: sys::is_elevated(),
        wake: Arc::new(Condvar::new()),
        wake_revision: 0,
        config_saved_revision: 0,
        display_revision: 0,
    }));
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
    shared.wake.notify_one();
}

pub fn log(s: &SharedRef, msg: impl AsRef<str>) {
    let line = format!("{}  {}", config::timestamp(), msg.as_ref());
    if let Ok(p) = config::log_path() {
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

struct Active {
    exe: String,
    pid: u32,
    proc_handle: Option<OwnedProcess>,
    rule: Rule,
    since: Instant,
    applies: u8,
    last_apply: Option<Instant>,
    /// display changes for this game are currently in effect
    entered: bool,
    /// Keep a manual restore from being undone until this process exits.
    manually_reverted: bool,
    seen_focus: bool,
    focus_state: bool,
    focus_since: Instant,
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
) -> Option<ActiveFocusAction> {
    if !active.rule.restore_on_alt_tab || active.manually_reverted || !delay_elapsed {
        return None;
    }
    if active.entered && !focused && active.seen_focus {
        Some(ActiveFocusAction::Restore)
    } else if !active.entered && focused {
        Some(ActiveFocusAction::Reapply)
    } else {
        None
    }
}

struct AutoIso {
    exe: String,
    pid: u32,
    proc_handle: Option<OwnedProcess>,
    away_since: Option<Instant>,
}

struct Cand {
    pid: u32,
    exe: String,
    gdi: String,
    since: Instant,
}

struct Pending {
    rule: Rule,
    since: Instant,
    manually_reverted: bool,
}

fn processes_into(out: &mut Vec<(u32, String)>) -> Result<()> {
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .context("CreateToolhelp32Snapshot")?;
    out.clear();
    let result = (|| {
        let mut e: PROCESSENTRY32W = unsafe { zeroed() };
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        unsafe { Process32FirstW(snap, &mut e) }.context("Process32FirstW")?;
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

fn pid_is_alive(pid: u32) -> bool {
    OwnedProcess::open(pid).is_some_and(|p| p.is_alive())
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

fn read_revert() -> Option<RevertFile> {
    let p = config::revert_path().ok()?;
    if let Ok(meta) = std::fs::metadata(&p) {
        if let Ok(modified) = meta.modified() {
            if modified.elapsed().is_ok_and(|age| age > REVERT_MAX_AGE) {
                let _ = std::fs::remove_file(&p);
                return None;
            }
        }
    }
    let bytes = std::fs::read(&p).ok()?;
    let rf = config::parse_revert_bytes(&bytes)?;
    if rf.pid != 0 && rf.pid != std::process::id() && pid_is_alive(rf.pid) {
        return None;
    }
    Some(rf)
}

pub fn has_valid_revert() -> bool {
    read_revert().is_some()
}

/// Restore the layout saved before the last switch (turns monitors back on first if needed).
pub fn revert_with_hook(sh: &SharedRef, post_exit: Option<&str>) {
    revert(sh);
    run_hook_command(sh, "post-exit", post_exit);
}

pub fn revert(sh: &SharedRef) {
    let Ok(path) = config::revert_path() else {
        return;
    };
    if !path.exists() {
        return;
    }
    match read_revert() {
        Some(rf) => {
            log(sh, "restoring previous layout...");
            match display::apply_best_effort(&rf.profile) {
                Ok(_) => {
                    if !rf.windows.is_empty() {
                        let _ = win_placement::restore_all(&rf.windows);
                    }
                    log(sh, "previous layout restored");
                    if let Err(e) = std::fs::remove_file(&path) {
                        log(sh, format!("could not remove recovery file: {e:#}"));
                    }
                }
                Err(e) => log(sh, format!("restore failed: {e:#} (revert.json kept)")),
            }
        }
        None => log(sh, "revert.json unreadable"),
    }
}

fn split_hook_command(raw: &str) -> Option<(String, Vec<String>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains(['\r', '\n', '\0', '`']) {
        return None;
    }
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in trimmed.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '&' | '|' | ';' | '<' | '>' if !in_quotes => {
                return None;
            }
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if in_quotes {
        return None;
    }
    if !current.is_empty() {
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
    let is_batch = program.to_ascii_lowercase().ends_with(".cmd")
        || program.to_ascii_lowercase().ends_with(".bat");
    if is_batch && program.contains(['&', '|', ';', '<', '>', '%', '^']) {
        log(sh, format!("Skipped unsafe {label} batch path"));
        return;
    }
    let res = if is_batch {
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

fn save_revert(sh: &SharedRef) -> bool {
    let p = match config::revert_path() {
        Ok(p) => p,
        Err(e) => {
            log(sh, format!("could not locate recovery file: {e:#}"));
            return false;
        }
    };
    if p.exists() {
        if read_revert().is_some() {
            return true;
        }
        log(
            sh,
            "existing revert.json is unreadable; refusing to change the display layout",
        );
        return false;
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
                Ok(()) => true,
                Err(e) => {
                    log(sh, format!("could not save current layout: {e:#}"));
                    false
                }
            }
        }
        Err(e) => {
            log(sh, format!("could not read current layout: {e:#}"));
            false
        }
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

const CFG_MTIME_CHECK_INTERVAL: Duration = Duration::from_secs(2);

struct Engine {
    sh: SharedRef,
    cfg: Arc<Config>,
    observed_cfg_rev: u64,
    active: Option<Active>,
    auto: Option<AutoIso>,
    cand: Option<Cand>,
    pending: Option<Pending>,
    pending_confirm: Option<(String, Instant)>,
    procs_buf: Vec<(u32, String)>,
    names: HashMap<u32, String>,
    last_scan: Option<Instant>,
    last_fg: Instant,
    last_mtime_check: Instant,
    retry_after: Option<Instant>,
    last_cfg_sig: Option<(SystemTime, u64)>,
    pending_cfg_sig: Option<(SystemTime, u64, Instant)>,
    observed_saved_rev: u64,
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

    let restoring_on_alt_tab = active_rule_restores_on_alt_tab == Some(true)
        || (auto_active && cfg.fullscreen.restore_on_alt_tab);
    Some(if restoring_on_alt_tab {
        if FG_HOOK_ACTIVE.load(Ordering::Relaxed) {
            ALT_TAB_HOOK_FALLBACK_INTERVAL
        } else {
            ALT_TAB_POLL_INTERVAL
        }
    } else {
        FOCUS_POLL_INTERVAL
    })
}

fn next_poll_delay(
    cfg: &Config,
    active_rule_restores_on_alt_tab: Option<bool>,
    pending: bool,
    auto_active: bool,
    scan_elapsed: Duration,
    focus_elapsed: Duration,
) -> Duration {
    let mut process_interval = Duration::from_millis(cfg.poll_ms.max(250));
    if active_rule_restores_on_alt_tab.is_none()
        && !pending
        && !auto_active
        && FG_HOOK_ACTIVE.load(Ordering::Relaxed)
    {
        process_interval = process_interval.max(IDLE_SCAN_INTERVAL);
    }
    let mut delay = process_interval.saturating_sub(scan_elapsed);
    if let Some(focus_interval) =
        focus_poll_interval(cfg, active_rule_restores_on_alt_tab, pending, auto_active)
    {
        delay = delay.min(focus_interval.saturating_sub(focus_elapsed));
    }
    delay.max(Duration::from_millis(1)).min(MAX_ENGINE_WAIT)
}

impl Engine {
    fn new(sh: SharedRef) -> Self {
        let (cfg, saved_rev, wake_rev) = {
            let g = lock(&sh);
            (
                Arc::new(g.cfg.clone()),
                g.config_saved_revision,
                g.wake_revision,
            )
        };
        let now = Instant::now();
        Engine {
            sh,
            cfg,
            observed_cfg_rev: wake_rev,
            active: None,
            auto: None,
            cand: None,
            pending: None,
            pending_confirm: None,
            procs_buf: Vec::with_capacity(256),
            names: HashMap::with_capacity(256),
            last_scan: None,
            last_fg: now,
            last_mtime_check: now,
            retry_after: None,
            last_cfg_sig: config_file_sig(),
            pending_cfg_sig: None,
            observed_saved_rev: saved_rev,
        }
    }

    fn refresh_cached_cfg(&mut self) {
        let (woken, saved_rev) = {
            let g = lock(&self.sh);
            let woken = g.wake_revision != self.observed_cfg_rev;
            if woken {
                self.cfg = Arc::new(g.cfg.clone());
                self.observed_cfg_rev = g.wake_revision;
            }
            (woken, g.config_saved_revision)
        };
        if saved_rev != self.observed_saved_rev {
            self.observed_saved_rev = saved_rev;
            self.last_cfg_sig = config_file_sig();
            self.pending_cfg_sig = None;
            self.last_mtime_check = Instant::now();
            return;
        }
        if !woken && self.last_mtime_check.elapsed() < CFG_MTIME_CHECK_INTERVAL {
            return;
        }
        self.last_mtime_check = Instant::now();
        let Some(current_sig) = config_file_sig() else {
            return;
        };
        if Some(current_sig) == self.last_cfg_sig {
            self.pending_cfg_sig = None;
            return;
        }
        match self.pending_cfg_sig {
            Some((mtime, len, since)) if (mtime, len) == current_sig => {
                if since.elapsed() < CFG_RELOAD_DEBOUNCE {
                    return;
                }
            }
            _ => {
                self.pending_cfg_sig = Some((current_sig.0, current_sig.1, Instant::now()));
                return;
            }
        }
        let Ok(path) = config::config_path() else {
            return;
        };
        let mut parsed_ok = false;
        let mut last_err = None;
        for attempt in 0..3 {
            match std::fs::read(&path)
                .map_err(|e| format!("{e}"))
                .and_then(|bytes| {
                    serde_json::from_slice::<Config>(&bytes)
                        .map_err(|e| format!("line {}, column {}: {e}", e.line(), e.column()))
                }) {
                Ok(_) => {
                    parsed_ok = true;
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
        if !parsed_ok {
            if let Some(err) = last_err {
                log(
                    &self.sh,
                    format!("ignored malformed config.json reload ({err})"),
                );
            }
            return;
        }
        if let Ok(reloaded) = config::load() {
            let arc_reloaded = Arc::new(reloaded.clone());
            let mut g = lock(&self.sh);
            g.cfg = reloaded;
            g.config_saved_revision = g.config_saved_revision.wrapping_add(1);
            self.cfg = arc_reloaded;
            self.observed_cfg_rev = g.wake_revision;
            self.observed_saved_rev = g.config_saved_revision;
            drop(g);
            log(&self.sh, "reloaded config.json after external change");
        }
    }

    /// Switch to the game layout: save the current one, apply the profile, HDR, and monitor isolation.
    fn enter(&mut self, rule: &Rule, profiles: &BTreeMap<String, Profile>) -> bool {
        let sh = &self.sh;
        if rule.wants_revert() && !save_revert(sh) {
            return false;
        }
        let mut unconfirmed = false;
        if !rule.profile.is_empty() {
            match profiles.get(&rule.profile) {
                Some(p) => match display::apply(p) {
                    Ok(true) => {
                        unconfirmed = !p.confirmed;
                        log(sh, format!("applied '{}'", rule.profile));
                    }
                    Ok(false) => log(sh, format!("'{}' was already active", rule.profile)),
                    Err(e) => {
                        log(sh, format!("apply failed: {e:#}"));
                        return false;
                    }
                },
                None => {
                    log(sh, format!("profile '{}' does not exist", rule.profile));
                    return false;
                }
            }
        }
        if let Some(want_hdr) = rule.hdr {
            let _ = display::set_hdr_for_all(want_hdr);
        }
        if rule.isolate && !isolate_keep(sh, rule.keep_monitor.clone()) {
            if rule.wants_revert() {
                revert(sh);
            }
            return false;
        }
        if unconfirmed {
            self.pending_confirm = Some((
                rule.profile.clone(),
                Instant::now() + PROFILE_CONFIRM_TIMEOUT,
            ));
            log(
                sh,
                "profile unconfirmed - reverting in 15 s unless confirmed",
            );
        }
        true
    }

    fn leave_auto(&mut self) {
        revert(&self.sh);
        self.auto = None;
        self.cand = None;
        self.pending_confirm = None;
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
        self.pending_confirm = None;
        if should_revert {
            revert(&self.sh);
        }
        set_status(&self.sh, "idle");
    }

    fn recover(&mut self) {
        if has_valid_revert() {
            let cfg = lock(&self.sh).cfg.clone();
            match processes() {
                Ok(processes) => {
                    let running = has_running_enabled_rule(&cfg, &processes);
                    if !running {
                        log(
                            &self.sh,
                            "found a saved layout from a previous session, restoring",
                        );
                        revert(&self.sh);
                    }
                }
                Err(e) => log(
                    &self.sh,
                    format!("could not verify running games; keeping recovery layout: {e:#}"),
                ),
            }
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

    fn handle(&mut self, c: Cmd) {
        self.refresh_cached_cfg();
        let sh = self.sh.clone();
        let cfg = Arc::clone(&self.cfg);
        match c {
            Cmd::Apply(name) => match cfg.profiles.get(&name) {
                Some(p) => {
                    if !p.confirmed
                        && self.active.is_none()
                        && self.auto.is_none()
                        && !has_valid_revert()
                    {
                        let _ = save_revert(&sh);
                    }
                    log(&sh, format!("applying '{name}'..."));
                    match display::apply(p) {
                        Ok(true) => {
                            log(&sh, format!("applied '{name}'"));
                            if !p.confirmed {
                                self.pending_confirm =
                                    Some((name.clone(), Instant::now() + PROFILE_CONFIRM_TIMEOUT));
                                log(
                                    &sh,
                                    "profile unconfirmed - reverting in 15 s unless confirmed",
                                );
                            }
                        }
                        Ok(false) => log(&sh, format!("'{name}' was already active")),
                        Err(e) => log(&sh, format!("apply failed: {e:#}")),
                    }
                }
                None => log(&sh, format!("no profile '{name}'")),
            },
            Cmd::Revert => {
                if has_valid_revert() {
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
                self.pending_confirm = None;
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
                    log(
                        &sh,
                        format!(
                            "automatic display changes for {} paused until it exits",
                            a.exe
                        ),
                    );
                }
            }
            Cmd::Isolate(keep) => {
                if save_revert(&sh) && !isolate_keep(&sh, keep) {
                    revert(&sh);
                }
            }
            Cmd::Launch(exe) => {
                let Some(rule) = cfg
                    .rules
                    .iter()
                    .find(|r| {
                        r.exe.eq_ignore_ascii_case(&exe)
                            && r.launch.as_deref().is_some_and(|t| !t.trim().is_empty())
                    })
                    .or_else(|| cfg.rules.iter().find(|r| r.exe.eq_ignore_ascii_case(&exe)))
                    .cloned()
                else {
                    return log(&sh, format!("no rule for {exe}"));
                };
                let Some(target) = rule.launch.clone().filter(|t| !t.trim().is_empty()) else {
                    return log(&sh, format!("rule {exe} has no launch target"));
                };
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
                        return log(&sh, format!("{exe} is already running"));
                    }
                    Ok(_) => {}
                    Err(e) => {
                        return log(
                            &sh,
                            format!("could not check whether {exe} is running: {e:#}"),
                        );
                    }
                }
                run_hook_command_with_wait(
                    &sh,
                    "pre-launch",
                    rule.pre_launch.as_deref(),
                    Some(Duration::from_secs(15)),
                );
                log(&sh, format!("launching {exe}: switching displays first"));
                if !self.enter(&rule, &cfg.profiles) {
                    return log(
                        &sh,
                        format!("launch aborted for {exe}: display switch failed"),
                    );
                }
                match sys::shell_open_with_args(&target, rule.launch_args.as_deref()) {
                    Ok(()) => {
                        log(&sh, format!("started {target}"));
                        set_status(&sh, format!("waiting for {exe}"));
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
            Cmd::ApplyWindow(exe) => {
                let matching_rules: Vec<Rule> = cfg
                    .rules
                    .iter()
                    .filter(|r| r.exe.eq_ignore_ascii_case(&exe) && r.window.is_some())
                    .cloned()
                    .collect();
                if matching_rules.is_empty() {
                    return log(&sh, format!("rule {exe} has no window rule"));
                }
                let procs = match processes() {
                    Ok(processes) => processes,
                    Err(e) => {
                        return log(&sh, format!("could not find {exe} process: {e:#}"));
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
                    return log(&sh, format!("{exe} is not running"));
                }
                log(&sh, "no window found for that process yet");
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

        let pending_manual_revert = self
            .pending
            .as_ref()
            .filter(|pending| pending.rule.exe.eq_ignore_ascii_case(&r.exe))
            .map(|pending| pending.manually_reverted);
        let launched_by_us = pending_manual_revert.is_some();
        if launched_by_us {
            self.pending = None;
        }
        let manually_reverted = pending_manual_revert.unwrap_or(false);
        let mut entered = launched_by_us && !manually_reverted;
        if !entered && !manually_reverted && !r.restore_on_alt_tab {
            entered = self.enter(r, &cfg.profiles);
        }
        set_status(
            &sh,
            if entered {
                format!("game running: {}", r.exe)
            } else {
                format!("waiting for {} focus", r.exe)
            },
        );
        self.active = Some(Active {
            exe: r.exe.clone(),
            pid,
            proc_handle: OwnedProcess::open(pid),
            rule: r.clone(),
            since: Instant::now(),
            applies: 0,
            last_apply: None,
            entered,
            manually_reverted,
            seen_focus: false,
            focus_state: false,
            focus_since: Instant::now(),
        });
    }

    /// Once per poll interval: process list -> start/stop detection, window rule + enforce_for_s.
    fn scan(&mut self, cfg: &Config) {
        let sh = self.sh.clone();

        if let Some(ref a) = self.active {
            let needs_window_scan = a.entered
                && a.rule.window.as_ref().is_some_and(|w| {
                    a.applies < 2
                        || (w.enforce_for_s > 0
                            && a.since.elapsed()
                                <= Duration::from_millis(w.delay_ms)
                                    + Duration::from_secs(u64::from(w.enforce_for_s)))
                });
            let alive = a
                .proc_handle
                .as_ref()
                .map_or_else(|| pid_is_alive(a.pid), OwnedProcess::is_alive);
            if !needs_window_scan && alive {
                return;
            }
        }

        if let Err(e) = processes_into(&mut self.procs_buf) {
            return log(&sh, format!("process list failed: {e:#}"));
        }
        self.names.clear();
        self.names.extend(
            self.procs_buf
                .iter()
                .map(|(pid, name)| (*pid, name.clone())),
        );
        if self.names.capacity() > self.procs_buf.len().saturating_mul(4).max(512) {
            self.names
                .shrink_to(self.procs_buf.len().saturating_mul(2).max(256));
        }

        if let Some(mut a) = self.active.take() {
            let same_instance_alive = a
                .proc_handle
                .as_ref()
                .map_or_else(|| self.names.contains_key(&a.pid), OwnedProcess::is_alive);
            if !same_instance_alive {
                if let Some((new_pid, _)) = self.procs_buf.iter().find(|(pid, n)| {
                    *pid != a.pid
                        && sys::process_matches_rule(
                            *pid,
                            n,
                            &a.exe,
                            a.rule.exe_path.as_deref(),
                            a.rule.window_title.as_deref(),
                        )
                }) {
                    log(&sh, format!("{} switched to pid {new_pid}", a.exe));
                    a.pid = *new_pid;
                    a.proc_handle = OwnedProcess::open(*new_pid);
                    a.since = Instant::now();
                    a.applies = 0;
                    a.last_apply = None;
                    self.active = Some(a);
                    return;
                }
                log(&sh, format!("{} exited", a.exe));
                if a.entered && a.rule.wants_revert() {
                    revert_with_hook(&sh, a.rule.post_exit.as_deref());
                } else {
                    run_hook_command(&sh, "post-exit", a.rule.post_exit.as_deref());
                }
                set_status(&sh, "idle");
                return;
            }
            if a.entered {
                if let Some(w) = a.rule.window.clone() {
                    let delay = Duration::from_millis(w.delay_ms);
                    let ready = a.since.elapsed() >= delay;
                    let enforce_deadline = delay + Duration::from_secs(u64::from(w.enforce_for_s));
                    let enforcing = w.enforce_for_s > 0
                        && ready
                        && a.since.elapsed() <= enforce_deadline
                        && a.last_apply
                            .is_none_or(|t| t.elapsed() >= Duration::from_millis(1500))
                        && !window::is_window_positioned(a.pid, &a.rule);
                    let initial_due = a.applies < 2
                        && ready
                        && a.last_apply
                            .is_none_or(|t| t.elapsed() >= Duration::from_secs(3));
                    if initial_due || enforcing {
                        let mut candidate_pids = vec![a.pid];
                        for (pid, name) in &self.procs_buf {
                            if *pid != a.pid && name.eq_ignore_ascii_case(&a.exe) {
                                candidate_pids.push(*pid);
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
                            }
                            a.pid = pid;
                            if a.applies < 2 {
                                a.applies += 1;
                                log(
                                    &sh,
                                    format!("window rule applied to {} ({}/2)", a.exe, a.applies),
                                );
                            }
                            a.last_apply = Some(Instant::now());
                        } else if let Some(e) = apply_err {
                            a.applies = 2;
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
            let same_instance_alive = au
                .proc_handle
                .as_ref()
                .map_or_else(|| self.names.contains_key(&au.pid), OwnedProcess::is_alive);
            if !same_instance_alive {
                if let Some((new_pid, _)) = self
                    .procs_buf
                    .iter()
                    .find(|(pid, n)| *pid != au.pid && n.eq_ignore_ascii_case(&au.exe))
                {
                    au.pid = *new_pid;
                    au.proc_handle = OwnedProcess::open(*new_pid);
                    self.auto = Some(au);
                } else {
                    log(&sh, "fullscreen game closed");
                    self.leave_auto();
                }
            } else {
                self.auto = Some(au);
            }
        }

        if let Some(p) = &self.pending {
            if p.since.elapsed() > Duration::from_secs(cfg.launch_timeout_s) {
                let wants = p.rule.wants_revert();
                log(&sh, format!("{} did not start in time", p.rule.exe));
                self.pending = None;
                if wants {
                    revert(&sh);
                }
                set_status(&sh, "idle");
            }
        }

        let matched = cfg.rules.iter().find_map(|r| {
            if !r.enabled {
                return None;
            }
            self.procs_buf
                .iter()
                .find(|(pid, n)| {
                    sys::process_matches_rule(
                        *pid,
                        n,
                        &r.exe,
                        r.exe_path.as_deref(),
                        r.window_title.as_deref(),
                    )
                })
                .map(|(pid, _)| (r, *pid))
        });
        if let Some((r, pid)) = matched {
            self.start(r, pid, cfg);
        }
    }

    fn is_ignored_overlay(&mut self, cfg: &Config, hwnd: HWND, fpid: u32) -> bool {
        if focus::is_overlay_window(hwnd) {
            return true;
        }
        let exe = if let Some(n) = self.names.get(&fpid) {
            Some(n.clone())
        } else if let Some(n) = sys::process_exe_name(fpid) {
            self.names.insert(fpid, n.clone());
            Some(n)
        } else {
            None
        };
        exe.is_some_and(|name| {
            cfg.overlay_exclude
                .iter()
                .any(|entry| entry.eq_ignore_ascii_case(&name))
        })
    }

    /// Several times per second (and immediately on foreground WinEvents): who has focus?
    fn fg_tick(&mut self, cfg: &Config) {
        let sh = self.sh.clone();
        let fg = focus::foreground();
        let delay = Duration::from_secs(cfg.alt_tab_delay_s as u64).max(MIN_ALT_TAB_SETTLE);

        if let Some(mut a) = self.active.take() {
            if let Some((hwnd, fpid)) = fg {
                let same_exe = if fpid == a.pid {
                    true
                } else if let Some(n) = self.names.get(&fpid) {
                    n.eq_ignore_ascii_case(&a.exe)
                } else if let Some(n) = sys::process_exe_name(fpid) {
                    let m = n.eq_ignore_ascii_case(&a.exe);
                    self.names.insert(fpid, n);
                    m
                } else {
                    false
                };
                if !same_exe && self.is_ignored_overlay(cfg, hwnd, fpid) {
                    self.active = Some(a);
                    return;
                }
                if same_exe {
                    if fpid != a.pid {
                        a.proc_handle = OwnedProcess::open(fpid);
                    }
                    a.pid = fpid;
                    a.seen_focus = true;
                }
                if same_exe != a.focus_state {
                    a.focus_state = same_exe;
                    a.focus_since = Instant::now();
                }
                match active_focus_action(&a, same_exe, a.focus_since.elapsed() >= delay) {
                    Some(ActiveFocusAction::Restore) => {
                        log(&sh, format!("{} lost focus - restoring layout", a.exe));
                        revert(&sh);
                        a.entered = false;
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
                            a.last_apply = None;
                            set_status(&sh, format!("game running: {}", a.exe));
                        }
                    }
                    None => {}
                }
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
                if let Some((hwnd, fpid)) = fg {
                    let same_exe = if fpid == au.pid {
                        true
                    } else if let Some(n) = self.names.get(&fpid) {
                        n.eq_ignore_ascii_case(&au.exe)
                    } else if let Some(n) = sys::process_exe_name(fpid) {
                        let m = n.eq_ignore_ascii_case(&au.exe);
                        self.names.insert(fpid, n);
                        m
                    } else {
                        false
                    };
                    if !same_exe && self.is_ignored_overlay(cfg, hwnd, fpid) {
                        self.auto = Some(au);
                        return;
                    }
                    if same_exe {
                        if fpid != au.pid {
                            au.proc_handle = OwnedProcess::open(fpid);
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
        let Some(exe) = self.names.get(&pid).cloned() else {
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
                set_status(&sh, format!("fullscreen: {}", c.exe));
                self.auto = Some(AutoIso {
                    exe: c.exe,
                    pid: c.pid,
                    proc_handle: OwnedProcess::open(c.pid),
                    away_since: None,
                });
            }
            Err(e) => {
                log(&sh, format!("could not switch monitors off: {e:#}"));
                revert(&sh);
                self.retry_after = Some(Instant::now() + Duration::from_secs(60));
            }
        }
    }

    fn run(mut self) {
        self.recover();
        loop {
            self.refresh_cached_cfg();
            self.drain_cmds();
            if let Some((prof_name, deadline)) = &self.pending_confirm {
                if Instant::now() >= *deadline {
                    let prof_name = prof_name.clone();
                    self.pending_confirm = None;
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
            if should_scan_processes(&cfg, tracked_work) {
                let scan_elapsed = self.last_scan.map(|t| t.elapsed()).unwrap_or_default();
                let due = self.last_scan.is_none()
                    || scan_elapsed >= Duration::from_millis(cfg.poll_ms.max(250));
                if due {
                    self.scan(&cfg);
                    self.last_scan = Some(Instant::now());
                }
                let active_rule_restores_on_alt_tab = self
                    .active
                    .as_ref()
                    .map(|active| active.rule.restore_on_alt_tab && !active.manually_reverted);
                let focus_interval = focus_poll_interval(
                    &cfg,
                    active_rule_restores_on_alt_tab,
                    self.pending.is_some(),
                    self.auto.is_some(),
                );
                if focus_interval.is_some_and(|interval| self.last_fg.elapsed() >= interval || due)
                {
                    self.fg_tick(&cfg);
                    self.last_fg = Instant::now();
                }
                let delay = next_poll_delay(
                    &cfg,
                    self.active
                        .as_ref()
                        .map(|active| active.rule.restore_on_alt_tab && !active.manually_reverted),
                    self.pending.is_some(),
                    self.auto.is_some(),
                    self.last_scan.map(|t| t.elapsed()).unwrap_or_default(),
                    self.last_fg.elapsed(),
                );
                wait_until_changed_or_timeout(&self.sh, observed_revision, delay);
            } else {
                wait_until_changed(&self.sh, observed_revision);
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
    fn split_hook_command_allows_quoted_ampersand_and_blocks_unquoted_shell_ops() {
        let parsed = split_hook_command(r#""C:\Tom & Jerry\tool.exe" --flag "a & b""#).unwrap();
        assert_eq!(parsed.0, r"C:\Tom & Jerry\tool.exe");
        assert_eq!(parsed.1, vec!["--flag", "a & b"]);

        assert!(split_hook_command(r"C:\tool.exe & calc.exe").is_none());
        assert!(split_hook_command(r"C:\tool.exe | calc.exe").is_none());
        assert!(split_hook_command(r#""C:\unclosed.exe"#).is_none());
    }

    #[test]
    fn active_focus_action_transitions_correctly() {
        let mut a = Active {
            exe: "cs2.exe".into(),
            pid: 100,
            proc_handle: None,
            rule: Rule {
                restore_on_alt_tab: true,
                ..Default::default()
            },
            since: Instant::now(),
            applies: 0,
            last_apply: None,
            entered: true,
            manually_reverted: false,
            seen_focus: true,
            focus_state: false,
            focus_since: Instant::now(),
        };
        assert_eq!(
            active_focus_action(&a, false, true),
            Some(ActiveFocusAction::Restore)
        );
        a.entered = false;
        assert_eq!(
            active_focus_action(&a, true, true),
            Some(ActiveFocusAction::Reapply)
        );
        a.manually_reverted = true;
        assert_eq!(active_focus_action(&a, true, true), None);
    }
}
