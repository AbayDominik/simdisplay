use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowLongPtrW, GetWindowPlacement, GetWindowThreadProcessId,
    IsWindowVisible, SetWindowPlacement, GWL_EXSTYLE, GWL_STYLE, SW_SHOWMAXIMIZED,
    SW_SHOWMINIMIZED, SW_SHOWNORMAL, WINDOWPLACEMENT, WS_CHILD, WS_EX_TOOLWINDOW,
};

#[derive(Clone, Debug)]
pub struct SavedWindow {
    pub hwnd: isize,
    pub show_cmd: u32,
    pub normal_rect: [i32; 4],
    pub min_pos: [i32; 2],
    pub max_pos: [i32; 2],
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
        let hwnd = HWND(item.hwnd as *mut std::ffi::c_void);
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                continue;
            }
            let mut wp = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            if GetWindowPlacement(hwnd, &mut wp).is_err() {
                continue;
            }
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
            wp.showCmd = if item.show_cmd == SW_SHOWMAXIMIZED.0 as u32 {
                SW_SHOWMAXIMIZED.0 as u32
            } else if item.show_cmd == SW_SHOWMINIMIZED.0 as u32 {
                SW_SHOWMINIMIZED.0 as u32
            } else {
                SW_SHOWNORMAL.0 as u32
            };
            if SetWindowPlacement(hwnd, &wp).is_ok() {
                restored += 1;
            }
        }
    }
    restored
}
