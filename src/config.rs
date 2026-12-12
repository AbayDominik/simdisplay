use crate::display::Profile;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        OnceLock,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const CURRENT_SCHEMA_VERSION: u32 = 2;

fn yes() -> bool {
    true
}
fn default_schema_version() -> u32 {
    1
}
fn default_hotkey() -> String {
    "Ctrl+Alt+Shift+R".into()
}

pub fn generate_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let mut out = String::with_capacity(24);
    let _ = write!(
        out,
        "{:08x}-{:016x}",
        std::process::id(),
        (nanos as u64) ^ seq.rotate_left(17)
    );
    out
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
    #[serde(default)]
    pub rect: Option<[i32; 4]>,
    #[serde(default)]
    pub delay_ms: u64,
    #[serde(default)]
    pub enforce_for_s: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Rule {
    #[serde(default)]
    pub id: String,
    pub exe: String,
    #[serde(default)]
    pub exe_path: Option<String>,
    #[serde(default)]
    pub window_title: Option<String>,
    #[serde(default)]
    pub profile: String,
    #[serde(default = "yes")]
    pub revert_on_exit: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub window: Option<WindowRule>,
    #[serde(default)]
    pub launch: Option<String>,
    #[serde(default)]
    pub launch_args: Option<String>,
    #[serde(default)]
    pub pre_launch: Option<String>,
    #[serde(default)]
    pub post_exit: Option<String>,
    #[serde(default)]
    pub audio_device: Option<String>,
    #[serde(default)]
    pub hdr: Option<bool>,
    #[serde(default)]
    pub isolate: bool,
    #[serde(default)]
    pub keep_monitor: Option<String>,
    #[serde(default)]
    pub restore_on_alt_tab: bool,
}

impl Rule {
    pub fn wants_revert(&self) -> bool {
        self.revert_on_exit || self.isolate || self.restore_on_alt_tab
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct FullscreenRule {
    pub id: String,
    pub exe: String,
    pub exe_path: Option<String>,
    pub window_title: Option<String>,
    pub enabled: bool,
}

impl Default for FullscreenRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            exe: String::new(),
            exe_path: None,
            window_title: None,
            enabled: true,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct FullscreenCfg {
    pub enabled: bool,
    pub delay_s: u32,
    #[serde(default)]
    pub only_selected: bool,
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub rules: Vec<FullscreenRule>,
    pub restore_on_alt_tab: bool,
    pub keep: Option<String>,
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
                "steamwebhelper.exe",
                "obs64.exe",
                "teams.exe",
                "ms-teams.exe",
                "zoom.exe",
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
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub language: Language,
    pub profiles: BTreeMap<String, Profile>,
    pub rules: Vec<Rule>,
    pub watcher_enabled: bool,
    pub poll_ms: u64,
    pub start_hidden: bool,
    pub launch_timeout_s: u64,
    pub alt_tab_delay_s: u32,
    #[serde(default = "default_hotkey")]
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
            schema_version: CURRENT_SCHEMA_VERSION,
            language: Language::English,
            profiles: BTreeMap::new(),
            rules: vec![],
            watcher_enabled: true,
            poll_ms: 1000,
            start_hidden: false,
            launch_timeout_s: 180,
            alt_tab_delay_s: 1,
            restore_hotkey: default_hotkey(),
            check_updates: true,
            auto_update: false,
            overlay_exclude: default_overlay_exclude(),
            fullscreen: FullscreenCfg::default(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RevertFile {
    pub session_id: String,
    pub pid: u32,
    pub created_unix_s: u64,
    pub source: String,
    pub profile: Profile,
    #[serde(default)]
    pub previous_audio_device_id: Option<String>,
}

pub fn parse_revert_bytes(bytes: &[u8]) -> Option<RevertFile> {
    if let Ok(rf) = serde_json::from_slice::<RevertFile>(bytes) {
        return Some(rf);
    }
    let profile = serde_json::from_slice::<Profile>(bytes).ok()?;
    Some(RevertFile {
        session_id: String::new(),
        pid: 0,
        created_unix_s: 0,
        source: "legacy".into(),
        profile,
        previous_audio_device_id: None,
    })
}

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
        return match b {
            b';' => Some(0xBA),
            b'=' => Some(0xBB),
            b',' => Some(0xBC),
            b'-' => Some(0xBD),
            b'.' => Some(0xBE),
            b'/' => Some(0xBF),
            b'`' => Some(0xC0),
            b'[' => Some(0xDB),
            b'\\' => Some(0xDC),
            b']' => Some(0xDD),
            b'\'' => Some(0xDE),
            _ => None,
        };
    }
    if let Some(num_str) = token.strip_prefix('f') {
        if let Ok(n) = num_str.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(0x70 + (n - 1));
            }
        }
    }
    if let Some(np) = token.strip_prefix("numpad") {
        if np.len() == 1 && np.as_bytes()[0].is_ascii_digit() {
            return Some(0x60 + u32::from(np.as_bytes()[0] - b'0'));
        }
        return match np {
            "mul" | "multiply" | "*" => Some(0x6A),
            "add" | "plus" | "+" => Some(0x6B),
            "sub" | "subtract" | "-" => Some(0x6D),
            "dec" | "decimal" | "." => Some(0x6E),
            "div" | "divide" | "/" => Some(0x6F),
            _ => None,
        };
    }
    match token {
        "backspace" | "bksp" => Some(0x08),
        "tab" => Some(0x09),
        "enter" | "return" => Some(0x0D),
        "pause" => Some(0x13),
        "capslock" => Some(0x14),
        "esc" | "escape" => Some(0x1B),
        "space" => Some(0x20),
        "pageup" | "pgup" => Some(0x21),
        "pagedown" | "pgdn" => Some(0x22),
        "end" => Some(0x23),
        "home" => Some(0x24),
        "left" | "arrowleft" => Some(0x25),
        "up" | "arrowup" => Some(0x26),
        "right" | "arrowright" => Some(0x27),
        "down" | "arrowdown" => Some(0x28),
        "printscreen" | "prtsc" | "prtscn" => Some(0x2C),
        "insert" | "ins" => Some(0x2D),
        "delete" | "del" => Some(0x2E),
        "numlock" => Some(0x90),
        "scrolllock" => Some(0x91),
        "semicolon" => Some(0xBA),
        "equal" | "equals" => Some(0xBB),
        "comma" => Some(0xBC),
        "minus" => Some(0xBD),
        "period" => Some(0xBE),
        "slash" => Some(0xBF),
        "grave" | "backtick" | "tilde" => Some(0xC0),
        "lbracket" | "leftbracket" => Some(0xDB),
        "backslash" => Some(0xDC),
        "rbracket" | "rightbracket" => Some(0xDD),
        "quote" | "apostrophe" => Some(0xDE),
        _ => None,
    }
}

