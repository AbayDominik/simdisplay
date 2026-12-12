Adds true 0 MB GPU/VRAM background tray mode and eliminates per-frame GUI and tray allocations.

### What's Improved
- **0 MB GPU / VRAM in Tray Mode:** Defers `eframe` and OpenGL context initialization when started with `--tray` or **Start hidden in the tray** until you open the window, keeping background GPU memory at 0 MB while you race.
- **Lower Idle & Active RAM Footprint:** Releases cached logs and monitor snapshots, shrinks buffers, and trims the Windows working set when hiding the window to the tray or initializing the tray icon.
- **Zero-Allocation GUI & Tray Hot Paths:** Caches `Config` and status strings across UI frames instead of deep-cloning on every repaint, avoids heap allocations on tray icon hover checks and right-click menu items, and uses stack UTF-16 buffers for Win32 window lookups.
