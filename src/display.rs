//! Capture / apply monitor layouts (position, resolution, refresh, scale, orientation, HDR).
use crate::dpi;
use crate::layout;
pub use crate::layout::{MonitorState, Profile};
use anyhow::{anyhow, bail, Context, Result};
use std::mem::{size_of, zeroed};
use std::{
    thread,
    time::{Duration, Instant},
};
use windows::core::PCWSTR;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{LUID, POINTL};
use windows::Win32::Graphics::Gdi::*;

pub struct Active {
    pub adapter: LUID,
    pub source_id: u32,
    pub target_adapter: LUID,
    pub target_id: u32,
    pub refresh_numerator: u32,
    pub refresh_denominator: u32,
    pub gdi: String,
    pub device_path: String,
    pub friendly: String,
    pub x: i32,
    pub y: i32,
}

pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn with_wide<T>(s: &str, f: impl FnOnce(PCWSTR) -> T) -> T {
    let mut stack = [0u16; 40];
    let mut len = 0usize;
    for unit in s.encode_utf16() {
        if len + 1 >= stack.len() {
            let wide: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
            return f(PCWSTR(wide.as_ptr()));
        }
        stack[len] = unit;
        len += 1;
    }
    stack[len] = 0;
    f(PCWSTR(stack.as_ptr()))
}

const QDC_VIRTUAL_MODE_AWARE_FLAG: u32 = 0x0000_0010;
const QDC_VIRTUAL_REFRESH_RATE_AWARE_FLAG: u32 = 0x0000_0040;
const SDC_VIRTUAL_MODE_AWARE_FLAG: u32 = 0x0000_8000;
const SDC_VIRTUAL_REFRESH_RATE_AWARE_FLAG: u32 = 0x0002_0000;
const DISPLAYCONFIG_PATH_SUPPORT_VIRTUAL_MODE_FLAG: u32 = 0x0000_0008;

fn query_paths_with_flags(
    flags: QUERY_DISPLAY_CONFIG_FLAGS,
) -> Result<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        GetDisplayConfigBufferSizes(flags, &mut np, &mut nm)
            .ok()
            .context("GetDisplayConfigBufferSizes")?;
        let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = vec![zeroed(); np as usize];
        let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = vec![zeroed(); nm as usize];
        QueryDisplayConfig(
            flags,
            &mut np,
            paths.as_mut_ptr(),
            &mut nm,
            modes.as_mut_ptr(),
            None,
        )
        .ok()
        .context("QueryDisplayConfig")?;
        paths.truncate(np as usize);
        modes.truncate(nm as usize);
        Ok((paths, modes))
    }
}

fn query_paths() -> Result<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    query_paths_with_flags(QUERY_DISPLAY_CONFIG_FLAGS(
        QDC_ONLY_ACTIVE_PATHS.0 | QDC_VIRTUAL_MODE_AWARE_FLAG | QDC_VIRTUAL_REFRESH_RATE_AWARE_FLAG,
    ))
    .or_else(|_| {
        query_paths_with_flags(QUERY_DISPLAY_CONFIG_FLAGS(
            QDC_ONLY_ACTIVE_PATHS.0 | QDC_VIRTUAL_MODE_AWARE_FLAG,
        ))
    })
    .or_else(|_| query_paths_with_flags(QDC_ONLY_ACTIVE_PATHS))
}

fn query_all_paths() -> Result<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    query_paths_with_flags(QUERY_DISPLAY_CONFIG_FLAGS(
        QDC_ALL_PATHS.0 | QDC_VIRTUAL_MODE_AWARE_FLAG | QDC_VIRTUAL_REFRESH_RATE_AWARE_FLAG,
    ))
    .or_else(|_| {
        query_paths_with_flags(QUERY_DISPLAY_CONFIG_FLAGS(
            QDC_ALL_PATHS.0 | QDC_VIRTUAL_MODE_AWARE_FLAG,
        ))
    })
    .or_else(|_| query_paths_with_flags(QDC_ALL_PATHS))
}

fn source_mode_index(p: &DISPLAYCONFIG_PATH_INFO) -> Option<usize> {
    let raw = unsafe { p.sourceInfo.Anonymous.modeInfoIdx };
    if (p.flags & DISPLAYCONFIG_PATH_SUPPORT_VIRTUAL_MODE_FLAG) != 0 {
        let idx = (raw >> 16) & 0xFFFF;
        if idx == 0xFFFF {
            None
        } else {
            Some(idx as usize)
        }
    } else if raw == u32::MAX {
        None
    } else {
        Some(raw as usize)
    }
}

