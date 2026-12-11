//! System tray icon (own thread with its own message loop).
use crate::engine::{self, Cmd, SharedRef};
use crate::{config, i18n, sys};
use anyhow::{anyhow, Context, Result};
use std::mem::{size_of, zeroed};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{ptr, thread};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HDC,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, DispatchMessageW, GetCursorPos, MsgWaitForMultipleObjectsEx, PeekMessageW,
    PostMessageW, PostThreadMessageW, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow,
    TrackPopupMenu, TranslateMessage, CS_DBLCLKS, MF_CHECKED, MF_SEPARATOR, MF_STRING,
    MF_UNCHECKED, MSG, MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WM_APP, WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_NULL, WM_RBUTTONUP, WNDCLASSW, WS_EX_TOOLWINDOW,
    WS_POPUP,
};

const TRAY_SYNC_INTERVAL: Duration = Duration::from_secs(10);
const TRAY_CALLBACK_MESSAGE: u32 = WM_APP + 1;
const TRAY_DISPATCH_MESSAGE: u32 = WM_APP + 2;
const TRAY_RESTORE_MESSAGE: u32 = WM_APP + 3;
const ICON_ID: u32 = 1;
const OPEN_ITEM: u32 = 1001;
const WATCH_ITEM: u32 = 1002;
const RESTORE_ITEM: u32 = 1003;
const QUIT_ITEM: u32 = 1004;
const ICON_SIZE: i32 = 32;
static TRAY_THREAD_ID: AtomicU32 = AtomicU32::new(0);
static TASKBAR_CREATED_MESSAGE: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn tray_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let thread_id = TRAY_THREAD_ID.load(Ordering::Relaxed);
    if message == TRAY_CALLBACK_MESSAGE {
        let _ = PostThreadMessageW(thread_id, TRAY_DISPATCH_MESSAGE, wparam, lparam);
        return LRESULT(0);
    }
    let taskbar_created = TASKBAR_CREATED_MESSAGE.load(Ordering::Relaxed);
    if taskbar_created != 0 && message == taskbar_created {
        let _ = PostThreadMessageW(thread_id, TRAY_RESTORE_MESSAGE, WPARAM(0), LPARAM(0));
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}

fn make_icon() -> Result<windows::Win32::UI::WindowsAndMessaging::HICON> {
    let bitmap_info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: ICON_SIZE,
            biHeight: -ICON_SIZE,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits = ptr::null_mut();
    let color_bitmap = unsafe {
        CreateDIBSection(
            HDC::default(),
            &bitmap_info,
            DIB_RGB_COLORS,
            &mut bits,
            HANDLE::default(),
            0,
        )
    }
    .context("could not create tray icon bitmap")?;
    if bits.is_null() {
        unsafe {
            let _ = DeleteObject(color_bitmap);
        }
        return Err(anyhow!("tray icon bitmap has no pixel buffer"));
    }

    let pixels = unsafe {
        std::slice::from_raw_parts_mut(bits.cast::<u32>(), (ICON_SIZE * ICON_SIZE) as usize)
    };
    for y in 0..ICON_SIZE {
        for x in 0..ICON_SIZE {
            let cx = x - 15;
            let cy = y - 15;
            let outside_corner = cx.abs() > 11
                && cy.abs() > 11
                && (cx.abs() - 11).pow(2) + (cy.abs() - 11).pow(2) > 25;
            if !outside_corner {
                pixels[(y * ICON_SIZE + x) as usize] = 0xff1e2327;
            }
        }
    }
    for (x0, y0, x1, y1) in [(3, 11, 10, 21), (12, 7, 20, 25), (22, 11, 29, 21)] {
        for y in y0..y1 {
            for x in x0..x1 {
                pixels[(y * ICON_SIZE + x) as usize] = 0xff4ec9b0;
            }
        }
    }

    let mask_bits = [0u8; (ICON_SIZE as usize * ICON_SIZE as usize) / 8];
    let mask_bitmap =
        unsafe { CreateBitmap(ICON_SIZE, ICON_SIZE, 1, 1, Some(mask_bits.as_ptr().cast())) };
    if mask_bitmap.is_invalid() {
        unsafe {
            let _ = DeleteObject(color_bitmap);
        }
        return Err(anyhow!("could not create tray icon mask"));
    }

    let icon_info = windows::Win32::UI::WindowsAndMessaging::ICONINFO {
        fIcon: BOOL(1),
        hbmMask: mask_bitmap,
        hbmColor: color_bitmap,
        ..Default::default()
    };
    let icon = unsafe { windows::Win32::UI::WindowsAndMessaging::CreateIconIndirect(&icon_info) };
    unsafe {
        let _ = DeleteObject(mask_bitmap);
        let _ = DeleteObject(color_bitmap);
    }
    icon.context("could not create tray icon")
}

