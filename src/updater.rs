use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::path::Path;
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
        ps(&format!("$ProgressPreference='SilentlyContinue';[Net.ServicePointManager]::SecurityProtocol=[Net.SecurityProtocolType]::Tls12;$r=Invoke-WebRequest -UseBasicParsing -Headers @{{'User-Agent'='sim-display/{CURRENT_VERSION}';'Accept'='application/vnd.github+json'}} -Uri '{}';[Console]::OutputEncoding=[System.Text.Encoding]::UTF8;$s=if($r.Content -is [byte[]]){{[System.Text.Encoding]::UTF8.GetString($r.Content)}}else{{$r.Content}};Write-Output $s", esc(url)))
    }
    pub fn dl(url: &str, dest: &Path, sha: Option<&str>) -> Result<()> {
        let chk = sha.map(|h| format!("$a=(Get-FileHash -Algorithm SHA256 -Path '{}').Hash.ToLowerInvariant();if($a -ne '{}'){{throw 'SHA-256 mismatch'}};", esc(&dest.to_string_lossy()), esc(h))).unwrap_or_default();
        ps(&format!("$ProgressPreference='SilentlyContinue';[Net.ServicePointManager]::SecurityProtocol=[Net.SecurityProtocolType]::Tls12;Invoke-WebRequest -UseBasicParsing -Uri '{}' -OutFile '{}';{chk}", esc(url), esc(&dest.to_string_lossy())))?;
        Ok(())
    }
    pub fn run_setup(p: &Path) -> Result<()> {
        Command::new(p)
            .args(["/SILENT", "/CLOSEAPPLICATIONS", "/RESTARTAPPLICATIONS"])
            .spawn()
            .context("launch installer")?;
        Ok(())
    }
    pub fn run_zip(zip: &Path, stage: &Path) -> Result<()> {
        let ext = stage.join("ext");
        ps(&format!("$ProgressPreference='SilentlyContinue';Expand-Archive -Force -Path '{}' -DestinationPath '{}'", esc(&zip.to_string_lossy()), esc(&ext.to_string_lossy())))?;
        let exe = std::env::current_exe()?;
        let dir = exe.parent().ok_or_else(|| anyhow!("no exe dir"))?;
        let cmd = stage.join("upd.cmd");
        std::fs::write(&cmd, format!("@echo off\r\nset /a tries=0\r\n:waitloop\r\ntasklist /FI \"IMAGENAME eq sim-display-gui.exe\" 2>NUL | find /I \"sim-display-gui.exe\" >NUL\r\nif not errorlevel 1 (set /a tries+=1 & if %tries% GEQ 30 exit /b 1 & ping -n 2 127.0.0.1 >NUL & goto waitloop) > nul\r\nxcopy /E /Y /I \"{src}\\*\" \"{dst}\" > nul\r\nstart \"\" \"{exe}\"\r\nrmdir /S /Q \"{stage}\" > nul 2>&1\r\n", src=ext.display(), dst=dir.display(), exe=exe.display(), stage=stage.display()))?;
        Command::new("cmd.exe")
            .args(["/C", &cmd.to_string_lossy()])
            .creation_flags(NO_WIN)
            .spawn()?;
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
pub fn download_and_install(rel: &ReleaseInfo) -> Result<()> {
    #[cfg(windows)]
    {
        let stage = std::env::temp_dir().join(format!("sim-display-update-{}", rel.version));
        let _ = std::fs::remove_dir_all(&stage);
        std::fs::create_dir_all(&stage)?;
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
            win::dl(
                u,
                &d,
                Some(
                    &parse_sha256_for_asset(&sums, "sim-display-setup.exe")
                        .ok_or_else(|| anyhow!("missing SHA-256 for setup"))?,
                ),
            )?;
            return win::run_setup(&d);
        }
        if let Some(u) = rel.portable_url.as_deref() {
            let d = stage.join("sim-display-portable-windows-x64.zip");
            win::dl(
                u,
                &d,
                Some(
                    &parse_sha256_for_asset(&sums, "sim-display-portable-windows-x64.zip")
                        .ok_or_else(|| anyhow!("missing SHA-256 for zip"))?,
                ),
            )?;
            return win::run_zip(&d, &stage);
        }
        bail!("release {} has no Windows assets", rel.tag)
    }
    #[cfg(not(windows))]
    {
        let _ = rel;
        bail!("Windows only")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn updater_parses_semver_and_sha() {
        assert!(is_newer_version("0.4.0", "v0.5.0") && !is_newer_version("0.5.0", "v0.5.0"));
        let sum = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  dist/sim-display-setup.exe
";
        assert_eq!(
            parse_sha256_for_asset(sum, "sim-display-setup.exe").as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
    }
}
