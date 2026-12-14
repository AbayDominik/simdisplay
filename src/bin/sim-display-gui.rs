#![windows_subsystem = "windows"]
use eframe::egui;
use serde::{Deserialize, Serialize};
use sim_display::config::{self, Config, FullscreenRule, Language, Rule, WindowRule};
use sim_display::display::{self, MonitorState, Profile};
use sim_display::engine::{self, Cmd, SharedRef};
use sim_display::layout;
use sim_display::updater::{self, ReleaseInfo};
use sim_display::win_acl::SecurityDescriptor;
use sim_display::{i18n, sys, tray};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufRead, BufReader, Read as _, Write};
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE,
    INVALID_HANDLE_VALUE,
};
use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_SHARE_NONE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, WaitNamedPipeW, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

const MONITOR_REFRESH_INTERVAL: Duration = Duration::from_secs(60);
const PERIODIC_UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

fn idle_repaint_interval(focused: bool) -> Duration {
    if focused {
        Duration::from_secs(5)
    } else {
        Duration::from_secs(10)
    }
}

#[derive(Serialize, Deserialize)]
enum IpcCmd {
    Revert,
    Isolate(Option<String>),
    Apply(String),
    ApplyWindow(String),
    Launch(String),
}

const MAX_IPC_LINE_BYTES: usize = 256 * 1024;
const MAX_CONCURRENT_IPC_CLIENTS: usize = 16;

#[derive(Serialize, Deserialize)]
enum IpcRequest {
    GetState { include_logs: bool },
    ModifyConfig(Config),
    SendCmd(IpcCmd),
    Log(String),
    CaptureWindowRect(String),
    CheckUpdates,
    InstallUpdate,
    DismissUpdate,
    Quit,
}

#[derive(Deserialize)]
struct AuthenticatedIpcRequest {
    token: String,
    req: IpcRequest,
}

#[derive(Serialize)]
struct OutgoingIpcRequest<'a> {
    token: &'a str,
    req: &'a IpcRequest,
}

