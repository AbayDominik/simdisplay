## Sim Display v1.3.1

- **Upgrade autostart priority:** Installer now raises any existing `SimDisplay` scheduled task above priority `5` (e.g. default `7` / Below Normal) to Normal (`5`) for all upgraders, not only pre-1.2.4 per-user migrations.
- **Partial HDR failure recovery:** `set_hdr_for_all()` now tracks whether any display actually changed HDR state and logs partial failures as warnings so `revert.json` is preserved when at least one display switched.
- **Shutdown/display serialization:** Added `DISPLAY_SEQ_LOCK` across full display, NVIDIA Surround, scaling, and restore sequences (strict lock ordering with `DISPLAY_OP_LOCK`) so tray shutdown recovery cannot interleave with an active engine switch.
- **Hardened batch hook quoting:** Always quotes batch script paths and escapes `cmd.exe` metacharacters (`&`, `|`, `^`, `(`, `)`, `<`, `>`, `;`, `,`, `=`, `%`, `!`) so paths like `C:\R&D\start.bat` no longer split on `&`.
- **Visible GUI save errors:** Shows a dismissible banner in the GUI when a settings change is rejected due to a newer config revision or fails to save to disk.