fn create_window() -> Result<HWND> {
    let instance = unsafe { GetModuleHandleW(PCWSTR::null()) }
        .context("could not get Sim Display module handle")?;
    let instance = HINSTANCE(instance.0);
    let class_name = w!("SimDisplayTrayWindowClass");
    let class = WNDCLASSW {
        style: CS_DBLCLKS,
        lpfnWndProc: Some(tray_window_proc),
        hInstance: instance,
        lpszClassName: class_name,
        ..Default::default()
    };
    if unsafe { RegisterClassW(&class) } == 0 {
        return Err(anyhow!(windows::core::Error::from_win32()))
            .context("could not register tray window class");
    }
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class_name,
            w!("Sim Display Tray"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            HWND::default(),
            None,
            instance,
            None,
        )
    }
    .context("could not create tray message window")
}

fn notification_data(
    hwnd: HWND,
    icon: windows::Win32::UI::WindowsAndMessaging::HICON,
) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: TRAY_CALLBACK_MESSAGE,
        hIcon: icon,
        ..Default::default()
    }
}

fn set_tip(data: &mut NOTIFYICONDATAW, tip: &str) {
    data.szTip.fill(0);
    let mut index = 0;
    for character in tip.chars() {
        let mut encoded = [0; 2];
        let units = character.encode_utf16(&mut encoded);
        if index + units.len() >= data.szTip.len() {
            break;
        }
        data.szTip[index..index + units.len()].copy_from_slice(units);
        index += units.len();
    }
}

fn add_icon(data: &mut NOTIFYICONDATAW) -> Result<()> {
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    if !unsafe { Shell_NotifyIconW(NIM_ADD, data) }.as_bool() {
        return Err(anyhow!(std::io::Error::last_os_error()))
            .context("could not add Sim Display to the notification area");
    }
    Ok(())
}

fn append_item(
    menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
    id: u32,
    label: &str,
    flags: windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS,
) -> Result<()> {
    let wide: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { AppendMenuW(menu, flags, id as usize, PCWSTR(wide.as_ptr())) }
        .context("could not add tray menu item")
}

fn show_menu(hwnd: HWND, sh: &SharedRef) -> Result<Option<u32>> {
    let (language, watcher_enabled) = {
        let shared = engine::lock(sh);
        (shared.cfg.language, shared.cfg.watcher_enabled)
    };
    let menu = unsafe { CreatePopupMenu() }.context("could not create tray menu")?;
    let result = (|| {
        append_item(
            menu,
            OPEN_ITEM,
            i18n::text(language, "Open Sim Display"),
            MF_STRING,
        )?;
        append_item(
            menu,
            WATCH_ITEM,
            i18n::text(language, "Watch for games"),
            MF_STRING
                | if watcher_enabled {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                },
        )?;
        append_item(
            menu,
            RESTORE_ITEM,
            i18n::text(language, "Enable all monitors / restore layout"),
            MF_STRING,
        )?;
        unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) }
            .context("could not add tray menu separator")?;
        append_item(menu, QUIT_ITEM, i18n::text(language, "Quit"), MF_STRING)?;

        let mut cursor = POINT::default();
        unsafe { GetCursorPos(&mut cursor) }.context("could not read cursor position")?;
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
        let selection = unsafe {
            TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_RETURNCMD,
                cursor.x,
                cursor.y,
                0,
                hwnd,
                None,
            )
        };
        unsafe {
            let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        }
        Ok((selection.0 != 0).then_some(selection.0 as u32))
    })();
    unsafe {
        let _ = DestroyMenu(menu);
    }
    result
}

fn handle_menu_command(command: u32, sh: &SharedRef) -> bool {
    match command {
        OPEN_ITEM => sys::show_main_window(true),
        WATCH_ITEM => {
            let result = {
                let mut shared = engine::lock(sh);
                shared.cfg.watcher_enabled = !shared.cfg.watcher_enabled;
                config::save(&shared.cfg)
            };
            engine::notify_changed(sh);
            if let Err(error) = result {
                engine::log(sh, format!("could not save watcher setting: {error:#}"));
            }
        }
        RESTORE_ITEM => engine::send(sh, Cmd::Revert),
        QUIT_ITEM => return true,
        _ => {}
    }
    false
}

