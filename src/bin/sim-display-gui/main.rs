#![windows_subsystem = "windows"]
mod ipc;
mod monitor_map;
mod pages;
mod update_worker;

use eframe::egui;
use ipc::{
    has_pending_modifies, ipc_call, log_msg, modify, new_ipc_client, queue_state_action,
    queue_sync, quit_timeout, send_cmd, start_ipc_server, take_pending_diagnostics,
    take_pending_state, take_pending_window_rect, wait_pending_modifies, IpcClient, IpcCmd,
    IpcRequest, IpcResponse, UiSnapshot,
};
use monitor_map::monitor_map;
use sim_display::config::{
    self, Config, FullscreenRule, InstantReplayExitAction, InstantReplayMode, Language, Rule,
    SurroundRule, WindowRule,
};
use sim_display::display::{self, MonitorState, Profile};
use sim_display::edid;
use sim_display::engine;
use sim_display::instant_replay;
use sim_display::layout;
use sim_display::nvapi;
use sim_display::updater;
use sim_display::{i18n, sys, tray};
use std::path::Path;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use update_worker::{new_update_handle, spawn_update_worker};

const MONITOR_REFRESH_INTERVAL: Duration = Duration::from_secs(60);
const SYNC_MIN_INTERVAL: Duration = Duration::from_millis(500);

fn idle_repaint_interval(focused: bool) -> Duration {
    if focused {
        Duration::from_secs(5)
    } else {
        Duration::from_secs(10)
    }
}

fn pick_executable(language: Language) -> Option<std::path::PathBuf> {
    rfd::FileDialog::new()
        .add_filter(i18n::text(language, "Windows applications"), &["exe"])
        .pick_file()
}

fn process_name(path: &str) -> Option<String> {
    let path = Path::new(path.trim().trim_matches('"'));
    let extension = path.extension()?.to_string_lossy();
    if !extension.eq_ignore_ascii_case("exe") {
        return None;
    }
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

fn profile_is_in_use(cfg: &Config, name: &str) -> bool {
    cfg.rules.iter().any(|rule| rule.profile == name)
}

fn valid_window_rect(rect: [i32; 4]) -> bool {
    let [x, y, width, height] = rect;
    width > 0 && height > 0 && x.checked_add(width).is_some() && y.checked_add(height).is_some()
}

fn default_window_rect(monitors: &[MonitorState]) -> [i32; 4] {
    layout::bounding_box(monitors)
        .map(|(x, y, width, height)| [x, y, width, height])
        .unwrap_or([0, 0, 1920, 1080])
}

fn yes_no(language: Language, value: bool) -> &'static str {
    match (language, value) {
        (Language::Hungarian, true) => "Igen",
        (Language::Hungarian, false) => "Nem",
        (Language::English, true) => "Yes",
        (Language::English, false) => "No",
    }
}

