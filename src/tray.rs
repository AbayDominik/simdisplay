//! System tray icon, global emergency restore hotkey, and foreground event hook.
use crate::engine::{self, Cmd, SharedRef};
use crate::{config, i18n, sys};
use anyhow::{anyhow, Context, Result};
use std::collections::VecDeque;
use std::mem::{size_of, zeroed};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};
use std::{ptr, thread};
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, ChangeWindowMessageFilterEx, CreateIconFromResourceEx, CreatePopupMenu,
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW,
    GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, KillTimer,
    PeekMessageW, PostMessageW, PostThreadMessageW, RegisterClassW, RegisterWindowMessageW,
    SetForegroundWindow, SetTimer, TrackPopupMenu, TranslateMessage, CS_DBLCLKS,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE, EVENT_SYSTEM_FOREGROUND, LR_DEFAULTCOLOR,
    MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, MSGFLT_ALLOW, OBJID_WINDOW,
    PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PM_REMOVE, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_CONTEXTMENU, WM_DISPLAYCHANGE,
    WM_ENDSESSION, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_MOUSEMOVE, WM_NULL, WM_POWERBROADCAST,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};

const TRAY_CALLBACK_MESSAGE: u32 = WM_APP + 1;
const TRAY_DRAIN_MESSAGE: u32 = WM_APP + 2;
pub const TRAY_OPEN_GUI_MESSAGE: u32 = WM_APP + 4;
pub const TRAY_SYNC_CONFIG_MESSAGE: u32 = WM_APP + 5;
const TRAY_RELOAD_HOTKEY_MESSAGE: u32 = WM_APP + 6;
const TRAY_QUIT_MESSAGE: u32 = WM_APP + 7;
const TRAY_LOCATION_WATCH_MESSAGE: u32 = WM_APP + 8;
const LOCATION_TIMER_ID: usize = 1;
const TRAY_NAME_WATCH_MESSAGE: u32 = WM_APP + 9;
const LOCATION_EVENT_MIN_INTERVAL: Duration = Duration::from_millis(200);
const NAME_TIMER_ID: usize = 2;
const NAME_EVENT_MIN_INTERVAL: Duration = Duration::from_millis(200);
const ICON_ID: u32 = 1;
const EMERGENCY_HOTKEY_ID: i32 = 1;
const OPEN_ITEM: u32 = 1001;
const WATCH_ITEM: u32 = 1002;
const RESTORE_ITEM: u32 = 1003;
const QUIT_ITEM: u32 = 1004;
const ICON_SIZE: i32 = 32;
static TRAY_THREAD_ID: AtomicU32 = AtomicU32::new(0);
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED_MESSAGE: AtomicU32 = AtomicU32::new(0);
static REVERT_ON_QUIT: AtomicBool = AtomicBool::new(true);
static ENGINE_SHARED: OnceLock<SharedRef> = OnceLock::new();
static SHUTDOWN_DONE: OnceLock<(Mutex<bool>, Condvar)> = OnceLock::new();
static TRAY_READY: OnceLock<(Mutex<bool>, Condvar)> = OnceLock::new();
static TRAY_EVENTS: OnceLock<Mutex<VecDeque<TrayEvent>>> = OnceLock::new();

#[derive(Clone, Copy, Debug)]
enum TrayEvent {
    Callback(u32),
    OpenGui,
    SyncConfig,
    ReloadHotkey,
    Quit,
    RestoreIcon,
}

fn push_tray_event(event: TrayEvent) {
    let queue = TRAY_EVENTS.get_or_init(|| Mutex::new(VecDeque::new()));
    queue
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push_back(event);
    let raw_hwnd = TRAY_HWND.load(Ordering::Relaxed);
    if raw_hwnd != 0 {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw_hwnd as *mut std::ffi::c_void)),
                TRAY_DRAIN_MESSAGE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

