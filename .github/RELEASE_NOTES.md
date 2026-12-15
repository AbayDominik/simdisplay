## Sim Display v1.1.4

### Hotfix — Safe NVIDIA Display Scaling Restore

- **Fixed `NvAPI_DISP_SetDisplayConfig(restore scaling) failed (-1)` (`src/nvapi.rs`):** Clears output-only / custom timing fields returned by `GetDisplayConfig` (`timing`, `timing_override`, `connector`, `tv_format`, `color_format`, `os_adapter_luid`) and pre-validates with `NV_DISPLAYCONFIG_VALIDATE_ONLY` before committing (with no forced GPU driver reload) so **Display (Megjelenítő)** + **Aspect Ratio (Oldalarány)** scaling restores cleanly and safely on DSC/DisplayID panels.

**Full Changelog:** https://github.com/AbayDominik/simdisplay/compare/v1.1.3...v1.1.4
