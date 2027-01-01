pub use crate::config::SavedWindow;
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_BINARY,
    REG_VALUE_TYPE,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetClassNameW, GetForegroundWindow, GetWindowLongPtrW,
    GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
    SetForegroundWindow, SetWindowPlacement, GWL_EXSTYLE, GWL_STYLE, SW_SHOWMAXIMIZED,
    SW_SHOWMINIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, WINDOWPLACEMENT,
    WINDOWPLACEMENT_FLAGS, WS_CHILD, WS_EX_TOOLWINDOW,
};

fn window_class_name_buf(hwnd: HWND, buf: &mut [u16; 128]) -> &[u16] {
    let n = unsafe { GetClassNameW(hwnd, buf) };
    if n <= 0 {
        return &[];
    }
    &buf[..n as usize]
}

fn eq_ascii_utf16(buf: &[u16], ascii: &str) -> bool {
    buf.len() == ascii.len()
        && buf
            .iter()
            .zip(ascii.bytes())
            .all(|(&unit, byte)| unit == u16::from(byte))
}

fn is_shell_window_class_utf16(class_name: &[u16]) -> bool {
    eq_ascii_utf16(class_name, "Shell_TrayWnd")
        || eq_ascii_utf16(class_name, "Shell_SecondaryTrayWnd")
        || eq_ascii_utf16(class_name, "Progman")
        || eq_ascii_utf16(class_name, "WorkerW")
}

fn is_shell_window_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW"
    )
}

pub fn capture_all() -> Vec<SavedWindow> {
    capture_all_excluding(None)
}

pub fn capture_all_excluding(exclude_pid: Option<u32>) -> Vec<SavedWindow> {
    let mut list = Vec::new();
    let self_pid = unsafe { GetCurrentProcessId() };
    let mut ctx = (self_pid, exclude_pid, &mut list);
    unsafe {
        let _ = EnumWindows(
            Some(enum_cb),
            LPARAM(&mut ctx as *mut (u32, Option<u32>, &mut Vec<SavedWindow>) as isize),
        );
    }
    list
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let (self_pid, exclude_pid, list) =
        &mut *(lparam.0 as *mut (u32, Option<u32>, &mut Vec<SavedWindow>));
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
    if style & WS_CHILD.0 != 0 {
        return BOOL(1);
    }
    let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
    if ex_style & WS_EX_TOOLWINDOW.0 != 0 {
        return BOOL(1);
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 || pid == *self_pid || *exclude_pid == Some(pid) {
        return BOOL(1);
    }
    let mut class_buf = [0u16; 128];
    let class_utf16 = window_class_name_buf(hwnd, &mut class_buf);
    if is_shell_window_class_utf16(class_utf16) {
        return BOOL(1);
    }
    let mut wp = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    if GetWindowPlacement(hwnd, &mut wp).is_ok() {
        let r = wp.rcNormalPosition;
        if r.right > r.left && r.bottom > r.top {
            list.push(SavedWindow {
                hwnd: hwnd.0 as isize,
                pid,
                class_name: String::from_utf16_lossy(class_utf16),
                flags: wp.flags.0,
                show_cmd: wp.showCmd,
                normal_rect: [r.left, r.top, r.right, r.bottom],
                min_pos: [wp.ptMinPosition.x, wp.ptMinPosition.y],
                max_pos: [wp.ptMaxPosition.x, wp.ptMaxPosition.y],
            });
        }
    }
    BOOL(1)
}

fn normalize_show_cmd(cmd: u32) -> u32 {
    if cmd == SW_SHOWMINNOACTIVE.0 as u32 {
        SW_SHOWMINIMIZED.0 as u32
    } else if cmd == SW_SHOWNOACTIVATE.0 as u32 {
        SW_SHOWNORMAL.0 as u32
    } else {
        cmd
    }
}

fn target_show_cmd(saved_show: u32) -> u32 {
    if saved_show == SW_SHOWMAXIMIZED.0 as u32 {
        SW_SHOWMAXIMIZED.0 as u32
    } else if saved_show == SW_SHOWMINIMIZED.0 as u32 || saved_show == SW_SHOWMINNOACTIVE.0 as u32 {
        SW_SHOWMINNOACTIVE.0 as u32
    } else {
        SW_SHOWNOACTIVATE.0 as u32
    }
}

fn placement_matches_saved(
    cur_show: u32,
    cur_flags: u32,
    cur_normal: [i32; 4],
    cur_min: [i32; 2],
    cur_max: [i32; 2],
    item: &SavedWindow,
    target_show: u32,
) -> bool {
    normalize_show_cmd(cur_show) == normalize_show_cmd(target_show)
        && (cur_flags & 2) == (item.flags & 2)
        && cur_normal == item.normal_rect
        && cur_min == item.min_pos
        && cur_max == item.max_pos
}

pub fn restore_all(saved: &[SavedWindow]) -> usize {
    let prev_fg = unsafe { GetForegroundWindow() };
    let mut touched_maximized = false;
    let mut restored = 0usize;
    for item in saved {
        if is_shell_window_class(&item.class_name) {
            continue;
        }
        let hwnd = HWND(item.hwnd as *mut std::ffi::c_void);
        unsafe {
            if !IsWindow(Some(hwnd)).as_bool() || !IsWindowVisible(hwnd).as_bool() {
                continue;
            }
            if item.pid != 0 {
                let mut cur_pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut cur_pid));
                if cur_pid != item.pid {
                    continue;
                }
            }
            if !item.class_name.is_empty() {
                let mut class_buf = [0u16; 128];
                let class_utf16 = window_class_name_buf(hwnd, &mut class_buf);
                if !class_utf16
                    .iter()
                    .copied()
                    .eq(item.class_name.encode_utf16())
                {
                    continue;
                }
            }
            let mut wp = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            if GetWindowPlacement(hwnd, &mut wp).is_err() {
                continue;
            }
            let cur_normal = [
                wp.rcNormalPosition.left,
                wp.rcNormalPosition.top,
                wp.rcNormalPosition.right,
                wp.rcNormalPosition.bottom,
            ];
            let cur_min = [wp.ptMinPosition.x, wp.ptMinPosition.y];
            let cur_max = [wp.ptMaxPosition.x, wp.ptMaxPosition.y];
            let target_show = target_show_cmd(item.show_cmd);
            if placement_matches_saved(
                wp.showCmd,
                wp.flags.0,
                cur_normal,
                cur_min,
                cur_max,
                item,
                target_show,
            ) {
                continue;
            }
            // Preserve WPF_RESTORETOMAXIMIZED (2) and set WPF_ASYNCWINDOWPLACEMENT (4)
            // so a hung window cannot stall restoring the rest of the desktop.
            wp.flags = WINDOWPLACEMENT_FLAGS((item.flags & 2) | 4);
            wp.rcNormalPosition = RECT {
                left: item.normal_rect[0],
                top: item.normal_rect[1],
                right: item.normal_rect[2],
                bottom: item.normal_rect[3],
            };
            wp.ptMinPosition.x = item.min_pos[0];
            wp.ptMinPosition.y = item.min_pos[1];
            wp.ptMaxPosition.x = item.max_pos[0];
            wp.ptMaxPosition.y = item.max_pos[1];
            // Win32 ignores cross-monitor moves when SetWindowPlacement is called with
            // SW_SHOWMAXIMIZED on a window that is already maximized on a different monitor.
            // Un-maximize without activating first, then re-maximize on the target monitor.
            if target_show == SW_SHOWMAXIMIZED.0 as u32 {
                touched_maximized = true;
                wp.showCmd = SW_SHOWNOACTIVATE.0 as u32;
                let _ = SetWindowPlacement(hwnd, &wp);
            }
            wp.showCmd = target_show;
            if SetWindowPlacement(hwnd, &wp).is_ok() {
                restored += 1;
            }
        }
    }
    if touched_maximized && !prev_fg.0.is_null() {
        unsafe {
            if IsWindow(Some(prev_fg)).as_bool() && GetForegroundWindow() != prev_fg {
                let _ = SetForegroundWindow(prev_fg);
            }
        }
    }
    restored
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskbarEdgeMismatch {
    pub configured: u8,
    pub actual: u8,
    pub taskbar: [i32; 4],
    pub monitor: [i32; 4],
}

