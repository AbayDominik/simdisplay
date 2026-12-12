## What's Changed

### Security & Update Integrity
- **Authenticated Named-Pipe IPC:** Replaced local TCP loopback sockets between the background service and UI process (`sim-display-gui --ui`) with a Windows named pipe (`\\.\pipe\sim-display-<pid>-<id>`). Enforces `PIPE_REJECT_REMOTE_CLIENTS` and `FILE_FLAG_FIRST_PIPE_INSTANCE`, applies a current-user-only Windows DACL, caps incoming message lines (`256 KiB`), rejects HTTP `GET` / `POST` probes, and authenticates every request with a 256-bit `BCryptGenRandom` session token using constant-time verification.
- **Cryptographically Signed Auto-Updates (Minisign / Ed25519):** Added signature verification (`sim-display-checksums.sha256.minisig`, supporting both prehashed `ED` and legacy `Ed` packets) against the embedded release public key before downloading or running any update.
- **Hardened Update Staging & Verification:** Enforced HTTPS-only update URLs, constant-time SHA-256 verification on downloaded installer and portable archives, reparse-point checks across staging paths, randomized staging directories protected by restrictive Windows ACLs, and secondary PowerShell hash re-verification inside the update helper script before installation.

### Display Engine & Bug Fixes
- **Best-Effort DPI & Safe Layout Restore:** Prevented `DisplayConfig` DPI read/write failures from aborting layout switches or triggering unnecessary resolution rollbacks, and ensured failed restores fall back to Windows Extend (`SDC_TOPOLOGY_EXTEND`) instead of re-isolating monitors.
- **Triple-Screen Span & Identical Monitor Matching:** Ignored borderless windows spanning across multiple monitors during fullscreen auto-detection and added left-to-right position fallback when multiple identical monitors share the same model name.

### UI, Window Sizing & Tray Reliability
- **Window Sizing Workspace:** Added a dedicated **Window sizing** page to view, trigger (`Resize window now`), and configure per-game borderless/windowed dimensions, full-desktop span rules, and custom coordinates.
- **Live Monitor Map & Rule Controls:** Added a scaled multi-monitor arrangement preview with primary-display highlighting and hover specs, game rule priority reordering (`↑` / `↓`), running-window bounds capture, and confirmation prompts before overwriting or deleting in-use display profiles.
- **Tray, Hotkey & Session Handling:** Improved tray window/thread message dispatch, live reloading of the global emergency restore hotkey, automatic tray icon recovery after Explorer restarts (`TaskbarCreated`), and display layout restoration on Windows shutdown/logoff (`WM_ENDSESSION`).
- **Post-Update Banner:** Added a one-time confirmation banner on startup after an update completes.

### Build & Release Pipeline
- **CI & Minisign Signing:** Updated the Windows release workflow to validate `Cargo.toml` version parity, enforce `rustfmt` and `clippy -D warnings`, sign release checksums with Minisign, and publish `.github/RELEASE_NOTES.md` as the `Latest` release.
- **Windows Build Fixes:** Enabled `ed25519-dalek` `std` error support and fixed `GetLastError()` / `BCryptGenRandom` bindings for clean MSVC compilation.

**Full Changelog:** https://github.com/AbayDominik/simdisplay/compare/v0.6.4...v0.7.0
