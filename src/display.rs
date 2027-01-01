//! Capture / apply monitor layouts (position, resolution, refresh, scale, orientation, HDR).
use crate::dpi;
use crate::layout;
pub use crate::layout::{MonitorState, Profile};
use anyhow::{anyhow, bail, Context, Result};
use std::mem::{size_of, zeroed};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

static DISPLAY_OP_LOCK: Mutex<()> = Mutex::new(());
static WARNINGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

const DISPLAY_OP_MUTEX_TIMEOUT_MS: u32 = 30_000;

struct DisplayOpGuard {
    _local: std::sync::MutexGuard<'static, ()>,
    os_mutex: HANDLE,
}

impl Drop for DisplayOpGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.os_mutex);
            let _ = CloseHandle(self.os_mutex);
        }
    }
}

/// Serializes display mutations both in-process (`DISPLAY_OP_LOCK`) and across tray/CLI
/// processes (`Local\SimDisplayDisplayOp`).
/// Lock order is strictly `DISPLAY_SEQ_LOCK` -> `DISPLAY_OP_LOCK` -> OS mutex -> `Shared` mutex.
fn lock_display_op() -> Result<DisplayOpGuard> {
    let local = DISPLAY_OP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let handle = unsafe { CreateMutexW(None, false, w!("Local\\SimDisplayDisplayOp")) }
        .context("could not create display operation mutex")?;
    let wait = unsafe { WaitForSingleObject(handle, DISPLAY_OP_MUTEX_TIMEOUT_MS) };
    if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
        Ok(DisplayOpGuard {
            _local: local,
            os_mutex: handle,
        })
    } else {
        unsafe {
            let _ = CloseHandle(handle);
        }
        bail!("timed out waiting for another Sim Display process to finish changing displays");
    }
}

fn record_warning(msg: String) {
    eprintln!("{msg}");
    let mut w = WARNINGS.lock().unwrap_or_else(|e| e.into_inner());
    if w.len() >= 32 {
        w.remove(0);
    }
    w.push(msg);
}

/// Take any non-fatal display warnings (e.g. DPI scaling or HDR) recorded since the last call.
pub fn drain_warnings() -> Vec<String> {
    let mut w = WARNINGS.lock().unwrap_or_else(|e| e.into_inner());
    std::mem::take(&mut *w)
}
use std::{
    thread,
    time::{Duration, Instant},
};
use windows::core::{w, PCWSTR};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, LUID, POINTL, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

/// How far below the requested refresh rate still counts as "exact enough".
/// 0.1 Hz accepts EDID timings like 299.953 Hz for a 300 Hz request. Set this to
/// 0.01 if you have a custom 300.000 Hz mode and want it forced strictly.
const HZ_TOLERANCE: f64 = 0.1;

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
        // ERROR_GEN_FAILURE (31) is transient while the GPU driver rebuilds display paths
        // (Surround enter/exit, adapter restart, mode switches), so give it a moment to settle.
        let mut gen_failures = 0u32;
        for _ in 0..16 {
            let (mut np, mut nm) = (0u32, 0u32);
            let sizes = GetDisplayConfigBufferSizes(flags, &mut np, &mut nm);
            if sizes == windows::Win32::Foundation::ERROR_GEN_FAILURE && gen_failures < 8 {
                gen_failures += 1;
                thread::sleep(Duration::from_millis(150));
                continue;
            }
            sizes.ok().context("GetDisplayConfigBufferSizes")?;
            let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = vec![zeroed(); np as usize];
            let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = vec![zeroed(); nm as usize];
            let err = QueryDisplayConfig(
                flags,
                &mut np,
                paths.as_mut_ptr(),
                &mut nm,
                modes.as_mut_ptr(),
                None,
            );
            if err == windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER {
                continue;
            }
            if err == windows::Win32::Foundation::ERROR_GEN_FAILURE && gen_failures < 8 {
                gen_failures += 1;
                thread::sleep(Duration::from_millis(150));
                continue;
            }
            err.ok().context("QueryDisplayConfig")?;
            paths.truncate(np as usize);
            modes.truncate(nm as usize);
            return Ok((paths, modes));
        }
        bail!("QueryDisplayConfig buffer size kept changing");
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

/// SetDisplayConfig must be told about virtual-mode-aware paths, otherwise paths we
/// queried with the virtual-mode flags get rejected. Derived from the paths themselves.
fn sdc_virtual_flags(paths: &[DISPLAYCONFIG_PATH_INFO]) -> u32 {
    if paths
        .iter()
        .any(|p| (p.flags & DISPLAYCONFIG_PATH_SUPPORT_VIRTUAL_MODE_FLAG) != 0)
    {
        SDC_VIRTUAL_MODE_AWARE_FLAG | SDC_VIRTUAL_REFRESH_RATE_AWARE_FLAG
    } else {
        0
    }
}

fn mode_index(flags: u32, raw: u32) -> Option<usize> {
    if (flags & DISPLAYCONFIG_PATH_SUPPORT_VIRTUAL_MODE_FLAG) != 0 {
        let idx = (raw >> 16) & 0xFFFF;
        (idx != 0xFFFF).then_some(idx as usize)
    } else {
        (raw != u32::MAX).then_some(raw as usize)
    }
}

fn source_mode_index(p: &DISPLAYCONFIG_PATH_INFO) -> Option<usize> {
    mode_index(p.flags, unsafe { p.sourceInfo.Anonymous.modeInfoIdx })
}

fn target_mode_index(p: &DISPLAYCONFIG_PATH_INFO) -> Option<usize> {
    mode_index(p.flags, unsafe { p.targetInfo.Anonymous.modeInfoIdx })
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

/// Active size of the signal actually sent to the monitor (not the desktop size).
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

fn exact_target_rate(t: &MonitorState, hz: u32) -> Option<(u32, u32)> {
    match t.refresh_exact {
        Some((num, den)) if num > 0 && den > 0 => Some((num, den)),
        _ if hz > 0 => Some((hz, 1)),
        _ => None,
    }
}

fn rate_matches(actual_hz: f64, target_f: f64, has_exact: bool) -> bool {
    if has_exact {
        (actual_hz - target_f).abs() <= HZ_TOLERANCE
    } else {
        actual_hz >= target_f - HZ_TOLERANCE
    }
}

/// Hz matches target AND the signal really is w x h (not a scaled native timing).
fn target_is_exact(m: &Active, target_f: f64, has_exact: bool, w: u32, h: u32) -> bool {
    let Ok((p, md)) = query_paths() else {
        return false;
    };
    rate_matches(
        active_target_hz(&p, &md, m.target_adapter, m.target_id),
        target_f,
        has_exact,
    ) && active_target_size(&p, &md, m.target_adapter, m.target_id)
        .is_none_or(|(aw, ah)| mode_dimensions_match(aw, ah, w, h))
}

fn gcd_u128(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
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
        if let Ok(px64) = u64::try_from(px) {
            sig.pixelRate = px64;
        }
        // hSyncFreq = totalSize.cy * num / den (pixelRate / totalSize.cx), reduced to fit u32.
        let mut h_num = th * u128::from(num);
        let mut h_den = u128::from(den);
        let g = gcd_u128(h_num, h_den);
        if g > 1 {
            h_num /= g;
            h_den /= g;
        }
        while h_num > u128::from(u32::MAX) && h_den > 1 {
            h_num /= 2;
            h_den = (h_den / 2).max(1);
        }
        if let (Ok(hn), Ok(hd)) = (u32::try_from(h_num), u32::try_from(h_den)) {
            sig.hSyncFreq = DISPLAYCONFIG_RATIONAL {
                Numerator: hn,
                Denominator: hd,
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
    target_mode: DISPLAYCONFIG_TARGET_MODE,
}

/// Finds a driver-provided timing at exactly w x h whose refresh is within 0.01 Hz of
/// `target_hz`. Never returns a timing from a different resolution (that is what made
/// 1080p get sent as a 1440p signal and GPU-upscaled).
fn find_driver_target_for_rate_in_all(
    paths: &[DISPLAYCONFIG_PATH_INFO],
    modes: &[DISPLAYCONFIG_MODE_INFO],
    target_adapter: LUID,
    target_id: u32,
    w: u32,
    h: u32,
    target_f: f64,
) -> Option<ExactDriverTarget> {
    let mut best: Option<(ExactDriverTarget, f64)> = None;

    for p in paths {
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
            continue;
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
                    target_mode: tm,
                },
                diff,
            ));
        }
    }

    best.map(|(c, _)| c)
}