fn monitor_label(
    monitors: &[MonitorState],
    path: &Option<String>,
    none_label: &str,
    language: Language,
) -> String {
    match path {
        None => none_label.to_string(),
        Some(p) => monitors
            .iter()
            .find(|m| &m.device_path == p)
            .map(|m| m.name.clone())
            .unwrap_or_else(|| i18n::text(language, "(monitor not connected)").to_string()),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Layouts,
    Games,
    WindowSizing,
    Automation,
    InstantReplay,
    Settings,
    Activity,
}

type EdidResultSlot = Arc<Mutex<Option<(EdidOpKind, Result<usize, String>)>>>;

enum BgProbeResult {
    Monitors(Result<Vec<MonitorState>, String>),
    StartupProbes {
        nvapi_available: bool,
        scaling_restore_task_ready: bool,
        startup_on: bool,
    },
    ScalingTaskReady(bool),
    ProfileCaptured(Result<Profile, String>),
    EdidReport {
        seq: u64,
        report: edid::SurroundEdidReport,
    },
}

struct TripleRequest {
    name: String,
    cw: u32,
    ch: u32,
    sw: u32,
    sh: u32,
    max_hz: bool,
    mixed: bool,
    center_hz: u32,
    side_hz: u32,
}

type HzEditGenMap = Arc<Mutex<HashMap<(String, usize), u64>>>;

fn next_hz_edit_seq(hz_gen: &HzEditGenMap, key: (String, usize)) -> u64 {
    let mut map = hz_gen.lock().unwrap_or_else(|e| e.into_inner());
    let slot = map.entry(key).or_insert(0);
    *slot = slot.wrapping_add(1);
    *slot
}

fn is_latest_hz_edit(hz_gen: &HzEditGenMap, key: &(String, usize), seq: u64) -> bool {
    hz_gen
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(key)
        .copied()
        == Some(seq)
}

fn spawn_profile_hz_update(
    ipc: IpcClient,
    hz_gen: HzEditGenMap,
    prof_name: String,
    mon_idx: usize,
    mon: MonitorState,
    hz: u32,
) {
    let key = (prof_name.clone(), mon_idx);
    let seq = next_hz_edit_seq(&hz_gen, key.clone());
    std::thread::spawn(move || {
        let exact = display::exact_refresh_for_monitor(&mon, hz);
        if !is_latest_hz_edit(&hz_gen, &key, seq) {
            return;
        }
        modify(&ipc, move |c| {
            if let Some(prof) = c.profiles.get_mut(&prof_name) {
                if let Some(m) = prof.monitors.get_mut(mon_idx) {
                    m.refresh = hz;
                    m.refresh_exact = exact;
                }
            }
        });
    });
}

fn spawn_profile_max_hz(
    ipc: IpcClient,
    hz_gen: HzEditGenMap,
    prof_name: String,
    mon_idx: usize,
    mon: MonitorState,
) {
    let key = (prof_name.clone(), mon_idx);
    let seq = next_hz_edit_seq(&hz_gen, key.clone());
    std::thread::spawn(move || match display::max_refresh_for_monitor(&mon) {
        Ok((max_hz, exact)) => {
            if !is_latest_hz_edit(&hz_gen, &key, seq) {
                return;
            }
            modify(&ipc, move |c| {
                if let Some(prof) = c.profiles.get_mut(&prof_name) {
                    if let Some(m) = prof.monitors.get_mut(mon_idx) {
                        m.refresh = max_hz;
                        m.refresh_exact = exact;
                    }
                }
            });
        }
        Err(e) => log_msg(&ipc, format!("max hz failed: {e:#}")),
    });
}

type BgProbeSlot = Arc<Mutex<Vec<BgProbeResult>>>;

struct App {
    ipc: IpcClient,
    tray_ok: bool,
    cached_cfg: Config,
    cached_cfg_rev: u64,
    cached_display_rev: u64,
    cached_status: String,
    elevated: bool,
    scaling_restore_task_ready: bool,
    scaling_restore_task_setup_pending: bool,
    scaling_restore_task_setup_started: Option<Instant>,
    scaling_restore_task_setup_started_wall: Option<std::time::SystemTime>,
    last_scaling_restore_task_check: Instant,
    page: Page,
    monitors: Vec<MonitorState>,
    last_monitor_refresh: Instant,
    last_monitor_error: Option<String>,
    pending_monitor_error: Option<String>,
    egui_ctx: egui::Context,
    bg_results: BgProbeSlot,
    monitors_busy: bool,
    monitors_refresh_queued: bool,
    initial_monitors_loaded: bool,
    startup_probe_busy: bool,
    scaling_task_check_busy: bool,
    pending_edid_report_refresh: bool,
    edid_check_busy: bool,
    edid_check_queued: bool,
    edid_check_seq: u64,
    profile_op_busy: bool,
    hz_edit_gen: HzEditGenMap,
    pending_profile_overwrite: Option<Profile>,
    pending_profile_delete: Option<String>,
    profile_warning: Option<&'static str>,
    startup_on: bool,
    hotkey_draft: String,
    last_synced_hotkey: String,
    hotkey_error: Option<&'static str>,
    draft_poll_ms: Option<u64>,
    draft_alt_tab_delay_s: Option<u32>,
    draft_launch_timeout_s: Option<u64>,
    draft_fs_delay_s: Option<u32>,
    draft_profile_hz: Option<(String, usize, u32)>,
    // forms
    cap_name: String,
    sim_name: String,
    sim_hz: u32,
    sim_side_hz: u32,
    sim_max_hz: bool,
    sim_w: u32,
    sim_h: u32,
    sim_mixed: bool,
    sim_side_w: u32,
    sim_side_h: u32,
    update_checking: bool,
    update_installing: bool,
    update_available_version: Option<String>,
    update_status: Option<String>,
    just_updated_version: Option<String>,
    rule_id: String,
    rule_exe: String,
    rule_picked_path: Option<String>,
    rule_match_exact_path: bool,
    rule_window_title: String,
    rule_profile: String,
    rule_launch: String,
    rule_launch_args: String,
    rule_pre_launch: String,
    rule_post_exit: String,
    rule_hdr: Option<bool>,
    enforce_for_s: u32,
    rule_error: Option<String>,
    edit_rule_index: Option<usize>,
    rule_revert: bool,
    rule_alttab: bool,
    last_ppp: f32,
    rule_isolate: bool,
    rule_keep: Option<String>,
    rule_surround: bool,
    rule_surround_w: u32,
    rule_surround_h: u32,
    rule_surround_hz: u32,
    rule_surround_bezel: i32,
    nvapi_available: bool,
    surround_w: u32,
    surround_h: u32,
    surround_hz: u32,
    surround_bezel: i32,
    edid_report: Option<edid::SurroundEdidReport>,
    edid_busy: bool,
    edid_result: EdidResultSlot,
    diagnostics_pending: bool,
    capture_rect_exe: Option<String>,
    ir_busy: bool,
    ir_auto_checked: bool,
    ir_live_state: Option<Result<bool, String>>,
    ir_result: Arc<Mutex<Option<Result<bool, String>>>>,
    surround_feedback: Option<(bool, String)>,
    win_mode: usize, // 0 none, 1 span all, 2 custom rect
    borderless: bool,
    delay_ms: u64,
    rect: [i32; 4],
    cached_logs: Vec<String>,
    cached_log_count: u64,
    ipc_failures: u8,
    last_sync: Instant,
    last_page: Page,
    settings_feedback: Option<(bool, String)>,
}

fn build_diagnostics_summary(
    cfg: &Config,
    monitors: &[MonitorState],
    status: &str,
    elevated: bool,
    tray_ok: bool,
    logs: &[String],
) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(out, "Sim Display v{}", config::app_version());
    let _ = writeln!(out, "Status: {status}");
    let _ = writeln!(out, "Elevated: {elevated} | Tray: {tray_ok}");
    let _ = writeln!(
        out,
        "Watcher: {} | Fullscreen auto: {} (only_selected={}, delay={}s, alt_tab={})",
        cfg.watcher_enabled,
        cfg.fullscreen.enabled,
        cfg.fullscreen.only_selected,
        cfg.fullscreen.delay_s,
        cfg.fullscreen.restore_on_alt_tab
    );
    let _ = writeln!(
        out,
        "Poll: {} ms | Alt-Tab delay: {} s | Profiles: {} | Rules: {} ({} enabled)",
        cfg.poll_ms,
        cfg.alt_tab_delay_s,
        cfg.profiles.len(),
        cfg.rules.len(),
        cfg.rules.iter().filter(|r| r.enabled).count()
    );
    let _ = writeln!(out, "Connected displays ({}):", monitors.len());
    for (idx, m) in monitors.iter().enumerate() {
        let exact = m
            .refresh_exact
            .filter(|&(_, d)| d > 0)
            .map(|(n, d)| format!(" ({:.3} Hz)", f64::from(n) / f64::from(d)))
            .unwrap_or_default();
        let hdr = match m.hdr {
            Some(true) => "HDR:on",
            Some(false) => "HDR:off",
            None => "HDR:n/a",
        };
        let _ = writeln!(
            out,
            "  [{}] {} | {}x{} @ {}Hz{} | pos=({},{}) | scale={}% | rot={} | {}",
            idx + 1,
            m.name,
            m.width,
            m.height,
            m.refresh,
            exact,
            m.x,
            m.y,
            m.scale,
            m.orientation,
            hdr
        );
    }
    let start = logs.len().saturating_sub(15);
    let _ = writeln!(out, "Recent activity ({} lines):", logs.len() - start);
    for line in &logs[start..] {
        let _ = writeln!(out, "  {line}");
    }
    out
}

#[derive(Clone, Copy)]
pub(crate) enum EdidOpKind {
    Apply,
    Clear,
}

#[derive(Clone, Copy)]
pub(crate) enum IrOp {
    Check,
    Set(bool),
}

pub(crate) fn handle_drag_draft<T: Copy + PartialEq>(
    resp: &egui::Response,
    value: T,
    current: T,
    draft: &mut Option<T>,
    commit: impl FnOnce(T),
) {
    let should_commit = resp.drag_stopped()
        || resp.lost_focus()
        || (!resp.dragged() && !resp.has_focus() && resp.changed());
    if should_commit {
        if value != current {
            commit(value);
        }
        *draft = None;
    } else if resp.dragged() || resp.has_focus() || resp.changed() {
        *draft = Some(value);
    } else {
        *draft = None;
    }
}

