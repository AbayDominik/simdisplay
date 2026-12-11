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

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    English,
    Hungarian,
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
    /// Use NVAPI driver-level 5760x1080 Surround when this game launches.
    #[serde(default)]
    pub nvapi_surround: bool,
    /// Cap or target refresh rate in Hz (0 = auto-select highest supported).
    #[serde(default)]
    pub nvapi_max_hz: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct FullscreenRule {
    pub exe: String,
    pub enabled: bool,
}

impl Default for FullscreenRule {
    fn default() -> Self {
        Self {
            exe: String::new(),
            enabled: true,
        }
    }
}

impl Rule {
    /// Isolating monitors always needs a way back.
    pub fn wants_revert(&self) -> bool {
        self.revert_on_exit || self.isolate || self.nvapi_surround
    }
}

/// Automatic "a fullscreen game is running -> switch the other monitors off".
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct FullscreenCfg {
    pub enabled: bool,
    /// The window must stay fullscreen this long before anything happens.
    pub delay_s: u32,
    /// When enabled, only executables in `include` can trigger fullscreen isolation.
    #[serde(default)]
    pub only_selected: bool,
    /// Legacy selected process names, retained for config compatibility.
    #[serde(default)]
    pub include: Vec<String>,
    /// Per-executable fullscreen detection rules.
    #[serde(default)]
    pub rules: Vec<FullscreenRule>,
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
            only_selected: false,
            include: Vec::new(),
            rules: Vec::new(),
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
    #[serde(default)]
    pub language: Language,
    pub profiles: BTreeMap<String, Profile>,
    pub rules: Vec<Rule>,
    pub watcher_enabled: bool,
    pub poll_ms: u64,
    /// Start with the window hidden in the tray.
    pub start_hidden: bool,
    /// After "Launch", give up and restore the layout if the game never shows up.
    pub launch_timeout_s: u64,
    /// Optional grace period after a focus change before restoring or reapplying a layout.
    pub alt_tab_delay_s: u32,
    pub fullscreen: FullscreenCfg,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            language: Language::English,
            profiles: BTreeMap::new(),
            rules: vec![],
            watcher_enabled: true,
            poll_ms: 1000,
            start_hidden: false,
            launch_timeout_s: 180,
            alt_tab_delay_s: 1,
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

fn corrupt_backup_path(path: &Path) -> Result<PathBuf> {
    static NEXT_BACKUP_ID: AtomicU64 = AtomicU64::new(0);

    let file_name = path
        .file_name()
        .context("config path has no file name")?
        .to_string_lossy();
    Ok(path.with_file_name(format!(
        "{file_name}.corrupt.{}.{}.bak",
        std::process::id(),
        NEXT_BACKUP_ID.fetch_add(1, Ordering::Relaxed)
    )))
}

fn load_config_file(path: &Path) -> Result<Config> {
    let contents =
        fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    match serde_json::from_str(&contents) {
        Ok(config) => Ok(config),
        Err(parse_error) => {
            let backup = match corrupt_backup_path(path) {
                Ok(backup) => backup,
                Err(backup_error) => {
                    return Err(parse_error).context(format!(
                        "invalid configuration in {}; could not create a backup path: {backup_error:#}",
                        path.display()
                    ));
                }
            };
            if let Err(backup_error) = write_atomic(&backup, contents.as_bytes()) {
                return Err(parse_error).context(format!(
                    "invalid configuration in {}; preserving it failed: {backup_error:#}",
                    path.display()
                ));
            }
            Err(parse_error).with_context(|| {
                format!(
                    "invalid configuration in {}; original content preserved at {}",
                    path.display(),
                    backup.display()
                )
            })
        }
    }
}

pub fn load() -> Result<Config> {
    let p = config_path()?;
    if p.exists() {
        return load_config_file(&p);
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

    #[test]
    fn invalid_config_is_preserved_before_failing_to_load() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("sim-display-test-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let invalid = b"{ invalid json";
        fs::write(&path, invalid).unwrap();

        let error = load_config_file(&path).unwrap_err();
        assert!(format!("{error:#}").contains("original content preserved at"));
        assert_eq!(fs::read(&path).unwrap(), invalid);

        let backups: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().ends_with(".bak"))
            })
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read(&backups[0]).unwrap(), invalid);

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn config_without_language_keeps_english_default() {
        let config: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(config.language, Language::English);
        assert_eq!(config.alt_tab_delay_s, 1);
        assert!(!config.fullscreen.only_selected);
        assert!(config.fullscreen.include.is_empty());
        assert!(config.fullscreen.rules.is_empty());
    }

    #[test]
    fn saved_alt_tab_delay_is_preserved() {
        let config: Config = serde_json::from_str(r#"{"alt_tab_delay_s":0}"#).unwrap();
        assert_eq!(config.alt_tab_delay_s, 0);
    }

    #[test]
    fn fullscreen_scope_settings_load_and_round_trip() {
        let config: Config =
            serde_json::from_str(r#"{"fullscreen":{"only_selected":true,"include":["game.exe"]}}"#)
                .unwrap();
        assert!(config.fullscreen.only_selected);
        assert_eq!(config.fullscreen.include, ["game.exe"]);

        let serialized = serde_json::to_string(&config).unwrap();
        let loaded: Config = serde_json::from_str(&serialized).unwrap();
        assert!(loaded.fullscreen.only_selected);
        assert_eq!(loaded.fullscreen.include, ["game.exe"]);
        assert!(loaded.fullscreen.rules.is_empty());
    }

    #[test]
    fn fullscreen_game_rules_round_trip_and_default_enabled() {
        let config: Config = serde_json::from_str(
            r#"{"fullscreen":{"only_selected":true,"rules":[{"exe":"game.exe"}]}}"#,
        )
        .unwrap();
        assert!(config.fullscreen.rules[0].enabled);

        let serialized = serde_json::to_string(&config).unwrap();
        let loaded: Config = serde_json::from_str(&serialized).unwrap();
        assert_eq!(loaded.fullscreen.rules[0].exe, "game.exe");
        assert!(loaded.fullscreen.rules[0].enabled);
    }

    #[test]
    fn selected_language_round_trips_through_config() {
        let config = Config {
            language: Language::Hungarian,
            ..Config::default()
        };
        let json = serde_json::to_string(&config).unwrap();
        let loaded: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.language, Language::Hungarian);
    }
}
