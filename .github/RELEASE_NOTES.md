## What's Changed

### Security
* **Authenticated Local IPC**: Added a per-session random authentication token between the background service and UI process, capped incoming IPC line lengths, and rejected HTTP `GET`/`POST` probes.

### Bug Fixes
* **Best-Effort DPI & Safe Layout Restore**: Prevented DisplayConfig DPI read/write failures from aborting layout switches or triggering unnecessary resolution rollbacks, and ensured failed restores fall back to Windows Extend instead of re-isolating monitors.
* **Triple-Screen Span & Identical Monitor Matching**: Ignored borderless windows spanning across multiple monitors during fullscreen auto-detection and added left-to-right position fallback when multiple identical monitors share the same model name.