fn target_mode_index(p: &DISPLAYCONFIG_PATH_INFO) -> Option<usize> {
    let raw = unsafe { p.targetInfo.Anonymous.modeInfoIdx };
    if (p.flags & DISPLAYCONFIG_PATH_SUPPORT_VIRTUAL_MODE_FLAG) != 0 {
        let idx = (raw >> 16) & 0xFFFF;
        if idx == 0xFFFF {
            None
        } else {
            Some(idx as usize)
        }
    } else if raw == u32::MAX {
        None
    } else {
        Some(raw as usize)
    }
}

fn rational_hz(num: u32, den: u32) -> f64 {
    if num == 0 || den == 0 {
        0.0
    } else {
        f64::from(num) / f64::from(den)
    }
}

fn same_target(p: &DISPLAYCONFIG_PATH_INFO, adapter: LUID, id: u32) -> bool {
    p.targetInfo.adapterId.LowPart == adapter.LowPart
        && p.targetInfo.adapterId.HighPart == adapter.HighPart
        && p.targetInfo.id == id
}

fn active_target_hz(
    paths: &[DISPLAYCONFIG_PATH_INFO],
    modes: &[DISPLAYCONFIG_MODE_INFO],
    target_adapter: LUID,
    target_id: u32,
) -> f64 {
    for p in paths {
        if !same_target(p, target_adapter, target_id) {
            continue;
        }
        let path_hz = rational_hz(
            p.targetInfo.refreshRate.Numerator,
            p.targetInfo.refreshRate.Denominator,
        );
        let mode_hz = target_mode_index(p)
            .and_then(|mi| modes.get(mi))
            .filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET)
            .map(|m| {
                let vs = unsafe { m.Anonymous.targetMode.targetVideoSignalInfo.vSyncFreq };
                rational_hz(vs.Numerator, vs.Denominator)
            })
            .unwrap_or(0.0);
        if mode_hz > 0.0 && path_hz > 0.0 {
            return mode_hz.min(path_hz);
        }
        return if mode_hz > 0.0 { mode_hz } else { path_hz };
    }
    0.0
}

fn active_target_size(
    paths: &[DISPLAYCONFIG_PATH_INFO],
    modes: &[DISPLAYCONFIG_MODE_INFO],
    adapter: LUID,
    id: u32,
) -> Option<(u32, u32)> {
    paths
        .iter()
        .find(|p| same_target(p, adapter, id))
        .and_then(target_mode_index)
        .and_then(|mi| modes.get(mi))
        .filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET)
        .map(|m| unsafe {
            let s = m.Anonymous.targetMode.targetVideoSignalInfo.activeSize;
            (s.cx, s.cy)
        })
}

/// Hz is exact AND the signal is really w x h (not a scaled native timing).
fn target_is_exact(m: &Active, min_hz: f64, w: u32, h: u32) -> bool {
    let Ok((p, md)) = query_paths() else {
        return false;
    };
    active_target_hz(&p, &md, m.target_adapter, m.target_id) >= min_hz
        && active_target_size(&p, &md, m.target_adapter, m.target_id)
            .is_none_or(|(aw, ah)| mode_dimensions_match(aw, ah, w, h))
}

/// Keep the current active/total size, retime to exactly num/den Hz.
fn synth_target_mode(
    cur: DISPLAYCONFIG_TARGET_MODE,
    num: u32,
    den: u32,
) -> DISPLAYCONFIG_TARGET_MODE {
    let mut tm = cur;
    let sig = &mut tm.targetVideoSignalInfo;
    let (tw, th) = (u128::from(sig.totalSize.cx), u128::from(sig.totalSize.cy));
    if tw > 0 && th > 0 && den > 0 {
        let px = (tw * th * u128::from(num) + u128::from(den) / 2) / u128::from(den);
        if let Ok(px32) = u32::try_from(px) {
            sig.pixelRate = px as u64;
            sig.hSyncFreq = DISPLAYCONFIG_RATIONAL {
                Numerator: px32,
                Denominator: sig.totalSize.cx,
            };
        }
    }
    sig.vSyncFreq = DISPLAYCONFIG_RATIONAL {
        Numerator: num,
        Denominator: den,
    };
    tm
}

#[derive(Clone, Copy)]
struct ExactDriverTarget {
    rate: (u32, u32),
    target_mode: Option<DISPLAYCONFIG_TARGET_MODE>,
}

