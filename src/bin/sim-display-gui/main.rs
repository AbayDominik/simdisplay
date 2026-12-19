#![windows_subsystem = "windows"]
mod ipc;
mod monitor_map;
mod update_worker;

use eframe::egui;
use ipc::{
    ipc_call, log_msg, modify, new_ipc_client, send_cmd, start_ipc_server, IpcClient, IpcCmd,
    IpcRequest, IpcResponse, UiSnapshot,
};
use monitor_map::monitor_map;
use sim_display::config::{self, Config, FullscreenRule, Language, Rule, SurroundRule, WindowRule};
use sim_display::display::{self, MonitorState, Profile};
use sim_display::edid;
use sim_display::engine;
use sim_display::layout;
use sim_display::nvapi;
use sim_display::updater;
use sim_display::{i18n, sys, tray};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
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
    Settings,
    Activity,
}

struct App {
    ipc: IpcClient,
    tray_ok: bool,
    cached_cfg: Config,
    cached_cfg_rev: u64,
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
    pending_profile_overwrite: Option<Profile>,
    pending_profile_delete: Option<String>,
    profile_warning: Option<&'static str>,
    startup_on: bool,
    hotkey_draft: String,
    last_synced_hotkey: String,
    hotkey_error: Option<&'static str>,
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
    pending_confirm: Option<(String, u64)>,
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

impl App {
    fn new(ipc: IpcClient, initial: UiSnapshot, just_updated_version: Option<String>) -> Self {
        let monitors = match display::capture() {
            Ok(monitors) => monitors,
            Err(e) => {
                log_msg(&ipc, format!("could not read connected monitors: {e:#}"));
                Vec::new()
            }
        };
        let rect = default_window_rect(&monitors);
        let initial_cfg = initial.cfg.unwrap_or_default();
        let hotkey_draft = initial_cfg.restore_hotkey.clone();
        let last_synced_hotkey = hotkey_draft.clone();
        *ipc.latest_cfg.lock().unwrap_or_else(|e| e.into_inner()) = initial_cfg.clone();
        App {
            ipc_failures: 0,
            last_sync: Instant::now(),
            last_page: Page::Overview,
            settings_feedback: None,
            ipc,
            tray_ok: initial.tray_ok,
            cached_cfg: initial_cfg,
            cached_cfg_rev: initial.config_saved_revision,
            cached_status: initial.status,
            elevated: initial.elevated,
            scaling_restore_task_ready: sys::scaling_restore_task_installed(),
            scaling_restore_task_setup_pending: false,
            scaling_restore_task_setup_started: None,
            scaling_restore_task_setup_started_wall: None,
            last_scaling_restore_task_check: Instant::now(),
            page: Page::Overview,
            monitors,
            last_monitor_refresh: Instant::now(),
            last_monitor_error: None,
            pending_monitor_error: None,
            pending_profile_overwrite: None,
            pending_profile_delete: None,
            profile_warning: None,
            startup_on: sys::startup_enabled(),
            hotkey_draft,
            last_synced_hotkey,
            hotkey_error: None,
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
            pending_confirm: initial.pending_confirm,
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
            nvapi_available: nvapi::is_available(),
            surround_w: 1920,
            surround_h: 1080,
            surround_hz: 240,
            surround_bezel: 0,
            edid_report: None,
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
        self.pending_confirm = snap.pending_confirm;
        if let Some(cfg) = snap.cfg {
            if snap.config_saved_revision != self.cached_cfg_rev {
                if cfg.restore_hotkey != self.last_synced_hotkey
                    && self.hotkey_draft == self.last_synced_hotkey
                {
                    self.hotkey_draft = cfg.restore_hotkey.clone();
                }
                self.last_synced_hotkey = cfg.restore_hotkey.clone();
                self.cached_cfg = cfg.clone();
                self.cached_cfg_rev = snap.config_saved_revision;
                *self
                    .ipc
                    .latest_cfg
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = cfg;
            }
        }
        if self.cached_status != snap.status {
            self.cached_status = snap.status;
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

    fn sync_from_daemon(&mut self) {
        let include_logs = self.page == Page::Activity;
        let since_log_count = if include_logs && !self.cached_logs.is_empty() {
            self.cached_log_count
        } else {
            0
        };
        match ipc_call(
            &self.ipc,
            &IpcRequest::GetState {
                include_logs,
                since_log_count,
                since_cfg_rev: Some(self.cached_cfg_rev),
            },
        ) {
            Some(IpcResponse::State(snap)) => {
                self.ipc_failures = 0;
                self.apply_snapshot(*snap);
            }
            None => {
                self.ipc_failures = self.ipc_failures.saturating_add(1);
            }
            _ => {}
        }
        self.last_sync = Instant::now();
    }

    fn refresh_monitors(&mut self) {
        match display::capture() {
            Ok(monitors) => {
                self.monitors = monitors;
                self.last_monitor_error = None;
                self.pending_monitor_error = None;
            }
            Err(e) => {
                let error = format!("{e:#}");
                if self.last_monitor_error.as_deref() == Some(&error) {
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
            }
        }
    }

    fn load_rule_for_edit(&mut self, index: usize, rule: &Rule) {
        self.edit_rule_index = Some(index);
        self.rule_id = rule.id.clone();
        self.rule_exe = rule.exe.clone();
        self.rule_picked_path = rule.exe_path.clone();
        self.rule_match_exact_path = rule.exe_path.is_some();
        self.rule_window_title = rule.window_title.clone().unwrap_or_default();
        self.rule_profile = rule.profile.clone();
        self.rule_launch = rule.launch.clone().unwrap_or_default();
        self.rule_launch_args = rule.launch_args.clone().unwrap_or_default();
        self.rule_pre_launch = rule.pre_launch.clone().unwrap_or_default();
        self.rule_post_exit = rule.post_exit.clone().unwrap_or_default();
        self.rule_hdr = rule.hdr;
        self.rule_revert = rule.revert_on_exit;
        self.rule_alttab = rule.restore_on_alt_tab;
        self.rule_isolate = rule.isolate;
        self.rule_keep = rule.keep_monitor.clone();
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
            if let Some(rect) = window.rect {
                self.rect = rect;
            }
        } else {
            self.enforce_for_s = 0;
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

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) {
            if !self.tray_ok {
                let _ = ipc_call(&self.ipc, &IpcRequest::Quit);
            }
            return;
        }

        let sr = ctx.content_rect();
        if self.scaling_restore_task_setup_pending
            && self.last_scaling_restore_task_check.elapsed() >= Duration::from_millis(500)
        {
            self.last_scaling_restore_task_check = Instant::now();
            self.scaling_restore_task_ready = sys::scaling_restore_task_installed();
            if self.scaling_restore_task_ready {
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
            } else if let Some(err) = self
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
        let repaint_after = if self.scaling_restore_task_setup_pending {
            Duration::from_millis(500)
        } else if self.pending_confirm.is_some() || self.ipc_failures > 0 {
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
            self.last_page = self.page;
        }
        let dirty = self.ipc.dirty.swap(false, Ordering::AcqRel);
        if dirty
            || page_changed
            || self.last_sync.elapsed() >= SYNC_MIN_INTERVAL
            || (self.pending_confirm.is_some()
                && self.last_sync.elapsed() >= Duration::from_millis(250))
        {
            self.sync_from_daemon();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ipc = self.ipc.clone();
        let tray_ok = self.tray_ok;
        let elevated = self.elevated;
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
                    (
                        Page::Automation,
                        i18n::text(language, "Fullscreen automation"),
                    ),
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
                                Page::Automation => "Control automatic monitor isolation",
                                Page::Settings => "Tune startup and detection behavior",
                                Page::Activity => "Recent actions and recovery messages",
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
                Page::Games => ("Game rules", "Configure display and window behavior for games"),
                Page::WindowSizing => (
                    "Window sizing",
                    "Set up automatic and one-click window sizing profiles for games.",
                ),
                Page::Automation => (
                    "Fullscreen automation",
                    "Control automatic monitor isolation",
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
                        let _ = ipc_call(&ipc, &IpcRequest::Quit);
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
            if let Some((prof_name, secs_left)) = self.pending_confirm.clone() {
                egui::Frame::group(ui.style())
                    .fill(egui::Color32::from_rgb(60, 48, 22))
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        egui::Color32::from_rgb(235, 185, 78),
                    ))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.colored_label(
                                egui::Color32::from_rgb(250, 212, 120),
                                format!(
                                    "{} '{}' ({}s)",
                                    i18n::text(
                                        language,
                                        "Profile unconfirmed — confirm to keep this layout:"
                                    ),
                                    prof_name,
                                    secs_left
                                ),
                            );
                            if ui
                                .button(i18n::text(language, "Confirm layout"))
                                .clicked()
                            {
                                send_cmd(&ipc, IpcCmd::ConfirmProfile(prof_name));
                            }
                            if ui.button(i18n::text(language, "Revert now")).clicked() {
                                send_cmd(&ipc, IpcCmd::Revert);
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
                            let msg = i18n::text(language, "Updated to v{}").replace("{}", &ver);
                            ui.colored_label(
                                egui::Color32::from_rgb(132, 224, 174),
                                format!("✓ {msg}"),
                            );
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
                                if let Some(IpcResponse::State(snap)) =
                                    ipc_call(&ipc, &IpcRequest::InstallUpdate)
                                {
                                    self.apply_snapshot(*snap);
                                }
                            }
                            if ui.button(i18n::text(language, "Dismiss")).clicked() {
                                if let Some(IpcResponse::State(snap)) =
                                    ipc_call(&ipc, &IpcRequest::DismissUpdate)
                                {
                                    self.apply_snapshot(*snap);
                                }
                            }
                        }
                    });
                });
            }

            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if self.page == Page::Overview {
                        if self.cached_cfg.profiles.is_empty() {
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.heading(i18n::text(
                                    language,
                                    "Set up your first display profile",
                                ));
                                ui.label(i18n::text(
                                    language,
                                    "No Rust or command-line setup is needed. Start here:",
                                ));
                                ui.add_space(6.0);
                                ui.label(i18n::text(
                                    language,
                                    "1. Save your current desktop so you can restore it later.",
                                ));
                                ui.horizontal(|ui| {
                                    ui.text_edit_singleline(&mut self.cap_name);
                                    if ui.button(i18n::text(language, "Capture desktop")).clicked()
                                        && !self.cap_name.trim().is_empty()
                                    {
                                        match display::capture() {
                                            Ok(monitors) => {
                                                let name = self.cap_name.trim().to_string();
                                                modify(&ipc, move |c| {
                                                    c.profiles.insert(
                                                        name.clone(),
                                                        Profile {
                                                        name,
                                                        monitors,
                                                        confirmed: true,
                                                    },
                                                    );
                                                });
                                            }
                                            Err(e) => {
                                                log_msg(&ipc, format!("capture failed: {e:#}"))
                                            }
                                        }
                                    }
                                });
                                if self.monitors.len() == 3 {
                                    ui.label(i18n::text(
                                        language,
                                        "2. Optionally create a three-screen game layout.",
                                    ));
                                    ui.horizontal(|ui| {
                                        ui.text_edit_singleline(&mut self.sim_name);
                                        ui.checkbox(
                                            &mut self.sim_max_hz,
                                            i18n::text(language, "Max Hz per monitor"),
                                        );
                                        if ui
                                            .button(i18n::text(language, "Create triple profile"))
                                            .clicked()
                                            && !self.sim_name.trim().is_empty()
                                        {
                                            let res = if self.sim_max_hz {
                                                display::sim_triple_max_hz(
                                                    self.sim_name.trim(),
                                                    self.sim_w,
                                                    self.sim_h,
                                                    self.sim_w,
                                                    self.sim_h,
                                                )
                                            } else {
                                                display::sim_triple(
                                                    self.sim_name.trim(),
                                                    self.sim_w,
                                                    self.sim_h,
                                                    self.sim_hz,
                                                )
                                            };
                                            match res {
                                                Ok(profile) => {
                                                    let name = self.sim_name.trim().to_string();
                                                    modify(&ipc, move |c| {
                                                        c.profiles.insert(name, profile);
                                                    });
                                                }
                                                Err(e) => {
                                                    log_msg(&ipc, format!("triple failed: {e:#}"))
                                                }
                                            }
                                        }
                                    });
                                }
                                ui.label(i18n::text(
                                    language,
                                    "3. Add a game rule to switch layouts automatically.",
                                ));
                                if ui.button(i18n::text(language, "Set up a game rule")).clicked()
                                {
                                    self.page = Page::Games;
                                }
                            });
                            ui.add_space(12.0);
                        }
                        let style = ui.style().clone();
                        ui.columns(4, |columns| {
                            let metrics = [
                                ("CONNECTED DISPLAYS", self.monitors.len().to_string()),
                                ("SAVED LAYOUTS", self.cached_cfg.profiles.len().to_string()),
                                ("GAME RULES", self.cached_cfg.rules.len().to_string()),
                                (
                                    "GAME WATCHER",
                                    i18n::text(
                                        language,
                                        if self.cached_cfg.watcher_enabled {
                                            "On"
                                        } else {
                                            "Off"
                                        },
                                    )
                                    .to_string(),
                                ),
                            ];
                            for (column, (label, value)) in columns.iter_mut().zip(metrics) {
                                egui::Frame::group(&style).show(column, |ui| {
                                    ui.small(i18n::text(language, label));
                                    ui.heading(value);
                                });
                            }
                        });
                        ui.add_space(12.0);
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.heading(i18n::text(language, "Current monitor arrangement"));
                                if ui.button(i18n::text(language, "Refresh")).clicked() {
                                    self.refresh_monitors();
                                }
                            });
                            ui.add_space(8.0);
                            monitor_map(ui, &self.monitors, 220.0, "overview-live", language);
                            ui.small(i18n::text(
                                language,
                                "Gold outline marks the primary display. Hover over a screen for details.",
                            ));
                            ui.horizontal_wrapped(|ui| {
                                for (index, monitor) in self.monitors.iter().enumerate() {
                                    if index > 0 {
                                        ui.weak("|");
                                    }
                                    ui.label(format!(
                                        "{}  {} x {} @ {} Hz",
                                        monitor.name, monitor.width, monitor.height, monitor.refresh
                                    ));
                                }
                            });
                        });
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if ui.button(i18n::text(language, "Manage layouts")).clicked() {
                                self.page = Page::Layouts;
                            }
                            if ui.button(i18n::text(language, "Configure game rules")).clicked() {
                                self.page = Page::Games;
                            }
                            if ui
                                .button(i18n::text(language, "Set up fullscreen automation"))
                                .clicked()
                            {
                                self.page = Page::Automation;
                            }
                            if !elevated {
                                ui.label(i18n::text(
                                    language,
                                    "Some games may need administrator access.",
                                ));
                            }
                        });
                        if !elevated {
                            ui.horizontal(|ui| {
                                ui.label(i18n::text(language, "Not running as administrator."));
                                if ui
                                    .button(i18n::text(language, "Restart as administrator"))
                                    .clicked()
                                {
                                    match sys::restart_as_admin() {
                                        Ok(()) => {
                                            let _ = ipc_call(&ipc, &IpcRequest::QuitWithoutRevert);
                                            std::process::exit(0);
                                        }
                                        Err(e) => log_msg(&ipc, format!("{e:#}")),
                                    }
                                }
                            });
                        }
                        if tray_ok {
                            ui.small(i18n::text(
                                language,
                                "Closing this window hides it in the system tray.",
                            ));
                        }
                    }

                    // ------------------------------------------------ settings
                    if self.page == Page::Settings {
                        egui::CollapsingHeader::new(i18n::text(language, "General"))
                            .default_open(true)
                            .show(ui, |ui| {
                                let mut selected_language = language;
                                egui::ComboBox::from_label(i18n::text(language, "Language"))
                                    .selected_text(i18n::text(
                                        language,
                                        match language {
                                            Language::English => "English",
                                            Language::Hungarian => "Hungarian",
                                        },
                                    ))
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut selected_language,
                                            Language::English,
                                            i18n::text(language, "English"),
                                        );
                                        ui.selectable_value(
                                            &mut selected_language,
                                            Language::Hungarian,
                                            i18n::text(language, "Hungarian"),
                                        );
                                    });
                                if selected_language != language {
                                    modify(&ipc, |c| c.language = selected_language);
                                }
                                let mut watch = self.cached_cfg.watcher_enabled;
                                if ui
                                    .checkbox(&mut watch, i18n::text(language, "Watch for games"))
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Monitor configured games and fullscreen apps for automatic actions.",
                                    ))
                                    .changed()
                                {
                                    modify(&ipc, |c| c.watcher_enabled = watch);
                                }
                                let mut hidden = self.cached_cfg.start_hidden;
                                if ui
                                    .checkbox(
                                        &mut hidden,
                                        i18n::text(language, "Start hidden in the tray"),
                                    )
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Start with the main window hidden; the tray icon remains available.",
                                    ))
                                    .changed()
                                {
                                    modify(&ipc, |c| c.start_hidden = hidden);
                                }
                                let mut st = self.startup_on;
                                if ui
                                    .checkbox(&mut st, i18n::text(language, "Start with Windows"))
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Register Sim Display to start automatically when you sign in.",
                                    ))
                                    .changed()
                                {
                                    match sys::set_startup(st) {
                                        Ok(msg) => log_msg(&ipc, msg),
                                        Err(e) => log_msg(&ipc, format!("startup: {e:#}")),
                                    }
                                    self.startup_on = sys::startup_enabled();
                                }
                                let mut cu = self.cached_cfg.check_updates;
                                if ui
                                    .checkbox(
                                        &mut cu,
                                        i18n::text(language, "Check for updates on startup"),
                                    )
                                    .changed()
                                {
                                    modify(&ipc, |c| c.check_updates = cu);
                                }
                                let mut au = self.cached_cfg.auto_update;
                                if ui
                                    .checkbox(
                                        &mut au,
                                        i18n::text(
                                            language,
                                            "Automatically install updates when idle",
                                        ),
                                    )
                                    .changed()
                                {
                                    modify(&ipc, |c| c.auto_update = au);
                                }
                                ui.horizontal(|ui| {
                                    if ui
                                        .add_enabled(
                                            !self.update_checking && !self.update_installing,
                                            egui::Button::new(i18n::text(
                                                language,
                                                "Check for updates now",
                                            )),
                                        )
                                        .clicked()
                                    {
                                        if let Some(IpcResponse::State(snap)) =
                                            ipc_call(&ipc, &IpcRequest::CheckUpdates)
                                        {
                                            self.apply_snapshot(*snap);
                                        }
                                    }
                                    if let Some(m) = &self.update_status {
                                        let rendered = match m.as_str() {
                                            "Checking for updates..." => {
                                                i18n::text(language, "Checking for updates...")
                                                    .to_string()
                                            }
                                            "Downloading and verifying update..." => i18n::text(
                                                language,
                                                "Downloading and verifying update...",
                                            )
                                            .to_string(),
                                            "Up to date" => {
                                                i18n::text(language, "Up to date").to_string()
                                            }
                                            _ => {
                                                if let Some(rest) =
                                                    m.strip_prefix("Update failed: ")
                                                {
                                                    format!(
                                                        "{}{rest}",
                                                        i18n::text(language, "Update failed: ")
                                                    )
                                                } else if let Some(rest) =
                                                    m.strip_prefix("Update check failed: ")
                                                {
                                                    format!(
                                                        "{}{rest}",
                                                        i18n::text(
                                                            language,
                                                            "Update check failed: "
                                                        )
                                                    )
                                                } else {
                                                    m.clone()
                                                }
                                            }
                                        };
                                        ui.label(rendered);
                                    } else {
                                        ui.small(format!("v{}", updater::CURRENT_VERSION));
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label(i18n::text(language, "Emergency restore hotkey"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Global shortcut that immediately restores displays (e.g. Ctrl+Alt+Shift+R). Leave empty to disable.",
                                        ));
                                    ui.text_edit_singleline(&mut self.hotkey_draft);
                                    if ui.button(i18n::text(language, "Apply hotkey")).clicked() {
                                        let trimmed = self.hotkey_draft.trim().to_string();
                                        if trimmed.is_empty()
                                            || config::parse_hotkey(&trimmed).is_some()
                                        {
                                            self.hotkey_error = None;
                                            self.hotkey_draft = trimmed.clone();
                                            modify(&ipc, move |c| c.restore_hotkey = trimmed);
                                        } else {
                                            self.hotkey_error = Some(
                                                "Invalid hotkey format. Use modifiers like Ctrl+Alt+Shift+R.",
                                            );
                                        }
                                    }
                                });
                                if let Some(err) = self.hotkey_error {
                                    ui.colored_label(
                                        egui::Color32::LIGHT_RED,
                                        i18n::text(language, err),
                                    );
                                }
                                ui.horizontal(|ui| {
                                    let mut v = self.cached_cfg.poll_ms;
                                    ui.label(i18n::text(language, "process check every"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "How often active automation checks whether configured processes are running.",
                                        ));
                                    if ui
                                        .add(
                                            egui::DragValue::new(&mut v)
                                                .range(250..=10000)
                                                .suffix(" ms"),
                                        )
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Lower values detect games sooner but perform process checks more often.",
                                        ))
                                        .changed()
                                    {
                                        modify(&ipc, |c| c.poll_ms = v);
                                    }
                                    let mut a = self.cached_cfg.alt_tab_delay_s;
                                    ui.label(i18n::text(language, "   alt-tab delay"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Wait this long after focus changes before restoring or reapplying a layout.",
                                        ));
                                    if ui
                                        .add(
                                            egui::DragValue::new(&mut a)
                                                .range(0..=30)
                                                .suffix(" s"),
                                        )
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Use 0 for immediate switching; higher values ignore brief focus changes.",
                                        ))
                                        .changed()
                                    {
                                        modify(&ipc, |c| c.alt_tab_delay_s = a);
                                    }
                                    let mut l = self.cached_cfg.launch_timeout_s;
                                    ui.label(i18n::text(language, "   launch timeout"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "How long to wait for a game started with Launch before giving up and restoring displays.",
                                        ));
                                    if ui
                                        .add(
                                            egui::DragValue::new(&mut l)
                                                .range(10..=1800)
                                                .suffix(" s"),
                                        )
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Increase this for games or launchers that take longer to start.",
                                        ))
                                        .changed()
                                    {
                                        modify(&ipc, |c| c.launch_timeout_s = l);
                                    }
                                });
                                ui.add_space(8.0);
                                let poll_info = i18n::text(language, "When no enabled or active automation needs monitoring, process and focus polling is skipped. Active process checks run every {} ms; focus checks run only when needed.");
                                ui.small(
                                    poll_info.replace(
                                        "{}",
                                        &self.cached_cfg.poll_ms.max(250).to_string(),
                                    ),
                                );
                            });
                        ui.add_space(8.0);
                        egui::CollapsingHeader::new(i18n::text(language, "Backup & diagnostics"))
                            .default_open(true)
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    if ui
                                        .button(i18n::text(language, "Open data folder"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Open %APPDATA%\\sim-display in File Explorer.",
                                        ))
                                        .clicked()
                                    {
                                        match config::dir().and_then(|d| sys::open_folder(&d)) {
                                            Ok(()) => self.settings_feedback = None,
                                            Err(e) => {
                                                self.settings_feedback = Some((
                                                    false,
                                                    format!(
                                                        "{}{e:#}",
                                                        i18n::text(
                                                            language,
                                                            "Could not open folder: "
                                                        )
                                                    ),
                                                ));
                                            }
                                        }
                                    }
                                    if ui
                                        .button(i18n::text(language, "Export config"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Save a backup copy of your profiles, rules, and settings as JSON.",
                                        ))
                                        .clicked()
                                    {
                                        if let Some(dest) = rfd::FileDialog::new()
                                            .add_filter("JSON", &["json"])
                                            .set_file_name("sim-display-config.json")
                                            .save_file()
                                        {
                                            let mut normalized = self.cached_cfg.clone();
                                            normalized.normalize();
                                            match serde_json::to_vec_pretty(&normalized)
                                                .map_err(anyhow::Error::from)
                                                .and_then(|bytes| {
                                                    std::fs::write(&dest, bytes)
                                                        .map_err(anyhow::Error::from)
                                                }) {
                                                Ok(()) => {
                                                    self.settings_feedback = Some((
                                                        true,
                                                        i18n::text(
                                                            language,
                                                            "Configuration exported.",
                                                        )
                                                        .to_string(),
                                                    ));
                                                }
                                                Err(e) => {
                                                    self.settings_feedback = Some((
                                                        false,
                                                        format!(
                                                            "{}{e:#}",
                                                            i18n::text(language, "Export failed: ")
                                                        ),
                                                    ));
                                                }
                                            }
                                        }
                                    }
                                    if ui
                                        .button(i18n::text(language, "Import config"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Load and validate a previously exported JSON configuration file.",
                                        ))
                                        .clicked()
                                    {
                                        if let Some(src) = rfd::FileDialog::new()
                                            .add_filter("JSON", &["json"])
                                            .pick_file()
                                        {
                                            match std::fs::read(&src)
                                                .map_err(anyhow::Error::from)
                                                .and_then(|bytes| {
                                                    config::parse_and_normalize(&bytes)
                                                }) {
                                                Ok(imported) => {
                                                    modify(&ipc, move |c| *c = imported);
                                                    log_msg(
                                                        &ipc,
                                                        "imported configuration backup".into(),
                                                    );
                                                    self.settings_feedback = Some((
                                                        true,
                                                        i18n::text(
                                                            language,
                                                            "Configuration imported.",
                                                        )
                                                        .to_string(),
                                                    ));
                                                }
                                                Err(e) => {
                                                    self.settings_feedback = Some((
                                                        false,
                                                        format!(
                                                            "{}{e:#}",
                                                            i18n::text(language, "Import failed: ")
                                                        ),
                                                    ));
                                                }
                                            }
                                        }
                                    }
                                    if ui
                                        .button(i18n::text(language, "Copy diagnostics"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Copy a privacy-safe summary of your displays, settings, and recent log entries for troubleshooting.",
                                        ))
                                        .clicked()
                                    {
                                        if let Some(IpcResponse::State(snap)) = ipc_call(
                                            &ipc,
                                            &IpcRequest::GetState {
                                                include_logs: true,
                                                since_log_count: 0,
                                                since_cfg_rev: Some(self.cached_cfg_rev),
                                            },
                                        ) {
                                            if let Some(logs) = snap.logs {
                                                self.cached_logs = logs;
                                                self.cached_log_count = snap.log_count;
                                            }
                                        }
                                        let summary = build_diagnostics_summary(
                                            &self.cached_cfg,
                                            &self.monitors,
                                            &self.cached_status,
                                            elevated,
                                            tray_ok,
                                            &self.cached_logs,
                                        );
                                        ui.ctx().copy_text(summary);
                                        self.settings_feedback = Some((
                                            true,
                                            i18n::text(
                                                language,
                                                "Diagnostics copied to clipboard.",
                                            )
                                            .to_string(),
                                        ));
                                    }
                                });
                                if let Some((ok, msg)) = &self.settings_feedback {
                                    let color = if *ok {
                                        egui::Color32::from_rgb(130, 224, 170)
                                    } else {
                                        egui::Color32::from_rgb(245, 130, 115)
                                    };
                                    ui.colored_label(color, msg);
                                }
                            });
                    }

                    // ------------------------------------------------ auto fullscreen
                    if self.page == Page::Automation {
                        egui::CollapsingHeader::new(i18n::text(
                            language,
                            "Automatic: fullscreen game -> other monitors off",
                        ))
                        .default_open(true)
                        .show(ui, |ui| {
                            let fs = self.cached_cfg.fullscreen.clone();
                            let mut en = fs.enabled;
                            if ui
                                .checkbox(
                                    &mut en,
                                    i18n::text(
                                        language,
                                        "Switch the other monitors off when a fullscreen game is detected",
                                    ),
                                )
                                .on_hover_text(i18n::text(
                                    language,
                                    "Automatically disable other monitors while a fullscreen app is active.",
                                ))
                                .changed()
                            {
                                modify(&ipc, |c| c.fullscreen.enabled = en);
                            }
                            ui.horizontal(|ui| {
                                let mut d = fs.delay_s;
                                ui.label(i18n::text(language, "must be fullscreen for"))
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Require a fullscreen window to remain detected before switching monitors.",
                                    ));
                                if ui
                                    .add(egui::DragValue::new(&mut d).range(1..=60).suffix(" s"))
                                    .on_hover_text(i18n::text(
                                        language,
                                        "A longer wait avoids reacting to brief fullscreen menus or videos.",
                                    ))
                                    .changed()
                                {
                                    modify(&ipc, |c| c.fullscreen.delay_s = d);
                                }
                            });
                            ui.label(i18n::text(language, "When the game loses focus"));
                            let mut restore_on_alt_tab = fs.restore_on_alt_tab;
                            ui.radio_value(
                                &mut restore_on_alt_tab,
                                true,
                                i18n::text(language, "Restore monitors when I Alt-Tab away"),
                            )
                            .on_hover_text(i18n::text(
                                language,
                                "Temporarily restore the previous display layout while the game is in the background.",
                            ));
                            ui.radio_value(
                                &mut restore_on_alt_tab,
                                false,
                                i18n::text(language, "Keep monitors off until the game exits"),
                            )
                            .on_hover_text(i18n::text(
                                language,
                                "Alt-Tab will not restore displays. The previous layout is still restored automatically when the game exits.",
                            ));
                            if restore_on_alt_tab != fs.restore_on_alt_tab {
                                modify(&ipc, |c| {
                                    c.fullscreen.restore_on_alt_tab = restore_on_alt_tab
                                });
                            }
                            ui.label(i18n::text(
                                language,
                                "What should trigger fullscreen automation?",
                            ));
                            let mut only_selected = fs.only_selected;
                            ui.radio_value(
                                &mut only_selected,
                                false,
                                i18n::text(language, "Every fullscreen app"),
                            )
                            .on_hover_text(i18n::text(
                                language,
                                "Any fullscreen app can trigger monitor isolation unless it is listed under Exceptions.",
                            ));
                            ui.radio_value(
                                &mut only_selected,
                                true,
                                i18n::text(language, "Only games with rules I add"),
                            )
                            .on_hover_text(i18n::text(
                                language,
                                "Only enabled games in the list below can trigger isolation. Entries under Exceptions are still ignored.",
                            ));
                            if only_selected != fs.only_selected {
                                modify(&ipc, |c| c.fullscreen.only_selected = only_selected);
                            }
                            if fs.only_selected {
                                ui.horizontal(|ui| {
                                    ui.heading(i18n::text(language, "Fullscreen game rules"));
                                    if ui
                                        .button(i18n::text(language, "Add game rule…"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Choose a game's executable and add it to the fullscreen detection rules.",
                                        ))
                                        .clicked()
                                    {
                                        if let Some(path) = pick_executable(language) {
                                            if let Some(name) =
                                                process_name(&path.to_string_lossy())
                                            {
                                                let already_added = fs
                                                    .rules
                                                    .iter()
                                                    .any(|rule| rule.exe.eq_ignore_ascii_case(&name));
                                                if !already_added {
                                                    modify(&ipc, move |c| {
                                                        c.fullscreen.include.retain(|entry| {
                                                            !entry.eq_ignore_ascii_case(&name)
                                                        });
                                                        c.fullscreen.rules.push(FullscreenRule {
                                                    id: String::new(),
                                                    exe_path: None,
                                                    window_title: None,
                                                            exe: name,
                                                            enabled: true,
                                                        });
                                                    });
                                                }
                                            }
                                        }
                                    }
                                });
                                ui.small(i18n::text(
                                    language,
                                    "Only checked games can trigger fullscreen monitor switching. You can turn rules off without deleting them.",
                                ));
                                if fs.rules.is_empty() && fs.include.is_empty() {
                                    ui.label(i18n::text(
                                        language,
                                        "No fullscreen game rules yet. Add a game rule to get started.",
                                    ));
                                } else if fs.include.is_empty()
                                    && !fs.rules.iter().any(|rule| rule.enabled)
                                {
                                    ui.colored_label(
                                        egui::Color32::LIGHT_RED,
                                        i18n::text(language, "All fullscreen game rules are disabled."),
                                    );
                                }
                                for (index, rule) in fs.rules.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        let mut enabled = rule.enabled;
                                        if ui
                                            .checkbox(&mut enabled, "")
                                            .on_hover_text(i18n::text(
                                                language,
                                                "Enable or disable this game's fullscreen detection rule.",
                                            ))
                                            .changed()
                                        {
                                            modify(&ipc, move |c| {
                                                if let Some(rule) = c.fullscreen.rules.get_mut(index)
                                                {
                                                    rule.enabled = enabled;
                                                }
                                            });
                                        }
                                        ui.strong(&rule.exe);
                                        if ui
                                            .button(i18n::text(language, "Remove rule"))
                                            .on_hover_text(i18n::text(
                                                language,
                                                "Remove this game's fullscreen detection rule.",
                                            ))
                                            .clicked()
                                        {
                                            modify(&ipc, move |c| {
                                                if index < c.fullscreen.rules.len() {
                                                    c.fullscreen.rules.remove(index);
                                                }
                                            });
                                        }
                                    });
                                }
                            }
                            egui::ComboBox::from_label(i18n::text(language, "monitor to keep"))
                                .selected_text(monitor_label(
                                    &self.monitors,
                                    &fs.keep,
                                    i18n::text(language, "the monitor the game is on"),
                                    language,
                                ))
                                .show_ui(ui, |ui| {
                                    if ui
                                        .selectable_label(
                                            fs.keep.is_none(),
                                            i18n::text(language, "the monitor the game is on"),
                                        )
                                        .clicked()
                                    {
                                        modify(&ipc, |c| c.fullscreen.keep = None);
                                    }
                                    for m in &self.monitors {
                                        if ui
                                            .selectable_label(
                                                fs.keep.as_deref() == Some(m.device_path.as_str()),
                                                &m.name,
                                            )
                                            .clicked()
                                        {
                                            let p = m.device_path.clone();
                                            modify(&ipc, move |c| c.fullscreen.keep = Some(p));
                                        }
                                    }
                                });
                            ui.horizontal(|ui| {
                                ui.label(i18n::text(language, "Exceptions"));
                                if ui
                                    .button(i18n::text(language, "Add executable…"))
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Choose an app that should never trigger fullscreen automation.",
                                    ))
                                    .clicked()
                                {
                                    if let Some(path) = pick_executable(language) {
                                        if let Some(name) = process_name(&path.to_string_lossy()) {
                                            if !fs
                                                .exclude
                                                .iter()
                                                .any(|entry| entry.eq_ignore_ascii_case(&name))
                                            {
                                                modify(&ipc, move |c| {
                                                    c.fullscreen.exclude.push(name)
                                                });
                                            }
                                        }
                                    }
                                }
                            });
                            if fs.exclude.is_empty() {
                                ui.small(i18n::text(
                                    language,
                                    "No exceptions. Choose an executable to exclude fullscreen apps such as browsers or video players.",
                                ));
                            }
                            for (index, exe) in fs.exclude.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.monospace(exe);
                                    if ui.button(i18n::text(language, "Remove")).clicked() {
                                        modify(&ipc, move |c| {
                                            if index < c.fullscreen.exclude.len() {
                                                c.fullscreen.exclude.remove(index);
                                            }
                                        });
                                    }
                                });
                            }
                        });
                    }

                    // ------------------------------------------------ monitors
                    if self.page == Page::Layouts {
                        if let Some(warning) = self.profile_warning {
                            ui.horizontal(|ui| {
                                ui.colored_label(
                                    egui::Color32::LIGHT_RED,
                                    i18n::text(language, warning),
                                );
                                if ui.button(i18n::text(language, "Dismiss")).clicked() {
                                    self.profile_warning = None;
                                }
                            });
                        }
                        if let Some(profile) = self.pending_profile_overwrite.clone() {
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.label(i18n::text(
                                    language,
                                    "A profile with this name already exists. Confirm to replace it.",
                                ));
                                ui.horizontal(|ui| {
                                    if ui
                                        .button(i18n::text(language, "Confirm overwrite"))
                                        .clicked()
                                    {
                                        modify(&ipc, move |c| {
                                            c.profiles.insert(profile.name.clone(), profile);
                                        });
                                        self.pending_profile_overwrite = None;
                                    }
                                    if ui
                                        .button(i18n::text(language, "Cancel overwrite"))
                                        .clicked()
                                    {
                                        self.pending_profile_overwrite = None;
                                    }
                                });
                            });
                        }
                        ui.heading(i18n::text(language, "Connected displays"));
                        ui.label(i18n::text(
                            language,
                            "The preview preserves the relative position and size of each display.",
                        ));
                        if ui.button(i18n::text(language, "Refresh displays")).clicked() {
                            self.refresh_monitors();
                        }
                        ui.add_space(8.0);
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            monitor_map(ui, &self.monitors, 210.0, "layouts-live", language);
                        });
                        ui.small(i18n::text(
                            language,
                            "Gold outline marks the primary display. Hover over a screen for details.",
                        ));
                        ui.add_space(10.0);
                        egui::CollapsingHeader::new(i18n::text(language, "Monitors (live)"))
                            .default_open(false)
                            .show(ui, |ui| {
                                if ui.button(i18n::text(language, "Refresh")).clicked() {
                                    self.refresh_monitors();
                                }
                                for m in &self.monitors {
                                    ui.horizontal(|ui| {
                                        ui.monospace(format!(
                                            "{:<20} {}x{} @{}Hz ({},{}) {}%",
                                            m.name,
                                            m.width,
                                            m.height,
                                            m.refresh,
                                            m.x,
                                            m.y,
                                            m.scale
                                        ));
                                        if ui
                                            .button(i18n::text(language, "Test: keep only this one"))
                                            .clicked()
                                        {
                                            send_cmd(
                                                &ipc,
                                                IpcCmd::Isolate(Some(m.device_path.clone())),
                                            );
                                        }
                                    });
                                }
                                ui.label(i18n::text(
                                    language,
                                    "Use \"Restore displays\" at the top to undo a test.",
                                ));
                            });
                        ui.separator();

                        // ------------------------------------------------ profiles
                        ui.heading(i18n::text(language, "Profiles"));
                        if self.cached_cfg.profiles.is_empty() {
                            ui.label(i18n::text(
                                language,
                                "No saved layouts yet. Capture your current arrangement below.",
                            ));
                        }
                        for (name, p) in &self.cached_cfg.profiles {
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.strong(name);
                                    ui.label(if language == Language::Hungarian {
                                        format!("{} kijelző", p.monitors.len())
                                    } else {
                                        format!("{} display(s)", p.monitors.len())
                                    });
                                });
                                monitor_map(ui, &p.monitors, 150.0, name, language);
                                ui.horizontal(|ui| {
                                    if ui
                                        .button(i18n::text(language, "Apply now"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Switch the connected monitors to this saved layout.",
                                        ))
                                        .clicked()
                                    {
                                        send_cmd(&ipc, IpcCmd::Apply(name.clone()));
                                    }
                                    if self.pending_profile_delete.as_deref() == Some(name.as_str())
                                    {
                                        if ui
                                            .button(i18n::text(language, "Confirm delete"))
                                            .clicked()
                                        {
                                            if profile_is_in_use(&self.cached_cfg, name) {
                                                self.profile_warning = Some(
                                                    "This profile is assigned to a game rule. Change that rule before deleting the profile.",
                                                );
                                            } else {
                                                let n = name.clone();
                                                modify(&ipc, move |c| {
                                                    c.profiles.remove(&n);
                                                });
                                                if self
                                                    .pending_profile_overwrite
                                                    .as_ref()
                                                    .is_some_and(|profile| profile.name == *name)
                                                {
                                                    self.pending_profile_overwrite = None;
                                                }
                                            }
                                            self.pending_profile_delete = None;
                                        }
                                        if ui
                                            .button(i18n::text(language, "Cancel deletion"))
                                            .clicked()
                                        {
                                            self.pending_profile_delete = None;
                                        }
                                    } else if ui.button(i18n::text(language, "Delete")).clicked() {
                                        let n = name.clone();
                                        if profile_is_in_use(&self.cached_cfg, &n) {
                                            self.profile_warning = Some(
                                                "This profile is assigned to a game rule. Change that rule before deleting the profile.",
                                            );
                                        } else {
                                            self.pending_profile_delete = Some(n);
                                        }
                                    }
                                });
                                for (mon_idx, m) in p.monitors.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        ui.monospace(format!(
                                            "   {:<20} {}x{}",
                                            m.name, m.width, m.height
                                        ));
                                        let mut hz = m.refresh;
                                        let hz_resp = ui.add(
                                            egui::DragValue::new(&mut hz)
                                                .suffix(" Hz")
                                                .range(30..=500),
                                        );
                                        if hz_resp.changed() {
                                            let exact = if !hz_resp.dragged() {
                                                display::exact_refresh_for_monitor(m, hz)
                                            } else {
                                                None
                                            };
                                            let prof_name = name.clone();
                                            modify(&ipc, move |c| {
                                                if let Some(prof) = c.profiles.get_mut(&prof_name) {
                                                    if let Some(mon) = prof.monitors.get_mut(mon_idx)
                                                    {
                                                        mon.refresh = hz;
                                                        mon.refresh_exact = exact;
                                                    }
                                                }
                                            });
                                        } else if hz_resp.drag_stopped() {
                                            let exact = display::exact_refresh_for_monitor(m, hz);
                                            let prof_name = name.clone();
                                            modify(&ipc, move |c| {
                                                if let Some(prof) = c.profiles.get_mut(&prof_name) {
                                                    if let Some(mon) = prof.monitors.get_mut(mon_idx)
                                                    {
                                                        mon.refresh_exact = exact;
                                                    }
                                                }
                                            });
                                        }
                                        if ui
                                            .small_button(i18n::text(language, "Max"))
                                            .on_hover_text(i18n::text(
                                                language,
                                                "Set this monitor to its highest supported refresh rate at this resolution.",
                                            ))
                                            .clicked()
                                        {
                                            match display::max_refresh_for_monitor(m) {
                                                Ok((max_hz, exact)) => {
                                                    let prof_name = name.clone();
                                                    modify(&ipc, move |c| {
                                                        if let Some(prof) =
                                                            c.profiles.get_mut(&prof_name)
                                                        {
                                                            if let Some(mon) =
                                                                prof.monitors.get_mut(mon_idx)
                                                            {
                                                                mon.refresh = max_hz;
                                                                mon.refresh_exact = exact;
                                                            }
                                                        }
                                                    });
                                                }
                                                Err(e) => {
                                                    log_msg(&ipc, format!("max hz failed: {e:#}"))
                                                }
                                            }
                                        }
                                        ui.monospace(format!("({},{})  {}%", m.x, m.y, m.scale));
                                    });
                                }
                            });
                        }
                        ui.horizontal(|ui| {
                            ui.label(i18n::text(language, "Save current as"));
                            ui.text_edit_singleline(&mut self.cap_name);
                            if ui
                                .button(i18n::text(language, "Capture current layout"))
                                .clicked()
                                && !self.cap_name.trim().is_empty()
                            {
                                match display::capture() {
                                    Ok(m) => {
                                        let n = self.cap_name.trim().to_string();
                                        self.save_or_confirm_profile(
                                            &ipc,
                                            Profile {
                                                name: n,
                                                monitors: m,
                                                confirmed: true,
                                            },
                                        );
                                    }
                                    Err(e) => log_msg(&ipc, format!("capture failed: {e:#}")),
                                }
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.label(i18n::text(language, "Triple profile"));
                            ui.text_edit_singleline(&mut self.sim_name);
                            ui.checkbox(
                                &mut self.sim_max_hz,
                                i18n::text(language, "Max Hz per monitor"),
                            )
                            .on_hover_text(i18n::text(
                                language,
                                "Each monitor automatically uses its highest supported refresh rate at the chosen resolution.",
                            ));
                            ui.checkbox(
                                &mut self.sim_mixed,
                                i18n::text(language, "Mixed resolution"),
                            );
                            if self.sim_mixed {
                                ui.label(i18n::text(language, "Center"));
                            }
                            ui.add(egui::DragValue::new(&mut self.sim_w).range(640..=7680));
                            ui.label("x");
                            ui.add(egui::DragValue::new(&mut self.sim_h).range(480..=4320));
                            if !self.sim_max_hz {
                                ui.add(
                                    egui::DragValue::new(&mut self.sim_hz)
                                        .suffix(" Hz")
                                        .range(30..=500),
                                );
                            }
                            if self.sim_mixed {
                                ui.label(i18n::text(language, "Sides"));
                                ui.add(
                                    egui::DragValue::new(&mut self.sim_side_w).range(640..=7680),
                                );
                                ui.label("x");
                                ui.add(
                                    egui::DragValue::new(&mut self.sim_side_h).range(480..=4320),
                                );
                                if !self.sim_max_hz {
                                    ui.add(
                                        egui::DragValue::new(&mut self.sim_side_hz)
                                            .suffix(" Hz")
                                            .range(30..=500),
                                    );
                                }
                            }
                            if ui
                                .button(i18n::text(language, "Create triple from current monitors"))
                                .clicked()
                                && !self.sim_name.trim().is_empty()
                            {
                                let (cw, ch, sw, sh) = if self.sim_mixed {
                                    (self.sim_w, self.sim_h, self.sim_side_w, self.sim_side_h)
                                } else {
                                    (self.sim_w, self.sim_h, self.sim_w, self.sim_h)
                                };
                                let res = if self.sim_max_hz {
                                    display::sim_triple_max_hz(self.sim_name.trim(), cw, ch, sw, sh)
                                } else if self.sim_mixed {
                                    display::sim_triple_custom(
                                        self.sim_name.trim(),
                                        cw,
                                        ch,
                                        sw,
                                        sh,
                                        [self.sim_side_hz, self.sim_hz, self.sim_side_hz],
                                    )
                                } else {
                                    display::sim_triple(
                                        self.sim_name.trim(),
                                        cw,
                                        ch,
                                        self.sim_hz,
                                    )
                                };
                                match res {
                                    Ok(p) => self.save_or_confirm_profile(&ipc, p),
                                    Err(e) => log_msg(&ipc, format!("triple failed: {e:#}")),
                                }
                            }
                        });
                        ui.label(i18n::text(
                            language,
                            "Tip: capture 'desktop' first, while your normal layout is active, then create the triple.",
                        ));
                        ui.add_space(6.0);
                        egui::CollapsingHeader::new(i18n::text(
                            language,
                            "NVIDIA Surround & EDID Timing Matcher",
                        ))
                        .default_open(self.nvapi_available)
                        .show(ui, |ui| {
                            ui.small(i18n::text(
                                language,
                                "Matches EDID sync polarities across mixed monitors so NVIDIA Surround + G-Sync can run at full refresh rate (e.g. 5760x1080 @ 240 Hz).",
                            ));
                            if !self.nvapi_available {
                                ui.colored_label(
                                    egui::Color32::from_rgb(240, 185, 95),
                                    i18n::text(
                                        language,
                                        "NVIDIA driver not detected (nvapi64.dll unavailable).",
                                    ),
                                );
                            }
                            ui.horizontal_wrapped(|ui| {
                                ui.label(i18n::text(language, "Per-monitor"));
                                let mut params_changed = false;
                                params_changed |= ui
                                    .add(
                                        egui::DragValue::new(&mut self.surround_w)
                                            .range(640..=7680),
                                    )
                                    .changed();
                                ui.label("x");
                                params_changed |= ui
                                    .add(
                                        egui::DragValue::new(&mut self.surround_h)
                                            .range(480..=4320),
                                    )
                                    .changed();
                                ui.label("@");
                                params_changed |= ui
                                    .add(
                                        egui::DragValue::new(&mut self.surround_hz)
                                            .range(24..=1000)
                                            .suffix(" Hz"),
                                    )
                                    .changed();
                                ui.label(i18n::text(language, "Bezel"));
                                ui.add(
                                    egui::DragValue::new(&mut self.surround_bezel)
                                        .range(0..=500)
                                        .suffix(" px"),
                                );
                                if params_changed
                                    || ui
                                        .button(i18n::text(language, "Check EDID timings"))
                                        .clicked()
                                    || self.edid_report.is_none()
                                {
                                    let edids = edid::read_connected_edids(&self.monitors);
                                    self.edid_report = Some(
                                        edid::check_surround_timing_compatibility(
                                            &edids,
                                            self.surround_w,
                                            self.surround_h,
                                            self.surround_hz,
                                        ),
                                    );
                                }
                            });

                            if let Some(report) = &self.edid_report {
                                if report.all_matched() {
                                    ui.colored_label(
                                        egui::Color32::from_rgb(130, 224, 170),
                                        i18n::text(
                                            language,
                                            "All monitors match — ready for NVIDIA Surround!",
                                        ),
                                    );
                                } else if report.reference_timing.is_none() {
                                    ui.colored_label(
                                        egui::Color32::from_rgb(240, 185, 95),
                                        i18n::text(
                                            language,
                                            "No connected monitor advertises this resolution & Hz in its EDID.",
                                        ),
                                    );
                                }
                                for m in &report.monitors {
                                    let ov_tag = if m.has_override {
                                        format!(" [{}]", i18n::text(language, "EDID override active"))
                                    } else {
                                        String::new()
                                    };
                                    match &m.status {
                                        edid::MonitorMatchStatus::Matched => {
                                            ui.colored_label(
                                                egui::Color32::from_rgb(130, 224, 170),
                                                format!(
                                                    "  • {}: {}{}",
                                                    m.name,
                                                    i18n::text(language, "Matched"),
                                                    ov_tag
                                                ),
                                            );
                                        }
                                        edid::MonitorMatchStatus::PolarityOrTimingMismatch {
                                            current_polarity,
                                            reference_polarity,
                                            current_pclk_khz,
                                            reference_pclk_khz,
                                        } => {
                                            ui.colored_label(
                                                egui::Color32::from_rgb(240, 185, 95),
                                                format!(
                                                    "  • {}: {} ({:.2} MHz) vs {} ({:.2} MHz){}",
                                                    m.name,
                                                    current_polarity,
                                                    f64::from(*current_pclk_khz) / 1000.0,
                                                    reference_polarity,
                                                    f64::from(*reference_pclk_khz) / 1000.0,
                                                    ov_tag
                                                ),
                                            );
                                        }
                                        edid::MonitorMatchStatus::MissingTiming => {
                                            ui.colored_label(
                                                egui::Color32::from_rgb(240, 185, 95),
                                                format!(
                                                    "  • {}: {}{}",
                                                    m.name,
                                                    i18n::text(
                                                        language,
                                                        "Missing timing (can be added via EDID override)",
                                                    ),
                                                    ov_tag
                                                ),
                                            );
                                        }
                                        edid::MonitorMatchStatus::OutOfRange(reason) => {
                                            ui.colored_label(
                                                egui::Color32::from_rgb(245, 130, 115),
                                                format!("  • {}: {reason}{ov_tag}", m.name),
                                            );
                                        }
                                    }
                                }
                            }

                            ui.horizontal_wrapped(|ui| {
                                let needs_patch =
                                    self.edid_report.as_ref().is_some_and(|r| r.needs_patch());
                                if ui
                                    .add_enabled(
                                        elevated && needs_patch,
                                        egui::Button::new(i18n::text(
                                            language,
                                            "Match EDID timings",
                                        )),
                                    )
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Write reversible Windows EDID_OVERRIDE entries so all connected monitors advertise identical timing & sync polarity at the target resolution and Hz, then restart the display adapter.",
                                    ))
                                    .clicked()
                                {
                                    match edid::apply_surround_edid_match(
                                        &self.monitors,
                                        self.surround_w,
                                        self.surround_h,
                                        self.surround_hz,
                                    ) {
                                        Ok(n) if n > 0 => {
                                            self.refresh_monitors();
                                            let edids = edid::read_connected_edids(&self.monitors);
                                            self.edid_report = Some(
                                                edid::check_surround_timing_compatibility(
                                                    &edids,
                                                    self.surround_w,
                                                    self.surround_h,
                                                    self.surround_hz,
                                                ),
                                            );
                                            self.surround_feedback = Some((
                                                true,
                                                i18n::text(
                                                    language,
                                                    "EDID timings matched and display adapter restarted.",
                                                )
                                                .to_string(),
                                            ));
                                        }
                                        Ok(_) => {
                                            self.surround_feedback = Some((
                                                true,
                                                i18n::text(
                                                    language,
                                                    "All monitors already had matching EDID timings.",
                                                )
                                                .to_string(),
                                            ));
                                        }
                                        Err(e) => {
                                            self.surround_feedback =
                                                Some((false, format!("{e:#}")));
                                        }
                                    }
                                }
                                if ui
                                    .add_enabled(
                                        elevated,
                                        egui::Button::new(i18n::text(
                                            language,
                                            "Reset EDID overrides",
                                        )),
                                    )
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Remove all Windows EDID_OVERRIDE entries from connected monitors and restart the display adapter.",
                                    ))
                                    .clicked()
                                {
                                    match edid::clear_edid_overrides(&self.monitors) {
                                        Ok(n) if n > 0 => {
                                            self.refresh_monitors();
                                            let edids = edid::read_connected_edids(&self.monitors);
                                            self.edid_report = Some(
                                                edid::check_surround_timing_compatibility(
                                                    &edids,
                                                    self.surround_w,
                                                    self.surround_h,
                                                    self.surround_hz,
                                                ),
                                            );
                                            self.surround_feedback = Some((
                                                true,
                                                i18n::text(
                                                    language,
                                                    "EDID overrides removed and display adapter restarted.",
                                                )
                                                .to_string(),
                                            ));
                                        }
                                        Ok(_) => {
                                            self.surround_feedback = Some((
                                                true,
                                                i18n::text(
                                                    language,
                                                    "No EDID overrides were present.",
                                                )
                                                .to_string(),
                                            ));
                                        }
                                        Err(e) => {
                                            self.surround_feedback =
                                                Some((false, format!("{e:#}")));
                                        }
                                    }
                                }
                                if ui
                                    .add_enabled(
                                        (elevated || self.scaling_restore_task_ready)
                                            && self.nvapi_available
                                            && self.monitors.len() >= 2,
                                        egui::Button::new(i18n::text(
                                            language,
                                            "Enable Surround now",
                                        )),
                                    )
                                    .clicked()
                                {
                                    send_cmd(
                                        &ipc,
                                        IpcCmd::EnableSurround(SurroundRule {
                                            enabled: true,
                                            monitors: Vec::new(),
                                            width: self.surround_w,
                                            height: self.surround_h,
                                            refresh: self.surround_hz,
                                            bezel_px: self.surround_bezel,
                                        }),
                                    );
                                }
                                if ui
                                    .add_enabled(
                                        self.nvapi_available,
                                        egui::Button::new(i18n::text(
                                            language,
                                            "Exit Surround / Restore",
                                        )),
                                    )
                                    .clicked()
                                {
                                    send_cmd(&ipc, IpcCmd::DisableSurround);
                                }
                            });
                            if !elevated {
                                if self.scaling_restore_task_ready {
                                    ui.small(i18n::text(
                                        language,
                                        "EDID override changes still require administrator access.",
                                    ));
                                } else {
                                    ui.horizontal(|ui| {
                                        ui.label(i18n::text(
                                            language,
                                            "Set up the elevated scaling helper once to enable Surround without running Sim Display as administrator.",
                                        ));
                                        if ui
                                            .add_enabled(
                                                !self.scaling_restore_task_setup_pending,
                                                egui::Button::new(i18n::text(
                                                    language,
                                                    "Set up once",
                                                )),
                                            )
                                            .clicked()
                                        {
                                            let started_wall = std::time::SystemTime::now();
                                            match sys::request_scaling_restore_task_setup() {
                                                Ok(()) => {
                                                    self.scaling_restore_task_setup_pending = true;
                                                    self.scaling_restore_task_setup_started =
                                                        Some(Instant::now());
                                                    self.scaling_restore_task_setup_started_wall =
                                                        Some(started_wall);
                                                    self.last_scaling_restore_task_check =
                                                        Instant::now();
                                                    self.surround_feedback = Some((
                                                        true,
                                                        i18n::text(
                                                            language,
                                                            "Approve the one-time Windows administrator prompt.",
                                                        )
                                                        .to_string(),
                                                    ));
                                                }
                                                Err(e) => {
                                                    self.surround_feedback =
                                                        Some((false, format!("{e:#}")));
                                                }
                                            }
                                        }
                                    });
                                    ui.small(i18n::text(
                                        language,
                                        "After setup, the helper runs only for scaling capture or restore—not in the background or during gameplay.",
                                    ));
                                }
                            }
                            if let Some((ok, msg)) = &self.surround_feedback {
                                let color = if *ok {
                                    egui::Color32::from_rgb(130, 224, 170)
                                } else {
                                    egui::Color32::from_rgb(245, 130, 115)
                                };
                                ui.colored_label(color, msg);
                            }
                        });
                        ui.separator();
                    }

                    // ------------------------------------------ window sizing page
                    if self.page == Page::WindowSizing {
                        ui.heading(i18n::text(language, "Window sizing profiles"));
                        ui.small(i18n::text(
                            language,
                            "Set a game's window size and position, apply it automatically at game start, or resize a running game with one click.",
                        ));
                        ui.add_space(8.0);
                        if self.cached_cfg.rules.is_empty() {
                            ui.label(i18n::text(
                                language,
                                "No game rules yet. Add a window sizing profile to get started.",
                            ));
                        }
                        let ws_rule_count = self.cached_cfg.rules.len();
                        for index in 0..ws_rule_count {
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                let rule = &self.cached_cfg.rules[index];
                                ui.horizontal(|ui| {
                                    ui.strong(&rule.exe);
                                    ui.label(if rule.enabled {
                                        i18n::text(language, "Enabled")
                                    } else {
                                        i18n::text(language, "Disabled")
                                    });
                                });
                                if let Some(window) = &rule.window {
                                    let description = match window.rect {
                                        None => {
                                            i18n::text(language, "Window spans all monitors")
                                                .to_string()
                                        }
                                        Some([x, y, width, height]) => format!(
                                            "{}: {x}, {y}, {width} x {height}",
                                            i18n::text(language, "Custom window position and size")
                                        ),
                                    };
                                    ui.label(format!(
                                        "{} · {} · {} ms",
                                        description,
                                        if window.borderless {
                                            i18n::text(language, "Borderless")
                                        } else {
                                            i18n::text(language, "Windowed")
                                        },
                                        window.delay_ms,
                                    ));
                                    ui.horizontal(|ui| {
                                        if ui
                                            .button(i18n::text(language, "Resize window now"))
                                            .on_hover_text(i18n::text(
                                                language,
                                                "Apply this game's saved size, position, and borderless settings immediately.",
                                            ))
                                            .clicked()
                                        {
                                            let key = if self.cached_cfg.rules[index].id.is_empty()
                                            {
                                                self.cached_cfg.rules[index].exe.clone()
                                            } else {
                                                self.cached_cfg.rules[index].id.clone()
                                            };
                                            send_cmd(&ipc, IpcCmd::ApplyWindow(key));
                                        }
                                        if ui
                                            .button(i18n::text(language, "Edit window settings"))
                                            .clicked()
                                        {
                                            let rule_copy = self.cached_cfg.rules[index].clone();
                                            self.load_rule_for_edit(index, &rule_copy);
                                            self.page = Page::Games;
                                        }
                                    });
                                } else {
                                    ui.small(i18n::text(language, "No window sizing saved"));
                                    if ui
                                        .button(i18n::text(language, "Set up window sizing"))
                                        .clicked()
                                    {
                                        let rule_copy = self.cached_cfg.rules[index].clone();
                                        self.load_rule_for_edit(index, &rule_copy);
                                        self.page = Page::Games;
                                    }
                                }
                            });
                        }
                        ui.add_space(8.0);
                        if ui
                            .button(i18n::text(language, "Add a window sizing profile"))
                            .clicked()
                        {
                            self.reset_rule_form();
                            self.page = Page::Games;
                        }
                    }

                    // ------------------------------------------------ rules
                    if self.page == Page::Games {
                        ui.heading(i18n::text(language, "Game rules"));
                        ui.small(i18n::text(
                            language,
                            "Configure display switching, monitor isolation, and optional window resizing for each game.",
                        ));
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.heading(i18n::text(language, "Configured games"));
                            ui.label(format!("{}", self.cached_cfg.rules.len()));
                        });
                        if self.cached_cfg.rules.is_empty() {
                            ui.label(i18n::text(
                                language,
                                "No game rules yet. Add one below to automate a game's display setup.",
                            ));
                        }
                        let rule_count = self.cached_cfg.rules.len();
                        for i in 0..rule_count {
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let r = &self.cached_cfg.rules[i];
                                    let mut en = r.enabled;
                                    if ui
                                        .checkbox(&mut en, i18n::text(language, "Enabled"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Enable or disable this game's automatic display and window actions.",
                                        ))
                                        .changed()
                                    {
                                        modify(&ipc, move |c| {
                                            if let Some(r) = c.rules.get_mut(i) {
                                                r.enabled = en;
                                            }
                                        });
                                    }
                                    ui.strong(&r.exe);
                                    if ui
                                        .add_enabled(i > 0, egui::Button::new("↑"))
                                        .on_hover_text(i18n::text(language, "Move rule up"))
                                        .clicked()
                                    {
                                        modify(&ipc, move |c| {
                                            if i > 0 && i < c.rules.len() {
                                                c.rules.swap(i - 1, i);
                                            }
                                        });
                                        if self.edit_rule_index == Some(i) {
                                            self.edit_rule_index = Some(i - 1);
                                        } else if self.edit_rule_index == Some(i - 1) {
                                            self.edit_rule_index = Some(i);
                                        }
                                    }
                                    if ui
                                        .add_enabled(i + 1 < rule_count, egui::Button::new("↓"))
                                        .on_hover_text(i18n::text(language, "Move rule down"))
                                        .clicked()
                                    {
                                        modify(&ipc, move |c| {
                                            if i + 1 < c.rules.len() {
                                                c.rules.swap(i, i + 1);
                                            }
                                        });
                                        if self.edit_rule_index == Some(i) {
                                            self.edit_rule_index = Some(i + 1);
                                        } else if self.edit_rule_index == Some(i + 1) {
                                            self.edit_rule_index = Some(i);
                                        }
                                    }
                                    if r.launch.as_deref().is_some_and(|l| !l.trim().is_empty())
                                        && ui
                                            .button(i18n::text(language, "Launch"))
                                            .on_hover_text(i18n::text(
                                                language,
                                                "Switch the configured displays, then start this game's launch target.",
                                            ))
                                            .clicked()
                                    {
                                        let key = if r.id.is_empty() {
                                            r.exe.clone()
                                        } else {
                                            r.id.clone()
                                        };
                                        send_cmd(&ipc, IpcCmd::Launch(key));
                                    }
                                    if r.window.is_some()
                                        && ui
                                            .button(i18n::text(language, "Resize window now"))
                                            .on_hover_text(i18n::text(
                                                language,
                                                "Apply this game's saved size, position, and borderless settings immediately.",
                                            ))
                                            .clicked()
                                    {
                                        let key = if r.id.is_empty() {
                                            r.exe.clone()
                                        } else {
                                            r.id.clone()
                                        };
                                        send_cmd(&ipc, IpcCmd::ApplyWindow(key));
                                    }
                                    if ui
                                        .button(i18n::text(language, "Edit"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Load this game rule into the editor so you can change and save it.",
                                        ))
                                        .clicked()
                                    {
                                        let rule_copy = self.cached_cfg.rules[i].clone();
                                        self.load_rule_for_edit(i, &rule_copy);
                                    }
                                    if ui
                                        .button(i18n::text(language, "Delete"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Remove this game's automatic display and window rule.",
                                        ))
                                        .clicked()
                                    {
                                        modify(&ipc, move |c| {
                                            if i < c.rules.len() {
                                                c.rules.remove(i);
                                            }
                                        });
                                        if self.edit_rule_index == Some(i) {
                                            self.reset_rule_form();
                                        } else if self
                                            .edit_rule_index
                                            .is_some_and(|editing| editing > i)
                                        {
                                            self.edit_rule_index =
                                                self.edit_rule_index.map(|editing| editing - 1);
                                        }
                                    }
                                });
                                let r = &self.cached_cfg.rules[i];
                                let win = match &r.window {
                                    None => i18n::text(language, "no window rule").to_string(),
                                    Some(w) => match w.rect {
                                        None if language == Language::Hungarian => {
                                            format!(
                                                "kiterjesztés minden kijelzőre, {} ms",
                                                w.delay_ms
                                            )
                                        }
                                        None => format!("span all monitors, {}ms", w.delay_ms),
                                        Some(rc) if language == Language::Hungarian => {
                                            format!("egyéni téglalap {:?}, {} ms", rc, w.delay_ms)
                                        }
                                        Some(rc) => format!("rect {:?}, {}ms", rc, w.delay_ms),
                                    },
                                };
                                let prof = if r.profile.is_empty() {
                                    i18n::text(language, "no layout change").to_string()
                                } else if language == Language::Hungarian {
                                    format!("„{}” profil", r.profile)
                                } else {
                                    format!("profile '{}'", r.profile)
                                };
                                let iso = if r.isolate {
                                    if language == Language::Hungarian {
                                        format!(
                                            "csak ez marad bekapcsolva: {}",
                                            monitor_label(
                                                &self.monitors,
                                                &r.keep_monitor,
                                                i18n::text(language, "primary monitor"),
                                                language,
                                            )
                                        )
                                    } else {
                                        format!(
                                            "only {} stays on",
                                            monitor_label(
                                                &self.monitors,
                                                &r.keep_monitor,
                                                "the primary monitor",
                                                language
                                            )
                                        )
                                    }
                                } else if language == Language::Hungarian {
                                    "minden kijelző bekapcsolva marad".to_string()
                                } else {
                                    "all monitors stay on".to_string()
                                };
                                let revert_label = yes_no(language, r.wants_revert());
                                let alt_tab_label = yes_no(language, r.restore_on_alt_tab);
                                let surround_tag = r
                                    .surround
                                    .as_ref()
                                    .filter(|s| s.enabled)
                                    .map(|s| {
                                        format!(
                                            " | NVIDIA Surround {}x{} @ {} Hz",
                                            s.width, s.height, s.refresh
                                        )
                                    })
                                    .unwrap_or_default();
                                if language == Language::Hungarian {
                                    ui.label(format!(
                                        "      {prof}{surround_tag} | {iso} | visszaállítás kilépéskor: {} | visszaállítás Alt-Tabkor: {} | {win}",
                                        revert_label,
                                        alt_tab_label
                                    ));
                                } else {
                                    ui.label(format!(
                                        "      {prof}{surround_tag} | {iso} | revert: {} | restore on alt-tab: {} | {win}",
                                        revert_label,
                                        alt_tab_label
                                    ));
                                }
                            });
                        }
                        ui.add_space(6.0);
                        egui::CollapsingHeader::new(i18n::text(language, "Add a game rule"))
                            .default_open(true)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(i18n::text(language, "Game executable:"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Choose the game's .exe. Sim Display matches its running process by executable name.",
                                        ));
                                    if ui
                                        .text_edit_singleline(&mut self.rule_exe)
                                        .on_hover_text(i18n::text(
                                            language,
                                            "The selected executable name is used to find the running game window.",
                                        ))
                                        .changed()
                                    {
                                        let matches_picked = self
                                            .rule_picked_path
                                            .as_deref()
                                            .and_then(process_name)
                                            .is_some_and(|picked_name| {
                                                picked_name
                                                    .eq_ignore_ascii_case(self.rule_exe.trim())
                                            });
                                        if !matches_picked {
                                            self.rule_picked_path = None;
                                            self.rule_match_exact_path = false;
                                        }
                                    }
                                    if ui
                                        .button(i18n::text(language, "Browse…"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Choose an executable file for this game.",
                                        ))
                                        .clicked()
                                    {
                                        if let Some(path) = pick_executable(language) {
                                            let full = path.to_string_lossy().into_owned();
                                            if let Some(name) = process_name(&full) {
                                                self.rule_exe = name;
                                                self.rule_picked_path = Some(full);
                                                self.rule_error = None;
                                            }
                                        }
                                    }
                                    egui::ComboBox::from_label(i18n::text(language, "profile"))
                                        .selected_text(if self.rule_profile.is_empty() {
                                            i18n::text(language, "(no layout change)").to_string()
                                        } else {
                                            self.rule_profile.clone()
                                        })
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut self.rule_profile,
                                                String::new(),
                                                i18n::text(language, "(no layout change)"),
                                            );
                                            for n in self.cached_cfg.profiles.keys() {
                                                ui.selectable_value(
                                                    &mut self.rule_profile,
                                                    n.clone(),
                                                    n,
                                                );
                                            }
                                        });
                                });
                                ui.horizontal(|ui| {
                                    ui.label(i18n::text(language, "launch target (optional):"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Optional executable, shortcut, or Steam URL used by the Launch button.",
                                        ));
                                    ui.text_edit_singleline(&mut self.rule_launch)
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Leave empty if you only want automatic detection and window resizing.",
                                        ));
                                    if ui
                                        .button(i18n::text(language, "Browse…"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Choose a launch target file.",
                                        ))
                                        .clicked()
                                    {
                                        if let Some(path) = pick_executable(language) {
                                            self.rule_launch = path.to_string_lossy().into_owned();
                                        }
                                    }
                                });
                                ui.label(i18n::text(
                                    language,
                                    "   path to an exe/shortcut, or a link like steam://rungameid/266410",
                                ));
                                ui.small(i18n::text(
                                    language,
                                    "Choose the game executable above; the launch target is only needed for the Launch button.",
                                ));
                                ui.horizontal_wrapped(|ui| {
                                    if ui
                                        .checkbox(
                                            &mut self.rule_surround,
                                            i18n::text(
                                                language,
                                                "Use NVIDIA Surround (enables G-Sync across triples)",
                                            ),
                                        )
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Merge connected monitors into one logical NVIDIA Surround display while this game runs so G-Sync stays active, then exit Surround and restore your desktop when the game closes.",
                                        ))
                                        .changed()
                                        && self.rule_surround
                                    {
                                        self.rule_alttab = false;
                                        self.rule_isolate = false;
                                        self.rule_revert = true;
                                        self.win_mode = 0;
                                    }
                                    if self.rule_surround {
                                        ui.label(i18n::text(language, "Per-monitor"));
                                        ui.add(
                                            egui::DragValue::new(&mut self.rule_surround_w)
                                                .range(640..=7680),
                                        );
                                        ui.label("x");
                                        ui.add(
                                            egui::DragValue::new(&mut self.rule_surround_h)
                                                .range(480..=4320),
                                        );
                                        ui.label("@");
                                        ui.add(
                                            egui::DragValue::new(&mut self.rule_surround_hz)
                                                .range(24..=1000)
                                                .suffix(" Hz"),
                                        );
                                        ui.label(i18n::text(language, "Bezel"));
                                        ui.add(
                                            egui::DragValue::new(&mut self.rule_surround_bezel)
                                                .range(0..=500)
                                                .suffix(" px"),
                                        );
                                    }
                                });
                                if self.rule_surround {
                                    ui.small(i18n::text(
                                        language,
                                        "Alt-Tab restore is disabled in NVIDIA Surround mode.",
                                    ));
                                }
                                ui.horizontal(|ui| {
                                    ui.add_enabled(
                                        !self.rule_surround,
                                        egui::Checkbox::new(
                                            &mut self.rule_isolate,
                                            i18n::text(language, "switch other monitors off"),
                                        ),
                                    )
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Turn off every monitor except the selected one while this game is running.",
                                    ));
                                    if self.rule_isolate && !self.rule_surround {
                                        egui::ComboBox::from_label(i18n::text(language, "keep"))
                                            .selected_text(monitor_label(
                                                &self.monitors,
                                                &self.rule_keep,
                                                i18n::text(language, "primary monitor"),
                                                language,
                                            ))
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut self.rule_keep,
                                                    None,
                                                    i18n::text(language, "primary monitor"),
                                                );
                                                for m in &self.monitors {
                                                    ui.selectable_value(
                                                        &mut self.rule_keep,
                                                        Some(m.device_path.clone()),
                                                        &m.name,
                                                    );
                                                }
                                            });
                                    }
                                });
                                ui.horizontal(|ui| {
                                    let forced_revert = self.rule_isolate
                                        || self.rule_alttab
                                        || self.rule_surround;
                                    let mut revert_checked = self.rule_revert || forced_revert;
                                    if ui
                                        .add_enabled(
                                            !forced_revert,
                                            egui::Checkbox::new(
                                                &mut revert_checked,
                                                i18n::text(language, "restore when game exits"),
                                            ),
                                        )
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Restore the saved monitor layout when this game exits.",
                                        ))
                                        .changed()
                                    {
                                        self.rule_revert = revert_checked;
                                    }
                                    if self.rule_surround {
                                        self.rule_alttab = false;
                                    }
                                    ui.add_enabled(
                                        !self.rule_surround,
                                        egui::Checkbox::new(
                                            &mut self.rule_alttab,
                                            i18n::text(language, "restore when I alt-tab away"),
                                        ),
                                    )
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Restore the previous layout after focus leaves this game.",
                                    ));
                                });
                                ui.horizontal(|ui| {
                                    egui::ComboBox::from_label(i18n::text(language, "window"))
                                        .selected_text(i18n::text(
                                            language,
                                            [
                                                "no window rule",
                                                "span all monitors",
                                                "custom rect",
                                            ][self.win_mode],
                                        ))
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut self.win_mode,
                                                0,
                                                i18n::text(language, "no window rule"),
                                            );
                                            ui.selectable_value(
                                                &mut self.win_mode,
                                                1,
                                                i18n::text(language, "span all monitors"),
                                            );
                                            ui.selectable_value(
                                                &mut self.win_mode,
                                                2,
                                                i18n::text(language, "custom rect"),
                                            );
                                        });
                                    if self.win_mode > 0 {
                                        ui.checkbox(
                                            &mut self.borderless,
                                            i18n::text(language, "borderless"),
                                        )
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Remove the title bar and window borders before applying the size and position.",
                                        ));
                                        ui.label(i18n::text(language, "delay"))
                                            .on_hover_text(i18n::text(
                                                language,
                                                "Wait after detecting the game before resizing. Keep at 0 for immediate resizing; increase only if the game creates its window late.",
                                            ));
                                        ui.add(
                                            egui::DragValue::new(&mut self.delay_ms)
                                                .suffix(" ms")
                                                .range(0..=60000),
                                        )
                                        .on_hover_text(i18n::text(
                                            language,
                                            "New rules default to 0 ms. A longer delay can help games whose window is not ready immediately.",
                                        ));
                                    }
                                });
                                if self.win_mode == 2 {
                                    ui.horizontal(|ui| {
                                        for (index, (value, label)) in self
                                            .rect
                                            .iter_mut()
                                            .zip(["x", "y", "Width", "Height"])
                                            .enumerate()
                                        {
                                            ui.label(i18n::text(language, label));
                                            let drag = egui::DragValue::new(value).speed(1);
                                            let response = if index >= 2 {
                                                ui.add(drag.range(1..=65535))
                                            } else {
                                                ui.add(drag)
                                            };
                                            response.on_hover_text(i18n::text(
                                                language,
                                                "Coordinates use Windows desktop pixels; negative positions are valid for monitors left of or above the primary display.",
                                            ));
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        if ui
                                            .button(i18n::text(
                                                language,
                                                "Capture from running window",
                                            ))
                                            .on_hover_text(i18n::text(
                                                language,
                                                "Read the running game window's current position and size.",
                                            ))
                                            .clicked()
                                        {
                                            if let Some(exe) = process_name(&self.rule_exe) {
                                                match ipc_call(
                                                    &ipc,
                                                    &IpcRequest::CaptureWindowRect(exe.clone()),
                                                ) {
                                                    Some(IpcResponse::WindowRect(Ok(Some(
                                                        captured,
                                                    )))) => {
                                                        self.rect = captured;
                                                        self.rule_error = None;
                                                    }
                                                    Some(IpcResponse::WindowRect(Ok(None))) => {
                                                        self.rule_error = Some(
                                                            if language == Language::Hungarian {
                                                                format!(
                                                                    "Nem található látható ablak ehhez: {exe}."
                                                                )
                                                            } else {
                                                                format!(
                                                                    "No visible window found for {exe}."
                                                                )
                                                            },
                                                        );
                                                    }
                                                    Some(IpcResponse::WindowRect(Err(e))) => {
                                                        self.rule_error = Some(e);
                                                    }
                                                    _ => {
                                                        self.rule_error = Some(
                                                            i18n::text(
                                                                language,
                                                                "Could not reach background engine.",
                                                            )
                                                            .to_string(),
                                                        );
                                                    }
                                                }
                                            } else {
                                                self.rule_error =
                                                    Some(if language == Language::Hungarian {
                                                        "Előbb add meg a játék .exe nevét.".into()
                                                    } else {
                                                        "Enter the game's .exe name first.".into()
                                                    });
                                            }
                                        }
                                        egui::ComboBox::from_id_salt("snap-to-monitor")
                                            .selected_text(i18n::text(language, "Snap to monitor"))
                                            .show_ui(ui, |ui| {
                                                if !self.monitors.is_empty()
                                                    && ui
                                                        .selectable_label(
                                                            false,
                                                            i18n::text(language, "All monitors"),
                                                        )
                                                        .clicked()
                                                {
                                                    self.rect = default_window_rect(&self.monitors);
                                                }
                                                for (idx, m) in self.monitors.iter().enumerate() {
                                                    let label = format!(
                                                        "{} {}: {} ({}x{} @ {},{})",
                                                        i18n::text(language, "Display"),
                                                        idx + 1,
                                                        m.name,
                                                        m.width,
                                                        m.height,
                                                        m.x,
                                                        m.y
                                                    );
                                                    if ui.selectable_label(false, label).clicked() {
                                                        self.rect = [
                                                            m.x,
                                                            m.y,
                                                            m.width.min(i32::MAX as u32) as i32,
                                                            m.height.min(i32::MAX as u32) as i32,
                                                        ];
                                                    }
                                                }
                                            });
                                    });
                                }
                                egui::CollapsingHeader::new(i18n::text(
                                    language,
                                    "Advanced rule options",
                                ))
                                .default_open(false)
                                .show(ui, |ui| {
                                    if let Some(picked) = &self.rule_picked_path {
                                        ui.checkbox(
                                            &mut self.rule_match_exact_path,
                                            format!(
                                                "{} ({picked})",
                                                i18n::text(
                                                    language,
                                                    "Match exact executable path",
                                                )
                                            ),
                                        );
                                    }
                                    ui.horizontal(|ui| {
                                        ui.label(i18n::text(
                                            language,
                                            "Window title contains (optional)",
                                        ));
                                        ui.text_edit_singleline(&mut self.rule_window_title);
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(i18n::text(
                                            language,
                                            "Launch arguments (optional)",
                                        ));
                                        ui.text_edit_singleline(&mut self.rule_launch_args);
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(i18n::text(
                                            language,
                                            "Pre-launch command (optional)",
                                        ));
                                        ui.text_edit_singleline(&mut self.rule_pre_launch);
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(i18n::text(
                                            language,
                                            "Post-exit command (optional)",
                                        ));
                                        ui.text_edit_singleline(&mut self.rule_post_exit);
                                    });
                                    if self.win_mode > 0 {
                                        ui.horizontal(|ui| {
                                            ui.label(i18n::text(
                                                language,
                                                "Enforce window placement for",
                                            ));
                                            ui.add(
                                                egui::DragValue::new(&mut self.enforce_for_s)
                                                    .suffix(" s")
                                                    .range(0..=300),
                                            );
                                        });
                                    }
                                    egui::ComboBox::from_label(i18n::text(language, "HDR override"))
                                        .selected_text(i18n::text(
                                            language,
                                            match self.rule_hdr {
                                                None => "Unchanged",
                                                Some(true) => "Force On",
                                                Some(false) => "Force Off",
                                            },
                                        ))
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut self.rule_hdr,
                                                None,
                                                i18n::text(language, "Unchanged"),
                                            );
                                            ui.selectable_value(
                                                &mut self.rule_hdr,
                                                Some(true),
                                                i18n::text(language, "Force On"),
                                            );
                                            ui.selectable_value(
                                                &mut self.rule_hdr,
                                                Some(false),
                                                i18n::text(language, "Force Off"),
                                            );
                                        });
                                });
                                if let Some(error) = &self.rule_error {
                                    ui.colored_label(egui::Color32::LIGHT_RED, error);
                                }
                                ui.horizontal(|ui| {
                                    if ui
                                        .button(i18n::text(
                                            language,
                                            if self.edit_rule_index.is_some() {
                                                "Save rule"
                                            } else {
                                                "Add rule"
                                            },
                                        ))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Save this game's display automation and optional window-resize profile.",
                                        ))
                                        .clicked()
                                    {
                                        let Some(exe) = process_name(&self.rule_exe) else {
                                            self.rule_error =
                                                Some(if language == Language::Hungarian {
                                                    "Válassz ki egy érvényes .exe fájlt ehhez a játékhoz."
                                                        .into()
                                                } else {
                                                    "Select a valid .exe file for this game.".into()
                                                });
                                            return;
                                        };
                                        let candidate_title =
                                            Some(self.rule_window_title.trim().to_string())
                                                .filter(|s| !s.is_empty());
                                        let candidate_path = if self.rule_match_exact_path {
                                            self.rule_picked_path
                                                .as_deref()
                                                .map(str::trim)
                                                .filter(|s| !s.is_empty())
                                                .map(str::to_string)
                                        } else {
                                            None
                                        };
                                        let norm_opt = |opt: Option<&str>| {
                                            opt.map(|s| s.trim().to_lowercase())
                                        };
                                        let duplicate = self
                                            .cached_cfg
                                            .rules
                                            .iter()
                                            .enumerate()
                                            .any(|(index, rule)| {
                                                Some(index) != self.edit_rule_index
                                                    && rule.exe.eq_ignore_ascii_case(&exe)
                                                    && norm_opt(rule.exe_path.as_deref())
                                                        == norm_opt(candidate_path.as_deref())
                                                    && norm_opt(rule.window_title.as_deref())
                                                        == norm_opt(candidate_title.as_deref())
                                            });
                                        if duplicate {
                                            self.rule_error =
                                                Some(if language == Language::Hungarian {
                                                    format!("Már létezik szabály ehhez: {exe}.")
                                                } else {
                                                    format!("A rule for {exe} already exists.")
                                                });
                                            return;
                                        }
                                        if self.win_mode == 2 && !valid_window_rect(self.rect) {
                                            self.rule_error = Some(
                                                i18n::text(
                                                    language,
                                                    "Window width and height must be positive, and the position plus size must fit the supported coordinate range.",
                                                )
                                                .to_string(),
                                            );
                                            return;
                                        }
                                        let window = match self.win_mode {
                                            0 => None,
                                            1 => Some(WindowRule {
                                                borderless: self.borderless,
                                                rect: None,
                                                delay_ms: self.delay_ms,
                                                enforce_for_s: self.enforce_for_s,
                                            }),
                                            _ => Some(WindowRule {
                                                borderless: self.borderless,
                                                rect: Some(self.rect),
                                                delay_ms: self.delay_ms,
                                                enforce_for_s: self.enforce_for_s,
                                            }),
                                        };
                                        let launch = Some(self.rule_launch.trim().to_string())
                                            .filter(|s| !s.is_empty());
                                        let launch_args =
                                            Some(self.rule_launch_args.trim().to_string())
                                                .filter(|s| !s.is_empty());
                                        let pre_launch =
                                            Some(self.rule_pre_launch.trim().to_string())
                                                .filter(|s| !s.is_empty());
                                        let post_exit =
                                            Some(self.rule_post_exit.trim().to_string())
                                                .filter(|s| !s.is_empty());
                                        let window_title =
                                            Some(self.rule_window_title.trim().to_string())
                                                .filter(|s| !s.is_empty());
                                        let exe_path = if self.rule_match_exact_path {
                                            self.rule_picked_path
                                                .as_deref()
                                                .map(str::trim)
                                                .filter(|s| !s.is_empty())
                                                .map(str::to_string)
                                        } else {
                                            None
                                        };
                                        let surround = if self.rule_surround {
                                            Some(SurroundRule {
                                                enabled: true,
                                                monitors: Vec::new(),
                                                width: self.rule_surround_w,
                                                height: self.rule_surround_h,
                                                refresh: self.rule_surround_hz,
                                                bezel_px: self.rule_surround_bezel,
                                            })
                                        } else {
                                            None
                                        };
                                        let rule = Rule {
                                            id: self.rule_id.clone(),
                                            exe,
                                            exe_path,
                                            window_title,
                                            profile: if self.rule_surround {
                                                String::new()
                                            } else {
                                                self.rule_profile.clone()
                                            },
                                            revert_on_exit: self.rule_revert
                                                || self.rule_isolate
                                                || self.rule_alttab
                                                || self.rule_surround,
                                            enabled: true,
                                            window: if self.rule_surround {
                                                None
                                            } else {
                                                window
                                            },
                                            launch,
                                            launch_args,
                                            pre_launch,
                                            post_exit,
                                            hdr: self.rule_hdr,
                                            isolate: !self.rule_surround && self.rule_isolate,
                                            keep_monitor: if !self.rule_surround
                                                && self.rule_isolate
                                            {
                                                self.rule_keep.clone()
                                            } else {
                                                None
                                            },
                                            restore_on_alt_tab: !self.rule_surround
                                                && self.rule_alttab,
                                            surround,
                                        };
                                        self.rule_error = None;
                                        let edit_rule_index = self.edit_rule_index;
                                        modify(&ipc, move |c| {
                                            if let Some(index) = edit_rule_index {
                                                if let Some(existing) = c.rules.get_mut(index) {
                                                    let enabled = existing.enabled;
                                                    *existing = Rule { enabled, ..rule };
                                                }
                                            } else {
                                                c.rules.push(rule);
                                            }
                                        });
                                        self.reset_rule_form();
                                    }
                                    if self.edit_rule_index.is_some()
                                        && ui.button(i18n::text(language, "Cancel edit")).clicked()
                                    {
                                        self.reset_rule_form();
                                    }
                                });
                            });
                        ui.separator();
                    }

                    // ------------------------------------------------ log
                    if self.page == Page::Activity {
                        ui.heading(i18n::text(language, "Log"));
                        if self.cached_logs.is_empty() {
                            ui.label(i18n::text(language, "No events have been recorded yet."));
                        }
                        egui::ScrollArea::vertical()
                            .id_salt("log")
                            .max_height(600.0)
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                for l in &self.cached_logs {
                                    egui::Frame::group(ui.style()).show(ui, |ui| {
                                        ui.monospace(i18n::log_line(language, l).as_ref());
                                    });
                                }
                            });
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
    let res = eframe::run_native(
        sys::WINDOW_TITLE,
        opts,
        Box::new(move |cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.selection.bg_fill = egui::Color32::from_rgb(34, 111, 101);
            visuals.widgets.active.bg_fill = egui::Color32::from_rgb(43, 139, 125);
            visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(42, 55, 62);
            cc.egui_ctx.set_visuals(visuals);
            Ok(Box::new(App::new(ipc, *initial, just_updated_version)))
        }),
    );
    if res.is_ok() {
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
    let just_updated_version = updater::take_post_update_banner();
    if let Some(ver) = &just_updated_version {
        engine::log(&shared, format!("updated to v{ver}"));
    }
    match updater::take_update_result() {
        Ok(Some(result)) if !result.success => engine::log(
            &shared,
            format!("update to v{} failed: {}", result.version, result.message),
        ),
        Ok(Some(_)) | Ok(None) => {}
        Err(e) => engine::log(&shared, format!("could not read update result: {e:#}")),
    }
    let start_hidden = !reopen_flag && (tray_flag || engine::lock(&shared).cfg.start_hidden);
    let tray_ok = Arc::new(AtomicBool::new(false));
    let updates = new_update_handle();
    let Ok((ui_pipe, ipc_token)) =
        start_ipc_server(shared.clone(), tray_ok.clone(), updates.clone())
    else {
        return Ok(());
    };
    sys::set_ipc_token(ipc_token);

    let updates_for_idle = updates.clone();
    engine::set_on_idle_hook(move || {
        updates_for_idle.1.notify_all();
    });
    sim_display::updater::cleanup_stale_stage_dirs();
    engine::spawn(shared.clone());
    tray::spawn(shared.clone(), tray_ok.clone(), ui_pipe.clone());
    tray::wait_ready(Duration::from_secs(2));
    spawn_update_worker(shared.clone(), tray_ok, updates);
    sim_display::cpu_diag::start_if_enabled(shared);

    if !start_hidden {
        sys::open_ui_window(&ui_pipe, just_updated_version.as_deref());
    }

    sys::idle_message_loop();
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