fn pop_tray_event() -> Option<TrayEvent> {
    TRAY_EVENTS
        .get_or_init(|| Mutex::new(VecDeque::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pop_front()
}

fn post_to_tray(msg: u32) {
    let raw_hwnd = TRAY_HWND.load(Ordering::Relaxed);
    if raw_hwnd != 0 {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw_hwnd as *mut std::ffi::c_void)),
                msg,
                WPARAM(0),
                LPARAM(0),
            );
        }
        return;
    }
    let thread_id = TRAY_THREAD_ID.load(Ordering::Relaxed);
    if thread_id != 0 {
        unsafe {
            let _ = PostThreadMessageW(thread_id, msg, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn reload_hotkey() {
    post_to_tray(TRAY_RELOAD_HOTKEY_MESSAGE);
}

pub fn refresh_location_watch() {
    post_to_tray(TRAY_LOCATION_WATCH_MESSAGE);
}

pub fn refresh_name_watch() {
    post_to_tray(TRAY_NAME_WATCH_MESSAGE);
}

pub fn request_quit() {
    REVERT_ON_QUIT.store(true, Ordering::Release);
    post_to_tray(TRAY_QUIT_MESSAGE);
}

pub fn request_quit_without_revert() {
    REVERT_ON_QUIT.store(false, Ordering::Release);
    post_to_tray(TRAY_QUIT_MESSAGE);
}

pub fn wait_ready(timeout: Duration) {
    let (lock, cvar) = TRAY_READY.get_or_init(|| (Mutex::new(false), Condvar::new()));
    let deadline = Instant::now() + timeout;
    let mut ready = lock.lock().unwrap_or_else(|e| e.into_inner());
    while !*ready {
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            break;
        }
        let (next, _) = cvar
            .wait_timeout(ready, rem)
            .unwrap_or_else(|e| e.into_inner());
        ready = next;
    }
}

fn mark_ready() {
    let (lock, cvar) = TRAY_READY.get_or_init(|| (Mutex::new(false), Condvar::new()));
    *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
    cvar.notify_all();
}

pub fn wait_for_shutdown(timeout: Duration) {
    let (lock, cvar) = SHUTDOWN_DONE.get_or_init(|| (Mutex::new(false), Condvar::new()));
    let deadline = Instant::now() + timeout;
    let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
    while !*done {
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            break;
        }
        let (next, _) = cvar
            .wait_timeout(done, rem)
            .unwrap_or_else(|e| e.into_inner());
        done = next;
    }
}

fn mark_shutdown_done() {
    let (lock, cvar) = SHUTDOWN_DONE.get_or_init(|| (Mutex::new(false), Condvar::new()));
    *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
    cvar.notify_all();
}

thread_local! {
    static LOCATION_HOOK: std::cell::Cell<Option<(HWINEVENTHOOK, u32)>> =
        const { std::cell::Cell::new(None) };
    static LAST_LOCATION_NOTIFY: std::cell::Cell<Option<Instant>> =
        const { std::cell::Cell::new(None) };
    static LOCATION_DEBOUNCE_ARMED: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
    static NAME_HOOK: std::cell::Cell<Option<(HWINEVENTHOOK, u32)>> =
        const { std::cell::Cell::new(None) };
    static LAST_NAME_NOTIFY: std::cell::Cell<Option<Instant>> =
        const { std::cell::Cell::new(None) };
    static NAME_DEBOUNCE_ARMED: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

fn tray_hwnd() -> Option<HWND> {
    let raw = TRAY_HWND.load(Ordering::Relaxed);
    (raw != 0).then_some(HWND(raw as *mut std::ffi::c_void))
}

fn cancel_location_timer() {
    if !LOCATION_DEBOUNCE_ARMED.replace(false) {
        return;
    }
    if let Some(hwnd) = tray_hwnd() {
        unsafe {
            let _ = KillTimer(Some(hwnd), LOCATION_TIMER_ID);
        }
    }
}

fn foreground_matches_pid(pid: u32) -> bool {
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() {
        return false;
    }
    let mut fg_pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(fg, Some(&mut fg_pid));
    }
    fg_pid == pid
}

fn update_location_hook() {
    let pid = engine::location_watch_pid();
    if let Some((_, current_pid)) = LOCATION_HOOK.get() {
        if current_pid == pid {
            return;
        }
    } else if pid == 0 {
        engine::set_location_hook_failed(false);
        return;
    }

    cancel_location_timer();
    LAST_LOCATION_NOTIFY.set(None);

    if let Some((hook, _)) = LOCATION_HOOK.take() {
        unsafe {
            let _ = UnhookWinEvent(hook);
        }
    }

    if pid == 0 || pid == std::process::id() {
        engine::set_location_hook_failed(false);
        return;
    }

    let hook = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_LOCATIONCHANGE,
            EVENT_OBJECT_LOCATIONCHANGE,
            None,
            Some(location_event_proc),
            pid,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };
    let failed = hook.is_invalid();
    engine::set_location_hook_failed(failed);
    if !failed {
        LOCATION_HOOK.set(Some((hook, pid)));
    }
    // Close the install race (target resized before hook attached) and wake fallback on failure.
    if failed || foreground_matches_pid(pid) {
        if let Some(sh) = ENGINE_SHARED.get() {
            engine::notify_foreground_changed(sh);
        }
    }
}