impl App {
    fn new(
        ipc: IpcClient,
        initial: UiSnapshot,
        just_updated_version: Option<String>,
        egui_ctx: egui::Context,
    ) -> Self {
        let monitors = Vec::new();
        let rect = default_window_rect(&monitors);
        let bg_results: BgProbeSlot = Arc::new(Mutex::new(Vec::new()));
        let bg_tx = Arc::clone(&bg_results);
        let ctx_tx = egui_ctx.clone();
        std::thread::spawn(move || {
            let mon_res = display::capture().map_err(|e| format!("{e:#}"));
            bg_tx
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(BgProbeResult::Monitors(mon_res));
            ctx_tx.request_repaint();
            let nvapi_available = nvapi::is_available();
            let scaling_restore_task_ready = sys::scaling_restore_task_installed();
            let startup_on = sys::startup_enabled();
            bg_tx
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(BgProbeResult::StartupProbes {
                    nvapi_available,
                    scaling_restore_task_ready,
                    startup_on,
                });
            ctx_tx.request_repaint();
        });
        let initial_cfg = initial.cfg.unwrap_or_default();
        let hotkey_draft = initial_cfg.restore_hotkey.clone();
        let last_synced_hotkey = hotkey_draft.clone();
        *ipc.latest_cfg.lock().unwrap_or_else(|e| e.into_inner()) =
            (initial_cfg.clone(), initial.config_saved_revision);
        App {
            ipc_failures: 0,
            last_sync: Instant::now(),
            last_page: Page::Overview,
            settings_feedback: None,
            ipc,
            tray_ok: initial.tray_ok,
            cached_cfg: initial_cfg,
            cached_cfg_rev: initial.config_saved_revision,
            cached_display_rev: initial.display_revision,
            cached_status: initial.status,
            elevated: initial.elevated,
            scaling_restore_task_ready: false,
            scaling_restore_task_setup_pending: false,
            scaling_restore_task_setup_started: None,
            scaling_restore_task_setup_started_wall: None,
            last_scaling_restore_task_check: Instant::now(),
            page: Page::Overview,
            monitors,
            last_monitor_refresh: Instant::now(),
            last_monitor_error: None,
            pending_monitor_error: None,
            egui_ctx,
            bg_results,
            monitors_busy: true,
            monitors_refresh_queued: false,
            initial_monitors_loaded: false,
            startup_probe_busy: true,
            scaling_task_check_busy: false,
            pending_edid_report_refresh: false,
            edid_check_busy: false,
            edid_check_queued: false,
            edid_check_seq: 0,
            profile_op_busy: false,
            hz_edit_gen: Arc::new(Mutex::new(HashMap::new())),
            pending_profile_overwrite: None,
            pending_profile_delete: None,
            profile_warning: None,
            startup_on: false,
            hotkey_draft,
            last_synced_hotkey,
            hotkey_error: None,
            draft_poll_ms: None,
            draft_alt_tab_delay_s: None,
            draft_launch_timeout_s: None,
            draft_fs_delay_s: None,
            draft_profile_hz: None,
            cap_name: "desktop".into(),
            sim_name: "sim".into(),
            sim_hz: 300,
            sim_side_hz: 240,
            sim_max_hz: true,
            sim_w: 1920,
            sim_h: 1080,
            sim_mixed: false,
            sim_side_w: 1920,
            sim_side_h: 1080,
            update_checking: initial.update_checking,
            update_installing: initial.update_installing,
            update_available_version: initial.update_available_version,
            update_status: initial.update_status,
            just_updated_version,
            rule_id: String::new(),
            rule_exe: String::new(),
            rule_picked_path: None,
            rule_match_exact_path: false,
            rule_window_title: String::new(),
            rule_profile: String::new(),
            rule_launch: String::new(),
            rule_launch_args: String::new(),
            rule_pre_launch: String::new(),
            rule_post_exit: String::new(),
            rule_hdr: None,
            enforce_for_s: 0,
            rule_error: None,
            edit_rule_index: None,
            rule_revert: true,
            rule_alttab: false,
            last_ppp: 0.0,
            rule_isolate: false,
            rule_keep: None,
            rule_surround: false,
            rule_surround_w: 1920,
            rule_surround_h: 1080,
            rule_surround_hz: 240,
            rule_surround_bezel: 0,
            nvapi_available: false,
            surround_w: 1920,
            surround_h: 1080,
            surround_hz: 240,
            surround_bezel: 0,
            edid_report: None,
            edid_busy: false,
            edid_result: Arc::new(Mutex::new(None)),
            diagnostics_pending: false,
            capture_rect_exe: None,
            ir_busy: false,
            ir_auto_checked: false,
            ir_live_state: None,
            ir_result: Arc::new(Mutex::new(None)),
            surround_feedback: None,
            win_mode: 1,
            borderless: true,
            delay_ms: 0,
            rect,
            cached_logs: initial.logs.unwrap_or_default(),
            cached_log_count: initial.log_count,
        }
    }

    fn apply_snapshot(&mut self, snap: UiSnapshot) {
        self.tray_ok = snap.tray_ok;
        self.elevated = snap.elevated;
        if !has_pending_modifies(&self.ipc) {
            if let Some(cfg) = snap.cfg {
                if snap.config_saved_revision != self.cached_cfg_rev {
                    if cfg.restore_hotkey != self.last_synced_hotkey
                        && self.hotkey_draft == self.last_synced_hotkey
                    {
                        self.hotkey_draft.clone_from(&cfg.restore_hotkey);
                    }
                    self.last_synced_hotkey.clone_from(&cfg.restore_hotkey);
                    self.cached_cfg.clone_from(&cfg);
                    self.cached_cfg_rev = snap.config_saved_revision;
                    *self
                        .ipc
                        .latest_cfg
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = (cfg, snap.config_saved_revision);
                } else {
                    let mut latest = self
                        .ipc
                        .latest_cfg
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if latest.1 != snap.config_saved_revision {
                        *latest = (cfg, snap.config_saved_revision);
                    }
                }
            }
        }
        let status_changed = self.cached_status != snap.status;
        if status_changed {
            self.cached_status = snap.status;
        }
        let display_changed = snap.display_revision != self.cached_display_rev;
        if display_changed {
            self.cached_display_rev = snap.display_revision;
        }
        if display_changed || status_changed {
            self.refresh_monitors();
            self.last_monitor_refresh = Instant::now();
        }
        if let Some(logs) = snap.logs {
            if snap.logs_incremental {
                self.cached_logs.extend(logs);
                if self.cached_logs.len() > 300 {
                    let drop_n = self.cached_logs.len() - 300;
                    self.cached_logs.drain(..drop_n);
                }
            } else {
                self.cached_logs = logs;
            }
            self.cached_log_count = snap.log_count;
        }
        self.update_checking = snap.update_checking;
        self.update_installing = snap.update_installing;
        self.update_available_version = snap.update_available_version;
        self.update_status = snap.update_status;
    }

    fn sync_from_daemon(&mut self) -> bool {
        let include_logs = self.page == Page::Activity;
        let since_log_count = if include_logs && !self.cached_logs.is_empty() {
            self.cached_log_count
        } else {
            0
        };
        let queued = queue_sync(
            &self.ipc,
            include_logs,
            since_log_count,
            Some(self.cached_cfg_rev),
        );
        if queued {
            self.last_sync = Instant::now();
        }
        queued
    }

    fn spawn_ir_op(&mut self, op: IrOp) {
        let slot = Arc::clone(&self.ir_result);
        self.ir_busy = true;
        std::thread::spawn(move || {
            let res = match op {
                IrOp::Check => instant_replay::get_status().map_err(|e| format!("{e:#}")),
                IrOp::Set(enable) => instant_replay::set_enabled(enable)
                    .map(|_| enable)
                    .map_err(|e| format!("{e:#}")),
            };
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(res);
        });
    }

    fn refresh_monitors(&mut self) {
        if self.monitors_busy {
            self.monitors_refresh_queued = true;
            return;
        }
        self.monitors_busy = true;
        self.monitors_refresh_queued = false;
        let bg_tx = Arc::clone(&self.bg_results);
        let ctx_tx = self.egui_ctx.clone();
        std::thread::spawn(move || {
            let res = display::capture().map_err(|e| format!("{e:#}"));
            bg_tx
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(BgProbeResult::Monitors(res));
            ctx_tx.request_repaint();
        });
    }

    fn spawn_capture_profile(&mut self, name: String) {
        if self.profile_op_busy {
            return;
        }
        self.profile_op_busy = true;
        let bg_tx = Arc::clone(&self.bg_results);
        let ctx_tx = self.egui_ctx.clone();
        std::thread::spawn(move || {
            let res = display::capture()
                .map(|monitors| Profile {
                    name,
                    monitors,
                    confirmed: true,
                })
                .map_err(|e| format!("capture failed: {e:#}"));
            bg_tx
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(BgProbeResult::ProfileCaptured(res));
            ctx_tx.request_repaint();
        });
    }

