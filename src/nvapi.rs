//! Dynamic NVIDIA Surround / Mosaic control via `nvapi64.dll`.
//!
//! Loaded dynamically at runtime so non-NVIDIA systems incur zero dependency
//! or startup cost.

use anyhow::{anyhow, bail, Result};
use std::ffi::{c_char, c_void, CString};
use std::mem::{size_of, transmute};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use windows::core::{s, w};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

static LAST_PRIMARY_DISPLAY_ID: AtomicU32 = AtomicU32::new(0);
static SAVED_DISPLAY_SCALING: OnceLock<Mutex<Vec<(u32, u32)>>> = OnceLock::new();
static LAST_SCALING_RESTORE_FAILED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn saved_scaling_store() -> &'static Mutex<Vec<(u32, u32)>> {
    SAVED_DISPLAY_SCALING.get_or_init(|| Mutex::new(Vec::new()))
}

// Official NVAPI QueryInterface IDs (verified against NVAPI SDK / NvAPIWrapper).
const ID_INITIALIZE: u32 = 0x0150_E828;
const ID_UNLOAD: u32 = 0xD22B_DD7E;
const ID_GET_DISPLAY_ID_BY_NAME: u32 = 0xAE45_7190;
const ID_DISP_GET_DISPLAY_CONFIG: u32 = 0x11AB_CCF8;
const ID_DISP_SET_DISPLAY_CONFIG: u32 = 0x5D8C_F8DE;
const ID_MOSAIC_ENUM_DISPLAY_GRIDS: u32 = 0xDF28_87AF;
const ID_MOSAIC_SET_DISPLAY_GRIDS: u32 = 0x4D95_9A89;
const ID_MOSAIC_ENABLE_CURRENT_TOPO: u32 = 0x5B1E_E971;

const NVAPI_OK: i32 = 0;
const NV_MOSAIC_MAX_DISPLAYS: usize = 64;
const NV_MOSAIC_SETDISPLAYTOPO_FLAG_CURRENT_GPU_TOPOLOGY: u32 = 1;
const NV_DISPLAYCONFIG_VALIDATE_ONLY: u32 = 0x0000_0001;
const NV_DISPLAYCONFIG_SAVE_TO_PERSISTENCE: u32 = 0x0000_0002;

// NV_MOSAIC_GRID_TOPO_V2 bitfield flags.
const TOPO_FLAG_APPLY_BEZEL_CORRECT: u32 = 1 << 0;
const TOPO_FLAG_IMMERSIVE_GAMING: u32 = 1 << 1;
const TOPO_FLAG_DRIVER_RELOAD_ALLOWED: u32 = 1 << 3;

