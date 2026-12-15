## Sim Display v1.1.3

### Bug Fixes & Optimizations

- **Fixed Non-English Windows GPU Driver Restart (`src/edid.rs`):** `pnputil.exe` Display adapter discovery is now 100% locale-independent (fixes `"no connected Display adapter found"` on Hungarian and other non-English Windows installations when applying or resetting EDID overrides).
- **Atomic `EDID_OVERRIDE` Cleanup (`src/edid.rs`):** Removes any prior `EDID_OVERRIDE` subkey before writing new blocks so stale block indices cannot linger.
- **Single-Session NVAPI Settle & Scaling Retry (`src/nvapi.rs`, `src/engine.rs`):** Eliminated repeated `nvapi64.dll` load/unload cycles during Surround exit settling and added a `DRIVER_RELOAD_ALLOWED` fallback retry when restoring NVIDIA Display scaling.

**Full Changelog:** https://github.com/AbayDominik/simdisplay/compare/v1.1.2...v1.1.3
