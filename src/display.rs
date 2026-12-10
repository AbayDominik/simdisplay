//! Capture / apply monitor layouts (position, resolution, refresh, scale).
//! Monitors stay enabled; only their modes/positions/scaling change.
use crate::dpi;
use crate::layout;
pub use crate::layout::{MonitorState, Profile};
use anyhow::{anyhow, bail, Context, Result};
use std::mem::{size_of, zeroed};
use std::{thread, time::Duration};
use windows::core::PCWSTR;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{HWND, LUID, POINTL};
use windows::Win32::Graphics::Gdi::*;

pub struct Active {
    pub adapter: LUID,
    pub source_id: u32,
    pub gdi: String,
    pub device_path: String,
    pub friendly: String,
}

pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn query_paths() -> Result<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm)
            .ok()
            .context("GetDisplayConfigBufferSizes")?;
        let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = vec![zeroed(); np as usize];
        let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = vec![zeroed(); nm as usize];
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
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

/// (gdi name, stable monitor device path, friendly name) for a path.
fn names_for(p: &DISPLAYCONFIG_PATH_INFO) -> Result<(String, String, String)> {
    unsafe {
        let mut s: DISPLAYCONFIG_SOURCE_DEVICE_NAME = zeroed();
        s.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        s.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
        s.header.adapterId = p.sourceInfo.adapterId;
        s.header.id = p.sourceInfo.id;
        let result =
            DisplayConfigGetDeviceInfo(&mut s as *mut _ as *mut DISPLAYCONFIG_DEVICE_INFO_HEADER);
        if result != 0 {
            bail!("reading source display name failed ({result})");
        }
        let mut t: DISPLAYCONFIG_TARGET_DEVICE_NAME = zeroed();
        t.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        t.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
        t.header.adapterId = p.targetInfo.adapterId;
        t.header.id = p.targetInfo.id;
        let result =
            DisplayConfigGetDeviceInfo(&mut t as *mut _ as *mut DISPLAYCONFIG_DEVICE_INFO_HEADER);
        if result != 0 {
            bail!("reading target display name failed ({result})");
        }
        Ok((
            from_wide(&s.viewGdiDeviceName),
            from_wide(&t.monitorDevicePath),
            from_wide(&t.monitorFriendlyDeviceName),
        ))
    }
}

pub fn enumerate() -> Result<Vec<Active>> {
    let (paths, _) = query_paths()?;
    let mut out = Vec::new();
    for (index, p) in paths.iter().enumerate() {
        let (gdi, device_path, friendly) =
            names_for(p).with_context(|| format!("reading active display path {index}"))?;
        out.push(Active {
            adapter: p.sourceInfo.adapterId,
            source_id: p.sourceInfo.id,
            gdi,
            device_path,
            friendly,
        });
    }
    Ok(out)
}