unsafe extern "system" fn location_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    let _ = std::panic::catch_unwind(|| {
        if id_object != OBJID_WINDOW.0 || id_child != 0 || hwnd.0.is_null() {
            return;
        }
        if LOCATION_HOOK.get().is_none() || hwnd != unsafe { GetForegroundWindow() } {
            return;
        }
        let now = Instant::now();
        let elapsed = LAST_LOCATION_NOTIFY
            .get()
            .map(|last| now.saturating_duration_since(last));
        if elapsed.is_none_or(|d| d >= LOCATION_EVENT_MIN_INTERVAL) {
            cancel_location_timer();
            LAST_LOCATION_NOTIFY.set(Some(now));
            if let Some(sh) = ENGINE_SHARED.get() {
                engine::notify_foreground_changed(sh);
            }
            return;
        }
        if LOCATION_DEBOUNCE_ARMED.get() {
            return;
        }
        if let Some(hwnd_tray) = tray_hwnd() {
            let remaining = LOCATION_EVENT_MIN_INTERVAL.saturating_sub(elapsed.unwrap_or_default());
            let wait_ms = u32::try_from(remaining.as_millis())
                .unwrap_or(u32::MAX)
                .max(1);
            let timer = unsafe { SetTimer(Some(hwnd_tray), LOCATION_TIMER_ID, wait_ms, None) };
            if timer != 0 {
                LOCATION_DEBOUNCE_ARMED.set(true);
                return;
            }
        }
        LAST_LOCATION_NOTIFY.set(Some(now));
        if let Some(sh) = ENGINE_SHARED.get() {
            engine::notify_foreground_changed(sh);
        }
    });
}

fn cancel_name_timer() {
    if !NAME_DEBOUNCE_ARMED.replace(false) {
        return;
    }
    if let Some(hwnd) = tray_hwnd() {
        unsafe {
            let _ = KillTimer(Some(hwnd), NAME_TIMER_ID);
        }
    }
}

fn update_name_hook() {
    let pid = engine::name_watch_pid();
    if let Some((_, current_pid)) = NAME_HOOK.get() {
        if current_pid == pid {
            return;
        }
    } else if pid == 0 {
        engine::set_name_hook_failed(false);
        return;
    }

    cancel_name_timer();
    LAST_NAME_NOTIFY.set(None);

    if let Some((hook, _)) = NAME_HOOK.take() {
        unsafe {
            let _ = UnhookWinEvent(hook);
        }
    }

    if pid == 0 || pid == std::process::id() {
        engine::set_name_hook_failed(false);
        return;
    }

    let hook = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_NAMECHANGE,
            EVENT_OBJECT_NAMECHANGE,
            None,
            Some(name_event_proc),
            pid,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };
    let failed = hook.is_invalid();
    engine::set_name_hook_failed(failed);
    if !failed {
        NAME_HOOK.set(Some((hook, pid)));
    }
    // Close the install race (title updated before hook attached) and wake fallback on failure.
    if failed || foreground_matches_pid(pid) {
        if let Some(sh) = ENGINE_SHARED.get() {
            engine::notify_foreground_changed(sh);
        }
    }
}

