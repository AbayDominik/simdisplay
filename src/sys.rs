//! Small Windows helpers: elevation, ShellExecute, single instance, startup entry, own window.
use anyhow::{anyhow, bail, Result};
use std::ffi::c_void;
use std::io::Write as _;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::OnceLock;
use std::{thread, time::Duration};
use windows::core::{w, BOOL, BSTR, GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, FALSE, HANDLE, HWND,
    LPARAM, TRUE, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Security::{
    DuplicateTokenEx, GetTokenInformation, SecurityImpersonation, TokenElevation, TokenPrimary,
    TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::Storage::FileSystem::{
    CreateDirectoryW, FILE_ALL_ACCESS, FILE_ATTRIBUTE_REPARSE_POINT, FILE_GENERIC_EXECUTE,
    FILE_GENERIC_READ,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
};
use windows::Win32::System::TaskScheduler::{
    ITaskService, TaskScheduler, TASK_CREATE_OR_UPDATE, TASK_DONT_ADD_PRINCIPAL_ACE,
    TASK_LOGON_SERVICE_ACCOUNT,
};
use windows::Win32::System::Threading::{
    CreateMutexW, CreateProcessWithTokenW, GetCurrentProcess, OpenProcess, OpenProcessToken,
    QueryFullProcessImageNameW, ReleaseMutex, TerminateProcess, WaitForSingleObject,
    CREATE_NO_WINDOW, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, STARTUPINFOW,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, SHGetKnownFolderPath, ShellExecuteW,
    KNOWN_FOLDER_FLAG,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WINDOW_TITLE: &str = "Sim Display";
pub const IPC_TOKEN_ENV: &str = "SIM_DISPLAY_IPC_TOKEN";
const TASK: &str = "SimDisplay";
const SCALING_RESTORE_TASK: &str = "SimDisplayScalingRestore";
// Bump when the protected helper needs refreshing after a behavior/protocol change.
const SCALING_RESTORE_TASK_PROTOCOL: &str = "8";
const SCALING_IPC_MUTEX: PCWSTR = w!("Local\\SimDisplayScalingHelperIpc");
const SCALING_IPC_CLIENT_TIMEOUT: Duration = Duration::from_secs(120);
const RUN_SUBKEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_VALUE_NAME: PCWSTR = w!("SimDisplay");
static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static IPC_TOKEN: OnceLock<String> = OnceLock::new();

pub fn set_ipc_token(token: String) {
    let _ = IPC_TOKEN.set(token);
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut TOKEN_ELEVATION as *mut c_void),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elev.TokenIsElevated != 0
    }
}

fn shell_execute(verb: &str, file: &str, params: Option<&str>, dir: Option<&str>) -> Result<()> {
    let verb = wide(verb);
    let file = wide(file);
    let params = params.map(wide);
    let dir = dir.map(wide);
    let r = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            params
                .as_ref()
                .map_or(PCWSTR::null(), |p| PCWSTR(p.as_ptr())),
            dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
            SW_SHOWNORMAL,
        )
    };
    let code = r.0 as isize;
    if code <= 32 {
        bail!("ShellExecute failed (code {code})");
    }
    Ok(())
}

pub fn show_error_dialog(message: &str) {
    let title = wide(WINDOW_TITLE);
    let message = wide(message);
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(message.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// Open an exe / shortcut / URL with optional arguments.
pub fn shell_open_with_args(target: &str, args: Option<&str>) -> Result<()> {
    let t = target.trim().trim_matches('"');
    let path = std::path::Path::new(t);
    let dir = if path.is_file() {
        path.parent().and_then(|p| p.to_str())
    } else {
        None
    };
    if is_elevated() {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());
        if path.is_file() && ext.as_deref() == Some("exe") {
            let parsed = args.map(split_win_args).unwrap_or_default();
            let arg_refs: Vec<&str> = parsed.iter().map(String::as_str).collect();
            return spawn_de_elevated(t, &arg_refs, dir, None);
        }
        if path.is_file() && matches!(ext.as_deref(), Some("bat" | "cmd")) {
            let parsed = args.map(split_win_args).unwrap_or_default();
            let arg_refs: Vec<&str> = parsed.iter().map(String::as_str).collect();
            return spawn_batch_de_elevated(t, &arg_refs, dir, None);
        }
        let params = args.map(str::trim).filter(|s| !s.is_empty());
        if params.is_none() {
            let explorer = std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .map(|root| root.join("explorer.exe"))
                .filter(|p| p.is_file());
            let explorer_str = explorer
                .as_ref()
                .and_then(|p| p.to_str())
                .unwrap_or("explorer.exe");
            return spawn_de_elevated(explorer_str, &[t], dir, None);
        }
        bail!(
            "refusing to launch '{t}' with arguments elevated; use the target .exe directly or remove launch arguments"
        );
    }
    let params = args.map(str::trim).filter(|s| !s.is_empty());
    shell_execute("open", t, params, dir)
}

/// Open an exe / shortcut / URL like double-clicking it.
pub fn shell_open(target: &str) -> Result<()> {
    shell_open_with_args(target, None)
}

/// Relaunch this exe with a UAC prompt. The caller should exit when this returns Ok.
pub fn restart_as_admin() -> Result<()> {
    let exe = std::env::current_exe()?;
    let exe = exe.to_str().ok_or_else(|| anyhow!("bad exe path"))?;
    shell_execute("runas", exe, Some("--elevated"), None)
        .map_err(|e| anyhow!("{e} (UAC cancelled?)"))
}

/// Returns true if we are the only resident daemon instance. With `wait`, retry for a few seconds
/// (used when an old instance is just shutting down for an elevated restart).
pub fn single_instance(wait: bool) -> bool {
    let tries = if wait { 24 } else { 1 };
    for i in 0..tries {
        let h = unsafe { CreateMutexW(None, false, w!("Local\\SimDisplayGui")) };
        if h.is_ok() && unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
            return true; // keep the handle open for the lifetime of the process
        }
        if let Ok(h) = h {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
        if i + 1 < tries {
            thread::sleep(Duration::from_millis(250));
        }
    }
    false
}

/// Returns true if no `--ui` window process is currently open.
pub fn ui_single_instance() -> bool {
    let h = unsafe { CreateMutexW(None, false, w!("Local\\SimDisplayUiWindow")) };
    if h.is_ok() && unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
        return true;
    }
    if let Ok(h) = h {
        unsafe {
            let _ = CloseHandle(h);
        }
    }
    false
}

struct Find<'a> {
    pid: u32,
    exclude_self: bool,
    title: &'a [u16],
    found: Option<HWND>,
}

fn current_gui_exe_lower() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
        })
        .unwrap_or_else(|| "sim-display-gui.exe".to_string())
}

unsafe extern "system" fn find_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let f = &mut *(lparam.0 as *mut Find<'_>);
    let mut wp = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut wp));
    if f.exclude_self {
        if wp == 0 || wp == f.pid {
            return TRUE;
        }
    } else if wp != f.pid {
        return TRUE;
    }
    let mut buf = [0u16; 64];
    let n = GetWindowTextW(hwnd, &mut buf);
    if n > 0 && buf[..n as usize] == f.title[..] {
        if f.exclude_self {
            let expected_exe = current_gui_exe_lower();
            let is_gui = process_exe_name(wp)
                .as_deref()
                .is_some_and(|name| name == expected_exe || name == "sim-display-gui.exe");
            if !is_gui {
                return TRUE;
            }
        }
        f.found = Some(hwnd);
        return FALSE;
    }
    TRUE
}

fn title_units() -> ([u16; 16], usize) {
    let mut title = [0u16; 16];
    let mut title_len = 0usize;
    for unit in WINDOW_TITLE.encode_utf16() {
        if title_len < title.len() {
            title[title_len] = unit;
            title_len += 1;
        }
    }
    (title, title_len)
}