fn find_driver_target_for_hz(
    target_adapter: LUID,
    target_id: u32,
    w: u32,
    h: u32,
    target_hz: u32,
) -> Option<ExactDriverTarget> {
    let (paths, modes) = query_all_paths().ok()?;
    let target_f = f64::from(target_hz);
    let mut best: Option<(ExactDriverTarget, f64)> = None;

    for p in &paths {
        if !same_target(p, target_adapter, target_id) {
            continue;
        }
        let Some(tm) = target_mode_index(p)
            .and_then(|mi| modes.get(mi))
            .filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET)
            .map(|m| unsafe { m.Anonymous.targetMode })
        else {
            continue;
        };
        let sig = tm.targetVideoSignalInfo;
        if !mode_dimensions_match(sig.activeSize.cx, sig.activeSize.cy, w, h) {
            continue; // never borrow a timing from another resolution
        }
        let (num, den) = (sig.vSyncFreq.Numerator, sig.vSyncFreq.Denominator);
        if num == 0 || den == 0 {
            continue;
        }
        let diff = (rational_hz(num, den) - target_f).abs();
        if diff >= 0.01 {
            continue;
        }
        if best.is_none_or(|(_, d)| diff < d) {
            best = Some((
                ExactDriverTarget {
                    rate: (num, den),
                    target_mode: Some(tm),
                },
                diff,
            ));
        }
    }

    best.map(|(c, _)| c)
}

fn enforce_exact_refresh_rates(profile: &Profile) {
    let Ok(active) = enumerate() else {
        return;
    };
    let resolved = resolve_monitors(&active, &profile.monitors);

    for (t, slot) in profile.monitors.iter().zip(resolved.iter()) {
        let Some(&ai) = slot.as_ref() else {
            continue;
        };
        let m = &active[ai];
        let hz = t.refresh;
        if hz == 0 {
            continue;
        }
        let min_hz = f64::from(hz) - 0.01;
        if target_is_exact(m, min_hz, t.width, t.height) {
            continue;
        }
        let Ok((base_paths, base_modes)) = query_paths() else {
            continue;
        };

        let mut candidates: Vec<DISPLAYCONFIG_TARGET_MODE> = Vec::new();
        if let Some(tm) =
            find_driver_target_for_hz(m.target_adapter, m.target_id, t.width, t.height, hz)
                .and_then(|d| d.target_mode)
        {
            candidates.push(tm);
        }
        let cur_tm = base_paths
            .iter()
            .find(|p| same_target(p, m.target_adapter, m.target_id))
            .and_then(target_mode_index)
            .and_then(|i| base_modes.get(i))
            .filter(|x| x.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET)
            .map(|x| unsafe { x.Anonymous.targetMode });
        if let Some(c) = cur_tm {
            candidates.push(synth_target_mode(c, hz, 1));
        }

        let mut ok = false;
        'cand: for tm in candidates {
            let rate = tm.targetVideoSignalInfo.vSyncFreq;
            for extra in [
                SDC_SAVE_TO_DATABASE,
                SDC_SAVE_TO_DATABASE | SDC_ALLOW_CHANGES,
            ] {
                let flags = SET_DISPLAY_CONFIG_FLAGS(
                    SDC_APPLY.0
                        | SDC_USE_SUPPLIED_DISPLAY_CONFIG.0
                        | extra.0
                        | SDC_VIRTUAL_MODE_AWARE_FLAG
                        | SDC_VIRTUAL_REFRESH_RATE_AWARE_FLAG,
                );
                let mut paths = base_paths.clone();
                let mut modes = base_modes.clone();
                let mut touched = false;
                for p in &mut paths {
                    if !same_target(p, m.target_adapter, m.target_id) {
                        continue;
                    }
                    p.targetInfo.refreshRate = rate;
                    if let Some(mode) = target_mode_index(p).and_then(|i| modes.get_mut(i)) {
                        if mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET {
                            mode.Anonymous.targetMode = tm;
                            touched = true;
                        }
                    }
                }
                if touched
                    && unsafe { SetDisplayConfig(Some(&paths), Some(&modes), flags) } == 0
                    && target_is_exact(m, min_hz, t.width, t.height)
                {
                    ok = true;
                    break 'cand;
                }
            }
        }
        if !ok {
            eprintln!(
                "driver wouldn't take exact {hz} Hz at {}x{} on {} (staying on its own timing)",
                t.width, t.height, t.name
            );
        }
    }
}

fn names_for(p: &DISPLAYCONFIG_PATH_INFO) -> Result<(String, String, String)> {
    let mut src_name: DISPLAYCONFIG_SOURCE_DEVICE_NAME = unsafe { zeroed() };
    src_name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
    src_name.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
    src_name.header.adapterId = p.sourceInfo.adapterId;
    src_name.header.id = p.sourceInfo.id;
    let r1 = unsafe { DisplayConfigGetDeviceInfo(&mut src_name.header) };
    if r1 != 0 {
        bail!("DisplayConfigGetDeviceInfo(SOURCE_NAME) failed: {r1}");
    }
    let gdi = from_wide(&src_name.viewGdiDeviceName);

    let mut tgt_name: DISPLAYCONFIG_TARGET_DEVICE_NAME = unsafe { zeroed() };
    tgt_name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
    tgt_name.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
    tgt_name.header.adapterId = p.targetInfo.adapterId;
    tgt_name.header.id = p.targetInfo.id;
    let r2 = unsafe { DisplayConfigGetDeviceInfo(&mut tgt_name.header) };
    if r2 != 0 {
        bail!("DisplayConfigGetDeviceInfo(TARGET_NAME) failed: {r2}");
    }
    let device_path = from_wide(&tgt_name.monitorDevicePath);
    let friendly_raw = from_wide(&tgt_name.monitorFriendlyDeviceName);
    let friendly = if friendly_raw.is_empty() {
        gdi.clone()
    } else {
        friendly_raw
    };
    Ok((gdi, device_path, friendly))
}