/// Snapshot of the current layout, sorted left to right.
pub fn capture() -> Result<Vec<MonitorState>> {
    let mut v = Vec::new();
    for m in enumerate()? {
        let name = to_wide(&m.gdi);
        let mut dm: DEVMODEW = unsafe { zeroed() };
        dm.dmSize = size_of::<DEVMODEW>() as u16;
        let ok =
            unsafe { EnumDisplaySettingsW(PCWSTR(name.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm) };
        if !ok.as_bool() {
            bail!("EnumDisplaySettings failed for {}", m.gdi);
        }
        let pos = unsafe { dm.Anonymous1.Anonymous2.dmPosition };
        v.push(MonitorState {
            device_path: m.device_path.clone(),
            name: m.friendly.clone(),
            x: pos.x,
            y: pos.y,
            width: dm.dmPelsWidth,
            height: dm.dmPelsHeight,
            refresh: dm.dmDisplayFrequency,
            scale: dpi::get_scale(m.adapter, m.source_id)?,
        });
    }
    if v.is_empty() {
        bail!("no active monitors found");
    }
    v.sort_by_key(|m| m.x);
    Ok(v)
}

/// Refresh rates the monitor offers at exactly w x h.
pub fn supported_refresh(gdi: &str, w: u32, h: u32) -> Vec<u32> {
    let name = to_wide(gdi);
    let mut out: Vec<u32> = Vec::new();
    let mut i = 0u32;
    loop {
        let mut dm: DEVMODEW = unsafe { zeroed() };
        dm.dmSize = size_of::<DEVMODEW>() as u16;
        let ok = unsafe {
            EnumDisplaySettingsW(
                PCWSTR(name.as_ptr()),
                ENUM_DISPLAY_SETTINGS_MODE(i),
                &mut dm,
            )
        };
        if !ok.as_bool() {
            break;
        }
        if dm.dmPelsWidth == w && dm.dmPelsHeight == h && !out.contains(&dm.dmDisplayFrequency) {
            out.push(dm.dmDisplayFrequency);
        }
        i += 1;
    }
    out.sort_unstable();
    out
}

fn apply_inner(profile: &Profile) -> Result<()> {
    let mut cur = enumerate()?;
    // some wanted monitors are switched off (isolated)? turn everything back on first
    if profile
        .monitors
        .iter()
        .any(|t| !cur.iter().any(|c| c.device_path == t.device_path))
    {
        enable_all()?;
        cur = enumerate()?;
    }
    let mut plan = Vec::new();
    for t in &profile.monitors {
        let m = cur
            .iter()
            .find(|c| c.device_path == t.device_path)
            .ok_or_else(|| anyhow!("monitor not active: {} ({})", t.name, t.device_path))?;
        plan.push((m, t));
    }

    // 0) validate every mode BEFORE touching anything
    for (m, t) in &plan {
        let rates = supported_refresh(&m.gdi, t.width, t.height);
        if rates.is_empty() {
            bail!(
                "{}: {}x{} is not a supported resolution",
                t.name,
                t.width,
                t.height
            );
        }
        if !rates.iter().any(|&r| r.abs_diff(t.refresh) <= 1) {
            bail!(
                "{}: {}x{} @{}Hz not supported. Refresh rates available at that resolution: {:?}",
                t.name,
                t.width,
                t.height,
                t.refresh,
                rates
            );
        }
    }

    // 1) queue mode + position changes for every monitor (nothing happens yet)
    for (m, t) in &plan {
        let mut dm: DEVMODEW = unsafe { zeroed() };
        dm.dmSize = size_of::<DEVMODEW>() as u16;
        dm.dmFields = DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
        dm.dmPelsWidth = t.width;
        dm.dmPelsHeight = t.height;
        dm.dmDisplayFrequency = t.refresh;
        dm.Anonymous1.Anonymous2.dmPosition = POINTL { x: t.x, y: t.y };
        let mut flags = CDS_UPDATEREGISTRY | CDS_NORESET;
        if t.x == 0 && t.y == 0 {
            flags |= CDS_SET_PRIMARY;
        }
        let name = to_wide(&m.gdi);
        let r = unsafe {
            ChangeDisplaySettingsExW(
                PCWSTR(name.as_ptr()),
                Some(&dm as *const DEVMODEW),
                HWND::default(),
                flags,
                None,
            )
        };
        if r != DISP_CHANGE_SUCCESSFUL {
            bail!(
                "{}: {}x{}@{} rejected (DISP_CHANGE {})",
                t.name,
                t.width,
                t.height,
                t.refresh,
                r.0
            );
        }
    }

    // 2) commit all of them at once
    let r = unsafe {
        ChangeDisplaySettingsExW(PCWSTR::null(), None, HWND::default(), CDS_TYPE(0), None)
    };
    if r != DISP_CHANGE_SUCCESSFUL {
        bail!("commit failed (DISP_CHANGE {})", r.0);
    }
    thread::sleep(Duration::from_millis(2000));

    // 3) scaling, after the new resolutions are live
    let cur = enumerate()?;
    for t in &profile.monitors {
        let m = cur
            .iter()
            .find(|c| c.device_path == t.device_path)
            .ok_or_else(|| anyhow!("monitor vanished after mode change: {}", t.name))?;
        dpi::set_scale(m.adapter, m.source_id, t.scale)
            .with_context(|| format!("scaling {}", t.name))?;
    }
    Ok(())
}

/// Apply a profile. Returns Ok(false) if that layout was already active.
/// If anything fails halfway, the previous layout is restored.
pub fn apply(profile: &Profile) -> Result<bool> {
    let before = capture()?;
    if layout::same_layout(&before, &profile.monitors) {
        return Ok(false);
    }
    match apply_inner(profile) {
        Ok(()) => Ok(true),
        Err(e) => {
            if let Err(rollback) = apply_inner(&Profile {
                name: "rollback".into(),
                monitors: before,
            }) {
                return Err(e.context(format!("rollback also failed: {rollback:#}")));
            }
            Err(e)
        }
    }
}

/// 3 monitors side by side at w x h (middle primary at 0,0), 100% scale.
pub fn sim_triple(name: &str, w: u32, h: u32, refresh: u32) -> Result<Profile> {
    let cur = capture()?;
    Ok(Profile {
        name: name.to_string(),
        monitors: layout::sim_triple_layout(&cur, w, h, refresh)?,
    })
}

// ---------------------------------------------------------------------------
// Turning monitors off / on (like Win+P "PC screen only" / "Extend")
// ---------------------------------------------------------------------------

/// Device path of the primary monitor (the one at 0,0).
pub fn primary_device_path() -> Result<String> {
    let cur = capture()?;
    cur.iter()
        .find(|m| m.x == 0 && m.y == 0)
        .or_else(|| cur.first())
        .map(|m| m.device_path.clone())
        .ok_or_else(|| anyhow!("no active monitors"))
}

/// Map a GDI name (\\.\DISPLAY2) to the stable monitor device path.
pub fn device_for_gdi(gdi: &str) -> Result<Option<String>> {
    Ok(enumerate()?
        .into_iter()
        .find(|a| a.gdi.eq_ignore_ascii_case(gdi))
        .map(|a| a.device_path))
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
    // the only remaining monitor must sit at 0,0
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
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES | SDC_SAVE_TO_DATABASE,
        )
    };
    if r == 0 {
        thread::sleep(Duration::from_millis(1500));
        return Ok(());
    }
    legacy_detach(keep)
        .with_context(|| format!("SetDisplayConfig failed ({r}) and the fallback failed too"))
}

