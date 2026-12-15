//! Dynamic NVIDIA Surround / Mosaic control via `nvapi64.dll`.
//!
//! Loaded dynamically at runtime so non-NVIDIA systems incur zero dependency
//! or startup cost.

use anyhow::{anyhow, bail, Result};
use std::ffi::{c_char, c_void, CString};
use std::mem::{size_of, transmute};
use windows::core::{s, w};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

// Official NVAPI QueryInterface IDs (verified against NVAPI SDK / NvAPIWrapper).
const ID_INITIALIZE: u32 = 0x0150_E828;
const ID_UNLOAD: u32 = 0xD22B_DD7E;
const ID_GET_DISPLAY_ID_BY_NAME: u32 = 0xAE45_7190;
const ID_MOSAIC_ENUM_DISPLAY_GRIDS: u32 = 0xDF28_87AF;
const ID_MOSAIC_SET_DISPLAY_GRIDS: u32 = 0x4D95_9A89;
const ID_MOSAIC_ENABLE_CURRENT_TOPO: u32 = 0x5B1E_E971;

const NVAPI_OK: i32 = 0;
const NV_MOSAIC_MAX_DISPLAYS: usize = 64;
const NV_MOSAIC_SETDISPLAYTOPO_FLAG_CURRENT_GPU_TOPOLOGY: u32 = 1;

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

type FnQueryInterface = unsafe extern "C" fn(u32) -> *const c_void;
type FnInitialize = unsafe extern "C" fn() -> i32;
type FnUnload = unsafe extern "C" fn() -> i32;
type FnGetDisplayIdByName = unsafe extern "C" fn(*const c_char, *mut u32) -> i32;
type FnEnumDisplayGrids = unsafe extern "C" fn(*mut NvMosaicGridTopoV2, *mut u32) -> i32;
type FnSetDisplayGrids = unsafe extern "C" fn(*const NvMosaicGridTopoV2, u32, u32) -> i32;
type FnEnableCurrentTopo = unsafe extern "C" fn(u32) -> i32;

struct NvApiSession {
    module: HMODULE,
    unload: Option<FnUnload>,
    get_display_id_by_name: FnGetDisplayIdByName,
    enum_display_grids: FnEnumDisplayGrids,
    set_display_grids: FnSetDisplayGrids,
    enable_current_topo: Option<FnEnableCurrentTopo>,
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
            let enable_current_topo = {
                let ptr = unsafe { query(ID_MOSAIC_ENABLE_CURRENT_TOPO) };
                (!ptr.is_null())
                    .then(|| unsafe { transmute::<*const c_void, FnEnableCurrentTopo>(ptr) })
            };
            Ok(Self {
                module,
                unload,
                get_display_id_by_name,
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
