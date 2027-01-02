//! Dynamic NVIDIA Surround / Mosaic control via `nvapi64.dll`.
//!
//! Loaded dynamically at runtime so non-NVIDIA systems incur zero dependency
//! or startup cost.

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::ffi::{c_char, c_void, CString};
use std::mem::{size_of, transmute};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use windows::core::{s, w, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_BINARY, REG_OPTION_NON_VOLATILE,
    REG_VALUE_TYPE,
};

#[derive(Clone, Copy)]
struct SavedDisplayMode {
    display_id: u32,
    width: u32,
    height: u32,
    freq: u32,
    scaling: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct SavedScalingConfig {
    key: String,
    data: Vec<u8>,
}

/// Result of restoring pre-Surround `ScalingConfig` registry values.
/// `restarted_adapter` stays `true` even if post-restart verification or cleanup fails, so
/// callers always wait for displays to return before touching display modes.
pub struct ScalingConfigRestore {
    pub restored: bool,
    pub restarted_adapter: bool,
    pub error: Option<anyhow::Error>,
}

#[derive(Deserialize, Serialize)]
struct ScalingRestoreTaskResult {
    request_id: String,
    restarted_adapter: bool,
    error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    captured_scaling_config: Option<Vec<SavedScalingConfig>>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
enum ScalingHelperRequest {
    Capture {
        request_id: String,
        hardware_ids: Vec<String>,
    },
    Restore {
        request_id: String,
        #[serde(default)]
        saved: Vec<SavedScalingConfig>,
        force_restart: bool,
    },
}

impl ScalingHelperRequest {
    fn request_id(&self) -> &str {
        match self {
            Self::Capture { request_id, .. } | Self::Restore { request_id, .. } => request_id,
        }
    }
}

static LAST_PRIMARY_DISPLAY_ID: AtomicU32 = AtomicU32::new(0);
static SAVED_DISPLAY_MODES: OnceLock<Mutex<Vec<SavedDisplayMode>>> = OnceLock::new();
static LAST_SCALING_RESTORE_FAILED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static SURROUND_OWNED_BY_APP: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static SCALING_HELPER_REQUEST_COUNTER: AtomicU64 = AtomicU64::new(0);

fn scaling_helper_request_id() -> String {
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let counter = SCALING_HELPER_REQUEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{time}-{counter}", std::process::id())
}

fn saved_modes_store() -> &'static Mutex<Vec<SavedDisplayMode>> {
    SAVED_DISPLAY_MODES.get_or_init(|| Mutex::new(Vec::new()))
}

/// Snapshot file kept next to `revert.json` so a scaling restore still works if Sim Display
/// was interrupted while Surround was active and recovers the desktop on the next launch.
fn saved_modes_path() -> Option<std::path::PathBuf> {
    crate::config::dir()
        .ok()
        .map(|dir| dir.join("nvapi-scaling.txt"))
}

fn saved_scaling_config_path() -> Option<std::path::PathBuf> {
    crate::config::dir()
        .ok()
        .map(|dir| dir.join("nvapi-scaling-config.json"))
}

fn scaling_restore_pending_path() -> Option<std::path::PathBuf> {
    crate::config::dir()
        .ok()
        .map(|dir| dir.join("nvapi-scaling-restart-pending"))
}

fn surround_released_marker_path() -> Option<std::path::PathBuf> {
    crate::config::dir()
        .ok()
        .map(|dir| dir.join("nvapi-surround-released"))
}

const BOOT_TIME_TOLERANCE_SECS: u64 = 30;

fn current_boot_epoch_secs() -> Option<u64> {
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let uptime_secs = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() } / 1000;
    Some(now_secs.saturating_sub(uptime_secs))
}

fn format_restart_marker(boot_epoch_secs: Option<u64>) -> String {
    match boot_epoch_secs {
        Some(boot_secs) => format!("restart required boot={boot_secs}\n"),
        None => "restart required\n".to_string(),
    }
}

fn parse_restart_marker_boot_secs(text: &str) -> Option<u64> {
    text.split_whitespace()
        .find_map(|token| token.strip_prefix("boot="))
        .and_then(|value| value.parse().ok())
}

fn marker_boot_predates(saved_boot: u64, current_boot: u64) -> bool {
    current_boot > saved_boot.saturating_add(BOOT_TIME_TOLERANCE_SECS)
}

fn read_restart_marker_boot_secs(pending_path: &std::path::Path) -> Option<u64> {
    let Ok(Some(bytes)) = crate::sys::read_scaling_state_file(pending_path) else {
        return None;
    };
    let text = std::str::from_utf8(&bytes).ok()?;
    parse_restart_marker_boot_secs(text)
}

const DISPLAY_DATABASE_SUBKEY: &str =
    r"SYSTEM\CurrentControlSet\Services\nvlddmkm\State\DisplayDatabase";
const DISPLAY_DATABASE_KEY: &str =
    r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\State\DisplayDatabase";
const DISPLAY_DATABASE_PREFIX: &str =
    r"HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Services\nvlddmkm\State\DisplayDatabase\";
const NO_WINDOW: u32 = 0x0800_0000;
const MAX_SCALING_HELPER_REQUEST_BYTES: u64 = 1024 * 1024;

fn reg_exe() -> std::path::PathBuf {
    if let Some(root) = std::env::var_os("SystemRoot") {
        let path = std::path::PathBuf::from(root)
            .join("System32")
            .join("reg.exe");
        if path.is_file() {
            return path;
        }
    }
    std::path::PathBuf::from("reg.exe")
}

