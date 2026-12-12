# Sim Display

Sim Display is a Windows utility for saving monitor layouts and switching them
automatically when configured games run. It includes a system-tray app and a
command-line tool.

## Features

- Capture and apply monitor profiles, including resolution, refresh rate,
  position, and DPI scaling.
- Create a three-monitor side-by-side profile for a sim-racing setup, or test
  single-monitor isolation before saving a rule.
- Confirm before replacing or deleting a saved display profile, and prevent
  deleting a profile while a game rule still uses it.
- Optionally turn off other monitors for a configured game or detected
  fullscreen app, with customizable executable allowlists and exceptions.
- Resize a game window to span the display layout or a custom rectangle, or
  capture coordinates directly from a running game window.
- Automatically apply or manually trigger a saved window-resize rule for a game
  with **Resize window now**.
- Restore the previous display configuration when a game exits, optionally
  restore on Alt-Tab, or trigger an optional global emergency restore hotkey.
- Automatic background engine crash recovery and support for UWP/Xbox games,
  launcher stubs, and multi-instance executables.
- Full English and Hungarian (`Magyar`) interface, status, and activity log
  localization.

Display-mode changes can cause the screens to blink briefly. Keep the recovery
option in the tray menu available while testing a new profile.

## Download and install

For a stable version, download **`sim-display-setup.exe`** from the repository's
**Releases** page and run it. It installs the app for your Windows user and
adds a Start menu shortcut; **you do not need Rust or administrator rights**.
The portable ZIP is available too if you would rather extract and run the app
without installing it. A SHA-256 checksum is published alongside both files.
Executables in both downloads are currently unsigned, so Windows may show a
SmartScreen warning when you run them. Removing the unknown-publisher warning
requires signing the executables with a trusted Authenticode code-signing
certificate; a newly signed app may still need time to build SmartScreen
reputation.

For an unreleased build, download the **`sim-display-downloads`** artifact from
a successful workflow run in the **Actions** tab. These downloads are built
for 64-bit Windows.

## First run

1. Start **Sim Display** from the Start menu. The **Overview** page shows your
   current monitor arrangement; hover over a display for its full details.
2. Open **Display layouts** and capture your normal layout as `desktop`.
3. If you have three monitors, create a triple profile such as `sim` (or use
   **Test: keep only this one** to verify individual monitor isolation). Choose
   a resolution and refresh rate supported by all three, then check its
   preview.
4. Open **Game rules**, browse to the game's `.exe`, select a layout, and
   configure monitor isolation if needed. Open the dedicated **Window sizing**
   page to manage resize profiles; choose a borderless span across displays,
   enter a custom desktop position and size, or click **Capture from running
   window** while the game is open. New rules resize immediately after
   detection; increase the optional delay only if a game creates its window
   later. Use **Resize window now** to apply the saved rule to a running game.
   A separate optional launch target lets the app start the game or a Steam URL.
5. Test the rule before relying on it. Use **Restore displays** in the header,
   the tray menu, or an optional **Emergency restore hotkey** (unbound by
   default under **Settings**) to recover the saved layout.

Open **Fullscreen automation** in the Workspace navigation. Choose to detect
every fullscreen app or only enabled game rules you add; each game can be
enabled or disabled without deleting its rule, and exceptions are always
ignored. You can also choose whether Alt-Tab restores displays immediately or
keeps them off until the fullscreen game exits. These settings are saved to
the per-user configuration. Choose **Magyar** under **Settings > Language** to
switch the interface to Hungarian; this preference is saved as well.

If a game runs as administrator, Sim Display may also need to be restarted as
administrator to control its window (or configured to start elevated with
Windows without a UAC prompt).

## Command line

```text
sim-display.exe current
sim-display.exe list
sim-display.exe capture <name>
sim-display.exe sim-triple <name> [hz] [WxH]
sim-display.exe apply <name>
sim-display.exe isolate [monitor]
sim-display.exe enable-all
sim-display.exe run
```