    fn spawn_create_triple(&mut self, req: TripleRequest) {
        if self.profile_op_busy {
            return;
        }
        self.profile_op_busy = true;
        let bg_tx = Arc::clone(&self.bg_results);
        let ctx_tx = self.egui_ctx.clone();
        std::thread::spawn(move || {
            let res = if req.max_hz {
                display::sim_triple_max_hz(&req.name, req.cw, req.ch, req.sw, req.sh)
            } else if req.mixed {
                display::sim_triple_custom(
                    &req.name,
                    req.cw,
                    req.ch,
                    req.sw,
                    req.sh,
                    [req.side_hz, req.center_hz, req.side_hz],
                )
            } else {
                display::sim_triple(&req.name, req.cw, req.ch, req.center_hz)
            }
            .map_err(|e| format!("triple failed: {e:#}"));
            bg_tx
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(BgProbeResult::ProfileCaptured(res));
            ctx_tx.request_repaint();
        });
    }

    fn request_edid_check(&mut self) {
        if self.edid_check_busy {
            self.edid_check_queued = true;
            return;
        }
        self.edid_check_busy = true;
        self.edid_check_queued = false;
        self.edid_check_seq = self.edid_check_seq.wrapping_add(1);
        let seq = self.edid_check_seq;
        let monitors = self.monitors.clone();
        let w = self.surround_w;
        let h = self.surround_h;
        let hz = self.surround_hz;
        let bg_tx = Arc::clone(&self.bg_results);
        let ctx_tx = self.egui_ctx.clone();
        std::thread::spawn(move || {
            let edids = edid::read_connected_edids(&monitors);
            let report = edid::check_surround_timing_compatibility(&edids, w, h, hz);
            bg_tx
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(BgProbeResult::EdidReport { seq, report });
            ctx_tx.request_repaint();
        });
    }

    fn drain_bg_results(&mut self) {
        let items: Vec<BgProbeResult> = {
            let mut guard = self.bg_results.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *guard)
        };
        let mut requeue_monitors = false;
        let mut requeue_edid = false;
        for item in items {
            match item {
                BgProbeResult::Monitors(Ok(monitors)) => {
                    self.monitors_busy = false;
                    if !self.initial_monitors_loaded
                        && !monitors.is_empty()
                        && self.edit_rule_index.is_none()
                    {
                        self.rect = default_window_rect(&monitors);
                    }
                    self.initial_monitors_loaded = true;
                    self.monitors = monitors;
                    self.last_monitor_error = None;
                    self.pending_monitor_error = None;
                    if self.pending_edid_report_refresh && !self.monitors_refresh_queued {
                        self.pending_edid_report_refresh = false;
                        requeue_edid = true;
                    }
                    if self.monitors_refresh_queued {
                        requeue_monitors = true;
                    }
                }
                BgProbeResult::Monitors(Err(error)) => {
                    self.monitors_busy = false;
                    if !self.initial_monitors_loaded {
                        log_msg(
                            &self.ipc,
                            format!("could not read connected monitors: {error}"),
                        );
                        self.initial_monitors_loaded = true;
                    } else if self.last_monitor_error.as_deref() == Some(&error) {
                        // already logged
                    } else if self.pending_monitor_error.as_deref() == Some(&error) {
                        // Only log failures that persist across two refreshes; a single miss is
                        // the driver rebuilding display paths and fixes itself.
                        log_msg(&self.ipc, format!("monitor refresh failed: {error}"));
                        self.last_monitor_error = Some(error);
                        self.pending_monitor_error = None;
                    } else {
                        self.pending_monitor_error = Some(error);
                    }
                    if self.monitors_refresh_queued {
                        requeue_monitors = true;
                    }
                }
                BgProbeResult::StartupProbes {
                    nvapi_available,
                    scaling_restore_task_ready,
                    startup_on,
                } => {
                    self.startup_probe_busy = false;
                    self.nvapi_available = nvapi_available;
                    self.scaling_restore_task_ready = scaling_restore_task_ready;
                    self.startup_on = startup_on;
                }
                BgProbeResult::ProfileCaptured(res) => {
                    self.profile_op_busy = false;
                    match res {
                        Ok(profile) => {
                            let ipc = self.ipc.clone();
                            self.save_or_confirm_profile(&ipc, profile);
                        }
                        Err(msg) => log_msg(&self.ipc, msg),
                    }
                }
                BgProbeResult::EdidReport { seq, report } => {
                    self.edid_check_busy = false;
                    if seq == self.edid_check_seq {
                        self.edid_report = Some(report);
                    }
                    if self.edid_check_queued {
                        requeue_edid = true;
                    }
                }
                BgProbeResult::ScalingTaskReady(ready) => {
                    self.scaling_task_check_busy = false;
                    self.scaling_restore_task_ready = ready;
                    if self.scaling_restore_task_setup_pending && ready {
                        self.scaling_restore_task_setup_pending = false;
                        self.scaling_restore_task_setup_started = None;
                        self.scaling_restore_task_setup_started_wall = None;
                        self.surround_feedback = Some((
                            true,
                            i18n::text(
                                self.cached_cfg.language,
                                "Automatic scaling recovery is set up.",
                            )
                            .to_string(),
                        ));
                    }
                }
            }
        }
        if requeue_monitors {
            self.refresh_monitors();
        }
        if requeue_edid {
            self.request_edid_check();
        }
    }

    fn load_rule_for_edit(&mut self, index: usize, rule: &Rule) {
        self.edit_rule_index = Some(index);
        self.rule_id.clone_from(&rule.id);
        self.rule_exe.clone_from(&rule.exe);
        self.rule_picked_path.clone_from(&rule.exe_path);
        self.rule_match_exact_path = rule.exe_path.is_some();
        self.rule_window_title = rule.window_title.clone().unwrap_or_default();
        self.rule_profile.clone_from(&rule.profile);
        self.rule_launch = rule.launch.clone().unwrap_or_default();
        self.rule_launch_args = rule.launch_args.clone().unwrap_or_default();
        self.rule_pre_launch = rule.pre_launch.clone().unwrap_or_default();
        self.rule_post_exit = rule.post_exit.clone().unwrap_or_default();
        self.rule_hdr = rule.hdr;
        self.rule_revert = rule.revert_on_exit;
        self.rule_alttab = rule.restore_on_alt_tab;
        self.rule_isolate = rule.isolate;
        self.rule_keep.clone_from(&rule.keep_monitor);
        if let Some(sr) = &rule.surround {
            self.rule_surround = sr.enabled;
            self.rule_surround_w = sr.width;
            self.rule_surround_h = sr.height;
            self.rule_surround_hz = sr.refresh;
            self.rule_surround_bezel = sr.bezel_px;
        } else {
            self.rule_surround = false;
            self.rule_surround_w = 1920;
            self.rule_surround_h = 1080;
            self.rule_surround_hz = 240;
            self.rule_surround_bezel = 0;
        }
        self.win_mode = match &rule.window {
            None => 0,
            Some(WindowRule { rect: None, .. }) => 1,
            Some(WindowRule { rect: Some(_), .. }) => 2,
        };
        if let Some(window) = &rule.window {
            self.borderless = window.borderless;
            self.delay_ms = window.delay_ms;
            self.enforce_for_s = window.enforce_for_s;
            self.rect = window
                .rect
                .unwrap_or_else(|| default_window_rect(&self.monitors));
        } else {
            self.borderless = true;
            self.delay_ms = 0;
            self.enforce_for_s = 0;
            self.rect = default_window_rect(&self.monitors);
        }
        self.rule_error = None;
    }

    fn reset_rule_form(&mut self) {
        self.edit_rule_index = None;
        self.rule_id.clear();
        self.rule_exe.clear();
        self.rule_picked_path = None;
        self.rule_match_exact_path = false;
        self.rule_window_title.clear();
        self.rule_profile.clear();
        self.rule_launch.clear();
        self.rule_launch_args.clear();
        self.rule_pre_launch.clear();
        self.rule_post_exit.clear();
        self.rule_hdr = None;
        self.rule_error = None;
        self.rule_revert = true;
        self.rule_alttab = false;
        self.rule_isolate = false;
        self.rule_keep = None;
        self.rule_surround = false;
        self.rule_surround_w = 1920;
        self.rule_surround_h = 1080;
        self.rule_surround_hz = 240;
        self.rule_surround_bezel = 0;
        self.win_mode = 1;
        self.borderless = true;
        self.delay_ms = 0;
        self.enforce_for_s = 0;
        self.rect = default_window_rect(&self.monitors);
    }

    fn save_or_confirm_profile(&mut self, ipc: &IpcClient, profile: Profile) {
        if self.cached_cfg.profiles.contains_key(&profile.name) {
            self.pending_profile_overwrite = Some(profile);
        } else {
            modify(ipc, move |c| {
                c.profiles.insert(profile.name.clone(), profile);
            });
        }
    }
}

