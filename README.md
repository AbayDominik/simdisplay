<div align="center">

<img src="assets/icon.png" alt="Sim Display icon" width="96" height="96" />

# Sim Display

**Save your monitor layouts. Switch them automatically when games launch.**

A lightweight, event-driven Windows utility for display profiles, mixed-resolution triples, NVIDIA Surround automation, EDID polarity matching, and window sizing.

[![Latest Release](https://img.shields.io/github/v/release/AbayDominik/simdisplay?display_name=tag&sort=semver&style=flat-square)](https://github.com/AbayDominik/simdisplay/releases)
[![Build](https://img.shields.io/github/actions/workflow/status/AbayDominik/simdisplay/build.yml?branch=main&style=flat-square&label=CI)](https://github.com/AbayDominik/simdisplay/actions)
[![Platform](https://img.shields.io/badge/platform-Windows%20x64-0078D6?style=flat-square)](#download--installation)
[![Languages](https://img.shields.io/badge/UI-English%20%7C%20Magyar-555?style=flat-square)](#features)
[![License](https://img.shields.io/github/license/AbayDominik/simdisplay?style=flat-square)](LICENSE)
[![Support](https://img.shields.io/badge/Support-PayPal-00457C?style=flat-square&logo=paypal&logoColor=white)](https://paypal.me/tuccat)

[Download](#download--installation) · [Quick Start](#quick-start) · [NVIDIA Surround & EDID](#nvidia-surround--edid-matching) · [Support](#support) · [Changelog](CHANGELOG.md) · [Report a Bug](https://github.com/AbayDominik/simdisplay/issues)

</div>

---

<p align="center">
  <img src="assets/overview.png" alt="Sim Display overview showing a mixed triple-monitor layout" width="820" />
</p>

## Why Sim Display?

- **Built for real rigs, not just single monitors** — supports mixed-resolution triples (e.g., `1920×1080` + `2560×1440` + `1920×1080`), exact refresh rates, orientation, HDR, monitor positions, and per-monitor DPI scaling.
- **NVIDIA Surround + G-Sync without manual tinkering** — toggles Surround per game, matches mismatched EDID sync polarities via reversible `EDID_OVERRIDE`, and restores your desktop and pre-Surround Display/GPU scaling automatically when the game exits.
- **Zero polling, zero injection** — no overlays, no game hooks, no frame capture. Sleeps when idle and waits directly on the game's process handle while playing.
- **Safe by design** — saves recovery state before every switch, includes a customizable global emergency restore hotkey, and verifies every auto-update with Minisign (Ed25519) and SHA-256.

---

## Features

| Area | What it does |
|---|---|
| **Display profiles** | Save and apply resolution, exact refresh rate, orientation, HDR, position, and DPI scaling. |
| **Mixed-resolution triples** | Build 3-monitor layouts with different resolutions and refresh rates (e.g., 1440p center + 1080p sides). |
| **NVIDIA Surround** | Automatically enable Surround per game so G-Sync stays active across triples, then restore your desktop on exit. |
| **EDID timing matcher** | Check connected monitors for timing/sync-polarity mismatches and apply or reset reversible Windows `EDID_OVERRIDE` entries. |
| **Game rules & fullscreen** | Trigger profiles from specific executables (including UWP/Xbox, launcher stubs, and multi-instance games) or any fullscreen app, with allowlists and exceptions. |
| **Monitor isolation** | Disable secondary displays while a game is running and re-enable them afterward. |
| **Window sizing** | Borderless multi-monitor span or custom rectangle, capture from a running window, optional launch delay, and separate launch target/Steam URL. |
| **Desktop restoration** | Restore display modes, scaling selection, and application window positions when a game exits (or on Alt-Tab outside Surround mode). |
| **Recovery & backups** | Automatic crash recovery, JSON config export/import with schema validation, and privacy-safe diagnostic summaries. |
| **System tray & CLI** | Control everything from the notification area or `sim-display.exe` in the terminal. |
| **Signed auto-updates** | Checks GitHub Releases over pinned HTTPS hosts and verifies Minisign (Ed25519) + SHA-256 signatures before installing. |
| **Localization** | Full English and Hungarian UI, status messages, and activity logs. |

---

## Download & Installation

Download the latest release from [**GitHub Releases**](https://github.com/AbayDominik/simdisplay/releases).

| Asset | Purpose |
|---|---|
| `sim-display-setup.exe` | Windows installer (installs to Program Files, asks for administrator approval). |
| `sim-display-portable-windows-x64.zip` | Extract and run anywhere — no installation required. |
| `sim-display-checksums.sha256` | SHA-256 checksums for the installer and portable archive. |
| `sim-display-checksums.sha256.minisig` | Minisign (Ed25519) signature for the checksum manifest. |

### Requirements
- **Windows 10 / 11 (64-bit)**
- No Rust toolchain or extra runtimes required
- **Starting with Windows as administrator** only works from Program Files, where the installer puts the app.
- **Administrator approval is needed to run the installer and its updates.** Profile switching and fullscreen automation do not need it (the portable version needs no installation). Approval is also requested for optional **EDID matching/resetting** and the **one-time NVIDIA Surround scaling-recovery setup**.

> **Windows SmartScreen:** Release executables are currently unsigned, so Windows may show an unknown-publisher warning on first launch. Unreleased test builds are available in the [Actions](https://github.com/AbayDominik/simdisplay/actions) tab as `sim-display-downloads` artifacts.

---

## Quick Start

1. **Save your desktop layout** — Open **Display layouts**, capture your current setup, and name it `desktop`.
2. **Create a gaming profile** — Capture or build a profile like `sim` (identical or mixed-resolution triples, custom refresh rates, or monitor isolation). Check the preview before applying, and use **Test: keep only this one** to verify individual displays.
3. **Add a game rule** — Open **Game rules**, pick your game's executable, and assign a display profile. Optionally enable monitor isolation or NVIDIA Surround.
4. **Configure window sizing (optional)** — Open **Window sizing** to span monitors or set a custom rectangle, or capture coordinates directly from a running window.
5. **Test recovery first** — Launch your game, confirm switching works, and remember **Restore displays** (app, tray, or your emergency hotkey if configured) returns you to your desktop at any time.

---

## NVIDIA Surround & EDID Matching

Sim Display includes built-in tooling for triple-monitor NVIDIA setups where G-Sync needs Surround active:

- **EDID Timing Matcher** — Scans connected displays for resolution, refresh rate, and sync-polarity mismatches that block Surround or cap refresh rates (e.g., `5760×1080 @ 240 Hz`). Apply or remove reversible Windows `EDID_OVERRIDE` entries directly from the app.
- **Per-game Surround toggle** — Enable **Use NVIDIA Surround** inside a game rule to merge monitors into a single logical Surround display while playing and automatically restore your normal desktop on exit. Alt-Tab restore is disabled while Surround is active.
- **One-time scaling-recovery setup** — Windows restricts per-monitor `ScalingConfig` registry keys to `SYSTEM`. Sim Display installs an on-demand scheduled task (`SimDisplayScalingRestore`) that runs as `SYSTEM` only when capturing or restoring your pre-Surround Display/GPU scaling selection. After a helper protocol update, reapprove **Set up once** once in Surround settings.

---

## Game Rules, Fullscreen & Window Sizing

- **Detection modes** (**Fullscreen automation**): watch **all fullscreen applications** or **selected executables** only, with configurable allowlists and always-ignored exceptions.
- **Alt-Tab & exit behavior**: restore displays immediately on focus loss (with an optional delay to ignore brief switches) or keep your gaming layout until the game closes.
- **Global emergency hotkey**: optional (unbound by default) — bind any shortcut under **Settings**, such as `Ctrl+Alt+Shift+R`, to restore displays instantly.
- **Window sizing**: configured separately from display profiles — supports **Borderless span**, **Custom rectangle**, **Capture from running window**, **Resize window now**, an optional delay for slow-starting games, and a separate launch target or Steam URL.
- **Safety checks**: Sim Display confirms before overwriting or deleting profiles and prevents deleting a profile referenced by a game rule.

---

## Performance & Architecture

Sim Display runs alongside your games without injecting into processes, adding overlays, or capturing frames:

- **Idle** — Sleeps on a condition variable until a config change, tray command, or window event arrives.
- **In game** — Blocks directly on the active game's Windows process handle (`WaitForMultipleObjects`) for zero polling overhead and instant restoration on exit.
- **Detection** — Uses Windows' `EVENT_SYSTEM_FOREGROUND` hook with zero-allocation UTF-16 rule matching (no process snapshots when only fullscreen detection is active).
- **Low-footprint GUI** — The settings UI runs in a separate process and exits completely when closed to the tray. Communication uses Overlapped Named Pipe I/O with delta-only snapshots, and the background engine trims its working set when idle.

---

## Updates & Security

- Checks GitHub Releases over pinned official HTTPS hosts (HTTPS-only redirects).
- Stages downloads in an ACL-restricted directory.
- Verifies the release checksum file with **Minisign (Ed25519)** and every archive/installer with **SHA-256**.
- Updates itself, with optional idle auto-updates. Installer updates go to Program Files and ask for administrator approval.
- Surfaces installer and portable-update errors directly in the activity log on relaunch.

Found a security issue? Please check [`SECURITY.md`](SECURITY.md) before opening a public issue.

---

## Reference

<details>
<summary><b>Command-line interface (<code>sim-display.exe</code>)</b></summary>

```text
sim-display.exe current
sim-display.exe list
sim-display.exe capture <name>
sim-display.exe sim-triple <name> [hz] [WxH] [sideWxH]
sim-display.exe apply <name>
sim-display.exe restore
sim-display.exe isolate [monitor]
sim-display.exe enable-all
sim-display.exe run
```

| Command | Description |
|---|---|
| `current` | Show the current display configuration. |
| `list` | List saved display profiles. |
| `capture <name>` | Capture the current display layout under `<name>`. |
| `sim-triple` | Create a 3-monitor profile, including mixed-resolution setups. |
| `apply <name>` | Apply a saved display profile. |
| `restore` | Restore the saved recovery configuration. |
| `isolate [monitor]` | Keep only the specified monitor active. |
| `enable-all` | Re-enable all connected monitors. |
| `run` | Run automation in this terminal. Ctrl+C restores your displays. |

```powershell
sim-display.exe capture desktop
sim-display.exe list
sim-display.exe apply sim
sim-display.exe restore
sim-display.exe enable-all
```

</details>

<details>
<summary><b>Configuration, recovery files & uninstalling</b></summary>

**User data (`%APPDATA%\sim-display\`)**

| File | Purpose |
|---|---|
| `config.json` | Settings, saved display profiles, and game rules. |
| `log.txt` | Activity and recovery logs. |
| `revert.json` | Recovery snapshot used if a display switch is interrupted. |
| `revert.json.corrupt-*.bak`, `revert.json.expired-*.bak` | Recovery snapshots that could not be used, kept as backups. |
| `config.json.corrupt.*.bak` | Preserved backup if `config.json` ever fails to parse (defaults load cleanly). |
| `cpu-diagnostic.log` | Optional thread CPU sampling log (when built with `--features cpu-diag`). |

**Protected scaling-recovery data (`%ProgramData%\sim-display\`)**

Created only if you enable the one-time NVIDIA Surround scaling-recovery helper. ACL-restricted to **Administrators** and **`SYSTEM`**, storing `sim-display-scaling-helper-*.exe` and `scaling-ipc\` (`snapshot.json`, `restart-pending`, `helper.log`).

**Backups & diagnostics**

Under **Settings → Backup & diagnostics**: **Open data folder**, **Export / Import config** (schema-validated JSON), and **Copy diagnostics** (privacy-safe summary for bug reports).

**Uninstalling**

Uninstall via **Windows Settings → Apps**. The uninstaller removes Windows startup entries, removes the scaling-recovery scheduled task if present, and asks whether to delete `%APPDATA%\sim-display\` (defaults to **No** so your profiles are kept across reinstalls).

</details>

<details>
<summary><b>Building from source & CPU diagnostics</b></summary>

Requires a stable Rust toolchain on Windows:

```bash
cargo fmt --all -- --check
cargo test --all-features --locked
cargo clippy --all-targets --all-features -- -D warnings
cargo build --release --all-features --locked
```

**Optional CPU diagnostics**

When built with `--features cpu-diag`, set the environment variable before launching the GUI to write per-thread CPU samples to `%APPDATA%\sim-display\cpu-diagnostic.log`:

```text
SIM_DISPLAY_CPU_DIAGNOSTICS=1
```

</details>

---

## Troubleshooting

<details open>
<summary><b>Monitors briefly go black when switching profiles</b></summary>

Normal Windows behavior when changing resolution, refresh rate, or HDR mode.
</details>

<details>
<summary><b>Exiting NVIDIA Surround restarts the display adapter (and browsers feel laggy)</b></summary>

Restoring NVIDIA's protected `ScalingConfig` registry key (Display vs. GPU scaling) requires a brief display driver restart — equivalent to `Win+Ctrl+Shift+B`. If Chrome or another Chromium browser falls back to software rendering afterward, press **`Shift+Esc`** inside the browser, select **GPU Process**, and click **End Process** to restore hardware acceleration without closing your tabs.
</details>

<details>
<summary><b>A game window does not resize correctly</b></summary>

Verify the rule points to the actual game executable (not a launcher stub). For games that create their window late, increase the optional resize delay.
</details>

<details>
<summary><b>An elevated (admin) game ignores window resizing</b></summary>

Windows blocks non-elevated processes from controlling elevated windows. Restart Sim Display as administrator if you need to resize an elevated game.
</details>

<details>
<summary><b>Displays did not return to my normal layout</b></summary>

Click **Restore displays** in the app or system tray, press your emergency restore hotkey (if configured in **Settings**), or run `sim-display.exe restore` / `sim-display.exe enable-all` from a terminal.
</details>

---

## Support

Sim Display is free and open-source. If it saves you time on your rig and you'd like to support development, you can send a tip via PayPal:

[![Support on PayPal](https://img.shields.io/badge/Support_via-PayPal-00457C?style=for-the-badge&logo=paypal&logoColor=white)](https://paypal.me/tuccat)

Stars, bug reports, and pull requests are just as appreciated!

---

## Contributing & License

Contributions, bug reports, and feature requests are welcome — see [`CONTRIBUTING.md`](CONTRIBUTING.md) and [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md).

Licensed under the [**GNU General Public License v3.0**](LICENSE).
