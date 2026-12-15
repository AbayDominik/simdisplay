## Sim Display v1.1.1

### Hotfix — NVIDIA Surround Exit

- **Fixed `NVAPI_INVALID_ARGUMENT (-5)` on Surround Exit (`src/nvapi.rs`):** `disable_surround()` now supplies valid non-zero `displaySettings` copied from the active Surround grid when splitting back into independent `1×1` displays, with automatic fallbacks to `NvAPI_Mosaic_EnableCurrentTopo(0)` and single-display `1×1` reset.
- **Prevented Transient `SetDisplayConfig` Error 31 (`src/engine.rs`):** `engine::revert` now waits for Windows DisplayConfig paths to settle after disabling Surround before restoring your multi-monitor desktop layout.

**Full Changelog:** https://github.com/AbayDominik/simdisplay/compare/v1.1.0...v1.1.1
