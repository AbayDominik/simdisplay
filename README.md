# sim-display

Windows app (pure Rust) that switches your monitor layout when a game starts, resizes the game
window, can switch the other monitors OFF while you play (so the GPU renders nothing for them),
and puts everything back when you alt-tab or quit.

Get the exe: push this folder to a GitHub repo -> Actions tab -> latest run -> artifact "sim-display".
  sim-display-gui.exe   main app (tray icon). Keep it running.
  sim-display.exe       command line: current | list | capture <name> | sim-triple <name> [hz] [WxH]
                        | apply <name> | isolate [monitor] | enable-all | run
                        (Stream Deck button: sim-display.exe apply sim)

First run
 1. On your normal layout: "Capture current layout" as `desktop`.
 2. "Create triple from current monitors" as `sim` (1920x1080 x3, 100% scaling).
 3. Game rules -> exe name from Task Manager > Details, profile `sim`, window = span all monitors.
 4. Optional: tick "switch other monitors off" for single-screen games, or enable the automatic
    fullscreen mode. If anything ever looks wrong: tray icon > "Enable all monitors / restore layout".

Files: %APPDATA%\sim-display\  config.json, revert.json (layout to restore), log.txt
If a game runs as administrator, run this app as administrator too (button in the app).