fn find_driver_target_in_all(
    paths: &[DISPLAYCONFIG_PATH_INFO],
    modes: &[DISPLAYCONFIG_MODE_INFO],
    target_adapter: LUID,
    target_id: u32,
    w: u32,
    h: u32,
    target_hz: u32,
) -> Option<ExactDriverTarget> {
    find_driver_target_for_rate_in_all(
        paths,
        modes,
        target_adapter,
        target_id,
        w,
        h,
        f64::from(target_hz),
    )
}

fn find_driver_target_for_rate(
    target_adapter: LUID,
    target_id: u32,
    w: u32,
    h: u32,
    target_f: f64,
) -> Option<ExactDriverTarget> {
    let (paths, modes) = query_all_paths().ok()?;
    find_driver_target_for_rate_in_all(&paths, &modes, target_adapter, target_id, w, h, target_f)
}

fn find_driver_target_for_hz(
    target_adapter: LUID,
    target_id: u32,
    w: u32,
    h: u32,
    target_hz: u32,
) -> Option<ExactDriverTarget> {
    find_driver_target_for_rate(target_adapter, target_id, w, h, f64::from(target_hz))
}

/// Tries to get the monitor onto (about) `hz` while keeping the signal at its real
/// resolution. Returns true if the monitor is on an acceptable timing afterwards.
type RefreshCache = std::collections::HashMap<(String, u32, u32), Vec<u32>>;

struct RefreshCacheEntry {
    gdi: String,
    w: u32,
    h: u32,
    rates: Vec<u32>,
}

static REFRESH_CACHE_GEN: AtomicU64 = AtomicU64::new(0);
static REFRESH_CACHE: OnceLock<Mutex<(u64, Vec<RefreshCacheEntry>)>> = OnceLock::new();

pub fn invalidate_refresh_cache() {
    REFRESH_CACHE_GEN.fetch_add(1, Ordering::Release);
}

fn supported_refresh_cached(gdi: &str, w: u32, h: u32) -> Vec<u32> {
    let cache_gen = REFRESH_CACHE_GEN.load(Ordering::Acquire);
    let cache = REFRESH_CACHE.get_or_init(|| Mutex::new((cache_gen, Vec::new())));
    {
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if guard.0 != cache_gen {
            guard.1.clear();
            guard.0 = cache_gen;
        } else if let Some(entry) = guard
            .1
            .iter()
            .find(|e| e.w == w && e.h == h && e.gdi == gdi)
        {
            return entry.rates.clone();
        }
    }
    let rates = supported_refresh(gdi, w, h);
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if guard.0 != cache_gen {
        guard.1.clear();
        guard.0 = cache_gen;
    }
    if let Some(entry) = guard
        .1
        .iter_mut()
        .find(|e| e.w == w && e.h == h && e.gdi == gdi)
    {
        entry.rates.clone_from(&rates);
    } else {
        guard.1.push(RefreshCacheEntry {
            gdi: gdi.to_string(),
            w,
            h,
            rates: rates.clone(),
        });
    }
    rates
}

fn cached_supported_refresh<'a>(
    cache: &'a mut RefreshCache,
    gdi: &str,
    w: u32,
    h: u32,
) -> &'a [u32] {
    cache
        .entry((gdi.to_string(), w, h))
        .or_insert_with(|| supported_refresh_cached(gdi, w, h))
}

fn force_exact_rate(
    m: &Active,
    t: &MonitorState,
    hz: u32,
    refresh_cache: &mut RefreshCache,
) -> bool {
    let Some((num, den)) = exact_target_rate(t, hz) else {
        return true;
    };
    let target_f = rational_hz(num, den);
    let has_exact = t.refresh_exact.is_some_and(|(n, d)| n > 0 && d > 0);
    let approx_hz = target_f.round() as u32;
    let hz_label = if has_exact {
        format!("{target_f:.2}")
    } else {
        approx_hz.to_string()
    };
    if target_is_exact(m, target_f, has_exact, t.width, t.height) {
        return true;
    }
    let supported = cached_supported_refresh(refresh_cache, &m.gdi, t.width, t.height);
    if !supported.iter().any(|&r| r.abs_diff(approx_hz) <= 1) {
        eprintln!(
            "{}x{} @ {hz_label} Hz is not offered by {}, not forcing an exact rate",
            t.width, t.height, t.name
        );
        return false;
    }
    let Ok((base_paths, base_modes)) = query_paths() else {
        return false;
    };

    let mut candidates: Vec<DISPLAYCONFIG_TARGET_MODE> = Vec::new();
    if let Some(dt) =
        find_driver_target_for_rate(m.target_adapter, m.target_id, t.width, t.height, target_f)
    {
        candidates.push(dt.target_mode);
    }
    let cur_tm = base_paths
        .iter()
        .find(|p| same_target(p, m.target_adapter, m.target_id))
        .and_then(target_mode_index)
        .and_then(|i| base_modes.get(i))
        .filter(|x| x.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET)
        .map(|x| unsafe { x.Anonymous.targetMode });
    if let Some(c) = cur_tm {
        candidates.push(synth_target_mode(c, num, den));
    }

    let virt = sdc_virtual_flags(&base_paths);
    for tm in candidates {
        for extra in [
            SDC_SAVE_TO_DATABASE,
            SDC_SAVE_TO_DATABASE | SDC_ALLOW_CHANGES,
        ] {
            let flags = SET_DISPLAY_CONFIG_FLAGS(
                SDC_APPLY.0 | SDC_USE_SUPPLIED_DISPLAY_CONFIG.0 | extra.0 | virt,
            );
            let mut paths = base_paths.clone();
            let mut modes = base_modes.clone();
            if !apply_target_mode_to_paths(
                &mut paths,
                &mut modes,
                m.target_adapter,
                m.target_id,
                tm,
            ) {
                continue;
            }
            let r = unsafe { SetDisplayConfig(Some(&paths), Some(&modes), flags) };
            eprintln!("SDC rc={r} ({hz_label} Hz on {})", t.name);
            if r == 0 && target_is_exact(m, target_f, has_exact, t.width, t.height) {
                return true;
            }
        }
    }
    eprintln!(
        "driver wouldn't take exact {hz_label} Hz at {}x{} on {} (staying on its own timing)",
        t.width, t.height, t.name
    );
    false
}