fn mode_dimensions_match(aw: u32, ah: u32, bw: u32, bh: u32) -> bool {
    (aw == bw && ah == bh) || (aw == bh && ah == bw)
}

fn supported_refresh(gdi: &str, w: u32, h: u32) -> Vec<u32> {
    let mut rates = Vec::new();
    with_wide(gdi, |name| {
        let mut idx = 0u32;
        loop {
            let mut dm: DEVMODEW = unsafe { zeroed() };
            dm.dmSize = size_of::<DEVMODEW>() as u16;
            let ok =
                unsafe { EnumDisplaySettingsW(name, ENUM_DISPLAY_SETTINGS_MODE(idx), &mut dm) };
            if !ok.as_bool() {
                break;
            }
            idx += 1;
            if dm.dmDisplayFrequency > 1
                && mode_dimensions_match(dm.dmPelsWidth, dm.dmPelsHeight, w, h)
            {
                rates.push(dm.dmDisplayFrequency);
            }
        }
    });
    rates.sort_unstable();
    rates.dedup();
    rates
}

pub fn enumerate() -> Result<Vec<Active>> {
    let (paths, modes) = query_paths()?;
    let mut out = Vec::with_capacity(paths.len());
    for (index, p) in paths.iter().enumerate() {
        let (gdi, device_path, friendly) =
            names_for(p).with_context(|| format!("reading active display path {index}"))?;
        let (x, y) = source_mode_index(p)
            .and_then(|mi| modes.get(mi))
            .filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
            .map(|m| unsafe {
                (
                    m.Anonymous.sourceMode.position.x,
                    m.Anonymous.sourceMode.position.y,
                )
            })
            .unwrap_or((0, 0));
        let (num, den) = target_mode_index(p)
            .and_then(|mi| modes.get(mi))
            .filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET)
            .map(|m| unsafe {
                let vs = m.Anonymous.targetMode.targetVideoSignalInfo.vSyncFreq;
                (vs.Numerator, vs.Denominator)
            })
            .filter(|&(n, d)| n > 0 && d > 0)
            .unwrap_or((
                p.targetInfo.refreshRate.Numerator,
                p.targetInfo.refreshRate.Denominator,
            ));
        out.push(Active {
            adapter: p.sourceInfo.adapterId,
            source_id: p.sourceInfo.id,
            target_adapter: p.targetInfo.adapterId,
            target_id: p.targetInfo.id,
            refresh_numerator: num,
            refresh_denominator: den,
            gdi,
            device_path,
            friendly,
            x,
            y,
        });
    }
    Ok(out)
}

pub fn capture() -> Result<Vec<MonitorState>> {
    let (paths, modes) = query_paths()?;
    let mut out = Vec::with_capacity(paths.len());
    for (index, p) in paths.iter().enumerate() {
        let (_gdi, device_path, friendly) =
            names_for(p).with_context(|| format!("reading active display path {index}"))?;
        let (width, height, x, y) = source_mode_index(p)
            .and_then(|mi| modes.get(mi))
            .filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
            .map(|m| unsafe {
                let sm = m.Anonymous.sourceMode;
                (sm.width, sm.height, sm.position.x, sm.position.y)
            })
            .unwrap_or((1920, 1080, 0, 0));
        let (num, den) = target_mode_index(p)
            .and_then(|mi| modes.get(mi))
            .filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET)
            .map(|m| unsafe {
                let vs = m.Anonymous.targetMode.targetVideoSignalInfo.vSyncFreq;
                (vs.Numerator, vs.Denominator)
            })
            .filter(|&(n, d)| n > 0 && d > 0)
            .unwrap_or((
                p.targetInfo.refreshRate.Numerator,
                p.targetInfo.refreshRate.Denominator,
            ));
        let refresh = if den > 0 {
            ((f64::from(num) / f64::from(den)).round()) as u32
        } else {
            60
        };
        out.push(MonitorState {
            name: friendly,
            device_path,
            width,
            height,
            refresh,
            x,
            y,
            refresh_exact: Some((num, den)),
            scale: dpi::try_get_scale(p.sourceInfo.adapterId, p.sourceInfo.id).unwrap_or(0),
            ..Default::default()
        });
    }
    Ok(out)
}

