use crate::update_worker::UpdateHandle;
use serde::{Deserialize, Serialize};
use sim_display::config::{self, Config, SurroundRule};
use sim_display::engine::{self, Cmd, SharedRef};
use sim_display::tray;
use sim_display::win_acl::SecurityDescriptor;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufRead, BufReader, Read as _, Write};
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE,
    HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_FIRST_PIPE_INSTANCE,
    FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, WaitNamedPipeW, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject, INFINITE};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

const IPC_CLIENT_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const IPC_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Serialize, Deserialize)]
pub enum IpcCmd {
    Revert,
    Isolate(Option<String>),
    Apply(String),
    ApplyWindow(String),
    Launch(String),
    EnableSurround(SurroundRule),
    DisableSurround,
}

const MAX_IPC_LINE_BYTES: usize = 256 * 1024;
const MAX_CONCURRENT_IPC_CLIENTS: usize = 16;

#[derive(Serialize, Deserialize)]
#[allow(clippy::large_enum_variant)]
pub enum IpcRequest {
    GetState {
        include_logs: bool,
        #[serde(default)]
        since_log_count: u64,
        #[serde(default)]
        since_cfg_rev: Option<u64>,
    },
    ModifyConfig {
        cfg: Config,
        #[serde(default)]
        base_rev: Option<u64>,
    },
    SendCmd(IpcCmd),
    Log(String),
    CaptureWindowRect(String),
    CheckUpdates,
    InstallUpdate,
    DismissUpdate,
    Quit,
    QuitWithoutRevert,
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

fn generate_ipc_token() -> anyhow::Result<String> {
    let mut raw = [0u8; 32];
    unsafe {
        BCryptGenRandom(None, &mut raw, BCRYPT_USE_SYSTEM_PREFERRED_RNG)
            .ok()
            .map_err(|e| anyhow::anyhow!("BCryptGenRandom failed: {e}"))?;
    }
    let mut token = String::with_capacity(64);
    for b in raw {
        let _ = write!(token, "{b:02x}");
    }
    Ok(token)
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
pub struct UiSnapshot {
    #[serde(default)]
    pub cfg: Option<Config>,
    pub config_saved_revision: u64,
    #[serde(default)]
    pub display_revision: u64,
    pub status: String,
    pub elevated: bool,
    pub tray_ok: bool,
    pub logs: Option<Vec<String>>,
    #[serde(default)]
    pub logs_incremental: bool,
    pub log_count: u64,
    pub update_checking: bool,
    pub update_installing: bool,
    pub update_available_version: Option<String>,
    pub update_status: Option<String>,
    #[serde(default)]
    pub config_error: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub enum IpcResponse {
    State(Box<UiSnapshot>),
    WindowRect(Result<Option<[i32; 4]>, String>),
    Ack,
}

fn build_snapshot(
    shared: &SharedRef,
    tray_ok: &AtomicBool,
    updates: &UpdateHandle,
    include_logs: bool,
    since_log_count: u64,
    since_cfg_rev: Option<u64>,
) -> UiSnapshot {
    let (
        cfg,
        config_saved_revision,
        display_revision,
        status,
        elevated,
        logs,
        logs_incremental,
        log_count,
    ) = {
        let g = engine::lock(shared);
        let cfg = if since_cfg_rev == Some(g.config_saved_revision) {
            None
        } else {
            Some((*g.cfg).clone())
        };
        let (logs, logs_incremental) = if include_logs {
            if since_log_count > 0 && since_log_count <= g.log_count {
                let delta = (g.log_count - since_log_count) as usize;
                if delta == 0 {
                    (Some(Vec::new()), true)
                } else if delta <= g.log.len() {
                    let skip = g.log.len() - delta;
                    (Some(g.log.iter().skip(skip).cloned().collect()), true)
                } else {
                    (Some(g.log.iter().cloned().collect()), false)
                }
            } else {
                (Some(g.log.iter().cloned().collect()), false)
            }
        } else {
            (None, false)
        };
        (
            cfg,
            g.config_saved_revision,
            g.display_revision,
            g.status.clone(),
            g.elevated,
            logs,
            logs_incremental,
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
        display_revision,
        status,
        elevated,
        tray_ok: tray_ok.load(Ordering::Acquire),
        logs,
        logs_incremental,
        log_count,
        update_checking,
        update_installing,
        update_available_version,
        update_status,
        config_error: None,
    }
}

fn handle_ipc_request(
    req: IpcRequest,
    shared: &SharedRef,
    tray_ok: &Arc<AtomicBool>,
    updates: &UpdateHandle,
) -> IpcResponse {
    match req {
        IpcRequest::GetState {
            include_logs,
            since_log_count,
            since_cfg_rev,
        } => IpcResponse::State(Box::new(build_snapshot(
            shared,
            tray_ok,
            updates,
            include_logs,
            since_log_count,
            since_cfg_rev,
        ))),
        IpcRequest::ModifyConfig {
            cfg: mut new_cfg,
            base_rev,
        } => {
            let _save_guard = config::lock_save();
            let stale = {
                let g = engine::lock(shared);
                base_rev.is_some_and(|rev| rev != g.config_saved_revision)
            };
            if stale {
                engine::log(
                    shared,
                    "ignored outdated GUI config save; reloaded newer config",
                );
                let mut snap = build_snapshot(shared, tray_ok, updates, true, 0, None);
                snap.config_error = Some(
                    "Your change was not saved because settings were updated elsewhere. The newer settings were reloaded."
                        .into(),
                );
                return IpcResponse::State(Box::new(snap));
            }
            new_cfg.normalize();
            let arc_cfg = Arc::new(new_cfg);
            if let Err(e) = config::save(&arc_cfg) {
                engine::log(shared, format!("save failed: {e:#}"));
                let mut snap = build_snapshot(shared, tray_ok, updates, false, 0, None);
                snap.config_error = Some(format!("Could not save settings: {e:#}"));
                return IpcResponse::State(Box::new(snap));
            }
            let (hotkey_changed, check_enabled, auto_enabled) = {
                let mut g = engine::lock(shared);
                let hotkey_changed = g.cfg.restore_hotkey != arc_cfg.restore_hotkey;
                let check_enabled = !g.cfg.check_updates && arc_cfg.check_updates;
                let auto_enabled = !g.cfg.auto_update && arc_cfg.auto_update;
                g.cfg = Arc::clone(&arc_cfg);
                g.config_saved_revision = g.config_saved_revision.wrapping_add(1);
                (hotkey_changed, check_enabled, auto_enabled)
            };
            engine::notify_changed(shared);
            if hotkey_changed {
                tray::reload_hotkey();
            }
            if check_enabled {
                let (lock, cvar) = &**updates;
                {
                    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    st.startup_checked = false;
                    st.wake_requested = true;
                }
                cvar.notify_all();
            } else if auto_enabled {
                let (lock, cvar) = &**updates;
                {
                    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    st.wake_requested = true;
                }
                cvar.notify_all();
            }
            IpcResponse::State(Box::new(build_snapshot(
                shared, tray_ok, updates, false, 0, None,
            )))
        }
        IpcRequest::SendCmd(cmd) => {
            let engine_cmd = match cmd {
                IpcCmd::Revert => Cmd::Revert,
                IpcCmd::Isolate(path) => Cmd::Isolate(path),
                IpcCmd::Apply(name) => Cmd::Apply(name),
                IpcCmd::ApplyWindow(key) => Cmd::ApplyWindow(key),
                IpcCmd::Launch(key) => Cmd::Launch(key),
                IpcCmd::EnableSurround(sr) => Cmd::EnableSurround(sr),
                IpcCmd::DisableSurround => Cmd::DisableSurround,
            };
            engine::send(shared, engine_cmd);
            let cur_rev = engine::lock(shared).config_saved_revision;
            IpcResponse::State(Box::new(build_snapshot(
                shared,
                tray_ok,
                updates,
                false,
                0,
                Some(cur_rev),
            )))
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
            let cur_rev = engine::lock(shared).config_saved_revision;
            IpcResponse::State(Box::new(build_snapshot(
                shared,
                tray_ok,
                updates,
                false,
                0,
                Some(cur_rev),
            )))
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
            let cur_rev = engine::lock(shared).config_saved_revision;
            IpcResponse::State(Box::new(build_snapshot(
                shared,
                tray_ok,
                updates,
                false,
                0,
                Some(cur_rev),
            )))
        }
        IpcRequest::DismissUpdate => {
            {
                let mut st = updates.0.lock().unwrap_or_else(|e| e.into_inner());
                st.available = None;
            }
            let cur_rev = engine::lock(shared).config_saved_revision;
            IpcResponse::State(Box::new(build_snapshot(
                shared,
                tray_ok,
                updates,
                false,
                0,
                Some(cur_rev),
            )))
        }
        IpcRequest::Quit => {
            if tray_ok.load(Ordering::Acquire) {
                tray::request_quit();
            }
            IpcResponse::Ack
        }
        IpcRequest::QuitWithoutRevert => {
            if tray_ok.load(Ordering::Acquire) {
                tray::request_quit_without_revert();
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
    let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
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

fn connect_pipe_overlapped(pipe: HANDLE) -> bool {
    let Ok(event) = (unsafe { CreateEventW(None, true, false, None) }) else {
        return false;
    };
    let mut ov = OVERLAPPED {
        hEvent: event,
        ..Default::default()
    };
    let ok = match unsafe { ConnectNamedPipe(pipe, Some(&mut ov)) } {
        Ok(()) => true,
        Err(_) => match unsafe { GetLastError() } {
            ERROR_PIPE_CONNECTED => true,
            ERROR_IO_PENDING => {
                let wait = unsafe { WaitForSingleObject(event, INFINITE) };
                if wait == WAIT_OBJECT_0 {
                    let mut transferred = 0u32;
                    unsafe { GetOverlappedResult(pipe, &ov, &mut transferred, false) }.is_ok()
                } else {
                    let _ = unsafe { CancelIoEx(pipe, Some(&ov)) };
                    let mut transferred = 0u32;
                    let _ = unsafe { GetOverlappedResult(pipe, &ov, &mut transferred, true) };
                    false
                }
            }
            _ => false,
        },
    };
    unsafe {
        let _ = CloseHandle(event);
    }
    ok
}

struct OverlappedServerConn {
    pipe: HANDLE,
    event: HANDLE,
    buf: Vec<u8>,
    scan_pos: usize,
}

impl OverlappedServerConn {
    fn new(pipe: HANDLE) -> Option<Self> {
        let event = unsafe { CreateEventW(None, true, false, None) }.ok()?;
        Some(Self {
            pipe,
            event,
            buf: Vec::with_capacity(4096),
            scan_pos: 0,
        })
    }

    fn read_line_timeout(&mut self, max_bytes: usize, timeout: Duration) -> Option<String> {
        let deadline = Instant::now() + timeout;
        let mut chunk = [0u8; 4096];
        loop {
            let search_from = self.scan_pos.min(self.buf.len());
            if let Some(rel) = self.buf[search_from..].iter().position(|&b| b == b'\n') {
                let pos = search_from + rel;
                self.scan_pos = 0;
                if pos > max_bytes {
                    return None;
                }
                let line_bytes: Vec<u8> = self.buf.drain(..=pos).collect();
                return String::from_utf8(line_bytes).ok();
            }
            self.scan_pos = self.buf.len();
            if self.buf.len() > max_bytes {
                return None;
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return None;
            }
            unsafe {
                let _ = ResetEvent(self.event);
            }
            let mut ov = OVERLAPPED {
                hEvent: self.event,
                ..Default::default()
            };
            let mut read_n = 0u32;
            let res = unsafe { ReadFile(self.pipe, Some(&mut chunk), None, Some(&mut ov)) };
            let ok = match res {
                Ok(()) => unsafe { GetOverlappedResult(self.pipe, &ov, &mut read_n, true) }.is_ok(),
                Err(_) if unsafe { GetLastError() } == ERROR_IO_PENDING => {
                    let ms = rem.as_millis().min(u128::from(u32::MAX - 1)) as u32;
                    let wait = unsafe { WaitForSingleObject(self.event, ms.max(1)) };
                    if wait == WAIT_OBJECT_0 {
                        unsafe { GetOverlappedResult(self.pipe, &ov, &mut read_n, false) }.is_ok()
                    } else {
                        let _ = unsafe { CancelIoEx(self.pipe, Some(&ov)) };
                        let mut dummy = 0u32;
                        let _ = unsafe { GetOverlappedResult(self.pipe, &ov, &mut dummy, true) };
                        return None;
                    }
                }
                Err(_) => false,
            };
            if !ok || read_n == 0 {
                return None;
            }
            self.buf.extend_from_slice(&chunk[..read_n as usize]);
        }
    }

    fn write_all_timeout(&mut self, mut data: &[u8], timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while !data.is_empty() {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return false;
            }
            unsafe {
                let _ = ResetEvent(self.event);
            }
            let mut ov = OVERLAPPED {
                hEvent: self.event,
                ..Default::default()
            };
            let mut written = 0u32;
            let res = unsafe { WriteFile(self.pipe, Some(data), None, Some(&mut ov)) };
            let ok = match res {
                Ok(()) => {
                    unsafe { GetOverlappedResult(self.pipe, &ov, &mut written, true) }.is_ok()
                }
                Err(_) if unsafe { GetLastError() } == ERROR_IO_PENDING => {
                    let ms = rem.as_millis().min(u128::from(u32::MAX - 1)) as u32;
                    let wait = unsafe { WaitForSingleObject(self.event, ms.max(1)) };
                    if wait == WAIT_OBJECT_0 {
                        unsafe { GetOverlappedResult(self.pipe, &ov, &mut written, false) }.is_ok()
                    } else {
                        let _ = unsafe { CancelIoEx(self.pipe, Some(&ov)) };
                        let mut dummy = 0u32;
                        let _ = unsafe { GetOverlappedResult(self.pipe, &ov, &mut dummy, true) };
                        return false;
                    }
                }
                Err(_) => false,
            };
            if !ok || written == 0 {
                return false;
            }
            data = &data[written as usize..];
        }
        true
    }
}

impl Drop for OverlappedServerConn {
    fn drop(&mut self) {
        unsafe {
            if !self.event.is_invalid() {
                let _ = CloseHandle(self.event);
            }
            if !self.pipe.is_invalid() {
                let _ = CloseHandle(self.pipe);
            }
        }
    }
}

pub fn start_ipc_server(
    shared: SharedRef,
    tray_ok: Arc<AtomicBool>,
    updates: UpdateHandle,
) -> anyhow::Result<(String, String)> {
    let token = generate_ipc_token()?;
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

            if !connect_pipe_overlapped(pipe) {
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
            next_pipe = create_pipe_instance(&wide_name, &sd, false).ok();
            let active_clients_guard = active_clients.clone();
            let expected_token = server_token.clone();
            let pipe_raw = pipe.0 as usize;
            std::thread::spawn(move || {
                sim_display::cpu_diag::register_current_thread("ipc-client");
                struct ClientSlot(Arc<AtomicUsize>);
                impl Drop for ClientSlot {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                let _slot = ClientSlot(active_clients_guard);
                let pipe_handle = HANDLE(pipe_raw as *mut std::ffi::c_void);
                let Some(mut conn) = OverlappedServerConn::new(pipe_handle) else {
                    unsafe {
                        let _ = CloseHandle(pipe_handle);
                    }
                    return;
                };
                while let Some(line) =
                    conn.read_line_timeout(MAX_IPC_LINE_BYTES, IPC_CLIENT_IDLE_TIMEOUT)
                {
                    let trimmed = line.trim();
                    if looks_like_http_request(trimmed) {
                        break;
                    }
                    let Ok(envelope) = serde_json::from_str::<AuthenticatedIpcRequest>(trimmed)
                    else {
                        break;
                    };
                    if !config::constant_time_eq(
                        envelope.token.as_bytes(),
                        expected_token.as_bytes(),
                    ) {
                        break;
                    }
                    let exit_after_ack = match &envelope.req {
                        IpcRequest::Quit if !tray_ok.load(Ordering::Acquire) => Some(true),
                        IpcRequest::QuitWithoutRevert if !tray_ok.load(Ordering::Acquire) => {
                            Some(false)
                        }
                        _ => None,
                    };
                    let resp = handle_ipc_request(envelope.req, &shared, &tray_ok, &updates);
                    let Ok(mut encoded) = serde_json::to_string(&resp) else {
                        break;
                    };
                    encoded.push('\n');
                    if !conn.write_all_timeout(encoded.as_bytes(), IPC_WRITE_TIMEOUT) {
                        break;
                    }
                    if let Some(revert) = exit_after_ack {
                        if revert {
                            engine::revert_and_wait(&shared);
                        }
                        sim_display::instant_replay::close_session();
                        std::process::exit(0);
                    }
                }
            });
        }
    });

    Ok((pipe_name, token))
}

enum IpcJob {
    Modify {
        cfg: Config,
        base_rev: u64,
    },
    Request(IpcRequest),
    Sync {
        include_logs: bool,
        since_log_count: u64,
        since_cfg_rev: Option<u64>,
    },
    StateAction(IpcRequest),
    CaptureWindowRect(String),
    Diagnostics {
        since_cfg_rev: Option<u64>,
    },
    Quit {
        req: IpcRequest,
        done: mpsc::Sender<()>,
    },
}

pub struct IpcClientInner {
    wide_pipe: Vec<u16>,
    token: String,
    conn: Mutex<Option<BufReader<File>>>,
    tx: Mutex<Option<mpsc::Sender<IpcJob>>>,
    pub latest_cfg: Mutex<(Config, u64)>,
    pub last_config_error: Mutex<Option<String>>,
    pub dirty: AtomicBool,
    pub sync_in_flight: AtomicBool,
    pending_modifies: Mutex<usize>,
    pending_modifies_cv: Condvar,
    pending_state: Mutex<Option<Option<UiSnapshot>>>,
    pending_window_rect: Mutex<Option<Option<IpcResponse>>>,
    pending_diagnostics: Mutex<Option<Option<UiSnapshot>>>,
}

pub type IpcClient = Arc<IpcClientInner>;

pub fn new_ipc_client(pipe_name: String, token: String) -> IpcClient {
    let wide_pipe = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();
    let (tx, rx) = mpsc::channel::<IpcJob>();
    let client = Arc::new(IpcClientInner {
        wide_pipe,
        token,
        conn: Mutex::new(None),
        tx: Mutex::new(Some(tx)),
        latest_cfg: Mutex::new((Config::default(), 0)),
        last_config_error: Mutex::new(None),
        dirty: AtomicBool::new(false),
        sync_in_flight: AtomicBool::new(false),
        pending_modifies: Mutex::new(0),
        pending_modifies_cv: Condvar::new(),
        pending_state: Mutex::new(None),
        pending_window_rect: Mutex::new(None),
        pending_diagnostics: Mutex::new(None),
    });
    let wc = Arc::clone(&client);
    std::thread::spawn(move || {
        while let Ok(job) = rx.recv() {
            match job {
                IpcJob::Modify { cfg, base_rev } => {
                    let resp = ipc_call(
                        &wc,
                        &IpcRequest::ModifyConfig {
                            cfg,
                            base_rev: Some(base_rev),
                        },
                    );
                    let remaining = {
                        let mut n = wc
                            .pending_modifies
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        *n = n.saturating_sub(1);
                        *n
                    };
                    if let Some(IpcResponse::State(snap)) = resp {
                        if remaining == 0 {
                            if let Some(saved_cfg) = snap.cfg {
                                *wc.latest_cfg.lock().unwrap_or_else(|e| e.into_inner()) =
                                    (saved_cfg, snap.config_saved_revision);
                            }
                        }
                        *wc.last_config_error
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = snap.config_error;
                    }
                    if remaining == 0 {
                        wc.pending_modifies_cv.notify_all();
                    }
                    wc.dirty.store(true, Ordering::Release);
                }
                IpcJob::Request(req) => {
                    let _ = ipc_call(&wc, &req);
                    wc.dirty.store(true, Ordering::Release);
                }
                IpcJob::Sync {
                    include_logs,
                    since_log_count,
                    since_cfg_rev,
                } => {
                    let snap = match ipc_call(
                        &wc,
                        &IpcRequest::GetState {
                            include_logs,
                            since_log_count,
                            since_cfg_rev,
                        },
                    ) {
                        Some(IpcResponse::State(s)) => Some(*s),
                        _ => None,
                    };
                    *wc.pending_state.lock().unwrap_or_else(|e| e.into_inner()) = Some(snap);
                    wc.sync_in_flight.store(false, Ordering::Release);
                }
                IpcJob::StateAction(req) => {
                    if let Some(IpcResponse::State(s)) = ipc_call(&wc, &req) {
                        *wc.pending_state.lock().unwrap_or_else(|e| e.into_inner()) =
                            Some(Some(*s));
                    }
                }
                IpcJob::CaptureWindowRect(exe) => {
                    let resp = ipc_call(&wc, &IpcRequest::CaptureWindowRect(exe));
                    *wc.pending_window_rect
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(resp);
                }
                IpcJob::Diagnostics { since_cfg_rev } => {
                    let snap = match ipc_call(
                        &wc,
                        &IpcRequest::GetState {
                            include_logs: true,
                            since_log_count: 0,
                            since_cfg_rev,
                        },
                    ) {
                        Some(IpcResponse::State(s)) => Some(*s),
                        _ => None,
                    };
                    *wc.pending_diagnostics
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(snap);
                }
                IpcJob::Quit { req, done } => {
                    let _ = ipc_call(&wc, &req);
                    let _ = done.send(());
                }
            }
        }
    });
    client
}

fn enqueue_job(ipc: &IpcClient, job: IpcJob) {
    if let Some(tx) = ipc.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = tx.send(job);
    }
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

pub fn ipc_call(client: &IpcClient, req: &IpcRequest) -> Option<IpcResponse> {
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
                return None;
            }
            Ok(n) if n > MAX_IPC_LINE_BYTES || !line.ends_with('\n') => {
                *guard = None;
                return None;
            }
            Ok(_) => {}
        }
        if let Ok(resp) = serde_json::from_str::<IpcResponse>(line.trim()) {
            return Some(resp);
        }
        *guard = None;
        return None;
    }
    None
}

pub fn has_pending_modifies(ipc: &IpcClient) -> bool {
    *ipc.pending_modifies
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        > 0
}

pub fn wait_pending_modifies(ipc: &IpcClient, timeout: Duration) {
    let guard = ipc
        .pending_modifies
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _ = ipc
        .pending_modifies_cv
        .wait_timeout_while(guard, timeout, |n| *n > 0);
}

pub fn modify(ipc: &IpcClient, f: impl FnOnce(&mut Config)) {
    let (next_cfg, base_rev) = {
        let mut latest = ipc.latest_cfg.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut latest.0);
        let base_rev = latest.1;
        latest.1 = latest.1.wrapping_add(1);
        (latest.0.clone(), base_rev)
    };
    *ipc.pending_modifies
        .lock()
        .unwrap_or_else(|e| e.into_inner()) += 1;
    enqueue_job(
        ipc,
        IpcJob::Modify {
            cfg: next_cfg,
            base_rev,
        },
    );
}

pub fn send_cmd(ipc: &IpcClient, cmd: IpcCmd) {
    enqueue_job(ipc, IpcJob::Request(IpcRequest::SendCmd(cmd)));
}

pub fn log_msg(ipc: &IpcClient, msg: String) {
    enqueue_job(ipc, IpcJob::Request(IpcRequest::Log(msg)));
}

pub fn queue_sync(
    ipc: &IpcClient,
    include_logs: bool,
    since_log_count: u64,
    since_cfg_rev: Option<u64>,
) -> bool {
    if ipc
        .sync_in_flight
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return false;
    }
    enqueue_job(
        ipc,
        IpcJob::Sync {
            include_logs,
            since_log_count,
            since_cfg_rev,
        },
    );
    true
}

pub fn queue_state_action(ipc: &IpcClient, req: IpcRequest) {
    enqueue_job(ipc, IpcJob::StateAction(req));
}

pub fn queue_capture_window_rect(ipc: &IpcClient, exe: String) {
    enqueue_job(ipc, IpcJob::CaptureWindowRect(exe));
}

pub fn queue_diagnostics(ipc: &IpcClient, since_cfg_rev: Option<u64>) {
    enqueue_job(ipc, IpcJob::Diagnostics { since_cfg_rev });
}

pub fn quit_timeout(ipc: &IpcClient, req: IpcRequest, timeout: Duration) {
    let (done_tx, done_rx) = mpsc::channel();
    enqueue_job(ipc, IpcJob::Quit { req, done: done_tx });
    let _ = done_rx.recv_timeout(timeout);
}

pub fn take_pending_state(ipc: &IpcClient) -> Option<Option<UiSnapshot>> {
    ipc.pending_state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

pub fn take_pending_window_rect(ipc: &IpcClient) -> Option<Option<IpcResponse>> {
    ipc.pending_window_rect
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

pub fn take_pending_diagnostics(ipc: &IpcClient) -> Option<Option<UiSnapshot>> {
    ipc.pending_diagnostics
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}