fn generate_ipc_token() -> String {
    let mut raw = [0u8; 32];
    unsafe {
        BCryptGenRandom(None, &mut raw, BCRYPT_USE_SYSTEM_PREFERRED_RNG)
            .ok()
            .expect("BCryptGenRandom failed");
    }
    let mut token = String::with_capacity(64);
    for b in raw {
        let _ = write!(token, "{b:02x}");
    }
    token
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn looks_like_http_request(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("GET ")
        || trimmed.starts_with("POST ")
        || trimmed.starts_with("HEAD ")
        || trimmed.starts_with("PUT ")
        || trimmed.starts_with("DELETE ")
        || trimmed.starts_with("OPTIONS ")
        || trimmed.starts_with("PATCH ")
        || trimmed.starts_with("CONNECT ")
        || trimmed.starts_with("TRACE ")
}

#[derive(Clone, Serialize, Deserialize)]
struct UiSnapshot {
    cfg: Config,
    config_saved_revision: u64,
    status: String,
    elevated: bool,
    tray_ok: bool,
    logs: Option<Vec<String>>,
    log_count: u64,
    update_checking: bool,
    update_installing: bool,
    update_available_version: Option<String>,
    update_status: Option<String>,
}

#[derive(Serialize, Deserialize)]
enum IpcResponse {
    State(Box<UiSnapshot>),
    WindowRect(Result<Option<[i32; 4]>, String>),
    Ack,
}

struct UpdateShared {
    check_now: bool,
    install_req: Option<(ReleaseInfo, bool)>,
    checking: bool,
    installing: bool,
    available: Option<ReleaseInfo>,
    status: Option<String>,
    startup_checked: bool,
}

type UpdateHandle = Arc<(Mutex<UpdateShared>, Condvar)>;

fn new_update_handle() -> UpdateHandle {
    Arc::new((
        Mutex::new(UpdateShared {
            check_now: false,
            install_req: None,
            checking: false,
            installing: false,
            available: None,
            status: None,
            startup_checked: false,
        }),
        Condvar::new(),
    ))
}

fn build_snapshot(
    shared: &SharedRef,
    tray_ok: &AtomicBool,
    updates: &UpdateHandle,
    include_logs: bool,
) -> UiSnapshot {
    let (cfg, config_saved_revision, status, elevated, logs, log_count) = {
        let g = engine::lock(shared);
        let logs = if include_logs {
            Some(g.log.iter().cloned().collect())
        } else {
            None
        };
        (
            g.cfg.clone(),
            g.config_saved_revision,
            g.status.clone(),
            g.elevated,
            logs,
            g.log_count,
        )
    };
    let (update_checking, update_installing, update_available_version, update_status) = {
        let st = updates.0.lock().unwrap_or_else(|e| e.into_inner());
        (
            st.checking,
            st.installing,
            st.available.as_ref().map(|r| r.version.clone()),
            st.status.clone(),
        )
    };
    UiSnapshot {
        cfg,
        config_saved_revision,
        status,
        elevated,
        tray_ok: tray_ok.load(Ordering::Relaxed),
        logs,
        log_count,
        update_checking,
        update_installing,
        update_available_version,
        update_status,
    }
}

fn handle_ipc_request(
    req: IpcRequest,
    shared: &SharedRef,
    tray_ok: &Arc<AtomicBool>,
    updates: &UpdateHandle,
) -> IpcResponse {
    match req {
        IpcRequest::GetState { include_logs } => IpcResponse::State(Box::new(build_snapshot(
            shared,
            tray_ok,
            updates,
            include_logs,
        ))),
        IpcRequest::ModifyConfig(mut new_cfg) => {
            new_cfg.normalize();
            let (cfg_to_save, hotkey_changed, check_enabled, auto_enabled) = {
                let mut g = engine::lock(shared);
                let hotkey_changed = g.cfg.restore_hotkey != new_cfg.restore_hotkey;
                let check_enabled = !g.cfg.check_updates && new_cfg.check_updates;
                let auto_enabled = !g.cfg.auto_update && new_cfg.auto_update;
                g.cfg = new_cfg;
                g.config_saved_revision = g.config_saved_revision.wrapping_add(1);
                (g.cfg.clone(), hotkey_changed, check_enabled, auto_enabled)
            };
            let save_res = config::save(&cfg_to_save);
            engine::notify_changed(shared);
            if let Err(e) = save_res {
                engine::log(shared, format!("save failed: {e:#}"));
            }
            if hotkey_changed {
                tray::reload_hotkey();
            }
            if check_enabled {
                let (lock, cvar) = &**updates;
                let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                st.startup_checked = false;
                cvar.notify_all();
            } else if auto_enabled {
                updates.1.notify_all();
            }
            IpcResponse::State(Box::new(build_snapshot(shared, tray_ok, updates, false)))
        }
        IpcRequest::SendCmd(cmd) => {
            let engine_cmd = match cmd {
                IpcCmd::Revert => Cmd::Revert,
                IpcCmd::Isolate(path) => Cmd::Isolate(path),
                IpcCmd::Apply(name) => Cmd::Apply(name),
                IpcCmd::ApplyWindow(exe) => Cmd::ApplyWindow(exe),
                IpcCmd::Launch(exe) => Cmd::Launch(exe),
            };
            engine::send(shared, engine_cmd);
            IpcResponse::State(Box::new(build_snapshot(shared, tray_ok, updates, false)))
        }
        IpcRequest::Log(msg) => {
            let sanitized: String = msg
                .chars()
                .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
                .filter(|c| !c.is_control())
                .collect();
            engine::log(shared, sanitized);
            IpcResponse::Ack
        }
        IpcRequest::CaptureWindowRect(exe) => {
            let res = engine::capture_exe_window_rect(&exe).map_err(|e| format!("{e:#}"));
            IpcResponse::WindowRect(res)
        }
        IpcRequest::CheckUpdates => {
            let (lock, cvar) = &**updates;
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            if !st.checking && !st.installing {
                st.check_now = true;
                cvar.notify_all();
            }
            drop(st);
            IpcResponse::State(Box::new(build_snapshot(shared, tray_ok, updates, false)))
        }
        IpcRequest::InstallUpdate => {
            let (lock, cvar) = &**updates;
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            if !st.installing {
                if let Some(rel) = st.available.clone() {
                    st.install_req = Some((rel, true));
                    cvar.notify_all();
                }
            }
            drop(st);
            IpcResponse::State(Box::new(build_snapshot(shared, tray_ok, updates, false)))
        }
        IpcRequest::DismissUpdate => {
            {
                let mut st = updates.0.lock().unwrap_or_else(|e| e.into_inner());
                st.available = None;
            }
            IpcResponse::State(Box::new(build_snapshot(shared, tray_ok, updates, false)))
        }
        IpcRequest::Quit => {
            if tray_ok.load(Ordering::Relaxed) {
                tray::request_quit();
            } else {
                engine::revert(shared);
                std::process::exit(0);
            }
            IpcResponse::Ack
        }
    }
}

fn create_pipe_instance(
    wide_name: &[u16],
    sd: &SecurityDescriptor,
    first: bool,
) -> Result<HANDLE, u32> {
    let mut open_mode = PIPE_ACCESS_DUPLEX;
    if first {
        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let handle = unsafe {
        CreateNamedPipeW(
            PCWSTR(wide_name.as_ptr()),
            open_mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            65536,
            65536,
            0,
            Some(sd.as_security_attributes()),
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle.is_invalid() {
        Err(unsafe { GetLastError().0 })
    } else {
        Ok(handle)
    }
}

fn start_ipc_server(
    shared: SharedRef,
    tray_ok: Arc<AtomicBool>,
    updates: UpdateHandle,
) -> anyhow::Result<(String, String)> {
    let token = generate_ipc_token();
    let pipe_name = format!(
        r"\\.\pipe\sim-display-{}-{}",
        std::process::id(),
        &token[..16]
    );
    let wide_name: Arc<Vec<u16>> =
        Arc::new(pipe_name.encode_utf16().chain(std::iter::once(0)).collect());
    let sd = Arc::new(SecurityDescriptor::current_user_only(
        GENERIC_READ.0 | GENERIC_WRITE.0,
    )?);
    let first_pipe = create_pipe_instance(&wide_name, &sd, true)
        .map_err(|code| anyhow::anyhow!("CreateNamedPipeW failed ({code})"))?;
    let server_token = Arc::new(token.clone());
    let active_clients = Arc::new(AtomicUsize::new(0));

    let first_pipe_raw = first_pipe.0 as usize;
    std::thread::spawn(move || {
        sim_display::cpu_diag::register_current_thread("ipc-accept");
        let mut next_pipe = Some(windows::Win32::Foundation::HANDLE(first_pipe_raw as *mut _));
        loop {
            let pipe = match next_pipe.take() {
                Some(h) => h,
                None => match create_pipe_instance(&wide_name, &sd, false) {
                    Ok(h) => h,
                    Err(_) => {
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                },
            };

            let connected = match unsafe { ConnectNamedPipe(pipe, None) } {
                Ok(()) => true,
                Err(_) => unsafe { GetLastError() == ERROR_PIPE_CONNECTED },
            };
            if !connected {
                unsafe {
                    let _ = CloseHandle(pipe);
                }
                continue;
            }

            let shared = shared.clone();
            let tray_ok = tray_ok.clone();
            let updates = updates.clone();
            if active_clients.load(Ordering::Acquire) >= MAX_CONCURRENT_IPC_CLIENTS {
                unsafe {
                    let _ = CloseHandle(pipe);
                }
                continue;
            }
            active_clients.fetch_add(1, Ordering::AcqRel);
            let active_clients_guard = active_clients.clone();
            let expected_token = server_token.clone();
            let pipe_raw = pipe.0 as usize;
            std::thread::spawn(move || {
                struct ClientSlot(Arc<AtomicUsize>);
                impl Drop for ClientSlot {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                let _slot = ClientSlot(active_clients_guard);
                let file = unsafe { File::from_raw_handle(pipe_raw as RawHandle) };
                let mut reader = BufReader::new(file);
                let mut line = String::new();
                loop {
                    line.clear();
                    let read_res = (&mut reader)
                        .take((MAX_IPC_LINE_BYTES + 1) as u64)
                        .read_line(&mut line);
                    match read_res {
                        Ok(0) | Err(_) => break,
                        Ok(n) if n > MAX_IPC_LINE_BYTES || !line.ends_with('\n') => break,
                        Ok(_) => {}
                    }
                    let trimmed = line.trim();
                    if looks_like_http_request(trimmed) {
                        break;
                    }
                    let Ok(envelope) = serde_json::from_str::<AuthenticatedIpcRequest>(trimmed)
                    else {
                        break;
                    };
                    if !constant_time_eq(envelope.token.as_bytes(), expected_token.as_bytes()) {
                        break;
                    }
                    let resp = handle_ipc_request(envelope.req, &shared, &tray_ok, &updates);
                    let Ok(mut encoded) = serde_json::to_string(&resp) else {
                        break;
                    };
                    encoded.push('\n');
                    let writer = reader.get_mut();
                    if writer.write_all(encoded.as_bytes()).is_err() || writer.flush().is_err() {
                        break;
                    }
                }
            });
        }
    });

    Ok((pipe_name, token))
}

struct IpcClientInner {
    wide_pipe: Vec<u16>,
    token: String,
    conn: Mutex<Option<BufReader<File>>>,
    latest_cfg: Mutex<Config>,
}

type IpcClient = Arc<IpcClientInner>;

fn new_ipc_client(pipe_name: String, token: String) -> IpcClient {
    let wide_pipe = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();
    Arc::new(IpcClientInner {
        wide_pipe,
        token,
        conn: Mutex::new(None),
        latest_cfg: Mutex::new(Config::default()),
    })
}

fn connect_pipe_client(wide_pipe: &[u16]) -> Option<BufReader<File>> {
    if !unsafe { WaitNamedPipeW(PCWSTR(wide_pipe.as_ptr()), 2000) }.as_bool() {
        return None;
    }
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide_pipe.as_ptr()),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .ok()?;
    if handle == INVALID_HANDLE_VALUE || handle.is_invalid() {
        return None;
    }
    let file = unsafe { File::from_raw_handle(handle.0 as RawHandle) };
    Some(BufReader::new(file))
}

fn ipc_call(client: &IpcClient, req: &IpcRequest) -> Option<IpcResponse> {
    let envelope = OutgoingIpcRequest {
        token: &client.token,
        req,
    };
    let mut encoded = serde_json::to_string(&envelope).ok()?;
    encoded.push('\n');
    let mut guard = client.conn.lock().unwrap_or_else(|e| e.into_inner());
    for _attempt in 0..2 {
        if guard.is_none() {
            *guard = connect_pipe_client(&client.wide_pipe);
        }
        let reader = guard.as_mut()?;
        {
            let writer = reader.get_mut();
            if writer.write_all(encoded.as_bytes()).is_err() || writer.flush().is_err() {
                *guard = None;
                continue;
            }
        }
        let mut line = String::new();
        let read_res = reader
            .take((MAX_IPC_LINE_BYTES + 1) as u64)
            .read_line(&mut line);
        match read_res {
            Ok(0) | Err(_) => {
                *guard = None;
                continue;
            }
            Ok(n) if n > MAX_IPC_LINE_BYTES || !line.ends_with('\n') => {
                *guard = None;
                continue;
            }
            Ok(_) => {}
        }
        if let Ok(resp) = serde_json::from_str::<IpcResponse>(line.trim()) {
            return Some(resp);
        }
        *guard = None;
    }
    None
}

fn spawn_update_worker(shared: SharedRef, tray_ok: Arc<AtomicBool>, updates: UpdateHandle) {
    std::thread::spawn(move || {
        sim_display::cpu_diag::register_current_thread("updater");
        let (lock, cvar) = &*updates;
        {
            let st = lock.lock().unwrap_or_else(|e| e.into_inner());
            let _ = cvar.wait_timeout(st, Duration::from_secs(3));
        }
        loop {
            let (check_updates, auto_update, language, is_idle) = {
                let g = engine::lock(&shared);
                (
                    g.cfg.check_updates,
                    g.cfg.auto_update,
                    g.cfg.language,
                    g.status == "idle",
                )
            };

            let (do_install, do_check, silent) = {
                let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(req) = st.install_req.take() {
                    st.installing = true;
                    st.status = Some("Downloading and verifying update...".into());
                    (Some(req), false, false)
                } else if st.check_now {
                    st.check_now = false;
                    st.checking = true;
                    st.status = Some("Checking for updates...".into());
                    (None, true, false)
                } else if !st.startup_checked && check_updates {
                    st.startup_checked = true;
                    st.checking = true;
                    (None, true, true)
                } else if let Some(rel) = st.available.clone().filter(|_| auto_update && is_idle) {
                    st.installing = true;
                    st.status = Some("Downloading and verifying update...".into());
                    (Some((rel, sys::has_ui_window())), false, false)
                } else {
                    (None, false, false)
                }
            };

            if let Some((rel, reopen_gui)) = do_install {
                let reopen = reopen_gui || sys::has_ui_window();
                engine::log(&shared, format!("downloading Sim Display v{}", rel.version));
                match updater::download_and_install(&rel, reopen) {
                    Ok(()) => {
                        sys::close_ui_window();
                        if tray_ok.load(Ordering::Relaxed) {
                            tray::request_quit();
                            tray::wait_for_shutdown(Duration::from_secs(5));
                        }
                        std::process::exit(0);
                    }
                    Err(e) => {
                        engine::log(&shared, format!("update failed: {e:#}"));
                        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                        st.installing = false;
                        st.status =
                            Some(format!("{}: {e:#}", i18n::text(language, "Update failed")));
                    }
                }
                continue;
            }

            if do_check {
                let res = updater::check_latest().map_err(|e| format!("{e:#}"));
                let mut auto_rel = None;
                {
                    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    st.checking = false;
                    match res {
                        Ok(Some(rel)) => {
                            engine::log(&shared, format!("update available: v{}", rel.version));
                            st.status = Some(format!("v{}", rel.version));
                            st.available = Some(rel.clone());
                            if auto_update && engine::lock(&shared).status == "idle" {
                                auto_rel = Some(rel);
                            }
                        }
                        Ok(None) => {
                            if !silent {
                                st.status = Some("Up to date".into());
                            }
                        }
                        Err(e) => {
                            if !silent {
                                st.status = Some(format!(
                                    "{}: {e}",
                                    i18n::text(language, "Update check failed")
                                ));
                            }
                        }
                    }
                }
                if let Some(rel) = auto_rel {
                    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    st.install_req = Some((rel, sys::has_ui_window()));
                    continue;
                }
            }

            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            if st.install_req.is_some() || st.check_now {
                continue;
            }
            let (next_st, timeout) = cvar
                .wait_timeout(st, PERIODIC_UPDATE_CHECK_INTERVAL)
                .unwrap_or_else(|e| e.into_inner());
            st = next_st;
            if timeout.timed_out() && check_updates {
                st.startup_checked = false;
            }
        }
    });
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

fn modify(ipc: &IpcClient, f: impl FnOnce(&mut Config)) {
    let next_cfg = {
        let mut cfg = ipc.latest_cfg.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut cfg);
        cfg.clone()
    };
    if let Some(IpcResponse::State(snap)) = ipc_call(ipc, &IpcRequest::ModifyConfig(next_cfg)) {
        *ipc.latest_cfg.lock().unwrap_or_else(|e| e.into_inner()) = snap.cfg;
    }
}

fn send_cmd(ipc: &IpcClient, cmd: IpcCmd) {
    let _ = ipc_call(ipc, &IpcRequest::SendCmd(cmd));
}

fn log_msg(ipc: &IpcClient, msg: String) {
    let _ = ipc_call(ipc, &IpcRequest::Log(msg));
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

fn monitor_map(
    ui: &mut egui::Ui,
    monitors: &[MonitorState],
    height: f32,
    id_salt: &str,
    language: Language,
) {
    let width = ui.available_width().max(160.0);
    let (canvas, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let painter = ui.painter_at(canvas);
    painter.rect_filled(canvas, 8.0, egui::Color32::from_rgb(23, 28, 35));

    let connected: Vec<_> = monitors
        .iter()
        .filter(|m| m.width > 0 && m.height > 0)
        .collect();
    if connected.is_empty() {
        painter.text(
            canvas.center(),
            egui::Align2::CENTER_CENTER,
            i18n::text(language, "No monitor layout available"),
            egui::FontId::proportional(14.0),
            egui::Color32::from_rgb(155, 165, 178),
        );
        return;
    }
    let min_x = connected.iter().map(|m| i64::from(m.x)).min().unwrap_or(0);
    let min_y = connected.iter().map(|m| i64::from(m.y)).min().unwrap_or(0);
    let max_x = connected
        .iter()
        .map(|m| i64::from(m.x) + i64::from(m.width))
        .max()
        .unwrap_or(min_x + 1);
    let max_y = connected
        .iter()
        .map(|m| i64::from(m.y) + i64::from(m.height))
        .max()
        .unwrap_or(min_y + 1);
    let span_w = (max_x - min_x).max(1) as f32;
    let span_h = (max_y - min_y).max(1) as f32;
    let inner = canvas.shrink(16.0);
    let scale = (inner.width() / span_w).min(inner.height() / span_h);
    let map_size = egui::vec2(span_w * scale, span_h * scale);
    let origin = inner.center() - map_size * 0.5;
    let colors = [
        egui::Color32::from_rgb(56, 117, 184),
        egui::Color32::from_rgb(46, 151, 139),
        egui::Color32::from_rgb(145, 105, 190),
        egui::Color32::from_rgb(190, 125, 65),
    ];

    for (index, monitor) in connected.iter().enumerate() {
        let rect = egui::Rect::from_min_size(
            origin
                + egui::vec2(
                    (i64::from(monitor.x) - min_x) as f32 * scale,
                    (i64::from(monitor.y) - min_y) as f32 * scale,
                ),
            egui::vec2(monitor.width as f32 * scale, monitor.height as f32 * scale),
        );
        let primary = monitor.x == 0 && monitor.y == 0;
        let fill = colors[index % colors.len()];
        painter.rect_filled(rect, 5.0, fill.gamma_multiply(0.58));
        painter.rect_stroke(
            rect,
            5.0,
            egui::Stroke::new(
                if primary { 2.0_f32 } else { 1.0_f32 },
                if primary {
                    egui::Color32::from_rgb(245, 190, 90)
                } else {
                    fill
                },
            ),
            egui::StrokeKind::Inside,
        );
        if rect.width() >= 72.0 && rect.height() >= 42.0 {
            painter.text(
                rect.center() - egui::vec2(0.0, 7.0),
                egui::Align2::CENTER_CENTER,
                format!("{} {}", i18n::text(language, "Display"), index + 1),
                egui::FontId::proportional(13.0),
                egui::Color32::WHITE,
            );
            painter.text(
                rect.center() + egui::vec2(0.0, 10.0),
                egui::Align2::CENTER_CENTER,
                format!("{} x {}", monitor.width, monitor.height),
                egui::FontId::proportional(10.0),
                egui::Color32::from_rgb(215, 224, 233),
            );
        } else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                format!("{}", index + 1),
                egui::FontId::proportional(13.0),
                egui::Color32::WHITE,
            );
        }
        let hit = ui.interact(
            rect,
            ui.make_persistent_id(("monitor-map", id_salt, index)),
            egui::Sense::hover(),
        );
        let name = monitor.name.clone();
        let (w, h, hz, mx, my, scale) = (
            monitor.width,
            monitor.height,
            monitor.refresh,
            monitor.x,
            monitor.y,
            monitor.scale,
        );
        hit.on_hover_ui(move |ui| {
            ui.label(format!(
                "{name}\n{w} x {h} @ {hz} Hz\n{}: {mx}, {my}\n{}: {scale}%{}",
                i18n::text(language, "Position"),
                i18n::text(language, "Scale"),
                if primary {
                    if language == Language::Hungarian {
                        "\nElsődleges kijelző"
                    } else {
                        "\nPrimary display"
                    }
                } else {
                    ""
                }
            ));
        });
    }
}

struct App {
    ipc: IpcClient,
    tray_ok: bool,
    cached_cfg: Config,
    cached_cfg_rev: u64,
    cached_status: String,
    elevated: bool,
    page: Page,
    monitors: Vec<MonitorState>,
    last_monitor_refresh: Instant,
    last_monitor_error: Option<String>,
    pending_profile_overwrite: Option<Profile>,
    pending_profile_delete: Option<String>,
    profile_warning: Option<&'static str>,
    startup_on: bool,
    hotkey_draft: String,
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
    win_mode: usize, // 0 none, 1 span all, 2 custom rect
    borderless: bool,
    delay_ms: u64,
    rect: [i32; 4],
    cached_logs: Vec<String>,
    cached_log_count: u64,
    ipc_failures: u8,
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
        let hotkey_draft = initial.cfg.restore_hotkey.clone();
        *ipc.latest_cfg.lock().unwrap_or_else(|e| e.into_inner()) = initial.cfg.clone();
        App {
            ipc_failures: 0,
            ipc,
            tray_ok: initial.tray_ok,
            cached_cfg: initial.cfg,
            cached_cfg_rev: initial.config_saved_revision,
            cached_status: initial.status,
            elevated: initial.elevated,
            page: Page::Overview,
            monitors,
            last_monitor_refresh: Instant::now(),
            last_monitor_error: None,
            pending_profile_overwrite: None,
            pending_profile_delete: None,
            profile_warning: None,
            startup_on: sys::startup_enabled(),
            hotkey_draft,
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
            last_ppp: 1.0,
            rule_isolate: false,
            rule_keep: None,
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
        if snap.config_saved_revision != self.cached_cfg_rev {
            self.cached_cfg = snap.cfg.clone();
            self.cached_cfg_rev = snap.config_saved_revision;
            *self
                .ipc
                .latest_cfg
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = snap.cfg;
        }
        if self.cached_status != snap.status {
            self.cached_status = snap.status;
        }
        if let Some(logs) = snap.logs {
            self.cached_logs = logs;
            self.cached_log_count = snap.log_count;
        }
        self.update_checking = snap.update_checking;
        self.update_installing = snap.update_installing;
        self.update_available_version = snap.update_available_version;
        self.update_status = snap.update_status;
    }

    fn sync_from_daemon(&mut self) {
        let include_logs = self.page == Page::Activity;
        match ipc_call(&self.ipc, &IpcRequest::GetState { include_logs }) {
            Some(IpcResponse::State(snap)) => {
                self.ipc_failures = 0;
                self.apply_snapshot(*snap);
            }
            None => {
                self.ipc_failures = self.ipc_failures.saturating_add(1);
                if self.ipc_failures >= 5 {
                    std::process::exit(0);
                }
            }
            _ => {}
        }
    }

    fn refresh_monitors(&mut self) {
        match display::capture() {
            Ok(monitors) => {
                self.monitors = monitors;
                self.last_monitor_error = None;
            }
            Err(e) => {
                let error = format!("{e:#}");
                if self.last_monitor_error.as_deref() != Some(&error) {
                    log_msg(&self.ipc, format!("monitor refresh failed: {error}"));
                    self.last_monitor_error = Some(error);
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
        let ppp = ctx.pixels_per_point();
        if (sr.width() > 0.0 && sr.width() < 420.0)
            || (sr.height() > 0.0 && sr.height() < 320.0)
            || (ppp - self.last_ppp).abs() > 0.01
        {
            self.last_ppp = ppp;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                sr.width().max(420.0),
                sr.height().max(320.0),
            )));
            ctx.request_repaint_after(Duration::from_millis(200));
        }

        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(false));
        ctx.request_repaint_after(idle_repaint_interval(focused));

        if focused
            && matches!(self.page, Page::Overview | Page::Layouts)
            && self.last_monitor_refresh.elapsed() >= MONITOR_REFRESH_INTERVAL
        {
            self.refresh_monitors();
            self.last_monitor_refresh = Instant::now();
        }
        self.sync_from_daemon();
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
                    ui.colored_label(
                        status_color,
                        format!("● {}", i18n::status(language, &self.cached_status)),
                    );
                });
            });
            ui.separator();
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
                                    if self.cached_cfg.watcher_enabled {
                                        "On"
                                    } else {
                                        "Off"
                                    }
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
                                for monitor in &self.monitors {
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
                                            let _ = ipc_call(&ipc, &IpcRequest::Quit);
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
                                        ui.label(i18n::text(
                                            language,
                                            match m.as_str() {
                                                "Checking for updates..." => {
                                                    "Checking for updates..."
                                                }
                                                "Downloading and verifying update..." => {
                                                    "Downloading and verifying update..."
                                                }
                                                "Up to date" => "Up to date",
                                                _ => "",
                                            },
                                        ));
                                        if !matches!(
                                            m.as_str(),
                                            "Checking for updates..."
                                                | "Downloading and verifying update..."
                                                | "Up to date"
                                        ) {
                                            ui.label(m);
                                        }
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
                                        if ui
                                            .add(
                                                egui::DragValue::new(&mut hz)
                                                    .suffix(" Hz")
                                                    .range(30..=500),
                                            )
                                            .changed()
                                        {
                                            let exact = display::exact_refresh_for_monitor(m, hz);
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
                                            send_cmd(
                                                &ipc,
                                                IpcCmd::ApplyWindow(
                                                    self.cached_cfg.rules[index].exe.clone(),
                                                ),
                                            );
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
                                        send_cmd(&ipc, IpcCmd::Launch(r.exe.clone()));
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
                                        send_cmd(&ipc, IpcCmd::ApplyWindow(r.exe.clone()));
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
                                if language == Language::Hungarian {
                                    ui.label(format!(
                                        "      {prof} | {iso} | visszaállítás kilépéskor: {} | visszaállítás Alt-Tabkor: {} | {win}",
                                        revert_label,
                                        alt_tab_label
                                    ));
                                } else {
                                    ui.label(format!(
                                        "      {prof} | {iso} | revert: {} | restore on alt-tab: {} | {win}",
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
                                    ui.text_edit_singleline(&mut self.rule_exe)
                                        .on_hover_text(i18n::text(
                                            language,
                                            "The selected executable name is used to find the running game window.",
                                        ));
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
                                ui.horizontal(|ui| {
                                    ui.checkbox(
                                        &mut self.rule_isolate,
                                        i18n::text(language, "switch other monitors off"),
                                    )
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Turn off every monitor except the selected one while this game is running.",
                                    ));
                                    if self.rule_isolate {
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
                                    let forced_revert = self.rule_isolate || self.rule_alttab;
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
                                    ui.checkbox(
                                        &mut self.rule_alttab,
                                        i18n::text(language, "restore when I alt-tab away"),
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
                                                            "Could not reach background engine."
                                                                .into(),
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
                                        let duplicate = self
                                            .cached_cfg
                                            .rules
                                            .iter()
                                            .enumerate()
                                            .any(|(index, rule)| {
                                                Some(index) != self.edit_rule_index
                                                    && rule.exe.eq_ignore_ascii_case(&exe)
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
                                        let rule = Rule {
                                            id: self.rule_id.clone(),
                                            exe,
                                            exe_path,
                                            window_title,
                                            profile: self.rule_profile.clone(),
                                            revert_on_exit: self.rule_revert
                                                || self.rule_isolate
                                                || self.rule_alttab,
                                            enabled: true,
                                            window,
                                            launch,
                                            launch_args,
                                            pre_launch,
                                            post_exit,
                                            hdr: self.rule_hdr,
                                            isolate: self.rule_isolate,
                                            keep_monitor: if self.rule_isolate {
                                                self.rule_keep.clone()
                                            } else {
                                                None
                                            },
                                            restore_on_alt_tab: self.rule_alttab,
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
        rgba: include_bytes!("../../assets/icon-64.rgba").to_vec(),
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
    spawn_update_worker(shared.clone(), tray_ok.clone(), updates.clone());
    sim_display::cpu_diag::start_if_enabled(shared.clone());

    if !start_hidden {
        sys::open_ui_window(&ui_pipe, just_updated_version.as_deref());
    }

    sys::idle_message_loop();
    Ok(())
}

fn main() -> Result<(), eframe::Error> {
    sim_display::init_process();
    let args: Vec<String> = std::env::args().collect();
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
