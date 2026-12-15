## Sim Display v1.0.0

### First Stable Release

Sim Display **v1.0.0** is the first stable release of the automatic Windows monitor layout manager for gaming, sim racing, and multi-monitor workstations.

### Highlights

- **Multi-Monitor Display Profiles:** Save and switch monitor layouts including resolution, exact refresh rate (batched single-pass `SetDisplayConfig`), orientation, per-monitor DPI scaling, primary monitor, HDR state, and mixed-resolution triple-screen setups.
- **Zero-Poll Event-Driven Automation:** Automatically switches layouts for configured games or fullscreen apps, isolates your active display, handles optional Alt-Tab restore/re-apply, and waits directly on the active game's Windows process handle (`WaitForMultipleObjects`) for **0 polls/sec** during gameplay and sub-millisecond restoration on exit.
- **Window Sizing & Desktop Recovery:** Span game windows across displays or apply custom borderless/windowed rectangles, restore desktop window placements safely (PID + class verified), recover automatically after unexpected interruptions, and restore instantly via the global emergency hotkey (`Ctrl+Alt+Shift+R`).
- **System Tray, Backup & Localization:** Lightweight resident tray daemon with an on-demand GUI process, **Settings > Backup & diagnostics** (Open data folder, Export/Import validated JSON config, Copy diagnostics), native Windows clipboard support, full **English & Hungarian** localization, and a companion CLI (`sim-display.exe`).
- **Branded Installer & Cryptographic Self-Updater:** Branded Windows installer and portable ZIP with crisp Windows-standard icons across all EXEs, plus a self-updater enforcing GitHub HTTPS host pinning, **Minisign (Ed25519)** signed checksums, **SHA-256** verification, ACL-restricted staging, and zero `.unwrap()` / `.expect()` across all production code.
- **Up-to-Date Dependencies & Docs:** Updated all Cargo dependencies (`eframe`/`egui` `0.38.1`, `windows` `0.101`, `ureq` `3.6`, `rfd` `0.18`, `ed25519-dalek` `3.0`) and refreshed `README.md` and `SECURITY.md`.

**Full Changelog:** https://github.com/AbayDominik/simdisplay/compare/v0.9.7...v1.0.0