impl App {
    fn flush_settings_drafts(&mut self) {
        let poll = self
            .draft_poll_ms
            .take()
            .filter(|&v| v != self.cached_cfg.poll_ms);
        let alt = self
            .draft_alt_tab_delay_s
            .take()
            .filter(|&v| v != self.cached_cfg.alt_tab_delay_s);
        let launch = self
            .draft_launch_timeout_s
            .take()
            .filter(|&v| v != self.cached_cfg.launch_timeout_s);
        let fs_delay = self
            .draft_fs_delay_s
            .take()
            .filter(|&v| v != self.cached_cfg.fullscreen.delay_s);
        let prof_hz = self.draft_profile_hz.take().and_then(|(pn, idx, hz)| {
            let mon = self.cached_cfg.profiles.get(&pn)?.monitors.get(idx)?;
            if mon.refresh == hz {
                return None;
            }
            Some((pn, idx, hz, mon.clone()))
        });
        if poll.is_some() || alt.is_some() || launch.is_some() || fs_delay.is_some() {
            modify(&self.ipc, move |c| {
                if let Some(v) = poll {
                    c.poll_ms = v;
                }
                if let Some(v) = alt {
                    c.alt_tab_delay_s = v;
                }
                if let Some(v) = launch {
                    c.launch_timeout_s = v;
                }
                if let Some(v) = fs_delay {
                    c.fullscreen.delay_s = v;
                }
            });
        }
        if let Some((pn, idx, hz, mon)) = prof_hz {
            spawn_profile_hz_update(
                self.ipc.clone(),
                Arc::clone(&self.hz_edit_gen),
                pn,
                idx,
                mon,
                hz,
            );
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) {
            self.flush_settings_drafts();
            wait_pending_modifies(&self.ipc, Duration::from_secs(2));
            if !self.tray_ok {
                quit_timeout(&self.ipc, IpcRequest::Quit, Duration::from_secs(2));
            }
            return;
        }

        self.drain_bg_results();
        let sr = ctx.content_rect();
        if self.scaling_restore_task_setup_pending {
            if !self.scaling_task_check_busy
                && self.last_scaling_restore_task_check.elapsed() >= Duration::from_millis(1500)
            {
                self.last_scaling_restore_task_check = Instant::now();
                self.scaling_task_check_busy = true;
                let bg_tx = Arc::clone(&self.bg_results);
                let ctx_tx = self.egui_ctx.clone();
                std::thread::spawn(move || {
                    let ready = sys::scaling_restore_task_installed();
                    bg_tx
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(BgProbeResult::ScalingTaskReady(ready));
                    ctx_tx.request_repaint();
                });
            }
            if let Some(err) = self
                .scaling_restore_task_setup_started_wall
                .and_then(sys::scaling_restore_setup_error_since)
            {
                self.scaling_restore_task_setup_pending = false;
                self.scaling_restore_task_setup_started = None;
                self.scaling_restore_task_setup_started_wall = None;
                self.surround_feedback = Some((false, err));
            } else if self
                .scaling_restore_task_setup_started
                .is_some_and(|started| started.elapsed() >= Duration::from_secs(90))
            {
                self.scaling_restore_task_setup_pending = false;
                self.scaling_restore_task_setup_started = None;
                self.scaling_restore_task_setup_started_wall = None;
                self.surround_feedback = Some((
                    false,
                    i18n::text(
                        self.cached_cfg.language,
                        "Automatic scaling recovery setup did not complete.",
                    )
                    .to_string(),
                ));
            }
        }
        let ppp = ctx.pixels_per_point();
        if self.last_ppp <= 0.0 {
            self.last_ppp = ppp;
        } else if sr.width() > 0.0
            && sr.height() > 0.0
            && (sr.width() < 420.0 || sr.height() < 320.0 || (ppp - self.last_ppp).abs() > 0.01)
        {
            self.last_ppp = ppp;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                sr.width().max(420.0),
                sr.height().max(320.0),
            )));
            ctx.request_repaint_after(Duration::from_millis(200));
        }

        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(false));
        if let Some(maybe_snap) = take_pending_state(&self.ipc) {
            match maybe_snap {
                Some(snap) => {
                    self.ipc_failures = 0;
                    self.apply_snapshot(snap);
                }
                None => self.ipc_failures = self.ipc_failures.saturating_add(1),
            }
        }
        if let Some(resp) = take_pending_window_rect(&self.ipc) {
            let exe = self.capture_rect_exe.take().unwrap_or_default();
            let language = self.cached_cfg.language;
            match resp {
                Some(IpcResponse::WindowRect(Ok(Some(captured)))) => {
                    self.rect = captured;
                    self.rule_error = None;
                }
                Some(IpcResponse::WindowRect(Ok(None))) => {
                    self.rule_error = Some(if language == Language::Hungarian {
                        format!("Nem található látható ablak ehhez: {exe}.")
                    } else {
                        format!("No visible window found for {exe}.")
                    });
                }
                Some(IpcResponse::WindowRect(Err(e))) => self.rule_error = Some(e),
                _ => {
                    self.rule_error = Some(
                        i18n::text(language, "Could not reach background engine.").to_string(),
                    );
                }
            }
        }
        if let Some(maybe_snap) = take_pending_diagnostics(&self.ipc) {
            self.diagnostics_pending = false;
            if let Some(snap) = maybe_snap {
                if let Some(logs) = snap.logs {
                    self.cached_logs = logs;
                    self.cached_log_count = snap.log_count;
                }
            }
            let summary = build_diagnostics_summary(
                &self.cached_cfg,
                &self.monitors,
                &self.cached_status,
                self.elevated,
                self.tray_ok,
                &self.cached_logs,
            );
            ctx.copy_text(summary);
            let language = self.cached_cfg.language;
            self.settings_feedback = Some((
                true,
                i18n::text(language, "Diagnostics copied to clipboard.").to_string(),
            ));
        }
        let edid_done = self
            .edid_result
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some((kind, res)) = edid_done {
            self.edid_busy = false;
            let language = self.cached_cfg.language;
            match (kind, res) {
                (EdidOpKind::Apply, Ok(n)) if n > 0 => {
                    self.pending_edid_report_refresh = true;
                    self.refresh_monitors();
                    self.surround_feedback = Some((
                        true,
                        i18n::text(
                            language,
                            "EDID timings matched and display adapter restarted.",
                        )
                        .to_string(),
                    ));
                }
                (EdidOpKind::Apply, Ok(_)) => {
                    self.surround_feedback = Some((
                        true,
                        i18n::text(language, "All monitors already had matching EDID timings.")
                            .to_string(),
                    ));
                }
                (EdidOpKind::Clear, Ok(n)) if n > 0 => {
                    self.pending_edid_report_refresh = true;
                    self.refresh_monitors();
                    self.surround_feedback = Some((
                        true,
                        i18n::text(
                            language,
                            "EDID overrides removed and display adapter restarted.",
                        )
                        .to_string(),
                    ));
                }
                (EdidOpKind::Clear, Ok(_)) => {
                    self.surround_feedback = Some((
                        true,
                        i18n::text(language, "No EDID overrides were present.").to_string(),
                    ));
                }
                (_, Err(e)) => self.surround_feedback = Some((false, e)),
            }
        }

        let ir_done = self
            .ir_result
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(res) = ir_done {
            self.ir_busy = false;
            self.ir_live_state = Some(res);
        }

        let repaint_after = if self.edid_busy
            || self.edid_check_busy
            || self.profile_op_busy
            || self.ir_busy
            || self.monitors_busy
            || self.startup_probe_busy
            || self.scaling_task_check_busy
            || self.diagnostics_pending
            || self.capture_rect_exe.is_some()
            || self.ipc.sync_in_flight.load(Ordering::Acquire)
        {
            Duration::from_millis(120)
        } else if self.scaling_restore_task_setup_pending {
            Duration::from_millis(1500)
        } else if self.ipc_failures > 0 {
            Duration::from_secs(1)
        } else {
            idle_repaint_interval(focused)
        };
        ctx.request_repaint_after(repaint_after);

        if focused
            && matches!(self.page, Page::Overview | Page::Layouts)
            && self.last_monitor_refresh.elapsed() >= MONITOR_REFRESH_INTERVAL
        {
            self.refresh_monitors();
            self.last_monitor_refresh = Instant::now();
        }

        let page_changed = self.page != self.last_page;
        if page_changed {
            if self.page != Page::InstantReplay {
                self.ir_auto_checked = false;
            }
            self.last_page = self.page;
        }
        let dirty = self.ipc.dirty.load(Ordering::Acquire);
        if dirty || page_changed || self.last_sync.elapsed() >= SYNC_MIN_INTERVAL {
            if dirty {
                self.ipc.dirty.store(false, Ordering::Release);
                if !self.sync_from_daemon() {
                    self.ipc.dirty.store(true, Ordering::Release);
                }
            } else {
                self.sync_from_daemon();
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ipc = self.ipc.clone();
        let language = self.cached_cfg.language;

        egui::Panel::left("sim-display-navigation")
            .resizable(false)
            .exact_size(188.0)
            .show(ui, |ui| {
                ui.add_space(12.0);
                ui.heading("SIM DISPLAY");
                ui.small(i18n::text(language, "MONITOR CONTROL"));
                ui.add_space(18.0);
                ui.small(i18n::text(language, "WORKSPACE"));
                for (page, label) in [
                    (Page::Overview, i18n::text(language, "Overview")),
                    (Page::Layouts, i18n::text(language, "Display layouts")),
                    (Page::Games, i18n::text(language, "Game rules")),
                    (Page::WindowSizing, i18n::text(language, "Window sizing")),
                ] {
                    if ui
                        .selectable_label(self.page == page, label)
                        .on_hover_text(i18n::text(
                            language,
                            match page {
                                Page::Overview => "Your display setup at a glance",
                                Page::Layouts => "Preview and switch saved monitor arrangements",
                                Page::Games => "Configure display and window behavior for games",
                                Page::WindowSizing => {
                                    "Set up automatic and one-click window sizing profiles for games."
                                }
                                _ => "",
                            },
                        ))
                        .clicked()
                    {
                        self.page = page;
                    }
                }
                ui.add_space(12.0);
                ui.small(i18n::text(language, "EXTRAS"));
                for (page, label) in [
                    (Page::Automation, i18n::text(language, "Fullscreen automation")),
                    (Page::InstantReplay, i18n::text(language, "Instant Replay")),
                ] {
                    if ui
                        .selectable_label(self.page == page, label)
                        .on_hover_text(i18n::text(
                            language,
                            match page {
                                Page::Automation => "Control automatic monitor isolation",
                                Page::InstantReplay => {
                                    "Automatically turn NVIDIA Instant Replay on or off for selected games"
                                }
                                _ => "",
                            },
                        ))
                        .clicked()
                    {
                        self.page = page;
                    }
                }
                ui.add_space(12.0);
                ui.small(i18n::text(language, "PREFERENCES"));
                for (page, label) in [
                    (Page::Settings, i18n::text(language, "Settings")),
                    (Page::Activity, i18n::text(language, "Activity log")),
                ] {
                    if ui.selectable_label(self.page == page, label).clicked() {
                        self.page = page;
                    }
                }
                ui.add_space(24.0);
                ui.separator();
                if language == Language::Hungarian {
                    ui.label(format!(
                        "{} kijelző / {} profil",
                        self.monitors.len(),
                        self.cached_cfg.profiles.len()
                    ));
                } else {
                    ui.label(format!(
                        "{} monitors  /  {} profiles",
                        self.monitors.len(),
                        self.cached_cfg.profiles.len()
                    ));
                }
            });

        egui::CentralPanel::default().show(ui, |ui| {
            let (title, subtitle) = match self.page {
                Page::Overview => ("Overview", "Your display setup at a glance"),
                Page::Layouts => (
                    "Display layouts",
                    "Preview and switch saved monitor arrangements",
                ),
                Page::Games => (
                    "Game rules",
                    "Configure display and window behavior for games",
                ),
                Page::WindowSizing => (
                    "Window sizing",
                    "Set up automatic and one-click window sizing profiles for games.",
                ),
                Page::Automation => (
                    "Fullscreen automation",
                    "Control automatic monitor isolation",
                ),
                Page::InstantReplay => (
                    "Instant Replay",
                    "Automatically turn NVIDIA Instant Replay on or off for selected games",
                ),
                Page::Settings => ("Settings", "Tune startup and detection behavior"),
                Page::Activity => ("Activity log", "Recent actions and recovery messages"),
            };
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.heading(i18n::text(language, title));
                    ui.label(i18n::text(language, subtitle));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(i18n::text(language, "Quit")).clicked() {
                        self.flush_settings_drafts();
                        wait_pending_modifies(&ipc, Duration::from_secs(2));
                        quit_timeout(&ipc, IpcRequest::Quit, Duration::from_secs(2));
                        instant_replay::close_session();
                        std::process::exit(0);
                    }
                    if ui
                        .button(i18n::text(language, "Restore displays"))
                        .on_hover_text(i18n::text(
                            language,
                            "Restore the layout saved before the last automatic display change.",
                        ))
                        .clicked()
                    {
                        send_cmd(&ipc, IpcCmd::Revert);
                    }
                    let status_color = if self.cached_status == "idle" {
                        egui::Color32::from_rgb(116, 190, 145)
                    } else {
                        egui::Color32::from_rgb(245, 190, 90)
                    };
                    // Parent layout is right_to_left, so emit the label first and dot second.
                    ui.colored_label(status_color, i18n::status(language, &self.cached_status));
                    let (dot_rect, _) =
                        ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                    ui.painter()
                        .circle_filled(dot_rect.center(), 3.5_f32, status_color);
                });
            });
            ui.separator();
            if self.ipc_failures >= 3 {
                egui::Frame::group(ui.style())
                    .fill(egui::Color32::from_rgb(66, 36, 28))
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        egui::Color32::from_rgb(220, 120, 96),
                    ))
                    .show(ui, |ui| {
                        ui.colored_label(
                            egui::Color32::from_rgb(250, 175, 145),
                            i18n::text(language, "Reconnecting to background engine..."),
                        );
                    });
            }
            let config_error = self
                .ipc
                .last_config_error
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if let Some(err) = config_error {
                egui::Frame::group(ui.style())
                    .fill(egui::Color32::from_rgb(66, 36, 28))
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        egui::Color32::from_rgb(220, 120, 96),
                    ))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.colored_label(egui::Color32::from_rgb(250, 175, 145), err);
                            if ui.button(i18n::text(language, "Dismiss")).clicked() {
                                *self
                                    .ipc
                                    .last_config_error
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner()) = None;
                            }
                        });
                    });
            }
            if let Some(ver) = self.just_updated_version.clone() {
                egui::Frame::group(ui.style())
                    .fill(egui::Color32::from_rgb(24, 52, 42))
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        egui::Color32::from_rgb(86, 176, 132),
                    ))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let green = egui::Color32::from_rgb(132, 224, 174);
                            let (check_rect, _) = ui
                                .allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                            let cc = check_rect.center();
                            let stroke = egui::Stroke::new(1.8_f32, green);
                            let p = ui.painter();
                            p.line_segment(
                                [
                                    egui::pos2(cc.x - 4.0, cc.y + 0.5),
                                    egui::pos2(cc.x - 1.2, cc.y + 3.2),
                                ],
                                stroke,
                            );
                            p.line_segment(
                                [
                                    egui::pos2(cc.x - 1.2, cc.y + 3.2),
                                    egui::pos2(cc.x + 4.2, cc.y - 3.2),
                                ],
                                stroke,
                            );
                            let msg = i18n::text(language, "Updated to v{}").replace("{}", &ver);
                            ui.colored_label(green, msg);
                            if ui.button(i18n::text(language, "Dismiss")).clicked() {
                                self.just_updated_version = None;
                            }
                        });
                    });
            }
            if let Some(ver) = self.update_available_version.clone() {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.colored_label(
                            egui::Color32::from_rgb(116, 190, 145),
                            format!("{}: v{}", i18n::text(language, "Update available"), ver),
                        );
                        if self.update_installing {
                            ui.label(i18n::text(language, "Downloading and verifying update..."));
                        } else {
                            if ui.button(i18n::text(language, "Update now")).clicked() {
                                queue_state_action(&ipc, IpcRequest::InstallUpdate);
                            }
                            if ui.button(i18n::text(language, "Dismiss")).clicked() {
                                queue_state_action(&ipc, IpcRequest::DismissUpdate);
                            }
                            if self.update_status.as_deref()
                                == Some("Exit the active game before installing updates.")
                            {
                                ui.colored_label(
                                    egui::Color32::from_rgb(230, 180, 90),
                                    i18n::text(
                                        language,
                                        "Exit the active game before installing updates.",
                                    ),
                                );
                            }
                        }
                    });
                });
            }

            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if self.page == Page::Overview {
                        self.overview_page(ui);
                    }

                    // ------------------------------------------------ settings
                    if self.page == Page::Settings {
                        self.settings_page(ui);
                    }

                    // ------------------------------------------------ auto fullscreen
                    if self.page == Page::Automation {
                        self.automation_page(ui);
                    }

                    if self.page == Page::InstantReplay {
                        self.instant_replay_page(ui);
                    }

                    // ------------------------------------------------ monitors
                    if self.page == Page::Layouts {
                        self.layouts_page(ui);
                    }

                    // ------------------------------------------ window sizing page
                    if self.page == Page::WindowSizing {
                        self.window_sizing_page(ui);
                    }

                    // ------------------------------------------------ rules
                    if self.page == Page::Games {
                        self.games_page(ui);
                    }

                    // ------------------------------------------------ log
                    if self.page == Page::Activity {
                        self.activity_page(ui);
                    }
                });
        });
    }
}