/// Fallback: detach via ChangeDisplaySettingsEx (width = height = 0).
fn legacy_detach(keep: &str) -> Result<()> {
    let cur = enumerate()?;
    for m in &cur {
        let mut dm: DEVMODEW = unsafe { zeroed() };
        dm.dmSize = size_of::<DEVMODEW>() as u16;
        dm.dmFields = DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT;
        dm.dmPelsWidth = 0;
        dm.dmPelsHeight = 0;
        dm.Anonymous1.Anonymous2.dmPosition = POINTL { x: 0, y: 0 };
        let mut flags = CDS_UPDATEREGISTRY | CDS_NORESET;
        if m.device_path == keep {
            // keep it: only move it to 0,0 and make it primary
            dm.dmFields = DM_POSITION;
            flags |= CDS_SET_PRIMARY;
        }
        let name = to_wide(&m.gdi);
        let r = unsafe {
            ChangeDisplaySettingsExW(
                PCWSTR(name.as_ptr()),
                Some(&dm as *const DEVMODEW),
                HWND::default(),
                flags,
                None,
            )
        };
        if r != DISP_CHANGE_SUCCESSFUL {
            bail!("detach {} rejected (DISP_CHANGE {})", m.friendly, r.0);
        }
    }
    let r = unsafe {
        ChangeDisplaySettingsExW(PCWSTR::null(), None, HWND::default(), CDS_TYPE(0), None)
    };
    if r != DISP_CHANGE_SUCCESSFUL {
        bail!("commit failed (DISP_CHANGE {})", r.0);
    }
    thread::sleep(Duration::from_millis(1500));
    Ok(())
}

/// Switch all connected monitors back on (Windows "Extend").
pub fn enable_all() -> Result<()> {
    let r = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_TOPOLOGY_EXTEND) };
    if r != 0 {
        bail!("SetDisplayConfig(extend) failed: {r}");
    }
    thread::sleep(Duration::from_millis(2500));
    Ok(())
}
