## Sim Display v0.9.4

### What's Changed

- **Security & Memory Safety:** Hardened elevated startup task XML staging, batch hook argument validation, de-elevated launching, GitHub-pinned HTTPS updater staging/scripts, and `TOKEN_USER` buffer alignment.
- **Display & Windowing Reliability:** Eliminated double screen flicker on DPI/exact-Hz profile switches, added `QueryDisplayConfig` buffer retries, fixed high-bandwidth pixel clock math, eliminated SDR HDR-toggle stalls, fixed title-filtered window matching, and protected window restoration against recycled `HWND`s.
- **Tray, Engine & Recovery:** Fixed raw `.ico` tray icon loading, eliminated dropped tray messages during popup menus, added an unconfirmed-profile confirmation banner & reliable 15s rollback, enabled multi-rule disambiguation by path/window title, and hardened `config.json`/`revert.json`/log synchronization.
- **Performance & Modularity:** Throttled GUI IPC polling with incremental log updates, eliminated per-drag-frame DisplayConfig queries, stack-buffered process path lookups, and modularized `sim-display-gui`.

**Full Changelog:** https://github.com/AbayDominik/simdisplay/compare/v0.9.3...v0.9.4