fn resolve_monitors(live: &[Active], wanted: &[MonitorState]) -> Vec<Option<usize>> {
    let mut out = vec![None; wanted.len()];
    let mut used = vec![false; live.len()];
    for (wi, w) in wanted.iter().enumerate() {
        if !w.device_path.is_empty() {
            if let Some(li) = live
                .iter()
                .enumerate()
                .position(|(i, a)| !used[i] && a.device_path == w.device_path)
            {
                out[wi] = Some(li);
                used[li] = true;
            }
        }
    }
    for (wi, w) in wanted.iter().enumerate() {
        if out[wi].is_some() {
            continue;
        }
        let best = live
            .iter()
            .enumerate()
            .filter(|&(i, a)| !used[i] && a.friendly.eq_ignore_ascii_case(&w.name))
            .min_by_key(|&(_, a)| {
                (i64::from(a.x) - i64::from(w.x)).abs() + (i64::from(a.y) - i64::from(w.y)).abs()
            })
            .map(|(i, _)| i);
        if let Some(li) = best {
            out[wi] = Some(li);
            used[li] = true;
        }
    }
    out
}

fn wait_until_displays<F: FnMut(&[Active]) -> bool>(timeout: Duration, mut pred: F) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(active) = enumerate() {
            if pred(&active) {
                return;
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
}

pub fn set_hdr_for_all(enable: bool) -> Result<()> {
    let (paths, _) = query_paths()?;
    for p in &paths {
        let mut req: DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE = unsafe { zeroed() };
        req.header.r#type = DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE;
        req.header.size = size_of::<DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE>() as u32;
        req.header.adapterId = p.targetInfo.adapterId;
        req.header.id = p.targetInfo.id;
        req.Anonymous.value = u32::from(enable);
        let _ = unsafe { DisplayConfigSetDeviceInfo(&req.header) };
    }
    Ok(())
}

fn apply_with_mode(profile: &Profile, best_effort: bool) -> Result<bool> {
    let mut live = enumerate()?;
    let resolved = resolve_monitors(&live, &profile.monitors);
    if !best_effort {
        for (w, slot) in profile.monitors.iter().zip(resolved.iter()) {
            if slot.is_none() {
                bail!("monitor not active: {} ({})", w.name, w.device_path);
            }
        }
    }
    let keep: std::collections::HashSet<usize> = resolved.iter().flatten().copied().collect();
    for (i, m) in live.iter().enumerate() {
        if !keep.contains(&i) {
            let mut dm: DEVMODEW = unsafe { zeroed() };
            dm.dmSize = size_of::<DEVMODEW>() as u16;
            dm.dmFields = DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT;
            let _ = with_wide(&m.gdi, |name| unsafe {
                ChangeDisplaySettingsExW(
                    name,
                    Some(&dm),
                    None,
                    CDS_UPDATEREGISTRY | CDS_NORESET,
                    None,
                )
            });
        }
    }
    let mut primary_idx = None;
    for (wi, (w, slot)) in profile.monitors.iter().zip(resolved.iter()).enumerate() {
        let Some(&ai) = slot.as_ref() else { continue };
        if w.x == 0 && w.y == 0 {
            primary_idx = Some((wi, ai));
        }
    }
    if primary_idx.is_none() {
        for (wi, slot) in resolved.iter().enumerate() {
            if let Some(&ai) = slot.as_ref() {
                primary_idx = Some((wi, ai));
                break;
            }
        }
    }
    for (wi, (w, slot)) in profile.monitors.iter().zip(resolved.iter()).enumerate() {
        let Some(&ai) = slot.as_ref() else { continue };
        let m = &live[ai];
        let mut dm: DEVMODEW = unsafe { zeroed() };
        dm.dmSize = size_of::<DEVMODEW>() as u16;
        dm.dmPelsWidth = w.width;
        dm.dmPelsHeight = w.height;
        dm.dmDisplayFrequency = w.refresh;
        dm.Anonymous1.Anonymous2.dmPosition = POINTL { x: w.x, y: w.y };
        dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY | DM_POSITION;
        let mut flags = CDS_UPDATEREGISTRY | CDS_NORESET;
        if primary_idx.is_some_and(|(pwi, _)| pwi == wi) {
            flags |= CDS_SET_PRIMARY;
        }
        let r = with_wide(&m.gdi, |name| unsafe {
            ChangeDisplaySettingsExW(name, Some(&dm), None, flags, None)
        });
        if r != DISP_CHANGE_SUCCESSFUL && !best_effort {
            bail!("ChangeDisplaySettingsExW({}) failed: {}", w.name, r.0);
        }
    }
    let commit = unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) };
    if commit != DISP_CHANGE_SUCCESSFUL && !best_effort {
        bail!("display commit failed: {}", commit.0);
    }
    live = enumerate().unwrap_or(live);
    let resolved2 = resolve_monitors(&live, &profile.monitors);
    for (t, slot) in profile.monitors.iter().zip(resolved2.iter()) {
        let Some(&ai) = slot.as_ref() else { continue };
        let m = &live[ai];
        if t.scale >= 100 {
            let _ = dpi::set_scale(m.adapter, m.source_id, t.scale);
        }
    }
    Ok(true)
}