fn app_icon() -> egui::IconData {
    egui::IconData {
        rgba: include_bytes!("../../../assets/icon-64.rgba").to_vec(),
        width: 64,
        height: 64,
    }
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2)
        .find_map(|pair| (pair[0] == flag).then(|| pair[1].clone()))
}

fn run_ui_process(args: &[String]) -> Result<(), eframe::Error> {
    if !sys::ui_single_instance() {
        sys::focus_existing_ui_window();
        return Ok(());
    }
    let Some(pipe_name) = arg_value(args, "--pipe").filter(|p| p.starts_with(r"\\.\pipe\")) else {
        return Ok(());
    };
    let Ok(token) = std::env::var(sys::IPC_TOKEN_ENV) else {
        return Ok(());
    };
    std::env::remove_var(sys::IPC_TOKEN_ENV);
    if token.is_empty() {
        return Ok(());
    }
    let just_updated_version = arg_value(args, "--updated-version");
    let ipc = new_ipc_client(pipe_name, token);
    let Some(IpcResponse::State(initial)) = ipc_call(
        &ipc,
        &IpcRequest::GetState {
            include_logs: false,
            since_log_count: 0,
            since_cfg_rev: None,
        },
    ) else {
        return Ok(());
    };

    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1080.0, 820.0])
            .with_min_inner_size([640.0, 480.0])
            .with_visible(true)
            .with_icon(app_icon())
            .with_title(sys::WINDOW_TITLE),
        ..Default::default()
    };
    struct IrSessionGuard;
    impl Drop for IrSessionGuard {
        fn drop(&mut self) {
            sim_display::instant_replay::close_session();
        }
    }
    let _ir_guard = IrSessionGuard;
    let res = eframe::run_native(
        sys::WINDOW_TITLE,
        opts,
        Box::new(move |cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.selection.bg_fill = egui::Color32::from_rgb(34, 111, 101);
            visuals.widgets.active.bg_fill = egui::Color32::from_rgb(43, 139, 125);
            visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(42, 55, 62);
            cc.egui_ctx.set_visuals(visuals);
            Ok(Box::new(App::new(
                ipc,
                *initial,
                just_updated_version,
                cc.egui_ctx.clone(),
            )))
        }),
    );
    if res.is_ok() {
        instant_replay::close_session();
        std::process::exit(0);
    }
    res
}

