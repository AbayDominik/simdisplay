## Sim Display v1.1.2

### Surround Exit Scaling, Primary Display & Window Restoration Fix

- **Automatic NVIDIA Display Scaling Restore (`src/nvapi.rs`, `src/engine.rs`):** Snapshots every monitor's `NV_SCALING` mode before enabling Surround and restores it automatically on exit so **Perform scaling on / Méretező eszköz** returns to **Display (Megjelenítő)** instead of staying stuck on **GPU**.
- **Primary-First Surround Exit (`src/nvapi.rs`):** Records your Windows primary monitor's NVAPI `displayId` before entering Surround and puts it first when splitting back to independent displays, preventing NVIDIA from defaulting to a side monitor on exit.
- **Fixed Maximized Windows Staying Stranded on Side Monitors (`src/win_placement.rs`, `src/engine.rs`):** Restores maximized windows using a two-step `SW_SHOWNORMAL` → `SW_SHOWMAXIMIZED` move so Win32 relocates them back to their exact original monitors, plus a settle pause and follow-up pass after Surround exit to beat late Explorer `WM_DISPLAYCHANGE` repositioning.

**Full Changelog:** https://github.com/AbayDominik/simdisplay/compare/v1.1.1...v1.1.2