fn monitor_registry_hardware_id(device_path: &str) -> Option<&str> {
    let mut parts = device_path.trim_start_matches(r"\\?\").split('#');
    (parts.next()?.eq_ignore_ascii_case("DISPLAY"))
        .then(|| parts.next())
        .flatten()
}

fn read_scaling_config_value_direct(key: &str) -> Option<Vec<u8>> {
    let subkey = format!(r"{DISPLAY_DATABASE_SUBKEY}\{key}");
    let wsub: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let mut hkey = HKEY::default();
    let open_res = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(wsub.as_ptr()),
            Some(0),
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    };
    if open_res.is_err() {
        return None;
    }
    let mut typ = REG_VALUE_TYPE(0);
    let mut len = 0u32;
    let size_res = unsafe {
        RegQueryValueExW(
            hkey,
            w!("ScalingConfig"),
            None,
            Some(&mut typ),
            None,
            Some(&mut len),
        )
    };
    if size_res.is_err() || typ != REG_BINARY || len == 0 {
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    let read_res = unsafe {
        RegQueryValueExW(
            hkey,
            w!("ScalingConfig"),
            None,
            Some(&mut typ),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if read_res.is_err() || typ != REG_BINARY {
        return None;
    }
    buf.truncate(len as usize);
    Some(buf)
}

fn first_mismatched_scaling_key<'a>(
    saved: &'a [SavedScalingConfig],
    mut read_value: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Option<&'a str> {
    saved
        .iter()
        .find(|entry| read_value(&entry.key).as_deref() != Some(entry.data.as_slice()))
        .map(|entry| entry.key.as_str())
}

fn read_scaling_config_values(hardware_ids: &[String]) -> Result<Vec<SavedScalingConfig>> {
    let output = Command::new(reg_exe())
        .args(["query", DISPLAY_DATABASE_KEY, "/s", "/v", "ScalingConfig"])
        .creation_flags(NO_WINDOW)
        .output()
        .map_err(|e| anyhow!("could not query NVIDIA scaling registry values: {e}"))?;
    if !output.status.success() {
        bail!(
            "could not query NVIDIA scaling registry values: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }

    parse_scaling_config_values(&String::from_utf8_lossy(&output.stdout), hardware_ids)
}

fn parse_scaling_config_values(
    text: &str,
    hardware_ids: &[String],
) -> Result<Vec<SavedScalingConfig>> {
    let mut current_key: Option<String> = None;
    let mut saved = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(relative) = line.strip_prefix(DISPLAY_DATABASE_PREFIX) {
            current_key = Some(relative.to_string());
            continue;
        }
        let mut fields = line.split_whitespace();
        if !fields
            .next()
            .is_some_and(|field| field.eq_ignore_ascii_case("ScalingConfig"))
            || !fields
                .next()
                .is_some_and(|field| field.eq_ignore_ascii_case("REG_BINARY"))
        {
            continue;
        }
        let Some(key) = current_key.as_ref() else {
            continue;
        };
        let Some(hardware_id) = key.split('\\').next() else {
            continue;
        };
        if !hardware_ids.iter().any(|id| {
            hardware_id
                .get(..id.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(id))
        }) {
            continue;
        }
        let hex: String = fields.collect();
        if hex.is_empty() || !hex.len().is_multiple_of(2) {
            bail!("invalid ScalingConfig registry value for {key}");
        }
        let data = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| anyhow!("invalid ScalingConfig registry value for {key}: {e}"))?;
        saved.push(SavedScalingConfig {
            key: key.clone(),
            data,
        });
    }
    saved.sort_by(|a, b| a.key.cmp(&b.key));
    saved.dedup_by(|a, b| a.key.eq_ignore_ascii_case(&b.key));
    Ok(saved)
}

fn validate_scaling_config_entries(saved: &[SavedScalingConfig]) -> Result<()> {
    if saved.is_empty() {
        bail!("NVIDIA scaling recovery snapshot contains no values");
    }
    for entry in saved {
        if entry.key.is_empty()
            || entry.key.len() > 255
            || !entry
                .key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            || entry.data.is_empty()
            || entry.data.len() > 256
        {
            bail!("invalid NVIDIA scaling recovery entry '{}'", entry.key);
        }
    }
    Ok(())
}

fn is_regular_non_reparse(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT_FLAG: u32 = 0x0000_0400;
    m.file_type().is_file()
        && !m.file_type().is_symlink()
        && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT_FLAG == 0
}

fn is_regular_non_reparse_path(path: &std::path::Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| is_regular_non_reparse(&m))
}

pub fn has_scaling_config_snapshot() -> bool {
    crate::sys::scaling_snapshot_path().is_ok_and(|path| is_regular_non_reparse_path(&path))
        || saved_scaling_config_path().is_some_and(|path| is_regular_non_reparse_path(&path))
}

pub fn has_saved_modes_snapshot() -> bool {
    saved_modes_path().is_some_and(|path| is_regular_non_reparse_path(&path))
}

fn is_surround_released() -> bool {
    surround_released_marker_path().is_some_and(|path| is_regular_non_reparse_path(&path))
}

fn mark_surround_released() {
    if let Some(path) = surround_released_marker_path() {
        let _ = crate::config::write_atomic(&path, b"released");
    }
}

fn mark_surround_released_if_snapshot_exists() {
    if has_scaling_config_snapshot() || has_saved_modes_snapshot() {
        mark_surround_released();
    }
}

fn clear_surround_released() {
    if let Some(path) = surround_released_marker_path() {
        if is_regular_non_reparse_path(&path) {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn has_unreleased_snapshot() -> bool {
    !is_surround_released() && (has_scaling_config_snapshot() || has_saved_modes_snapshot())
}

/// Returns true if Sim Display appears to own a Surround session (without opening NVAPI).
pub fn has_surround_ownership_hint() -> bool {
    SURROUND_OWNED_BY_APP.load(Ordering::Acquire) || has_unreleased_snapshot()
}

/// Returns true only when Surround is active and Sim Display appears to own it
/// (enabled in this session or backed by an unreleased recovery snapshot).
pub fn owns_active_surround() -> bool {
    (SURROUND_OWNED_BY_APP.load(Ordering::Acquire) || has_unreleased_snapshot())
        && is_surround_active()
}

fn snapshot_scaling_config(device_paths: &[String]) -> Result<()> {
    if let Ok(path) = crate::sys::scaling_snapshot_path() {
        match path.symlink_metadata() {
            Ok(_) => bail!(
                "an NVIDIA scaling recovery snapshot already exists at {}; restore that state before enabling Surround again",
                path.display()
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => bail!(
                "could not inspect NVIDIA scaling recovery snapshot {}: {e}",
                path.display()
            ),
        }
    }
    if let Some(legacy_path) = saved_scaling_config_path() {
        match legacy_path.symlink_metadata() {
            Ok(_) => bail!(
                "a legacy NVIDIA scaling recovery snapshot already exists at {}; restore that state before enabling Surround again",
                legacy_path.display()
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => bail!(
                "could not inspect legacy NVIDIA scaling recovery snapshot {}: {e}",
                legacy_path.display()
            ),
        }
    }
    let mut hardware_ids: Vec<String> = device_paths
        .iter()
        .filter_map(|path| monitor_registry_hardware_id(path))
        .map(str::to_string)
        .collect();
    hardware_ids.sort_unstable();
    hardware_ids.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    if hardware_ids.is_empty() {
        bail!("could not identify connected NVIDIA displays for scaling-state backup");
    }
    ensure_surround_inactive()?;
    if crate::sys::is_elevated() {
        let dir = crate::sys::create_scaling_result_dir()?;
        let snapshot_path = dir.join("snapshot.json");
        match snapshot_path.symlink_metadata() {
            Ok(_) => bail!(
                "an NVIDIA scaling recovery snapshot already exists at {}; restore that state before enabling Surround again",
                snapshot_path.display()
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => bail!(
                "could not inspect NVIDIA scaling recovery snapshot {}: {e}",
                snapshot_path.display()
            ),
        }
        let saved = snapshot_scaling_config_elevated(&hardware_ids)?;
        crate::sys::write_scaling_state_file(&snapshot_path, &serde_json::to_vec(&saved)?)?;
    } else {
        if !crate::sys::scaling_restore_task_installed() {
            bail!(
                "set up automatic scaling recovery once in the Surround settings before enabling Surround"
            );
        }
        let _ = request_scaling_helper(ScalingHelperRequest::Capture {
            request_id: scaling_helper_request_id(),
            hardware_ids,
        })?;
    }
    Ok(())
}

fn snapshot_scaling_config_elevated(hardware_ids: &[String]) -> Result<Vec<SavedScalingConfig>> {
    if !crate::sys::is_elevated() {
        bail!("administrator privileges are required to capture NVIDIA scaling");
    }
    if hardware_ids.is_empty()
        || hardware_ids.iter().any(|id| {
            id.is_empty()
                || !id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        })
    {
        bail!("invalid connected NVIDIA display hardware ID in scaling capture request");
    }
    let saved = read_scaling_config_values(hardware_ids)?;
    if saved.is_empty() {
        bail!(
            "NVIDIA ScalingConfig values were not found for connected monitors; refusing to enable Surround without a scaling recovery snapshot"
        );
    }
    validate_scaling_config_for_hardware_ids(&saved, hardware_ids)?;
    Ok(saved)
}

fn validate_scaling_config_for_hardware_ids(
    saved: &[SavedScalingConfig],
    hardware_ids: &[String],
) -> Result<()> {
    if saved.is_empty() {
        bail!("NVIDIA ScalingConfig values were not found for connected monitors");
    }
    for hardware_id in hardware_ids {
        if !saved.iter().any(|entry| {
            entry.key.split('\\').next().is_some_and(|key_id| {
                key_id
                    .get(..hardware_id.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(hardware_id))
            })
        }) {
            bail!("NVIDIA ScalingConfig values were not found for connected monitor {hardware_id}");
        }
    }
    validate_scaling_config_entries(saved)
}

fn ensure_surround_inactive() -> Result<()> {
    let nv = NvApiSession::open()?;
    if nv.enum_grids()?.iter().any(|grid| grid.display_count > 1) {
        bail!("refusing NVIDIA scaling recovery while Surround is active");
    }
    Ok(())
}

/// Restore the exact NVIDIA scaling-processor registry values captured before Surround.
/// The saved blobs are replayed unchanged; Sim Display never interprets or edits their format.
pub fn restore_scaling_config() -> Result<bool> {
    let outcome = restore_scaling_config_detailed();
    match outcome.error {
        Some(e) => Err(e),
        None => Ok(outcome.restored),
    }
}

/// Like `restore_scaling_config`, but preserves `restarted_adapter` even when post-restart
/// verification or cleanup fails.
pub fn restore_scaling_config_detailed() -> ScalingConfigRestore {
    let mut restarted_adapter = false;
    match restore_scaling_config_with_check_inner(true, &mut restarted_adapter) {
        Ok(restored) => ScalingConfigRestore {
            restored,
            restarted_adapter,
            error: None,
        },
        Err(error) => ScalingConfigRestore {
            restored: false,
            restarted_adapter,
            error: Some(error),
        },
    }
}

fn restore_scaling_config_with_check(check_surround_inactive: bool) -> Result<bool> {
    let mut restarted_adapter = false;
    restore_scaling_config_with_check_inner(check_surround_inactive, &mut restarted_adapter)
}

fn restore_scaling_config_with_check_inner(
    check_surround_inactive: bool,
    restarted_adapter: &mut bool,
) -> Result<bool> {
    let mut protected_snapshot: Option<(std::path::PathBuf, Vec<u8>)> = None;
    match crate::sys::scaling_snapshot_path() {
        Ok(snapshot_path) => {
            if let Some(bytes) = crate::sys::read_scaling_state_file(&snapshot_path)? {
                protected_snapshot = Some((snapshot_path, bytes));
            }
        }
        Err(e) => {
            let ipc_dir_present_or_tampered = std::env::var_os("ProgramData").is_some_and(|base| {
                use std::os::windows::fs::MetadataExt;
                const FILE_ATTRIBUTE_REPARSE_POINT_FLAG: u32 = 0x0000_0400;
                let bad_or_inaccessible = |p: &std::path::Path| match std::fs::symlink_metadata(p) {
                    Ok(m) => {
                        m.file_type().is_symlink()
                            || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT_FLAG != 0
                    }
                    Err(err) => err.kind() != std::io::ErrorKind::NotFound,
                };
                let base_path = std::path::PathBuf::from(base);
                let parent = base_path.join("sim-display");
                let ipc_exists_or_inaccessible =
                    match std::fs::symlink_metadata(parent.join("scaling-ipc")) {
                        Ok(_) => true,
                        Err(err) => err.kind() != std::io::ErrorKind::NotFound,
                    };
                bad_or_inaccessible(&base_path)
                    || bad_or_inaccessible(&parent)
                    || ipc_exists_or_inaccessible
            });
            if ipc_dir_present_or_tampered {
                return Err(e);
            }
        }
    }
    let legacy_path = match saved_scaling_config_path() {
        Some(path) => match std::fs::symlink_metadata(&path) {
            Ok(m) if is_regular_non_reparse(&m) => Some(path),
            Ok(_) => anyhow::bail!(
                "refusing to use legacy NVIDIA scaling recovery snapshot through a reparse point or non-file: {}",
                path.display()
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => anyhow::bail!("could not inspect legacy NVIDIA scaling recovery snapshot: {e}"),
        },
        None => None,
    };
    let legacy_pending = match scaling_restore_pending_path() {
        Some(path) => match std::fs::symlink_metadata(&path) {
            Ok(m) if is_regular_non_reparse(&m) => true,
            Ok(_) => bail!(
                "refusing to use legacy NVIDIA scaling restart marker through a reparse point or non-file: {}",
                path.display()
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => bail!(
                "could not inspect legacy NVIDIA scaling restart marker {}: {e}",
                path.display()
            ),
        },
        None => false,
    };

    let has_legacy_snapshot = legacy_path.is_some();

    if crate::sys::is_elevated() {
        let (snapshot_path, bytes, is_protected) = if let Some((path, bytes)) = protected_snapshot {
            (path, bytes, true)
        } else if let Some(path) = legacy_path {
            let bytes = std::fs::read(&path)
                .map_err(|e| anyhow!("could not read NVIDIA scaling recovery snapshot: {e}"))?;
            (path, bytes, false)
        } else {
            return Ok(false);
        };
        let saved: Vec<SavedScalingConfig> = serde_json::from_slice(&bytes)
            .map_err(|e| anyhow!("invalid NVIDIA scaling recovery snapshot: {e}"))?;
        if saved.is_empty() {
            if is_protected {
                crate::sys::remove_scaling_state_file(&snapshot_path)?;
            } else {
                std::fs::remove_file(&snapshot_path)?;
            }
            if !has_saved_modes_snapshot() {
                clear_surround_released();
            }
            return Ok(false);
        }
        validate_scaling_config_entries(&saved)?;
        if check_surround_inactive {
            ensure_surround_inactive()?;
        }
        let pending_path = crate::sys::create_scaling_result_dir()?.join("restart-pending");
        let restarted = restore_scaling_config_entries_elevated(
            &saved,
            &pending_path,
            legacy_pending,
            true,
            restarted_adapter,
        )?;
        if !has_legacy_snapshot || !is_protected || restarted {
            if let Some(old_pending) = scaling_restore_pending_path() {
                if is_regular_non_reparse_path(&old_pending) {
                    match std::fs::remove_file(old_pending) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => {
                            anyhow::bail!(
                                "could not clear the previous NVIDIA scaling restart marker: {e}"
                            )
                        }
                    }
                }
            }
        }
        if is_protected {
            crate::sys::remove_scaling_state_file(&snapshot_path)?;
        } else {
            std::fs::remove_file(&snapshot_path)?;
        }
        if !has_saved_modes_snapshot() {
            clear_surround_released();
        }
        return Ok(restarted);
    }

    if protected_snapshot.is_none() {
        if has_legacy_snapshot {
            bail!(
                "a legacy NVIDIA scaling recovery snapshot exists; run Sim Display as Administrator once to restore it safely"
            );
        }
        return Ok(false);
    }
    if check_surround_inactive {
        ensure_surround_inactive()?;
    }
    let expected_monitors = crate::display::enumerate()
        .map_or(0, |active| active.len())
        .max(1);
    let result = request_scaling_helper_raw(ScalingHelperRequest::Restore {
        request_id: scaling_helper_request_id(),
        saved: Vec::new(),
        force_restart: legacy_pending,
    })?;
    if result.restarted_adapter {
        *restarted_adapter = true;
        let _ = crate::display::wait_for_active_monitor_count(
            expected_monitors,
            std::time::Duration::from_secs(15),
        );
    }
    if let Some(error) = result.error {
        bail!("automatic NVIDIA scaling helper failed: {error}");
    }
    if legacy_path.is_none() || result.restarted_adapter {
        if let Some(old_pending) = scaling_restore_pending_path() {
            if is_regular_non_reparse_path(&old_pending) {
                match std::fs::remove_file(old_pending) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => anyhow::bail!(
                        "could not clear the previous NVIDIA scaling restart marker: {e}"
                    ),
                }
            }
        }
    }
    if !has_scaling_config_snapshot() && !has_saved_modes_snapshot() {
        clear_surround_released();
    }
    Ok(result.restarted_adapter)
}

fn request_scaling_helper_raw(request: ScalingHelperRequest) -> Result<ScalingRestoreTaskResult> {
    let request_id = request.request_id().to_string();
    let response = crate::sys::run_scaling_helper_task(&serde_json::to_vec(&request)?)?;
    let result: ScalingRestoreTaskResult = serde_json::from_str(&response)
        .map_err(|e| anyhow!("invalid automatic scaling recovery result: {e}"))?;
    if result.request_id != request_id {
        bail!("automatic NVIDIA scaling helper returned a stale result");
    }
    Ok(result)
}

fn request_scaling_helper(request: ScalingHelperRequest) -> Result<ScalingRestoreTaskResult> {
    let result = request_scaling_helper_raw(request)?;
    if let Some(error) = result.error {
        bail!("automatic NVIDIA scaling helper failed: {error}");
    }
    Ok(result)
}

pub fn run_scaling_helper(request_path: &std::path::Path) -> Result<()> {
    use std::io::Read;

    let metadata = std::fs::symlink_metadata(request_path).map_err(|e| {
        let msg = format!("could not inspect NVIDIA scaling helper request: {e}");
        crate::sys::append_scaling_helper_log(&msg);
        anyhow!(msg)
    })?;
    if !is_regular_non_reparse(&metadata) {
        let msg = format!(
            "refusing to read NVIDIA scaling helper request through a reparse point or non-file: {}",
            request_path.display()
        );
        crate::sys::append_scaling_helper_log(&msg);
        bail!(msg);
    }
    let request_file = std::fs::File::open(request_path).map_err(|e| {
        let msg = format!("could not read NVIDIA scaling helper request: {e}");
        crate::sys::append_scaling_helper_log(&msg);
        anyhow!(msg)
    })?;
    let mut request_bytes = Vec::new();
    request_file
        .take(MAX_SCALING_HELPER_REQUEST_BYTES + 1)
        .read_to_end(&mut request_bytes)
        .map_err(|e| {
            let msg = format!("could not read NVIDIA scaling helper request: {e}");
            crate::sys::append_scaling_helper_log(&msg);
            anyhow!(msg)
        })?;
    if request_bytes.len() as u64 > MAX_SCALING_HELPER_REQUEST_BYTES {
        let msg = "NVIDIA scaling helper request is too large";
        crate::sys::append_scaling_helper_log(msg);
        bail!("{msg}");
    }
    let request: ScalingHelperRequest = serde_json::from_slice(&request_bytes).map_err(|e| {
        let msg = format!("invalid NVIDIA scaling helper request: {e}");
        crate::sys::append_scaling_helper_log(&msg);
        anyhow!(msg)
    })?;
    let request_id = request.request_id().to_string();
    let result = match run_scaling_helper_operation(request) {
        Ok(mut result) => {
            result.request_id = request_id;
            result
        }
        Err(e) => ScalingRestoreTaskResult {
            request_id,
            restarted_adapter: false,
            error: Some(format!("{e:#}")),
            captured_scaling_config: None,
        },
    };
    if let Some(error) = &result.error {
        crate::sys::append_scaling_helper_log(&format!("scaling helper failed: {error}"));
    }
    let path = crate::sys::scaling_restore_task_result_path()?;
    crate::sys::write_scaling_state_file(&path, &serde_json::to_vec(&result)?)?;
    Ok(())
}

fn run_scaling_helper_operation(request: ScalingHelperRequest) -> Result<ScalingRestoreTaskResult> {
    if !crate::sys::is_elevated() {
        bail!("administrator privileges are required for NVIDIA scaling recovery");
    }
    match request {
        ScalingHelperRequest::Capture {
            request_id,
            hardware_ids,
        } => {
            let snapshot_path = crate::sys::create_scaling_result_dir()?.join("snapshot.json");
            match snapshot_path.symlink_metadata() {
                Ok(_) => bail!(
                    "an NVIDIA scaling recovery snapshot already exists at {}; restore that state before enabling Surround again",
                    snapshot_path.display()
                ),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => bail!(
                    "could not inspect NVIDIA scaling recovery snapshot {}: {e}",
                    snapshot_path.display()
                ),
            }
            let captured_scaling_config = snapshot_scaling_config_elevated(&hardware_ids)?;
            crate::sys::write_scaling_state_file(
                &snapshot_path,
                &serde_json::to_vec(&captured_scaling_config)?,
            )?;
            Ok(ScalingRestoreTaskResult {
                request_id,
                restarted_adapter: false,
                error: None,
                captured_scaling_config: None,
            })
        }
        ScalingHelperRequest::Restore {
            request_id,
            saved: _,
            force_restart,
        } => {
            let snapshot_path = crate::sys::scaling_snapshot_path()?;
            let Some(bytes) = crate::sys::read_scaling_state_file(&snapshot_path)? else {
                return Ok(ScalingRestoreTaskResult {
                    request_id,
                    restarted_adapter: false,
                    error: None,
                    captured_scaling_config: None,
                });
            };
            let saved: Vec<SavedScalingConfig> = serde_json::from_slice(&bytes)
                .map_err(|e| anyhow!("invalid NVIDIA scaling recovery snapshot: {e}"))?;
            if saved.is_empty() {
                crate::sys::remove_scaling_state_file(&snapshot_path)?;
                return Ok(ScalingRestoreTaskResult {
                    request_id,
                    restarted_adapter: false,
                    error: None,
                    captured_scaling_config: None,
                });
            }
            validate_scaling_config_entries(&saved)?;
            let pending_path = crate::sys::scaling_restore_task_pending_path()?;
            let mut restarted_adapter = false;
            let error = match restore_scaling_config_entries_elevated(
                &saved,
                &pending_path,
                force_restart,
                false,
                &mut restarted_adapter,
            ) {
                Ok(_) => crate::sys::remove_scaling_state_file(&snapshot_path)
                    .err()
                    .map(|e| format!("{e:#}")),
                Err(e) => Some(format!("{e:#}")),
            };
            Ok(ScalingRestoreTaskResult {
                request_id,
                restarted_adapter,
                error,
                captured_scaling_config: None,
            })
        }
    }
}

fn restore_scaling_config_entries_elevated(
    saved: &[SavedScalingConfig],
    pending_path: &std::path::Path,
    force_restart: bool,
    wait_for_displays: bool,
    restarted_adapter: &mut bool,
) -> Result<bool> {
    if !crate::sys::is_elevated() {
        bail!("administrator privileges are required to restore NVIDIA scaling");
    }
    if saved.is_empty() {
        return Ok(false);
    }
    validate_scaling_config_entries(saved)?;

    let mut changed = Vec::new();
    for entry in saved {
        let Some(current_data) = read_scaling_config_value_direct(&entry.key) else {
            bail!(
                "NVIDIA scaling registry entry '{}' disappeared; recovery snapshot retained",
                entry.key
            );
        };
        if current_data != entry.data {
            changed.push(entry);
        }
    }
    let pending_exists = match pending_path.symlink_metadata() {
        Ok(_) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => bail!(
            "could not inspect NVIDIA scaling restart marker {}: {e}",
            pending_path.display()
        ),
    };
    let saved_boot = if pending_exists {
        read_restart_marker_boot_secs(pending_path)
    } else {
        None
    };
    let rebooted_since_pending = saved_boot
        .zip(current_boot_epoch_secs())
        .is_some_and(|(saved, current)| marker_boot_predates(saved, current));
    if changed.is_empty() && !pending_exists && !force_restart {
        return Ok(false);
    }
    if changed.is_empty() && pending_exists && rebooted_since_pending && !force_restart {
        crate::sys::remove_scaling_state_file(pending_path)
            .map_err(|e| anyhow!("could not clear NVIDIA scaling restart marker: {e:#}"))?;
        return Ok(false);
    }

    if !pending_exists || rebooted_since_pending || saved_boot.is_none() {
        let marker = format_restart_marker(current_boot_epoch_secs());
        crate::sys::write_scaling_state_file(pending_path, marker.as_bytes())?;
    }
    for entry in changed {
        let subkey = format!(r"{DISPLAY_DATABASE_SUBKEY}\{}", entry.key);
        let wsub: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
        let mut hkey = HKEY::default();
        unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(wsub.as_ptr()),
                Some(0),
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            )
            .ok()
            .map_err(|e| {
                anyhow!(
                    "could not open NVIDIA scaling registry key '{}': {e}",
                    entry.key
                )
            })?;
        }
        let write_res = unsafe {
            RegSetValueExW(
                hkey,
                w!("ScalingConfig"),
                Some(0),
                REG_BINARY,
                Some(entry.data.as_slice()),
            )
            .ok()
            .map_err(|e| {
                anyhow!(
                    "could not restore NVIDIA scaling registry value '{}': {e}",
                    entry.key
                )
            })
        };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        write_res?;
    }

    let expected_monitors = if wait_for_displays {
        let active_count = crate::display::enumerate().map_or(0, |active| active.len());
        if active_count > 0 {
            active_count
        } else {
            let mut hw_ids: Vec<String> = saved
                .iter()
                .filter_map(|entry| entry.key.split('\\').next())
                .map(str::to_ascii_uppercase)
                .collect();
            hw_ids.sort_unstable();
            hw_ids.dedup();
            hw_ids.len().max(1)
        }
    } else {
        0
    };
    crate::edid::restart_nvidia_display_adapters()?;
    *restarted_adapter = true;
    if wait_for_displays
        && !crate::display::wait_for_active_monitor_count(
            expected_monitors,
            std::time::Duration::from_secs(15),
        )
    {
        crate::sys::append_scaling_helper_log(
            "timed out waiting for displays to return after restarting the NVIDIA adapter",
        );
    }
    // Poll the registry directly with short backoff (0 ms when already settled, up to 4.0 s max)
    // instead of spawning reg.exe immediately while the driver is still re-initializing.
    const VERIFY_DELAYS_MS: &[u64] = &[0, 50, 100, 150, 250, 400, 500, 500, 500, 500, 500, 500];
    let mut mismatched_key = None;
    for &delay_ms in VERIFY_DELAYS_MS {
        if delay_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        }
        mismatched_key = first_mismatched_scaling_key(saved, read_scaling_config_value_direct);
        if mismatched_key.is_none() {
            break;
        }
    }
    if let Some(key) = mismatched_key {
        bail!(
            "NVIDIA scaling registry value '{key}' did not remain restored after adapter restart; recovery snapshot retained"
        );
    }
    crate::sys::remove_scaling_state_file(pending_path)
        .map_err(|e| anyhow!("could not clear NVIDIA scaling restart marker: {e:#}"))?;
    Ok(true)
}

fn serialize_saved_modes(modes: &[SavedDisplayMode]) -> String {
    let mut out = String::new();
    for m in modes {
        out.push_str(&format!(
            "{} {} {} {} {}\n",
            m.display_id, m.width, m.height, m.freq, m.scaling
        ));
    }
    out
}

fn parse_saved_modes(text: &str) -> Vec<SavedDisplayMode> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let display_id = parts.next()?.parse().ok()?;
            let width = parts.next()?.parse().ok()?;
            let height = parts.next()?.parse().ok()?;
            let freq = parts.next()?.parse().ok()?;
            let scaling = parts.next()?.parse().ok()?;
            Some(SavedDisplayMode {
                display_id,
                width,
                height,
                freq,
                scaling,
            })
        })
        .collect()
}

fn missing_scaling_display_ids(wanted: &[(u32, u32)], present: &[u32]) -> Vec<u32> {
    wanted
        .iter()
        .filter(|(display_id, _)| !present.contains(display_id))
        .map(|(display_id, _)| *display_id)
        .collect()
}

fn load_saved_modes_from_disk() -> Vec<SavedDisplayMode> {
    saved_modes_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|text| parse_saved_modes(&text))
        .unwrap_or_default()
}

