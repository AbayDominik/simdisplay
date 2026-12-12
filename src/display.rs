//! Capture / apply monitor layouts (position, resolution, refresh, scale).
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
use windows::Win32::Foundation::{HWND, LUID, POINTL};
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

fn get_hdr_state(adapter_id: windows::Win32::Foundation::LUID, source_id: u32) -> Option<bool> {
    use windows::Win32::Devices::Display::{
        DisplayConfigGetDeviceInfo, DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
        DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO,
    };
    unsafe {
        let mut info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                size: std::mem::size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
                adapterId: adapter_id,
                id: source_id,
            },
            ..std::mem::zeroed()
        };
        if DisplayConfigGetDeviceInfo(&mut info.header) == 0 {
            let enabled = (info.Anonymous.value & 0x2) != 0;
            Some(enabled)
        } else {
            None
        }
    }
}

fn set_hdr_state(adapter_id: windows::Win32::Foundation::LUID, source_id: u32, enable: bool) {
    use windows::Win32::Devices::Display::{
        DisplayConfigSetDeviceInfo, DISPLAYCONFIG_DEVICE_INFO_HEADER,
        DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE, DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE,
    };
    unsafe {
        let mut req = DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE,
                size: std::mem::size_of::<DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE>() as u32,
                adapterId: adapter_id,
                id: source_id,
            },
            ..std::mem::zeroed()
        };
        if enable {
            req.Anonymous.value |= 0x1;
        }
        let _ = DisplayConfigSetDeviceInfo(&req.header);
    }
}

pub fn set_hdr_for_all(enable: bool) -> Result<()> {
    let (paths, _) = query_paths()?;
    for p in &paths {
        set_hdr_state(p.targetInfo.adapterId, p.targetInfo.id, enable);
    }
    Ok(())
}

pub fn enumerate() -> Result<Vec<Active>> {
    let (paths, modes) = query_paths()?;
    let mut out = Vec::new();
    for (index, p) in paths.iter().enumerate() {
        let (gdi, device_path, friendly) =
            names_for(p).with_context(|| format!("reading active display path {index}"))?;
        let mi = unsafe { p.sourceInfo.Anonymous.modeInfoIdx } as usize;
        let (x, y) = if let Some(m) = modes.get(mi) {
            if m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
                let pos = unsafe { m.Anonymous.sourceMode.position };
                (pos.x, pos.y)
            } else {
                (0, 0)
            }
        } else {
            (0, 0)
        };
        out.push(Active {
            adapter: p.sourceInfo.adapterId,
            source_id: p.sourceInfo.id,
            target_adapter: p.targetInfo.adapterId,
            target_id: p.targetInfo.id,
            refresh_numerator: p.targetInfo.refreshRate.Numerator,
            refresh_denominator: p.targetInfo.refreshRate.Denominator,
            gdi,
            device_path,
            friendly,
            x,
            y,
        });
    }
    Ok(out)
}

/// Snapshot of the current layout, sorted left to right.
pub fn capture() -> Result<Vec<MonitorState>> {
    let mut v = Vec::new();
    for m in enumerate()? {
        let mut dm: DEVMODEW = unsafe { zeroed() };
        dm.dmSize = size_of::<DEVMODEW>() as u16;
        let ok = with_wide(&m.gdi, |name| unsafe {
            EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS, &mut dm)
        });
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
            scale: dpi::get_scale_or_default(m.adapter, m.source_id),
            refresh_exact: Some((m.refresh_numerator, m.refresh_denominator)),
            orientation: unsafe { dm.Anonymous1.Anonymous2.dmDisplayOrientation.0 },
            hdr: get_hdr_state(m.target_adapter, m.target_id),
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
    with_wide(gdi, |name| {
        let mut out: Vec<u32> = Vec::new();
        let mut i = 0u32;
        loop {
            let mut dm: DEVMODEW = unsafe { zeroed() };
            dm.dmSize = size_of::<DEVMODEW>() as u16;
            let ok = unsafe { EnumDisplaySettingsW(name, ENUM_DISPLAY_SETTINGS_MODE(i), &mut dm) };
            if !ok.as_bool() {
                break;
            }
            if dm.dmPelsWidth == w && dm.dmPelsHeight == h && !out.contains(&dm.dmDisplayFrequency)
            {
                out.push(dm.dmDisplayFrequency);
            }
            i += 1;
        }
        out.sort_unstable();
        out
    })
}

