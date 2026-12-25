#[cfg(windows)]
use anyhow::anyhow;
use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use blake2::{Blake2b512, Digest as _};
use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
#[cfg(windows)]
const MAX_TEXT_RESPONSE_BYTES: usize = 1024 * 1024;
#[cfg(windows)]
const MAX_ASSET_DOWNLOAD_BYTES: u64 = 100 * 1024 * 1024;
#[cfg(windows)]
static LATEST_ETAG_CACHE: std::sync::Mutex<Option<(String, ReleaseInfo)>> =
    std::sync::Mutex::new(None);
pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/AbayDominik/simdisplay/releases/latest";
pub const MINISIGN_PUBKEY_B64: &str = "RWQFBpQCYhV1gSqZ9d+hE3rep2bAxj3ov3PughBsWM6t2Czki4xn/cMP";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    pub setup_url: Option<String>,
    pub portable_url: Option<String>,
    pub checksums_url: Option<String>,
    pub checksums_sig_url: Option<String>,
}

#[derive(Debug, serde::Deserialize, serde::Serialize)]
pub struct UpdateResult {
    pub version: String,
    pub success: bool,
    pub message: String,
}

pub fn parse_semver(v: &str) -> Option<(u64, u64, u64)> {
    let core = v
        .trim()
        .strip_prefix(['v', 'V'])
        .unwrap_or_else(|| v.trim());
    if core.is_empty() || !core.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    let mut p = core.split('.');
    let major = p.next()?.parse().ok()?;
    let minor = p.next()?.parse().ok()?;
    let patch = p.next()?.parse().ok()?;
    p.next().is_none().then_some((major, minor, patch))
}

pub fn is_newer_version(cur: &str, cand: &str) -> bool {
    matches!((parse_semver(cur), parse_semver(cand)), (Some(a), Some(b)) if b > a)
}

fn marker_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("sim-display")
}

fn write_post_update_marker_in(dir: &Path, version: &str) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let clean = version.trim().trim_start_matches(['v', 'V']);
    std::fs::write(dir.join("updated_version.txt"), clean)?;
    Ok(())
}

fn take_post_update_banner_in(dir: &Path, current_version: &str) -> Option<String> {
    let path = dir.join("updated_version.txt");
    let raw = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let recorded = raw.trim().trim_start_matches(['v', 'V']);
    let current = current_version.trim().trim_start_matches(['v', 'V']);
    (!recorded.is_empty() && recorded == current).then(|| recorded.to_string())
}

fn take_update_result_in(dir: &Path) -> Result<Option<UpdateResult>> {
    let path = dir.join("update_result.json");
    let raw = match std::fs::read(&path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    std::fs::remove_file(&path)?;
    let raw = raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&raw);
    Ok(Some(
        serde_json::from_slice(raw).context("invalid update result marker")?,
    ))
}

fn clear_update_result_in(dir: &Path) -> Result<()> {
    match std::fs::remove_file(dir.join("update_result.json")) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

pub fn take_post_update_banner() -> Option<String> {
    take_post_update_banner_in(&marker_dir(), CURRENT_VERSION)
}

pub fn take_update_result() -> Result<Option<UpdateResult>> {
    take_update_result_in(&marker_dir())
}

pub fn parse_github_release(json_str: &str) -> Result<ReleaseInfo> {
    let root: Value = serde_json::from_str(json_str).context("invalid GitHub release JSON")?;
    let tag = root
        .get("tag_name")
        .and_then(Value::as_str)
        .context("missing tag_name")?
        .trim()
        .to_string();
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    if parse_semver(&version).is_none() {
        bail!("invalid release version tag: {tag}");
    }
    let (mut setup_url, mut portable_url, mut checksums_url, mut checksums_sig_url) =
        (None, None, None, None);
    if let Some(assets) = root.get("assets").and_then(Value::as_array) {
        for a in assets {
            if let (Some(n), Some(u)) = (
                a.get("name").and_then(Value::as_str),
                a.get("browser_download_url").and_then(Value::as_str),
            ) {
                if n.eq_ignore_ascii_case("sim-display-setup.exe") {
                    setup_url = Some(u.into());
                } else if n.eq_ignore_ascii_case("sim-display-portable-windows-x64.zip") {
                    portable_url = Some(u.into());
                } else if n.eq_ignore_ascii_case("sim-display-checksums.sha256") {
                    checksums_url = Some(u.into());
                } else if n.eq_ignore_ascii_case("sim-display-checksums.sha256.minisig") {
                    checksums_sig_url = Some(u.into());
                }
            }
        }
    }
    Ok(ReleaseInfo {
        version,
        tag,
        setup_url,
        portable_url,
        checksums_url,
        checksums_sig_url,
    })
}

pub fn parse_sha256_for_asset(text: &str, filename: &str) -> Option<String> {
    for line in text.trim_start_matches('\u{feff}').lines() {
        let mut p = line.split_whitespace();
        let (Some(h), Some(n)) = (p.next(), p.next()) else {
            continue;
        };
        let base = Path::new(n.trim_start_matches('*'))
            .file_name()
            .and_then(|x| x.to_str())
            .unwrap_or(n);
        if base.eq_ignore_ascii_case(filename)
            && h.len() == 64
            && h.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Some(h.to_ascii_lowercase());
        }
    }
    None
}

