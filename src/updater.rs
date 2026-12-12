#[cfg(windows)]
use anyhow::anyhow;
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/AbayDominik/simdisplay/releases/latest";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    pub setup_url: Option<String>,
    pub portable_url: Option<String>,
    pub checksums_url: Option<String>,
}

pub fn parse_semver(v: &str) -> Option<(u64, u64, u64)> {
    let core = v
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()?;
    let mut p = core.split('.');
    let out = (
        p.next()?.parse().ok()?,
        p.next()?.parse().ok()?,
        p.next().unwrap_or("0").parse().ok()?,
    );
    p.next().is_none().then_some(out)
}

pub fn is_newer_version(cur: &str, cand: &str) -> bool {
    matches!((parse_semver(cur), parse_semver(cand)), (Some(a), Some(b)) if b > a)
}

fn marker_dir() -> PathBuf {
    std::env::var_os("APPDATA")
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

pub fn take_post_update_banner() -> Option<String> {
    take_post_update_banner_in(&marker_dir(), CURRENT_VERSION)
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
    let (mut setup_url, mut portable_url, mut checksums_url) = (None, None, None);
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

#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const NO_WIN: u32 = 0x0800_0000;

    fn esc(s: &str) -> String {
        s.replace('\'', "''")
    }

    fn ps(script: &str) -> Result<String> {
        let o = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                script,
            ])
            .creation_flags(NO_WIN)
            .output()
            .context("PowerShell failed")?;
        if !o.status.success() {
            bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
        }
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    }

    pub fn fetch(url: &str) -> Result<String> {
        ps(&format!(
            "$ProgressPreference='SilentlyContinue';[Net.ServicePointManager]::SecurityProtocol=[Net.SecurityProtocolType]::Tls12;$r=Invoke-WebRequest -UseBasicParsing -Headers @{{'User-Agent'='sim-display/{CURRENT_VERSION}';'Accept'='application/vnd.github+json'}} -Uri '{}';[Console]::OutputEncoding=[System.Text.Encoding]::UTF8;$s=if($r.Content -is [byte[]]){{[System.Text.Encoding]::UTF8.GetString($r.Content)}}else{{$r.Content}};Write-Output $s",
            esc(url)
        ))
    }

    pub fn dl(url: &str, dest: &Path, sha: Option<&str>) -> Result<()> {
        let chk = sha
            .map(|h| {
                format!(
                    "$a=(Get-FileHash -Algorithm SHA256 -Path '{}').Hash.ToLowerInvariant();if($a -ne '{}'){{throw 'SHA-256 mismatch'}};",
                    esc(&dest.to_string_lossy()),
                    esc(h)
                )
            })
            .unwrap_or_default();
        ps(&format!(
            "$ProgressPreference='SilentlyContinue';[Net.ServicePointManager]::SecurityProtocol=[Net.SecurityProtocolType]::Tls12;Invoke-WebRequest -UseBasicParsing -Uri '{}' -OutFile '{}';{chk}",
            esc(url),
            esc(&dest.to_string_lossy())
        ))?;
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
        let stage = base
            .join("sim-display")
            .join(format!("update-{clean_ver}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&stage);
        std::fs::create_dir_all(&stage)?;
        if elevated {
            let status = Command::new("icacls.exe")
                .args([
                    stage.to_string_lossy().as_ref(),
                    "/inheritance:r",
                    "/grant:r",
                    "*S-1-5-32-544:(OI)(CI)F",
                    "*S-1-5-18:(OI)(CI)F",
                ])
                .creation_flags(NO_WIN)
                .status()
                .context("lock down elevated update staging directory")?;
            if !status.success() {
                let _ = std::fs::remove_dir_all(&stage);
                bail!("failed to restrict ACLs on elevated staging directory");
            }
        }
        Ok(stage)
    }

    pub fn run_setup(
        setup: &Path,
        expected_sha: &str,
        stage: &Path,
        reopen_gui: bool,
    ) -> Result<()> {
        let exe = std::env::current_exe()?;
        let flag = if reopen_gui { "--reopen" } else { "--tray" };
        let cmd = stage.join("upd-setup.cmd");
        let setup_ps = esc(&setup.to_string_lossy());
        let sha_ps = esc(expected_sha);
        let script = format!(
            "@echo off\r\n\
             set /a tries=0\r\n\
             :waitloop\r\n\
             tasklist /FI \"IMAGENAME eq sim-display-gui.exe\" 2>NUL | find /I \"sim-display-gui.exe\" >NUL\r\n\
             if errorlevel 1 goto verify\r\n\
             set /a tries+=1\r\n\
             if %tries% GEQ 40 goto cleanup\r\n\
             ping -n 2 127.0.0.1 >NUL\r\n\
             goto waitloop\r\n\
             :verify\r\n\
             powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command \"$h=(Get-FileHash -Algorithm SHA256 -LiteralPath '{setup_ps}').Hash.ToLowerInvariant(); if($h -ne '{sha_ps}'){{ exit 1 }}\"\r\n\
             if errorlevel 1 goto cleanup\r\n\
             \"{setup}\" /SILENT /CLOSEAPPLICATIONS /NORESTART\r\n\
             :cleanup\r\n\
             if exist \"{exe}\" start \"\" \"{exe}\" {flag}\r\n\
             rmdir /S /Q \"{stage}\" >NUL 2>&1\r\n",
            setup_ps = setup_ps,
            sha_ps = sha_ps,
            setup = setup.display(),
            exe = exe.display(),
            flag = flag,
            stage = stage.display(),
        );
        std::fs::write(&cmd, script)?;
        Command::new("cmd.exe")
            .args(["/C", &cmd.to_string_lossy()])
            .creation_flags(NO_WIN)
            .spawn()
            .context("launch update helper")?;
        Ok(())
    }

    pub fn run_zip(zip: &Path, expected_sha: &str, stage: &Path, reopen_gui: bool) -> Result<()> {
        let ext = stage.join("ext");
        let exe = std::env::current_exe()?;
        let dir = exe.parent().ok_or_else(|| anyhow!("no exe dir"))?;
        let flag = if reopen_gui { "--reopen" } else { "--tray" };
        let cmd = stage.join("upd.cmd");
        let zip_ps = esc(&zip.to_string_lossy());
        let ext_ps = esc(&ext.to_string_lossy());
        let sha_ps = esc(expected_sha);
        let script = format!(
            "@echo off\r\n\
             set /a tries=0\r\n\
             :waitloop\r\n\
             tasklist /FI \"IMAGENAME eq sim-display-gui.exe\" 2>NUL | find /I \"sim-display-gui.exe\" >NUL\r\n\
             if errorlevel 1 goto verify\r\n\
             set /a tries+=1\r\n\
             if %tries% GEQ 40 goto cleanup\r\n\
             ping -n 2 127.0.0.1 >NUL\r\n\
             goto waitloop\r\n\
             :verify\r\n\
             powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command \"$ProgressPreference='SilentlyContinue'; $h=(Get-FileHash -Algorithm SHA256 -LiteralPath '{zip_ps}').Hash.ToLowerInvariant(); if($h -ne '{sha_ps}'){{ exit 1 }}; Expand-Archive -Force -LiteralPath '{zip_ps}' -DestinationPath '{ext_ps}'\"\r\n\
             if errorlevel 1 goto cleanup\r\n\
             xcopy /E /Y /I \"{src}\\*\" \"{dst}\" >NUL\r\n\
             :cleanup\r\n\
             if exist \"{exe}\" start \"\" \"{exe}\" {flag}\r\n\
             rmdir /S /Q \"{stage}\" >NUL 2>&1\r\n",
            zip_ps = zip_ps,
            ext_ps = ext_ps,
            sha_ps = sha_ps,
            src = ext.display(),
            dst = dir.display(),
            exe = exe.display(),
            flag = flag,
            stage = stage.display(),
        );
        std::fs::write(&cmd, script)?;
        Command::new("cmd.exe")
            .args(["/C", &cmd.to_string_lossy()])
            .creation_flags(NO_WIN)
            .spawn()
            .context("launch portable update helper")?;
        Ok(())
    }
}

pub fn check_latest() -> Result<Option<ReleaseInfo>> {
    #[cfg(windows)]
    {
        let info = parse_github_release(&win::fetch(RELEASES_API_URL)?)?;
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
        let stage = win::secure_stage_dir(&rel.version)?;
        let sums_url = rel
            .checksums_url
            .as_deref()
            .ok_or_else(|| anyhow!("release {} missing checksums", rel.tag))?;
        let sums = win::fetch(sums_url)?;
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
        if (is_inst || rel.portable_url.is_none()) && rel.setup_url.is_some() {
            let u = rel.setup_url.as_deref().unwrap();
            let d = stage.join("sim-display-setup.exe");
            let sha = parse_sha256_for_asset(&sums, "sim-display-setup.exe")
                .ok_or_else(|| anyhow!("missing SHA-256 for setup"))?;
            win::dl(u, &d, Some(&sha))?;
            let _ = write_post_update_marker_in(&marker_dir(), &rel.version);
            return win::run_setup(&d, &sha, &stage, reopen_gui);
        }
        if let Some(u) = rel.portable_url.as_deref() {
            let d = stage.join("sim-display-portable-windows-x64.zip");
            let sha = parse_sha256_for_asset(&sums, "sim-display-portable-windows-x64.zip")
                .ok_or_else(|| anyhow!("missing SHA-256 for zip"))?;
            win::dl(u, &d, Some(&sha))?;
            let _ = write_post_update_marker_in(&marker_dir(), &rel.version);
            return win::run_zip(&d, &sha, &stage, reopen_gui);
        }
        bail!("release {} has no Windows assets", rel.tag)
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

    #[test]
    fn updater_parses_semver_and_sha() {
        assert!(is_newer_version("0.4.0", "v0.5.0") && !is_newer_version("0.5.0", "v0.5.0"));
        let sum = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  dist/sim-display-setup.exe\n";
        assert_eq!(
            parse_sha256_for_asset(sum, "sim-display-setup.exe").as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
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
}
