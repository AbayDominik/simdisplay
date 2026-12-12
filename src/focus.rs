//! Foreground-window helpers: who has focus, and is it a fullscreen window?
use crate::display::from_wide;
use std::mem::size_of;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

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

/// If the window has no title bar and covers a whole monitor (borderless or exclusive
/// fullscreen), returns that monitor's GDI name (\\.\DISPLAYn).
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
        const SHELL_CLASSES: &[&[u16]] = &[
            &[80, 114, 111, 103, 109, 97, 110], // Progman
            &[87, 111, 114, 107, 101, 114, 87], // WorkerW
            &[83, 104, 101, 108, 108, 95, 84, 114, 97, 121, 87, 110, 100], // Shell_TrayWnd
            &[
                83, 104, 101, 108, 108, 95, 83, 101, 99, 111, 110, 100, 97, 114, 121, 84, 114, 97,
                121, 87, 110, 100,
            ], // Shell_SecondaryTrayWnd
        ];
        let mut cls = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut cls).max(0) as usize;
        let class_utf16 = &cls[..n];
        if SHELL_CLASSES.contains(&class_utf16) {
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
        let m = mi.monitorInfo.rcMonitor;
        if r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom {
            Some(from_wide(&mi.szDevice))
        } else {
            None
        }
    }
}