For example, `sim-display.exe apply sim` applies the saved `sim` profile, and
`sim-display.exe enable-all` re-enables all connected monitors.

## Files and recovery

Configuration, logs, and the saved recovery layout are stored in
`%APPDATA%\sim-display\` (`config.json`, `log.txt`, and `revert.json`). If an
automatic switch is interrupted, restart Sim Display; it checks for a saved
recovery layout on startup. You can also use **Enable all monitors / restore
layout** to restore the saved layout or re-enable all monitors.
If `config.json` cannot be parsed, Sim Display preserves its contents in a
uniquely named `config.json.corrupt.*.bak` file before using default settings.

Sim Display runs alongside games; it does not inject into a game or install an
overlay. When there are no enabled rules, fullscreen automation, or active
automation tasks to monitor, its engine waits for a setting change or command
instead of polling processes and focus. With automation enabled, process checks
run once per second by default, while focus checks run only when needed for
fullscreen detection or alt-tab handling. Fullscreen automation can apply to
all fullscreen apps (with exclusions) or only selected executables. Its
alt-tab setting can restore the displays while the game is in the background
or keep them off until the game exits; exit always restores the saved layout.
The GUI schedules idle redraws once every five seconds while focused, every ten
seconds while unfocused, and every 24 hours while hidden; native window events
still trigger immediate updates. Live monitor details refresh at most every 60
seconds while the window is focused on the Overview or Display layouts page;
the Refresh button updates them immediately. When the main window is hidden, the
working set is trimmed immediately; pages needed by background automation may be
brought back into memory, and pages used by the interface are needed again when
it is shown. This reduces resident memory but does not reduce committed virtual
memory or guarantee a particular RAM figure. It draws its own window, not game
frames. Like any running app, it still uses some CPU and memory, but it does not
add work to a game's rendering loop. Alt-tab restore waits one second by default
and checks foreground focus every 100 ms while that behavior is active;
increase the optional delay to ignore brief focus changes. The tray icon uses
the native Windows notification area and waits for messages; it does not poll
cursor position while the pointer is over the icon. Its status refreshes at most
every ten seconds. For opt-in per-thread CPU sampling, set
`SIM_DISPLAY_CPU_DIAGNOSTICS=1` before launching the GUI; samples are written
to `%TEMP%\sim-display-cpu-diagnostic.log`.

Uninstall from **Windows Settings > Apps**. The uninstaller removes Sim
Display's Windows startup entries but keeps your profiles and logs in
`%APPDATA%\sim-display\`, so reinstalling does not discard them.

The app is licensed under GPL-3.0. Display mode changes may briefly blank or
rearrange screens. Keep a recovery path available and test profiles before
using them automatically.

## Before a public release

On a clean Windows x64 account, install both the setup executable and portable
ZIP without Rust installed. Check first launch, tray behavior, saved settings
after restart, and that uninstall leaves the per-user configuration intact.
For tray-idle CPU regression testing, start Sim Display, hide it to the tray,
move the pointer over the tray icon and away again, then leave it idle for at
least 30 seconds. Record CPU before and after right-clicking the icon and
dismissing its menu; opening and closing the menu should not be required to
stop background CPU activity.
Test profile capture/apply/restore and recovery, then exercise game start,
fullscreen detection, alt-tab, game exit, exceptions, and failed launches.
Confirm the profile overwrite/delete protections and both language settings.

Measure gaming impact with repeatable runs of the same scene with Sim Display
closed, idle, and monitoring a game. Record frame times, average and 1% low
FPS, CPU, and memory for the tested hardware; do not promise zero impact
without measurements. Before tagging, verify the release tag matches the
version in `Cargo.toml`, download and verify the published checksum, and keep
the unsigned-installer SmartScreen warning in the release notes.

## Build from source (developers only)

You only need Rust if you want to compile or modify the source. It is not needed
to install or run the Windows downloads above. With the stable Rust toolchain,
run:

```text
cargo fmt --all -- --check
cargo test --locked
cargo build --release --locked
```

The app uses Windows display-configuration APIs and is intended to run on
Windows.