/// Batch exact-refresh retiming for all monitors in `plan` into a single `SetDisplayConfig`
/// call, falling back per-monitor only for any display that did not settle.
fn apply_target_mode_to_paths(
    paths: &mut [DISPLAYCONFIG_PATH_INFO],
    modes: &mut [DISPLAYCONFIG_MODE_INFO],
    adapter: LUID,
    target_id: u32,
    tm: DISPLAYCONFIG_TARGET_MODE,
) -> bool {
    let rate = tm.targetVideoSignalInfo.vSyncFreq;
    let mut touched = false;
    for p in paths {
        if !same_target(p, adapter, target_id) {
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
    touched
}

fn force_exact_rates_batched(
    plan: &[(&Active, &MonitorState, bool, u32)],
    refresh_cache: &mut RefreshCache,
) {
    struct RetimeItem<'a> {
        active: &'a Active,
        target: &'a MonitorState,
        hz: u32,
        num: u32,
        den: u32,
        target_f: f64,
        has_exact: bool,
    }

    let Ok((base_paths, base_modes)) = query_paths() else {
        return;
    };
    let mut needing: Vec<RetimeItem<'_>> = Vec::new();
    for &(m, t, _, hz) in plan {
        let Some((num, den)) = exact_target_rate(t, hz) else {
            continue;
        };
        let target_f = rational_hz(num, den);
        let has_exact = t.refresh_exact.is_some_and(|(n, d)| n > 0 && d > 0);
        let already_exact =
            rate_matches(
                active_target_hz(&base_paths, &base_modes, m.target_adapter, m.target_id),
                target_f,
                has_exact,
            ) && active_target_size(&base_paths, &base_modes, m.target_adapter, m.target_id)
                .is_some_and(|(w, h)| mode_dimensions_match(w, h, t.width, t.height));
        if !already_exact {
            needing.push(RetimeItem {
                active: m,
                target: t,
                hz,
                num,
                den,
                target_f,
                has_exact,
            });
        }
    }
    if needing.is_empty() {
        return;
    }

    let all_cached = query_all_paths().ok();
    let mut batched_modes: Vec<(&Active, DISPLAYCONFIG_TARGET_MODE)> = Vec::new();
    for item in &needing {
        let approx_hz = item.target_f.round() as u32;
        let supported = cached_supported_refresh(
            refresh_cache,
            &item.active.gdi,
            item.target.width,
            item.target.height,
        );
        if !supported.iter().any(|&r| r.abs_diff(approx_hz) <= 1) {
            continue;
        }
        let driver_tm = all_cached.as_ref().and_then(|(ap, am)| {
            find_driver_target_for_rate_in_all(
                ap,
                am,
                item.active.target_adapter,
                item.active.target_id,
                item.target.width,
                item.target.height,
                item.target_f,
            )
            .map(|dt| dt.target_mode)
        });
        let tm = driver_tm.or_else(|| {
            base_paths
                .iter()
                .find(|p| same_target(p, item.active.target_adapter, item.active.target_id))
                .and_then(target_mode_index)
                .and_then(|i| base_modes.get(i))
                .filter(|x| x.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET)
                .map(|x| synth_target_mode(unsafe { x.Anonymous.targetMode }, item.num, item.den))
        });
        if let Some(tm) = tm {
            batched_modes.push((item.active, tm));
        }
    }

    let mut settled = vec![false; needing.len()];
    if !batched_modes.is_empty() {
        let virt = sdc_virtual_flags(&base_paths);
        for extra in [
            SDC_SAVE_TO_DATABASE,
            SDC_SAVE_TO_DATABASE | SDC_ALLOW_CHANGES,
        ] {
            let flags = SET_DISPLAY_CONFIG_FLAGS(
                SDC_APPLY.0 | SDC_USE_SUPPLIED_DISPLAY_CONFIG.0 | extra.0 | virt,
            );
            let mut paths = base_paths.clone();
            let mut modes = base_modes.clone();
            let mut touched_any = false;
            for &(m, tm) in &batched_modes {
                touched_any |= apply_target_mode_to_paths(
                    &mut paths,
                    &mut modes,
                    m.target_adapter,
                    m.target_id,
                    tm,
                );
            }
            if !touched_any {
                continue;
            }
            let r = unsafe { SetDisplayConfig(Some(&paths), Some(&modes), flags) };
            if r == 0 {
                if let Ok((live_p, live_m)) = query_paths() {
                    for (idx, item) in needing.iter().enumerate() {
                        settled[idx] = rate_matches(
                            active_target_hz(
                                &live_p,
                                &live_m,
                                item.active.target_adapter,
                                item.active.target_id,
                            ),
                            item.target_f,
                            item.has_exact,
                        ) && active_target_size(
                            &live_p,
                            &live_m,
                            item.active.target_adapter,
                            item.active.target_id,
                        )
                        .is_some_and(|(w, h)| {
                            mode_dimensions_match(w, h, item.target.width, item.target.height)
                        });
                    }
                    if settled.iter().all(|&ok| ok) {
                        return;
                    }
                }
            }
        }
    }

    // Fallback per monitor only for displays that still haven't settled.
    for (idx, item) in needing.iter().enumerate() {
        if !settled[idx] {
            force_exact_rate(item.active, item.target, item.hz, refresh_cache);
        }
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

/// Returns `(advanced_color_supported, advanced_color_enabled)` in a single Win32 call.
fn get_hdr_info(adapter_id: LUID, target_id: u32) -> Option<(bool, bool)> {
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
            let supported = (info.Anonymous.value & 0x1) != 0;
            let enabled = (info.Anonymous.value & 0x2) != 0;
            Some((supported, enabled))
        } else {
            None
        }
    }
}

fn get_hdr_state(adapter_id: LUID, target_id: u32) -> Option<bool> {
    get_hdr_info(adapter_id, target_id).map(|(_, enabled)| enabled)
}

fn set_hdr_state_unchecked(adapter_id: LUID, target_id: u32, enable: bool) -> bool {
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
        DisplayConfigSetDeviceInfo(&req.header) == 0
    }
}