unsafe extern "system" fn name_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    let _ = std::panic::catch_unwind(|| {
        if id_object != OBJID_WINDOW.0 || id_child != 0 || hwnd.0.is_null() {
            return;
        }
        if NAME_HOOK.get().is_none() {
            return;
        }
        let now = Instant::now();
        let elapsed = LAST_NAME_NOTIFY
            .get()
            .map(|last| now.saturating_duration_since(last));
        if elapsed.is_none_or(|d| d >= NAME_EVENT_MIN_INTERVAL) {
            cancel_name_timer();
            LAST_NAME_NOTIFY.set(Some(now));
            if let Some(sh) = ENGINE_SHARED.get() {
                engine::notify_foreground_changed(sh);
            }
            return;
        }
        if NAME_DEBOUNCE_ARMED.get() {
            return;
        }
        if let Some(hwnd_tray) = tray_hwnd() {
            let remaining = NAME_EVENT_MIN_INTERVAL.saturating_sub(elapsed.unwrap_or_default());
            let wait_ms = u32::try_from(remaining.as_millis())
                .unwrap_or(u32::MAX)
                .max(1);
            let timer = unsafe { SetTimer(Some(hwnd_tray), NAME_TIMER_ID, wait_ms, None) };
            if timer != 0 {
                NAME_DEBOUNCE_ARMED.set(true);
                return;
            }
        }
        LAST_NAME_NOTIFY.set(Some(now));
        if let Some(sh) = ENGINE_SHARED.get() {
            engine::notify_foreground_changed(sh);
        }
    });
}

unsafe extern "system" fn foreground_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    let _ = std::panic::catch_unwind(|| {
        if let Some(sh) = ENGINE_SHARED.get() {
            engine::notify_foreground_changed(sh);
        }
    });
}

unsafe extern "system" fn tray_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let handled = std::panic::catch_unwind(|| {
        if message == TRAY_CALLBACK_MESSAGE {
            push_tray_event(TrayEvent::Callback(lparam.0 as u32));
            return Some(LRESULT(0));
        }
        if message == TRAY_DRAIN_MESSAGE {
            return Some(LRESULT(0));
        }
        if message == TRAY_OPEN_GUI_MESSAGE {
            push_tray_event(TrayEvent::OpenGui);
            return Some(LRESULT(0));
        }
        if message == TRAY_SYNC_CONFIG_MESSAGE {
            push_tray_event(TrayEvent::SyncConfig);
            return Some(LRESULT(0));
        }
        if message == TRAY_RELOAD_HOTKEY_MESSAGE {
            push_tray_event(TrayEvent::ReloadHotkey);
            return Some(LRESULT(0));
        }
        if message == TRAY_QUIT_MESSAGE {
            push_tray_event(TrayEvent::Quit);
            return Some(LRESULT(0));
        }
        if message == TRAY_LOCATION_WATCH_MESSAGE {
            update_location_hook();
            return Some(LRESULT(0));
        }
        if message == TRAY_NAME_WATCH_MESSAGE {
            update_name_hook();
            return Some(LRESULT(0));
        }
        if message == WM_TIMER && wparam.0 == NAME_TIMER_ID {
            cancel_name_timer();
            if NAME_HOOK.get().is_some() {
                LAST_NAME_NOTIFY.set(Some(Instant::now()));
                if let Some(sh) = ENGINE_SHARED.get() {
                    engine::notify_foreground_changed(sh);
                }
            }
            return Some(LRESULT(0));
        }
        if message == WM_TIMER && wparam.0 == LOCATION_TIMER_ID {
            cancel_location_timer();
            if LOCATION_HOOK
                .get()
                .is_some_and(|(_, hooked_pid)| foreground_matches_pid(hooked_pid))
            {
                LAST_LOCATION_NOTIFY.set(Some(Instant::now()));
                if let Some(sh) = ENGINE_SHARED.get() {
                    engine::notify_foreground_changed(sh);
                }
            }
            return Some(LRESULT(0));
        }
        if message == WM_DISPLAYCHANGE {
            if let Some(sh) = ENGINE_SHARED.get() {
                engine::notify_display_changed(sh);
            }
            return Some(LRESULT(0));
        }
        if message == WM_POWERBROADCAST {
            match wparam.0 as u32 {
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                    if let Some(sh) = ENGINE_SHARED.get() {
                        engine::notify_power_resumed(sh);
                    }
                }
                _ => {}
            }
            return Some(LRESULT(1));
        }
        if message == WM_ENDSESSION && wparam.0 != 0 {
            engine::request_stop();
            engine::mark_shutting_down();
            if let Some(sh) = ENGINE_SHARED.get() {
                engine::notify_changed(sh);
                if engine::has_unexpired_revert() {
                    engine::revert_on_shutdown(sh);
                }
            }
            return Some(LRESULT(0));
        }
        if message == WM_HOTKEY && wparam.0 as i32 == EMERGENCY_HOTKEY_ID {
            if let Some(sh) = ENGINE_SHARED.get() {
                engine::log(sh, "emergency restore hotkey pressed");
                engine::send(sh, Cmd::Revert);
            }
            return Some(LRESULT(0));
        }
        let taskbar_created = TASKBAR_CREATED_MESSAGE.load(Ordering::Relaxed);
        if taskbar_created != 0 && message == taskbar_created {
            push_tray_event(TrayEvent::RestoreIcon);
            return Some(LRESULT(0));
        }
        None
    });
    match handled {
        Ok(Some(res)) => res,
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

fn apply_emergency_hotkey(hwnd: HWND, sh: &SharedRef, registered: &mut bool) {
    if *registered {
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), EMERGENCY_HOTKEY_ID);
        }
        *registered = false;
    }
    let spec = lock_hotkey(sh);
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return;
    }
    match config::parse_hotkey(trimmed) {
        Some((mods, vk)) => {
            let ok = unsafe {
                RegisterHotKey(Some(hwnd), EMERGENCY_HOTKEY_ID, HOT_KEY_MODIFIERS(mods), vk)
            }
            .is_ok();
            if ok {
                *registered = true;
            } else {
                engine::log(
                    sh,
                    format!("hotkey '{trimmed}' could not be registered (already in use?)"),
                );
            }
        }
        None => {
            engine::log(sh, format!("invalid hotkey specification: '{trimmed}'"));
        }
    }
}