pub fn spawn(sh: SharedRef, ok: Arc<AtomicBool>) {
    thread::spawn(move || {
        let mut initial_message: MSG = unsafe { zeroed() };
        unsafe {
            let _ = PeekMessageW(&mut initial_message, None, 0, 0, PM_REMOVE);
        }
        TRAY_THREAD_ID.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        TASKBAR_CREATED_MESSAGE.store(taskbar_created, Ordering::Relaxed);
        let hwnd = match create_window() {
            Ok(hwnd) => hwnd,
            Err(error) => {
                engine::log(&sh, format!("tray: {error:#}"));
                return;
            }
        };
        let icon = match make_icon() {
            Ok(icon) => icon,
            Err(error) => {
                engine::log(&sh, format!("tray: {error:#}"));
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return;
            }
        };
        let (language, status) = {
            let shared = engine::lock(&sh);
            (shared.cfg.language, shared.status.clone())
        };
        let mut data = notification_data(hwnd, icon);
        let initial_tip = format!("Sim Display - {}", i18n::status(language, &status));
        set_tip(&mut data, &initial_tip);
        if let Err(error) = add_icon(&mut data) {
            engine::log(&sh, format!("tray: {error:#}"));
            unsafe {
                let _ = DestroyIcon(icon);
                let _ = DestroyWindow(hwnd);
            }
            return;
        }
        ok.store(true, Ordering::Relaxed);

        let mut last_sync = Instant::now();
        let mut last_tip = initial_tip;
        let mut tooltip_update_failed = false;
        let mut last_working_set_trim = Instant::now();
        let mut working_set_trim_failed = false;
        let mut running = true;

        while running {
            unsafe {
                let mut msg: MSG = zeroed();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == TRAY_DISPATCH_MESSAGE {
                        match msg.lParam.0 as u32 {
                            WM_LBUTTONDBLCLK => sys::show_main_window(true),
                            WM_RBUTTONUP | WM_CONTEXTMENU => match show_menu(hwnd, &sh) {
                                Ok(Some(command)) => running = !handle_menu_command(command, &sh),
                                Ok(None) => {}
                                Err(error) => engine::log(&sh, format!("tray menu: {error:#}")),
                            },
                            _ => {}
                        }
                    } else if msg.message == TRAY_RESTORE_MESSAGE {
                        if let Err(error) = add_icon(&mut data) {
                            engine::log(
                                &sh,
                                format!("tray: could not restore icon after Explorer restart: {error:#}"),
                            );
                        }
                    } else {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    if !running {
                        break;
                    }
                }
            }
            if !running {
                break;
            }

            if last_sync.elapsed() >= TRAY_SYNC_INTERVAL {
                last_sync = Instant::now();
                let (status, current_language) = {
                    let shared = engine::lock(&sh);
                    (shared.status.clone(), shared.cfg.language)
                };
                let tip = format!("Sim Display - {}", i18n::status(current_language, &status));
                if tip != last_tip {
                    set_tip(&mut data, &tip);
                    data.uFlags = NIF_TIP;
                    if !unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool() {
                        if !tooltip_update_failed {
                            engine::log(&sh, "tray: could not update notification tooltip");
                            tooltip_update_failed = true;
                        }
                    } else {
                        last_tip = tip;
                        tooltip_update_failed = false;
                    }
                }
            }
            if last_working_set_trim.elapsed() >= Duration::from_secs(30) {
                last_working_set_trim = Instant::now();
                if !sys::main_window_visible() {
                    match sys::trim_working_set() {
                        Ok(()) => working_set_trim_failed = false,
                        Err(error) if !working_set_trim_failed => {
                            engine::log(
                                &sh,
                                format!("could not reduce idle working set: {error:#}"),
                            );
                            working_set_trim_failed = true;
                        }
                        Err(_) => {}
                    }
                }
            }
            unsafe {
                let _ = MsgWaitForMultipleObjectsEx(
                    None,
                    TRAY_SYNC_INTERVAL.as_millis() as u32,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                );
            }
        }

        data.uFlags = NIF_ICON;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            let _ = DestroyIcon(icon);
            let _ = DestroyWindow(hwnd);
        }
        std::process::exit(0);
    });
}
