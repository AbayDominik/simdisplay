use crate::display::Profile;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        OnceLock,
    },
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
    /// Isolating monitors or restoring on Alt-Tab always needs a way back.
    pub fn wants_revert(&self) -> bool {
        self.revert_on_exit || self.isolate || self.restore_on_alt_tab
    }
}

/// Automatic "a fullscreen game is running -> switch the other monitors off".
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct FullscreenCfg {
    pub enabled: bool,
    /// The window must stay fullscreen this long before anything happens.
    pub delay_s: u32,
    /// When enabled, only executables in `rules` can trigger fullscreen isolation.
    #[serde(default)]
    pub only_selected: bool,
    /// Legacy selected process names, migrated into `rules` on load.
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
    /// Global emergency hotkey to restore displays (e.g. "Ctrl+Alt+Shift+R"). Empty = disabled.
    #[serde(default)]
    pub restore_hotkey: String,
    #[serde(default = "yes")]
    pub check_updates: bool,
    #[serde(default)]
    pub auto_update: bool,
    #[serde(default = "default_overlay_exclude")]
    pub overlay_exclude: Vec<String>,
    pub fullscreen: FullscreenCfg,
}

fn default_overlay_exclude() -> Vec<String> {
    [
        "gamebar.exe",
        "gamebarftserver.exe",
        "gameoverlayui.exe",
        "nvidia overlay.exe",
        "nvidia share.exe",
        "rtss.exe",
        "rtsshooksloader64.exe",
        "simhubwpf.exe",
        "msiafterburner.exe",
        "discord.exe",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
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
            restore_hotkey: String::new(),
            check_updates: true,
            auto_update: false,
            overlay_exclude: default_overlay_exclude(),
            fullscreen: FullscreenCfg::default(),
        }
    }
}

/// Parse a hotkey specification such as `"Ctrl+Alt+Shift+R"` into `(win32_modifiers, vk_code)`.
/// Requires at least one modifier key plus a non-modifier key.
pub fn parse_hotkey(spec: &str) -> Option<(u32, u32)> {
    const MOD_ALT_BIT: u32 = 0x0001;
    const MOD_CONTROL_BIT: u32 = 0x0002;
    const MOD_SHIFT_BIT: u32 = 0x0004;
    const MOD_WIN_BIT: u32 = 0x0008;
    const MOD_NOREPEAT_BIT: u32 = 0x4000;

    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut mods = 0u32;
    let mut vk: Option<u32> = None;

    for raw_part in trimmed.split('+') {
        let part = raw_part.trim();
        if part.is_empty() {
            return None;
        }
        let lower = part.to_ascii_lowercase();
        match lower.as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL_BIT,
            "alt" => mods |= MOD_ALT_BIT,
            "shift" => mods |= MOD_SHIFT_BIT,
            "win" | "windows" | "super" => mods |= MOD_WIN_BIT,
            _ => {
                if vk.is_some() {
                    return None;
                }
                vk = parse_virtual_key(&lower);
                vk?;
            }
        }
    }

    let key = vk?;
    if mods == 0 {
        return None;
    }
    Some((mods | MOD_NOREPEAT_BIT, key))
}

fn parse_virtual_key(token: &str) -> Option<u32> {
    if token.len() == 1 {
        let b = token.as_bytes()[0];
        if b.is_ascii_alphabetic() {
            return Some(u32::from(b.to_ascii_uppercase()));
        }
        if b.is_ascii_digit() {
            return Some(u32::from(b));
        }
    }
    if let Some(num_str) = token.strip_prefix('f') {
        if let Ok(n) = num_str.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(0x70 + (n - 1));
            }
        }
    }
    match token {
        "backspace" | "bksp" => Some(0x08),
        "tab" => Some(0x09),
        "enter" | "return" => Some(0x0D),
        "pause" => Some(0x13),
        "esc" | "escape" => Some(0x1B),
        "space" => Some(0x20),
        "pageup" | "pgup" => Some(0x21),
        "pagedown" | "pgdn" => Some(0x22),
        "end" => Some(0x23),
        "home" => Some(0x24),
        "insert" | "ins" => Some(0x2D),
        "delete" | "del" => Some(0x2E),
        "scrolllock" => Some(0x91),
        _ => None,
    }
}

