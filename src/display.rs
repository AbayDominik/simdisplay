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

fn get_hdr_state(adapter_id: LUID, target_id: u32) -> Option<bool> {
    unsafe {
        let mut info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                size: size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
                adapterId: adapter_id,
                id: target_id,
            },
            ..zeroed()
        };
        if DisplayConfigGetDeviceInfo(&mut info.header) == 0 {
            let enabled = (info.Anonymous.value & 0x2) != 0;
            Some(enabled)
        } else {
            None
        }
    }
}

fn set_hdr_state(adapter_id: LUID, target_id: u32, enable: bool) {
    unsafe {
        let mut req = DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE,
                size: size_of::<DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE>() as u32,
                adapterId: adapter_id,
                id: target_id,
            },
            ..zeroed()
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
        if get_hdr_state(p.targetInfo.adapterId, p.targetInfo.id) != Some(enable) {
            set_hdr_state(p.targetInfo.adapterId, p.targetInfo.id, enable);
            wait_for_hdr_state(p.targetInfo.adapterId, p.targetInfo.id, enable);
        }
    }
    Ok(())
}

fn wait_for_hdr_state(adapter: LUID, target_id: u32, expected: bool) -> bool {
    for _ in 0..6 {
        if get_hdr_state(adapter, target_id) == Some(expected) {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }
    get_hdr_state(adapter, target_id) == Some(expected)
}

pub fn enumerate() -> Result<Vec<Active>> {
    let (paths, modes) = query_paths()?;
    let mut out = Vec::new();
    let mut seen_sources: Vec<(LUID, u32)> = Vec::new();
    for (index, p) in paths.iter().enumerate() {
        let Ok((gdi, device_path, friendly)) = names_for(p) else {
            eprintln!("skipping unreadable active display path {index}");
            continue;
        };
        if seen_sources.contains(&(p.sourceInfo.adapterId, p.sourceInfo.id)) {
            eprintln!("skipping duplicate/clone display path {index} ({friendly} on {gdi})");
            continue;
        }
        seen_sources.push((p.sourceInfo.adapterId, p.sourceInfo.id));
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
            scale: dpi::try_get_scale(m.adapter, m.source_id).unwrap_or(0),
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
fn mode_dimensions_match(mode_w: u32, mode_h: u32, target_w: u32, target_h: u32) -> bool {
    (mode_w == target_w && mode_h == target_h) || (mode_w == target_h && mode_h == target_w)
}

/// Refresh rates the monitor offers at w x h (accounting for rotated 90°/270° mode tables).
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
            if mode_dimensions_match(dm.dmPelsWidth, dm.dmPelsHeight, w, h)
                && !out.contains(&dm.dmDisplayFrequency)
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

    for (wi, t) in wanted.iter().enumerate() {
        if let Some((ai, _)) = list.iter().enumerate().find(|(ai, c)| {
            !used[*ai] && !t.device_path.is_empty() && c.device_path == t.device_path
        }) {
            used[ai] = true;
            resolved[wi] = Some(ai);
        }
    }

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

fn flush_pending_display_changes() {
    unsafe {
        let _ = ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_RESET, None);
    }
}

fn apply_inner(profile: &Profile, ignore_missing: bool, force_commit: bool) -> Result<()> {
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
        plan.push((&cur[mi], t, idx == primary_idx, t.refresh));
    }

    // 0) validate every mode BEFORE touching anything (snap frequency to driver-supported mode)
    let mut needs_mode_commit = force_commit || cur.len() != wanted_monitors.len();
    for (m, t, is_primary, target_hz) in &mut plan {
        let mut cur_dm: DEVMODEW = unsafe { zeroed() };
        cur_dm.dmSize = size_of::<DEVMODEW>() as u16;
        let has_cur = with_wide(&m.gdi, |name| unsafe {
            EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS, &mut cur_dm).as_bool()
        });
        let cur_pos = unsafe { cur_dm.Anonymous1.Anonymous2.dmPosition };
        let cur_orientation = unsafe { cur_dm.Anonymous1.Anonymous2.dmDisplayOrientation.0 };
        let already_at_mode = has_cur
            && cur_dm.dmPelsWidth == t.width
            && cur_dm.dmPelsHeight == t.height
            && cur_dm.dmDisplayFrequency.abs_diff(t.refresh) <= 1
            && cur_orientation == t.orientation;
        let already_at_pos = has_cur
            && cur_pos.x == t.x
            && cur_pos.y == t.y
            && (!*is_primary || (cur_pos.x == 0 && cur_pos.y == 0));
        if !already_at_mode || !already_at_pos {
            needs_mode_commit = true;
        }
        if already_at_mode {
            *target_hz = cur_dm.dmDisplayFrequency;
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
        let Some(snapped) = rates
            .iter()
            .copied()
            .min_by_key(|&r| r.abs_diff(t.refresh))
            .filter(|&r| r.abs_diff(t.refresh) <= 2)
        else {
            bail!(
                "{}: {}x{} @{}Hz not supported. Refresh rates available at that resolution: {:?}",
                t.name,
                t.width,
                t.height,
                t.refresh,
                rates
            );
        };
        *target_hz = snapped;
    }

    if needs_mode_commit {
        // 1) queue mode + position + orientation changes (primary first)
        plan.sort_by_key(|(_, _, is_primary, _)| !*is_primary);
        for (m, t, is_primary, target_hz) in &plan {
            let mut dm: DEVMODEW = unsafe { zeroed() };
            dm.dmSize = size_of::<DEVMODEW>() as u16;
            dm.dmFields = DM_POSITION
                | DM_PELSWIDTH
                | DM_PELSHEIGHT
                | DM_DISPLAYFREQUENCY
                | DM_DISPLAYORIENTATION;
            dm.dmPelsWidth = t.width;
            dm.dmPelsHeight = t.height;
            dm.dmDisplayFrequency = *target_hz;
            dm.Anonymous1.Anonymous2.dmPosition = POINTL { x: t.x, y: t.y };
            dm.Anonymous1.Anonymous2.dmDisplayOrientation =
                DEVMODE_DISPLAY_ORIENTATION(t.orientation);
            let mut flags = CDS_UPDATEREGISTRY | CDS_NORESET;
            if *is_primary {
                flags |= CDS_SET_PRIMARY;
            }
            let r = with_wide(&m.gdi, |name| unsafe {
                ChangeDisplaySettingsExW(name, Some(&dm as *const DEVMODEW), None, flags, None)
            });
            if r != DISP_CHANGE_SUCCESSFUL {
                flush_pending_display_changes();
                bail!(
                    "{}: {}x{}@{} rejected (DISP_CHANGE {})",
                    t.name,
                    t.width,
                    t.height,
                    target_hz,
                    r.0
                );
            }
        }

        // Detach any currently active monitors that are not part of a subset profile
        let resolved_indices: std::collections::HashSet<usize> =
            resolved.iter().flatten().copied().collect();
        for (idx, extra) in cur.iter().enumerate() {
            if resolved_indices.contains(&idx) {
                continue;
            }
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
                    None,
                    CDS_UPDATEREGISTRY | CDS_NORESET,
                    None,
                )
            });
            if r != DISP_CHANGE_SUCCESSFUL {
                flush_pending_display_changes();
                bail!("detach {} rejected (DISP_CHANGE {})", extra.friendly, r.0);
            }
        }

        // 2) commit all of them at once
        let r = unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) };
        if r != DISP_CHANGE_SUCCESSFUL {
            flush_pending_display_changes();
            bail!("commit failed (DISP_CHANGE {})", r.0);
        }
        wait_until_displays(Duration::from_millis(4000), |active| {
            active.len() == wanted_monitors.len()
                && resolve_monitors(active, &wanted_monitors)
                    .iter()
                    .all(Option::is_some)
        });

        // Verify live resolution/position after commit; if an exclusive-fullscreen game
        // (e.g. stretched 1280x960) finished releasing late and reset the mode, re-commit once.
        if let Ok(live) = capture() {
            let mut wanted_without_hdr = wanted_monitors.clone();
            for m in &mut wanted_without_hdr {
                m.hdr = None;
            }
            if !layout::same_layout(&live, &wanted_without_hdr) {
                thread::sleep(Duration::from_millis(200));
                for (m, t, is_primary, target_hz) in &plan {
                    let mut dm: DEVMODEW = unsafe { zeroed() };
                    dm.dmSize = size_of::<DEVMODEW>() as u16;
                    dm.dmFields = DM_POSITION
                        | DM_PELSWIDTH
                        | DM_PELSHEIGHT
                        | DM_DISPLAYFREQUENCY
                        | DM_DISPLAYORIENTATION;
                    dm.dmPelsWidth = t.width;
                    dm.dmPelsHeight = t.height;
                    dm.dmDisplayFrequency = *target_hz;
                    dm.Anonymous1.Anonymous2.dmPosition = POINTL { x: t.x, y: t.y };
                    dm.Anonymous1.Anonymous2.dmDisplayOrientation =
                        DEVMODE_DISPLAY_ORIENTATION(t.orientation);
                    let mut flags = CDS_UPDATEREGISTRY | CDS_NORESET;
                    if *is_primary {
                        flags |= CDS_SET_PRIMARY;
                    }
                    let _ = with_wide(&m.gdi, |name| unsafe {
                        ChangeDisplaySettingsExW(
                            name,
                            Some(&dm as *const DEVMODEW),
                            None,
                            flags,
                            None,
                        )
                    });
                }
                let _ = unsafe {
                    ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None)
                };
                wait_until_displays(Duration::from_millis(2000), |active| {
                    active.len() == wanted_monitors.len()
                        && resolve_monitors(active, &wanted_monitors)
                            .iter()
                            .all(Option::is_some)
                });
            }
        }
    }

    // 3) best-effort DPI scaling & HDR state after resolutions are live
    if let Ok(cur) = enumerate() {
        let resolved_after = resolve_monitors(&cur, &wanted_monitors);
        for (t, slot) in wanted_monitors.iter().zip(resolved_after.iter()) {
            if let Some(mi) = *slot {
                let m = &cur[mi];
                if t.scale > 0 {
                    if let Err(e) = dpi::set_scale(m.adapter, m.source_id, t.scale) {
                        eprintln!("DPI scale {}% failed for {}: {e:#}", t.scale, t.name);
                    }
                }
                if let Some(want_hdr) = t.hdr {
                    if get_hdr_state(m.target_adapter, m.target_id) != Some(want_hdr) {
                        set_hdr_state(m.target_adapter, m.target_id, want_hdr);
                        if !wait_for_hdr_state(m.target_adapter, m.target_id, want_hdr) {
                            eprintln!("HDR change to {want_hdr} did not settle for {}", t.name);
                        }
                    }
                }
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
    match apply_inner(profile, ignore_missing, false) {
        Ok(()) => Ok(true),
        Err(e) => {
            if let Err(rollback) = apply_inner(
                &Profile {
                    name: "rollback".into(),
                    monitors: before,
                    confirmed: true,
                },
                true,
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

pub fn max_refresh_for_monitor(m: &MonitorState) -> Result<u32> {
    let active = enumerate()?;
    let resolved = resolve_monitors(&active, std::slice::from_ref(m));
    let ai = resolved
        .first()
        .and_then(|&slot| slot)
        .ok_or_else(|| anyhow!("monitor not active: {} ({})", m.name, m.device_path))?;
    let supported = supported_refresh(&active[ai].gdi, m.width, m.height);
    supported.last().copied().ok_or_else(|| {
        anyhow!(
            "{}: {}x{} is not a supported resolution",
            m.name,
            m.width,
            m.height
        )
    })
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
pub fn sim_triple_custom(
    name: &str,
    cw: u32,
    ch: u32,
    sw: u32,
    sh: u32,
    refresh_rates: [u32; 3],
) -> Result<Profile> {
    let cur = capture()?;
    Ok(Profile {
        name: name.to_string(),
        monitors: layout::sim_triple_custom_layout(&cur, cw, ch, sw, sh, refresh_rates)?,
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
    let mut rates = [0u32; 3];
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
        rates[idx] = max_hz;
    }
    Ok(Profile {
        name: name.to_string(),
        monitors: layout::sim_triple_custom_layout(&cur, cw, ch, sw, sh, rates)?,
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
