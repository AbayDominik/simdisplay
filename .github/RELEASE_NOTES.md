## Sim Display v1.2.8

- Made Windows shutdown recovery safe: skips expired recovery files and defers NVIDIA scaling helper (`schtasks.exe`), GPU adapter restarts, and Explorer restarts until the next startup so shutdown never shows task errors.
- Added one automatic 1.5 s retry when `pnputil /restart-device` returns exit code `3010` during NVIDIA scaling recovery, with clearer reboot-required wording.
- Fixed the misleading "run elevated" log message when the automatic NVIDIA scaling helper fails to finish, and added Hungarian translations for the new recovery log messages.
- Deduplicated environment-block construction when spawning de-elevated processes and tightened scaling helper polling from 200 ms to 100 ms.
