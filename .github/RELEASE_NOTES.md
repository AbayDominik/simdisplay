## Sim Display v1.1.0

### What's New — NVIDIA Surround Automation & EDID Timing Matcher

- **G-Sync Across Triple Monitors via Automatic NVIDIA Surround (`src/nvapi.rs`):** Enable **"Use NVIDIA Surround (enables G-Sync across triples)"** on any Game Rule to automatically switch into a single logical Surround display (e.g. `5760x1080 @ 240 Hz`) when the game launches, then automatically exit Surround and restore your normal multi-monitor desktop when the game closes. Alt-Tab restore is automatically disabled while Surround is active.
- **Built-In Surround EDID Timing Matcher (`src/edid.rs`):** Under **Layouts > NVIDIA Surround & EDID Timing Matcher**, inspect live EDID sync polarity and pixel-clock compatibility across mixed monitors (e.g. `1440p 300 Hz` center + `1080p 240 Hz` sides) and fix `120 Hz` Surround caps in one click via reversible Windows `EDID_OVERRIDE` + display adapter restart—preserving native `1440p 300 Hz` and G-Sync/DisplayID blocks, with 1-click **Reset EDID overrides**.
- **Optional Emergency Hotkey & Localization:** The emergency restore hotkey is now unbound by default (optional in Settings), and all new UI controls are localized in English and Hungarian and verified with real mixed-triple EDID tests.

**Full Changelog:** https://github.com/AbayDominik/simdisplay/compare/v1.0.0...v1.1.0