fn lock_hotkey(sh: &SharedRef) -> String {
    engine::lock(sh).cfg.restore_hotkey.clone()
}

/// Parse an `.ico` file's ICONDIR header and return the image slice closest to `desired_px`.
fn select_ico_image(ico: &[u8], desired_px: u32) -> Option<&[u8]> {
    if ico.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = usize::from(u16::from_le_bytes([ico[4], ico[5]]));
    if reserved != 0 || ico_type != 1 || count == 0 {
        return None;
    }
    let mut best: Option<(u32, u16, usize, usize)> = None;
    for i in 0..count {
        let base = 6 + i * 16;
        if base + 16 > ico.len() {
            break;
        }
        let w = match ico[base] {
            0 => 256u32,
            n => u32::from(n),
        };
        let bpp = u16::from_le_bytes([ico[base + 6], ico[base + 7]]);
        let size =
            u32::from_le_bytes([ico[base + 8], ico[base + 9], ico[base + 10], ico[base + 11]])
                as usize;
        let offset = u32::from_le_bytes([
            ico[base + 12],
            ico[base + 13],
            ico[base + 14],
            ico[base + 15],
        ]) as usize;
        let Some(end) = offset.checked_add(size) else {
            continue;
        };
        if size == 0 || end > ico.len() {
            continue;
        }
        let dist = w.abs_diff(desired_px);
        let better = match best {
            None => true,
            Some((best_dist, best_bpp, _, _)) => {
                dist < best_dist || (dist == best_dist && bpp > best_bpp)
            }
        };
        if better {
            best = Some((dist, bpp, offset, end));
        }
    }
    best.map(|(_, _, off, end)| &ico[off..end])
}