pub fn verify_signed_checksums_version(text: &str, expected_version: &str) -> Result<()> {
    let expected = expected_version.trim().trim_start_matches(['v', 'V']);
    for line in text.trim_start_matches('\u{feff}').lines() {
        let trimmed = line.trim();
        if let Some(ver) = trimmed.strip_prefix("# version:") {
            if ver.trim().trim_start_matches(['v', 'V']) == expected {
                return Ok(());
            }
            bail!(
                "signed checksums version ({}) does not match release ({expected})",
                ver.trim()
            );
        }
    }
    bail!("signed checksums file is missing a version header")
}

/// Verify a Minisign `.minisig` signature (supporting both prehashed `ED` and legacy `Ed` modes).
pub fn verify_minisign(message: &[u8], minisig_text: &str, pubkey_b64: &str) -> Result<()> {
    let pk_raw = BASE64
        .decode(pubkey_b64.trim())
        .context("invalid base64 Minisign public key")?;
    if pk_raw.len() != 42 || &pk_raw[0..2] != b"Ed" {
        bail!("unsupported Minisign public key format");
    }
    let expected_key_id = &pk_raw[2..10];
    let pk_bytes: [u8; 32] = pk_raw[10..42]
        .try_into()
        .map_err(|_| anyhow::anyhow!("bad Ed25519 public key length"))?;
    let verifying_key =
        VerifyingKey::from_bytes(&pk_bytes).context("invalid Ed25519 public key")?;

    let lines: Vec<&str> = minisig_text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .collect();
    if lines.len() < 4 {
        bail!("Minisign signature file has fewer than 4 lines");
    }
    if !lines[0].starts_with("untrusted comment:") {
        bail!("Minisign signature missing untrusted comment header");
    }
    let sig_raw = BASE64
        .decode(lines[1].trim())
        .context("invalid base64 Minisign signature line")?;
    if sig_raw.len() != 74 {
        bail!("unexpected Minisign signature packet length");
    }
    let sig_alg = &sig_raw[0..2];
    let prehashed = match sig_alg {
        b"ED" => true,
        b"Ed" => false,
        _ => bail!("unsupported Minisign signature algorithm"),
    };
    if &sig_raw[2..10] != expected_key_id {
        bail!("Minisign key ID does not match trusted release key");
    }
    let sig_bytes: [u8; 64] = sig_raw[10..74]
        .try_into()
        .map_err(|_| anyhow::anyhow!("bad Ed25519 signature length"))?;
    let signature = Signature::from_bytes(&sig_bytes);

    let trusted_comment = lines[2]
        .strip_prefix("trusted comment: ")
        .context("Minisign signature missing trusted comment")?;
    let global_raw = BASE64
        .decode(lines[3].trim())
        .context("invalid base64 Minisign global signature")?;
    let global_bytes: [u8; 64] = global_raw
        .try_into()
        .map_err(|_| anyhow::anyhow!("bad Minisign global signature length"))?;
    let global_sig = Signature::from_bytes(&global_bytes);

    if prehashed {
        let digest = Blake2b512::digest(message);
        verifying_key
            .verify_strict(digest.as_slice(), &signature)
            .context("Minisign checksum signature verification failed")?;
    } else {
        verifying_key
            .verify_strict(message, &signature)
            .context("Minisign checksum signature verification failed")?;
    }

    let mut global_payload = Vec::with_capacity(64 + trusted_comment.len());
    global_payload.extend_from_slice(&sig_bytes);
    global_payload.extend_from_slice(trusted_comment.as_bytes());
    verifying_key
        .verify_strict(&global_payload, &global_sig)
        .context("Minisign global signature verification failed")?;

    Ok(())
}

