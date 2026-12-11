//! Dynamic `nvapi64.dll` loader for NVIDIA Surround / Mosaic mode switching.
use anyhow::{anyhow, bail, Context, Result};
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

const NVAPI_OK: i32 = 0;
const NVAPI_MAX_PHYSICAL_GPUS: usize = 64;
const NVAPI_MAX_MOSAIC_DISPLAYS: usize = 64;
const NVAPI_MAX_VIEWPORTS: usize = 16;

const ID_NVAPI_INITIALIZE: u32 = 0x0150E828;
const ID_NVAPI_UNLOAD: u32 = 0xD22BDD7E;
const ID_NVAPI_ENUM_PHYSICAL_GPUS: u32 = 0xE5AC921F;
const ID_NVAPI_MOSAIC_GET_SUPPORTED_TOPOS: u32 = 0x410B58A9;
const ID_NVAPI_MOSAIC_GET_CURRENT_TOPO: u32 = 0xEC329A4E;
const ID_NVAPI_MOSAIC_ENABLE_CURRENT_TOPO: u32 = 0x5F6BF8FA;
const ID_NVAPI_MOSAIC_GET_DISPLAY_VIEWPORTS_BY_RES: u32 = 0xDC6DC8D3;
const ID_NVAPI_MOSAIC_SET_DISPLAY_GRIDS: u32 = 0x4D9661DC;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NvMosaicTopoBrief {
    topo: i32,
    enabled: u32,
    counts: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvMosaicDisplaySetting {
    version: u32,
    width: u32,
    height: u32,
    bpp: u32,
    freq: u32,
}

impl Default for NvMosaicDisplaySetting {
    fn default() -> Self {
        Self {
            version: (size_of::<Self>() as u32) | (1 << 16),
            width: 0,
            height: 0,
            bpp: 32,
            freq: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvMosaicViewport {
    display_id: u32,
    rect: NvRect,
    bezel_width: i32,
    bezel_height: i32,
    display_settings: NvMosaicDisplaySetting,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvMosaicDisplayGrid {
    version: u32,
    topo: i32,
    viewports: [NvMosaicViewport; NVAPI_MAX_VIEWPORTS],
    num_viewports: u32,
    overlap_x: i32,
    overlap_y: i32,
}

type FnNvInitialize = unsafe extern "C" fn() -> i32;
type FnNvUnload = unsafe extern "C" fn() -> i32;
type FnNvEnumPhysicalGpus = unsafe extern "C" fn(*mut *mut c_void, *mut i32) -> i32;
type FnNvMosaicGetSupportedTopos =
    unsafe extern "C" fn(*mut NvMosaicTopoBrief, *mut u32, u32) -> i32;
type FnNvMosaicGetCurrentTopo = unsafe extern "C" fn(i32, *mut u32) -> i32;
type FnNvMosaicEnableCurrentTopo = unsafe extern "C" fn(i32, u32) -> i32;
type FnNvMosaicGetDisplayViewportsByRes = unsafe extern "C" fn(
    i32,
    u32,
    u32,
    *mut NvMosaicViewport,
    *mut u32,
    NvMosaicDisplaySetting,
) -> i32;
type FnNvMosaicSetDisplayGrids = unsafe extern "C" fn(*const NvMosaicDisplayGrid, u32, u32) -> i32;

pub struct NvApi {
    module: HMODULE,
    query_interface: unsafe extern "C" fn(u32) -> *const c_void,
    unload_fn: Option<FnNvUnload>,
}

impl NvApi {
    pub fn load() -> Result<Self> {
        let wide: Vec<u16> = "nvapi64.dll"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let module = unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }
            .context("failed to load nvapi64.dll (is an NVIDIA driver installed?)")?;

        let qi_sym = unsafe { GetProcAddress(module, windows::core::s!("nvapi_QueryInterface")) }
            .ok_or_else(|| anyhow!("nvapi_QueryInterface not found in nvapi64.dll"))?;
        let query_interface: unsafe extern "C" fn(u32) -> *const c_void =
            unsafe { std::mem::transmute(qi_sym) };

        let init_ptr = unsafe { query_interface(ID_NVAPI_INITIALIZE) };
        if init_ptr.is_null() {
            unsafe {
                let _ = FreeLibrary(module);
            }
            bail!("NvAPI_Initialize symbol missing");
        }
        let nv_init: FnNvInitialize = unsafe { std::mem::transmute(init_ptr) };
        let status = unsafe { nv_init() };
        if status != NVAPI_OK {
            unsafe {
                let _ = FreeLibrary(module);
            }
            bail!("NvAPI_Initialize failed with status {status}");
        }

        let unload_ptr = unsafe { query_interface(ID_NVAPI_UNLOAD) };
        let unload_fn = if unload_ptr.is_null() {
            None
        } else {
            Some(unsafe { std::mem::transmute::<*const c_void, FnNvUnload>(unload_ptr) })
        };

        Ok(Self {
            module,
            query_interface,
            unload_fn,
        })
    }

    unsafe fn fn_ptr<T>(&self, id: u32, name: &str) -> Result<T> {
        let p = (self.query_interface)(id);
        if p.is_null() {
            bail!("{name} is not available in this NVIDIA driver");
        }
        Ok(std::mem::transmute_copy(&p))
    }

    pub fn gpu_count(&self) -> Result<i32> {
        let f: FnNvEnumPhysicalGpus =
            unsafe { self.fn_ptr(ID_NVAPI_ENUM_PHYSICAL_GPUS, "NvAPI_EnumPhysicalGPUs")? };
        let mut gpus: [*mut c_void; NVAPI_MAX_PHYSICAL_GPUS] =
            [std::ptr::null_mut(); NVAPI_MAX_PHYSICAL_GPUS];
        let mut count: i32 = 0;
        let st = unsafe { f(gpus.as_mut_ptr(), &mut count) };
        if st != NVAPI_OK {
            bail!("NvAPI_EnumPhysicalGPUs failed ({st})");
        }
        Ok(count)
    }

    pub fn enable_surround_5760x1080(&self, max_hz: u32) -> Result<u32> {
        let _gpus = self.gpu_count()?;
        let get_topos: FnNvMosaicGetSupportedTopos = unsafe {
            self.fn_ptr(
                ID_NVAPI_MOSAIC_GET_SUPPORTED_TOPOS,
                "NvAPI_Mosaic_GetSupportedTopos",
            )?
        };
        let get_cur: FnNvMosaicGetCurrentTopo = unsafe {
            self.fn_ptr(
                ID_NVAPI_MOSAIC_GET_CURRENT_TOPO,
                "NvAPI_Mosaic_GetCurrentTopo",
            )?
        };
        let enable_topo: FnNvMosaicEnableCurrentTopo = unsafe {
            self.fn_ptr(
                ID_NVAPI_MOSAIC_ENABLE_CURRENT_TOPO,
                "NvAPI_Mosaic_EnableCurrentTopo",
            )?
        };

        let mut topos = [NvMosaicTopoBrief::default(); NVAPI_MAX_MOSAIC_DISPLAYS];
        let mut topo_count: u32 = 0;
        let st = unsafe {
            get_topos(
                topos.as_mut_ptr(),
                &mut topo_count,
                NVAPI_MAX_MOSAIC_DISPLAYS as u32,
            )
        };
        if st != NVAPI_OK || topo_count == 0 {
            bail!("NvAPI_Mosaic_GetSupportedTopos returned status {st} (count={topo_count})");
        }

        let chosen = topos[..(topo_count as usize).min(NVAPI_MAX_MOSAIC_DISPLAYS)]
            .iter()
            .find(|t| t.counts >= 3)
            .copied()
            .unwrap_or(topos[0]);

        let mut enabled: u32 = 0;
        let _ = unsafe { get_cur(chosen.topo, &mut enabled) };

        let mut applied_hz = max_hz;
        if let Ok(get_vp) = unsafe {
            self.fn_ptr::<FnNvMosaicGetDisplayViewportsByRes>(
                ID_NVAPI_MOSAIC_GET_DISPLAY_VIEWPORTS_BY_RES,
                "NvAPI_Mosaic_GetDisplayViewportsByResolution",
            )
        } {
            for hz in [240u32, 180, 165, 144, 120, 60] {
                if max_hz > 0 && hz > max_hz {
                    continue;
                }
                let mut vps: [NvMosaicViewport; NVAPI_MAX_VIEWPORTS] = unsafe { zeroed() };
                let mut vp_count: u32 = 0;
                let setting = NvMosaicDisplaySetting {
                    width: 5760,
                    height: 1080,
                    freq: hz,
                    ..Default::default()
                };
                let probe = unsafe {
                    get_vp(
                        chosen.topo,
                        5760,
                        1080,
                        vps.as_mut_ptr(),
                        &mut vp_count,
                        setting,
                    )
                };
                if probe == NVAPI_OK && vp_count >= 3 {
                    applied_hz = hz;
                    if let Ok(set_grids) = unsafe {
                        self.fn_ptr::<FnNvMosaicSetDisplayGrids>(
                            ID_NVAPI_MOSAIC_SET_DISPLAY_GRIDS,
                            "NvAPI_Mosaic_SetDisplayGrids",
                        )
                    } {
                        let mut grid = NvMosaicDisplayGrid {
                            version: (size_of::<NvMosaicDisplayGrid>() as u32) | (1 << 16),
                            topo: chosen.topo,
                            viewports: vps,
                            num_viewports: vp_count,
                            overlap_x: 0,
                            overlap_y: 0,
                        };
                        for vp in grid.viewports.iter_mut().take(vp_count as usize) {
                            vp.display_settings.width = 5760;
                            vp.display_settings.height = 1080;
                            vp.display_settings.bpp = 32;
                            vp.display_settings.freq = hz;
                        }
                        let _ = unsafe { set_grids(&grid, 1, 0) };
                    }
                    break;
                }
            }
        }

        let st_enable = unsafe { enable_topo(chosen.topo, 1) };
        if st_enable != NVAPI_OK {
            bail!("NvAPI_Mosaic_EnableCurrentTopo failed ({st_enable})");
        }
        Ok(applied_hz)
    }

    pub fn disable_surround(&self) -> Result<()> {
        let get_topos: FnNvMosaicGetSupportedTopos = unsafe {
            self.fn_ptr(
                ID_NVAPI_MOSAIC_GET_SUPPORTED_TOPOS,
                "NvAPI_Mosaic_GetSupportedTopos",
            )?
        };
        let enable_topo: FnNvMosaicEnableCurrentTopo = unsafe {
            self.fn_ptr(
                ID_NVAPI_MOSAIC_ENABLE_CURRENT_TOPO,
                "NvAPI_Mosaic_EnableCurrentTopo",
            )?
        };
        let mut topos = [NvMosaicTopoBrief::default(); NVAPI_MAX_MOSAIC_DISPLAYS];
        let mut count: u32 = 0;
        let st = unsafe {
            get_topos(
                topos.as_mut_ptr(),
                &mut count,
                NVAPI_MAX_MOSAIC_DISPLAYS as u32,
            )
        };
        if st == NVAPI_OK {
            for t in topos
                .iter()
                .take((count as usize).min(NVAPI_MAX_MOSAIC_DISPLAYS))
            {
                if t.enabled != 0 {
                    let r = unsafe { enable_topo(t.topo, 0) };
                    if r != NVAPI_OK {
                        bail!("disabling Mosaic topo {} failed ({r})", t.topo);
                    }
                }
            }
        }
        Ok(())
    }
}

impl Drop for NvApi {
    fn drop(&mut self) {
        unsafe {
            if let Some(u) = self.unload_fn {
                let _ = u();
            }
            if !self.module.is_invalid() {
                let _ = FreeLibrary(self.module);
            }
        }
    }
}

pub fn apply_surround_5760x1080(max_hz: u32) -> Result<u32> {
    NvApi::load()?.enable_surround_5760x1080(max_hz)
}

pub fn restore_from_surround() -> Result<()> {
    NvApi::load()?.disable_surround()
}
