# Sim Display v1.2.2

### Polish & Fixes

- **Overview status indicator & monitor summary (`src/bin/sim-display-gui/main.rs`):** Replaced the missing `●` glyph next to `idle` with a painted status dot and added a `|` separator between monitors in the Overview spec summary.
- **Locale-independent startup task check (`src/sys.rs`):** Replaced English stderr matching in `task_query_state()` with Task Scheduler COM `GetTask()` `HRESULT` checks so non-English Windows locales detect elevated startup tasks accurately.
- **Complete Hungarian activity log translations (`src/i18n.rs`):** Added Hungarian translations for newer Surround, scaling recovery, hook, launch, and `revert.json` log messages.