fn find_own_window() -> Option<HWND> {
    let cached = MAIN_HWND.load(Ordering::Relaxed);
    if cached != 0 {
        let hwnd = HWND(cached as *mut c_void);
        if unsafe { IsWindow(Some(hwnd)).as_bool() } {
            return Some(hwnd);
        }
        MAIN_HWND.store(0, Ordering::Relaxed);
    }
    let (title, title_len) = title_units();
    let mut f = Find {
        pid: std::process::id(),
        exclude_self: false,
        title: &title[..title_len],
        found: None,
    };
    unsafe {
        let _ = EnumWindows(Some(find_cb), LPARAM(&mut f as *mut Find<'_> as isize));
    }
    if let Some(hwnd) = f.found {
        MAIN_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    }
    f.found
}

fn find_ui_window() -> Option<HWND> {
    let (title, title_len) = title_units();
    let mut f = Find {
        pid: std::process::id(),
        exclude_self: true,
        title: &title[..title_len],
        found: None,
    };
    unsafe {
        let _ = EnumWindows(Some(find_cb), LPARAM(&mut f as *mut Find<'_> as isize));
    }
    f.found
}

pub fn has_main_window() -> bool {
    find_own_window().is_some()
}

pub fn has_ui_window() -> bool {
    find_ui_window().is_some()
}

pub fn main_window_visible() -> bool {
    find_own_window().is_some_and(|window| unsafe {
        IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool()
    })
}

pub fn focus_existing_ui_window() {
    if let Some(h) = find_ui_window() {
        unsafe {
            let _ = ShowWindow(h, SW_SHOW);
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        }
    }
}

pub fn open_ui_window(pipe_name: &str, updated_version: Option<&str>) {
    if find_ui_window().is_some() {
        focus_existing_ui_window();
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut cmd = Command::new(exe);
    cmd.args(["--ui", "--pipe", pipe_name]);
    if let Some(token) = IPC_TOKEN.get() {
        cmd.env(IPC_TOKEN_ENV, token);
    }
    if let Some(version) = updated_version {
        cmd.args(["--updated-version", version]);
    }
    let _ = cmd.spawn();
}

pub fn close_ui_window() {
    if let Some(h) = find_ui_window() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

fn split_win_args(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut has_token = false;
    for ch in raw.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                has_token = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if has_token {
                    out.push(std::mem::take(&mut cur));
                    has_token = false;
                }
            }
            c => {
                cur.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        out.push(cur);
    }
    out
}

fn quote_win_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            out.push_str(&"\\".repeat(backslashes * 2 + 1));
            out.push('"');
            backslashes = 0;
        } else {
            out.push_str(&"\\".repeat(backslashes));
            backslashes = 0;
            out.push(ch);
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}

fn quote_cmd_token(token: &str) -> Result<String> {
    if token.contains(['"', '\r', '\n', '\0']) {
        bail!("batch command token contains unsafe character");
    }
    if token.is_empty()
        || token.contains([
            ' ', '\t', '&', '|', '^', '(', ')', '<', '>', ';', ',', '=', '%', '!',
        ])
    {
        Ok(format!("\"{token}\""))
    } else {
        Ok(token.to_string())
    }
}

fn build_cmd_c_args(script: &str, args: &[&str]) -> Result<String> {
    if script.is_empty() || script.contains(['"', '\r', '\n', '\0']) {
        bail!("batch command token contains unsafe character");
    }
    let mut inner = format!("\"{script}\"");
    for arg in args {
        inner.push(' ');
        inner.push_str(&quote_cmd_token(arg)?);
    }
    Ok(format!("/C \"{inner}\""))
}

fn wait_and_close_child(child: HANDLE, wait_timeout: Option<std::time::Duration>) {
    if let Some(timeout) = wait_timeout {
        let ms = timeout.as_millis().min(u128::from(u32::MAX)) as u32;
        unsafe {
            let _ = WaitForSingleObject(child, ms);
        }
    }
    unsafe {
        let _ = CloseHandle(child);
    }
}

fn wait_std_child(child: &mut std::process::Child, wait_timeout: Option<std::time::Duration>) {
    if let Some(timeout) = wait_timeout {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

pub fn spawn_batch_de_elevated(
    script: &str,
    args: &[&str],
    dir: Option<&str>,
    wait_timeout: Option<std::time::Duration>,
) -> Result<()> {
    let cmd_c = build_cmd_c_args(script, args)?;
    if is_elevated() {
        let cmdline = format!("cmd.exe {cmd_c}");
        let child =
            spawn_with_shell_token_cmdline(&cmdline, dir, wait_timeout.is_some()).map_err(|e| {
                anyhow!("refusing to launch '{script}' elevated after de-elevation failed: {e:#}")
            })?;
        wait_and_close_child(child, wait_timeout);
        return Ok(());
    }
    let mut cmd = Command::new("cmd.exe");
    cmd.raw_arg(&cmd_c).env_remove(IPC_TOKEN_ENV);
    if wait_timeout.is_some() {
        cmd.creation_flags(0x0800_0000);
    }
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    let mut child = cmd.spawn()?;
    wait_std_child(&mut child, wait_timeout);
    Ok(())
}

pub fn spawn_de_elevated(
    program: &str,
    args: &[&str],
    dir: Option<&str>,
    wait_timeout: Option<std::time::Duration>,
) -> Result<()> {
    if is_elevated() {
        let child =
            spawn_with_shell_token(program, args, dir, wait_timeout.is_some()).map_err(|e| {
                anyhow!("refusing to launch '{program}' elevated after de-elevation failed: {e:#}")
            })?;
        wait_and_close_child(child, wait_timeout);
        return Ok(());
    }
    let mut cmd = Command::new(program);
    cmd.args(args).env_remove(IPC_TOKEN_ENV);
    if wait_timeout.is_some() {
        cmd.creation_flags(0x0800_0000);
    }
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    let mut child = cmd.spawn()?;
    wait_std_child(&mut child, wait_timeout);
    Ok(())
}

fn spawn_with_shell_token(
    program: &str,
    args: &[&str],
    dir: Option<&str>,
    no_window: bool,
) -> Result<HANDLE> {
    let mut cmdline = quote_win_arg(program);
    for a in args {
        cmdline.push(' ');
        cmdline.push_str(&quote_win_arg(a));
    }
    spawn_with_shell_token_cmdline(&cmdline, dir, no_window)
}

fn spawn_with_shell_token_cmdline(
    cmdline: &str,
    dir: Option<&str>,
    no_window: bool,
) -> Result<HANDLE> {
    unsafe {
        let shell_hwnd = GetShellWindow();
        if shell_hwnd.0.is_null() {
            bail!("no desktop shell window");
        }
        let mut shell_pid = 0u32;
        GetWindowThreadProcessId(shell_hwnd, Some(&mut shell_pid));
        if shell_pid == 0 {
            bail!("no desktop shell PID");
        }
        let shell_proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, shell_pid)?;
        let mut shell_tok = HANDLE::default();
        let tok_res = OpenProcessToken(shell_proc, TOKEN_DUPLICATE | TOKEN_QUERY, &mut shell_tok);
        let _ = CloseHandle(shell_proc);
        tok_res?;

        let mut primary_tok = HANDLE::default();
        let dup_res = DuplicateTokenEx(
            shell_tok,
            TOKEN_ASSIGN_PRIMARY | TOKEN_DUPLICATE | TOKEN_QUERY,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut primary_tok,
        );
        let _ = CloseHandle(shell_tok);
        dup_res?;

        let mut wide_cmd = wide(cmdline);
        let wide_dir = dir.map(wide);
        let si = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();
        let env_block = clean_env_block();
        let flags =
            PROCESS_CREATION_FLAGS(0x0000_0400 | if no_window { CREATE_NO_WINDOW.0 } else { 0 });
        let res = CreateProcessWithTokenW(
            primary_tok,
            Default::default(),
            PCWSTR::null(),
            Some(PWSTR(wide_cmd.as_mut_ptr())),
            flags,
            Some(env_block.as_ptr().cast::<c_void>()),
            wide_dir
                .as_ref()
                .map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
            &si,
            &mut pi,
        );
        let _ = CloseHandle(primary_tok);
        res?;
        let _ = CloseHandle(pi.hThread);
        Ok(pi.hProcess)
    }
}

fn clean_env_block() -> Vec<u16> {
    let mut env_entries: Vec<(String, Vec<u16>)> = std::env::vars_os()
        .filter(|(k, v)| {
            !k.to_string_lossy().eq_ignore_ascii_case(IPC_TOKEN_ENV)
                && !k.encode_wide().any(|c| c == 0)
                && !v.encode_wide().any(|c| c == 0)
        })
        .map(|(k, v)| {
            let sort_key = k.to_string_lossy().to_ascii_uppercase();
            let mut unit: Vec<u16> = k.encode_wide().collect();
            unit.push(b'=' as u16);
            unit.extend(v.encode_wide());
            unit.push(0);
            (sort_key, unit)
        })
        .collect();
    env_entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut env_block = Vec::new();
    for (_, unit) in env_entries {
        env_block.extend(unit);
    }
    if env_block.is_empty() {
        env_block.push(0);
    }
    env_block.push(0);
    env_block
}

/// Restarts `explorer.exe` safely at normal user privilege level.
/// When elevated, duplicates Explorer's non-elevated primary token *before* terminating it
/// so Explorer always comes back de-elevated (and never terminates if token capture fails).
pub fn restart_explorer_shell() -> Result<()> {
    let explorer_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    let explorer = explorer_root
        .as_ref()
        .map(|root| root.join("explorer.exe"))
        .filter(|p| p.is_file())
        .and_then(|p| p.to_str().map(str::to_string))
        .unwrap_or_else(|| "explorer.exe".to_string());

    unsafe {
        let shell_hwnd = GetShellWindow();
        if shell_hwnd.0.is_null() {
            bail!("no desktop shell window");
        }
        let mut shell_pid = 0u32;
        GetWindowThreadProcessId(shell_hwnd, Some(&mut shell_pid));
        if shell_pid == 0 {
            bail!("no desktop shell PID");
        }
        if !matches!(
            process_exe_name(shell_pid).as_deref(),
            Some(name) if name.eq_ignore_ascii_case("explorer.exe")
        ) {
            bail!("desktop shell window does not belong to explorer.exe");
        }

        let elevated = is_elevated();
        let shell_proc = OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            shell_pid,
        )?;
        let primary_tok = if elevated {
            let mut shell_tok = HANDLE::default();
            if let Err(e) =
                OpenProcessToken(shell_proc, TOKEN_DUPLICATE | TOKEN_QUERY, &mut shell_tok)
            {
                let _ = CloseHandle(shell_proc);
                return Err(e.into());
            }
            let mut dup_tok = HANDLE::default();
            let dup_res = DuplicateTokenEx(
                shell_tok,
                TOKEN_ASSIGN_PRIMARY | TOKEN_DUPLICATE | TOKEN_QUERY,
                None,
                SecurityImpersonation,
                TokenPrimary,
                &mut dup_tok,
            );
            let _ = CloseHandle(shell_tok);
            if let Err(e) = dup_res {
                let _ = CloseHandle(shell_proc);
                return Err(e.into());
            }
            Some(dup_tok)
        } else {
            None
        };

        // Exit code 1 triggers winlogon AutoRestartShell cleanly (same as taskkill /f).
        let term_res = TerminateProcess(shell_proc, 1);
        if term_res.is_ok() {
            let _ = WaitForSingleObject(shell_proc, 3000);
        }
        let _ = CloseHandle(shell_proc);
        if let Err(e) = term_res {
            if let Some(tok) = primary_tok {
                let _ = CloseHandle(tok);
            }
            return Err(e.into());
        }

        // Wait for Windows to auto-restart the shell before launching explorer.exe manually;
        // spawning a second explorer.exe while winlogon is restarting it opens a File Explorer window.
        let wait_deadline = std::time::Instant::now() + std::time::Duration::from_millis(4000);
        while std::time::Instant::now() < wait_deadline {
            let new_hwnd = GetShellWindow();
            if !new_hwnd.0.is_null() {
                let mut new_pid = 0u32;
                GetWindowThreadProcessId(new_hwnd, Some(&mut new_pid));
                if new_pid != 0 && new_pid != shell_pid {
                    if let Some(tok) = primary_tok {
                        let _ = CloseHandle(tok);
                    }
                    return Ok(());
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }

        // Fallback only when AutoRestartShell is disabled and no shell returned.
        if let Some(tok) = primary_tok {
            let wide_app = wide(&explorer);
            let wide_dir = explorer_root.as_ref().and_then(|p| p.to_str()).map(wide);
            let mut wide_desktop = wide(r"winsta0\default");
            let env_block = clean_env_block();
            let si = STARTUPINFOW {
                cb: size_of::<STARTUPINFOW>() as u32,
                lpDesktop: PWSTR(wide_desktop.as_mut_ptr()),
                ..Default::default()
            };
            let mut pi = PROCESS_INFORMATION::default();
            let res = CreateProcessWithTokenW(
                tok,
                Default::default(),
                PCWSTR(wide_app.as_ptr()),
                None,
                PROCESS_CREATION_FLAGS(0x0000_0400),
                Some(env_block.as_ptr().cast::<c_void>()),
                wide_dir
                    .as_ref()
                    .map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
                &si,
                &mut pi,
            );
            let _ = CloseHandle(tok);
            res?;
            let _ = CloseHandle(pi.hThread);
            let _ = CloseHandle(pi.hProcess);
        } else {
            let mut cmd = Command::new(&explorer);
            cmd.env_remove(IPC_TOKEN_ENV);
            if let Some(dir) = &explorer_root {
                cmd.current_dir(dir);
            }
            cmd.spawn()?;
        }
    }
    Ok(())
}

pub fn spawn_detached(program: &str, args: &[&str]) -> Result<()> {
    Command::new(program)
        .args(args)
        .creation_flags(0x0800_0000)
        .spawn()?;
    Ok(())
}

pub fn trim_working_set() -> Result<()> {
    unsafe {
        K32EmptyWorkingSet(GetCurrentProcess()).ok()?;
    }
    Ok(())
}

/// Show + focus the main window. `own` = this process, otherwise wake the running tray instance.
pub fn show_main_window(own: bool) {
    if own {
        if let Some(h) = find_own_window() {
            unsafe {
                let _ = ShowWindow(h, SW_SHOW);
                let _ = ShowWindow(h, SW_RESTORE);
                let _ = SetForegroundWindow(h);
            }
        }
        return;
    }
    if let Ok(tray_hwnd) =
        unsafe { FindWindowW(w!("SimDisplayTrayWindowClass"), w!("Sim Display Tray")) }
    {
        unsafe {
            let _ = PostMessageW(
                Some(tray_hwnd),
                crate::tray::TRAY_OPEN_GUI_MESSAGE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

/// Notify a running tray instance (if present) that config or display state changed externally.
pub fn notify_tray_sync() {
    if let Ok(tray_hwnd) =
        unsafe { FindWindowW(w!("SimDisplayTrayWindowClass"), w!("Sim Display Tray")) }
    {
        unsafe {
            let _ = PostMessageW(
                Some(tray_hwnd),
                crate::tray::TRAY_SYNC_CONFIG_MESSAGE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

pub fn hide_main_window() {
    if let Some(h) = find_own_window() {
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

#[allow(dead_code)]
pub fn idle_message_loop() {
    let _ = trim_working_set();
    let mut msg = MSG::default();
    loop {
        let res = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if res.0 <= 0 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn run_schtasks(args: &[&str]) -> Result<Output> {
    let exe = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| anyhow!("SystemRoot environment variable is not set"))?
        .join("System32")
        .join("schtasks.exe");
    if !exe.is_file() {
        bail!("schtasks.exe was not found at {}", exe.display());
    }
    Ok(Command::new(exe)
        .args(args)
        .creation_flags(0x0800_0000)
        .output()?)
}

fn has_run_entry() -> bool {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            None,
            KEY_QUERY_VALUE,
            &mut key,
        )
        .is_err()
        {
            return false;
        }
        let mut size = 0u32;
        let exists =
            RegQueryValueExW(key, RUN_VALUE_NAME, None, None, None, Some(&mut size)).is_ok();
        let _ = RegCloseKey(key);
        exists
    }
}

fn set_run_entry(cmdline: &str) -> Result<()> {
    let wide_val = wide(cmdline);
    let bytes =
        unsafe { std::slice::from_raw_parts(wide_val.as_ptr().cast::<u8>(), wide_val.len() * 2) };
    unsafe {
        let mut key = HKEY::default();
        RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, None, KEY_SET_VALUE, &mut key)
            .ok()
            .map_err(|e| anyhow!("reg open failed: {e}"))?;
        let res = RegSetValueExW(key, RUN_VALUE_NAME, None, REG_SZ, Some(bytes)).ok();
        let _ = RegCloseKey(key);
        res.map_err(|e| anyhow!("reg write failed: {e}"))
    }
}

fn remove_run_entry() -> Result<()> {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, None, KEY_SET_VALUE, &mut key).is_err() {
            return Ok(());
        }
        let status = RegDeleteValueW(key, RUN_VALUE_NAME);
        let _ = RegCloseKey(key);
        if status.is_ok() || status == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            status.ok().map_err(|e| anyhow!("reg delete failed: {e}"))
        }
    }
}

/// True when `exe` is under Program Files, where only administrators can replace it.
/// Uses the known-folder API because environment variables can be overridden per user.
pub fn is_protected_location(exe: &Path) -> bool {
    let Ok(exe) = std::fs::canonicalize(exe) else {
        return false;
    };
    let exe = PathBuf::from(exe.to_string_lossy().to_ascii_lowercase());
    [FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86]
        .iter()
        .filter_map(known_folder)
        .filter_map(|root| std::fs::canonicalize(root).ok())
        .any(|root| exe.starts_with(root.to_string_lossy().to_ascii_lowercase()))
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let ptr = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let path = ptr.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(ptr.0 as *const c_void));
        path
    }
}

/// Replaces an elevated startup task that runs a user-writable exe (created by
/// v1.2.2 and earlier) with a normal startup entry. Needs elevation.
pub fn secure_startup_task() -> Result<bool> {
    if !is_elevated() || !task_query_state()? {
        return Ok(false);
    }
    let xml = scaling_task_xml(TASK)?;
    let command = task_xml_command(&xml)
        .map(|c| xml_unescape(c).trim_matches('"').to_string())
        .ok_or_else(|| anyhow!("startup task has no command"))?;
    if is_protected_location(Path::new(&command)) {
        return Ok(false);
    }
    let output = run_schtasks(&["/Delete", "/TN", TASK, "/F"])?;
    if !output.status.success() {
        bail!("could not remove the unprotected startup task");
    }
    let exe = if Path::new(&command).is_file() {
        PathBuf::from(command)
    } else {
        std::env::current_exe()?
    };
    set_run_entry(&format!("\"{}\" --tray", exe.display()))?;
    Ok(true)
}

pub fn startup_enabled() -> bool {
    has_run_entry()
        || task_query_state().unwrap_or_else(|_| {
            run_schtasks(&["/Query", "/TN", TASK]).is_ok_and(|output| output.status.success())
        })
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn is_reparse_or_symlink(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            metadata.file_type().is_symlink()
                || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        }
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

fn ensure_not_reparse_or_symlink(path: &Path, label: &str) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink()
                || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
            {
                bail!(
                    "refusing to use {label} through a reparse point: {}",
                    path.display()
                );
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(anyhow!("could not inspect {label} {}: {e}", path.display())),
    }
}

fn program_data_dir() -> Result<PathBuf> {
    std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("ProgramData environment variable is not set"))
}

/// Create the protected staging directory that holds the scaling helper and IPC state.
/// Users need read/traverse access to reach the child IPC directory and the helper executable,
/// but only Administrators and SYSTEM can modify it.
fn elevated_staging_dir() -> Result<PathBuf> {
    use crate::win_acl::SecurityDescriptor;

    let base = program_data_dir()?;
    let base_metadata = std::fs::symlink_metadata(&base).map_err(|e| {
        anyhow!(
            "could not inspect ProgramData directory {}: {e}",
            base.display()
        )
    })?;
    if base_metadata.file_type().is_symlink()
        || base_metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    {
        bail!("refusing to stage scaling helper under a ProgramData reparse point");
    }
    let parent = base.join("sim-display");
    ensure_not_reparse_or_symlink(&parent, "scaling helper directory")?;
    let sd = SecurityDescriptor::admins_system_and_users_read(
        FILE_ALL_ACCESS.0,
        FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0,
    )?;
    let wide_parent: Vec<u16> = parent
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let _ = CreateDirectoryW(
            PCWSTR(wide_parent.as_ptr()),
            Some(sd.as_security_attributes()),
        );
    }
    if !ensure_not_reparse_or_symlink(&parent, "scaling helper directory")? {
        bail!(
            "could not create scaling helper directory {}",
            parent.display()
        );
    }
    SecurityDescriptor::verify_admins_or_system_owner(&parent)?;
    SecurityDescriptor::enforce_admins_system_and_users_read_dir(
        &parent,
        FILE_ALL_ACCESS.0,
        FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0,
    )?;
    Ok(parent)
}

fn reject_reparse_or_non_file(path: &Path, label: &str) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink()
                || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
                || !metadata.file_type().is_file()
            {
                bail!(
                    "refusing to use {label} through a reparse point or non-file: {}",
                    path.display()
                );
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(anyhow!("could not inspect {label} {}: {e}", path.display())),
    }
}

/// Verify the protected IPC directory without modifying it (usable from non-elevated processes).
pub(crate) fn scaling_result_dir_path() -> Result<PathBuf> {
    use crate::win_acl::SecurityDescriptor;

    let base = program_data_dir()?;
    let parent = base.join("sim-display");
    let dir = parent.join("scaling-ipc");
    for path in [&base, &parent, &dir] {
        let metadata = std::fs::symlink_metadata(path).map_err(|e| {
            anyhow!(
                "could not inspect scaling helper directory {}: {e}",
                path.display()
            )
        })?;
        if metadata.file_type().is_symlink()
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        {
            bail!(
                "refusing to use scaling helper directory through a reparse point: {}",
                path.display()
            );
        }
    }
    for path in [&parent, &dir] {
        let metadata = std::fs::symlink_metadata(path)?;
        if !metadata.file_type().is_dir() {
            bail!(
                "scaling helper state path is not a directory: {}",
                path.display()
            );
        }
        SecurityDescriptor::verify_admins_or_system_owner(path)?;
        SecurityDescriptor::verify_admins_system_and_users_read_dir(
            path,
            FILE_ALL_ACCESS.0,
            FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0,
        )?;
    }
    Ok(dir)
}

pub(crate) fn create_scaling_result_dir() -> Result<PathBuf> {
    use crate::win_acl::SecurityDescriptor;

    let parent = elevated_staging_dir()?;
    let dir = parent.join("scaling-ipc");
    ensure_not_reparse_or_symlink(&dir, "scaling helper IPC directory")?;
    let sd = SecurityDescriptor::admins_system_and_users_read(
        FILE_ALL_ACCESS.0,
        FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0,
    )?;
    let wide_dir: Vec<u16> = dir
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let _ = CreateDirectoryW(PCWSTR(wide_dir.as_ptr()), Some(sd.as_security_attributes()));
    }
    let metadata = std::fs::symlink_metadata(&dir)
        .map_err(|e| anyhow!("could not create scaling helper IPC directory: {e}"))?;
    if metadata.file_type().is_symlink()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || !metadata.file_type().is_dir()
    {
        bail!("refusing to use scaling helper IPC directory through a reparse point");
    }
    SecurityDescriptor::verify_admins_or_system_owner(&dir)?;
    SecurityDescriptor::enforce_admins_system_and_users_read_dir(
        &dir,
        FILE_ALL_ACCESS.0,
        FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0,
    )?;
    Ok(dir)
}

/// Write an elevated helper state file with an Administrators-owned protected ACL.
/// Users may read the state (so the non-elevated engine can inspect it) but cannot modify it.
pub(crate) fn write_scaling_state_file(path: &Path, bytes: &[u8]) -> Result<()> {
    use crate::win_acl::SecurityDescriptor;
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    let parent = path.parent().ok_or_else(|| {
        anyhow::anyhow!(
            "scaling state file has no parent directory: {}",
            path.display()
        )
    })?;
    if reject_reparse_or_non_file(path, "scaling state file")? {
        // Existing destination must be a protected state file before replacing it.
        SecurityDescriptor::verify_admins_system_and_users_read_file(
            path,
            FILE_ALL_ACCESS.0,
            FILE_GENERIC_READ.0,
        )?;
    }
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("scaling-state");
    let tmp = parent.join(format!("{file_name}.{}.{seq}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)
        .map_err(|e| {
            anyhow::anyhow!(
                "could not create scaling state temp file {}: {e}",
                tmp.display()
            )
        })?;
    let write_res = (|| -> Result<()> {
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = (|| -> Result<()> {
        SecurityDescriptor::set_admins_owner(&tmp)?;
        SecurityDescriptor::enforce_admins_system_and_users_read_file(
            &tmp,
            FILE_ALL_ACCESS.0,
            FILE_GENERIC_READ.0,
        )?;
        Ok(())
    })() {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }

    let mut last_err = None;
    for attempt in 0..5u32 {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                std::thread::sleep(Duration::from_millis(10 * u64::from(attempt + 1)));
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    match last_err {
        Some(e) => anyhow::bail!("replacing {} failed: {e}", path.display()),
        None => anyhow::bail!("replacing {} failed", path.display()),
    }
}

/// Read a protected scaling state file. Returns Ok(None) when it does not exist, and rejects
/// reparse points, untrusted owners, and unexpected ACLs.
pub(crate) fn read_scaling_state_file(path: &Path) -> Result<Option<Vec<u8>>> {
    use crate::win_acl::SecurityDescriptor;

    if !reject_reparse_or_non_file(path, "scaling state file")? {
        return Ok(None);
    }
    SecurityDescriptor::verify_admins_system_and_users_read_file(
        path,
        FILE_ALL_ACCESS.0,
        FILE_GENERIC_READ.0,
    )?;
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(anyhow::Error::new(e).context(format!(
            "could not read scaling state file {}",
            path.display()
        ))),
    }
}

pub(crate) fn remove_scaling_state_file(path: &Path) -> Result<()> {
    use crate::win_acl::SecurityDescriptor;

    if !reject_reparse_or_non_file(path, "scaling state file")? {
        return Ok(());
    }
    SecurityDescriptor::verify_admins_system_and_users_read_file(
        path,
        FILE_ALL_ACCESS.0,
        FILE_GENERIC_READ.0,
    )?;
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow!(
            "could not remove scaling state file {}: {e}",
            path.display()
        )),
    }
}

pub fn append_scaling_helper_log(message: &str) {
    let Ok(dir) = scaling_result_dir_path() else {
        return;
    };
    let path = dir.join("helper.log");
    let mut existing = match read_scaling_state_file(&path) {
        Ok(Some(bytes)) if bytes.len() <= 512 * 1024 => {
            String::from_utf8_lossy(&bytes).into_owned()
        }
        Ok(_) => String::new(),
        Err(_) => return,
    };
    if existing.len() > 480 * 1024 {
        existing.clear();
    }
    let sanitized: String = message
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect();
    use std::fmt::Write as _;
    let _ = writeln!(
        existing,
        "{} pid {}: {sanitized}",
        crate::config::timestamp(),
        std::process::id()
    );
    let _ = write_scaling_state_file(&path, existing.as_bytes());
}

fn write_elevated_task_xml(utf16_bytes: &[u8]) -> Result<PathBuf> {
    use std::fmt::Write as _;
    use windows::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };

    let parent = elevated_staging_dir()?;
    let mut rand = [0u8; 8];
    unsafe {
        BCryptGenRandom(None, &mut rand, BCRYPT_USE_SYSTEM_PREFERRED_RNG)
            .ok()
            .map_err(|e| anyhow!("BCryptGenRandom failed: {e}"))?;
    }
    let mut suffix = String::with_capacity(16);
    for b in rand {
        let _ = write!(suffix, "{b:02x}");
    }
    let xml_path = parent.join(format!(
        "sim-display-task-{}-{suffix}.xml",
        std::process::id()
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&xml_path)?;
    let write_result = (|| -> Result<()> {
        file.write_all(utf16_bytes)?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(e) = write_result {
        let _ = std::fs::remove_file(&xml_path);
        return Err(e);
    }
    if let Err(e) = (|| -> Result<()> {
        crate::win_acl::SecurityDescriptor::set_admins_owner(&xml_path)?;
        crate::win_acl::SecurityDescriptor::enforce_admins_and_system_file(
            &xml_path,
            FILE_ALL_ACCESS.0,
        )?;
        Ok(())
    })() {
        let _ = std::fs::remove_file(&xml_path);
        return Err(e);
    }
    Ok(xml_path)
}

fn scaling_restore_task_sddl(user_sid: &str) -> String {
    format!("O:BAG:SYD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGX;;;{user_sid})")
}

fn scaling_restore_task_xml(exe: &str, request_path: &str) -> String {
    let arguments = format!(
        "--nvidia-scaling-helper {}",
        xml_escape(&quote_win_arg(request_path))
    );
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n\
<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\r\n\
  <RegistrationInfo>\r\n\
    <Description>Sim Display NVIDIA scaling recovery helper</Description>\r\n\
  </RegistrationInfo>\r\n\
  <Triggers/>\r\n\
  <Principals>\r\n\
    <Principal id=\"Author\">\r\n\
      <UserId>S-1-5-18</UserId>\r\n\
      <RunLevel>HighestAvailable</RunLevel>\r\n\
    </Principal>\r\n\
  </Principals>\r\n\
  <Settings>\r\n\
    <AllowStartOnDemand>true</AllowStartOnDemand>\r\n\
    <MultipleInstancesPolicy>Queue</MultipleInstancesPolicy>\r\n\
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\r\n\
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\r\n\
    <AllowHardTerminate>true</AllowHardTerminate>\r\n\
    <StartWhenAvailable>false</StartWhenAvailable>\r\n\
    <ExecutionTimeLimit>PT5M</ExecutionTimeLimit>\r\n\
    <Enabled>true</Enabled>\r\n\
  </Settings>\r\n\
  <Actions Context=\"Author\">\r\n\
    <Exec>\r\n\
      <Command>{}</Command>\r\n\
      <Arguments>{arguments}</Arguments>\r\n\
    </Exec>\r\n\
  </Actions>\r\n\
</Task>\r\n",
        xml_escape(exe)
    )
}

fn scaling_restore_helper_path(protocol: &str) -> Result<PathBuf> {
    Ok(program_data_dir()?
        .join("sim-display")
        .join(format!("sim-display-scaling-helper-{protocol}.exe")))
}

fn scaling_restore_helper_is_ready(path: &Path) -> bool {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return false;
    };
    metadata.is_file()
        && !metadata.file_type().is_symlink()
        && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
        && crate::win_acl::SecurityDescriptor::verify_admins_system_and_users_read_file(
            path,
            FILE_ALL_ACCESS.0,
            FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0,
        )
        .is_ok()
}

pub(crate) fn scaling_snapshot_path() -> Result<PathBuf> {
    Ok(scaling_result_dir_path()?.join("snapshot.json"))
}

pub(crate) fn scaling_restore_task_result_path() -> Result<PathBuf> {
    Ok(scaling_result_dir_path()?.join("result.json"))
}

pub(crate) fn scaling_restore_task_request_path() -> Result<PathBuf> {
    Ok(crate::config::dir()?.join("nvapi-scaling-task-request.json"))
}

pub(crate) fn scaling_restore_task_pending_path() -> Result<PathBuf> {
    Ok(scaling_result_dir_path()?.join("restart-pending"))
}

pub(crate) fn scaling_restore_task_protocol_path() -> Result<PathBuf> {
    Ok(scaling_result_dir_path()?.join("protocol.txt"))
}

pub(crate) fn scaling_setup_error_path() -> Result<PathBuf> {
    Ok(create_scaling_result_dir()?.join("setup-error.txt"))
}

pub fn record_scaling_setup_error(message: &str) {
    if let Ok(path) = scaling_setup_error_path() {
        let _ = write_scaling_state_file(&path, message.as_bytes());
    }
}

pub fn clear_scaling_setup_error() {
    if let Ok(path) = scaling_setup_error_path() {
        let _ = remove_scaling_state_file(&path);
    }
}

pub fn scaling_restore_setup_error() -> Option<String> {
    let path = scaling_result_dir_path().ok()?.join("setup-error.txt");
    let bytes = read_scaling_state_file(&path).ok()??;
    let message = String::from_utf8_lossy(&bytes);
    let message = message.trim();
    (!message.is_empty()).then(|| message.to_string())
}

pub fn scaling_restore_setup_error_since(since: std::time::SystemTime) -> Option<String> {
    let path = scaling_result_dir_path().ok()?.join("setup-error.txt");
    let metadata = std::fs::symlink_metadata(&path).ok()?;
    if metadata.file_type().is_symlink()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || !metadata.file_type().is_file()
    {
        return None;
    }
    let modified = metadata.modified().ok()?;
    if modified < since {
        return None;
    }
    let bytes = read_scaling_state_file(&path).ok()??;
    let message = String::from_utf8_lossy(&bytes);
    let message = message.trim();
    (!message.is_empty()).then(|| message.to_string())
}

fn task_xml_principal_section(xml: &str) -> Option<&str> {
    let (_, after_principals) = xml.split_once("<Principals>")?;
    let (principals, after_principals_end) = after_principals.split_once("</Principals>")?;
    if after_principals_end.contains("<Principals") {
        return None;
    }
    let principal_start = principals.find("<Principal")?;
    let after_open = &principals[principal_start + "<Principal".len()..];
    if !after_open.starts_with(['>', ' ', '\t', '\r', '\n']) {
        return None;
    }
    let (_, after_gt) = after_open.split_once('>')?;
    let (principal, after_principal_end) = after_gt.split_once("</Principal>")?;
    if after_principal_end.contains("<Principal") {
        return None;
    }
    Some(principal)
}

fn task_xml_exec_section(xml: &str) -> Option<&str> {
    let actions_start = xml.find("<Actions")?;
    let after_actions_tag = &xml[actions_start + "<Actions".len()..];
    if !after_actions_tag.starts_with(['>', ' ', '\t', '\r', '\n']) {
        return None;
    }
    let (_, after_actions_gt) = after_actions_tag.split_once('>')?;
    let (actions, after_actions_end) = after_actions_gt.split_once("</Actions>")?;
    if after_actions_end.contains("<Actions") {
        return None;
    }
    let (_, after_exec) = actions.split_once("<Exec>")?;
    let (exec, after_exec_end) = after_exec.split_once("</Exec>")?;
    if after_exec_end.contains("<Exec") {
        return None;
    }
    Some(exec)
}

fn task_xml_principal_sid(xml: &str) -> Option<&str> {
    task_xml_principal_section(xml)?
        .split_once("<UserId>")
        .and_then(|(_, rest)| rest.split_once("</UserId>"))
        .map(|(sid, _)| sid.trim())
        .filter(|sid| !sid.is_empty())
}

fn task_xml_principal_matches_user(xml: &str, user_sid: &str) -> bool {
    task_xml_principal_sid(xml).is_some_and(|principal| principal.eq_ignore_ascii_case(user_sid))
}

fn task_xml_has_no_triggers(xml: &str) -> bool {
    let Some((_, rest)) = xml.split_once("<Triggers") else {
        return true;
    };
    let trimmed = rest.trim_start();
    if let Some(tail) = trimmed.strip_prefix("/>") {
        return !tail.contains("<Triggers");
    }
    let Some(after_open) = trimmed.strip_prefix('>') else {
        return false;
    };
    after_open
        .split_once("</Triggers>")
        .is_some_and(|(inner, tail)| inner.trim().is_empty() && !tail.contains("<Triggers"))
}

fn task_xml_principal_matches_system(xml: &str) -> bool {
    task_xml_principal_matches_user(xml, "S-1-5-18")
        || task_xml_principal_matches_user(xml, r"NT AUTHORITY\SYSTEM")
        || task_xml_principal_matches_user(xml, "SYSTEM")
}

fn task_xml_has_system_highest_principal(xml: &str) -> bool {
    task_xml_principal_section(xml).is_some_and(|principal| {
        let logon_ok = match principal
            .split_once("<LogonType>")
            .and_then(|(_, rest)| rest.split_once("</LogonType>"))
            .map(|(value, _)| value.trim())
        {
            None => true,
            Some(value) => value.eq_ignore_ascii_case("ServiceAccount"),
        };
        logon_ok && principal.contains("<RunLevel>HighestAvailable</RunLevel>")
    })
}

fn task_xml_command(xml: &str) -> Option<&str> {
    task_xml_exec_section(xml)?
        .split_once("<Command>")
        .and_then(|(_, rest)| rest.split_once("</Command>"))
        .map(|(command, _)| command.trim())
}

fn task_xml_command_matches(xml: &str, expected: &str) -> bool {
    task_xml_command(xml)
        .is_some_and(|command| xml_unescape(command).eq_ignore_ascii_case(expected))
}

fn task_xml_arguments_match(xml: &str, request_path: &str) -> bool {
    let expected = format!("--nvidia-scaling-helper {}", quote_win_arg(request_path));
    task_xml_exec_section(xml)
        .and_then(|exec| exec.split_once("<Arguments>"))
        .and_then(|(_, rest)| {
            rest.split_once("</Arguments>")
                .map(|(arguments, _)| arguments.trim())
        })
        .is_some_and(|arguments| xml_unescape(arguments).eq_ignore_ascii_case(&expected))
}

fn task_xml_is_our_scaling_helper(xml: &str, request_path: &str, user_sid: &str) -> bool {
    let Ok(expected_dir) = program_data_dir().map(|base| base.join("sim-display")) else {
        return false;
    };
    let Some(expected_dir_str) = expected_dir.to_str() else {
        return false;
    };
    let normalized_expected = expected_dir_str
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_string();
    let command_matches = task_xml_command(xml).is_some_and(|command| {
        let unescaped = xml_unescape(command).replace('/', "\\");
        let Some((dir, file)) = unescaped.rsplit_once('\\') else {
            return false;
        };
        let lower = file.to_ascii_lowercase();
        dir.eq_ignore_ascii_case(&normalized_expected)
            && lower.starts_with("sim-display-scaling-helper-")
            && lower.ends_with(".exe")
    });
    let principal_matches = task_xml_principal_sid(xml)
        .is_some_and(|sid| sid.eq_ignore_ascii_case(user_sid) || sid == "S-1-5-18");
    command_matches && task_xml_arguments_match(xml, request_path) && principal_matches
}

fn xml_unescape(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Validate a task security descriptor in SDDL form: protected DACL, Administrators/SYSTEM
/// full control, and only read/execute rights for the installing user.
fn sddl_is_protected_helper_acl(sddl: &str, user_sid: &str) -> bool {
    let sddl = sddl.trim();
    let Some(dacl_pos) = sddl.find("D:") else {
        return false;
    };
    let prefix = &sddl[..dacl_pos];
    let Some(after_owner) = prefix
        .strip_prefix("O:BA")
        .or_else(|| prefix.strip_prefix("O:SY"))
    else {
        return false;
    };
    if !matches!(after_owner, "G:SY" | "G:BA") {
        return false;
    }
    let after_d = &sddl[dacl_pos + 2..];
    let dacl_section = after_d.split_once("S:").map_or(after_d, |(dacl, _)| dacl);
    let first_ace = dacl_section.find('(').unwrap_or(dacl_section.len());
    let dacl_header = &dacl_section[..first_ace];
    if !dacl_header.starts_with('P')
        || !dacl_header[1..]
            .chars()
            .all(|ch| matches!(ch, 'A' | 'I' | 'R'))
    {
        return false;
    }

    let mut user_found = false;
    let mut admins_full = false;
    let mut system_full = false;
    let mut rest = &dacl_section[first_ace..];
    while let Some(start) = rest.find('(') {
        let after = &rest[start + 1..];
        let Some(end) = after.find(')') else {
            return false;
        };
        let ace = &after[..end];
        rest = &after[end + 1..];
        let parts: Vec<&str> = ace.split(';').collect();
        if parts.len() != 6 || parts[0] != "A" || !parts[1].is_empty() {
            return false;
        }
        let rights = parts[2];
        let sid = parts[5];
        if sid.eq_ignore_ascii_case(user_sid) {
            if user_found || !access_mask_is_read_only(rights) {
                return false;
            }
            user_found = true;
        } else if sid.eq_ignore_ascii_case("SY") {
            if system_full || !access_mask_is_full(rights) {
                return false;
            }
            system_full = true;
        } else if sid.eq_ignore_ascii_case("BA") {
            if admins_full || !access_mask_is_full(rights) {
                return false;
            }
            admins_full = true;
        } else {
            return false;
        }
    }
    if !rest.trim().is_empty() {
        return false;
    }
    user_found && admins_full && system_full
}

fn access_mask_is_full(mask: &str) -> bool {
    if mask.eq_ignore_ascii_case("GA") || mask.eq_ignore_ascii_case("FA") {
        return true;
    }
    let Some(hex) = mask.strip_prefix("0x").or_else(|| mask.strip_prefix("0X")) else {
        return false;
    };
    u32::from_str_radix(hex, 16).is_ok_and(|value| value & 0x1F01FF == 0x1F01FF)
}

fn access_mask_is_read_only(mask: &str) -> bool {
    let mask = mask.trim();
    if mask.is_empty() {
        return false;
    }
    if let Some(hex) = mask.strip_prefix("0x").or_else(|| mask.strip_prefix("0X")) {
        let allowed: u32 = 0x1 // FILE_READ_DATA / FILE_LIST_DIRECTORY
            | 0x8 // FILE_READ_EA
            | 0x20 // FILE_EXECUTE / FILE_TRAVERSE
            | 0x80 // FILE_READ_ATTRIBUTES
            | 0x20000 // READ_CONTROL
            | 0x100000; // SYNCHRONIZE
        return u32::from_str_radix(hex, 16).is_ok_and(|value| value != 0 && value & !allowed == 0);
    }
    let mut remaining = mask;
    while !remaining.is_empty() {
        let token = ["GR", "GX", "FR", "FX", "RC"]
            .into_iter()
            .find(|token| remaining.starts_with(*token));
        match token {
            Some(token) => remaining = &remaining[token.len()..],
            None => return false,
        }
    }
    true
}

fn scaling_restore_task_installed_inner() -> Option<bool> {
    let helper = scaling_restore_helper_path(SCALING_RESTORE_TASK_PROTOCOL).ok()?;
    let request_path = scaling_restore_task_request_path().ok()?;
    if !scaling_restore_helper_is_ready(&helper) {
        return Some(false);
    }
    let xml = scaling_task_xml(SCALING_RESTORE_TASK).ok()?;
    let helper_str = helper.to_str()?;
    let request_str = request_path.to_str()?;
    if !task_xml_command_matches(&xml, helper_str)
        || !task_xml_arguments_match(&xml, request_str)
        || !task_xml_has_system_highest_principal(&xml)
        || !task_xml_has_no_triggers(&xml)
        || !task_xml_principal_matches_system(&xml)
    {
        return Some(false);
    }
    let protocol_path = scaling_restore_task_protocol_path().ok()?;
    let protocol = read_scaling_state_file(&protocol_path).ok()??;
    if protocol != SCALING_RESTORE_TASK_PROTOCOL.as_bytes() {
        return Some(false);
    }
    Some(scaling_result_dir_path().is_ok())
}

pub fn scaling_restore_task_installed() -> bool {
    scaling_restore_task_installed_inner().unwrap_or(false)
}

fn scaling_task_xml(task_name: &str) -> Result<String> {
    let output = run_schtasks(&["/Query", "/TN", task_name, "/XML"])?;
    if !output.status.success() {
        bail!("could not query the automatic scaling recovery task");
    }
    if output.stdout.starts_with(&[0xFF, 0xFE]) {
        let wide: Vec<u16> = output.stdout[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        Ok(String::from_utf16_lossy(&wide))
    } else {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

struct ComApartment {
    initialized: bool,
}

impl ComApartment {
    fn new() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            initialized: hr.is_ok(),
        }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.initialized {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn connect_task_service() -> Result<ITaskService> {
    let service: ITaskService = unsafe {
        CoCreateInstance(
            &TaskScheduler,
            None::<&windows::core::IUnknown>,
            CLSCTX_INPROC_SERVER,
        )
    }
    .map_err(|e| anyhow!("could not connect to Windows Task Scheduler: {e}"))?;
    let empty = VARIANT::default();
    unsafe { service.Connect(&empty, &empty, &empty, &empty) }
        .map_err(|e| anyhow!("could not connect to Windows Task Scheduler service: {e}"))?;
    Ok(service)
}

struct BstrVariant(VARIANT);

impl BstrVariant {
    fn new(value: &BSTR) -> Self {
        let mut variant = VARIANT::default();
        unsafe {
            let inner = &mut *variant.Anonymous.Anonymous;
            inner.vt = windows::Win32::System::Variant::VT_BSTR;
            inner.Anonymous.bstrVal = std::mem::ManuallyDrop::new(value.clone());
        }
        Self(variant)
    }
}

impl Drop for BstrVariant {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::System::Variant::VariantClear(&mut self.0);
        }
    }
}

fn register_scaling_restore_task_com(
    xml: &str,
    sddl: &str,
    user_sid: &str,
    helper_path: &str,
    request_path: &str,
) -> Result<()> {
    let _com = ComApartment::new();
    let service = connect_task_service()?;
    let root = BSTR::from("\\");
    let folder = unsafe { service.GetFolder(&root) }
        .map_err(|e| anyhow!("could not open the Task Scheduler root folder: {e}"))?;
    let task_name = BSTR::from(SCALING_RESTORE_TASK);

    match unsafe { folder.GetTask(&task_name) } {
        Ok(existing) => {
            let existing_xml = unsafe { existing.Xml() }
                .map(|xml| String::from_utf16_lossy(&xml))
                .unwrap_or_default();
            if !task_xml_is_our_scaling_helper(&existing_xml, request_path, user_sid) {
                bail!(
                    "automatic scaling recovery is already set up for another Windows account; refusing to replace its machine-wide task"
                );
            }
        }
        Err(e)
            if e.code()
                == windows::core::HRESULT::from_components(1, 7, ERROR_FILE_NOT_FOUND.0) => {}
        Err(e) => {
            bail!("could not inspect existing automatic scaling recovery task: {e}");
        }
    }

    let xml_bstr = BSTR::from(xml);
    let sddl_bstr = BSTR::from(sddl);
    let sddl_variant = BstrVariant::new(&sddl_bstr);
    let system_sid = BSTR::from("S-1-5-18");
    let system_variant = BstrVariant::new(&system_sid);
    let empty = VARIANT::default();
    let register = |with_sddl: bool| unsafe {
        folder.RegisterTask(
            &task_name,
            &xml_bstr,
            TASK_CREATE_OR_UPDATE.0 | TASK_DONT_ADD_PRINCIPAL_ACE.0,
            &system_variant.0,
            &empty,
            TASK_LOGON_SERVICE_ACCOUNT,
            if with_sddl { &sddl_variant.0 } else { &empty },
        )
    };
    let task = match register(true) {
        Ok(task) => task,
        Err(first_error) => {
            // Some Windows builds only apply the SDDL through SetSecurityDescriptor.
            register(false).map_err(|e| {
                anyhow!(
                    "could not register automatic scaling recovery task: {e} (initial attempt: {first_error})"
                )
            })?
        }
    };

    if let Err(e) = unsafe { task.SetSecurityDescriptor(&sddl_bstr, TASK_DONT_ADD_PRINCIPAL_ACE.0) }
    {
        let _ = unsafe { folder.DeleteTask(&task_name, 0) };
        bail!("could not secure automatic scaling recovery task: {e}");
    }
    let actual_sddl = unsafe { task.GetSecurityDescriptor(0x7) }
        .map_err(|e| anyhow!("could not verify automatic scaling recovery task security: {e}"))?;
    let actual_sddl = String::from_utf16_lossy(&actual_sddl);
    if !sddl_is_protected_helper_acl(&actual_sddl, user_sid) {
        let _ = unsafe { folder.DeleteTask(&task_name, 0) };
        bail!(
            "automatic scaling recovery task security descriptor did not match the protected user-scoped ACL: {actual_sddl}"
        );
    }
    let actual_xml = unsafe { task.Xml() }
        .map_err(|e| anyhow!("could not verify automatic scaling recovery task XML: {e}"))?;
    let actual_xml = String::from_utf16_lossy(&actual_xml);
    if !task_xml_command_matches(&actual_xml, helper_path)
        || !task_xml_arguments_match(&actual_xml, request_path)
        || !task_xml_principal_matches_system(&actual_xml)
        || !task_xml_has_system_highest_principal(&actual_xml)
        || !task_xml_has_no_triggers(&actual_xml)
    {
        let _ = unsafe { folder.DeleteTask(&task_name, 0) };
        bail!("automatic scaling recovery task does not match the protected SYSTEM on-demand helper configuration");
    }
    Ok(())
}

fn cleanup_legacy_scaling_files() {
    if let Ok(dir) = crate::config::dir() {
        // Never delete nvapi-scaling-config.json or nvapi-scaling-restart-pending here;
        // restore_scaling_config() removes them only after restoring the saved state.
        let path = dir.join("nvapi-scaling-task-protocol.txt");
        if !is_reparse_or_symlink(&path) {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn cleanup_old_helper_files(current_helper: &Path) {
    let Ok(base) = program_data_dir() else {
        return;
    };
    if is_reparse_or_symlink(&base) {
        return;
    }
    let dir = base.join("sim-display");
    if is_reparse_or_symlink(&dir) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let lower = name.to_string_lossy().to_ascii_lowercase();
        if lower.starts_with("sim-display-scaling-helper-") && lower.ends_with(".exe") {
            let path = entry.path();
            if path != current_helper && !is_reparse_or_symlink(&path) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

fn migrate_legacy_scaling_ipc_files(dir: &Path) -> Result<()> {
    use crate::win_acl::SecurityDescriptor;

    // v1.1.8 wrote IPC files without protected DACLs, which would fail protocol 5's
    // strict ACL checks permanently. Remove disposable state and re-protect preserved files.
    for (name, label) in [
        ("result.json", "legacy scaling result"),
        ("setup-error.txt", "legacy scaling setup error"),
        ("protocol.txt", "legacy scaling protocol marker"),
    ] {
        let path = dir.join(name);
        if reject_reparse_or_non_file(&path, label)? {
            SecurityDescriptor::verify_admins_or_system_owner(&path)?;
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => bail!("could not remove {label} {}: {e}", path.display()),
            }
        }
    }
    for (name, label) in [
        ("restart-pending", "legacy scaling restart marker"),
        ("snapshot.json", "legacy scaling recovery snapshot"),
        ("helper.log", "legacy scaling helper log"),
    ] {
        let path = dir.join(name);
        if reject_reparse_or_non_file(&path, label)? {
            SecurityDescriptor::verify_admins_or_system_owner(&path)?;
            SecurityDescriptor::enforce_admins_system_and_users_read_file(
                &path,
                FILE_ALL_ACCESS.0,
                FILE_GENERIC_READ.0,
            )?;
        }
    }
    Ok(())
}

pub fn install_scaling_restore_task(expected_user: &str) -> Result<()> {
    if !is_elevated() {
        bail!("administrator privileges are required to install scaling recovery");
    }
    clear_scaling_setup_error();
    let result = install_scaling_restore_task_inner(expected_user);
    match &result {
        Ok(()) => clear_scaling_setup_error(),
        Err(e) => {
            record_scaling_setup_error(&format!("{e:#}"));
            append_scaling_helper_log(&format!("scaling setup failed: {e:#}"));
        }
    }
    result
}

fn install_scaling_restore_task_inner(expected_user: &str) -> Result<()> {
    if !is_elevated() {
        bail!("administrator privileges are required to install scaling recovery");
    }
    let elevated_user = current_user_name()?;
    if !elevated_user.eq_ignore_ascii_case(expected_user) {
        bail!(
            "automatic scaling recovery must be installed with the same Windows account that runs Sim Display (current account: {elevated_user})"
        );
    }
    let dir = elevated_staging_dir()?;
    let helper = dir.join(format!(
        "sim-display-scaling-helper-{SCALING_RESTORE_TASK_PROTOCOL}.exe"
    ));
    ensure_not_reparse_or_symlink(&helper, "scaling helper")?;
    let ipc_dir = create_scaling_result_dir()?;
    migrate_legacy_scaling_ipc_files(&ipc_dir)?;

    let source = std::env::current_exe()?;
    let temp_name = format!(
        "sim-display-scaling-helper-{}.{}.tmp",
        SCALING_RESTORE_TASK_PROTOCOL,
        std::process::id()
    );
    let temp_helper = dir.join(temp_name);
    ensure_not_reparse_or_symlink(&temp_helper, "scaling helper staging file")?;
    match std::fs::remove_file(&temp_helper) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => bail!(
            "could not clear stale scaling helper staging file {}: {e}",
            temp_helper.display()
        ),
    }
    std::fs::copy(&source, &temp_helper).map_err(|e| {
        anyhow!(
            "could not stage protected scaling helper at {}: {e}",
            temp_helper.display()
        )
    })?;
    let copied_ok = (|| -> Result<()> {
        crate::win_acl::SecurityDescriptor::set_admins_owner(&temp_helper)?;
        crate::win_acl::SecurityDescriptor::enforce_admins_system_and_users_read_file(
            &temp_helper,
            FILE_ALL_ACCESS.0,
            FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0,
        )?;
        Ok(())
    })();
    if let Err(e) = copied_ok {
        let _ = std::fs::remove_file(&temp_helper);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&temp_helper, &helper) {
        let _ = std::fs::remove_file(&temp_helper);
        bail!(
            "could not install protected scaling helper at {}: {e}",
            helper.display()
        );
    }
    crate::win_acl::SecurityDescriptor::set_admins_owner(&helper)?;
    crate::win_acl::SecurityDescriptor::enforce_admins_system_and_users_read_file(
        &helper,
        FILE_ALL_ACCESS.0,
        FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0,
    )?;

    let exe = helper
        .to_str()
        .ok_or_else(|| anyhow!("scaling helper path is not valid UTF-8"))?;
    if exe.contains(['"', '\r', '\n', '\0']) {
        bail!("scaling helper path contains unsafe characters");
    }
    let user_sid = crate::win_acl::SecurityDescriptor::current_user_sid_string()?;
    let request_path = scaling_restore_task_request_path()?;
    let request_path = request_path
        .to_str()
        .ok_or_else(|| anyhow!("scaling helper request path is not valid UTF-8"))?;
    if request_path.contains(['"', '\r', '\n', '\0']) {
        bail!("scaling helper request path contains unsafe characters");
    }

    let xml = scaling_restore_task_xml(exe, request_path);
    let sddl = scaling_restore_task_sddl(&user_sid);
    register_scaling_restore_task_com(&xml, &sddl, &user_sid, exe, request_path)?;

    let protocol_path = scaling_restore_task_protocol_path()?;
    write_scaling_state_file(&protocol_path, SCALING_RESTORE_TASK_PROTOCOL.as_bytes())?;
    cleanup_legacy_scaling_files();
    cleanup_old_helper_files(&helper);
    if !scaling_restore_task_installed() {
        bail!("automatic scaling recovery task verification failed after setup");
    }
    append_scaling_helper_log("scaling helper setup completed");
    Ok(())
}

pub fn remove_scaling_restore_task() -> Result<()> {
    if !is_elevated() {
        let exe = std::env::current_exe()?;
        let exe = exe
            .to_str()
            .ok_or_else(|| anyhow!("executable path is not valid UTF-8"))?;
        return shell_execute("runas", exe, Some("--remove-scaling-restore-task"), None)
            .map_err(|e| anyhow!("{e} (administrator cleanup cancelled?)"));
    }

    let task_exists = run_schtasks(&["/Query", "/TN", SCALING_RESTORE_TASK])
        .is_ok_and(|output| output.status.success());
    if task_exists {
        let com_result = (|| -> Result<()> {
            let _com = ComApartment::new();
            let service = connect_task_service()?;
            let root = BSTR::from("\\");
            let folder = unsafe { service.GetFolder(&root) }
                .map_err(|e| anyhow!("could not open the Task Scheduler root folder: {e}"))?;
            unsafe { folder.DeleteTask(&BSTR::from(SCALING_RESTORE_TASK), 0) }
                .map_err(|e| anyhow!("could not delete automatic scaling recovery task: {e}"))
        })();
        if com_result.is_err() {
            let _ = run_schtasks(&["/Delete", "/TN", SCALING_RESTORE_TASK, "/F"]);
        }
        let task_still_exists = run_schtasks(&["/Query", "/TN", SCALING_RESTORE_TASK])
            .is_ok_and(|output| output.status.success());
        if task_still_exists {
            com_result?;
            bail!("could not remove automatic scaling recovery task");
        }
    }

    let base = program_data_dir()?;
    ensure_not_reparse_or_symlink(&base, "ProgramData directory")?;
    let dir = base.join("sim-display");
    if ensure_not_reparse_or_symlink(&dir, "scaling recovery directory")? {
        crate::win_acl::SecurityDescriptor::verify_admins_or_system_owner(&dir)?;
        let entries = std::fs::read_dir(&dir).map_err(|e| {
            anyhow!(
                "could not inspect scaling recovery directory {}: {e}",
                dir.display()
            )
        })?;
        for entry in entries {
            let entry = entry.map_err(|e| {
                anyhow!(
                    "could not read scaling recovery directory entry in {}: {e}",
                    dir.display()
                )
            })?;
            let path = entry.path();
            let name = entry.file_name();
            let lower = name.to_string_lossy().to_ascii_lowercase();
            if (lower.starts_with("sim-display-scaling-helper-") && lower.ends_with(".exe"))
                || (lower.starts_with("sim-display-task-") && lower.ends_with(".xml"))
            {
                ensure_not_reparse_or_symlink(&path, "scaling recovery file")?;
                let _ = std::fs::remove_file(path);
            }
        }
        let ipc = dir.join("scaling-ipc");
        if ensure_not_reparse_or_symlink(&ipc, "scaling helper IPC directory")? {
            let metadata = std::fs::symlink_metadata(&ipc)?;
            if !metadata.file_type().is_dir() {
                bail!(
                    "scaling helper IPC path is not a directory: {}",
                    ipc.display()
                );
            }
            crate::win_acl::SecurityDescriptor::verify_admins_or_system_owner(&ipc)?;
            std::fs::remove_dir_all(&ipc).map_err(|e| {
                anyhow!(
                    "could not remove scaling helper state directory {}: {e}",
                    ipc.display()
                )
            })?;
        }
        match std::fs::remove_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {}
        }
    }
    cleanup_legacy_scaling_files();
    if let Ok(app_dir) = crate::config::dir() {
        let request = app_dir.join("nvapi-scaling-task-request.json");
        if !is_reparse_or_symlink(&request) {
            let _ = std::fs::remove_file(request);
        }
    }
    Ok(())
}

pub fn request_scaling_restore_task_setup() -> Result<()> {
    let user = current_user_name()?;
    if is_elevated() {
        return install_scaling_restore_task(&user);
    }
    let exe = std::env::current_exe()?;
    let exe = exe
        .to_str()
        .ok_or_else(|| anyhow!("executable path is not valid UTF-8"))?;
    let params = format!("--setup-scaling-restore-task {}", quote_win_arg(&user));
    shell_execute("runas", exe, Some(&params), None)
        .map_err(|e| anyhow!("{e} (administrator setup cancelled?)"))
}

fn current_user_name() -> Result<String> {
    match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
        (Ok(domain), Ok(username)) if !domain.is_empty() && !username.is_empty() => {
            Ok(format!("{domain}\\{username}"))
        }
        (_, Ok(username)) if !username.is_empty() => Ok(username),
        _ => bail!("could not identify the Windows user"),
    }
}

struct ScalingIpcMutexGuard(HANDLE);

impl ScalingIpcMutexGuard {
    fn acquire() -> Result<Self> {
        let handle = unsafe { CreateMutexW(None, false, SCALING_IPC_MUTEX) }
            .map_err(|e| anyhow!("could not create scaling helper IPC mutex: {e}"))?;
        let timeout_ms = SCALING_IPC_CLIENT_TIMEOUT
            .as_millis()
            .min(u128::from(u32::MAX)) as u32;
        let wait = unsafe { WaitForSingleObject(handle, timeout_ms) };
        if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
            Ok(Self(handle))
        } else {
            unsafe {
                let _ = CloseHandle(handle);
            }
            bail!("timed out waiting for another scaling helper request to complete");
        }
    }
}

impl Drop for ScalingIpcMutexGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

fn cleanup_request_file(request_path: &Path) -> Result<()> {
    match std::fs::remove_file(request_path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow!(
            "could not clear scaling helper request {}: {e}",
            request_path.display()
        )),
    }
}

pub fn run_scaling_helper_task(request: &[u8]) -> Result<String> {
    if !scaling_restore_task_installed() {
        bail!("one-time administrator setup for automatic scaling recovery is required");
    }
    let request_value: serde_json::Value = serde_json::from_slice(request)
        .map_err(|e| anyhow!("invalid scaling helper request: {e}"))?;
    let request_id = request_value
        .get("request_id")
        .and_then(serde_json::Value::as_str)
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        })
        .ok_or_else(|| anyhow!("scaling helper request has no valid request ID"))?;
    let _mutex = ScalingIpcMutexGuard::acquire()?;
    let result_path = scaling_restore_task_result_path()?;
    let request_path = scaling_restore_task_request_path()?;
    reject_reparse_or_non_file(&request_path, "scaling helper request")?;
    cleanup_request_file(&request_path)?;
    crate::config::write_atomic(&request_path, request)?;
    let output = run_schtasks(&["/Run", "/TN", SCALING_RESTORE_TASK])?;
    if !output.status.success() {
        let _ = cleanup_request_file(&request_path);
        bail!(
            "could not start automatic scaling recovery task: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let deadline = std::time::Instant::now() + SCALING_IPC_CLIENT_TIMEOUT;
    loop {
        let maybe_bytes = match read_scaling_state_file(&result_path) {
            Ok(bytes) => bytes,
            Err(e)
                if e.chain()
                    .find_map(|cause| cause.downcast_ref::<std::io::Error>())
                    .is_some_and(|io| matches!(io.raw_os_error(), Some(32 | 33)))
                    && std::time::Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(e) => {
                let _ = cleanup_request_file(&request_path);
                return Err(e);
            }
        };
        if let Some(result_bytes) = maybe_bytes {
            let result_value: serde_json::Value = serde_json::from_slice(&result_bytes)
                .map_err(|e| anyhow!("invalid scaling helper result: {e}"))?;
            if result_value
                .get("request_id")
                .and_then(serde_json::Value::as_str)
                == Some(request_id)
            {
                cleanup_request_file(&request_path)?;
                return String::from_utf8(result_bytes)
                    .map_err(|e| anyhow!("scaling helper result was not valid UTF-8: {e}"));
            }
        }
        if std::time::Instant::now() >= deadline {
            let _ = cleanup_request_file(&request_path);
            bail!("timed out waiting for automatic scaling recovery task");
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn task_query_state() -> Result<bool> {
    let _com = ComApartment::new();
    let service = connect_task_service()?;
    let root = BSTR::from("\\");
    let folder = unsafe { service.GetFolder(&root) }
        .map_err(|e| anyhow!("could not open the Task Scheduler root folder: {e}"))?;
    let task_name = BSTR::from(TASK);
    match unsafe { folder.GetTask(&task_name) } {
        Ok(_) => Ok(true),
        Err(e) => {
            let code = e.code();
            let not_found = windows::core::HRESULT::from_components(1, 7, ERROR_FILE_NOT_FOUND.0);
            let access_denied = windows::core::HRESULT::from_components(1, 7, 5);
            if code == not_found {
                Ok(false)
            } else if code == access_denied {
                bail!(
                    "cannot remove the administrator startup task without elevation - restart as administrator and untick again"
                );
            } else {
                Err(anyhow!("could not query startup task: {e}"))
            }
        }
    }
}

/// Toggle "start with Windows" cleanly (elevated scheduled task if admin, HKCU Run otherwise).
pub fn set_startup(enable: bool) -> Result<String> {
    let exe_path = std::env::current_exe()?;
    let exe = exe_path
        .to_str()
        .ok_or_else(|| anyhow!("executable path is not valid UTF-8"))?;
    if exe.contains(['"', '\r', '\n', '\0']) {
        bail!("executable path contains unsafe characters");
    }
    let cmdline = format!("\"{exe}\" --tray");
    if enable {
        if is_elevated() && !is_protected_location(&exe_path) {
            if task_query_state()? {
                let output = run_schtasks(&["/Delete", "/TN", TASK, "/F"])?;
                if !output.status.success() {
                    bail!("could not remove the unprotected startup task");
                }
            }
            set_run_entry(&cmdline)?;
            Ok("will start with Windows without administrator rights; install with the setup program to enable administrator startup".into())
        } else if is_elevated() {
            let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
                (Ok(d), Ok(u)) if !d.is_empty() && !u.is_empty() => format!("{d}\\{u}"),
                (_, Ok(u)) if !u.is_empty() => u,
                _ => String::new(),
            };
            let user_tag = if user.is_empty() {
                String::new()
            } else {
                format!("<UserId>{}</UserId>", xml_escape(&user))
            };
            let xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n\
<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\r\n\
  <Triggers>\r\n\
    <LogonTrigger>\r\n\
      <Enabled>true</Enabled>\r\n\
      {user_tag}\r\n\
    </LogonTrigger>\r\n\
  </Triggers>\r\n\
  <Principals>\r\n\
    <Principal id=\"Author\">\r\n\
      {user_tag}\r\n\
      <LogonType>InteractiveToken</LogonType>\r\n\
      <RunLevel>HighestAvailable</RunLevel>\r\n\
    </Principal>\r\n\
  </Principals>\r\n\
  <Settings>\r\n\
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\r\n\
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\r\n\
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\r\n\
    <AllowHardTerminate>false</AllowHardTerminate>\r\n\
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\r\n\
    <Priority>5</Priority>\r\n\
    <Enabled>true</Enabled>\r\n\
  </Settings>\r\n\
  <Actions Context=\"Author\">\r\n\
    <Exec>\r\n\
      <Command>{}</Command>\r\n\
      <Arguments>--tray</Arguments>\r\n\
    </Exec>\r\n\
  </Actions>\r\n\
</Task>\r\n",
                xml_escape(exe)
            );
            let utf16_bytes: Vec<u8> = std::iter::once(0xFEFFu16)
                .chain(xml.encode_utf16())
                .flat_map(|u| u.to_le_bytes())
                .collect();
            let xml_path = write_elevated_task_xml(&utf16_bytes)?;
            let xml_str = xml_path.to_string_lossy().into_owned();
            let o = run_schtasks(&["/Create", "/TN", TASK, "/XML", &xml_str, "/F"]);
            let _ = std::fs::remove_file(&xml_path);
            let o = o?;
            if !o.status.success() {
                bail!(
                    "schtasks failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                );
            }
            remove_run_entry()?;
            Ok("will start with Windows as administrator (no UAC prompt)".into())
        } else {
            set_run_entry(&cmdline)?;
            Ok("will start with Windows (normal user; restart as admin and re-tick for admin start)".into())
        }
    } else {
        let had_task = task_query_state()?;
        let task_gone = !had_task
            || run_schtasks(&["/Delete", "/TN", TASK, "/F"])
                .is_ok_and(|output| output.status.success());
        if !task_gone {
            bail!(
                "could not remove the scheduled task - restart as administrator and untick again"
            );
        }
        remove_run_entry()?;
        Ok("start with Windows disabled".into())
    }
}

fn with_process_image_path_utf16<T>(pid: u32, f: impl FnOnce(&[u16]) -> Option<T>) -> Option<T> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut stack = [0u16; 512];
        let mut len = stack.len() as u32;
        let res = QueryFullProcessImageNameW(
            h,
            PROCESS_NAME_FORMAT(0),
            PWSTR(stack.as_mut_ptr()),
            &mut len,
        );
        if res.is_ok() {
            let _ = CloseHandle(h);
            if len == 0 {
                return None;
            }
            return f(&stack[..len as usize]);
        }
        let mut buf = vec![0u16; 32768];
        let mut big_len = buf.len() as u32;
        let res2 = QueryFullProcessImageNameW(
            h,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut big_len,
        );
        let _ = CloseHandle(h);
        res2.ok()?;
        if big_len == 0 {
            return None;
        }
        f(&buf[..big_len as usize])
    }
}

fn lower_trimmed_utf16(slice: &[u16]) -> Option<String> {
    let mut s = String::from_utf16_lossy(slice);
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() != s.len() {
        let mut owned = trimmed.to_string();
        owned.make_ascii_lowercase();
        return Some(owned);
    }
    s.make_ascii_lowercase();
    Some(s)
}

pub fn process_full_path(pid: u32) -> Option<String> {
    with_process_image_path_utf16(pid, lower_trimmed_utf16)
}

pub fn process_exe_name(pid: u32) -> Option<String> {
    with_process_image_path_utf16(pid, |raw| {
        let start = raw
            .iter()
            .rposition(|&c| c == u16::from(b'\\') || c == u16::from(b'/'))
            .map_or(0, |idx| idx + 1);
        lower_trimmed_utf16(&raw[start..])
    })
}

pub fn open_folder(path: &std::path::Path) -> Result<()> {
    let path_str = path
        .to_str()
        .ok_or_else(|| anyhow!("folder path is not valid UTF-8"))?;
    let explorer = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .map(|root| root.join("explorer.exe"))
        .filter(|p| p.is_file());
    let explorer_str = explorer
        .as_ref()
        .and_then(|p| p.to_str())
        .unwrap_or("explorer.exe");
    spawn_de_elevated(explorer_str, &[path_str], None, None)
}

pub fn process_matches_rule(
    pid: u32,
    proc_name: &str,
    exe: &str,
    exe_path: Option<&str>,
    window_title: Option<&str>,
) -> bool {
    if !proc_name.eq_ignore_ascii_case(exe.trim()) {
        return false;
    }
    if let Some(expected_path) = exe_path.map(str::trim).filter(|s| !s.is_empty()) {
        let Some(actual_path) = process_full_path(pid) else {
            return false;
        };
        let norm_expected = expected_path.replace('/', "\\").to_ascii_lowercase();
        let norm_actual = actual_path.replace('/', "\\");
        if norm_actual != norm_expected {
            return false;
        }
    }
    if let Some(expected_title) = window_title.map(str::trim).filter(|s| !s.is_empty()) {
        if !crate::window::process_has_window_title(pid, expected_title) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn build_cmd_c_args_quotes_script_and_cmd_metacharacters() {
        assert_eq!(
            super::build_cmd_c_args(r"C:\R&D\start.bat", &[]).unwrap(),
            r#"/C ""C:\R&D\start.bat"""#
        );
        assert_eq!(
            super::build_cmd_c_args(r"C:\My Dir\run(1).bat", &["a&b", "plain", "two words"])
                .unwrap(),
            r#"/C ""C:\My Dir\run(1).bat" "a&b" plain "two words"""#
        );
        assert!(super::build_cmd_c_args("", &[]).is_err());
        assert!(super::build_cmd_c_args(r#"C:\a"b.bat"#, &[]).is_err());
        assert!(super::quote_cmd_token("bad\narg").is_err());
    }
    use super::*;

    #[test]
    fn scaling_restore_task_is_manual_and_uses_only_the_protected_helper() {
        let xml = scaling_restore_task_xml(
            r"C:\ProgramData\sim-display\sim-display-scaling-helper.exe",
            r"C:\Users\Display User\AppData\Roaming\sim-display\nvapi-scaling-task-request.json",
        );
        let sddl = scaling_restore_task_sddl("S-1-5-21-1-2-3-1000");
        assert!(xml.contains("<Triggers/>"));
        assert!(xml.contains("<UserId>S-1-5-18</UserId>"));
        assert!(!xml.contains("<LogonType>InteractiveToken</LogonType>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(task_xml_principal_matches_system(&xml));
        assert!(task_xml_has_system_highest_principal(&xml));
        assert!(xml.contains(r#"--nvidia-scaling-helper &quot;C:\Users\Display User\AppData\Roaming\sim-display\nvapi-scaling-task-request.json&quot;"#));
        assert_eq!(
            sddl,
            "O:BAG:SYD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGX;;;S-1-5-21-1-2-3-1000)"
        );
        assert!(sddl_is_protected_helper_acl(&sddl, "S-1-5-21-1-2-3-1000"));
        assert!(!sddl.contains("GW;;;S-1-5-21-1-2-3-1000"));
        assert!(!xml.contains("<LogonTrigger>"));
    }

    #[test]
    fn scaling_task_validation_checks_its_helper_and_user_scope() {
        let expected = r"C:\ProgramData\sim-display\helper.exe";
        let request_path =
            r"C:\Users\Display User\AppData\Roaming\sim-display\nvapi-scaling-task-request.json";
        let arguments = format!(
            "--nvidia-scaling-helper {}",
            xml_escape(&quote_win_arg(request_path))
        );
        let xml = format!(
            "<Task><Triggers/><Principals><Principal id=\"Author\"><UserId>S-1-5-21-1</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals><Actions Context=\"Author\"><Exec><Command>{}</Command><Arguments>{arguments}</Arguments></Exec></Actions></Task>",
            xml_escape(expected),
        );
        let raw_quote_xml = format!(
            "<Task><Triggers>\r\n  </Triggers><Principals><Principal id=\"Author\"><UserId>S-1-5-21-1</UserId></Principal></Principals><Actions><Exec><Command>{expected}</Command><Arguments>--nvidia-scaling-helper {}</Arguments></Exec></Actions></Task>",
            quote_win_arg(request_path),
        );
        let spoofed_xml = "<Task><RegistrationInfo><UserId>S-1-5-21-1</UserId></RegistrationInfo><Triggers><CustomTrigger/></Triggers></Task>";
        assert!(task_xml_command_matches(&xml, expected));
        assert!(!task_xml_command_matches(&xml, r"C:\Temp\helper.exe"));
        assert!(task_xml_arguments_match(&xml, request_path));
        assert!(task_xml_arguments_match(&raw_quote_xml, request_path));
        assert!(!task_xml_arguments_match(&xml, r"C:\Temp\request.json"));
        assert!(task_xml_principal_matches_user(&xml, "S-1-5-21-1"));
        assert!(!task_xml_principal_matches_user(&xml, "S-1-5-21-2"));
        assert!(!task_xml_principal_matches_user(&xml, "S-1-5-21-10"));
        assert!(task_xml_has_no_triggers(&xml));
        assert!(task_xml_has_no_triggers(&raw_quote_xml));
        assert!(!task_xml_has_no_triggers(spoofed_xml));
        assert!(!task_xml_principal_matches_user(spoofed_xml, "S-1-5-21-1"));
        assert!(sddl_is_protected_helper_acl(
            "O:BAG:SYD:PAR(A;;0x1f01ff;;;SY)(A;;0x1f01ff;;;BA)(A;;0x1200a9;;;S-1-5-21-1)S:AI",
            "S-1-5-21-1",
        ));
        assert!(!sddl_is_protected_helper_acl(
            "O:BAX:G:SYD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGX;;;S-1-5-21-1)",
            "S-1-5-21-1",
        ));
        assert!(!sddl_is_protected_helper_acl(
            "O:BAG:SYD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x1201ff;;;S-1-5-21-1)",
            "S-1-5-21-1",
        ));
    }
}