const fn make_nvapi_version<T>(ver: u32) -> u32 {
    (size_of::<T>() as u32) | (ver << 16)
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvMosaicGridTopoDisplayV2 {
    version: u32,
    display_id: u32,
    overlap_x: i32,
    overlap_y: i32,
    rotation: u32,
    clone_group: u32,
    pixel_shift_type: u32,
}

impl Default for NvMosaicGridTopoDisplayV2 {
    fn default() -> Self {
        Self {
            version: make_nvapi_version::<Self>(2),
            display_id: 0,
            overlap_x: 0,
            overlap_y: 0,
            rotation: 0,
            clone_group: 0,
            pixel_shift_type: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvMosaicDisplaySettingV1 {
    version: u32,
    width: u32,
    height: u32,
    bpp: u32,
    freq: u32,
}

impl Default for NvMosaicDisplaySettingV1 {
    fn default() -> Self {
        Self {
            version: make_nvapi_version::<Self>(1),
            width: 0,
            height: 0,
            bpp: 32,
            freq: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvMosaicGridTopoV2 {
    version: u32,
    rows: u32,
    columns: u32,
    display_count: u32,
    flags: u32,
    displays: [NvMosaicGridTopoDisplayV2; NV_MOSAIC_MAX_DISPLAYS],
    display_settings: NvMosaicDisplaySettingV1,
}

impl Default for NvMosaicGridTopoV2 {
    fn default() -> Self {
        Self {
            version: make_nvapi_version::<Self>(2),
            rows: 0,
            columns: 0,
            display_count: 0,
            flags: 0,
            displays: [NvMosaicGridTopoDisplayV2::default(); NV_MOSAIC_MAX_DISPLAYS],
            display_settings: NvMosaicDisplaySettingV1::default(),
        }
    }
}

// Compile-time ABI layout guards matching NVIDIA NVAPI C headers.
const _: () = assert!(size_of::<NvMosaicGridTopoDisplayV2>() == 28);
const _: () = assert!(size_of::<NvMosaicDisplaySettingV1>() == 20);
const _: () = assert!(size_of::<NvMosaicGridTopoV2>() == 1832);

#[repr(C)]
#[derive(Clone, Copy)]
struct NvTimingExtra {
    hardware_flags: u32,
    refresh_rate: u16,
    frequency_in_millihertz: u32,
    vertical_aspect: u16,
    horizontal_aspect: u16,
    horizontal_pixel_repetition: u16,
    standard: u32,
    name: [u8; 40],
}

impl Default for NvTimingExtra {
    fn default() -> Self {
        Self {
            hardware_flags: 0,
            refresh_rate: 0,
            frequency_in_millihertz: 0,
            vertical_aspect: 0,
            horizontal_aspect: 0,
            horizontal_pixel_repetition: 0,
            standard: 0,
            name: [0u8; 40],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NvTiming {
    h_visible: u16,
    h_border: u16,
    h_front_porch: u16,
    h_sync_width: u16,
    h_total: u16,
    h_sync_polarity: u8,
    v_visible: u16,
    v_border: u16,
    v_front_porch: u16,
    v_sync_width: u16,
    v_total: u16,
    v_sync_polarity: u8,
    scan_mode: u16,
    pixel_clock_10khz: u32,
    extra: NvTimingExtra,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvDisplayConfigPathAdvancedTargetInfoV1 {
    version: u32,
    rotation: u32,
    scaling: u32,
    refresh_rate_1k: u32,
    raw_reserved: u32,
    connector: u32,
    tv_format: u32,
    timing_override: u32,
    timing: NvTiming,
}

impl Default for NvDisplayConfigPathAdvancedTargetInfoV1 {
    fn default() -> Self {
        Self {
            version: make_nvapi_version::<Self>(1),
            rotation: 0,
            scaling: 0,
            refresh_rate_1k: 0,
            raw_reserved: 0,
            connector: 0,
            tv_format: 0,
            timing_override: 0,
            timing: NvTiming::default(),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvDisplayConfigPathTargetInfoV2 {
    display_id: u32,
    details: *mut NvDisplayConfigPathAdvancedTargetInfoV1,
    target_id: u32,
}

impl Default for NvDisplayConfigPathTargetInfoV2 {
    fn default() -> Self {
        Self {
            display_id: 0,
            details: std::ptr::null_mut(),
            target_id: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NvDisplayConfigSourceModeInfoV1 {
    width: u32,
    height: u32,
    color_depth: u32,
    color_format: u32,
    pos_x: i32,
    pos_y: i32,
    spanning_orientation: u32,
    raw_reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvDisplayConfigPathInfoV2 {
    version: u32,
    source_id: u32,
    target_info_count: u32,
    target_info: *mut NvDisplayConfigPathTargetInfoV2,
    source_mode_info: *mut NvDisplayConfigSourceModeInfoV1,
    raw_reserved: u32,
    os_adapter_luid: *mut u64,
}

impl Default for NvDisplayConfigPathInfoV2 {
    fn default() -> Self {
        Self {
            version: make_nvapi_version::<Self>(2),
            source_id: 0,
            target_info_count: 0,
            target_info: std::ptr::null_mut(),
            source_mode_info: std::ptr::null_mut(),
            raw_reserved: 0,
            os_adapter_luid: std::ptr::null_mut(),
        }
    }
}

const _: () = assert!(size_of::<NvTimingExtra>() == 64);
const _: () = assert!(size_of::<NvTiming>() == 96);
const _: () = assert!(size_of::<NvDisplayConfigPathAdvancedTargetInfoV1>() == 128);
const _: () = assert!(size_of::<NvDisplayConfigPathTargetInfoV2>() == 24);
const _: () = assert!(size_of::<NvDisplayConfigSourceModeInfoV1>() == 32);
const _: () = assert!(size_of::<NvDisplayConfigPathInfoV2>() == 48);

type FnQueryInterface = unsafe extern "C" fn(u32) -> *const c_void;
type FnInitialize = unsafe extern "C" fn() -> i32;
type FnUnload = unsafe extern "C" fn() -> i32;
type FnGetDisplayIdByName = unsafe extern "C" fn(*const c_char, *mut u32) -> i32;
type FnGetDisplayConfig = unsafe extern "C" fn(*mut u32, *mut NvDisplayConfigPathInfoV2) -> i32;
type FnSetDisplayConfig = unsafe extern "C" fn(u32, *mut NvDisplayConfigPathInfoV2, u32) -> i32;
type FnEnumDisplayGrids = unsafe extern "C" fn(*mut NvMosaicGridTopoV2, *mut u32) -> i32;
type FnSetDisplayGrids = unsafe extern "C" fn(*const NvMosaicGridTopoV2, u32, u32) -> i32;
type FnEnableCurrentTopo = unsafe extern "C" fn(u32) -> i32;

struct NvApiSession {
    module: HMODULE,
    unload: Option<FnUnload>,
    get_display_id_by_name: FnGetDisplayIdByName,
    get_display_config: Option<FnGetDisplayConfig>,
    set_display_config: Option<FnSetDisplayConfig>,
    enum_display_grids: FnEnumDisplayGrids,
    set_display_grids: FnSetDisplayGrids,
    enable_current_topo: Option<FnEnableCurrentTopo>,
}

struct OwnedDisplayConfig {
    paths: Vec<NvDisplayConfigPathInfoV2>,
    target_vecs: Vec<Vec<NvDisplayConfigPathTargetInfoV2>>,
    detail_vecs: Vec<Vec<NvDisplayConfigPathAdvancedTargetInfoV1>>,
    _source_modes: Vec<NvDisplayConfigSourceModeInfoV1>,
    _luids: Vec<u64>,
}

impl NvApiSession {
    fn open() -> Result<Self> {
        let module = unsafe { LoadLibraryW(w!("nvapi64.dll")) }
            .map_err(|_| anyhow!("nvapi64.dll not available (no NVIDIA driver installed)"))?;
        let Some(qi_proc) = (unsafe { GetProcAddress(module, s!("nvapi_QueryInterface")) }) else {
            unsafe {
                let _ = FreeLibrary(module);
            }
            bail!("nvapi_QueryInterface export not found");
        };
        let query: FnQueryInterface = unsafe { transmute(qi_proc) };

        let lookup = |id: u32, name: &str| -> Result<*const c_void> {
            let ptr = unsafe { query(id) };
            if ptr.is_null() {
                bail!("NVAPI function {name} (0x{id:08X}) unavailable");
            }
            Ok(ptr)
        };

        let init_ptr = match lookup(ID_INITIALIZE, "NvAPI_Initialize") {
            Ok(p) => p,
            Err(e) => {
                unsafe {
                    let _ = FreeLibrary(module);
                }
                return Err(e);
            }
        };
        let init: FnInitialize = unsafe { transmute(init_ptr) };
        let rc = unsafe { init() };
        if rc != NVAPI_OK {
            unsafe {
                let _ = FreeLibrary(module);
            }
            bail!("NvAPI_Initialize failed ({rc})");
        }

        let unload = {
            let ptr = unsafe { query(ID_UNLOAD) };
            (!ptr.is_null()).then(|| unsafe { transmute::<*const c_void, FnUnload>(ptr) })
        };

        let finish = || -> Result<Self> {
            let get_display_id_by_name: FnGetDisplayIdByName = unsafe {
                transmute(lookup(
                    ID_GET_DISPLAY_ID_BY_NAME,
                    "NvAPI_DISP_GetDisplayIdByDisplayName",
                )?)
            };
            let enum_display_grids: FnEnumDisplayGrids = unsafe {
                transmute(lookup(
                    ID_MOSAIC_ENUM_DISPLAY_GRIDS,
                    "NvAPI_Mosaic_EnumDisplayGrids",
                )?)
            };
            let set_display_grids: FnSetDisplayGrids = unsafe {
                transmute(lookup(
                    ID_MOSAIC_SET_DISPLAY_GRIDS,
                    "NvAPI_Mosaic_SetDisplayGrids",
                )?)
            };
            let get_display_config = {
                let ptr = unsafe { query(ID_DISP_GET_DISPLAY_CONFIG) };
                (!ptr.is_null())
                    .then(|| unsafe { transmute::<*const c_void, FnGetDisplayConfig>(ptr) })
            };
            let set_display_config = {
                let ptr = unsafe { query(ID_DISP_SET_DISPLAY_CONFIG) };
                (!ptr.is_null())
                    .then(|| unsafe { transmute::<*const c_void, FnSetDisplayConfig>(ptr) })
            };
            let enable_current_topo = {
                let ptr = unsafe { query(ID_MOSAIC_ENABLE_CURRENT_TOPO) };
                (!ptr.is_null())
                    .then(|| unsafe { transmute::<*const c_void, FnEnableCurrentTopo>(ptr) })
            };
            Ok(Self {
                module,
                unload,
                get_display_id_by_name,
                get_display_config,
                set_display_config,
                enum_display_grids,
                set_display_grids,
                enable_current_topo,
            })
        };

        match finish() {
            Ok(s) => Ok(s),
            Err(e) => {
                if let Some(u) = unload {
                    let _ = unsafe { u() };
                }
                unsafe {
                    let _ = FreeLibrary(module);
                }
                Err(e)
            }
        }
    }

    fn display_id_for_gdi(&self, gdi_name: &str) -> Result<u32> {
        let cname =
            CString::new(gdi_name).map_err(|_| anyhow!("invalid GDI display name '{gdi_name}'"))?;
        let mut id = 0u32;
        let rc = unsafe { (self.get_display_id_by_name)(cname.as_ptr(), &mut id) };
        if rc != NVAPI_OK || id == 0 {
            bail!("NvAPI_DISP_GetDisplayIdByDisplayName('{gdi_name}') failed ({rc})");
        }
        Ok(id)
    }

    fn enum_grids(&self) -> Result<Vec<NvMosaicGridTopoV2>> {
        let mut count = 0u32;
        let rc = unsafe { (self.enum_display_grids)(std::ptr::null_mut(), &mut count) };
        if rc != NVAPI_OK {
            bail!("NvAPI_Mosaic_EnumDisplayGrids(count) failed ({rc})");
        }
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut grids = vec![NvMosaicGridTopoV2::default(); count as usize];
        let rc2 = unsafe { (self.enum_display_grids)(grids.as_mut_ptr(), &mut count) };
        if rc2 != NVAPI_OK {
            bail!("NvAPI_Mosaic_EnumDisplayGrids failed ({rc2})");
        }
        grids.truncate(count as usize);
        Ok(grids)
    }

    fn read_display_config(&self) -> Result<OwnedDisplayConfig> {
        let Some(get_cfg) = self.get_display_config else {
            bail!("NvAPI_DISP_GetDisplayConfig unavailable");
        };
        let mut path_count = 0u32;
        let rc = unsafe { get_cfg(&mut path_count, std::ptr::null_mut()) };
        if rc != NVAPI_OK || path_count == 0 {
            bail!("NvAPI_DISP_GetDisplayConfig(count) failed ({rc})");
        }
        let mut paths = vec![NvDisplayConfigPathInfoV2::default(); path_count as usize];
        let rc2 = unsafe { get_cfg(&mut path_count, paths.as_mut_ptr()) };
        if rc2 != NVAPI_OK {
            bail!("NvAPI_DISP_GetDisplayConfig(targets) failed ({rc2})");
        }
        paths.truncate(path_count as usize);

        let mut source_modes = vec![NvDisplayConfigSourceModeInfoV1::default(); paths.len()];
        let mut luids = vec![0u64; paths.len()];
        let mut target_vecs: Vec<Vec<NvDisplayConfigPathTargetInfoV2>> =
            Vec::with_capacity(paths.len());
        let mut detail_vecs: Vec<Vec<NvDisplayConfigPathAdvancedTargetInfoV1>> =
            Vec::with_capacity(paths.len());

        for (i, path) in paths.iter_mut().enumerate() {
            let tc = path.target_info_count as usize;
            let mut details = vec![NvDisplayConfigPathAdvancedTargetInfoV1::default(); tc];
            let mut targets = vec![NvDisplayConfigPathTargetInfoV2::default(); tc];
            for (t, d) in targets.iter_mut().zip(details.iter_mut()) {
                t.details = d as *mut _;
            }
            path.target_info = if targets.is_empty() {
                std::ptr::null_mut()
            } else {
                targets.as_mut_ptr()
            };
            path.source_mode_info = &mut source_modes[i] as *mut _;
            path.os_adapter_luid = &mut luids[i] as *mut _;
            target_vecs.push(targets);
            detail_vecs.push(details);
        }

        let mut fill_count = paths.len() as u32;
        let rc3 = unsafe { get_cfg(&mut fill_count, paths.as_mut_ptr()) };
        if rc3 != NVAPI_OK {
            bail!("NvAPI_DISP_GetDisplayConfig(fill) failed ({rc3})");
        }
        Ok(OwnedDisplayConfig {
            paths,
            target_vecs,
            detail_vecs,
            _source_modes: source_modes,
            _luids: luids,
        })
    }

    fn snapshot_display_scaling(&self) {
        if LAST_SCALING_RESTORE_FAILED.load(Ordering::Relaxed)
            && !saved_scaling_store()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
        {
            // Keep the earlier pre-Surround snapshot instead of recording a stuck GPU-scaling state.
            return;
        }
        let Ok(cfg) = self.read_display_config() else {
            return;
        };
        let mut entries = Vec::new();
        for (targets, details) in cfg.target_vecs.iter().zip(cfg.detail_vecs.iter()) {
            for (t, d) in targets.iter().zip(details.iter()) {
                if t.display_id != 0 && d.scaling != 0 {
                    entries.push((t.display_id, d.scaling));
                }
            }
        }
        if !entries.is_empty() {
            *saved_scaling_store()
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = entries;
        }
    }

    fn set_grids(&self, grids: &[NvMosaicGridTopoV2]) -> Result<()> {
        let rc = unsafe {
            (self.set_display_grids)(
                grids.as_ptr(),
                grids.len() as u32,
                NV_MOSAIC_SETDISPLAYTOPO_FLAG_CURRENT_GPU_TOPOLOGY,
            )
        };
        if rc == NVAPI_OK {
            return Ok(());
        }
        // Retry once allowing driver topology reload if CURRENT_GPU_TOPOLOGY rejected the transition.
        let mut retry_grids = grids.to_vec();
        for g in &mut retry_grids {
            g.flags |= TOPO_FLAG_DRIVER_RELOAD_ALLOWED;
        }
        let rc2 =
            unsafe { (self.set_display_grids)(retry_grids.as_ptr(), retry_grids.len() as u32, 0) };
        if rc2 != NVAPI_OK {
            bail!(
                "NvAPI_Mosaic_SetDisplayGrids failed (rc={rc}, retry_rc={rc2}); verify all monitors share identical EDID timing/polarity at the target resolution & Hz"
            );
        }
        Ok(())
    }
}

impl Drop for NvApiSession {
    fn drop(&mut self) {
        if let Some(unload) = self.unload {
            let _ = unsafe { unload() };
        }
        unsafe {
            let _ = FreeLibrary(self.module);
        }
    }
}

/// Returns true if an NVIDIA driver exposing NVAPI Mosaic/Surround is present.
pub fn is_available() -> bool {
    NvApiSession::open().is_ok()
}

/// Returns true if an NVIDIA Surround / Mosaic multi-display grid is currently active.
pub fn is_surround_active() -> bool {
    let Ok(nv) = NvApiSession::open() else {
        return false;
    };
    nv.enum_grids()
        .map(|grids| grids.iter().any(|g| g.display_count > 1))
        .unwrap_or(false)
}

/// Enable 1xN horizontal NVIDIA Surround across `ordered_gdi_names` (left -> right)
/// at `(per_monitor_w x per_monitor_h) @ refresh_hz` with optional bezel correction.
pub fn enable_surround(
    ordered_gdi_names: &[String],
    per_monitor_w: u32,
    per_monitor_h: u32,
    refresh_hz: u32,
    bezel_px: i32,
) -> Result<()> {
    if ordered_gdi_names.len() < 2 {
        bail!("NVIDIA Surround requires at least 2 displays");
    }
    if ordered_gdi_names.len() > NV_MOSAIC_MAX_DISPLAYS {
        bail!("too many displays for NVIDIA Surround");
    }
    let nv = NvApiSession::open()?;
    let mut display_ids = Vec::with_capacity(ordered_gdi_names.len());
    for gdi in ordered_gdi_names {
        display_ids.push(nv.display_id_for_gdi(gdi)?);
    }

    // Remember which physical NVAPI displayId is currently the Windows primary display
    // (origin at 0,0) so exiting Surround brings up the user's primary display first.
    if let Ok(live) = crate::display::capture() {
        if let Some(primary) = live.iter().find(|m| m.x == 0 && m.y == 0) {
            if let Ok(gdis) = crate::display::gdi_names_for_device_paths(std::slice::from_ref(
                &primary.device_path,
            )) {
                if let Some(primary_gdi) = gdis.first() {
                    if let Ok(primary_id) = nv.display_id_for_gdi(primary_gdi) {
                        LAST_PRIMARY_DISPLAY_ID.store(primary_id, Ordering::Relaxed);
                    }
                }
            }
        }
    }

    // Remember each monitor's pre-Surround NV_SCALING mode (Display vs GPU scaling)
    // so exiting Surround restores Display scaling ("Megjelenítő") automatically.
    nv.snapshot_display_scaling();

    let mut grid = NvMosaicGridTopoV2 {
        rows: 1,
        columns: display_ids.len() as u32,
        display_count: display_ids.len() as u32,
        flags: TOPO_FLAG_IMMERSIVE_GAMING
            | if bezel_px > 0 {
                TOPO_FLAG_APPLY_BEZEL_CORRECT
            } else {
                0
            },
        display_settings: NvMosaicDisplaySettingV1 {
            version: make_nvapi_version::<NvMosaicDisplaySettingV1>(1),
            width: per_monitor_w,
            height: per_monitor_h,
            bpp: 32,
            freq: refresh_hz,
        },
        ..Default::default()
    };

    for (idx, &id) in display_ids.iter().enumerate() {
        grid.displays[idx] = NvMosaicGridTopoDisplayV2 {
            display_id: id,
            overlap_x: if idx > 0 && bezel_px > 0 {
                -bezel_px
            } else {
                0
            },
            ..Default::default()
        };
    }

    nv.set_grids(&[grid])
}

/// Disable any active NVIDIA Surround / Mosaic grid by splitting all displays
/// back into independent 1x1 grids (with valid non-zero display settings),
/// falling back to `NvAPI_Mosaic_EnableCurrentTopo(0)` or a single-display 1x1 reset.
/// Returns `Ok(true)` if Surround was active and disabled.
pub fn disable_surround() -> Result<bool> {
    let nv = NvApiSession::open()?;
    let active_grids = nv.enum_grids()?;
    let has_surround = active_grids.iter().any(|g| g.display_count > 1);
    if !has_surround {
        return Ok(false);
    }

    let make_single = |display_id: u32, settings: NvMosaicDisplaySettingV1| -> NvMosaicGridTopoV2 {
        let valid_settings = if settings.width > 0 && settings.height > 0 && settings.freq > 0 {
            NvMosaicDisplaySettingV1 {
                version: make_nvapi_version::<NvMosaicDisplaySettingV1>(1),
                width: settings.width,
                height: settings.height,
                bpp: if settings.bpp > 0 { settings.bpp } else { 32 },
                freq: settings.freq,
            }
        } else {
            NvMosaicDisplaySettingV1 {
                version: make_nvapi_version::<NvMosaicDisplaySettingV1>(1),
                width: 1920,
                height: 1080,
                bpp: 32,
                freq: 60,
            }
        };
        let mut single = NvMosaicGridTopoV2 {
            rows: 1,
            columns: 1,
            display_count: 1,
            flags: 0,
            display_settings: valid_settings,
            ..Default::default()
        };
        single.displays[0] = NvMosaicGridTopoDisplayV2 {
            display_id,
            ..Default::default()
        };
        single
    };

    let mut split_grids = Vec::new();
    for g in &active_grids {
        let n = (g.display_count as usize).min(NV_MOSAIC_MAX_DISPLAYS);
        for d in &g.displays[..n] {
            if d.display_id == 0 {
                continue;
            }
            split_grids.push(make_single(d.display_id, g.display_settings));
        }
    }

    if split_grids.is_empty() {
        return Ok(false);
    }

    // Place the saved primary display (or center display for 3-monitor grids) first so
    // NVIDIA brings up the user's main monitor as primary immediately on Surround exit.
    let saved_primary = LAST_PRIMARY_DISPLAY_ID.load(Ordering::Relaxed);
    if saved_primary != 0 {
        if let Some(pos) = split_grids
            .iter()
            .position(|g| g.displays[0].display_id == saved_primary)
        {
            if pos != 0 {
                split_grids.swap(0, pos);
            }
        }
    } else if split_grids.len() == 3 {
        split_grids.swap(0, 1);
    }

    // Attempt 1: split all displays into independent 1x1 grids with valid display settings.
    if nv.set_grids(&split_grids).is_ok() {
        return Ok(true);
    }

    // Attempt 2: disable active Mosaic/Surround topology directly via EnableCurrentTopo(0).
    if let Some(enable_topo) = nv.enable_current_topo {
        if unsafe { enable_topo(0) } == NVAPI_OK {
            return Ok(true);
        }
    }

    // Attempt 3: revert to a single 1x1 primary display (subsequent DisplayConfig restore re-enables all monitors).
    nv.set_grids(&split_grids[..1])?;
    Ok(true)
}

/// Wait up to `timeout` using a single NVAPI session until Surround reports inactive
/// and Windows `QueryDisplayConfig` succeeds cleanly.
pub fn wait_until_surround_inactive(timeout: std::time::Duration) {
    let deadline = std::time::Instant::now() + timeout;
    std::thread::sleep(std::time::Duration::from_millis(800));
    let nv = NvApiSession::open().ok();
    while std::time::Instant::now() < deadline {
        let still_surround = nv
            .as_ref()
            .and_then(|s| s.enum_grids().ok())
            .is_some_and(|grids| grids.iter().any(|g| g.display_count > 1));
        if !still_surround && crate::display::capture().is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// Restore each display's pre-Surround `NV_SCALING` mode (e.g. Display / "Megjelenítő" scaling
/// instead of GPU scaling that NVIDIA Surround flips on). Returns `Ok(true)` if any display was updated.
pub fn restore_display_scaling() -> Result<bool> {
    let saved = saved_scaling_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if saved.is_empty() {
        return Ok(false);
    }
    let nv = NvApiSession::open()?;
    let Some(set_cfg) = nv.set_display_config else {
        return Ok(false);
    };
    let mut cfg = nv.read_display_config()?;
    let mut changed = false;
    for (targets, details) in cfg.target_vecs.iter().zip(cfg.detail_vecs.iter_mut()) {
        for (t, d) in targets.iter().zip(details.iter_mut()) {
            // Clear output-only / custom timing fields returned by GetDisplayConfig so
            // SetDisplayConfig keeps current DSC/DisplayID timings untouched instead of returning -1.
            d.connector = 0;
            d.tv_format = 0;
            d.timing_override = 0;
            d.timing = NvTiming::default();
            if let Some(&(_, wanted_scaling)) = saved.iter().find(|&&(id, _)| id == t.display_id) {
                if wanted_scaling != 0 && d.scaling != wanted_scaling {
                    d.scaling = wanted_scaling;
                    changed = true;
                }
            }
        }
    }
    if !changed {
        LAST_SCALING_RESTORE_FAILED.store(false, Ordering::Relaxed);
        return Ok(false);
    }
    // Per NVAPI spec, source_mode_info.color_format must be Unknown (0) and os_adapter_luid
    // must be NULL for NVIDIA adapters on SetDisplayConfig.
    for sm in &mut cfg._source_modes {
        sm.color_format = 0;
    }
    for path in &mut cfg.paths {
        path.os_adapter_luid = std::ptr::null_mut();
    }

    // Validate with the driver first before committing so an unsupported driver path
    // can never disturb live display modes or NVIDIA App scaling options.
    let mut rc = unsafe {
        set_cfg(
            cfg.paths.len() as u32,
            cfg.paths.as_mut_ptr(),
            NV_DISPLAYCONFIG_VALIDATE_ONLY,
        )
    };
    if rc != NVAPI_OK {
        // Fallback: clear source_mode_info so NVAPI validates target scaling only.
        for path in &mut cfg.paths {
            path.source_mode_info = std::ptr::null_mut();
        }
        rc = unsafe {
            set_cfg(
                cfg.paths.len() as u32,
                cfg.paths.as_mut_ptr(),
                NV_DISPLAYCONFIG_VALIDATE_ONLY,
            )
        };
    }
    if rc == NVAPI_OK {
        rc = unsafe {
            set_cfg(
                cfg.paths.len() as u32,
                cfg.paths.as_mut_ptr(),
                NV_DISPLAYCONFIG_SAVE_TO_PERSISTENCE,
            )
        };
    }
    drop(cfg);
    if rc != NVAPI_OK {
        LAST_SCALING_RESTORE_FAILED.store(true, Ordering::Relaxed);
        bail!("NvAPI_DISP_SetDisplayConfig(restore scaling) failed ({rc})");
    }
    LAST_SCALING_RESTORE_FAILED.store(false, Ordering::Relaxed);
    Ok(true)
}
