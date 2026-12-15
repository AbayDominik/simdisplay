## Sim Display v1.1.5

### Reliable Surround Exit & Automatic NVIDIA Display Scaling Restore

- **Fixed Wrong `NvAPI_Mosaic_EnableCurrentTopo` Interface ID (`src/nvapi.rs`):** The initial v1.1.5 build looked up `0x5B1EE971` instead of NVIDIA's official `0x5F1AA66C`, so the native Control Panel disable path was never called and Surround exit always fell back to `SetDisplayGrids`, failing with `-149` (`NVAPI_TOPO_NOT_POSSIBLE`) and leaving desktop restore stuck on `SetDisplayConfig(extend) failed: 31`. The correct ID is now used and Surround is polled for clean teardown first.
- **Layered Surround Exit Fallbacks (`src/nvapi.rs`):** If the native disable path fails, `disable_surround()` retries with each monitor's saved native mode, then the active Surround grid's known-valid mode, then a single-display `1×1` reset—with full per-attempt error reporting if all paths fail.
- **Automatic Display (Megjelenítő) Scaling Restore (`src/nvapi.rs`, `src/engine.rs`):** Pre-Surround `NV_SCALING` values are captured per monitor with the documented three-pass `NvAPI_DISP_GetDisplayConfig` protocol, protected from being overwritten by an active Surround topology, and persisted so crash recovery can restore them too. After Surround exit, `restore_display_scaling()` validates and applies the saved Display/Balanced scaling via `NvAPI_DISP_SetDisplayConfig` (`SAVE_TO_PERSISTENCE`), verifies the read-back value, falls back through sanitized/target-only configs and transient retries, and now also runs when `revert.json` is missing or desktop layout restore fails.

**Full Changelog:** https://github.com/AbayDominik/simdisplay/compare/v1.1.4...v1.1.5