#[cfg(windows)]
mod win {
    use super::*;
    use crate::win_acl::SecurityDescriptor;
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    use std::fs::OpenOptions;
    use std::io::{Read, Write};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::MetadataExt;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use std::time::Duration;
    use windows::core::PCWSTR;
    use windows::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateDirectoryW, FILE_ALL_ACCESS, FILE_ATTRIBUTE_REPARSE_POINT,
    };

    use ureq::ResponseExt as _;

    const NO_WIN: u32 = 0x0800_0000;

    fn ensure_https_response(resp: &ureq::http::Response<ureq::Body>) -> Result<()> {
        if let Some(history) = resp.get_redirect_history() {
            for uri in history {
                ensure_https(&uri.to_string())?;
            }
        }
        ensure_https(&resp.get_uri().to_string())
    }

    pub(super) fn ensure_https(url: &str) -> Result<()> {
        let Some(rest) = url.strip_prefix("https://") else {
            bail!("refusing non-HTTPS update URL");
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.is_empty() || authority.contains('@') {
            bail!("invalid update URL authority");
        }
        let host = authority
            .split(':')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let allowed = matches!(
            host.as_str(),
            "api.github.com"
                | "github.com"
                | "objects.githubusercontent.com"
                | "release-assets.githubusercontent.com"
        ) || host.ends_with(".githubusercontent.com");
        if !allowed {
            bail!("refusing update URL for untrusted host '{host}'");
        }
        Ok(())
    }

    fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
        if a.len() != b.len() {
            return false;
        }
        let mut diff = 0u8;
        for (&x, &y) in a.iter().zip(b.iter()) {
            diff |= x ^ y;
        }
        diff == 0
    }

    fn random_hex_suffix() -> Result<String> {
        let mut bytes = [0u8; 8];
        unsafe {
            BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG)
                .ok()
                .context("BCryptGenRandom failed")?;
        }
        let mut out = String::with_capacity(16);
        for b in bytes {
            let _ = write!(out, "{b:02x}");
        }
        Ok(out)
    }

    pub fn is_reparse_point(path: &Path) -> bool {
        match std::fs::symlink_metadata(path) {
            Ok(m) => {
                m.file_type().is_symlink()
                    || (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
            }
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        }
    }

    fn read_capped_string(
        mut resp: ureq::http::Response<ureq::Body>,
        max_bytes: usize,
    ) -> Result<String> {
        let mut reader = resp.body_mut().as_reader().take((max_bytes + 1) as u64);
        let mut buf = Vec::new();
        reader.read_to_end(&mut buf).context("read HTTP response")?;
        if buf.len() > max_bytes {
            bail!("HTTP response exceeded {max_bytes} bytes");
        }
        String::from_utf8(buf).context("invalid UTF-8 in HTTP response")
    }

    pub fn fetch(url: &str) -> Result<String> {
        ensure_https(url)?;
        let resp = ureq::get(url)
            .header("User-Agent", &format!("sim-display/{CURRENT_VERSION}"))
            .header("Accept", "application/vnd.github+json")
            .config()
            .https_only(true)
            .save_redirect_history(true)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .call()
            .with_context(|| format!("HTTPS GET failed for {url}"))?;
        ensure_https_response(&resp)?;
        read_capped_string(resp, MAX_TEXT_RESPONSE_BYTES)
    }

    pub fn fetch_with_etag(
        url: &str,
        etag: Option<&str>,
    ) -> Result<(Option<String>, Option<String>)> {
        ensure_https(url)?;
        let mut req = ureq::get(url)
            .header("User-Agent", &format!("sim-display/{CURRENT_VERSION}"))
            .header("Accept", "application/vnd.github+json")
            .config()
            .https_only(true)
            .save_redirect_history(true)
            .timeout_global(Some(Duration::from_secs(30)))
            .build();
        if let Some(tag) = etag {
            req = req.header("If-None-Match", tag);
        }
        let resp = req
            .call()
            .with_context(|| format!("HTTPS GET failed for {url}"))?;
        ensure_https_response(&resp)?;
        if resp.status().as_u16() == 304 {
            return Ok((None, etag.map(str::to_string)));
        }
        let next_etag = resp
            .headers()
            .get("ETag")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let body = read_capped_string(resp, MAX_TEXT_RESPONSE_BYTES)?;
        Ok((Some(body), next_etag))
    }

    pub fn dl(url: &str, dest: &Path, expected_sha: &str) -> Result<()> {
        ensure_https(url)?;
        let mut resp = ureq::get(url)
            .header("User-Agent", &format!("sim-display/{CURRENT_VERSION}"))
            .config()
            .https_only(true)
            .save_redirect_history(true)
            .timeout_global(Some(Duration::from_secs(120)))
            .build()
            .call()
            .with_context(|| format!("HTTPS download failed for {url}"))?;
        ensure_https_response(&resp)?;
        let mut reader = resp.body_mut().as_reader();
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest)
            .with_context(|| format!("create {}", dest.display()))?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 65536];
        let mut total = 0u64;
        loop {
            let n = reader.read(&mut buf).context("read update stream")?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if total > MAX_ASSET_DOWNLOAD_BYTES {
                drop(file);
                let _ = std::fs::remove_file(dest);
                bail!(
                    "update asset exceeded {} MiB limit",
                    MAX_ASSET_DOWNLOAD_BYTES / (1024 * 1024)
                );
            }
            file.write_all(&buf[..n]).context("write update file")?;
            hasher.update(&buf[..n]);
        }
        file.flush().context("flush update file")?;
        drop(file);

        let digest = hasher.finalize();
        let mut actual_hex = String::with_capacity(64);
        for b in digest {
            let _ = write!(actual_hex, "{b:02x}");
        }
        if !constant_time_eq(
            actual_hex.as_bytes(),
            expected_sha.to_ascii_lowercase().as_bytes(),
        ) {
            let _ = std::fs::remove_file(dest);
            bail!("SHA-256 mismatch for {}", dest.display());
        }
        Ok(())
    }

    pub fn secure_stage_dir(version: &str) -> Result<PathBuf> {
        let clean_ver: String = version
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
            .collect();
        let elevated = crate::sys::is_elevated();
        let base = if elevated {
            std::env::var_os("ProgramData")
                .or_else(|| std::env::var_os("LOCALAPPDATA"))
                .or_else(|| std::env::var_os("APPDATA"))
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
        } else {
            std::env::var_os("LOCALAPPDATA")
                .or_else(|| std::env::var_os("APPDATA"))
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
        };
        if is_reparse_point(&base) {
            bail!(
                "refusing to stage update under reparse point {}",
                base.display()
            );
        }
        // Keep elevated updater staging separate from %ProgramData%\sim-display, which
        // grants BUILTIN\Users read/execute access for the scaling recovery helper.
        let parent = if elevated {
            base.join("sim-display-updates")
        } else {
            base.join("sim-display")
        };
        if is_reparse_point(&parent) {
            bail!(
                "refusing to stage update under reparse point {}",
                parent.display()
            );
        }
        let sd = if elevated {
            SecurityDescriptor::admins_and_system_only(FILE_ALL_ACCESS.0)?
        } else {
            SecurityDescriptor::current_user_only(FILE_ALL_ACCESS.0)?
        };
        let wide_parent: Vec<u16> = parent
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let _ = CreateDirectoryW(
                PCWSTR(wide_parent.as_ptr()),
                Some(sd.as_security_attributes()),
            );
        }
        if is_reparse_point(&parent) {
            bail!("staging parent became a reparse point {}", parent.display());
        }
        if elevated {
            SecurityDescriptor::enforce_admins_and_system_dir(&parent, FILE_ALL_ACCESS.0)?;
        }
        let suffix = random_hex_suffix()?;
        let stage = parent.join(format!(
            "update-{clean_ver}-{}-{suffix}",
            std::process::id()
        ));
        let wide_stage: Vec<u16> = stage
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            CreateDirectoryW(
                PCWSTR(wide_stage.as_ptr()),
                Some(sd.as_security_attributes()),
            )
            .with_context(|| format!("CreateDirectoryW failed for {}", stage.display()))?;
        }
        Ok(stage)
    }

    fn powershell_exe() -> PathBuf {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let p = PathBuf::from(root)
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe");
            if p.is_file() {
                return p;
            }
        }
        PathBuf::from("powershell.exe")
    }

    pub fn run_setup(
        setup: &Path,
        expected_sha: &str,
        stage: &Path,
        reopen_gui: bool,
        version: &str,
    ) -> Result<()> {
        let exe = std::env::current_exe()?;
        let flag = if reopen_gui { "--reopen" } else { "--tray" };
        let ps1 = stage.join("upd-setup.ps1");
        let script = r#"$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$logFile = Join-Path $env:APPDATA 'sim-display\log.txt'
function Log-Msg([string]$msg) {
    try {
        $dir = Split-Path -Parent $logFile
        if (Test-Path -LiteralPath $dir) {
            Add-Content -LiteralPath $logFile -Value ("$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')  updater: $msg")
        }
    } catch {}
}
$targetExe = $env:UPD_EXE
$targetFlag = $env:UPD_FLAG
$stageDir = $env:UPD_STAGE
$updateSuccess = $false
$updateMessage = 'The installer did not complete.'
try {
    $targetPid = 0
    [void][int]::TryParse($env:UPD_PID, [ref]$targetPid)
    $deadline = (Get-Date).AddSeconds(40)
    while ($true) {
        $alive = @(Get-Process -Name 'sim-display-gui','sim-display' -ErrorAction SilentlyContinue)
        if ($targetPid -gt 0) {
            $byPid = Get-Process -Id $targetPid -ErrorAction SilentlyContinue
            if ($byPid) { $alive += $byPid }
        }
        if ($alive.Count -eq 0) { break }
        if ((Get-Date) -ge $deadline) {
            Log-Msg 'Timed out waiting for Sim Display to exit before update.'
            throw 'timeout'
        }
        Start-Sleep -Milliseconds 250
    }
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $env:UPD_FILE).Hash.ToLowerInvariant()
    if ($hash -ne $env:UPD_SHA) {
        Log-Msg "SHA-256 mismatch before install (expected $($env:UPD_SHA), got $hash)"
        throw 'SHA-256 mismatch'
    }
    $setupArgs = @('/SILENT', '/CLOSEAPPLICATIONS', '/NORESTART')
    $proc = Start-Process -FilePath $env:UPD_FILE -ArgumentList $setupArgs -Wait -PassThru
    if ($proc.ExitCode -ne 0) {
        throw "Installer exited with code $($proc.ExitCode)"
    }
    $updateSuccess = $true
    $updateMessage = 'The installer completed successfully.'
} catch {
    $updateMessage = "Install failed: $_"
    Log-Msg $updateMessage
} finally {
    try {
        $resultDir = Split-Path -Parent $env:UPD_RESULT
        New-Item -ItemType Directory -Path $resultDir -Force | Out-Null
        $result = @{
            version = $env:UPD_VERSION
            success = $updateSuccess
            message = $updateMessage
        } | ConvertTo-Json -Compress
        $utf8NoBom = New-Object System.Text.UTF8Encoding -ArgumentList $false
        [System.IO.File]::WriteAllText($env:UPD_RESULT, $result, $utf8NoBom)
    } catch {
        Log-Msg "Could not write update result: $_"
    }
    Remove-Item Env:UPD_* -ErrorAction SilentlyContinue
    try {
        if ($targetExe -and (Test-Path -LiteralPath $targetExe)) {
            Start-Process -FilePath $targetExe -ArgumentList @($targetFlag)
        }
    } catch {
        Log-Msg "Relaunch failed: $_"
    }
    Start-Sleep -Milliseconds 500
    try {
        if ($stageDir -and (Test-Path -LiteralPath $stageDir)) {
            Remove-Item -LiteralPath $stageDir -Recurse -Force -ErrorAction SilentlyContinue
        }
    } catch {}
}
"#;
        std::fs::write(&ps1, script)?;
        Command::new(powershell_exe())
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&ps1)
            .current_dir(std::env::temp_dir())
            .env("UPD_PID", std::process::id().to_string())
            .env("UPD_FILE", setup)
            .env("UPD_SHA", expected_sha)
            .env("UPD_EXE", &exe)
            .env("UPD_FLAG", flag)
            .env("UPD_STAGE", stage)
            .env("UPD_VERSION", version)
            .env("UPD_RESULT", marker_dir().join("update_result.json"))
            .creation_flags(NO_WIN)
            .spawn()
            .context("launch update helper")?;
        Ok(())
    }

    pub fn run_zip(
        zip: &Path,
        expected_sha: &str,
        stage: &Path,
        reopen_gui: bool,
        version: &str,
    ) -> Result<()> {
        let ext = stage.join("ext");
        let backup = stage.join("backup");
        let exe = std::env::current_exe()?;
        let dir = exe.parent().ok_or_else(|| anyhow!("no exe dir"))?;
        let flag = if reopen_gui { "--reopen" } else { "--tray" };
        let ps1 = stage.join("upd-zip.ps1");
        let script = r#"$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$logFile = Join-Path $env:APPDATA 'sim-display\log.txt'
function Log-Msg([string]$msg) {
    try {
        $dir = Split-Path -Parent $logFile
        if (Test-Path -LiteralPath $dir) {
            Add-Content -LiteralPath $logFile -Value ("$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')  updater: $msg")
        }
    } catch {}
}
function Invoke-WithRetry([scriptblock]$action) {
    for ($attempt = 1; $attempt -le 3; $attempt++) {
        try {
            & $action
            return
        } catch {
            if ($attempt -eq 3) { throw }
            Start-Sleep -Milliseconds 500
        }
    }
}
$targetExe = $env:UPD_EXE
$targetFlag = $env:UPD_FLAG
$stageDir = $env:UPD_STAGE
$backupDir = $env:UPD_BACKUP
$rollbackOk = $true
$updateSuccess = $false
$updateMessage = 'The portable update did not complete.'
try {
    $targetPid = 0
    [void][int]::TryParse($env:UPD_PID, [ref]$targetPid)
    $deadline = (Get-Date).AddSeconds(40)
    $forceAfter = (Get-Date).AddSeconds(12)
    while ($true) {
        $alive = @(Get-Process -Name 'sim-display-gui','sim-display' -ErrorAction SilentlyContinue)
        if ($targetPid -gt 0) {
            $byPid = Get-Process -Id $targetPid -ErrorAction SilentlyContinue
            if ($byPid) { $alive += $byPid }
        }
        if ($alive.Count -eq 0) { break }
        if ((Get-Date) -ge $forceAfter) {
            foreach ($p in $alive) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
        }
        if ((Get-Date) -ge $deadline) {
            Log-Msg 'Timed out waiting for Sim Display to exit before portable update.'
            throw 'timeout'
        }
        Start-Sleep -Milliseconds 250
    }
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $env:UPD_FILE).Hash.ToLowerInvariant()
    if ($hash -ne $env:UPD_SHA) {
        Log-Msg "SHA-256 mismatch before portable update (expected $($env:UPD_SHA), got $hash)"
        throw 'SHA-256 mismatch'
    }
    Expand-Archive -Force -LiteralPath $env:UPD_FILE -DestinationPath $env:UPD_EXT
    New-Item -ItemType Directory -Path $env:UPD_BACKUP -Force | Out-Null
    $items = @(Get-ChildItem -LiteralPath $env:UPD_EXT)
    if ($items.Count -eq 0) {
        throw 'Portable update archive was empty.'
    }
    $files = @($items | ForEach-Object { $_.Name })
    try {
        foreach ($f in $files) {
            $src = Join-Path $env:UPD_DEST $f
            if (Test-Path -LiteralPath $src) {
                $dst = Join-Path $env:UPD_BACKUP $f
                Invoke-WithRetry { Move-Item -LiteralPath $src -Destination $dst -Force }
            }
        }
        foreach ($item in $items) {
            $itemPath = $item.FullName
            Invoke-WithRetry { Copy-Item -LiteralPath $itemPath -Destination $env:UPD_DEST -Recurse -Force }
        }
    } catch {
        Log-Msg "Portable update step failed, rolling back: $_"
        for ($i = $files.Count - 1; $i -ge 0; $i--) {
            $f = $files[$i]
            $bak = Join-Path $env:UPD_BACKUP $f
            if (Test-Path -LiteralPath $bak) {
                $dst = Join-Path $env:UPD_DEST $f
                try {
                    if ((Test-Path -LiteralPath $dst) -and (Get-Item -LiteralPath $bak).PSIsContainer) {
                        Invoke-WithRetry { Remove-Item -LiteralPath $dst -Recurse -Force }
                    }
                    Invoke-WithRetry { Move-Item -LiteralPath $bak -Destination $dst -Force }
                } catch {
                    $rollbackOk = $false
                    Log-Msg "Rollback failed for $f (backup kept at $bak): $_"
                }
            }
        }
        throw
    }
    $updateSuccess = $true
    $updateMessage = 'The portable update completed successfully.'
} catch {
    $updateMessage = "Portable update failed: $_"
    Log-Msg $updateMessage
} finally {
    try {
        $resultDir = Split-Path -Parent $env:UPD_RESULT
        New-Item -ItemType Directory -Path $resultDir -Force | Out-Null
        $result = @{
            version = $env:UPD_VERSION
            success = $updateSuccess
            message = $updateMessage
        } | ConvertTo-Json -Compress
        $utf8NoBom = New-Object System.Text.UTF8Encoding -ArgumentList $false
        [System.IO.File]::WriteAllText($env:UPD_RESULT, $result, $utf8NoBom)
    } catch {
        Log-Msg "Could not write update result: $_"
    }
    Remove-Item Env:UPD_* -ErrorAction SilentlyContinue
    try {
        if ($targetExe -and (Test-Path -LiteralPath $targetExe)) {
            Start-Process -FilePath $targetExe -ArgumentList @($targetFlag)
        }
    } catch {
        Log-Msg "Relaunch failed: $_"
    }
    Start-Sleep -Milliseconds 500
    if ($updateSuccess -or $rollbackOk) {
        try {
            if ($stageDir -and (Test-Path -LiteralPath $stageDir)) {
                Remove-Item -LiteralPath $stageDir -Recurse -Force -ErrorAction SilentlyContinue
            }
        } catch {}
    } else {
        Log-Msg "Keeping backup directory after incomplete rollback: $backupDir"
    }
}
"#;
        std::fs::write(&ps1, script)?;
        Command::new(powershell_exe())
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&ps1)
            .current_dir(std::env::temp_dir())
            .env("UPD_PID", std::process::id().to_string())
            .env("UPD_FILE", zip)
            .env("UPD_SHA", expected_sha)
            .env("UPD_EXT", &ext)
            .env("UPD_BACKUP", &backup)
            .env("UPD_DEST", dir)
            .env("UPD_EXE", &exe)
            .env("UPD_FLAG", flag)
            .env("UPD_STAGE", stage)
            .env("UPD_VERSION", version)
            .env("UPD_RESULT", marker_dir().join("update_result.json"))
            .creation_flags(NO_WIN)
            .spawn()
            .context("launch portable update helper")?;
        Ok(())
    }
}

