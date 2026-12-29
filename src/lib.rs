pub mod config;
#[cfg(windows)]
pub mod cpu_diag;
#[cfg(windows)]
pub mod display;
#[cfg(windows)]
pub mod dpi;
pub mod edid;
#[cfg(windows)]
pub mod engine;
#[cfg(windows)]
pub mod focus;
pub mod i18n;
pub mod instant_replay;
pub mod layout;
#[cfg(windows)]
pub mod nvapi;
#[cfg(windows)]
pub mod sys;
#[cfg(windows)]
pub mod tray;
#[cfg(windows)]
pub mod updater;
#[cfg(windows)]
pub mod win_acl;
#[cfg(windows)]
pub mod win_placement;
#[cfg(windows)]
pub mod window;

/// Call once at startup so all coordinates are physical pixels.
#[cfg(not(windows))]
pub fn init_process() {}
#[cfg(windows)]
pub fn init_process() {
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}