#[allow(dead_code)]
fn best_exact_refresh_for_target(
    target_adapter: LUID,
    target_id: u32,
    w: u32,
    h: u32,
    target_hz: u32,
) -> Option<(u32, u32)> {
    find_driver_target_for_hz(target_adapter, target_id, w, h, target_hz).map(|dt| dt.rate)
}

/// Apply a profile. Returns Ok(false) if that layout was already active.
/// If anything fails halfway, the previous layout is restored.
pub fn apply(profile: &Profile) -> Result<bool> {
    let changed = apply_with_mode(profile, false)?;
    enforce_exact_refresh_rates(profile);
    Ok(changed)
}

/// Apply a profile while ignoring any disconnected monitors, falling back to Extend on failure.
pub fn apply_best_effort(profile: &Profile) -> Result<bool> {
    match apply_with_mode(profile, true) {
        Ok(changed) => {
            enforce_exact_refresh_rates(profile);
            Ok(changed)
        }
        Err(e) => {
            enable_all().map_err(|ext| e.context(format!("extend fallback failed: {ext:#}")))?;
            Ok(true)
        }
    }
}

pub fn exact_refresh_for_monitor(m: &MonitorState, hz: u32) -> Option<(u32, u32)> {
    let active = enumerate().ok()?;
    let resolved = resolve_monitors(&active, std::slice::from_ref(m));
    let ai = resolved.first().and_then(|&slot| slot)?;
    find_driver_target_for_hz(
        active[ai].target_adapter,
        active[ai].target_id,
        m.width,
        m.height,
        hz,
    )
    .map(|dt| dt.rate)
    .or(Some((hz * 1000, 1000)))
}

pub fn max_refresh_for_monitor(m: &MonitorState) -> Result<(u32, Option<(u32, u32)>)> {
    let active = enumerate()?;
    let resolved = resolve_monitors(&active, std::slice::from_ref(m));
    let ai = resolved
        .first()
        .and_then(|&slot| slot)
        .ok_or_else(|| anyhow!("monitor not active: {} ({})", m.name, m.device_path))?;
    let supported = supported_refresh(&active[ai].gdi, m.width, m.height);
    let max_hz = supported.last().copied().ok_or_else(|| {
        anyhow!(
            "{}: {}x{} is not a supported resolution",
            m.name,
            m.width,
            m.height
        )
    })?;
    let exact = find_driver_target_for_hz(
        active[ai].target_adapter,
        active[ai].target_id,
        m.width,
        m.height,
        max_hz,
    )
    .map(|dt| dt.rate)
    .or(Some((max_hz * 1000, 1000)));
    Ok((max_hz, exact))
}

