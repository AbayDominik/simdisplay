//! Game window selection and resizing helpers.
use crate::config::{Rule, WindowRule};
use anyhow::{bail, Context, Result};
use std::mem::size_of;
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::UI::WindowsAndMessaging::*;

struct Search<'a> {
    pid: u32,
    title_filter: Option<&'a str>,
    best_matching: Option<(HWND, i64)>,
    best_any: Option<(HWND, i64)>,
}

fn window_title_matches(hwnd: HWND, needle_lower: &str) -> bool {
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if n <= 0 {
        return false;
    }
    let title = String::from_utf16_lossy(&buf[..n as usize]).to_lowercase();
    title.contains(needle_lower)
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let s = &mut *(lparam.0 as *mut Search<'_>);
    let mut wpid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut wpid));
    if wpid == s.pid && IsWindowVisible(hwnd).as_bool() {
        let unowned = GetWindow(hwnd, GW_OWNER)
            .map(|h| h.0.is_null())
            .unwrap_or(true);
        if unowned {
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_ok() {
                let width = i64::from(r.right) - i64::from(r.left);
                let height = i64::from(r.bottom) - i64::from(r.top);
                if width > 0 && height > 0 {
                    let area = width.saturating_mul(height);
                    if area > 200 * 100 {
                        if s.best_any.is_none_or(|(_, a)| area > a) {
                            s.best_any = Some((hwnd, area));
                        }
                        if let Some(filter) = s.title_filter {
                            if window_title_matches(hwnd, filter)
                                && s.best_matching.is_none_or(|(_, a)| area > a)
                            {
                                s.best_matching = Some((hwnd, area));
                            }
                        }
                    }
                }
            }
        }
    }
    TRUE
}

struct TitleProbe<'a> {
    pid: u32,
    needle_lower: &'a str,
    matched: bool,
}

unsafe extern "system" fn title_probe_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let p = &mut *(lparam.0 as *mut TitleProbe<'_>);
    let mut wpid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut wpid));
    if wpid == p.pid
        && IsWindowVisible(hwnd).as_bool()
        && window_title_matches(hwnd, p.needle_lower)
    {
        p.matched = true;
        return BOOL(0);
    }
    TRUE
}

pub fn process_has_window_title(pid: u32, needle: &str) -> bool {
    let trimmed = needle.trim();
    if trimmed.is_empty() {
        return true;
    }
    let needle_lower = trimmed.to_lowercase();
    let mut probe = TitleProbe {
        pid,
        needle_lower: &needle_lower,
        matched: false,
    };
    unsafe {
        let _ = EnumWindows(
            Some(title_probe_cb),
            LPARAM(&mut probe as *mut TitleProbe<'_> as isize),
        );
    }
    probe.matched
}

pub fn find_main_window_matching(pid: u32, title_filter: Option<&str>) -> Option<HWND> {
    let normalized = title_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let mut s = Search {
        pid,
        title_filter: normalized.as_deref(),
        best_matching: None,
        best_any: None,
    };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut s as *mut Search<'_> as isize));
    }
    if normalized.is_some() {
        s.best_matching.map(|(h, _)| h)
    } else {
        s.best_any.map(|(h, _)| h)
    }
}

pub fn find_main_window(pid: u32) -> Option<HWND> {
    find_main_window_matching(pid, None)
}

pub fn capture_window_rect(pid: u32) -> Option<[i32; 4]> {
    let hwnd = find_main_window(pid)?;
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r).ok()? };
    let w = r.right.checked_sub(r.left)?;
    let h = r.bottom.checked_sub(r.top)?;
    if w <= 0 || h <= 0 {
        return None;
    }
    Some([r.left, r.top, w, h])
}

unsafe extern "system" fn monitor_bounds_cb(
    hmon: HMONITOR,
    _: HDC,
    _: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let bounds = &mut *(lparam.0 as *mut Option<(i64, i64, i64, i64)>);
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(hmon, &mut mi).as_bool() {
        let r = mi.rcMonitor;
        let (l, t, ri, b) = (
            i64::from(r.left),
            i64::from(r.top),
            i64::from(r.right),
            i64::from(r.bottom),
        );
        *bounds = Some(match *bounds {
            Some((x0, y0, x1, y1)) => (x0.min(l), y0.min(t), x1.max(ri), y1.max(b)),
            None => (l, t, ri, b),
        });
    }
    TRUE
}

/// Lightweight GDI bounding box of all active monitors, as (x, y, w, h).
fn span_all() -> Result<(i32, i32, i32, i32)> {
    let mut bounds: Option<(i64, i64, i64, i64)> = None;
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(monitor_bounds_cb),
            LPARAM(&mut bounds as *mut Option<(i64, i64, i64, i64)> as isize),
        );
    }
    let (x0, y0, x1, y1) = bounds.context("no monitors")?;
    Ok((
        i32::try_from(x0).context("monitor left coordinate overflows")?,
        i32::try_from(y0).context("monitor top coordinate overflows")?,
        i32::try_from(x1 - x0).context("monitor span width overflows")?,
        i32::try_from(y1 - y0).context("monitor span height overflows")?,
    ))
}

