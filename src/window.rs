//! The "Resize Raccoon" part: find a game's window, strip the borders, move/resize it.
use crate::config::WindowRule;
use crate::{display, layout};
use anyhow::{bail, Context, Result};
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

/// Bounding box of all monitors, as (x, y, w, h).
fn span_all() -> Result<(i32, i32, i32, i32)> {
    layout::bounding_box(&display::capture()?).context("no monitors")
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
        if rule.borderless {
            let st = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let strip = (WS_CAPTION.0
                | WS_THICKFRAME.0
                | WS_MINIMIZEBOX.0
                | WS_MAXIMIZEBOX.0
                | WS_SYSMENU.0) as isize;
            let style = st & !strip;
            SetWindowLongPtrW(hwnd, GWL_STYLE, style);
            if GetWindowLongPtrW(hwnd, GWL_STYLE) != style {
                SetWindowLongPtrW(hwnd, GWL_STYLE, st);
                bail!("could not remove the game window border");
            }
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let exs = (WS_EX_DLGMODALFRAME.0
                | WS_EX_CLIENTEDGE.0
                | WS_EX_STATICEDGE.0
                | WS_EX_WINDOWEDGE.0) as isize;
            let ex_style = ex & !exs;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style);
            if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) != ex_style {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
                SetWindowLongPtrW(hwnd, GWL_STYLE, st);
                bail!("could not remove the game window frame");
            }
        }
        let _ = ShowWindow(hwnd, SW_RESTORE);
        SetWindowPos(
            hwnd,
            HWND::default(),
            x,
            y,
            w,
            h,
            SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
        .context("SetWindowPos failed (if the game runs as admin, run this app as admin too)")?;
    }
    Ok(true)
}