pub fn cleanup_stale_stage_dirs() {
    let current_pid_tag = format!("-{}-", std::process::id());
    let mut roots = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.push(PathBuf::from(local).join("sim-display"));
    }
    if let Some(pd) = std::env::var_os("ProgramData") {
        roots.push(PathBuf::from(&pd).join("sim-display-updates"));
        roots.push(PathBuf::from(pd).join("sim-display"));
    }
    for root in roots {
        #[cfg(windows)]
        if win::is_reparse_point(&root) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            #[cfg(windows)]
            if win::is_reparse_point(&path) {
                continue;
            }
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with("update-") && !name_str.contains(&current_pid_tag) {
                let old_enough = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age > std::time::Duration::from_secs(600));
                if old_enough {
                    let _ = std::fs::remove_dir_all(&path);
                }
            }
        }
    }
}

pub fn check_latest() -> Result<Option<ReleaseInfo>> {
    #[cfg(windows)]
    {
        let cached = LATEST_ETAG_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let etag_ref = cached.as_ref().map(|(e, _)| e.as_str());
        let info = match win::fetch_with_etag(RELEASES_API_URL, etag_ref)? {
            (Some(body), next_etag) => {
                let parsed = parse_github_release(&body)?;
                if let Some(tag) = next_etag {
                    *LATEST_ETAG_CACHE.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some((tag, parsed.clone()));
                }
                parsed
            }
            (None, _) => cached
                .map(|(_, info)| info)
                .ok_or_else(|| anyhow!("HTTP 304 without cached release info"))?,
        };
        Ok(is_newer_version(CURRENT_VERSION, &info.version).then_some(info))
    }
    #[cfg(not(windows))]
    {
        Ok(None)
    }
}