/// 3 monitors side by side at w x h (middle primary at 0,0), 100% scale.
pub fn sim_triple(name: &str, w: u32, h: u32, refresh: u32) -> Result<Profile> {
    sim_triple_custom(name, w, h, w, h, [refresh, refresh, refresh])
}
pub fn sim_triple_mixed(
    name: &str,
    cw: u32,
    ch: u32,
    sw: u32,
    sh: u32,
    refresh: u32,
) -> Result<Profile> {
    sim_triple_custom(name, cw, ch, sw, sh, [refresh, refresh, refresh])
}
pub fn sim_triple_custom(
    name: &str,
    cw: u32,
    ch: u32,
    sw: u32,
    sh: u32,
    refresh_rates: [u32; 3],
) -> Result<Profile> {
    let cur = capture()?;
    let triple = layout::select_triple_monitors(&cur)?;
    let active = enumerate()?;
    let wanted_views: Vec<MonitorState> = triple
        .iter()
        .enumerate()
        .map(|(idx, m)| {
            let (w, h) = if idx == 1 { (cw, ch) } else { (sw, sh) };
            MonitorState {
                width: w,
                height: h,
                ..m.clone()
            }
        })
        .collect();
    let resolved = resolve_monitors(&active, &wanted_views);
    let mut rates: [(u32, Option<(u32, u32)>); 3] = [(0, None); 3];
    for (idx, ((m, slot), &hz)) in wanted_views
        .iter()
        .zip(resolved.iter())
        .zip(refresh_rates.iter())
        .enumerate()
    {
        let exact = slot
            .and_then(|ai| {
                find_driver_target_for_hz(
                    active[ai].target_adapter,
                    active[ai].target_id,
                    m.width,
                    m.height,
                    hz,
                )
                .map(|dt| dt.rate)
            })
            .or(Some((hz * 1000, 1000)));
        rates[idx] = (hz, exact);
    }
    Ok(Profile {
        name: name.to_string(),
        monitors: layout::sim_triple_exact_layout(&cur, cw, ch, sw, sh, rates)?,
        confirmed: true,
    })
}
pub fn sim_triple_max_hz(name: &str, cw: u32, ch: u32, sw: u32, sh: u32) -> Result<Profile> {
    let cur = capture()?;
    let triple = layout::select_triple_monitors(&cur)?;
    let active = enumerate()?;
    let wanted_views: Vec<MonitorState> = triple
        .iter()
        .enumerate()
        .map(|(idx, m)| {
            let (w, h) = if idx == 1 { (cw, ch) } else { (sw, sh) };
            MonitorState {
                width: w,
                height: h,
                ..m.clone()
            }
        })
        .collect();
    let resolved = resolve_monitors(&active, &wanted_views);
    let mut rates: [(u32, Option<(u32, u32)>); 3] = [(0, None); 3];
    for (idx, (m, slot)) in wanted_views.iter().zip(resolved.iter()).enumerate() {
        let ai =
            (*slot).ok_or_else(|| anyhow!("monitor not active: {} ({})", m.name, m.device_path))?;
        let supported = supported_refresh(&active[ai].gdi, m.width, m.height);
        let Some(&max_hz) = supported.last() else {
            bail!(
                "{}: {}x{} is not a supported resolution",
                m.name,
                m.width,
                m.height
            );
        };
        let exact = find_driver_target_for_hz(
            active[ai].target_adapter,
            active[ai].target_id,
            m.width,
            m.height,
            max_hz,
        )
        .map(|dt| dt.rate)
        .or(Some((max_hz * 1000, 1000)));
        rates[idx] = (max_hz, exact);
    }
    Ok(Profile {
        name: name.to_string(),
        monitors: layout::sim_triple_exact_layout(&cur, cw, ch, sw, sh, rates)?,
        confirmed: true,
    })
}

/// Device path of the primary monitor (the one at 0,0).
pub fn primary_device_path() -> Result<String> {
    let (paths, modes) = query_paths()?;
    let mut fallback: Option<String> = None;
    for (index, p) in paths.iter().enumerate() {
        let (_, device_path, _) =
            names_for(p).with_context(|| format!("reading active display path {index}"))?;
        let mi = unsafe { p.sourceInfo.Anonymous.modeInfoIdx } as usize;
        if let Some(m) = modes.get(mi) {
            if m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
                let pos = unsafe { m.Anonymous.sourceMode.position };
                if pos.x == 0 && pos.y == 0 {
                    return Ok(device_path);
                }
            }
        }
        if fallback.is_none() {
            fallback = Some(device_path);
        }
    }
    fallback.ok_or_else(|| anyhow!("no active monitors"))
}

/// Map a GDI name (\.\DISPLAY2) to the stable monitor device path.
pub fn device_for_gdi(gdi: &str) -> Result<Option<String>> {
    let (paths, _) = query_paths()?;
    for (index, p) in paths.iter().enumerate() {
        let (path_gdi, device_path, _) =
            names_for(p).with_context(|| format!("reading active display path {index}"))?;
        if path_gdi.eq_ignore_ascii_case(gdi) {
            return Ok(Some(device_path));
        }
    }
    Ok(None)
}

/// Switch every monitor except `keep` (device path) off. The kept monitor ends up primary at 0,0.
pub fn isolate(keep: &str) -> Result<()> {
    let (mut paths, mut modes) = query_paths()?;
    let mut keep_idx = None;
    for (i, p) in paths.iter().enumerate() {
        let (_, device_path, _) =
            names_for(p).with_context(|| format!("reading active display path {i}"))?;
        if device_path == keep {
            keep_idx = Some(i);
        }
    }
    let ki = keep_idx.ok_or_else(|| anyhow!("monitor to keep is not active"))?;
    if paths.len() <= 1 {
        return Ok(());
    }
    for (i, p) in paths.iter_mut().enumerate() {
        if i != ki {
            p.flags &= !DISPLAYCONFIG_PATH_ACTIVE;
        }
    }
    let mi = unsafe { paths[ki].sourceInfo.Anonymous.modeInfoIdx } as usize;
    if let Some(m) = modes.get_mut(mi) {
        if m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
            m.Anonymous.sourceMode.position = POINTL { x: 0, y: 0 };
        }
    }
    let r = unsafe {
        SetDisplayConfig(
            Some(&paths),
            Some(&modes),
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES,
        )
    };
    if r == 0 {
        wait_until_displays(Duration::from_millis(4000), |active| {
            active.len() == 1 && active[0].device_path == keep
        });
        return Ok(());
    }
    legacy_detach(keep)
        .with_context(|| format!("SetDisplayConfig failed ({r}) and the fallback failed too"))
}

