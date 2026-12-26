//! Foreground-window helpers: who has focus, and is it a fullscreen window?
use crate::display::from_wide;
use std::mem::size_of;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const SHADOW_TOLERANCE: i32 = 16;

fn rect_covers_single_monitor(win: RECT, mon: RECT) -> bool {
    if win.left > mon.left || win.top > mon.top || win.right < mon.right || win.bottom < mon.bottom
    {
        return false;
    }
    let win_w = win.right.saturating_sub(win.left);
    let win_h = win.bottom.saturating_sub(win.top);
    let mon_w = mon.right.saturating_sub(mon.left);
    let mon_h = mon.bottom.saturating_sub(mon.top);
    win_w <= mon_w + SHADOW_TOLERANCE && win_h <= mon_h + SHADOW_TOLERANCE
}

/// True for floating overlays / HUDs that should not trigger alt-tab layout restores.
pub fn is_overlay_window(hwnd: HWND) -> bool {
    unsafe {
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if ex_style & WS_EX_NOACTIVATE.0 != 0 {
            return true;
        }
        (ex_style & WS_EX_TOOLWINDOW.0 != 0) && (ex_style & WS_EX_APPWINDOW.0 == 0)
    }
}

/// (window, process id) of the foreground window; None while Windows is switching (alt-tab, UAC...).
pub fn foreground() -> Option<(HWND, u32)> {
    unsafe {
        let h = GetForegroundWindow();
        if h.0.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == 0 {
            None
        } else {
            Some((h, pid))
        }
    }
}

fn is_shell_or_overlay(hwnd: HWND) -> bool {
    const SHELL_CLASSES: &[PCWSTR] = &[
        w!("Progman"),
        w!("WorkerW"),
        w!("Shell_TrayWnd"),
        w!("Shell_SecondaryTrayWnd"),
        w!("Windows.UI.Core.CoreWindow"),
        w!("ApplicationManager_DesktopShellWindow"),
    ];
    unsafe {
        let mut cls = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut cls).max(0) as usize;
        let class_utf16 = &cls[..n];
        SHELL_CLASSES.iter().any(|c| c.as_wide() == class_utf16) || is_overlay_window(hwnd)
    }
}

/// Returns the GDI name (`\\.\DISPLAYn`) of the monitor containing a visible, non-minimized,
/// non-shell, non-overlay window.
pub fn monitor_for_window(hwnd: HWND) -> Option<String> {
    unsafe {
        if IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        if is_shell_or_overlay(hwnd) {
            return None;
        }
        let hm = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFOEXW = std::mem::zeroed();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(hm, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool() {
            return None;
        }
        Some(from_wide(&mi.szDevice))
    }
}

/// If the window has no title bar and covers a single whole monitor (borderless or exclusive
/// fullscreen), returns that monitor's GDI name (\\.\DISPLAYn). Windows spanning multiple
/// monitors return None so triple-screen games are not isolated to a single monitor.
pub fn fullscreen_monitor(hwnd: HWND) -> Option<String> {
    unsafe {
        if IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        // normal (maximized) windows have a title bar; games don't
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        if style & WS_CAPTION.0 == WS_CAPTION.0 {
            return None;
        }
        if is_shell_or_overlay(hwnd) {
            return None;
        }
        let mut r = RECT::default();
        GetWindowRect(hwnd, &mut r).ok()?;
        let hm = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFOEXW = std::mem::zeroed();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(hm, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool() {
            return None;
        }
        if rect_covers_single_monitor(r, mi.monitorInfo.rcMonitor) {
            Some(from_wide(&mi.szDevice))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::rect_covers_single_monitor;
    use windows::Win32::Foundation::RECT;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn single_monitor_borderless_with_dwm_shadow_matches() {
        let mon = rect(0, 0, 2560, 1440);
        let win = rect(-7, 0, 2567, 1447);
        assert!(rect_covers_single_monitor(win, mon));
    }

    #[test]
    fn triple_screen_spanned_window_is_ignored() {
        let center = rect(0, 0, 1920, 1080);
        let spanned = rect(-1920, 0, 3840, 1080);
        assert!(!rect_covers_single_monitor(spanned, center));
    }
}