unsafe fn restore_window_frame(hwnd: HWND, style: isize, ex_style: isize) -> Result<()> {
    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style);
    SetWindowLongPtrW(hwnd, GWL_STYLE, style);
    if GetWindowLongPtrW(hwnd, GWL_STYLE) != style
        || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) != ex_style
    {
        bail!("could not restore the original game window styles");
    }
    SetWindowPos(
        hwnd,
        None,
        0,
        0,
        0,
        0,
        SWP_NOMOVE
            | SWP_NOSIZE
            | SWP_NOZORDER
            | SWP_NOACTIVATE
            | SWP_FRAMECHANGED
            | SWP_ASYNCWINDOWPOS,
    )
    .context("could not refresh the original game window frame")
}

pub fn is_window_positioned(pid: u32, rule: &Rule) -> bool {
    let Some(win_rule) = &rule.window else {
        return true;
    };
    let Some(hwnd) = find_main_window_matching(pid, rule.window_title.as_deref()) else {
        return false;
    };
    let Ok((tx, ty, tw, th)) = (match win_rule.rect {
        Some([x, y, w, h]) => Ok((x, y, w, h)),
        None => span_all(),
    }) else {
        return true;
    };
    let mut r = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut r) }.is_err() {
        return false;
    }
    let w = r.right.saturating_sub(r.left);
    let h = r.bottom.saturating_sub(r.top);
    let rect_ok = (r.left - tx).abs() <= 2
        && (r.top - ty).abs() <= 2
        && (w - tw).abs() <= 2
        && (h - th).abs() <= 2;
    if !rect_ok {
        return false;
    }
    if win_rule.borderless {
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        if style & WS_CAPTION.0 != 0 {
            return false;
        }
    }
    true
}

fn apply_with_title(pid: u32, rule: &WindowRule, title_filter: Option<&str>) -> Result<bool> {
    let Some(hwnd) = find_main_window_matching(pid, title_filter) else {
        return Ok(false);
    };
    let (x, y, w, h) = match rule.rect {
        Some([x, y, w, h]) => (x, y, w, h),
        None => span_all()?,
    };
    if w <= 0 || h <= 0 {
        bail!("window width and height must be greater than zero");
    }
    x.checked_add(w)
        .context("window right edge is outside the coordinate range")?;
    y.checked_add(h)
        .context("window bottom edge is outside the coordinate range")?;
    unsafe {
        let mut original_placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        GetWindowPlacement(hwnd, &mut original_placement)
            .context("could not read the original game window placement")?;
        let original_style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let original_ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        if rule.borderless {
            let strip = (WS_CAPTION.0
                | WS_THICKFRAME.0
                | WS_MINIMIZEBOX.0
                | WS_MAXIMIZEBOX.0
                | WS_SYSMENU.0) as isize;
            let style = original_style & !strip;
            SetWindowLongPtrW(hwnd, GWL_STYLE, style);
            if GetWindowLongPtrW(hwnd, GWL_STYLE) != style {
                if let Err(restore_error) =
                    restore_window_frame(hwnd, original_style, original_ex_style)
                {
                    bail!(
                        "could not remove the game window border; restoring its original frame also failed: {restore_error:#}"
                    );
                }
                bail!("could not remove the game window border");
            }
            let exs = (WS_EX_DLGMODALFRAME.0
                | WS_EX_CLIENTEDGE.0
                | WS_EX_STATICEDGE.0
                | WS_EX_WINDOWEDGE.0) as isize;
            let ex_style = original_ex_style & !exs;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style);
            if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) != ex_style {
                if let Err(restore_error) =
                    restore_window_frame(hwnd, original_style, original_ex_style)
                {
                    bail!(
                        "could not remove the game window frame; restoring its original frame also failed: {restore_error:#}"
                    );
                }
                bail!("could not remove the game window frame");
            }
        }
        if let Err(position_error) = SetWindowPos(
            hwnd,
            None,
            x,
            y,
            w,
            h,
            SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS,
        ) {
            let mut rollback_errors = Vec::new();
            if rule.borderless {
                if let Err(error) = restore_window_frame(hwnd, original_style, original_ex_style) {
                    rollback_errors.push(format!("restoring window styles: {error:#}"));
                }
            }
            if let Err(placement_error) = SetWindowPlacement(hwnd, &original_placement) {
                rollback_errors.push(format!("restoring window placement: {placement_error:#}"));
            }
            if !rollback_errors.is_empty() {
                bail!(
                    "SetWindowPos failed: {position_error:#}; rollback failures: {}",
                    rollback_errors.join("; ")
                );
            }
            return Err(position_error).context(
                "SetWindowPos failed (if the game runs as admin, run this app as admin too)",
            );
        }
    }
    Ok(true)
}

/// Ok(true) = applied, Ok(false) = window not there yet.
pub fn apply(pid: u32, rule: &WindowRule) -> Result<bool> {
    apply_with_title(pid, rule, None)
}

/// Apply a game's window rule, preferring a window whose title matches `rule.window_title`.
pub fn apply_rule(pid: u32, rule: &Rule) -> Result<bool> {
    let Some(win_rule) = &rule.window else {
        return Ok(false);
    };
    apply_with_title(pid, win_rule, rule.window_title.as_deref())
}
