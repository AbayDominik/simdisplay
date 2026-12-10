use crate::display::Profile;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use windows::Win32::System::SystemInformation::GetLocalTime;

fn yes() -> bool {
    true
}
fn delay_default() -> u64 {
    3000
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct WindowRule {
    #[serde(default = "yes")]
    pub borderless: bool,
    /// [x, y, width, height]. None = span all monitors.
    #[serde(default)]
    pub rect: Option<[i32; 4]>,
    /// Wait this long after the game becomes active before touching its window.
    #[serde(default = "delay_default")]
    pub delay_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Rule {
    /// Process name, e.g. iRacingSim64DX11.exe
    pub exe: String,
    /// Display profile to apply when the game starts. Empty = don't change the layout.
    #[serde(default)]
    pub profile: String,
    #[serde(default = "yes")]
    pub revert_on_exit: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub window: Option<WindowRule>,
    /// File path, shortcut or URL (steam://rungameid/...) used by the "Launch" button.
    #[serde(default)]
    pub launch: Option<String>,
    /// Switch every monitor off except one while the game runs (no GPU work for them).
    #[serde(default)]
    pub isolate: bool,
    /// Device path of the monitor to keep. None = the primary monitor.
    #[serde(default)]
    pub keep_monitor: Option<String>,
    /// Bring the monitors / layout back when the game loses focus, redo it when focus returns.
    #[serde(default)]
    pub restore_on_alt_tab: bool,
}

impl Rule {
    /// Isolating monitors always needs a way back.
    pub fn wants_revert(&self) -> bool {
        self.revert_on_exit || self.isolate
    }
}

/// Automatic "a fullscreen game is running -> switch the other monitors off".
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct FullscreenCfg {
    pub enabled: bool,
    /// The window must stay fullscreen this long before anything happens.
    pub delay_s: u32,
    pub restore_on_alt_tab: bool,
    /// Device path of the monitor to keep. None = the monitor the game is on.
    pub keep: Option<String>,
    /// Process names that never trigger it (browsers, video players...).
    pub exclude: Vec<String>,
}

impl Default for FullscreenCfg {
    fn default() -> Self {
        FullscreenCfg {
            enabled: false,
            delay_s: 4,
            restore_on_alt_tab: true,
            keep: None,
            exclude: [
                "chrome.exe",
                "msedge.exe",
                "firefox.exe",
                "brave.exe",
                "opera.exe",
                "vivaldi.exe",
                "vlc.exe",
                "mpv.exe",
                "wmplayer.exe",
                "potplayermini64.exe",
                "mstsc.exe",
                "explorer.exe",
                "powerpnt.exe",
                "applicationframehost.exe",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    pub profiles: BTreeMap<String, Profile>,
    pub rules: Vec<Rule>,
    pub watcher_enabled: bool,
    pub poll_ms: u64,
    /// Start with the window hidden in the tray.
    pub start_hidden: bool,
    /// After "Launch", give up and restore the layout if the game never shows up.
    pub launch_timeout_s: u64,
    /// How long focus must stay away from / return to a game before monitors are restored / re-disabled.
    pub alt_tab_delay_s: u32,
    pub fullscreen: FullscreenCfg,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            profiles: BTreeMap::new(),
            rules: vec![],
            watcher_enabled: true,
            poll_ms: 1000,
            start_hidden: false,
            launch_timeout_s: 180,
            alt_tab_delay_s: 2,
            fullscreen: FullscreenCfg::default(),
        }
    }
}

pub fn dir() -> Result<PathBuf> {
    let d = PathBuf::from(std::env::var("APPDATA").context("APPDATA not set")?).join("sim-display");
    fs::create_dir_all(&d)?;
    Ok(d)
}

pub fn config_path() -> Result<PathBuf> {
    Ok(dir()?.join("config.json"))
}

/// The layout we saved right before switching to a game profile.
pub fn revert_path() -> Result<PathBuf> {
    Ok(dir()?.join("revert.json"))
}

pub fn log_path() -> Result<PathBuf> {
    Ok(dir()?.join("log.txt"))
}

pub fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    let file_name = path
        .file_name()
        .context("file path has no name")?
        .to_string_lossy();
    let temp_path = path.with_file_name(format!(
        "{file_name}.{}.{}.tmp",
        std::process::id(),
        NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));

    let result: Result<()> = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, path)?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result.with_context(|| format!("atomically writing {}", path.display()))
}

pub fn load() -> Result<Config> {
    let p = config_path()?;
    if p.exists() {
        return Ok(serde_json::from_str(&fs::read_to_string(p)?)?);
    }
    let mut c = Config::default();
    // import profiles saved by milestone 1
    let old = dir()?.join("profiles.json");
    if old.exists() {
        c.profiles = serde_json::from_str::<BTreeMap<String, Profile>>(&fs::read_to_string(&old)?)
            .with_context(|| format!("reading legacy profiles from {}", old.display()))?;
    }
    Ok(c)
}

pub fn save(c: &Config) -> Result<()> {
    write_atomic(&config_path()?, &serde_json::to_vec_pretty(c)?)
}

pub fn timestamp() -> String {
    let t = unsafe { GetLocalTime() };
    format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_existing_file() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("sim-display-test-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");

        write_atomic(&path, b"old").unwrap();
        write_atomic(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");

        fs::remove_dir_all(dir).unwrap();
    }
}
