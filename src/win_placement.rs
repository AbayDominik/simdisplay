pub use crate::config::SavedWindow;
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowLongPtrW, GetWindowPlacement, GetWindowThreadProcessId,
    IsWindow, IsWindowVisible, SetWindowPlacement, GWL_EXSTYLE, GWL_STYLE, SW_SHOWMAXIMIZED,
    SW_SHOWMINIMIZED, SW_SHOWNORMAL, WINDOWPLACEMENT, WINDOWPLACEMENT_FLAGS, WS_CHILD,
    WS_EX_TOOLWINDOW,
};

fn window_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    if n <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..n as usize])
}

fn is_shell_window_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW"
    )
}

pub fn capture_all() -> Vec<SavedWindow> {
    let mut list = Vec::new();
    let self_pid = unsafe { GetCurrentProcessId() };
    let mut ctx = (self_pid, &mut list);
    unsafe {
        let _ = EnumWindows(
            Some(enum_cb),
            LPARAM(&mut ctx as *mut (u32, &mut Vec<SavedWindow>) as isize),
        );
    }
    list
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let (self_pid, list) = &mut *(lparam.0 as *mut (u32, &mut Vec<SavedWindow>));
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
    let class_name = window_class_name(hwnd);
    if is_shell_window_class(&class_name) {
        return BOOL(1);
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 || pid == *self_pid {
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
                class_name,
                show_cmd: wp.showCmd,
                normal_rect: [r.left, r.top, r.right, r.bottom],
                min_pos: [wp.ptMinPosition.x, wp.ptMinPosition.y],
                max_pos: [wp.ptMaxPosition.x, wp.ptMaxPosition.y],
            });
        }
    }
    BOOL(1)
}

pub fn restore_all(saved: &[SavedWindow]) -> usize {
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
            if !item.class_name.is_empty() && window_class_name(hwnd) != item.class_name {
                continue;
            }
            let mut wp = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            if GetWindowPlacement(hwnd, &mut wp).is_err() {
                continue;
            }
            wp.flags = WINDOWPLACEMENT_FLAGS(0);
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
            let target_show = if item.show_cmd == SW_SHOWMAXIMIZED.0 as u32 {
                SW_SHOWMAXIMIZED.0 as u32
            } else if item.show_cmd == SW_SHOWMINIMIZED.0 as u32 {
                SW_SHOWMINIMIZED.0 as u32
            } else {
                SW_SHOWNORMAL.0 as u32
            };
            // Win32 ignores cross-monitor moves when SetWindowPlacement is called with
            // SW_SHOWMAXIMIZED on a window that is already maximized on a different monitor.
            // Un-maximize to the saved normal rect first, then re-maximize on the target monitor.
            if target_show == SW_SHOWMAXIMIZED.0 as u32 {
                wp.showCmd = SW_SHOWNORMAL.0 as u32;
                let _ = SetWindowPlacement(hwnd, &wp);
            }
            wp.showCmd = target_show;
            if SetWindowPlacement(hwnd, &wp).is_ok() {
                restored += 1;
            }
        }
    }
    restored
}

#[cfg(test)]
mod tests {
    use super::is_shell_window_class;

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
}