pub fn download_and_install(rel: &ReleaseInfo, reopen_gui: bool) -> Result<()> {
    #[cfg(windows)]
    {
        let sums_url = rel
            .checksums_url
            .as_deref()
            .ok_or_else(|| anyhow!("release {} missing checksums", rel.tag))?;
        let sig_url = rel
            .checksums_sig_url
            .as_deref()
            .ok_or_else(|| anyhow!("release {} missing Minisign signature", rel.tag))?;
        let sums = win::fetch(sums_url)?;
        let sig = win::fetch(sig_url)?;
        verify_minisign(sums.as_bytes(), &sig, MINISIGN_PUBKEY_B64)?;
        verify_signed_checksums_version(&sums, &rel.version)?;

        let stage = win::secure_stage_dir(&rel.version)?;
        let res = (|| -> Result<()> {
            let is_inst = std::env::current_exe()
                .ok()
                .and_then(|p| {
                    p.parent().map(|d| {
                        d.join("unins000.exe").exists()
                            || d.to_string_lossy()
                                .to_ascii_lowercase()
                                .contains(r"programs\sim display")
                    })
                })
                .unwrap_or(false);
            if let Some(u) = rel
                .setup_url
                .as_deref()
                .filter(|_| is_inst || rel.portable_url.is_none())
            {
                let d = stage.join("sim-display-setup.exe");
                let sha = parse_sha256_for_asset(&sums, "sim-display-setup.exe")
                    .ok_or_else(|| anyhow!("missing SHA-256 for setup"))?;
                win::dl(u, &d, &sha)?;
                clear_update_result_in(&marker_dir())?;
                let _ = write_post_update_marker_in(&marker_dir(), &rel.version);
                return win::run_setup(&d, &sha, &stage, reopen_gui, &rel.version);
            }
            if let Some(u) = rel.portable_url.as_deref() {
                let d = stage.join("sim-display-portable-windows-x64.zip");
                let sha = parse_sha256_for_asset(&sums, "sim-display-portable-windows-x64.zip")
                    .ok_or_else(|| anyhow!("missing SHA-256 for zip"))?;
                win::dl(u, &d, &sha)?;
                clear_update_result_in(&marker_dir())?;
                let _ = write_post_update_marker_in(&marker_dir(), &rel.version);
                return win::run_zip(&d, &sha, &stage, reopen_gui, &rel.version);
            }
            bail!("release {} has no Windows assets", rel.tag)
        })();
        if res.is_err() {
            let _ = std::fs::remove_dir_all(&stage);
        }
        res
    }
    #[cfg(not(windows))]
    {
        let _ = (rel, reopen_gui);
        bail!("Windows only")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn sign_test_minisig(sk: &SigningKey, key_id: [u8; 8], msg: &[u8], prehashed: bool) -> String {
        let alg = if prehashed { b"ED" } else { b"Ed" };
        let sig = if prehashed {
            let digest = Blake2b512::digest(msg);
            sk.sign(digest.as_slice())
        } else {
            sk.sign(msg)
        };
        let mut packet = Vec::with_capacity(74);
        packet.extend_from_slice(alg);
        packet.extend_from_slice(&key_id);
        packet.extend_from_slice(&sig.to_bytes());

        let trusted = "timestamp:1700000000\tfile:sim-display-checksums.sha256";
        let mut global_payload = Vec::with_capacity(64 + trusted.len());
        global_payload.extend_from_slice(&sig.to_bytes());
        global_payload.extend_from_slice(trusted.as_bytes());
        let global_sig = sk.sign(&global_payload);

        format!(
            "untrusted comment: signature from minisign secret key\n{}\ntrusted comment: {}\n{}\n",
            BASE64.encode(packet),
            trusted,
            BASE64.encode(global_sig.to_bytes())
        )
    }

    #[test]
    fn updater_parses_semver_and_sha() {
        assert!(is_newer_version("0.4.0", "v0.5.0") && !is_newer_version("0.5.0", "v0.5.0"));
        assert!(parse_semver("99.0.0-&calc").is_none());
        assert!(parse_semver("0.9.2-beta").is_none());
        let sum = "# version: 0.9.2\n0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  dist/sim-display-setup.exe\n";
        assert_eq!(
            parse_sha256_for_asset(sum, "sim-display-setup.exe").as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        verify_signed_checksums_version(sum, "0.9.2").unwrap();
        assert!(verify_signed_checksums_version(sum, "0.9.3").is_err());
    }

    #[test]
    fn minisign_verifies_valid_and_rejects_tampered_checksums() {
        let sk = SigningKey::from_bytes(&[42u8; 32]);
        let key_id = [1, 2, 3, 4, 5, 6, 7, 8];
        let mut pk_packet = Vec::with_capacity(42);
        pk_packet.extend_from_slice(b"Ed");
        pk_packet.extend_from_slice(&key_id);
        pk_packet.extend_from_slice(sk.verifying_key().as_bytes());
        let pub_b64 = BASE64.encode(pk_packet);

        let checksums = b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  sim-display-setup.exe\n";
        for prehashed in [true, false] {
            let minisig = sign_test_minisig(&sk, key_id, checksums, prehashed);
            verify_minisign(checksums, &minisig, &pub_b64).unwrap();
            assert!(verify_minisign(b"tampered", &minisig, &pub_b64).is_err());
            let tampered_comment = minisig.replace("timestamp:1700000000", "timestamp:1700000001");
            assert!(verify_minisign(checksums, &tampered_comment, &pub_b64).is_err());
        }
    }

    #[test]
    fn post_update_banner_marker_consumes_once_on_matching_version() {
        let dir =
            std::env::temp_dir().join(format!("sim-display-marker-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write_post_update_marker_in(&dir, "v0.6.3").unwrap();
        assert_eq!(take_post_update_banner_in(&dir, "0.6.2"), None);
        assert_eq!(take_post_update_banner_in(&dir, "0.6.3"), None);

        write_post_update_marker_in(&dir, "0.6.3").unwrap();
        assert_eq!(
            take_post_update_banner_in(&dir, "0.6.3").as_deref(),
            Some("0.6.3")
        );
        assert_eq!(take_post_update_banner_in(&dir, "0.6.3"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_result_marker_is_consumed_and_reports_failure() {
        let dir = std::env::temp_dir().join(format!(
            "sim-display-update-result-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("update_result.json"),
            r#"{"version":"1.2.0","success":false,"message":"installer failed"}"#,
        )
        .unwrap();
        let result = take_update_result_in(&dir).unwrap().unwrap();
        assert_eq!(result.version, "1.2.0");
        assert!(!result.success);
        assert_eq!(result.message, "installer failed");
        assert!(take_update_result_in(&dir).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_https_pins_github_hosts_and_rejects_untrusted_urls() {
        win::ensure_https("https://api.github.com/repos/AbayDominik/simdisplay/releases/latest")
            .unwrap();
        win::ensure_https(
            "https://github.com/AbayDominik/simdisplay/releases/download/v0.9.6/sim-display-setup.exe",
        )
        .unwrap();
        win::ensure_https(
            "https://objects.githubusercontent.com/github-production-release-asset/1",
        )
        .unwrap();
        assert!(win::ensure_https("http://github.com/AbayDominik/simdisplay").is_err());
        assert!(win::ensure_https("https://evil.example/sim-display-setup.exe").is_err());
        assert!(win::ensure_https("https://github.com.evil.example/a").is_err());
        assert!(win::ensure_https("https://user@github.com/a").is_err());
    }
}
