//! Per-monitor DPI scaling via the undocumented DisplayConfig info types
//! -3 (get) and -4 (set). Values are *relative to the recommended scale*.
use crate::layout::{percent_from_rel, rel_for_percent};
use anyhow::{bail, Result};
use std::mem::size_of;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::LUID;

#[repr(C)]
struct DpiGet {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    min_rel: i32,
    cur_rel: i32,
    max_rel: i32,
}

#[repr(C)]
struct DpiSet {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    rel: i32,
}

fn header(kind: i32, size: usize, adapter: LUID, id: u32) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(kind),
        size: size as u32,
        adapterId: adapter,
        id,
    }
}

fn query(adapter: LUID, source_id: u32) -> Result<DpiGet> {
    let mut p = DpiGet {
        header: header(-3, size_of::<DpiGet>(), adapter, source_id),
        min_rel: 0,
        cur_rel: 0,
        max_rel: 0,
    };
    let r = unsafe {
        DisplayConfigGetDeviceInfo(&mut p as *mut DpiGet as *mut DISPLAYCONFIG_DEVICE_INFO_HEADER)
    };
    if r != 0 {
        bail!("DisplayConfigGetDeviceInfo(DPI) failed: {r}");
    }
    Ok(p)
}

/// Current scale of a monitor in percent (100, 125, ...).
pub fn get_scale(adapter: LUID, source_id: u32) -> Result<u32> {
    let p = query(adapter, source_id)?;
    percent_from_rel(p.min_rel, p.cur_rel)
}

/// Set scale in percent. Call AFTER the resolution change, because the
/// "recommended" scale (which the relative values are based on) depends on resolution.
pub fn set_scale(adapter: LUID, source_id: u32, percent: u32) -> Result<()> {
    let p = query(adapter, source_id)?;
    let rel = rel_for_percent(percent, p.min_rel, p.max_rel)?;
    if rel == p.cur_rel {
        return Ok(());
    }
    let set = DpiSet {
        header: header(-4, size_of::<DpiSet>(), adapter, source_id),
        rel,
    };
    let r = unsafe {
        DisplayConfigSetDeviceInfo(&set as *const DpiSet as *const DISPLAYCONFIG_DEVICE_INFO_HEADER)
    };
    if r != 0 {
        bail!("DisplayConfigSetDeviceInfo(DPI) failed: {r}");
    }
    Ok(())
}

/// Current scale in percent, returning None if the DisplayConfig DPI query fails.
pub fn try_get_scale(adapter: LUID, source_id: u32) -> Option<u32> {
    get_scale(adapter, source_id).ok()
}

/// Current scale in percent, falling back to 100% if the DisplayConfig DPI query fails.
pub fn get_scale_or_default(adapter: LUID, source_id: u32) -> u32 {
    get_scale(adapter, source_id).unwrap_or(100)
}