fn run_resident_process(args: &[String]) -> Result<(), eframe::Error> {
    let tray_flag = args.iter().any(|a| a == "--tray");
    let reopen_flag = args.iter().any(|a| a == "--reopen");
    let elevated_restart = args.iter().any(|a| a == "--elevated");

    if !sys::single_instance(elevated_restart) {
        sys::show_main_window(false);
        return Ok(());
    }

    let shared = engine::new_shared();
    match sys::secure_startup_task() {
        Ok(true) => engine::log(
            &shared,
            "removed the administrator startup task because its program folder is not protected; install with the setup program to enable it again",
        ),
        Ok(false) => {}
        Err(e) => engine::log(&shared, format!("could not check the startup task: {e:#}")),
    }
    let just_updated_version = updater::take_post_update_banner();
    if let Some(ver) = &just_updated_version {
        engine::log(&shared, format!("updated to v{ver}"));
    }
    let mut failed_update = None;
    match updater::take_update_result() {
        Ok(Some(result)) if !result.success => {
            engine::log(
                &shared,
                format!("update to v{} failed: {}", result.version, result.message),
            );
            failed_update = Some(result.version);
        }
        Ok(Some(_)) | Ok(None) => {}
        Err(e) => engine::log(&shared, format!("could not read update result: {e:#}")),
    }
    let start_hidden = !reopen_flag && (tray_flag || engine::lock(&shared).cfg.start_hidden);
    let tray_ok = Arc::new(AtomicBool::new(false));
    let updates = new_update_handle();
    // A declined admin prompt must not start the same automatic update again.
    updates
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .auto_failed_version = failed_update;
    let Ok((ui_pipe, ipc_token)) =
        start_ipc_server(shared.clone(), tray_ok.clone(), updates.clone())
    else {
        return Ok(());
    };
    sys::set_ipc_token(ipc_token);

    let updates_for_idle = updates.clone();
    engine::set_on_idle_hook(move || {
        let (lock, cvar) = &*updates_for_idle;
        {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.wake_requested = true;
        }
        cvar.notify_all();
    });
    sim_display::updater::cleanup_stale_stage_dirs();
    let engine_handle = engine::spawn(shared.clone());
    spawn_update_worker(shared.clone(), tray_ok.clone(), updates);
    sim_display::cpu_diag::start_if_enabled(shared.clone());

    let ui_pipe_on_ready = ui_pipe.clone();
    tray::run_on_current_thread(shared, tray_ok, ui_pipe, move || {
        if !start_hidden {
            sys::open_ui_window(&ui_pipe_on_ready, just_updated_version.as_deref());
        }
    });
    engine::request_stop();
    let _ = engine_handle.join();
    Ok(())
}

