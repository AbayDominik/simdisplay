//! Game window selection and resizing helpers.
use crate::config::WindowRule;
use crate::{display, layout};
use anyhow::{bail, Context, Result};
use std::mem::size_of;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, TRUE};
use windows::Win32::UI::WindowsAndMessaging::*;

struct Search {
    pid: u32,
    best: Option<(HWND, i64)>,
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let s = &mut *(lparam.0 as *mut Search);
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
                    if area > 200 * 100 && s.best.is_none_or(|(_, a)| area > a) {
                        s.best = Some((hwnd, area));
                    }
                }
            }
        }
    }
    TRUE
}

pub fn find_main_window(pid: u32) -> Option<HWND> {
    let mut s = Search { pid, best: None };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut s as *mut Search as isize));
    }
    s.best.map(|(h, _)| h)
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

/// Bounding box of all monitors, as (x, y, w, h).
fn span_all() -> Result<(i32, i32, i32, i32)> {
    layout::bounding_box(&display::capture()?).context("no monitors")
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
        HWND::default(),
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
    )
    .context("could not refresh the original game window frame")
}

/// Ok(true) = applied, Ok(false) = window not there yet.
pub fn apply(pid: u32, rule: &WindowRule) -> Result<bool> {
    let Some(hwnd) = find_main_window(pid) else {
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
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        if let Err(position_error) = SetWindowPos(
            hwnd,
            HWND::default(),
            x,
            y,
            w,
            h,
            SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_SHOWWINDOW,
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