fn wait_for_hdr_states(pending: &[(LUID, u32, bool)]) {
    if pending.is_empty() {
        return;
    }
    let deadline = Instant::now() + Duration::from_millis(600);
    loop {
        if pending.iter().all(|&(adapter, target_id, expected)| {
            get_hdr_state(adapter, target_id) == Some(expected)
        }) {
            return;
        }
        if Instant::now() >= deadline {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

pub fn set_hdr_for_all(enable: bool) -> Result<bool> {
    let _guard = lock_display_op()?;
    let (paths, _) = query_paths()?;
    let mut toggled = Vec::new();
    let mut failures = Vec::new();
    for p in &paths {
        let (adapter, target_id) = (p.targetInfo.adapterId, p.targetInfo.id);
        if let Some((true, cur_enabled)) = get_hdr_info(adapter, target_id) {
            if cur_enabled != enable {
                let label = names_for(p)
                    .map(|(_, _, friendly)| friendly)
                    .unwrap_or_else(|_| format!("target {target_id}"));
                if set_hdr_state_unchecked(adapter, target_id, enable) {
                    toggled.push((adapter, target_id, enable, label));
                } else {
                    failures.push(label);
                }
            }
        }
    }
    let wait_targets: Vec<(LUID, u32, bool)> = toggled
        .iter()
        .map(|&(adapter, target_id, expected, _)| (adapter, target_id, expected))
        .collect();
    wait_for_hdr_states(&wait_targets);
    let mut changed = false;
    for (adapter, target_id, expected, label) in toggled {
        if get_hdr_state(adapter, target_id) == Some(expected) {
            changed = true;
        } else {
            failures.push(label);
        }
    }
    if !failures.is_empty() {
        let action = if enable { "enable" } else { "disable" };
        let msg = format!("could not {action} HDR on: {}", failures.join(", "));
        if changed {
            record_warning(msg);
        } else {
            bail!("{msg}");
        }
    }
    Ok(changed)
}

/// Active (non-clone) displays with their GDI name, stable device path and position.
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
        let (x, y) = source_mode_index(p)
            .and_then(|mi| modes.get(mi))
            .filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
            .map(|m| unsafe {
                let pos = m.Anonymous.sourceMode.position;
                (pos.x, pos.y)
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

pub(crate) fn wait_for_active_monitor_count(expected: usize, timeout: Duration) -> bool {
    if expected == 0 {
        return true;
    }
    let deadline = Instant::now() + timeout;
    let mut previous_count = None;
    let mut stable_samples = 0;
    loop {
        if let Ok(active) = enumerate() {
            let count = active.len();
            if count >= expected && previous_count == Some(count) {
                stable_samples += 1;
                if stable_samples >= 2 {
                    return true;
                }
            } else {
                stable_samples = 0;
            }
            previous_count = Some(count);
        } else {
            previous_count = None;
            stable_samples = 0;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn devmode_matches_mode(cur: &DEVMODEW, other: &DEVMODEW) -> bool {
    let cur_orient = unsafe { cur.Anonymous1.Anonymous2.dmDisplayOrientation.0 };
    let other_orient = unsafe { other.Anonymous1.Anonymous2.dmDisplayOrientation.0 };
    cur.dmPelsWidth == other.dmPelsWidth
        && cur.dmPelsHeight == other.dmPelsHeight
        && cur.dmDisplayFrequency == other.dmDisplayFrequency
        && cur_orient == other_orient
}

fn select_capture_devmode(cur: DEVMODEW, reg: Option<DEVMODEW>) -> (DEVMODEW, bool) {
    match reg {
        Some(r) if r.dmPelsWidth > 0 && r.dmPelsHeight > 0 && r.dmDisplayFrequency > 0 => {
            let matches_current = devmode_matches_mode(&cur, &r);
            (r, matches_current)
        }
        _ => (cur, true),
    }
}

fn capture_from_active(
    active: &[Active],
    include_dpi_and_hdr: bool,
    prefer_registry: bool,
) -> Result<Vec<MonitorState>> {
    let mut v = Vec::with_capacity(active.len());
    for m in active {
        let mut cur_dm: DEVMODEW = unsafe { zeroed() };
        cur_dm.dmSize = size_of::<DEVMODEW>() as u16;
        let ok = with_wide(&m.gdi, |name| unsafe {
            EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS, &mut cur_dm)
        });
        if !ok.as_bool() {
            bail!("EnumDisplaySettings failed for {}", m.gdi);
        }
        let reg_dm = if prefer_registry {
            let mut dm: DEVMODEW = unsafe { zeroed() };
            dm.dmSize = size_of::<DEVMODEW>() as u16;
            let ok = with_wide(&m.gdi, |name| unsafe {
                EnumDisplaySettingsW(name, ENUM_REGISTRY_SETTINGS, &mut dm)
            });
            ok.as_bool().then_some(dm)
        } else {
            None
        };
        let (dm, matches_current) = select_capture_devmode(cur_dm, reg_dm);
        let pos = unsafe { dm.Anonymous1.Anonymous2.dmPosition };
        v.push(MonitorState {
            device_path: m.device_path.clone(),
            name: m.friendly.clone(),
            x: pos.x,
            y: pos.y,
            width: dm.dmPelsWidth,
            height: dm.dmPelsHeight,
            refresh: dm.dmDisplayFrequency,
            scale: if include_dpi_and_hdr {
                dpi::try_get_scale(m.adapter, m.source_id).unwrap_or(0)
            } else {
                0
            },
            refresh_exact: matches_current.then_some((m.refresh_numerator, m.refresh_denominator)),
            orientation: unsafe { dm.Anonymous1.Anonymous2.dmDisplayOrientation.0 },
            hdr: if include_dpi_and_hdr {
                get_hdr_state(m.target_adapter, m.target_id)
            } else {
                None
            },
        });
    }
    if v.is_empty() {
        bail!("no active monitors found");
    }
    v.sort_by_key(|m| m.x);
    Ok(v)
}

/// Snapshot of the current layout, sorted left to right.
pub fn capture() -> Result<Vec<MonitorState>> {
    let active = enumerate()?;
    capture_from_active(&active, true, false)
}

/// Snapshot for `revert.json`, preferring persistent registry modes so an exclusive-fullscreen
/// game's temporary resolution does not overwrite the desktop resolution to restore later.
pub fn capture_for_revert() -> Result<Vec<MonitorState>> {
    let active = enumerate()?;
    capture_from_active(&active, true, true)
}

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
    let mut sleep_ms = 25u64;
    loop {
        if let Ok(active) = enumerate() {
            if predicate(&active) {
                return;
            }
        }
        let now = Instant::now();
        if now >= deadline {
            return;
        }
        let wait = Duration::from_millis(sleep_ms).min(deadline.saturating_duration_since(now));
        thread::sleep(wait);
        sleep_ms = (sleep_ms * 2).min(100);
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

/// Queue (CDS_NORESET) mode + position + orientation for one monitor.
fn queue_mode(m: &Active, t: &MonitorState, is_primary: bool, hz: u32) -> DISP_CHANGE {
    let mut dm: DEVMODEW = unsafe { zeroed() };
    dm.dmSize = size_of::<DEVMODEW>() as u16;
    dm.dmFields =
        DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY | DM_DISPLAYORIENTATION;
    dm.dmPelsWidth = t.width;
    dm.dmPelsHeight = t.height;
    dm.dmDisplayFrequency = hz;
    dm.Anonymous1.Anonymous2.dmPosition = POINTL { x: t.x, y: t.y };
    dm.Anonymous1.Anonymous2.dmDisplayOrientation = DEVMODE_DISPLAY_ORIENTATION(t.orientation);
    let mut flags = CDS_UPDATEREGISTRY | CDS_NORESET;
    if is_primary {
        flags |= CDS_SET_PRIMARY;
    }
    with_wide(&m.gdi, |name| unsafe {
        ChangeDisplaySettingsExW(name, Some(&dm as *const DEVMODEW), None, flags, None)
    })
}

/// Queue (CDS_NORESET) detaching one monitor from the active desktop.
fn queue_detach(gdi: &str) -> DISP_CHANGE {
    let mut dm: DEVMODEW = unsafe { zeroed() };
    dm.dmSize = size_of::<DEVMODEW>() as u16;
    dm.dmFields = DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT;
    dm.dmPelsWidth = 0;
    dm.dmPelsHeight = 0;
    dm.Anonymous1.Anonymous2.dmPosition = POINTL { x: 0, y: 0 };
    with_wide(gdi, |name| unsafe {
        ChangeDisplaySettingsExW(
            name,
            Some(&dm as *const DEVMODEW),
            None,
            CDS_UPDATEREGISTRY | CDS_NORESET,
            None,
        )
    })
}

fn commit_mode_plan(
    cur: &[Active],
    resolved_indices: &std::collections::HashSet<usize>,
    plan: &[(&Active, &MonitorState, bool, u32)],
    strict: bool,
) -> Result<()> {
    for (m, t, is_primary, target_hz) in plan {
        let r = queue_mode(m, t, *is_primary, *target_hz);
        if strict && r != DISP_CHANGE_SUCCESSFUL {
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
    for (idx, extra) in cur.iter().enumerate() {
        if resolved_indices.contains(&idx) {
            continue;
        }
        let r = queue_detach(&extra.gdi);
        if strict && r != DISP_CHANGE_SUCCESSFUL {
            flush_pending_display_changes();
            bail!("detach {} rejected (DISP_CHANGE {})", extra.friendly, r.0);
        }
    }
    let r = unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) };
    if r != DISP_CHANGE_SUCCESSFUL {
        flush_pending_display_changes();
        if strict {
            bail!("commit failed (DISP_CHANGE {})", r.0);
        }
    }
    Ok(())
}

fn target_name_for(p: &DISPLAYCONFIG_PATH_INFO) -> Option<(String, String)> {
    unsafe {
        let mut t: DISPLAYCONFIG_TARGET_DEVICE_NAME = zeroed();
        t.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        t.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
        t.header.adapterId = p.targetInfo.adapterId;
        t.header.id = p.targetInfo.id;
        if DisplayConfigGetDeviceInfo(&mut t as *mut _ as *mut DISPLAYCONFIG_DEVICE_INFO_HEADER)
            != 0
        {
            return None;
        }
        Some((
            from_wide(&t.monitorDevicePath),
            from_wide(&t.monitorFriendlyDeviceName),
        ))
    }
}

/// Check physically connected (available) inactive targets against missing wanted monitors.
/// Returns `Ok(true)` if missing monitors might wake via `enable_all_unlocked()`, `Ok(false)` if
/// none are connected, or `Err(...)` (when `strict`) identifying the first disconnected monitor.
fn check_missing_targets_connected(
    active: &[Active],
    wanted: &[MonitorState],
    resolved: &[Option<usize>],
    strict: bool,
) -> Result<bool> {
    let Ok((paths, _)) = query_all_paths() else {
        return Ok(true);
    };
    let mut active_targets = std::collections::HashSet::with_capacity(active.len());
    for slot in resolved.iter().flatten() {
        let m = &active[*slot];
        active_targets.insert((
            m.target_adapter.LowPart,
            m.target_adapter.HighPart,
            m.target_id,
        ));
    }
    let mut seen_targets = std::collections::HashSet::new();
    let mut available: Vec<(String, String)> = Vec::new();
    let mut had_unreadable = false;
    for p in &paths {
        if !p.targetInfo.targetAvailable.as_bool() {
            continue;
        }
        let key = (
            p.targetInfo.adapterId.LowPart,
            p.targetInfo.adapterId.HighPart,
            p.targetInfo.id,
        );
        if active_targets.contains(&key) || !seen_targets.insert(key) {
            continue;
        }
        if let Some(names) = target_name_for(p) {
            available.push(names);
        } else {
            had_unreadable = true;
        }
    }
    let mut used = vec![false; available.len()];
    let mut any_match = false;
    for (t, slot) in wanted.iter().zip(resolved.iter()) {
        if slot.is_some() {
            continue;
        }
        if t.device_path.is_empty() && t.name.is_empty() {
            any_match = true;
            continue;
        }
        let found = (!t.device_path.is_empty())
            .then(|| {
                available
                    .iter()
                    .enumerate()
                    .find(|(i, (dp, _))| !used[*i] && dp == &t.device_path)
                    .map(|(i, _)| i)
            })
            .flatten()
            .or_else(|| {
                (!t.name.is_empty())
                    .then(|| {
                        available
                            .iter()
                            .enumerate()
                            .find(|(i, (_, fr))| !used[*i] && fr.eq_ignore_ascii_case(&t.name))
                            .map(|(i, _)| i)
                    })
                    .flatten()
            });
        if let Some(i) = found {
            used[i] = true;
            any_match = true;
        } else if strict && !had_unreadable {
            bail!("monitor not connected: {} ({})", t.name, t.device_path);
        }
    }
    Ok(any_match || had_unreadable)
}

fn apply_inner(
    profile: &Profile,
    ignore_missing: bool,
    force_commit: bool,
    initial_active: Option<Vec<Active>>,
    refresh_cache: &mut RefreshCache,
) -> Result<Vec<String>> {
    let (mut wanted_monitors, mut primary_idx) =
        layout::normalize_primary_origin(&profile.monitors)?;
    let mut cur = match initial_active {
        Some(active) => active,
        None => enumerate()?,
    };
    let initial_resolved = resolve_monitors(&cur, &wanted_monitors);
    if initial_resolved.iter().any(Option::is_none)
        && check_missing_targets_connected(&cur, &wanted_monitors, &initial_resolved, false)?
    {
        enable_all_unlocked()?;
        cur = enumerate()?;
    }
    let mut resolved = resolve_monitors(&cur, &wanted_monitors);
    let mut missing = Vec::new();
    if ignore_missing && resolved.iter().any(Option::is_none) {
        let mut present = Vec::with_capacity(wanted_monitors.len());
        for (t, slot) in wanted_monitors.iter().zip(resolved.iter()) {
            if slot.is_some() {
                present.push(t.clone());
            } else {
                missing.push(format!("{} ({})", t.name, t.device_path));
            }
        }
        if present.is_empty() {
            bail!("no saved monitors are active: {}", missing.join(", "));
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
        let rates = cached_supported_refresh(refresh_cache, &m.gdi, t.width, t.height);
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
        let resolved_indices: std::collections::HashSet<usize> =
            resolved.iter().flatten().copied().collect();
        // 1) queue mode + position + orientation changes (primary first), detach extras, 2) commit
        plan.sort_by_key(|(_, _, is_primary, _)| !*is_primary);
        commit_mode_plan(&cur, &resolved_indices, &plan, true)?;
        wait_until_displays(Duration::from_millis(4000), |active| {
            active.len() == wanted_monitors.len()
                && resolve_monitors(active, &wanted_monitors)
                    .iter()
                    .all(Option::is_some)
        });

        // Verify live resolution/position/orientation after commit (skipping DPI & HDR
        // queries which are applied in step 3); poll briefly before re-committing so a
        // slow-reporting driver never triggers an unnecessary second full mode switch.
        let mut layout_settled = false;
        let settle_deadline = Instant::now() + Duration::from_millis(200);
        loop {
            if let Ok(live_active) = enumerate() {
                if let Ok(live) = capture_from_active(&live_active, false, false) {
                    if layout::same_layout_mode(&live, &wanted_monitors, false, false, false) {
                        layout_settled = true;
                        break;
                    }
                }
            }
            if Instant::now() >= settle_deadline {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        if !layout_settled {
            let _ = commit_mode_plan(&cur, &resolved_indices, &plan, false);
            wait_until_displays(Duration::from_millis(2000), |active| {
                active.len() == wanted_monitors.len()
                    && resolve_monitors(active, &wanted_monitors)
                        .iter()
                        .all(Option::is_some)
            });
        }
    }

    // 2b) Batch exact refresh-rate retiming across all monitors into one SetDisplayConfig call.
    force_exact_rates_batched(&plan, refresh_cache);

    // 3) best-effort DPI scaling & parallel HDR state settlement after resolutions are live
    if let Ok(cur_after) = enumerate() {
        let resolved_after = resolve_monitors(&cur_after, &wanted_monitors);
        let mut toggled_hdr = Vec::new();
        for (t, slot) in wanted_monitors.iter().zip(resolved_after.iter()) {
            if let Some(mi) = *slot {
                let m = &cur_after[mi];
                if t.scale > 0 {
                    if let Err(e) = dpi::set_scale(m.adapter, m.source_id, t.scale) {
                        record_warning(format!(
                            "DPI scale {}% failed for {}: {e:#}",
                            t.scale, t.name
                        ));
                    }
                }
                if let Some(want_hdr) = t.hdr {
                    if let Some((true, cur_hdr)) = get_hdr_info(m.target_adapter, m.target_id) {
                        if cur_hdr != want_hdr {
                            if set_hdr_state_unchecked(m.target_adapter, m.target_id, want_hdr) {
                                toggled_hdr.push((m.target_adapter, m.target_id, want_hdr));
                            } else {
                                let action = if want_hdr { "enable" } else { "disable" };
                                record_warning(format!("could not {action} HDR for {}", t.name));
                            }
                        }
                    }
                }
            }
        }
        wait_for_hdr_states(&toggled_hdr);
    }
    Ok(missing)
}

fn apply_with_mode(profile: &Profile, ignore_missing: bool) -> Result<(bool, Vec<String>)> {
    let before_active = enumerate()?;
    let before = capture_from_active(&before_active, true, false)?;
    let (normalized, _) = layout::normalize_primary_origin(&profile.monitors)?;
    if layout::same_layout(&before, &normalized) {
        return Ok((false, Vec::new()));
    }
    if !ignore_missing {
        let initial_resolved = resolve_monitors(&before_active, &normalized);
        if initial_resolved.iter().any(Option::is_none) {
            check_missing_targets_connected(&before_active, &normalized, &initial_resolved, true)?;
        }
    }
    let mut refresh_cache = RefreshCache::new();
    match apply_inner(
        profile,
        ignore_missing,
        false,
        Some(before_active),
        &mut refresh_cache,
    ) {
        Ok(missing) => Ok((true, missing)),
        Err(e) => {
            invalidate_refresh_cache();
            if let Err(rollback) = apply_inner(
                &Profile {
                    name: "rollback".into(),
                    monitors: before,
                    confirmed: true,
                },
                true,
                true,
                None,
                &mut refresh_cache,
            ) {
                let _ = enable_all_unlocked();
                return Err(e.context(format!("rollback also failed: {rollback:#}")));
            }
            Err(e)
        }
    }
}

/// Apply a profile. Returns Ok(false) if that layout was already active.
/// If anything fails halfway, the previous layout is restored.
pub fn apply(profile: &Profile) -> Result<bool> {
    let _guard = lock_display_op()?;
    apply_with_mode(profile, false).map(|(changed, _)| changed)
}

/// Apply a profile while ignoring any disconnected monitors, falling back to Extend on failure.
/// Returns an error whenever the full layout could not be applied (including partial restores or
/// Extend fallbacks) so callers retain recovery state.
/// Like `apply_best_effort`, but returns `(changed, missing)` so callers can avoid
/// re-triggering Extend retries while the same monitor remains disconnected.
pub fn apply_best_effort_detailed(profile: &Profile) -> Result<(bool, Vec<String>)> {
    let _guard = lock_display_op()?;
    match apply_with_mode(profile, true) {
        Ok(res) => Ok(res),
        Err(e) => {
            if let Err(ext) = enable_all_unlocked() {
                Err(e.context(format!("extend fallback failed: {ext:#}")))
            } else {
                Err(anyhow!("{e:#}; fell back to Extend"))
            }
        }
    }
}

pub fn apply_best_effort(profile: &Profile) -> Result<bool> {
    let (changed, missing) = apply_best_effort_detailed(profile)?;
    if missing.is_empty() {
        Ok(changed)
    } else {
        Err(anyhow!(
            "partially restored; missing monitor(s): {}",
            missing.join(", ")
        ))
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
}

pub fn max_refresh_for_monitor(m: &MonitorState) -> Result<(u32, Option<(u32, u32)>)> {
    let active = enumerate()?;
    let resolved = resolve_monitors(&active, std::slice::from_ref(m));
    let ai = resolved
        .first()
        .and_then(|&slot| slot)
        .ok_or_else(|| anyhow!("monitor not active: {} ({})", m.name, m.device_path))?;
    let supported = supported_refresh_cached(&active[ai].gdi, m.width, m.height);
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
    .map(|dt| dt.rate);
    Ok((max_hz, exact))
}

/// 3 monitors side by side at w x h (middle primary at 0,0), preserving per-monitor DPI scaling.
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
    let active = enumerate()?;
    let cur = capture_from_active(&active, true, false)?;
    let triple = layout::select_triple_monitors(&cur)?;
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
    let all_paths = query_all_paths().ok();
    let mut rates: [(u32, Option<(u32, u32)>); 3] = [(0, None); 3];
    for (idx, ((m, slot), &hz)) in wanted_views
        .iter()
        .zip(resolved.iter())
        .zip(refresh_rates.iter())
        .enumerate()
    {
        let exact = slot.and_then(|ai| {
            all_paths.as_ref().and_then(|(ap, am)| {
                find_driver_target_in_all(
                    ap,
                    am,
                    active[ai].target_adapter,
                    active[ai].target_id,
                    m.width,
                    m.height,
                    hz,
                )
                .map(|dt| dt.rate)
            })
        });
        rates[idx] = (hz, exact);
    }
    Ok(Profile {
        name: name.to_string(),
        monitors: layout::sim_triple_exact_layout(&cur, cw, ch, sw, sh, rates)?,
        confirmed: true,
    })
}
pub fn sim_triple_max_hz(name: &str, cw: u32, ch: u32, sw: u32, sh: u32) -> Result<Profile> {
    let active = enumerate()?;
    let cur = capture_from_active(&active, true, false)?;
    let triple = layout::select_triple_monitors(&cur)?;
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
    let all_paths = query_all_paths().ok();
    let mut rates: [(u32, Option<(u32, u32)>); 3] = [(0, None); 3];
    for (idx, (m, slot)) in wanted_views.iter().zip(resolved.iter()).enumerate() {
        let ai =
            (*slot).ok_or_else(|| anyhow!("monitor not active: {} ({})", m.name, m.device_path))?;
        let supported = supported_refresh_cached(&active[ai].gdi, m.width, m.height);
        let Some(&max_hz) = supported.last() else {
            bail!(
                "{}: {}x{} is not a supported resolution",
                m.name,
                m.width,
                m.height
            );
        };
        let exact = all_paths.as_ref().and_then(|(ap, am)| {
            find_driver_target_in_all(
                ap,
                am,
                active[ai].target_adapter,
                active[ai].target_id,
                m.width,
                m.height,
                max_hz,
            )
            .map(|dt| dt.rate)
        });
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
        if let Some(m) = source_mode_index(p).and_then(|mi| modes.get(mi)) {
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

/// Saved desktop mode for the single monitor kept active while isolated.
#[derive(Clone)]
pub struct DesktopMode {
    pub device_path: String,
    pub width: u32,
    pub height: u32,
    pub refresh: u32,
}

fn read_devmode(gdi: &str, mode: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
    let mut dm: DEVMODEW = unsafe { zeroed() };
    dm.dmSize = size_of::<DEVMODEW>() as u16;
    let ok = with_wide(gdi, |name| unsafe {
        EnumDisplaySettingsW(name, mode, &mut dm)
    });
    if ok.as_bool() && dm.dmPelsWidth > 0 && dm.dmPelsHeight > 0 {
        Some(dm)
    } else {
        None
    }
}

/// Capture `keep`'s saved desktop mode only when the live resolution differs from the persistent
/// registry mode (e.g. a game already switched to 1280x960 before isolating).
pub fn capture_desktop_mode_if_temp_in(active: &[Active], keep: &str) -> Option<DesktopMode> {
    let m = active.iter().find(|m| m.device_path == keep)?;
    let cur = read_devmode(&m.gdi, ENUM_CURRENT_SETTINGS)?;
    let reg = read_devmode(&m.gdi, ENUM_REGISTRY_SETTINGS)?;
    if (cur.dmPelsWidth, cur.dmPelsHeight) == (reg.dmPelsWidth, reg.dmPelsHeight) {
        return None;
    }
    Some(DesktopMode {
        device_path: m.device_path.clone(),
        width: reg.dmPelsWidth,
        height: reg.dmPelsHeight,
        refresh: reg.dmDisplayFrequency,
    })
}

/// When only the isolated monitor is active, restore its saved desktop resolution (keeping side
/// monitors off) and save that single-monitor desktop mode to the Windows display database.
pub fn restore_isolated_desktop_mode(target: &DesktopMode) -> Result<bool> {
    let _guard = lock_display_op()?;
    let active = enumerate()?;
    if active.len() != 1 || active[0].device_path != target.device_path {
        return Ok(false);
    }
    let m = &active[0];
    if read_devmode(&m.gdi, ENUM_CURRENT_SETTINGS)
        .is_some_and(|dm| dm.dmPelsWidth == target.width && dm.dmPelsHeight == target.height)
    {
        return Ok(false);
    }
    let (paths, mut modes) = query_paths()?;
    let mut updated = false;
    if let Some(p) = paths
        .iter()
        .find(|p| same_target(p, m.target_adapter, m.target_id))
    {
        if let Some(mode) = source_mode_index(p).and_then(|mi| modes.get_mut(mi)) {
            if mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
                mode.Anonymous.sourceMode.width = target.width;
                mode.Anonymous.sourceMode.height = target.height;
                mode.Anonymous.sourceMode.position = POINTL { x: 0, y: 0 };
                updated = true;
            }
        }
    }
    if updated {
        let flags = SET_DISPLAY_CONFIG_FLAGS(
            SDC_APPLY.0
                | SDC_USE_SUPPLIED_DISPLAY_CONFIG.0
                | SDC_SAVE_TO_DATABASE.0
                | SDC_ALLOW_CHANGES.0
                | sdc_virtual_flags(&paths),
        );
        if unsafe { SetDisplayConfig(Some(&paths), Some(&modes), flags) } == 0 {
            return Ok(true);
        }
    }
    let mut dm: DEVMODEW = unsafe { zeroed() };
    dm.dmSize = size_of::<DEVMODEW>() as u16;
    dm.dmPelsWidth = target.width;
    dm.dmPelsHeight = target.height;
    dm.Anonymous1.Anonymous2.dmPosition = POINTL { x: 0, y: 0 };
    dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_POSITION;
    if target.refresh > 0 {
        dm.dmDisplayFrequency = target.refresh;
        dm.dmFields |= DM_DISPLAYFREQUENCY;
    }
    let rc = with_wide(&m.gdi, |name| unsafe {
        ChangeDisplaySettingsExW(
            name,
            Some(&dm as *const DEVMODEW),
            None,
            CDS_UPDATEREGISTRY,
            None,
        )
    });
    if rc != DISP_CHANGE_SUCCESSFUL {
        bail!("ChangeDisplaySettingsExW failed ({})", rc.0);
    }
    Ok(true)
}

/// Switch every monitor except `keep` (device path) off. The kept monitor ends up primary at 0,0.
pub fn isolate(keep: &str) -> Result<()> {
    let _guard = lock_display_op()?;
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
    if let Some(m) = source_mode_index(&paths[ki]).and_then(|mi| modes.get_mut(mi)) {
        if m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
            m.Anonymous.sourceMode.position = POINTL { x: 0, y: 0 };
        }
    }
    let base = SDC_APPLY.0 | SDC_USE_SUPPLIED_DISPLAY_CONFIG.0 | sdc_virtual_flags(&paths);
    let persist_flags =
        SET_DISPLAY_CONFIG_FLAGS(base | SDC_SAVE_TO_DATABASE.0 | SDC_ALLOW_CHANGES.0);
    let mut r = unsafe { SetDisplayConfig(Some(&paths), Some(&modes), persist_flags) };
    if r != 0 {
        let fallback_flags = SET_DISPLAY_CONFIG_FLAGS(base | SDC_ALLOW_CHANGES.0);
        r = unsafe { SetDisplayConfig(Some(&paths), Some(&modes), fallback_flags) };
    }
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
        let r = if m.device_path == keep {
            let mut dm: DEVMODEW = unsafe { zeroed() };
            dm.dmSize = size_of::<DEVMODEW>() as u16;
            dm.dmFields = DM_POSITION;
            dm.Anonymous1.Anonymous2.dmPosition = POINTL { x: 0, y: 0 };
            with_wide(&m.gdi, |name| unsafe {
                ChangeDisplaySettingsExW(
                    name,
                    Some(&dm as *const DEVMODEW),
                    None,
                    CDS_UPDATEREGISTRY | CDS_NORESET | CDS_SET_PRIMARY,
                    None,
                )
            })
        } else {
            queue_detach(&m.gdi)
        };
        if r != DISP_CHANGE_SUCCESSFUL {
            flush_pending_display_changes();
            bail!("detach {} rejected (DISP_CHANGE {})", m.friendly, r.0);
        }
    }
    let r = unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) };
    if r != DISP_CHANGE_SUCCESSFUL {
        flush_pending_display_changes();
        bail!("commit failed (DISP_CHANGE {})", r.0);
    }
    wait_until_displays(Duration::from_millis(4000), |active| {
        active.len() == 1 && active[0].device_path == keep
    });
    Ok(())
}

pub fn connected_target_count() -> usize {
    let Ok((paths, _)) = query_all_paths() else {
        return 0;
    };
    let mut targets = std::collections::HashSet::new();
    for p in &paths {
        if p.targetInfo.targetAvailable.as_bool() {
            targets.insert((
                p.targetInfo.adapterId.LowPart,
                p.targetInfo.adapterId.HighPart,
                p.targetInfo.id,
            ));
        }
    }
    targets.len()
}

/// Switch all connected monitors back on (Windows "Extend").
pub fn enable_all() -> Result<()> {
    let _guard = lock_display_op()?;
    enable_all_unlocked()
}

fn enable_all_unlocked() -> Result<()> {
    let before_count = enumerate().map(|v| v.len()).unwrap_or(0);
    let expected_count = connected_target_count().max(before_count).max(1);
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
        started.elapsed() >= Duration::from_millis(150)
            && count >= expected_count
            && stable_ticks >= 3
    });
    Ok(())
}

/// Resolve ordered monitor `device_path`s into live Windows GDI display names (`\\.\DISPLAY1`, ...).
/// If `ordered_paths` is empty, all currently active monitors are returned sorted left-to-right by `x`.
pub fn gdi_names_for_device_paths(ordered_paths: &[String]) -> Result<Vec<String>> {
    let mut live = enumerate()?;
    if live.is_empty() {
        bail!("no active displays found");
    }
    if ordered_paths.is_empty() {
        live.sort_by_key(|m| (m.x, m.y));
        return Ok(live.into_iter().map(|m| m.gdi).collect());
    }
    let mut out = Vec::with_capacity(ordered_paths.len());
    for wanted in ordered_paths {
        let Some(found) = live.iter().find(|m| m.device_path == *wanted) else {
            bail!("Surround monitor '{wanted}' is not currently connected/active");
        };
        if !out.iter().any(|g| g == &found.gdi) {
            out.push(found.gdi.clone());
        }
    }
    Ok(out)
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

    #[test]
    fn synth_target_mode_hits_exact_rate_at_current_size() {
        let mut cur: DISPLAYCONFIG_TARGET_MODE = unsafe { zeroed() };
        cur.targetVideoSignalInfo.activeSize.cx = 1920;
        cur.targetVideoSignalInfo.activeSize.cy = 1080;
        cur.targetVideoSignalInfo.totalSize.cx = 2080;
        cur.targetVideoSignalInfo.totalSize.cy = 1250;
        let tm = synth_target_mode(cur, 300, 1);
        let sig = tm.targetVideoSignalInfo;
        assert_eq!(sig.pixelRate, 780_000_000);
        assert_eq!(sig.vSyncFreq.Numerator, 300);
        assert_eq!(sig.vSyncFreq.Denominator, 1);
        assert_eq!(sig.activeSize.cx, 1920);
        assert_eq!(sig.activeSize.cy, 1080);

        // High-bandwidth 8K@120Hz exceeds u32::MAX pixel clock (~4.29 GHz)
        let mut cur_8k: DISPLAYCONFIG_TARGET_MODE = unsafe { zeroed() };
        cur_8k.targetVideoSignalInfo.activeSize.cx = 7680;
        cur_8k.targetVideoSignalInfo.activeSize.cy = 4320;
        cur_8k.targetVideoSignalInfo.totalSize.cx = 8000;
        cur_8k.targetVideoSignalInfo.totalSize.cy = 4500;
        let tm_8k = synth_target_mode(cur_8k, 120, 1);
        let sig_8k = tm_8k.targetVideoSignalInfo;
        assert_eq!(sig_8k.pixelRate, 4_320_000_000);
        assert_eq!(sig_8k.hSyncFreq.Numerator, 540_000);
        assert_eq!(sig_8k.hSyncFreq.Denominator, 1);
    }

    fn make_devmode(w: u32, h: u32, hz: u32, orientation: u32) -> DEVMODEW {
        let mut dm: DEVMODEW = unsafe { zeroed() };
        dm.dmSize = size_of::<DEVMODEW>() as u16;
        dm.dmPelsWidth = w;
        dm.dmPelsHeight = h;
        dm.dmDisplayFrequency = hz;
        dm.Anonymous1.Anonymous2.dmDisplayOrientation = DEVMODE_DISPLAY_ORIENTATION(orientation);
        dm
    }

    #[test]
    fn select_capture_devmode_prefers_valid_registry_mode() {
        let cur = make_devmode(1280, 960, 240, 0);
        let reg = make_devmode(2560, 1440, 240, 0);
        let (picked, matches_cur) = select_capture_devmode(cur, Some(reg));
        assert_eq!((picked.dmPelsWidth, picked.dmPelsHeight), (2560, 1440));
        assert!(!matches_cur);

        let same_reg = make_devmode(1280, 960, 240, 0);
        let (picked, matches_cur) = select_capture_devmode(cur, Some(same_reg));
        assert_eq!((picked.dmPelsWidth, picked.dmPelsHeight), (1280, 960));
        assert!(matches_cur);

        let (picked, matches_cur) = select_capture_devmode(cur, None);
        assert_eq!((picked.dmPelsWidth, picked.dmPelsHeight), (1280, 960));
        assert!(matches_cur);

        let invalid_size = make_devmode(0, 0, 240, 0);
        let (picked, matches_cur) = select_capture_devmode(cur, Some(invalid_size));
        assert_eq!((picked.dmPelsWidth, picked.dmPelsHeight), (1280, 960));
        assert!(matches_cur);

        let invalid_hz = make_devmode(2560, 1440, 0, 0);
        let (picked, matches_cur) = select_capture_devmode(cur, Some(invalid_hz));
        assert_eq!((picked.dmPelsWidth, picked.dmPelsHeight), (1280, 960));
        assert!(matches_cur);
    }
}
