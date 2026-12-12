pub mod config;
pub mod cpu_diag;
pub mod display;
pub mod dpi;
pub mod engine;
pub mod focus;
pub mod i18n;
pub mod layout;
pub mod sys;
pub mod tray;
pub mod updater;
#[cfg(windows)]
pub mod win_acl;
pub mod window;

/// Call once at startup so all coordinates are physical pixels.
pub fn init_process() {
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}