fn store_saved_modes(modes: &[SavedDisplayMode]) -> Result<()> {
    let path = saved_modes_path()
        .ok_or_else(|| anyhow!("could not resolve NVIDIA scaling snapshot path"))?;
    crate::config::write_atomic(&path, serialize_saved_modes(modes).as_bytes())
        .map_err(|e| anyhow!("could not save NVIDIA display scaling modes: {e:#}"))
}

fn clear_saved_modes() {
    saved_modes_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    if let Some(path) = saved_modes_path() {
        let _ = std::fs::remove_file(path);
    }
    if !has_scaling_config_snapshot() {
        clear_surround_released();
    }
}

// Official NVAPI QueryInterface IDs (verified against NVAPI SDK / NvAPIWrapper).
const ID_INITIALIZE: u32 = 0x0150_E828;
const ID_UNLOAD: u32 = 0xD22B_DD7E;
const ID_GET_DISPLAY_ID_BY_NAME: u32 = 0xAE45_7190;
const ID_DISP_GET_DISPLAY_CONFIG: u32 = 0x11AB_CCF8;
const ID_DISP_SET_DISPLAY_CONFIG: u32 = 0x5D8C_F8DE;
const ID_MOSAIC_ENUM_DISPLAY_GRIDS: u32 = 0xDF28_87AF;
const ID_MOSAIC_SET_DISPLAY_GRIDS: u32 = 0x4D95_9A89;
// Verified against NVIDIA's official nvapi_interface.h:
// { "NvAPI_Mosaic_EnableCurrentTopo", 0x5f1aa66c }
const ID_MOSAIC_ENABLE_CURRENT_TOPO: u32 = 0x5F1A_A66C;