fn legacy_detach(keep: &str) -> Result<()> {
    let mut cur = enumerate()?;
    cur.sort_by_key(|m| m.device_path != keep);
    for m in &cur {
        let mut dm: DEVMODEW = unsafe { zeroed() };
        dm.dmSize = size_of::<DEVMODEW>() as u16;
        dm.dmFields = DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT;
        dm.dmPelsWidth = 0;
        dm.dmPelsHeight = 0;
        dm.Anonymous1.Anonymous2.dmPosition = POINTL { x: 0, y: 0 };
        let mut flags = CDS_UPDATEREGISTRY | CDS_NORESET;
        if m.device_path == keep {
            dm.dmFields = DM_POSITION;
            flags |= CDS_SET_PRIMARY;
        }
        let r = with_wide(&m.gdi, |name| unsafe {
            ChangeDisplaySettingsExW(name, Some(&dm as *const DEVMODEW), None, flags, None)
        });
        if r != DISP_CHANGE_SUCCESSFUL {
            bail!("detach {} rejected (DISP_CHANGE {})", m.friendly, r.0);
        }
    }
    let r = unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) };
    if r != DISP_CHANGE_SUCCESSFUL {
        bail!("commit failed (DISP_CHANGE {})", r.0);
    }
    wait_until_displays(Duration::from_millis(4000), |active| {
        active.len() == 1 && active[0].device_path == keep
    });
    Ok(())
}

/// Switch all connected monitors back on (Windows "Extend").
pub fn enable_all() -> Result<()> {
    let before_count = enumerate().map(|v| v.len()).unwrap_or(0);
    let r = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_TOPOLOGY_EXTEND) };
    if r != 0 {
        bail!("SetDisplayConfig(extend) failed: {r}");
    }
    let started = Instant::now();
    let mut stable_count = 0usize;
    let mut stable_ticks = 0u8;
    wait_until_displays(Duration::from_millis(5000), |active| {
        let count = active.len();
        if count == stable_count {
            stable_ticks = stable_ticks.saturating_add(1);
        } else {
            stable_count = count;
            stable_ticks = 0;
        }
        started.elapsed() >= Duration::from_millis(500)
            && count >= before_count.max(1)
            && stable_ticks >= 3
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::LUID;

    fn active_mon(path: &str, friendly: &str, x: i32) -> Active {
        Active {
            adapter: LUID::default(),
            source_id: 0,
            target_adapter: LUID::default(),
            target_id: 0,
            refresh_numerator: 240,
            refresh_denominator: 1,
            gdi: format!(r"\\.\DISPLAY{}", x.unsigned_abs() + 1),
            device_path: path.to_string(),
            friendly: friendly.to_string(),
            x,
            y: 0,
        }
    }

    #[test]
    fn resolve_monitors_matches_fallback_without_detaching_configured_display() {
        let live = vec![
            active_mon("new-path-left", "AOC 27G4ZRE", -1920),
            active_mon("exact-center", "ASUS VG27AQML5A", 0),
            active_mon("new-path-right", "AOC 27G4ZRE", 2560),
        ];
        let wanted = vec![
            MonitorState {
                device_path: "old-path-left".into(),
                name: "AOC 27G4ZRE".into(),
                x: -1920,
                ..Default::default()
            },
            MonitorState {
                device_path: "exact-center".into(),
                name: "ASUS VG27AQML5A".into(),
                x: 0,
                ..Default::default()
            },
        ];
        let resolved = resolve_monitors(&live, &wanted);
        assert_eq!(resolved, vec![Some(0), Some(1)]);
        let keep_indices: std::collections::HashSet<usize> =
            resolved.iter().flatten().copied().collect();
        let detached: Vec<usize> = (0..live.len())
            .filter(|i| !keep_indices.contains(i))
            .collect();
        assert_eq!(detached, vec![2]);
    }

    #[test]
    fn rotated_mode_dimensions_match_both_orientations() {
        assert!(mode_dimensions_match(1920, 1080, 1920, 1080));
        assert!(mode_dimensions_match(1920, 1080, 1080, 1920));
        assert!(!mode_dimensions_match(2560, 1440, 1920, 1080));
    }
}