fn wait_until_displays<F>(timeout: Duration, mut predicate: F)
where
    F: FnMut(&[Active]) -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(active) = enumerate() {
            if predicate(&active) {
                thread::sleep(Duration::from_millis(120));
                return;
            }
        }
        if Instant::now() >= deadline {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn resolve_monitors(list: &[Active], wanted: &[MonitorState]) -> Vec<Option<usize>> {
    let mut used = vec![false; list.len()];
    let mut resolved = vec![None; wanted.len()];

    // 1) Exact stable device_path match
    for (wi, t) in wanted.iter().enumerate() {
        if let Some((ai, _)) = list.iter().enumerate().find(|(ai, c)| {
            !used[*ai] && !t.device_path.is_empty() && c.device_path == t.device_path
        }) {
            used[ai] = true;
            resolved[wi] = Some(ai);
        }
    }

    // 2) Unique friendly-name match among remaining monitors
    for (wi, t) in wanted.iter().enumerate() {
        if resolved[wi].is_some() || t.name.is_empty() {
            continue;
        }
        let matches: Vec<usize> = list
            .iter()
            .enumerate()
            .filter(|(ai, c)| !used[*ai] && c.friendly.eq_ignore_ascii_case(&t.name))
            .map(|(ai, _)| ai)
            .collect();
        if matches.len() == 1 {
            used[matches[0]] = true;
            resolved[wi] = Some(matches[0]);
        }
    }

    // 3) Left-to-right (x, y) position fallback for identical monitors (e.g., re-cabled ports)
    let mut remaining_targets: Vec<usize> = (0..wanted.len())
        .filter(|&wi| resolved[wi].is_none())
        .collect();
    remaining_targets.sort_by_key(|&wi| (wanted[wi].x, wanted[wi].y, wi));
    for wi in remaining_targets {
        let t = &wanted[wi];
        let same_name = list
            .iter()
            .enumerate()
            .filter(|(ai, c)| {
                !used[*ai] && !t.name.is_empty() && c.friendly.eq_ignore_ascii_case(&t.name)
            })
            .min_by_key(|(_, c)| (c.x, c.y))
            .map(|(ai, _)| ai);
        let chosen = same_name.or_else(|| {
            if t.name.is_empty() {
                list.iter()
                    .enumerate()
                    .filter(|(ai, _)| !used[*ai])
                    .min_by_key(|(_, c)| (c.x, c.y))
                    .map(|(ai, _)| ai)
            } else {
                None
            }
        });
        if let Some(ai) = chosen {
            used[ai] = true;
            resolved[wi] = Some(ai);
        }
    }

    resolved
}

fn apply_inner(profile: &Profile, ignore_missing: bool) -> Result<()> {
    let (mut wanted_monitors, mut primary_idx) =
        layout::normalize_primary_origin(&profile.monitors)?;
    let mut cur = enumerate()?;
    if resolve_monitors(&cur, &wanted_monitors)
        .iter()
        .any(Option::is_none)
    {
        enable_all()?;
        cur = enumerate()?;
    }
    let mut resolved = resolve_monitors(&cur, &wanted_monitors);
    if ignore_missing && resolved.iter().any(Option::is_none) {
        let present: Vec<MonitorState> = wanted_monitors
            .iter()
            .zip(resolved.iter())
            .filter_map(|(t, slot)| slot.map(|_| t.clone()))
            .collect();
        if present.is_empty() {
            return Ok(());
        }
        let (norm, norm_primary) = layout::normalize_primary_origin(&present)?;
        wanted_monitors = norm;
        primary_idx = norm_primary;
        resolved = resolve_monitors(&cur, &wanted_monitors);
    }
    let mut plan = Vec::with_capacity(wanted_monitors.len());
    for (idx, (t, slot)) in wanted_monitors.iter().zip(resolved.iter()).enumerate() {
        let mi =
            (*slot).ok_or_else(|| anyhow!("monitor not active: {} ({})", t.name, t.device_path))?;
        plan.push((&cur[mi], t, idx == primary_idx));
    }

    // 0) validate every mode BEFORE touching anything (skip full mode scan if already active)
    let mut needs_mode_commit = cur.len() != wanted_monitors.len();
    for (m, t, is_primary) in &plan {
        let mut cur_dm: DEVMODEW = unsafe { zeroed() };
        cur_dm.dmSize = size_of::<DEVMODEW>() as u16;
        let has_cur = with_wide(&m.gdi, |name| unsafe {
            EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS, &mut cur_dm).as_bool()
        });
        let cur_pos = unsafe { cur_dm.Anonymous1.Anonymous2.dmPosition };
        let already_at_mode = has_cur
            && cur_dm.dmPelsWidth == t.width
            && cur_dm.dmPelsHeight == t.height
            && cur_dm.dmDisplayFrequency.abs_diff(t.refresh) <= 1;
        let already_at_pos = has_cur
            && cur_pos.x == t.x
            && cur_pos.y == t.y
            && (!*is_primary || (cur_pos.x == 0 && cur_pos.y == 0));
        if !already_at_mode || !already_at_pos {
            needs_mode_commit = true;
        }
        if already_at_mode {
            continue;
        }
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

    if needs_mode_commit {
        // 1) queue mode + position changes (primary first, then remaining profile monitors)
        plan.sort_by_key(|(_, _, is_primary)| !*is_primary);
        for (m, t, is_primary) in &plan {
            let mut dm: DEVMODEW = unsafe { zeroed() };
            dm.dmSize = size_of::<DEVMODEW>() as u16;
            dm.dmFields = DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
            dm.dmPelsWidth = t.width;
            dm.dmPelsHeight = t.height;
            dm.dmDisplayFrequency = t.refresh;
            dm.Anonymous1.Anonymous2.dmPosition = POINTL { x: t.x, y: t.y };
            let mut flags = CDS_UPDATEREGISTRY | CDS_NORESET;
            if *is_primary {
                flags |= CDS_SET_PRIMARY;
            }
            let r = with_wide(&m.gdi, |name| unsafe {
                ChangeDisplaySettingsExW(
                    name,
                    Some(&dm as *const DEVMODEW),
                    HWND::default(),
                    flags,
                    None,
                )
            });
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

        // Detach any currently active monitors that are not part of a subset profile
        for extra in cur.iter().filter(|c| {
            !wanted_monitors
                .iter()
                .any(|t| t.device_path == c.device_path)
        }) {
            let mut dm: DEVMODEW = unsafe { zeroed() };
            dm.dmSize = size_of::<DEVMODEW>() as u16;
            dm.dmFields = DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT;
            dm.dmPelsWidth = 0;
            dm.dmPelsHeight = 0;
            dm.Anonymous1.Anonymous2.dmPosition = POINTL { x: 0, y: 0 };
            let r = with_wide(&extra.gdi, |name| unsafe {
                ChangeDisplaySettingsExW(
                    name,
                    Some(&dm as *const DEVMODEW),
                    HWND::default(),
                    CDS_UPDATEREGISTRY | CDS_NORESET,
                    None,
                )
            });
            if r != DISP_CHANGE_SUCCESSFUL {
                bail!("detach {} rejected (DISP_CHANGE {})", extra.friendly, r.0);
            }
        }

        // 2) commit all of them at once
        let r = unsafe {
            ChangeDisplaySettingsExW(PCWSTR::null(), None, HWND::default(), CDS_TYPE(0), None)
        };
        if r != DISP_CHANGE_SUCCESSFUL {
            bail!("commit failed (DISP_CHANGE {})", r.0);
        }
        wait_until_displays(Duration::from_millis(4000), |active| {
            active.len() == wanted_monitors.len()
                && resolve_monitors(active, &wanted_monitors)
                    .iter()
                    .all(Option::is_some)
        });
    }

    // 3) best-effort DPI scaling after the new resolutions are live (never roll back resolution on DPI quirk)
    if let Ok(cur) = enumerate() {
        let resolved_after = resolve_monitors(&cur, &wanted_monitors);
        for (t, slot) in wanted_monitors.iter().zip(resolved_after.iter()) {
            if let Some(mi) = *slot {
                let m = &cur[mi];
                let _ = dpi::set_scale(m.adapter, m.source_id, t.scale);
            }
        }
    }
    Ok(())
}

fn apply_with_mode(profile: &Profile, ignore_missing: bool) -> Result<bool> {
    let before = capture()?;
    let (normalized, _) = layout::normalize_primary_origin(&profile.monitors)?;
    if layout::same_layout(&before, &normalized) {
        return Ok(false);
    }
    match apply_inner(profile, ignore_missing) {
        Ok(()) => Ok(true),
        Err(e) => {
            if let Err(rollback) = apply_inner(
                &Profile {
                    name: "rollback".into(),
                    monitors: before,
                    confirmed: true,
                },
                true,
            ) {
                let _ = enable_all();
                return Err(e.context(format!("rollback also failed: {rollback:#}")));
            }
            Err(e)
        }
    }
}

/// Apply a profile. Returns Ok(false) if that layout was already active.
/// If anything fails halfway, the previous layout is restored.
pub fn apply(profile: &Profile) -> Result<bool> {
    apply_with_mode(profile, false)
}

/// Apply a profile while ignoring any disconnected monitors, falling back to Extend on failure.
pub fn apply_best_effort(profile: &Profile) -> Result<bool> {
    match apply_with_mode(profile, true) {
        Ok(changed) => Ok(changed),
        Err(e) => {
            enable_all().map_err(|ext| e.context(format!("extend fallback failed: {ext:#}")))?;
            Ok(true)
        }
    }
}

/// 3 monitors side by side at w x h (middle primary at 0,0), 100% scale.
pub fn sim_triple(name: &str, w: u32, h: u32, refresh: u32) -> Result<Profile> {
    let cur = capture()?;
    Ok(Profile {
        name: name.to_string(),
        monitors: layout::sim_triple_layout(&cur, w, h, refresh)?,
        confirmed: true,
    })
}
pub fn sim_triple_mixed(
    name: &str,
    cw: u32,
    ch: u32,
    sw: u32,
    sh: u32,
    refresh: u32,
) -> Result<Profile> {
    let cur = capture()?;
    Ok(Profile {
        name: name.to_string(),
        monitors: layout::sim_triple_mixed_layout(&cur, cw, ch, sw, sh, refresh)?,
        confirmed: true,
    })
}

// ---------------------------------------------------------------------------
// Turning monitors off / on (like Win+P "PC screen only" / "Extend")
// ---------------------------------------------------------------------------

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

/// Map a GDI name (\\.\DISPLAY2) to the stable monitor device path.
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
        wait_until_displays(Duration::from_millis(4000), |active| {
            active.len() == 1 && active[0].device_path == keep
        });
        return Ok(());
    }
    legacy_detach(keep)
        .with_context(|| format!("SetDisplayConfig failed ({r}) and the fallback failed too"))
}

/// Fallback: detach via ChangeDisplaySettingsEx (width = height = 0), queueing `keep` first.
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
            // keep it first: only move it to 0,0 and make it primary
            dm.dmFields = DM_POSITION;
            flags |= CDS_SET_PRIMARY;
        }
        let r = with_wide(&m.gdi, |name| unsafe {
            ChangeDisplaySettingsExW(
                name,
                Some(&dm as *const DEVMODEW),
                HWND::default(),
                flags,
                None,
            )
        });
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
        (count > before_count && stable_ticks >= 2)
            || (started.elapsed() >= Duration::from_millis(400) && stable_ticks >= 2)
    });
    Ok(())
}