fn make_icon() -> Result<windows::Win32::UI::WindowsAndMessaging::HICON> {
    const ICO_BYTES: &[u8] = include_bytes!("../assets/icon.ico");
    if let Some(slice) = select_ico_image(ICO_BYTES, ICON_SIZE as u32) {
        if let Ok(icon) = unsafe {
            CreateIconFromResourceEx(
                slice,
                true,
                0x0003_0000,
                ICON_SIZE,
                ICON_SIZE,
                LR_DEFAULTCOLOR,
            )
        } {
            if !icon.is_invalid() {
                return Ok(icon);
            }
        }
    }
    make_icon_fallback()
}

fn make_icon_fallback() -> Result<windows::Win32::UI::WindowsAndMessaging::HICON> {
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
    let color_bitmap =
        unsafe { CreateDIBSection(None, &bitmap_info, DIB_RGB_COLORS, &mut bits, None, 0) }
            .context("could not create tray icon bitmap")?;
    if bits.is_null() {
        unsafe {
            let _ = DeleteObject(color_bitmap.into());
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
            let _ = DeleteObject(color_bitmap.into());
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
        let _ = DeleteObject(mask_bitmap.into());
        let _ = DeleteObject(color_bitmap.into());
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
        return Err(anyhow!(windows::core::Error::from_thread()))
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
            None,
            None,
            Some(instance),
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

fn refresh_tooltip(
    data: &mut NOTIFYICONDATAW,
    sh: &SharedRef,
    last_status: &mut String,
    last_language: &mut config::Language,
    update_failed: &mut bool,
) {
    let tip = {
        let shared = engine::lock(sh);
        if shared.status == *last_status && shared.cfg.language == *last_language {
            return;
        }
        last_status.clear();
        last_status.push_str(&shared.status);
        *last_language = shared.cfg.language;
        format!(
            "Sim Display - {}",
            i18n::status(*last_language, last_status.as_str())
        )
    };

    set_tip(data, &tip);
    data.uFlags = NIF_TIP;
    if !unsafe { Shell_NotifyIconW(NIM_MODIFY, data) }.as_bool() {
        if !*update_failed {
            engine::log(sh, "tray: could not update notification tooltip");
            *update_failed = true;
        }
        last_status.clear();
    } else {
        *update_failed = false;
    }
}

fn append_item(
    menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
    id: u32,
    label: &str,
    flags: windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS,
) -> Result<()> {
    let mut stack = [0u16; 128];
    let mut len = 0usize;
    let mut overflow = false;
    for unit in label.encode_utf16() {
        if len + 1 < stack.len() {
            stack[len] = unit;
            len += 1;
        } else {
            overflow = true;
            break;
        }
    }
    if !overflow {
        stack[len] = 0;
        return unsafe { AppendMenuW(menu, flags, id as usize, PCWSTR(stack.as_ptr())) }
            .context("could not add tray menu item");
    }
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
                None,
                hwnd,
                None,
            )
        };
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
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
        WATCH_ITEM => {
            let result = {
                let mut shared = engine::lock(sh);
                let cfg = Arc::make_mut(&mut shared.cfg);
                cfg.watcher_enabled = !cfg.watcher_enabled;
                shared.config_saved_revision = shared.config_saved_revision.wrapping_add(1);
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

pub fn spawn(sh: SharedRef, ok: Arc<AtomicBool>, ui_pipe: String) {
    let _ = ENGINE_SHARED.set(sh.clone());
    thread::spawn(move || {
        crate::cpu_diag::register_current_thread("tray");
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
                mark_ready();
                return;
            }
        };
        TRAY_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
        unsafe {
            let _ = ChangeWindowMessageFilterEx(hwnd, TRAY_OPEN_GUI_MESSAGE, MSGFLT_ALLOW, None);
            let _ = ChangeWindowMessageFilterEx(hwnd, TRAY_SYNC_CONFIG_MESSAGE, MSGFLT_ALLOW, None);
        }
        let icon = match make_icon() {
            Ok(icon) => icon,
            Err(error) => {
                engine::log(&sh, format!("tray: {error:#}"));
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                mark_ready();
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
            mark_ready();
            return;
        }
        ok.store(true, Ordering::Release);
        mark_ready();

        let mut hotkey_registered = false;
        apply_emergency_hotkey(hwnd, &sh, &mut hotkey_registered);

        let fg_hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(foreground_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        engine::set_fg_hook_active(!fg_hook.is_invalid());
        update_location_hook();
        update_name_hook();
        let _ = sys::trim_working_set();

        let mut last_status = status;
        let mut last_language = language;
        let mut tooltip_update_failed = false;
        let mut running = true;

        while running {
            while let Some(event) = pop_tray_event() {
                match event {
                    TrayEvent::Callback(code) => match code {
                        WM_MOUSEMOVE => {
                            refresh_tooltip(
                                &mut data,
                                &sh,
                                &mut last_status,
                                &mut last_language,
                                &mut tooltip_update_failed,
                            );
                        }
                        WM_LBUTTONDBLCLK => sys::open_ui_window(&ui_pipe, None),
                        WM_RBUTTONUP | WM_CONTEXTMENU => match show_menu(hwnd, &sh) {
                            Ok(Some(OPEN_ITEM)) => sys::open_ui_window(&ui_pipe, None),
                            Ok(Some(command)) => running = !handle_menu_command(command, &sh),
                            Ok(None) => {}
                            Err(error) => engine::log(&sh, format!("tray menu: {error:#}")),
                        },
                        _ => {}
                    },
                    TrayEvent::OpenGui => sys::open_ui_window(&ui_pipe, None),
                    TrayEvent::SyncConfig => {
                        engine::request_config_sync(&sh);
                        apply_emergency_hotkey(hwnd, &sh, &mut hotkey_registered);
                        refresh_tooltip(
                            &mut data,
                            &sh,
                            &mut last_status,
                            &mut last_language,
                            &mut tooltip_update_failed,
                        );
                    }
                    TrayEvent::ReloadHotkey => {
                        apply_emergency_hotkey(hwnd, &sh, &mut hotkey_registered);
                    }
                    TrayEvent::Quit => {
                        running = false;
                    }
                    TrayEvent::RestoreIcon => {
                        if let Err(error) = add_icon(&mut data) {
                            engine::log(
                                &sh,
                                format!(
                                    "tray: could not restore icon after Explorer restart: {error:#}"
                                ),
                            );
                        }
                    }
                }
                if !running {
                    break;
                }
            }
            if !running {
                break;
            }

            let mut msg: MSG = unsafe { zeroed() };
            let message_result = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if message_result.0 <= 0 {
                if message_result.0 < 0 {
                    engine::log(
                        &sh,
                        format!(
                            "tray: message wait failed: {}",
                            std::io::Error::last_os_error()
                        ),
                    );
                }
                break;
            }

            if msg.message == TRAY_OPEN_GUI_MESSAGE {
                push_tray_event(TrayEvent::OpenGui);
            } else if msg.message == TRAY_SYNC_CONFIG_MESSAGE {
                push_tray_event(TrayEvent::SyncConfig);
            } else if msg.message == TRAY_RELOAD_HOTKEY_MESSAGE {
                push_tray_event(TrayEvent::ReloadHotkey);
            } else if msg.message == TRAY_QUIT_MESSAGE {
                push_tray_event(TrayEvent::Quit);
            } else if msg.message == TRAY_LOCATION_WATCH_MESSAGE {
                update_location_hook();
            } else if msg.message == TRAY_NAME_WATCH_MESSAGE {
                update_name_hook();
            } else {
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }

        cancel_location_timer();
        cancel_name_timer();
        TRAY_HWND.store(0, Ordering::Relaxed);
        sys::close_ui_window();
        engine::request_stop();
        engine::notify_changed(&sh);
        if REVERT_ON_QUIT.load(Ordering::Acquire)
            && (engine::has_valid_revert()
                || crate::nvapi::is_surround_active()
                || crate::nvapi::has_scaling_config_snapshot())
        {
            engine::revert_and_wait(&sh);
        }
        if let Some((hook, _)) = LOCATION_HOOK.take() {
            unsafe {
                let _ = UnhookWinEvent(hook);
            }
        }
        engine::set_location_hook_failed(false);
        if let Some((hook, _)) = NAME_HOOK.take() {
            unsafe {
                let _ = UnhookWinEvent(hook);
            }
        }
        engine::set_name_hook_failed(false);
        if !fg_hook.is_invalid() {
            unsafe {
                let _ = UnhookWinEvent(fg_hook);
            }
            engine::set_fg_hook_active(false);
        }
        if hotkey_registered {
            unsafe {
                let _ = UnregisterHotKey(Some(hwnd), EMERGENCY_HOTKEY_ID);
            }
        }
        data.uFlags = NIF_ICON;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            let _ = DestroyIcon(icon);
            let _ = DestroyWindow(hwnd);
        }
        mark_shutdown_done();
        std::process::exit(0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;
    use std::time::Instant;
    use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
    use windows::Win32::System::Threading::{
        GetThreadTimes, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
    };

    const TEST_MESSAGE: u32 = WM_APP + 0x100;

    fn thread_cpu_ticks(thread: HANDLE) -> u64 {
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        unsafe {
            GetThreadTimes(thread, &mut creation, &mut exit, &mut kernel, &mut user).unwrap();
        }
        let kernel_ticks =
            (u64::from(kernel.dwHighDateTime) << 32) | u64::from(kernel.dwLowDateTime);
        let user_ticks = (u64::from(user.dwHighDateTime) << 32) | u64::from(user.dwLowDateTime);
        kernel_ticks + user_ticks
    }

    #[test]
    fn idle_tray_message_wait_blocks_and_still_receives_events() {
        let (thread_id_sender, thread_id_receiver) = mpsc::channel();
        let (handled_sender, handled_receiver) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut message: MSG = unsafe { zeroed() };
            unsafe {
                let _ = PeekMessageW(&mut message, None, 0, 0, PM_REMOVE);
            }
            thread_id_sender
                .send(unsafe { GetCurrentThreadId() })
                .unwrap();
            loop {
                let result = unsafe { GetMessageW(&mut message, None, 0, 0) };
                if result.0 <= 0 {
                    break;
                }
                if message.message == TEST_MESSAGE {
                    let _ = handled_sender.send(());
                    break;
                }
                unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        });

        let thread_id = thread_id_receiver
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        let thread_handle =
            unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, thread_id).unwrap() };
        let before = thread_cpu_ticks(thread_handle);
        let started = Instant::now();
        thread::sleep(Duration::from_secs(2));
        let elapsed = started.elapsed();
        let after = thread_cpu_ticks(thread_handle);
        let cpu_fraction = (after - before) as f64 / (elapsed.as_nanos() as f64 / 100.0);

        let posted =
            unsafe { PostThreadMessageW(thread_id, TEST_MESSAGE, WPARAM(0), LPARAM(0)) }.is_ok();
        let received = posted
            && handled_receiver
                .recv_timeout(Duration::from_secs(2))
                .is_ok();
        if !received {
            let _ = unsafe { PostThreadMessageW(thread_id, 0x0012, WPARAM(0), LPARAM(0)) };
        }
        worker.join().unwrap();
        let _ = unsafe { CloseHandle(thread_handle) };

        assert!(received, "tray worker did not handle a posted message");
        assert!(
            cpu_fraction < 0.05,
            "idle message wait consumed {:.1}% of one CPU core",
            cpu_fraction * 100.0
        );
    }

    #[test]
    fn select_ico_image_picks_32x32_entry_and_handles_invalid_bytes() {
        const ICO_BYTES: &[u8] = include_bytes!("../assets/icon.ico");
        let slice = select_ico_image(ICO_BYTES, 32).expect("32x32 entry should exist");
        // 40-byte BITMAPINFOHEADER + 32*32*4 XOR BGRA + 32*4 AND mask = 4264 bytes
        assert_eq!(slice.len(), 4264);
        assert_eq!(
            u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]),
            40
        );
        assert_eq!(
            i32::from_le_bytes([slice[4], slice[5], slice[6], slice[7]]),
            32
        );
        assert_eq!(
            i32::from_le_bytes([slice[8], slice[9], slice[10], slice[11]]),
            64
        );
        assert_eq!(u16::from_le_bytes([slice[14], slice[15]]), 32);
        assert!(select_ico_image(&[], 32).is_none());
        assert!(select_ico_image(&[0, 0, 2, 0, 1, 0], 32).is_none());
    }
}