pub fn migrate_legacy_fields(config: &mut Config) -> bool {
    if config.fullscreen.include.is_empty() {
        return false;
    }
    let legacy = std::mem::take(&mut config.fullscreen.include);
    for exe in legacy {
        let trimmed = exe.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !config
            .fullscreen
            .rules
            .iter()
            .any(|rule| rule.exe.eq_ignore_ascii_case(trimmed))
        {
            config.fullscreen.rules.push(FullscreenRule {
                exe: trimmed.to_string(),
                enabled: true,
            });
        }
    }
    true
}

pub fn dir() -> Result<PathBuf> {
    static CONFIG_DIR: OnceLock<PathBuf> = OnceLock::new();
    if let Some(cached) = CONFIG_DIR.get() {
        return Ok(cached.clone());
    }
    let d = PathBuf::from(std::env::var("APPDATA").context("APPDATA not set")?).join("sim-display");
    fs::create_dir_all(&d)?;
    let _ = CONFIG_DIR.set(d.clone());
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
    match serde_json::from_str::<Config>(&contents) {
        Ok(mut config) => {
            if migrate_legacy_fields(&mut config) {
                if let Ok(serialized) = serde_json::to_vec_pretty(&config) {
                    let _ = write_atomic(path, &serialized);
                }
            }
            Ok(config)
        }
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
    let mut buf = Vec::with_capacity(4096);
    serde_json::to_writer_pretty(&mut buf, c)?;
    write_atomic(&config_path()?, &buf)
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
        assert!(config.restore_hotkey.is_empty());
        assert!(!config.fullscreen.only_selected);
        assert!(config.fullscreen.include.is_empty());
        assert!(config.fullscreen.rules.is_empty());
        assert!(config.overlay_exclude.iter().any(|e| e == "gamebar.exe"));
    }

    #[test]
    fn saved_alt_tab_delay_is_preserved() {
        let config: Config = serde_json::from_str(r#"{"alt_tab_delay_s":0}"#).unwrap();
        assert_eq!(config.alt_tab_delay_s, 0);
    }

    #[test]
    fn legacy_fullscreen_include_migrates_into_rules() {
        let mut config: Config = serde_json::from_str(
            r#"{"fullscreen":{"only_selected":true,"include":["game.exe"],"rules":[{"exe":"GAME.EXE","enabled":false}]}}"#,
        )
        .unwrap();
        assert!(migrate_legacy_fields(&mut config));
        assert!(config.fullscreen.include.is_empty());
        assert_eq!(config.fullscreen.rules.len(), 1);
        assert!(!config.fullscreen.rules[0].enabled);

        let mut config2: Config =
            serde_json::from_str(r#"{"fullscreen":{"only_selected":true,"include":["new.exe"]}}"#)
                .unwrap();
        assert!(migrate_legacy_fields(&mut config2));
        assert!(config2.fullscreen.include.is_empty());
        assert_eq!(config2.fullscreen.rules.len(), 1);
        assert_eq!(config2.fullscreen.rules[0].exe, "new.exe");
        assert!(config2.fullscreen.rules[0].enabled);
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

    #[test]
    fn rule_wants_revert_includes_alt_tab_restore() {
        let rule = Rule {
            exe: "game.exe".into(),
            profile: String::new(),
            revert_on_exit: false,
            enabled: true,
            window: None,
            launch: None,
            isolate: false,
            keep_monitor: None,
            restore_on_alt_tab: true,
        };
        assert!(rule.wants_revert());
    }

    #[test]
    fn default_hotkey_is_unbound() {
        let c = Config::default();
        assert!(c.restore_hotkey.is_empty() && c.check_updates && !c.auto_update);
    }
    #[test]
    fn hotkey_parser_validates_modifiers_and_keys() {
        assert_eq!(
            parse_hotkey("Ctrl+Alt+Shift+R"),
            Some((0x0002 | 0x0001 | 0x0004 | 0x4000, u32::from(b'R')))
        );
        assert_eq!(parse_hotkey("ctrl + f12"), Some((0x0002 | 0x4000, 0x7B)));
        assert_eq!(parse_hotkey("R"), None);
        assert_eq!(parse_hotkey("Ctrl+Alt"), None);
        assert_eq!(parse_hotkey(""), None);
    }
}
