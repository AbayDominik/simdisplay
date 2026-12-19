# Sim Display

**Save your monitor layouts. Switch between them automatically when games launch.**

Sim Display is a Windows utility for managing display configurations. Save your desktop setup, create gaming profiles, and let the application switch between them automatically when your games run.

[**Download latest release**](https://github.com/AbayDominik/simdisplay/releases) · [Report a bug](https://github.com/AbayDominik/simdisplay/issues) · [Browse source code](https://github.com/AbayDominik/simdisplay/tree/main/src)

[![Latest Release](https://img.shields.io/github/v/release/AbayDominik/simdisplay?display_name=tag&sort=semver)](https://github.com/AbayDominik/simdisplay/releases)
[![License](https://img.shields.io/github/license/AbayDominik/simdisplay)](LICENSE)
![Platform](https://img.shields.io/badge/platform-Windows%20x64-0078D6)

---

## Contents

- [Features](#features)
- [Download and installation](#download-and-installation)
- [Getting started](#getting-started)
- [Display profiles](#display-profiles)
- [Game rules and fullscreen automation](#game-rules-and-fullscreen-automation)
- [Window sizing](#window-sizing)
- [Command-line interface](#command-line-interface)
- [Configuration and recovery](#configuration-and-recovery)
- [Performance and background operation](#performance-and-background-operation)
- [Updates](#updates)
- [Troubleshooting](#troubleshooting)
- [Building from source](#building-from-source)
- [License](#license)

## Features

| Feature | Description |
|---|---|
| Display profiles | Save and apply resolution, exact refresh rate, orientation, HDR, monitor position, and DPI scaling. |
| Mixed-resolution triples | Create three-monitor layouts with different resolutions, such as a 1440p center and 1080p sides. |
| NVIDIA Surround & EDID matcher | Automatically toggle NVIDIA Surround per game (so G-Sync stays active across triples) and match mismatched EDID sync polarities across mixed monitors via reversible Windows `EDID_OVERRIDE`. |
| Automatic switching | Apply saved display profiles when configured games start. |
| Monitor isolation | Turn off other monitors while a game is running. |
| Fullscreen detection | Monitor all fullscreen applications or only selected executables. |
| Window sizing | Span multiple displays or apply a custom window position and size. |
| Automatic restoration | Restore your previous display configuration and desktop window positions when a game exits. |
| Alt-Tab handling | Optionally restore displays when switching away from a game. |
| Recovery | Recover saved display configurations after an unexpected interruption. |
| Backup & diagnostics | Export/import JSON config backups, open the data folder, and copy troubleshooting summaries from Settings. |
| System tray | Manage the application and access recovery options from the Windows notification area. |
| Command line | Capture, list, apply and restore display configurations from the terminal. |
| Automatic updates | Check GitHub Releases over pinned HTTPS hosts and verify updates with Minisign (Ed25519) and SHA-256. |
| Localization | English and Hungarian interface, status messages and activity logs. |

## Download and installation

Download the latest stable version from the [GitHub Releases page](https://github.com/AbayDominik/simdisplay/releases).

Two packages are available:

| File | Description |
|---|---|
| `sim-display-setup.exe` | Installs Sim Display for your Windows user and creates a Start menu shortcut. |
| Portable ZIP | Extract the archive and run the application without installing it. |

SHA-256 checksums are published alongside both downloads.

**Requirements**
- 64-bit Windows.
- No Rust installation required.
- No administrator rights required for normal installation and operation.

> **Windows SmartScreen:** The executables are currently unsigned. Windows may therefore display an unknown-publisher warning when launching them. Removing this warning requires a trusted Authenticode code-signing certificate. Even after signing, SmartScreen reputation may take time to build.

For unreleased builds, download the `sim-display-downloads` artifact from a successful workflow run in the repository's [Actions](https://github.com/AbayDominik/simdisplay/actions) tab.

## Getting started

### 1. Save your normal desktop layout

Start Sim Display from the Start menu or run the portable executable.

The **Overview** page displays your current monitor arrangement. Hover over a display to see its details.

Open **Display layouts**, capture your current configuration and give it a name such as `desktop`.

### 2. Create a gaming profile

Create another profile for your gaming setup, for example `sim`.

You can use:
- Three monitors with identical resolutions.
- Mixed-resolution configurations, such as 1440p in the center and 1080p on the sides.
- Different refresh rates and monitor positions, provided the resulting configuration is supported by your displays.

Check the profile preview before applying it.

You can also use **Test: keep only this one** to verify individual monitor isolation.

### 3. Add a game rule

Open **Game rules**, browse to your game's executable and select the display profile you want to use.

Configure monitor isolation and other automation settings as needed.

Sim Display supports UWP/Xbox games, launcher stubs and multi-instance executables.

### 4. Configure window sizing (optional)

Open **Window sizing** to create a resize profile for your game.

You can configure the game to span your entire display layout or use a custom window position and size.

### 5. Test everything

Start your game and check that the correct display profile is applied.

Use **Restore displays** in the application or system tray to return to your normal setup whenever needed.

It is worth testing your profiles manually before relying on automatic switching.

## Display profiles

Display profiles store your monitor configuration so it can be applied again whenever needed.

A profile can contain:

- Display resolution.
- Refresh rate.
- Monitor position and arrangement.
- DPI scaling.

Profiles can be captured from your current desktop configuration or created as three-monitor layouts.

Sim Display also supports mixed-resolution triples, allowing configurations such as:

| Monitor | Resolution |
|---|---|
| Left | 1920 × 1080 |
| Center | 2560 × 1440 |
| Right | 1920 × 1080 |

The example above is a 1080p + 1440p + 1080p layout. Actual supported modes depend on your monitors and Windows display configuration.

Before replacing or deleting a saved profile, Sim Display asks for confirmation. A profile cannot be deleted while a game rule still uses it.

## Game rules and fullscreen automation

Game rules connect individual executables to saved display profiles.

You can enable or disable rules without deleting them.

### Fullscreen detection

Open **Fullscreen automation** in the Workspace navigation.

Two detection modes are available:

- **All fullscreen applications:** Detect fullscreen applications automatically.
- **Selected executables:** Only detect applications enabled in your game rules.

You can configure executable allowlists and exceptions. Exceptions are always ignored.

### Restoration behavior

Sim Display can restore your previous display configuration when a game exits.

Alt-Tab restoration is optional. You can choose between restoring your displays immediately when the game loses focus or keeping the gaming layout until the game exits.

A global emergency restore hotkey is also available under Settings. It defaults to `Ctrl+Alt+Shift+R` and can be customized or cleared to disable it.

## Window sizing

Window sizing is managed separately from display profiles.

Each game can have a saved window-resize configuration.

Available options include:

- **Borderless span:** Resize a game window to span the entire display layout.
- **Custom rectangle:** Set a custom window position, width and height.
- **Capture from running window:** Capture coordinates directly from an already running game.
- **Resize window now:** Immediately apply a saved resize configuration.

New game rules resize windows after detection. An optional delay is available for games that take longer to create their windows.

You can also configure a separate launch target, allowing Sim Display to start a game or open a Steam URL.

If a game runs as administrator, Sim Display may also need to be restarted with administrator privileges to control its window.

## Command-line interface

Sim Display includes a command-line executable named `sim-display.exe`.

### Available commands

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
| `capture <name>` | Capture the current display configuration. |
| `sim-triple` | Create a three-monitor profile, including mixed-resolution layouts. |
| `apply <name>` | Apply a saved display profile. |
| `restore` | Restore the saved recovery configuration. |
| `isolate [monitor]` | Isolate a monitor. |
| `enable-all` | Re-enable all connected monitors. |
| `run` | Start the application. |

For example:

```powershell
sim-display.exe capture desktop
sim-display.exe list
sim-display.exe apply sim
sim-display.exe restore
sim-display.exe enable-all
```

## Configuration and recovery

All configuration, logs and recovery information are stored in:

```text
%APPDATA%\sim-display\
```

| File | Purpose |
|---|---|
| `config.json` | Application settings, saved profiles and game rules. |
| `log.txt` | Application logs. |
| `revert.json` | Saved display configuration used for recovery. |

### Automatic recovery

If a display switch is interrupted, Sim Display checks for a saved recovery configuration when it starts again.

You can also use **Enable all monitors / restore layout** to restore the saved layout or re-enable all connected monitors.

If `config.json` cannot be parsed, the original file is preserved in a uniquely named backup:

```text
config.json.corrupt.*.bak
```

The application then loads its default settings.

### Backup & diagnostics

Under **Settings > Backup & diagnostics**, you can:

- **Open data folder:** Jump straight to `%APPDATA%\sim-display\` in File Explorer.
- **Export config / Import config:** Save a JSON backup of your profiles, rules, and settings, or import a backup after full schema validation.
- **Copy diagnostics:** Copy a privacy-safe summary of your displays, settings, and recent activity logs to the clipboard for bug reports.

### Uninstalling

Uninstall Sim Display through **Windows Settings > Apps**.

The uninstaller removes the application's Windows startup entries and asks whether you also want to delete your saved profiles, configuration, and logs in `%APPDATA%\sim-display\` (defaulting to **No** to keep your data).

If you choose to keep your data, reinstalling the application does not require setting up your profiles again.

## Performance and background operation

Sim Display runs alongside your games. It does not inject into game processes, install an overlay or capture game frames.

The background engine is event-driven and avoids unnecessary polling across every state:

- **Idle:** Sleeps on a condition variable until a configuration change, tray command, or foreground window event arrives.
- **During gameplay:** Waits directly on the active game's Windows process handle (`WaitForMultipleObjects`) for zero polling overhead and sub-millisecond display restoration when the game exits.
- **Process & focus detection:** Uses Windows' `EVENT_SYSTEM_FOREGROUND` hook for instant game detection and Alt-Tab handling, with zero-allocation UTF-16 rule matching and no process snapshots at all when only fullscreen automation is enabled.
- **System tray & IPC:** The GUI runs in a separate process that exits completely when closed to the tray; communication uses Overlapped Named Pipe I/O and delta-only state snapshots, and the resident daemon trims its working set when idle.

The optional Alt-Tab delay can be increased to ignore brief focus changes.

Actual CPU and memory usage depend on the application state and enabled features. Sim Display does not add work to a game's rendering loop.

### CPU diagnostics

When built with `--features cpu-diag`, enable optional per-thread CPU sampling by setting the following environment variable before launching the GUI:

```text
SIM_DISPLAY_CPU_DIAGNOSTICS=1
```

Diagnostic samples are written to:

```text
%APPDATA%\sim-display\cpu-diagnostic.log
```

## Updates

Sim Display includes a built-in GitHub Releases update checker.

The updater can:

- Check GitHub Releases over pinned official GitHub HTTPS hosts (with HTTPS-only redirects).
- Download available updates into an ACL-restricted staging directory.
- Verify signed release checksums with Minisign (Ed25519) and verify downloaded installers/archives with SHA-256.
- Apply updates automatically via the built-in self-updater while preserving custom installation directories.
- Optionally perform automatic updates while idle.

You can also check for the latest version manually on the [Releases page](https://github.com/AbayDominik/simdisplay/releases).

## Troubleshooting

**My monitors briefly go black when switching profiles.**

This is normal during certain Windows display-mode changes. Changing resolution or refresh rate can cause screens to blink briefly.

**A game window does not resize correctly.**

Check that the correct executable is assigned to the game rule. For games that create their window later, try increasing the optional resize delay.

**A game runs as administrator and Sim Display cannot control its window.**

Sim Display may also need to run with administrator privileges to interact with an elevated game window.

**My displays do not return to their previous configuration.**

Use **Restore displays** in the application or system tray. You can also use the `restore` or `enable-all` command from the CLI.

Keep a recovery option available when testing new profiles.

## Building from source

Rust is only required if you want to compile or modify Sim Display. It is not needed to install or run the Windows downloads.

With the stable Rust toolchain installed, run:

```bash
cargo fmt --all -- --check
cargo test --locked
cargo build --release --locked
```

The application uses Windows display-configuration APIs and is designed to run on Windows.

## License

Sim Display is licensed under the [GNU General Public License v3.0](LICENSE).