pub fn taskbar_edge_name(edge: u8) -> &'static str {
    match edge {
        0 => "left",
        1 => "top",
        2 => "right",
        3 => "bottom",
        _ => "unknown",
    }
}

fn detect_taskbar_edge(tb: [i32; 4], mon: [i32; 4]) -> Option<u8> {
    let mon_w = (i64::from(mon[2]) - i64::from(mon[0])).max(0);
    let mon_h = (i64::from(mon[3]) - i64::from(mon[1])).max(0);
    let tb_w = (i64::from(tb[2]) - i64::from(tb[0])).max(0);
    let tb_h = (i64::from(tb[3]) - i64::from(tb[1])).max(0);
    if mon_w == 0 || mon_h == 0 || tb_w == 0 || tb_h == 0 {
        return None;
    }
    if tb_h <= tb_w {
        if tb_w * 10 < mon_w * 9 {
            return None;
        }
        if (i64::from(tb[1]) - i64::from(mon[1])).abs() <= 8
            && (i64::from(mon[3]) - i64::from(tb[3])).abs() > 24
        {
            return Some(1); // top
        }
        if (i64::from(mon[3]) - i64::from(tb[3])).abs() <= 8
            && (i64::from(tb[1]) - i64::from(mon[1])).abs() > 24
        {
            return Some(3); // bottom
        }
    } else {
        if tb_h * 10 < mon_h * 9 {
            return None;
        }
        if (i64::from(tb[0]) - i64::from(mon[0])).abs() <= 8
            && (i64::from(mon[2]) - i64::from(tb[2])).abs() > 24
        {
            return Some(0); // left
        }
        if (i64::from(mon[2]) - i64::from(tb[2])).abs() <= 8
            && (i64::from(tb[0]) - i64::from(mon[0])).abs() > 24
        {
            return Some(2); // right
        }
    }
    None
}

