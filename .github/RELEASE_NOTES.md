## Sim Display v1.2.7

- Fixed Windows Explorer recovery opening a File Explorer window by letting Windows auto-restart the shell cleanly first before any manual fallback launch.
- Hardened primary taskbar edge detection to prevent false-positive Explorer restarts and added diagnostic logging of the detected taskbar and monitor rectangles if a mismatch is confirmed.
- Fixed a declined or failed automatic update retrying repeatedly in a loop after restart.