pub fn migrate_legacy_fields(config: &mut Config) -> bool {
    let mut changed = false;

    if config.schema_version < CURRENT_SCHEMA_VERSION {
        config.schema_version = CURRENT_SCHEMA_VERSION;
        changed = true;
    }

    for (key, prof) in &mut config.profiles {
        if prof.name != *key {
            prof.name = key.clone();
            changed = true;
        }
    }

    for rule in &mut config.rules {
        if rule.id.trim().is_empty() {
            rule.id = generate_id();
            changed = true;
        }
    }

    for rule in &mut config.fullscreen.rules {
        if rule.id.trim().is_empty() {
            rule.id = generate_id();
            changed = true;
        }
    }

    if !config.fullscreen.include.is_empty() {
        for exe in config.fullscreen.include.drain(..) {
            let trimmed = exe.trim().to_string();
            if trimmed.is_empty() {
                continue;
            }
            let already_present = config
                .fullscreen
                .rules
                .iter()
                .any(|r| r.exe.eq_ignore_ascii_case(&trimmed));
            if !already_present {
                config.fullscreen.rules.push(FullscreenRule {
                    id: generate_id(),
                    exe: trimmed,
                    exe_path: None,
                    window_title: None,
                    enabled: true,
                });
            }
        }
        changed = true;
    }

    changed
}

fn known_roaming_appdata() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::Win32::UI::Shell::{
            FOLDERID_RoamingAppData, SHGetKnownFolderPath, KNOWN_FOLDER_FLAG,
        };

        unsafe {
            let ptr =
                SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KNOWN_FOLDER_FLAG(0), None).ok()?;
            let mut len = 0usize;
            while *ptr.0.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr.0, len);
            let path = PathBuf::from(OsString::from_wide(slice));
            CoTaskMemFree(Some(ptr.0 as *const _));
            if !path.as_os_str().is_empty() {
                return Some(path);
            }
        }
    }
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

pub fn dir() -> Result<PathBuf> {
    let base = known_roaming_appdata().context("could not resolve roaming AppData directory")?;
    let d = base.join("sim-display");
    fs::create_dir_all(&d)?;
    Ok(d)
}

pub fn config_path() -> Result<PathBuf> {
    Ok(dir()?.join("config.json"))
}

pub fn revert_path() -> Result<PathBuf> {
    Ok(dir()?.join("revert.json"))
}

pub fn log_path() -> Result<PathBuf> {
    Ok(dir()?.join("log.txt"))
}

struct LockGuard {
    file: File,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::Foundation::HANDLE;
            use windows::Win32::Storage::FileSystem::UnlockFileEx;
            use windows::Win32::System::IO::OVERLAPPED;
            unsafe {
                let mut ov: OVERLAPPED = std::mem::zeroed();
                let _ = UnlockFileEx(
                    HANDLE(self.file.as_raw_handle() as *mut _),
                    0,
                    u32::MAX,
                    u32::MAX,
                    &mut ov,
                );
            }
        }
    }
}