fn configured_taskbar_edge() -> Option<u8> {
    let mut hkey = HKEY::default();
    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StuckRects3"),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return None;
        }
    }
    let mut typ = REG_VALUE_TYPE(0);
    let mut buf = [0u8; 64];
    let mut len = buf.len() as u32;
    let res = unsafe {
        RegQueryValueExW(
            hkey,
            w!("Settings"),
            None,
            Some(&mut typ),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if res.is_err() || typ != REG_BINARY || len < 16 {
        return None;
    }
    let edge = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]);
    u8::try_from(edge).ok().filter(|&e| e <= 3)
}

/// Returns mismatch details when the visible primary taskbar (`Shell_TrayWnd`) is
/// docked on a different monitor edge than `StuckRects3\Settings[12..16]`.
pub fn primary_taskbar_edge_mismatch() -> Option<TaskbarEdgeMismatch> {
    let configured = configured_taskbar_edge()?;
    let hwnd = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.ok()?;
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return None;
    }
    let mut tb = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut tb) }.ok()?;
    if tb.left >= tb.right || tb.top >= tb.bottom {
        return None;
    }
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        return None;
    }
    let taskbar = [tb.left, tb.top, tb.right, tb.bottom];
    let monitor = [
        mi.rcMonitor.left,
        mi.rcMonitor.top,
        mi.rcMonitor.right,
        mi.rcMonitor.bottom,
    ];
    let actual = detect_taskbar_edge(taskbar, monitor)?;
    (actual != configured).then_some(TaskbarEdgeMismatch {
        configured,
        actual,
        taskbar,
        monitor,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        detect_taskbar_edge, is_shell_window_class, placement_matches_saved, target_show_cmd,
    };
    use crate::config::SavedWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SW_SHOWNORMAL,
    };

    #[test]
    fn shell_windows_are_not_repositioned_as_application_windows() {
        for class_name in [
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "Progman",
            "WorkerW",
        ] {
            assert!(is_shell_window_class(class_name));
        }
        assert!(!is_shell_window_class("ApplicationFrameWindow"));
    }

    #[test]
    fn detects_horizontal_and_auto_hidden_taskbar_edges() {
        let mon = [0, 0, 2560, 1440];
        assert_eq!(detect_taskbar_edge([0, 0, 2560, 48], mon), Some(1));
        assert_eq!(detect_taskbar_edge([0, 1392, 2560, 1440], mon), Some(3));
        assert_eq!(detect_taskbar_edge([0, 1438, 2560, 1440], mon), Some(3));
        assert_eq!(detect_taskbar_edge([0, 0, 48, 1440], mon), Some(0));
        assert_eq!(detect_taskbar_edge([2512, 0, 2560, 1440], mon), Some(2));
        assert_eq!(detect_taskbar_edge([0, 0, 800, 48], mon), None);
        assert_eq!(detect_taskbar_edge([100, 100, 500, 500], mon), None);
    }

    #[test]
    fn target_show_cmd_uses_non_activating_states() {
        assert_eq!(
            target_show_cmd(SW_SHOWNORMAL.0 as u32),
            SW_SHOWNOACTIVATE.0 as u32
        );
        assert_eq!(
            target_show_cmd(SW_SHOWMINIMIZED.0 as u32),
            SW_SHOWMINNOACTIVE.0 as u32
        );
        assert_eq!(
            target_show_cmd(SW_SHOWMAXIMIZED.0 as u32),
            SW_SHOWMAXIMIZED.0 as u32
        );
    }

    #[test]
    fn placement_matches_saved_skips_unchanged_windows() {
        let item = SavedWindow {
            hwnd: 1,
            pid: 42,
            class_name: "Chrome_WidgetWin_1".into(),
            flags: 2,
            show_cmd: SW_SHOWNORMAL.0 as u32,
            normal_rect: [10, 20, 1010, 720],
            min_pos: [-1, -1],
            max_pos: [-1, -1],
        };
        let target = target_show_cmd(item.show_cmd);
        assert!(placement_matches_saved(
            SW_SHOWNORMAL.0 as u32,
            2,
            item.normal_rect,
            item.min_pos,
            item.max_pos,
            &item,
            target,
        ));
        assert!(!placement_matches_saved(
            SW_SHOWNORMAL.0 as u32,
            0,
            item.normal_rect,
            item.min_pos,
            item.max_pos,
            &item,
            target,
        ));
        assert!(!placement_matches_saved(
            SW_SHOWMINIMIZED.0 as u32,
            2,
            item.normal_rect,
            item.min_pos,
            item.max_pos,
            &item,
            target,
        ));
        assert!(!placement_matches_saved(
            SW_SHOWNORMAL.0 as u32,
            2,
            [0, 0, 800, 600],
            item.min_pos,
            item.max_pos,
            &item,
            target,
        ));
    }
}
