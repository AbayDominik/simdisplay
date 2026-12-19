# Sim Display v1.2.2

### Hotfix

- **Fix false timeout after NVIDIA adapter restart (`src/nvapi.rs`):** Moved the post-restart display-return wait out of the Session 0 `SYSTEM` helper into the interactive user session so the helper verifies `ScalingConfig` in the registry, clears recovery state immediately, and avoids a false 15-second timeout.
- **Refresh protected helper binary (`src/sys.rs`):** Bumped the scaling helper protocol to `7`. Reapprove the one-time setup once after updating to `v1.2.2`.
