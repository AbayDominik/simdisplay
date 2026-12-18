//! Small Windows helpers: elevation, ShellExecute, single instance, startup entry, own window.
use anyhow::{anyhow, bail, Result};
use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::OnceLock;
use std::{thread, time::Duration};
use windows::core::{w, BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, FALSE, HANDLE, HWND,
    LPARAM, TRUE, WPARAM,
};
use windows::Win32::Security::{
    DuplicateTokenEx, GetTokenInformation, SecurityImpersonation, TokenElevation, TokenPrimary,
    TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
};
use windows::Win32::System::Threading::{
    CreateMutexW, CreateProcessWithTokenW, GetCurrentProcess, OpenProcess, OpenProcessToken,
    QueryFullProcessImageNameW, WaitForSingleObject, CREATE_NO_WINDOW, PROCESS_CREATION_FLAGS,
    PROCESS_INFORMATION, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WINDOW_TITLE: &str = "Sim Display";
pub const IPC_TOKEN_ENV: &str = "SIM_DISPLAY_IPC_TOKEN";
const TASK: &str = "SimDisplay";
const SCALING_RESTORE_TASK: &str = "SimDisplayScalingRestore";
// Bump when the protected helper needs refreshing after a behavior/protocol change.
const SCALING_RESTORE_TASK_PROTOCOL: &str = "3";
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
    if is_elevated()
        && path.is_file()
        && path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    {
        let parsed = args.map(split_win_args).unwrap_or_default();
        let arg_refs: Vec<&str> = parsed.iter().map(String::as_str).collect();
        return spawn_de_elevated(t, &arg_refs, dir, None);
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
        if let Some(timeout) = wait_timeout {
            let ms = timeout.as_millis().min(u128::from(u32::MAX)) as u32;
            unsafe {
                let _ = WaitForSingleObject(child, ms);
            }
        }
        unsafe {
            let _ = CloseHandle(child);
        }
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
    if let Some(timeout) = wait_timeout {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            if child.try_wait()?.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    Ok(())
}

fn spawn_with_shell_token(
    program: &str,
    args: &[&str],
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

        let mut cmdline = quote_win_arg(program);
        for a in args {
            cmdline.push(' ');
            cmdline.push_str(&quote_win_arg(a));
        }
        let mut wide_cmd = wide(&cmdline);
        let wide_dir = dir.map(wide);
        let si = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();
        let flags = if no_window {
            CREATE_NO_WINDOW
        } else {
            PROCESS_CREATION_FLAGS(0)
        };
        let res = CreateProcessWithTokenW(
            primary_tok,
            Default::default(),
            PCWSTR::null(),
            Some(PWSTR(wide_cmd.as_mut_ptr())),
            flags,
            None,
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

fn run_quiet(cmd: &str, args: &[&str]) -> Result<Output> {
    Ok(Command::new(cmd)
        .args(args)
        .creation_flags(0x0800_0000)
        .output()?)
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

fn ok(cmd: &str, args: &[&str]) -> bool {
    run_quiet(cmd, args)
        .map(|o| o.status.success())
        .unwrap_or(false)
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

pub fn startup_enabled() -> bool {
    has_run_entry() || ok("schtasks", &["/Query", "/TN", TASK])
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Create the protected staging directory used by the one-time SYSTEM helper task.
fn elevated_staging_dir() -> Result<std::path::PathBuf> {
    use crate::win_acl::SecurityDescriptor;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::{
        CreateDirectoryW, FILE_ALL_ACCESS, FILE_ATTRIBUTE_REPARSE_POINT,
    };

    let base = std::env::var_os("ProgramData")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| anyhow!("ProgramData environment variable is not set"))?;
    let is_reparse = |p: &std::path::Path| {
        std::fs::symlink_metadata(p)
            .map(|m| {
                m.file_type().is_symlink()
                    || (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
            })
            .unwrap_or(false)
    };
    if is_reparse(&base) {
        bail!("refusing to stage task XML under reparse point");
    }
    let parent = base.join("sim-display");
    if is_reparse(&parent) {
        bail!("refusing to stage task XML under reparse point");
    }
    let sd = SecurityDescriptor::admins_and_system_only(FILE_ALL_ACCESS.0)?;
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
    if is_reparse(&parent) {
        bail!("staging parent became a reparse point");
    }
    SecurityDescriptor::enforce_admins_and_system_dir(&parent, FILE_ALL_ACCESS.0)?;
    Ok(parent)
}

fn scaling_result_dir_path() -> Result<std::path::PathBuf> {
    use crate::win_acl::SecurityDescriptor;
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

    let base = std::env::var_os("ProgramData")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| anyhow!("ProgramData environment variable is not set"))?;
    let parent = base.join("sim-display");
    let dir = parent.join("scaling-ipc");
    for path in [&base, &dir] {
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
    SecurityDescriptor::verify_admins_or_system_owner(&dir)?;
    Ok(dir)
}

fn create_scaling_result_dir() -> Result<std::path::PathBuf> {
    use crate::win_acl::SecurityDescriptor;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::{
        CreateDirectoryW, FILE_ALL_ACCESS, FILE_ATTRIBUTE_REPARSE_POINT, FILE_GENERIC_EXECUTE,
        FILE_GENERIC_READ,
    };

    let parent = elevated_staging_dir()?;
    let dir = parent.join("scaling-ipc");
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
        .map_err(|e| anyhow!("could not create scaling helper result directory: {e}"))?;
    if metadata.file_type().is_symlink()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    {
        bail!("refusing to use scaling helper result directory through a reparse point");
    }
    SecurityDescriptor::verify_admins_or_system_owner(&dir)?;
    SecurityDescriptor::enforce_admins_system_and_users_read_dir(
        &dir,
        FILE_ALL_ACCESS.0,
        FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0,
    )?;
    Ok(dir)
}

fn write_elevated_task_xml(utf16_bytes: &[u8]) -> Result<std::path::PathBuf> {
    use std::fmt::Write as _;
    use std::io::Write as _;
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
    file.write_all(utf16_bytes)?;
    file.flush()?;
    Ok(xml_path)
}

fn scaling_restore_task_xml(exe: &str, user_sid: &str, request_path: &str) -> String {
    let task_security_descriptor =
        format!("O:BAG:SYD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGX;;;{user_sid})");
    let arguments = format!(
        "--nvidia-scaling-helper {}",
        xml_escape(&quote_win_arg(request_path))
    );
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n\
<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\r\n\
  <RegistrationInfo>\r\n\
    <SecurityDescriptor>{}</SecurityDescriptor>\r\n\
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
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\r\n\
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\r\n\
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\r\n\
    <ExecutionTimeLimit>PT2M</ExecutionTimeLimit>\r\n\
    <Enabled>true</Enabled>\r\n\
  </Settings>\r\n\
  <Actions Context=\"Author\">\r\n\
    <Exec>\r\n\
      <Command>{}</Command>\r\n\
      <Arguments>{arguments}</Arguments>\r\n\
    </Exec>\r\n\
  </Actions>\r\n\
</Task>\r\n",
        task_security_descriptor,
        xml_escape(exe)
    )
}

pub fn scaling_restore_task_installed() -> bool {
    let Ok(helper) = scaling_restore_helper_path(SCALING_RESTORE_TASK_PROTOCOL) else {
        return false;
    };
    let Ok(request_path) = scaling_restore_task_request_path() else {
        return false;
    };
    if !scaling_restore_helper_is_ready(&helper)
        || !scaling_task_action_matches(&helper, &request_path)
    {
        return false;
    }
    if !run_schtasks(&["/Query", "/TN", SCALING_RESTORE_TASK])
        .is_ok_and(|output| output.status.success())
    {
        return false;
    }
    let Ok(path) = scaling_restore_task_protocol_path() else {
        return false;
    };
    matches!(
        std::fs::read_to_string(path),
        Ok(version) if version == SCALING_RESTORE_TASK_PROTOCOL
    ) && scaling_result_dir_path().is_ok()
}

fn scaling_restore_helper_path(protocol: &str) -> Result<std::path::PathBuf> {
    let dir = std::env::var_os("ProgramData")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| anyhow!("ProgramData environment variable is not set"))?
        .join("sim-display");
    Ok(dir.join(format!("sim-display-scaling-helper-{protocol}.exe")))
}

fn scaling_restore_helper_is_ready(path: &std::path::Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return false;
    };
    metadata.is_file()
        && !metadata.file_type().is_symlink()
        && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
        && crate::win_acl::SecurityDescriptor::verify_admins_or_system_owner(path).is_ok()
}

fn scaling_task_action_matches(
    helper: &std::path::Path,
    request_path: &std::path::Path,
) -> bool {
    let Ok(xml) = scaling_task_xml(SCALING_RESTORE_TASK) else {
        return false;
    };
    helper
        .to_str()
        .is_some_and(|expected| task_xml_command_matches(&xml, expected))
        && request_path
            .to_str()
            .is_some_and(|expected| task_xml_arguments_match(&xml, expected))
}

fn task_xml_command_matches(xml: &str, expected: &str) -> bool {
    xml.split_once("<Command>")
        .and_then(|(_, rest)| rest.split_once("</Command>").map(|(command, _)| command.trim()))
        .is_some_and(|command| command.eq_ignore_ascii_case(&xml_escape(expected)))
}

fn task_xml_arguments_match(xml: &str, request_path: &str) -> bool {
    let expected = format!(
        "--nvidia-scaling-helper {}",
        xml_escape(&quote_win_arg(request_path))
    );
    xml.split_once("<Arguments>")
        .and_then(|(_, rest)| {
            rest.split_once("</Arguments>")
                .map(|(arguments, _)| arguments.trim())
        })
        .is_some_and(|arguments| arguments.eq_ignore_ascii_case(&expected))
}

fn scaling_task_xml(task_name: &str) -> Result<String> {
    let output = run_schtasks(&["/Query", "/TN", task_name, "/XML"])?;
    if !output.status.success() {
        bail!("could not query the automatic scaling recovery task");
    }
    if output.stdout.starts_with(&[0xFF, 0xFE]) {
        let wide: Vec<u16> = output.stdout[2..]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        Ok(String::from_utf16_lossy(&wide))
    } else {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

fn scaling_task_belongs_to_user(task_name: &str, user_sid: &str, request_path: &str) -> bool {
    let Ok(xml) = scaling_task_xml(task_name) else {
        return false;
    };
    task_xml_belongs_to_user(&xml, user_sid, request_path)
}

fn task_xml_belongs_to_user(xml: &str, user_sid: &str, request_path: &str) -> bool {
    let descriptor_matches = xml
        .split_once("<SecurityDescriptor>")
        .and_then(|(_, rest)| rest.split_once("</SecurityDescriptor>"))
        .map(|(descriptor, _)| descriptor.contains(&format!(";;;{user_sid})")));
    match descriptor_matches {
        Some(matches) => matches,
        None => task_xml_arguments_match(&xml, request_path),
    }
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

pub fn install_scaling_restore_task(expected_user: &str) -> Result<()> {
    use crate::win_acl::SecurityDescriptor;
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::{FILE_ALL_ACCESS, FILE_ATTRIBUTE_REPARSE_POINT};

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
    if std::fs::symlink_metadata(&helper)
        .map(|metadata| {
            metadata.file_type().is_symlink()
                || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        })
        .unwrap_or(false)
    {
        bail!("refusing to replace scaling helper through a reparse point");
    }
    if helper.exists() && SecurityDescriptor::verify_admins_or_system_owner(&helper).is_err() {
        std::fs::remove_file(&helper)?;
    }
    if !helper.exists() {
        let source = std::env::current_exe()?;
        std::fs::copy(&source, &helper).map_err(|e| {
            anyhow!(
                "could not install protected scaling helper at {}: {e}",
                helper.display()
            )
        })?;
        SecurityDescriptor::set_admins_owner(&helper)?;
    }
    SecurityDescriptor::enforce_admins_and_system_dir(&helper, FILE_ALL_ACCESS.0)?;

    let exe = helper
        .to_str()
        .ok_or_else(|| anyhow!("scaling helper path is not valid UTF-8"))?;
    if exe.contains(['"', '\r', '\n', '\0']) {
        bail!("scaling helper path contains unsafe characters");
    }
    let user_sid = SecurityDescriptor::current_user_sid_string()?;
    let request_path = crate::config::dir()?.join("nvapi-scaling-task-request.json");
    let request_path = request_path
        .to_str()
        .ok_or_else(|| anyhow!("scaling helper request path is not valid UTF-8"))?;
    if request_path.contains(['"', '\r', '\n', '\0']) {
        bail!("scaling helper request path contains unsafe characters");
    }
    let task_exists = run_schtasks(&["/Query", "/TN", SCALING_RESTORE_TASK])
        .is_ok_and(|output| output.status.success());
    if task_exists
        && !scaling_task_belongs_to_user(SCALING_RESTORE_TASK, &user_sid, request_path)
    {
        bail!(
            "automatic scaling recovery is already set up for another Windows account; refusing to replace its machine-wide task"
        );
    }
    create_scaling_result_dir()?;
    let xml = scaling_restore_task_xml(exe, &user_sid, request_path);
    let utf16_bytes: Vec<u8> = std::iter::once(0xFEFFu16)
        .chain(xml.encode_utf16())
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let xml_path = write_elevated_task_xml(&utf16_bytes)?;
    let xml_str = xml_path.to_string_lossy().into_owned();
    let mut create_args = vec![
        "/Create",
        "/TN",
        SCALING_RESTORE_TASK,
        "/XML",
        &xml_str,
        "/RU",
        "SYSTEM",
    ];
    if task_exists {
        create_args.push("/F");
    }
    let output = run_schtasks(&create_args);
    let _ = std::fs::remove_file(&xml_path);
    let output = output?;
    if !output.status.success() {
        bail!(
            "could not register automatic scaling recovery task: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let protocol_path = scaling_restore_task_protocol_path()?;
    crate::config::write_atomic(&protocol_path, SCALING_RESTORE_TASK_PROTOCOL.as_bytes())?;
    Ok(())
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

pub fn run_scaling_helper_task(request: &[u8]) -> Result<String> {
    if !scaling_restore_task_installed() {
        bail!("one-time administrator setup for automatic scaling recovery is required");
    }
    let request_value: serde_json::Value = serde_json::from_slice(request)
        .map_err(|e| anyhow!("invalid scaling helper request: {e}"))?;
    let request_id = request_value
        .get("request_id")
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| anyhow!("scaling helper request has no request ID"))?;
    let result_path = scaling_restore_task_result_path()?;
    let request_path = scaling_restore_task_request_path()?;
    match std::fs::remove_file(&request_path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => bail!("could not clear a previous scaling helper request: {e}"),
    }
    crate::config::write_atomic(&request_path, request)?;
    let output = run_schtasks(&["/Run", "/TN", SCALING_RESTORE_TASK])?;
    if !output.status.success() {
        bail!(
            "could not start automatic scaling recovery task: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        match std::fs::read_to_string(&result_path) {
            Ok(result) => {
                let result_value: serde_json::Value = serde_json::from_str(&result)
                    .map_err(|e| anyhow!("invalid scaling helper result: {e}"))?;
                if result_value
                    .get("request_id")
                    .and_then(serde_json::Value::as_str)
                    == Some(request_id)
                {
                    match std::fs::remove_file(&request_path) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => {
                            bail!("could not clear the completed scaling helper request: {e}")
                        }
                    }
                    return Ok(result);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => bail!("could not read scaling recovery result: {e}"),
        }
        if std::time::Instant::now() >= deadline {
            bail!("timed out waiting for automatic scaling recovery task");
        }
        thread::sleep(Duration::from_millis(200));
    }
}

pub(crate) fn scaling_restore_task_result_path() -> Result<std::path::PathBuf> {
    Ok(scaling_result_dir_path()?.join("result.json"))
}

pub(crate) fn scaling_restore_task_request_path() -> Result<std::path::PathBuf> {
    Ok(crate::config::dir()?.join("nvapi-scaling-task-request.json"))
}

pub(crate) fn scaling_restore_task_pending_path() -> Result<std::path::PathBuf> {
    Ok(scaling_result_dir_path()?.join("restart-pending"))
}

fn scaling_restore_task_protocol_path() -> Result<std::path::PathBuf> {
    Ok(crate::config::dir()?.join("nvapi-scaling-task-protocol.txt"))
}

fn task_query_state() -> Result<bool> {
    let out = run_quiet("schtasks", &["/Query", "/TN", TASK])?;
    if out.status.success() {
        return Ok(true);
    }
    let stderr = String::from_utf8_lossy(&out.stderr).to_ascii_lowercase();
    if stderr.contains("access is denied") {
        bail!(
            "cannot remove the administrator startup task without elevation - restart as administrator and untick again"
        );
    }
    Ok(false)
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
        if is_elevated() {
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
            let o = run_quiet(
                "schtasks",
                &["/Create", "/TN", TASK, "/XML", &xml_str, "/F"],
            );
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
        let task_gone = !had_task || ok("schtasks", &["/Delete", "/TN", TASK, "/F"]);
        if !task_gone {
            bail!(
                "could not remove the scheduled task - restart as administrator and untick again"
            );
        }
        remove_run_entry()?;
        Ok("start with Windows disabled".into())
    }
}

pub fn process_full_path(pid: u32) -> Option<String> {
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
            let full = String::from_utf16_lossy(&stack[..len as usize])
                .trim()
                .to_ascii_lowercase();
            return (!full.is_empty()).then_some(full);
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
        let full = String::from_utf16_lossy(&buf[..big_len as usize])
            .trim()
            .to_ascii_lowercase();
        (!full.is_empty()).then_some(full)
    }
}

pub fn process_exe_name(pid: u32) -> Option<String> {
    let full = process_full_path(pid)?;
    let name = full.rsplit(['\\', '/']).next().unwrap_or(&full);
    (!name.is_empty()).then(|| name.to_string())
}

pub fn open_folder(path: &std::path::Path) -> Result<()> {
    let path_str = path
        .to_str()
        .ok_or_else(|| anyhow!("folder path is not valid UTF-8"))?;
    spawn_de_elevated("explorer.exe", &[path_str], None, None)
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
    use super::*;

    #[test]
    fn scaling_restore_task_is_manual_and_uses_only_the_protected_helper() {
        let xml = scaling_restore_task_xml(
            r"C:\ProgramData\sim-display\sim-display-scaling-helper.exe",
            "S-1-5-21-1-2-3-1000",
            r"C:\Users\Display User\AppData\Roaming\sim-display\nvapi-scaling-task-request.json",
        );
        assert!(xml.contains("<Triggers/>"));
        assert!(xml.contains("<UserId>S-1-5-18</UserId>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(!xml.contains("<LogonType>"));
        assert!(xml.contains(r#"--nvidia-scaling-helper &quot;C:\Users\Display User\AppData\Roaming\sim-display\nvapi-scaling-task-request.json&quot;"#));
        assert!(xml.contains("O:BAG:SYD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGX;;;S-1-5-21-1-2-3-1000)"));
        assert!(!xml.contains("GW;;;S-1-5-21-1-2-3-1000"));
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
            "<Task><SecurityDescriptor>O:BAG:SYD:P(A;;GRGX;;;S-1-5-21-1)</SecurityDescriptor><Command>{}</Command><Arguments>{arguments}</Arguments></Task>",
            xml_escape(expected),
        );
        assert!(task_xml_command_matches(&xml, expected));
        assert!(!task_xml_command_matches(&xml, r"C:\Temp\helper.exe"));
        assert!(task_xml_arguments_match(&xml, request_path));
        assert!(!task_xml_arguments_match(&xml, r"C:\Temp\request.json"));
        assert!(task_xml_belongs_to_user(&xml, "S-1-5-21-1", "unused"));
        assert!(!task_xml_belongs_to_user(&xml, "S-1-5-21-2", "unused"));
        assert!(!task_xml_belongs_to_user(&xml, "S-1-5-21-10", "unused"));
    }
}