fn acquire_config_lock() -> Result<LockGuard> {
    let lock_path = dir()?.join("config.lock");
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("opening lock {}", lock_path.display()))?;

    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{LockFileEx, LOCKFILE_EXCLUSIVE_LOCK};
        use windows::Win32::System::IO::OVERLAPPED;
        unsafe {
            let mut ov: OVERLAPPED = std::mem::zeroed();
            LockFileEx(
                HANDLE(file.as_raw_handle() as *mut _),
                LOCKFILE_EXCLUSIVE_LOCK,
                0,
                u32::MAX,
                u32::MAX,
                &mut ov,
            )
            .context("LockFileEx(config.lock)")?;
        }
    }

    Ok(LockGuard { file })
}

pub fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("config.json");
    let tmp = path.with_file_name(format!("{file_name}.{}.{seq}.tmp", std::process::id()));
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)
        .with_context(|| format!("creating temp file {}", tmp.display()))?;
    let write_res = (|| -> Result<()> {
        f.write_all(contents)?;
        f.sync_all()?;
        Ok(())
    })();
    drop(f);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }

    let mut last_err = None;
    for attempt in 0..5u32 {
        match fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_err = Some(err);
                thread::sleep(Duration::from_millis(10 * u64::from(attempt + 1)));
            }
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(last_err
        .map(anyhow::Error::from)
        .unwrap_or_else(|| anyhow::anyhow!("atomic rename failed"))
        .context(format!("replacing {}", path.display())))
}

pub fn load() -> Result<Config> {
    let p = config_path()?;
    if !p.exists() {
        return Ok(Config::default());
    }
    let _lock = acquire_config_lock()?;
    let bytes = fs::read(&p).with_context(|| format!("reading {}", p.display()))?;
    let mut cfg: Config =
        serde_json::from_slice(&bytes).with_context(|| format!("parsing {}", p.display()))?;
    if migrate_legacy_fields(&mut cfg) {
        let body = serde_json::to_vec_pretty(&cfg)?;
        let _ = write_atomic(&p, &body);
    }
    Ok(cfg)
}

pub fn save(c: &Config) -> Result<()> {
    let p = config_path()?;
    let _lock = acquire_config_lock()?;
    let mut normalized = c.clone();
    migrate_legacy_fields(&mut normalized);
    let body = serde_json::to_vec_pretty(&normalized)?;
    write_atomic(&p, &body)
}

pub fn timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    // Howard Hinnant civil-from-days algorithm
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02} {hour:02}:{min:02}:{sec:02}")
}

static APP_VERSION: OnceLock<String> = OnceLock::new();

pub fn app_version() -> &'static str {
    APP_VERSION
        .get_or_init(|| env!("CARGO_PKG_VERSION").to_string())
        .as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_parser_supports_modifiers_arrows_and_numpad() {
        let (mods, vk) = parse_hotkey("Ctrl+Alt+Shift+R").unwrap();
        assert_ne!(mods & 0x0002, 0);
        assert_ne!(mods & 0x0001, 0);
        assert_ne!(mods & 0x0004, 0);
        assert_eq!(vk, u32::from(b'R'));

        assert_eq!(parse_hotkey("Win+F12").unwrap().1, 0x7B);
        assert_eq!(parse_hotkey("Ctrl+Up").unwrap().1, 0x26);
        assert_eq!(parse_hotkey("Alt+Numpad5").unwrap().1, 0x65);
        assert!(parse_hotkey("R").is_none());
        assert!(parse_hotkey("Ctrl+Alt").is_none());
    }

    #[test]
    fn migration_assigns_ids_and_normalizes_profile_keys() {
        let mut cfg = Config {
            schema_version: 1,
            ..Default::default()
        };
        cfg.profiles.insert(
            "Sim".into(),
            Profile {
                name: "WrongName".into(),
                ..Default::default()
            },
        );
        cfg.rules.push(Rule {
            id: String::new(),
            exe: "iracing.exe".into(),
            exe_path: None,
            window_title: None,
            profile: "Sim".into(),
            revert_on_exit: true,
            enabled: true,
            window: None,
            launch: None,
            launch_args: None,
            pre_launch: None,
            post_exit: None,
            audio_device: None,
            hdr: None,
            isolate: false,
            keep_monitor: None,
            restore_on_alt_tab: false,
        });
        cfg.fullscreen.include.push("lmu.exe".into());

        assert!(migrate_legacy_fields(&mut cfg));
        assert_eq!(cfg.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(cfg.profiles["Sim"].name, "Sim");
        assert!(!cfg.rules[0].id.is_empty());
        assert!(cfg.fullscreen.include.is_empty());
        assert_eq!(cfg.fullscreen.rules.len(), 1);
        assert_eq!(cfg.fullscreen.rules[0].exe, "lmu.exe");
        assert!(!cfg.fullscreen.rules[0].id.is_empty());
    }
}
