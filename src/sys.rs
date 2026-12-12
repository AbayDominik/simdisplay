//! Small Windows helpers: elevation, ShellExecute, single instance, startup entry, own window.
use anyhow::{anyhow, bail, Result};
use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::process::{Command, Output};
use std::{thread, time::Duration};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, BOOL, ERROR_ALREADY_EXISTS, FALSE, HANDLE, HWND, LPARAM, TRUE,
    WPARAM,
};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WINDOW_TITLE: &str = "Sim Display";
const TASK: &str = "SimDisplay";
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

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
            HWND::default(),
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

/// Open an exe / shortcut / URL like double-clicking it.
pub fn shell_open(target: &str) -> Result<()> {
    let t = target.trim().trim_matches('"');
    let path = std::path::Path::new(t);
    let dir = if path.is_file() {
        path.parent().and_then(|p| p.to_str())
    } else {
        None
    };
    shell_execute("open", t, None, dir)
}

/// Relaunch this exe with a UAC prompt. The caller should exit when this returns Ok.
pub fn restart_as_admin() -> Result<()> {
    let exe = std::env::current_exe()?;
    let exe = exe.to_str().ok_or_else(|| anyhow!("bad exe path"))?;
    shell_execute("runas", exe, Some("--elevated"), None)
        .map_err(|e| anyhow!("{e} (UAC cancelled?)"))
}

/// Returns true if we are the only instance. With `wait`, retry for a few seconds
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

struct Find {
    pid: u32,
    title: Vec<u16>,
    found: Option<HWND>,
}

unsafe extern "system" fn find_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let f = &mut *(lparam.0 as *mut Find);
    let mut wp = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut wp));
    if wp != f.pid {
        return TRUE;
    }
    let mut buf = [0u16; 64];
    let n = GetWindowTextW(hwnd, &mut buf);
    if n > 0 && buf[..n as usize] == f.title[..] {
        f.found = Some(hwnd);
        return FALSE;
    }
    TRUE
}

fn find_own_window() -> Option<HWND> {
    let mut f = Find {
        pid: std::process::id(),
        title: WINDOW_TITLE.encode_utf16().collect(),
        found: None,
    };
    unsafe {
        let _ = EnumWindows(Some(find_cb), LPARAM(&mut f as *mut Find as isize));
    }
    f.found
}

pub fn has_main_window() -> bool {
    find_own_window().is_some()
}

pub fn main_window_visible() -> bool {
    find_own_window().is_some_and(|window| unsafe {
        IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool()
    })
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
                tray_hwnd,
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
                tray_hwnd,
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

pub fn idle_message_loop() -> ! {
    if let Some(h) = find_own_window() {
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
            let _ = DestroyWindow(h);
        }
    }
    let _ = trim_working_set();
    let mut msg = MSG::default();
    loop {
        let res = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if res.0 <= 0 {
            std::process::exit(0);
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

fn ok(cmd: &str, args: &[&str]) -> bool {
    run_quiet(cmd, args)
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn run_key_has_task(output: &str) -> bool {
    output.lines().any(|line| {
        line.split_whitespace()
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case(TASK))
    })
}

fn remove_run_entry() -> Result<()> {
    let query = run_quiet("reg", &["query", RUN_KEY])?;
    if !query.status.success() {
        bail!(
            "reg query failed: {}",
            String::from_utf8_lossy(&query.stderr).trim()
        );
    }
    if !run_key_has_task(&String::from_utf8_lossy(&query.stdout)) {
        return Ok(());
    }
    let output = run_quiet("reg", &["delete", RUN_KEY, "/v", TASK, "/f"])?;
    if !output.status.success() {
        bail!(
            "reg delete failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

pub fn startup_enabled() -> bool {
    ok("schtasks", &["/Query", "/TN", TASK]) || ok("reg", &["query", RUN_KEY, "/v", TASK])
}

/// Elevated: scheduled task with highest privileges (starts as admin without a UAC prompt).
/// Not elevated: normal per-user Run entry.
pub fn set_startup(enable: bool) -> Result<String> {
    let exe = std::env::current_exe()?.display().to_string();
    let cmdline = format!("\"{exe}\" --tray");
    if enable {
        if is_elevated() {
            let o = run_quiet(
                "schtasks",
                &[
                    "/Create", "/TN", TASK, "/TR", &cmdline, "/SC", "ONLOGON", "/RL", "HIGHEST",
                    "/F",
                ],
            )?;
            if !o.status.success() {
                bail!(
                    "schtasks failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                );
            }
            remove_run_entry()?;
            Ok("will start with Windows as administrator (no UAC prompt)".into())
        } else {
            let o = run_quiet(
                "reg",
                &[
                    "add", RUN_KEY, "/v", TASK, "/t", "REG_SZ", "/d", &cmdline, "/f",
                ],
            )?;
            if !o.status.success() {
                bail!(
                    "reg add failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                );
            }
            Ok("will start with Windows (normal user; restart as admin and re-tick for admin start)".into())
        }
    } else {
        let had_task = ok("schtasks", &["/Query", "/TN", TASK]);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_key_parser_matches_only_the_exact_value_name() {
        assert!(run_key_has_task(
            "HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\n    SimDisplay    REG_SZ    \"C:\\\\Sim Display.exe\" --tray\n"
        ));
        assert!(!run_key_has_task(
            "HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\n    SimDisplayBackup    REG_SZ    \"C:\\\\backup.exe\"\n"
        ));
    }
}

#[cfg(windows)]
pub fn process_exe_name(pid: u32) -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return None;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, BOOL(0), pid).ok()?;
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let res = QueryFullProcessImageNameW(
            h,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(h);
        res.ok()?;
        if len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        std::path::Path::new(&full)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.to_ascii_lowercase())
    }
}