const NVAPI_OK: i32 = 0;
const NV_MOSAIC_MAX_DISPLAYS: usize = 64;
const NV_MOSAIC_SETDISPLAYTOPO_FLAG_CURRENT_GPU_TOPOLOGY: u32 = 1;
const NV_DISPLAYCONFIG_VALIDATE_ONLY: u32 = 0x0000_0001;
const NV_DISPLAYCONFIG_SAVE_TO_PERSISTENCE: u32 = 0x0000_0002;

// NV_MOSAIC_GRID_TOPO_V2 bitfield flags.
const TOPO_FLAG_APPLY_BEZEL_CORRECT: u32 = 1 << 0;
const TOPO_FLAG_IMMERSIVE_GAMING: u32 = 1 << 1;
const TOPO_FLAG_DRIVER_RELOAD_ALLOWED: u32 = 1 << 3;

const fn make_nvapi_version<T>(ver: u32) -> u32 {
    (size_of::<T>() as u32) | (ver << 16)
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvMosaicGridTopoDisplayV2 {
    version: u32,
    display_id: u32,
    overlap_x: i32,
    overlap_y: i32,
    rotation: u32,
    clone_group: u32,
    pixel_shift_type: u32,
}

impl Default for NvMosaicGridTopoDisplayV2 {
    fn default() -> Self {
        Self {
            version: make_nvapi_version::<Self>(2),
            display_id: 0,
            overlap_x: 0,
            overlap_y: 0,
            rotation: 0,
            clone_group: 0,
            pixel_shift_type: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvMosaicDisplaySettingV1 {
    version: u32,
    width: u32,
    height: u32,
    bpp: u32,
    freq: u32,
}

impl Default for NvMosaicDisplaySettingV1 {
    fn default() -> Self {
        Self {
            version: make_nvapi_version::<Self>(1),
            width: 0,
            height: 0,
            bpp: 32,
            freq: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvMosaicGridTopoV2 {
    version: u32,
    rows: u32,
    columns: u32,
    display_count: u32,
    flags: u32,
    displays: [NvMosaicGridTopoDisplayV2; NV_MOSAIC_MAX_DISPLAYS],
    display_settings: NvMosaicDisplaySettingV1,
}

impl Default for NvMosaicGridTopoV2 {
    fn default() -> Self {
        Self {
            version: make_nvapi_version::<Self>(2),
            rows: 0,
            columns: 0,
            display_count: 0,
            flags: 0,
            displays: [NvMosaicGridTopoDisplayV2::default(); NV_MOSAIC_MAX_DISPLAYS],
            display_settings: NvMosaicDisplaySettingV1::default(),
        }
    }
}

// Compile-time ABI layout guards matching NVIDIA NVAPI C headers.
const _: () = assert!(size_of::<NvMosaicGridTopoDisplayV2>() == 28);
const _: () = assert!(size_of::<NvMosaicDisplaySettingV1>() == 20);
const _: () = assert!(size_of::<NvMosaicGridTopoV2>() == 1832);

#[repr(C)]
#[derive(Clone, Copy)]
struct NvTimingExtra {
    hardware_flags: u32,
    refresh_rate: u16,
    frequency_in_millihertz: u32,
    vertical_aspect: u16,
    horizontal_aspect: u16,
    horizontal_pixel_repetition: u16,
    standard: u32,
    name: [u8; 40],
}

impl Default for NvTimingExtra {
    fn default() -> Self {
        Self {
            hardware_flags: 0,
            refresh_rate: 0,
            frequency_in_millihertz: 0,
            vertical_aspect: 0,
            horizontal_aspect: 0,
            horizontal_pixel_repetition: 0,
            standard: 0,
            name: [0u8; 40],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NvTiming {
    h_visible: u16,
    h_border: u16,
    h_front_porch: u16,
    h_sync_width: u16,
    h_total: u16,
    h_sync_polarity: u8,
    v_visible: u16,
    v_border: u16,
    v_front_porch: u16,
    v_sync_width: u16,
    v_total: u16,
    v_sync_polarity: u8,
    scan_mode: u16,
    pixel_clock_10khz: u32,
    extra: NvTimingExtra,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvDisplayConfigPathAdvancedTargetInfoV1 {
    version: u32,
    rotation: u32,
    scaling: u32,
    refresh_rate_1k: u32,
    raw_reserved: u32,
    connector: u32,
    tv_format: u32,
    timing_override: u32,
    timing: NvTiming,
}

impl Default for NvDisplayConfigPathAdvancedTargetInfoV1 {
    fn default() -> Self {
        Self {
            version: make_nvapi_version::<Self>(1),
            rotation: 0,
            scaling: 0,
            refresh_rate_1k: 0,
            raw_reserved: 0,
            connector: 0,
            tv_format: 0,
            timing_override: 0,
            timing: NvTiming::default(),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvDisplayConfigPathTargetInfoV2 {
    display_id: u32,
    details: *mut NvDisplayConfigPathAdvancedTargetInfoV1,
    target_id: u32,
}

impl Default for NvDisplayConfigPathTargetInfoV2 {
    fn default() -> Self {
        Self {
            display_id: 0,
            details: std::ptr::null_mut(),
            target_id: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NvDisplayConfigSourceModeInfoV1 {
    width: u32,
    height: u32,
    color_depth: u32,
    color_format: u32,
    pos_x: i32,
    pos_y: i32,
    spanning_orientation: u32,
    raw_reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvDisplayConfigPathInfoV2 {
    version: u32,
    source_id: u32,
    target_info_count: u32,
    target_info: *mut NvDisplayConfigPathTargetInfoV2,
    source_mode_info: *mut NvDisplayConfigSourceModeInfoV1,
    raw_reserved: u32,
    os_adapter_luid: *mut u64,
}

impl Default for NvDisplayConfigPathInfoV2 {
    fn default() -> Self {
        Self {
            version: make_nvapi_version::<Self>(2),
            source_id: 0,
            target_info_count: 0,
            target_info: std::ptr::null_mut(),
            source_mode_info: std::ptr::null_mut(),
            raw_reserved: 0,
            os_adapter_luid: std::ptr::null_mut(),
        }
    }
}

const _: () = assert!(size_of::<NvTimingExtra>() == 64);
const _: () = assert!(size_of::<NvTiming>() == 96);
const _: () = assert!(size_of::<NvDisplayConfigPathAdvancedTargetInfoV1>() == 128);
const _: () = assert!(size_of::<NvDisplayConfigPathTargetInfoV2>() == 24);
const _: () = assert!(size_of::<NvDisplayConfigSourceModeInfoV1>() == 32);
const _: () = assert!(size_of::<NvDisplayConfigPathInfoV2>() == 48);

type FnQueryInterface = unsafe extern "C" fn(u32) -> *const c_void;
type FnInitialize = unsafe extern "C" fn() -> i32;
type FnUnload = unsafe extern "C" fn() -> i32;
type FnGetDisplayIdByName = unsafe extern "C" fn(*const c_char, *mut u32) -> i32;
type FnGetDisplayConfig = unsafe extern "C" fn(*mut u32, *mut NvDisplayConfigPathInfoV2) -> i32;
type FnSetDisplayConfig = unsafe extern "C" fn(u32, *mut NvDisplayConfigPathInfoV2, u32) -> i32;
type FnEnumDisplayGrids = unsafe extern "C" fn(*mut NvMosaicGridTopoV2, *mut u32) -> i32;
type FnSetDisplayGrids = unsafe extern "C" fn(*const NvMosaicGridTopoV2, u32, u32) -> i32;
type FnEnableCurrentTopo = unsafe extern "C" fn(u32) -> i32;

struct NvApiSession {
    module: HMODULE,
    unload: Option<FnUnload>,
    get_display_id_by_name: FnGetDisplayIdByName,
    get_display_config: Option<FnGetDisplayConfig>,
    set_display_config: Option<FnSetDisplayConfig>,
    enum_display_grids: FnEnumDisplayGrids,
    set_display_grids: FnSetDisplayGrids,
    enable_current_topo: Option<FnEnableCurrentTopo>,
}

struct OwnedDisplayConfig {
    paths: Vec<NvDisplayConfigPathInfoV2>,
    target_vecs: Vec<Vec<NvDisplayConfigPathTargetInfoV2>>,
    detail_vecs: Vec<Vec<NvDisplayConfigPathAdvancedTargetInfoV1>>,
    _source_modes: Vec<NvDisplayConfigSourceModeInfoV1>,
}

impl NvApiSession {
    fn open() -> Result<Self> {
        let module = unsafe { LoadLibraryW(w!("nvapi64.dll")) }
            .map_err(|_| anyhow!("nvapi64.dll not available (no NVIDIA driver installed)"))?;
        let Some(qi_proc) = (unsafe { GetProcAddress(module, s!("nvapi_QueryInterface")) }) else {
            unsafe {
                let _ = FreeLibrary(module);
            }
            bail!("nvapi_QueryInterface export not found");
        };
        let query: FnQueryInterface = unsafe { transmute(qi_proc) };

        let lookup = |id: u32, name: &str| -> Result<*const c_void> {
            let ptr = unsafe { query(id) };
            if ptr.is_null() {
                bail!("NVAPI function {name} (0x{id:08X}) unavailable");
            }
            Ok(ptr)
        };

        let init_ptr = match lookup(ID_INITIALIZE, "NvAPI_Initialize") {
            Ok(p) => p,
            Err(e) => {
                unsafe {
                    let _ = FreeLibrary(module);
                }
                return Err(e);
            }
        };
        let init: FnInitialize = unsafe { transmute(init_ptr) };
        let rc = unsafe { init() };
        if rc != NVAPI_OK {
            unsafe {
                let _ = FreeLibrary(module);
            }
            bail!("NvAPI_Initialize failed ({rc})");
        }

        let unload = {
            let ptr = unsafe { query(ID_UNLOAD) };
            (!ptr.is_null()).then(|| unsafe { transmute::<*const c_void, FnUnload>(ptr) })
        };

        let finish = || -> Result<Self> {
            let get_display_id_by_name: FnGetDisplayIdByName = unsafe {
                transmute(lookup(
                    ID_GET_DISPLAY_ID_BY_NAME,
                    "NvAPI_DISP_GetDisplayIdByDisplayName",
                )?)
            };
            let enum_display_grids: FnEnumDisplayGrids = unsafe {
                transmute(lookup(
                    ID_MOSAIC_ENUM_DISPLAY_GRIDS,
                    "NvAPI_Mosaic_EnumDisplayGrids",
                )?)
            };
            let set_display_grids: FnSetDisplayGrids = unsafe {
                transmute(lookup(
                    ID_MOSAIC_SET_DISPLAY_GRIDS,
                    "NvAPI_Mosaic_SetDisplayGrids",
                )?)
            };
            let get_display_config = {
                let ptr = unsafe { query(ID_DISP_GET_DISPLAY_CONFIG) };
                (!ptr.is_null())
                    .then(|| unsafe { transmute::<*const c_void, FnGetDisplayConfig>(ptr) })
            };
            let set_display_config = {
                let ptr = unsafe { query(ID_DISP_SET_DISPLAY_CONFIG) };
                (!ptr.is_null())
                    .then(|| unsafe { transmute::<*const c_void, FnSetDisplayConfig>(ptr) })
            };
            let enable_current_topo = {
                let ptr = unsafe { query(ID_MOSAIC_ENABLE_CURRENT_TOPO) };
                (!ptr.is_null())
                    .then(|| unsafe { transmute::<*const c_void, FnEnableCurrentTopo>(ptr) })
            };
            Ok(Self {
                module,
                unload,
                get_display_id_by_name,
                get_display_config,
                set_display_config,
                enum_display_grids,
                set_display_grids,
                enable_current_topo,
            })
        };

        match finish() {
            Ok(s) => Ok(s),
            Err(e) => {
                if let Some(u) = unload {
                    let _ = unsafe { u() };
                }
                unsafe {
                    let _ = FreeLibrary(module);
                }
                Err(e)
            }
        }
    }

    fn display_id_for_gdi(&self, gdi_name: &str) -> Result<u32> {
        let cname =
            CString::new(gdi_name).map_err(|_| anyhow!("invalid GDI display name '{gdi_name}'"))?;
        let mut id = 0u32;
        let rc = unsafe { (self.get_display_id_by_name)(cname.as_ptr(), &mut id) };
        if rc != NVAPI_OK || id == 0 {
            bail!("NvAPI_DISP_GetDisplayIdByDisplayName('{gdi_name}') failed ({rc})");
        }
        Ok(id)
    }

    fn enum_grids(&self) -> Result<Vec<NvMosaicGridTopoV2>> {
        let mut count = 0u32;
        let rc = unsafe { (self.enum_display_grids)(std::ptr::null_mut(), &mut count) };
        if rc != NVAPI_OK {
            bail!("NvAPI_Mosaic_EnumDisplayGrids(count) failed ({rc})");
        }
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut grids = vec![NvMosaicGridTopoV2::default(); count as usize];
        let rc2 = unsafe { (self.enum_display_grids)(grids.as_mut_ptr(), &mut count) };
        if rc2 != NVAPI_OK {
            bail!("NvAPI_Mosaic_EnumDisplayGrids failed ({rc2})");
        }
        grids.truncate(count as usize);
        Ok(grids)
    }

    fn read_display_config(&self) -> Result<OwnedDisplayConfig> {
        let Some(get_cfg) = self.get_display_config else {
            bail!("NvAPI_DISP_GetDisplayConfig unavailable");
        };
        // Documented three-pass protocol: count -> paths + sourceModeInfo -> targetInfo/details.
        let mut path_count = 0u32;
        let rc = unsafe { get_cfg(&mut path_count, std::ptr::null_mut()) };
        if rc != NVAPI_OK || path_count == 0 {
            bail!("NvAPI_DISP_GetDisplayConfig(count) failed ({rc})");
        }
        let initial_capacity = path_count as usize;
        let mut paths = vec![NvDisplayConfigPathInfoV2::default(); initial_capacity];
        let mut source_modes = vec![NvDisplayConfigSourceModeInfoV1::default(); initial_capacity];
        for (i, path) in paths.iter_mut().enumerate() {
            path.source_mode_info = &mut source_modes[i] as *mut _;
        }
        let rc2 = unsafe { get_cfg(&mut path_count, paths.as_mut_ptr()) };
        if rc2 != NVAPI_OK {
            bail!("NvAPI_DISP_GetDisplayConfig(paths) failed ({rc2})");
        }
        let path_count = (path_count as usize).min(initial_capacity);
        if path_count == 0 {
            bail!("NvAPI_DISP_GetDisplayConfig returned no display paths");
        }
        paths.truncate(path_count);
        source_modes.truncate(path_count);

        let expected_target_counts: Vec<u32> = paths.iter().map(|p| p.target_info_count).collect();
        let mut target_vecs: Vec<Vec<NvDisplayConfigPathTargetInfoV2>> =
            Vec::with_capacity(path_count);
        let mut detail_vecs: Vec<Vec<NvDisplayConfigPathAdvancedTargetInfoV1>> =
            Vec::with_capacity(path_count);
        for path in &mut paths {
            let tc = path.target_info_count as usize;
            let mut details = vec![NvDisplayConfigPathAdvancedTargetInfoV1::default(); tc];
            let mut targets = vec![NvDisplayConfigPathTargetInfoV2::default(); tc];
            for (t, d) in targets.iter_mut().zip(details.iter_mut()) {
                t.details = d as *mut _;
            }
            path.target_info = if targets.is_empty() {
                std::ptr::null_mut()
            } else {
                targets.as_mut_ptr()
            };
            target_vecs.push(targets);
            detail_vecs.push(details);
        }

        let mut fill_count = path_count as u32;
        let rc3 = unsafe { get_cfg(&mut fill_count, paths.as_mut_ptr()) };
        if rc3 != NVAPI_OK {
            bail!("NvAPI_DISP_GetDisplayConfig(fill) failed ({rc3})");
        }
        if fill_count as usize != path_count
            || paths
                .iter()
                .zip(expected_target_counts.iter())
                .any(|(p, expected)| p.target_info_count != *expected)
        {
            bail!("NvAPI_DISP_GetDisplayConfig topology changed while reading");
        }
        Ok(OwnedDisplayConfig {
            paths,
            target_vecs,
            detail_vecs,
            _source_modes: source_modes,
        })
    }

    fn snapshot_display_modes(&self) -> Result<()> {
        if LAST_SCALING_RESTORE_FAILED.load(Ordering::Relaxed)
            && !saved_modes_store()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
        {
            // Keep the earlier pre-Surround snapshot instead of recording a stuck GPU-scaling state.
            return Ok(());
        }
        // Never overwrite the pre-Surround snapshot with a combined Surround topology's
        // forced GPU-scaling state (e.g. if Enable Surround is triggered twice).
        if self
            .enum_grids()
            .map(|grids| grids.iter().any(|g| g.display_count > 1))
            .unwrap_or(false)
        {
            return Ok(());
        }
        let monitors = crate::display::capture()?;
        let cfg = self.read_display_config()?;
        let device_paths: Vec<String> = monitors.iter().map(|m| m.device_path.clone()).collect();
        snapshot_scaling_config(&device_paths)?;
        let mut entries = Vec::new();
        for (i, (targets, details)) in cfg
            .target_vecs
            .iter()
            .zip(cfg.detail_vecs.iter())
            .enumerate()
        {
            let sm = cfg._source_modes.get(i).copied().unwrap_or_default();
            for (t, d) in targets.iter().zip(details.iter()) {
                if t.display_id != 0 {
                    let freq = if d.refresh_rate_1k >= 1000 {
                        (d.refresh_rate_1k + 500) / 1000
                    } else {
                        0
                    };
                    entries.push(SavedDisplayMode {
                        display_id: t.display_id,
                        width: sm.width,
                        height: sm.height,
                        freq,
                        scaling: d.scaling,
                    });
                }
            }
        }
        if !entries.is_empty() {
            store_saved_modes(&entries)?;
            *saved_modes_store()
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = entries;
        }
        Ok(())
    }

    fn set_grids(&self, grids: &[NvMosaicGridTopoV2]) -> Result<()> {
        let rc = unsafe {
            (self.set_display_grids)(
                grids.as_ptr(),
                grids.len() as u32,
                NV_MOSAIC_SETDISPLAYTOPO_FLAG_CURRENT_GPU_TOPOLOGY,
            )
        };
        if rc == NVAPI_OK {
            return Ok(());
        }
        // Retry once allowing driver topology reload if CURRENT_GPU_TOPOLOGY rejected the transition.
        let mut retry_grids = grids.to_vec();
        for g in &mut retry_grids {
            g.flags |= TOPO_FLAG_DRIVER_RELOAD_ALLOWED;
        }
        let rc2 =
            unsafe { (self.set_display_grids)(retry_grids.as_ptr(), retry_grids.len() as u32, 0) };
        if rc2 != NVAPI_OK {
            bail!("NvAPI_Mosaic_SetDisplayGrids failed (rc={rc}, retry_rc={rc2})");
        }
        Ok(())
    }

    fn poll_surround_inactive(&self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let still_active = self
                .enum_grids()
                .map(|grids| grids.iter().any(|g| g.display_count > 1))
                .unwrap_or(true);
            if !still_active {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

impl Drop for NvApiSession {
    fn drop(&mut self) {
        if let Some(unload) = self.unload {
            let _ = unsafe { unload() };
        }
        unsafe {
            let _ = FreeLibrary(self.module);
        }
    }
}

/// Returns true if an NVIDIA driver exposing NVAPI Mosaic/Surround is present.
pub fn is_available() -> bool {
    NvApiSession::open().is_ok()
}

/// Returns true if an NVIDIA Surround / Mosaic multi-display grid is currently active.
fn is_surround_active_with(nv: &NvApiSession) -> bool {
    nv.enum_grids()
        .map(|grids| grids.iter().any(|g| g.display_count > 1))
        .unwrap_or(false)
}

pub fn is_surround_active() -> bool {
    let Ok(nv) = NvApiSession::open() else {
        return false;
    };
    is_surround_active_with(&nv)
}

/// Enable 1xN horizontal NVIDIA Surround across `ordered_gdi_names` (left -> right)
/// at `(per_monitor_w x per_monitor_h) @ refresh_hz` with optional bezel correction.
pub fn enable_surround(
    ordered_gdi_names: &[String],
    per_monitor_w: u32,
    per_monitor_h: u32,
    refresh_hz: u32,
    bezel_px: i32,
) -> Result<()> {
    if ordered_gdi_names.len() < 2 {
        bail!("NVIDIA Surround requires at least 2 displays");
    }
    if ordered_gdi_names.len() > NV_MOSAIC_MAX_DISPLAYS {
        bail!("too many displays for NVIDIA Surround");
    }
    let nv = NvApiSession::open()?;
    let mut display_ids = Vec::with_capacity(ordered_gdi_names.len());
    for gdi in ordered_gdi_names {
        display_ids.push(nv.display_id_for_gdi(gdi)?);
    }

    // Remember which physical NVAPI displayId is currently the Windows primary display
    // (origin at 0,0) so exiting Surround brings up the user's primary display first.
    if let Ok(live) = crate::display::capture() {
        if let Some(primary) = live.iter().find(|m| m.x == 0 && m.y == 0) {
            if let Ok(gdis) = crate::display::gdi_names_for_device_paths(std::slice::from_ref(
                &primary.device_path,
            )) {
                if let Some(primary_gdi) = gdis.first() {
                    if let Ok(primary_id) = nv.display_id_for_gdi(primary_gdi) {
                        LAST_PRIMARY_DISPLAY_ID.store(primary_id, Ordering::Relaxed);
                    }
                }
            }
        }
    }

    // Remember each monitor's pre-Surround native mode and NV_SCALING (Display vs GPU scaling)
    // so exiting Surround restores native modes and Display scaling ("Megjelenítő") cleanly.
    let had_scaling_snapshot = has_scaling_config_snapshot();
    let had_saved_modes = saved_modes_path().is_some_and(|p| is_regular_non_reparse_path(&p));
    nv.snapshot_display_modes()?;

    let mut grid = NvMosaicGridTopoV2 {
        rows: 1,
        columns: display_ids.len() as u32,
        display_count: display_ids.len() as u32,
        flags: TOPO_FLAG_IMMERSIVE_GAMING
            | if bezel_px > 0 {
                TOPO_FLAG_APPLY_BEZEL_CORRECT
            } else {
                0
            },
        display_settings: NvMosaicDisplaySettingV1 {
            version: make_nvapi_version::<NvMosaicDisplaySettingV1>(1),
            width: per_monitor_w,
            height: per_monitor_h,
            bpp: 32,
            freq: refresh_hz,
        },
        ..Default::default()
    };

    for (idx, &id) in display_ids.iter().enumerate() {
        grid.displays[idx] = NvMosaicGridTopoDisplayV2 {
            display_id: id,
            overlap_x: if idx > 0 && bezel_px > 0 {
                -bezel_px
            } else {
                0
            },
            ..Default::default()
        };
    }

    let had_surround_released = is_surround_released();
    clear_surround_released();
    let res = nv.set_grids(&[grid]);
    if let Err(err) = res {
        let still_active = nv
            .enum_grids()
            .map(|grids| grids.iter().any(|g| g.display_count > 1))
            .unwrap_or(true);
        drop(nv);
        if !still_active {
            if !had_scaling_snapshot {
                if let Err(restore_err) = restore_scaling_config_with_check(false) {
                    return Err(anyhow::anyhow!(
                        "{err:#} (additionally, cleaning up the NVIDIA scaling snapshot failed: {restore_err:#})"
                    ));
                }
            }
            if !had_saved_modes {
                clear_saved_modes();
            }
            if had_surround_released {
                mark_surround_released_if_snapshot_exists();
            }
        } else {
            SURROUND_OWNED_BY_APP.store(true, Ordering::Release);
        }
        return Err(err);
    }
    SURROUND_OWNED_BY_APP.store(true, Ordering::Release);
    Ok(())
}

fn disable_surround_with(nv: &NvApiSession) -> Result<bool> {
    let active_grids = nv.enum_grids()?;
    let has_surround = active_grids.iter().any(|g| g.display_count > 1);
    if !has_surround {
        SURROUND_OWNED_BY_APP.store(false, Ordering::Release);
        mark_surround_released_if_snapshot_exists();
        return Ok(false);
    }

    let mut attempt_errors = Vec::new();

    // Attempt 1 (preferred): disable the active Mosaic/Surround topology cleanly at the driver level.
    if let Some(enable_topo) = nv.enable_current_topo {
        let rc = unsafe { enable_topo(0) };
        if rc == NVAPI_OK {
            // Confirm Surround actually tore down before returning.
            if nv.poll_surround_inactive(std::time::Duration::from_secs(4)) {
                SURROUND_OWNED_BY_APP.store(false, Ordering::Release);
                mark_surround_released_if_snapshot_exists();
                return Ok(true);
            }
            attempt_errors.push(
                "NvAPI_Mosaic_EnableCurrentTopo(0) returned OK but Surround stayed active"
                    .to_string(),
            );
        } else {
            attempt_errors.push(format!(
                "NvAPI_Mosaic_EnableCurrentTopo(0) failed (rc={rc})"
            ));
        }
    } else {
        attempt_errors.push("NvAPI_Mosaic_EnableCurrentTopo unavailable".to_string());
    }

    let saved_modes = saved_modes_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();

    let make_single = |display_id: u32,
                       fallback: NvMosaicDisplaySettingV1,
                       use_saved: bool|
     -> NvMosaicGridTopoV2 {
        // Prefer the display's own pre-Surround native mode (e.g. 2560x1440 @ 300 Hz for a 1440p
        // center) when requested, otherwise use the known-valid active Surround grid setting.
        let saved = use_saved
            .then(|| saved_modes.iter().find(|m| m.display_id == display_id))
            .flatten();
        let valid_settings =
            if let Some(m) = saved.filter(|m| m.width > 0 && m.height > 0 && m.freq > 0) {
                NvMosaicDisplaySettingV1 {
                    version: make_nvapi_version::<NvMosaicDisplaySettingV1>(1),
                    width: m.width,
                    height: m.height,
                    bpp: 32,
                    freq: m.freq,
                }
            } else if fallback.width > 0 && fallback.height > 0 && fallback.freq > 0 {
                NvMosaicDisplaySettingV1 {
                    version: make_nvapi_version::<NvMosaicDisplaySettingV1>(1),
                    width: fallback.width,
                    height: fallback.height,
                    bpp: if fallback.bpp > 0 { fallback.bpp } else { 32 },
                    freq: fallback.freq,
                }
            } else {
                NvMosaicDisplaySettingV1 {
                    version: make_nvapi_version::<NvMosaicDisplaySettingV1>(1),
                    width: 1920,
                    height: 1080,
                    bpp: 32,
                    freq: 60,
                }
            };
        let mut single = NvMosaicGridTopoV2 {
            rows: 1,
            columns: 1,
            display_count: 1,
            flags: 0,
            display_settings: valid_settings,
            ..Default::default()
        };
        single.displays[0] = NvMosaicGridTopoDisplayV2 {
            display_id,
            ..Default::default()
        };
        single
    };

    let build_split_grids = |use_saved: bool| -> Vec<NvMosaicGridTopoV2> {
        let mut split_grids = Vec::new();
        for g in &active_grids {
            let n = (g.display_count as usize).min(NV_MOSAIC_MAX_DISPLAYS);
            for d in &g.displays[..n] {
                if d.display_id == 0 {
                    continue;
                }
                split_grids.push(make_single(d.display_id, g.display_settings, use_saved));
            }
        }

        // Place the saved primary display (or center display for 3-monitor grids) first so
        // NVIDIA brings up the user's main monitor as primary immediately on Surround exit.
        let saved_primary = LAST_PRIMARY_DISPLAY_ID.load(Ordering::Relaxed);
        if saved_primary != 0 {
            if let Some(pos) = split_grids
                .iter()
                .position(|g| g.displays[0].display_id == saved_primary)
            {
                if pos != 0 {
                    split_grids.swap(0, pos);
                }
            }
        } else if split_grids.len() == 3 {
            split_grids.swap(0, 1);
        }
        split_grids
    };

    let split_saved = build_split_grids(true);
    if split_saved.is_empty() {
        return Ok(false);
    }

    // Attempt 2: split all displays into independent 1x1 grids at their saved native modes.
    match nv.set_grids(&split_saved) {
        Ok(()) => {
            SURROUND_OWNED_BY_APP.store(false, Ordering::Release);
            return Ok(true);
        }
        Err(e) => attempt_errors.push(format!("native-mode 1x1 split failed: {e:#}")),
    }

    // Attempt 3: split using the active Surround grid's settings (known-valid for Mosaic API).
    let split_active = build_split_grids(false);
    match nv.set_grids(&split_active) {
        Ok(()) => {
            SURROUND_OWNED_BY_APP.store(false, Ordering::Release);
            return Ok(true);
        }
        Err(e) => attempt_errors.push(format!("active-mode 1x1 split failed: {e:#}")),
    }

    // Attempt 4: revert to a single 1x1 primary display at the active grid's settings
    // (subsequent DisplayConfig restore re-enables all monitors).
    match nv.set_grids(&split_active[..1]) {
        Ok(()) => return Ok(true),
        Err(e) => attempt_errors.push(format!("single-display 1x1 reset failed: {e:#}")),
    }

    bail!(
        "could not disable NVIDIA Surround ({})",
        attempt_errors.join("; ")
    )
}

/// Check, disable, and confirm Surround teardown using a single `NvApiSession`.
/// Returns `Ok(true)` if Surround was active and confirmed disabled.
pub fn exit_surround_and_wait(force_disable: bool, timeout: std::time::Duration) -> Result<bool> {
    let nv = match NvApiSession::open() {
        Ok(nv) => nv,
        Err(e) if force_disable => return Err(e),
        Err(_) => return Ok(false),
    };
    if !force_disable && !is_surround_active_with(&nv) {
        return Ok(false);
    }
    match disable_surround_with(&nv) {
        Ok(true) => {
            wait_until_surround_inactive_with(&nv, timeout)?;
            SURROUND_OWNED_BY_APP.store(false, Ordering::Release);
            mark_surround_released_if_snapshot_exists();
            Ok(true)
        }
        Ok(false) => Ok(false),
        Err(e) => {
            if is_surround_active_with(&nv) {
                Err(e)
            } else {
                SURROUND_OWNED_BY_APP.store(false, Ordering::Release);
                mark_surround_released_if_snapshot_exists();
                Ok(false)
            }
        }
    }
}

fn wait_until_surround_inactive_with(
    nv: &NvApiSession,
    timeout: std::time::Duration,
) -> Result<()> {
    let deadline = std::time::Instant::now() + timeout;

    loop {
        let error = match nv.enum_grids() {
            Ok(grids) if grids.iter().any(|g| g.display_count > 1) => {
                let now = std::time::Instant::now();
                if now >= deadline {
                    bail!("timed out waiting for NVIDIA Surround to become inactive");
                }
                std::thread::sleep(
                    std::time::Duration::from_millis(50)
                        .min(deadline.saturating_duration_since(now)),
                );
                continue;
            }
            Ok(_) => match crate::display::capture() {
                Ok(_) => return Ok(()),
                Err(e) => format!("Windows display query failed: {e:#}"),
            },
            Err(e) => format!("NVAPI grid enumeration failed: {e:#}"),
        };

        let now = std::time::Instant::now();
        if now >= deadline {
            bail!("timed out waiting for NVIDIA Surround to become inactive ({error})");
        }
        std::thread::sleep(
            std::time::Duration::from_millis(50).min(deadline.saturating_duration_since(now)),
        );
    }
}

/// Result of attempting to restore pre-Surround `NV_SCALING` modes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DisplayScalingRestore {
    /// Restored at least one display's scaling mode and verified read-back.
    Restored,
    /// No scaling change was needed (already matched or no saved snapshot).
    NoChange,
    /// One or more saved displays are currently missing/powered off; snapshot retained.
    MissingDisplay(String),
    /// The driver does not expose `NvAPI_DISP_SetDisplayConfig`.
    Unsupported,
}

enum ScalingWriteAttempt {
    Changed,
    Unchanged,
    MissingDisplay(String),
    Failed(anyhow::Error),
}

/// Restore each display's pre-Surround `NV_SCALING` mode (e.g. Display / "Megjelenítő" scaling
/// instead of GPU scaling that NVIDIA Surround flips on).
pub fn restore_display_scaling() -> Result<DisplayScalingRestore> {
    let mut saved = saved_modes_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if saved.is_empty() {
        // Recover the pre-Surround snapshot written by an earlier process (crash recovery).
        saved = load_saved_modes_from_disk();
        if saved.is_empty() {
            return Ok(DisplayScalingRestore::NoChange);
        }
        *saved_modes_store()
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = saved.clone();
    }

    // NV_SCALING_DEFAULT (0) means "No change" and cannot be written back; every real scaling
    // choice (Display/Balanced 1/6/7, GPU 2/3/5, Integer 8) is a non-zero enum value.
    let wanted: Vec<(u32, u32)> = saved
        .iter()
        .filter(|m| m.scaling != 0)
        .map(|m| (m.display_id, m.scaling))
        .collect();
    if wanted.is_empty() {
        clear_saved_modes();
        return Ok(DisplayScalingRestore::NoChange);
    }

    let nv = match NvApiSession::open() {
        Ok(nv) => nv,
        Err(e) => {
            LAST_SCALING_RESTORE_FAILED.store(true, Ordering::Relaxed);
            return Err(e);
        }
    };
    let Some(set_cfg) = nv.set_display_config else {
        return Ok(DisplayScalingRestore::Unsupported);
    };

    let verify = |label: &str| -> Result<()> {
        let after = nv.read_display_config()?;
        let mut mismatches = Vec::new();
        for &(display_id, expected) in &wanted {
            let actual = after
                .target_vecs
                .iter()
                .zip(after.detail_vecs.iter())
                .flat_map(|(targets, details)| targets.iter().zip(details.iter()))
                .find(|(t, _)| t.display_id == display_id)
                .map(|(_, d)| d.scaling);
            match actual {
                Some(actual) if actual == expected => {}
                Some(actual) => mismatches.push(format!(
                    "display {display_id}: wanted {expected}, got {actual}"
                )),
                None => mismatches.push(format!("display {display_id}: missing")),
            }
        }
        if mismatches.is_empty() {
            Ok(())
        } else {
            bail!(
                "{label} scaling read-back mismatch ({})",
                mismatches.join(", ")
            )
        }
    };

    let try_write =
        |sanitize: bool, zero_source: bool, strip_source_mode: bool| -> ScalingWriteAttempt {
            let mut cfg = match nv.read_display_config() {
                Ok(cfg) => cfg,
                Err(e) => return ScalingWriteAttempt::Failed(e),
            };
            let target_ids: Vec<u32> = cfg
                .target_vecs
                .iter()
                .flatten()
                .map(|target| target.display_id)
                .collect();
            let missing = missing_scaling_display_ids(&wanted, &target_ids);
            if !missing.is_empty() {
                let ids = missing
                    .iter()
                    .map(|display_id| display_id.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                return ScalingWriteAttempt::MissingDisplay(format!(
                    "saved scaling displays are missing from the current display config ({ids})"
                ));
            }

            let mut changed = false;
            for (targets, details) in cfg.target_vecs.iter_mut().zip(cfg.detail_vecs.iter_mut()) {
                for (t, d) in targets.iter_mut().zip(details.iter_mut()) {
                    if sanitize {
                        // Clear output-only / driver-internal fields per NVAPI spec so
                        // SetDisplayConfig can update scaling without rejecting DSC/DisplayID
                        // timings with NVAPI_ERROR (-1).
                        t.target_id = 0;
                        d.refresh_rate_1k = 0;
                        d.raw_reserved &= 0x3; // keep only interlaced + clone-primary bits
                        d.connector = 0;
                        d.tv_format = 0;
                        d.timing_override = 0;
                        d.timing = NvTiming::default();
                    }
                    if let Some(&(_, expected)) = wanted.iter().find(|(id, _)| *id == t.display_id)
                    {
                        if d.scaling != expected {
                            d.scaling = expected;
                            changed = true;
                        }
                    }
                }
            }
            if !changed {
                return ScalingWriteAttempt::Unchanged;
            }
            if sanitize {
                // Per NVAPI spec: color_format must be Unknown (0), spanning is XP-only, reserved
                // bits must be 0, and os_adapter_luid is only for non-NVIDIA adapters.
                for sm in &mut cfg._source_modes {
                    sm.color_format = 0;
                    sm.spanning_orientation = 0;
                    sm.raw_reserved &= 0x3; // keep only bGDIPrimary + bSLIFocus
                }
                for path in &mut cfg.paths {
                    if zero_source {
                        path.source_id = 0;
                    }
                    path.raw_reserved &= 0x1; // keep only IsNonNVIDIAAdapter
                    path.os_adapter_luid = std::ptr::null_mut();
                }
            }
            if strip_source_mode {
                for path in &mut cfg.paths {
                    path.source_mode_info = std::ptr::null_mut();
                }
            }

            // Validate with the driver first before committing so an unsupported driver path
            // can never disturb live display modes or NVIDIA App scaling options.
            let mut rc = unsafe {
                set_cfg(
                    cfg.paths.len() as u32,
                    cfg.paths.as_mut_ptr(),
                    NV_DISPLAYCONFIG_VALIDATE_ONLY,
                )
            };
            if rc == NVAPI_OK {
                rc = unsafe {
                    set_cfg(
                        cfg.paths.len() as u32,
                        cfg.paths.as_mut_ptr(),
                        NV_DISPLAYCONFIG_SAVE_TO_PERSISTENCE,
                    )
                };
            }
            drop(cfg);
            if rc != NVAPI_OK {
                return ScalingWriteAttempt::Failed(anyhow!(
                    "NvAPI_DISP_SetDisplayConfig failed ({rc})"
                ));
            }
            ScalingWriteAttempt::Changed
        };

    // Prefer replaying the live config with only `scaling` changed (the same form NVIDIA's own
    // tools use); if the driver rejects those fields, fall back to sanitized and target-only
    // variants until one validates, commits, and reads back with the pre-Surround scaling.
    let mut attempt_errors = Vec::new();
    for (name, sanitize, zero_source, strip_source_mode) in [
        ("direct", false, false, false),
        ("sanitized", true, false, false),
        ("sanitized-zero-source", true, true, false),
        ("target-only", true, true, true),
    ] {
        match try_write(sanitize, zero_source, strip_source_mode) {
            ScalingWriteAttempt::MissingDisplay(detail) => {
                LAST_SCALING_RESTORE_FAILED.store(true, Ordering::Relaxed);
                return Ok(DisplayScalingRestore::MissingDisplay(detail));
            }
            ScalingWriteAttempt::Changed => match verify(name) {
                Ok(()) => {
                    LAST_SCALING_RESTORE_FAILED.store(false, Ordering::Relaxed);
                    clear_saved_modes();
                    return Ok(DisplayScalingRestore::Restored);
                }
                Err(e) => attempt_errors.push(format!("{name}: {e:#}")),
            },
            ScalingWriteAttempt::Unchanged => match verify(name) {
                Ok(()) => {
                    LAST_SCALING_RESTORE_FAILED.store(false, Ordering::Relaxed);
                    clear_saved_modes();
                    return Ok(DisplayScalingRestore::NoChange);
                }
                Err(e) => attempt_errors.push(format!("{name}: {e:#}")),
            },
            ScalingWriteAttempt::Failed(e) => attempt_errors.push(format!("{name}: {e:#}")),
        }
    }
    LAST_SCALING_RESTORE_FAILED.store(true, Ordering::Relaxed);
    bail!(
        "NvAPI_DISP_SetDisplayConfig(restore scaling) failed ({})",
        attempt_errors.join("; ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaling_helper_request_round_trips_capture_and_restore_operations() {
        let capture = ScalingHelperRequest::Capture {
            request_id: "capture-1".into(),
            hardware_ids: vec!["AUS271D".into(), "AOCB4922".into()],
        };
        let capture_json = serde_json::to_string(&capture).unwrap();
        assert_eq!(
            capture_json,
            r#"{"operation":"capture","request_id":"capture-1","hardware_ids":["AUS271D","AOCB4922"]}"#
        );
        assert!(matches!(
            serde_json::from_str::<ScalingHelperRequest>(&capture_json).unwrap(),
            ScalingHelperRequest::Capture { request_id, hardware_ids }
                if request_id == "capture-1" && hardware_ids.len() == 2
        ));
        let restore_request = ScalingHelperRequest::Restore {
            request_id: "restore-2".into(),
            saved: vec![SavedScalingConfig {
                key: "AUS271D_18_07EA_FA".into(),
                data: vec![0xdb, 0x01],
            }],
            force_restart: true,
        };
        let restore = serde_json::to_string(&restore_request).unwrap();
        assert_eq!(
            restore,
            r#"{"operation":"restore","request_id":"restore-2","saved":[{"key":"AUS271D_18_07EA_FA","data":[219,1]}],"force_restart":true}"#
        );
        assert!(matches!(
            serde_json::from_str::<ScalingHelperRequest>(&restore).unwrap(),
            ScalingHelperRequest::Restore {
                request_id,
                saved,
                force_restart,
            } if request_id == "restore-2" && saved.len() == 1 && force_restart
        ));
    }

    #[test]
    fn scaling_config_parser_matches_connected_hardware_ids() {
        let output = concat!(
            "HKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Services\\nvlddmkm\\State\\DisplayDatabase\\AUS271DW6LMAS030323_18_07EA_FA\n",
            "    ScalingConfig    REG_BINARY    DB0200001000000000010100EF000000\n\n",
            "HKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Services\\nvlddmkm\\State\\DisplayDatabase\\AOCB4922S5S6HA012772_19_07EA_01\n",
            "    ScalingConfig    REG_BINARY    DB0200001000000000010000EE000000\n",
        );
        let ids = vec!["AUS271D".to_string()];
        let parsed = parse_scaling_config_values(output, &ids).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].key, "AUS271DW6LMAS030323_18_07EA_FA");
        assert_eq!(
            parsed[0].data.as_slice(),
            &[
                0xDB, 0x02, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x01, 0x01, 0x00, 0xEF, 0x00,
                0x00, 0x00
            ]
        );
    }

    #[test]
    fn monitor_registry_hardware_id_comes_from_display_device_path() {
        assert_eq!(
            monitor_registry_hardware_id(r"\\?\DISPLAY#AUS271DW6LMAS030323#5&1234&0&UID4352"),
            Some("AUS271DW6LMAS030323")
        );
        assert_eq!(monitor_registry_hardware_id(r"\\?\OTHER#DISPLAY#id"), None);
    }

    #[test]
    fn first_mismatched_scaling_key_reports_mismatch_or_missing() {
        let saved = vec![
            SavedScalingConfig {
                key: "MON_A".into(),
                data: vec![1, 2, 3],
            },
            SavedScalingConfig {
                key: "MON_B".into(),
                data: vec![4, 5, 6],
            },
        ];
        assert_eq!(
            first_mismatched_scaling_key(&saved, |k| match k {
                "MON_A" => Some(vec![1, 2, 3]),
                "MON_B" => Some(vec![4, 5, 6]),
                _ => None,
            }),
            None
        );
        assert_eq!(
            first_mismatched_scaling_key(&saved, |k| match k {
                "MON_A" => Some(vec![1, 2, 3]),
                "MON_B" => Some(vec![9, 9, 9]),
                _ => None,
            }),
            Some("MON_B")
        );
        assert_eq!(
            first_mismatched_scaling_key(&saved, |k| match k {
                "MON_A" => Some(vec![1, 2, 3]),
                _ => None,
            }),
            Some("MON_B")
        );
    }

    #[test]
    fn scaling_config_validation_rejects_registry_path_components() {
        assert!(validate_scaling_config_entries(&[SavedScalingConfig {
            key: "AUS271D_18_07EA_FA".into(),
            data: vec![0xDB; 16],
        }])
        .is_ok());
        assert!(validate_scaling_config_entries(&[SavedScalingConfig {
            key: r"..\Run".into(),
            data: vec![0xDB; 16],
        }])
        .is_err());
    }

    #[test]
    fn saved_display_modes_round_trip() {
        let modes = vec![
            SavedDisplayMode {
                display_id: 0x1234,
                width: 2560,
                height: 1440,
                freq: 300,
                scaling: 1,
            },
            SavedDisplayMode {
                display_id: 0x5678,
                width: 1920,
                height: 1080,
                freq: 240,
                scaling: 6,
            },
        ];
        let text = serialize_saved_modes(&modes);
        let parsed = parse_saved_modes(&text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].display_id, 0x1234);
        assert_eq!(parsed[0].width, 2560);
        assert_eq!(parsed[0].height, 1440);
        assert_eq!(parsed[0].freq, 300);
        assert_eq!(parsed[0].scaling, 1);
        assert_eq!(parsed[1].display_id, 0x5678);
        assert_eq!(parsed[1].scaling, 6);
    }

    #[test]
    fn parse_saved_modes_ignores_malformed_lines() {
        let parsed = parse_saved_modes("garbage\n1 2 3\n42 1920 1080 60 7\nextra fields\n");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].display_id, 42);
        assert_eq!(parsed[0].scaling, 7);
    }

    #[test]
    fn missing_scaling_display_ids_only_returns_unmatched_ids() {
        let wanted = [(10, 1), (20, 6), (30, 7)];
        assert_eq!(missing_scaling_display_ids(&wanted, &[10, 30]), vec![20]);
        assert!(missing_scaling_display_ids(&wanted, &[10, 20, 30]).is_empty());
    }

    #[test]
    fn restart_marker_boot_secs_parses_new_and_legacy_formats() {
        let marker = format_restart_marker(Some(1_735_000_123));
        assert_eq!(parse_restart_marker_boot_secs(&marker), Some(1_735_000_123));
        assert_eq!(parse_restart_marker_boot_secs("restart required"), None);
        assert_eq!(
            parse_restart_marker_boot_secs(&format_restart_marker(None)),
            None
        );
    }

    #[test]
    fn restart_marker_predates_boot_respects_tolerance() {
        assert!(!marker_boot_predates(1_000, 1_000));
        assert!(!marker_boot_predates(1_000, 1_030));
        assert!(marker_boot_predates(1_000, 1_031));
    }
}