fn main() -> Result<(), eframe::Error> {
    sim_display::init_process();
    let args: Vec<String> = std::env::args().collect();
    if let Some(index) = args
        .iter()
        .position(|arg| arg == "--setup-scaling-restore-task")
    {
        let expected_user = args.get(index + 1).map(String::as_str).unwrap_or_default();
        if let Err(e) = sys::install_scaling_restore_task(expected_user) {
            sys::show_error_dialog(&format!(
                "Could not set up automatic scaling recovery:\n\n{e:#}"
            ));
        }
        return Ok(());
    }
    if args
        .iter()
        .any(|arg| arg == "--remove-scaling-restore-task")
    {
        if let Err(e) = sys::remove_scaling_restore_task() {
            sys::show_error_dialog(&format!(
                "Could not remove automatic scaling recovery:\n\n{e:#}"
            ));
        }
        return Ok(());
    }
    if let Some(index) = args.iter().position(|arg| arg == "--nvidia-scaling-helper") {
        let request_path = args
            .get(index + 1)
            .map(|path| std::path::Path::new(path.as_str()));
        let result = request_path
            .ok_or_else(|| anyhow::anyhow!("NVIDIA scaling helper request path is missing"))
            .and_then(sim_display::nvapi::run_scaling_helper);
        if let Err(e) = result {
            sys::append_scaling_helper_log(&format!("scaling helper entry failed: {e:#}"));
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.iter().any(|a| a == "--ui") {
        sim_display::cpu_diag::register_current_thread("gui-ui");
        run_ui_process(&args)
    } else {
        sim_display::cpu_diag::register_current_thread("tray-host");
        run_resident_process(&args)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        default_window_rect, idle_repaint_interval, process_name, profile_is_in_use,
        valid_window_rect, yes_no,
    };
    use sim_display::config::{Config, Language, Rule};
    use sim_display::display::MonitorState;
    use std::time::Duration;

    #[test]
    fn idle_repaints_slow_down_when_unfocused() {
        assert_eq!(idle_repaint_interval(true), Duration::from_secs(5));
        assert_eq!(idle_repaint_interval(false), Duration::from_secs(10));
    }

    #[test]
    fn executable_picker_accepts_exe_paths_and_returns_process_name() {
        assert_eq!(
            process_name(r"C:\Games\Example\game.EXE"),
            Some("game.EXE".into())
        );
        assert_eq!(process_name("game.exe"), Some("game.exe".into()));
        assert_eq!(process_name("game.txt"), None);
        assert_eq!(process_name(""), None);
    }

    #[test]
    fn profile_cannot_be_deleted_while_a_rule_references_it() {
        let config = Config {
            rules: vec![Rule {
                id: String::new(),
                exe_path: None,
                window_title: None,
                launch_args: None,
                pre_launch: None,
                post_exit: None,
                hdr: None,
                exe: "game.exe".into(),
                profile: "sim".into(),
                revert_on_exit: true,
                enabled: true,
                window: None,
                launch: None,
                isolate: false,
                keep_monitor: None,
                restore_on_alt_tab: false,
                surround: None,
            }],
            ..Config::default()
        };
        assert!(profile_is_in_use(&config, "sim"));
        assert!(!profile_is_in_use(&config, "desktop"));
    }

    #[test]
    fn custom_window_rect_requires_positive_size_and_non_overflowing_edges() {
        assert!(valid_window_rect([0, 0, 1920, 1080]));
        assert!(valid_window_rect([-1920, -100, 1920, 1080]));
        assert!(!valid_window_rect([0, 0, 0, 1080]));
        assert!(!valid_window_rect([0, 0, 1920, -1]));
        assert!(!valid_window_rect([i32::MAX, 0, 1, 1080]));
        assert!(!valid_window_rect([0, i32::MAX, 1920, 1]));
    }

    #[test]
    fn new_window_rect_defaults_to_the_current_desktop_bounds() {
        let monitors = vec![
            MonitorState {
                device_path: "left".into(),
                name: "Left".into(),
                x: -1920,
                y: 0,
                width: 1920,
                height: 1080,
                refresh: 60,
                refresh_exact: None,
                scale: 100,
                orientation: 0,
                hdr: None,
            },
            MonitorState {
                device_path: "main".into(),
                name: "Main".into(),
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
                refresh: 144,
                refresh_exact: None,
                scale: 100,
                orientation: 0,
                hdr: None,
            },
        ];
        assert_eq!(default_window_rect(&monitors), [-1920, 0, 4480, 1440]);
        assert_eq!(default_window_rect(&[]), [0, 0, 1920, 1080]);
    }

    #[test]
    fn game_rule_summary_booleans_follow_the_selected_language() {
        assert_eq!(yes_no(Language::English, true), "Yes");
        assert_eq!(yes_no(Language::English, false), "No");
        assert_eq!(yes_no(Language::Hungarian, true), "Igen");
        assert_eq!(yes_no(Language::Hungarian, false), "Nem");
    }
}
