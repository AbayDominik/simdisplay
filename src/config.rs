use crate::layout::Profile;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, MutexGuard, OnceLock,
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
    String::new()
}

pub fn generate_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let mut out = String::with_capacity(34);
    let _ = write!(
        out,
        "{:08x}-{:016x}-{:08x}",
        std::process::id(),
        nanos as u64,
        seq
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

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedWindow {
    pub hwnd: isize,
    #[serde(default)]
    pub pid: u32,
    #[serde(default)]
    pub class_name: String,
    #[serde(default)]
    pub flags: u32,
    pub show_cmd: u32,
    pub normal_rect: [i32; 4],
    pub min_pos: [i32; 2],
    pub max_pos: [i32; 2],
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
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

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct SurroundRule {
    pub enabled: bool,
    /// Ordered monitor device paths from left to right; empty auto-sorts active monitors left-to-right.
    #[serde(default)]
    pub monitors: Vec<String>,
    /// Per-monitor width in pixels (e.g. 1920 -> 5760 total across 3 displays).
    #[serde(default = "default_surround_width")]
    pub width: u32,
    /// Per-monitor height in pixels (e.g. 1080).
    #[serde(default = "default_surround_height")]
    pub height: u32,
    /// Target refresh rate in Hz (e.g. 240).
    #[serde(default = "default_surround_refresh")]
    pub refresh: u32,
    /// Optional bezel correction in pixels between adjacent displays (0 = none).
    #[serde(default)]
    pub bezel_px: i32,
}

fn default_surround_width() -> u32 {
    1920
}
fn default_surround_height() -> u32 {
    1080
}
fn default_surround_refresh() -> u32 {
    240
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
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
    pub hdr: Option<bool>,
    #[serde(default)]
    pub isolate: bool,
    #[serde(default)]
    pub keep_monitor: Option<String>,
    #[serde(default)]
    pub restore_on_alt_tab: bool,
    #[serde(default)]
    pub surround: Option<SurroundRule>,
}

impl Rule {
    pub fn surround_enabled(&self) -> bool {
        self.surround.as_ref().is_some_and(|s| s.enabled)
    }

    pub fn wants_revert(&self) -> bool {
        self.revert_on_exit || self.isolate || self.restore_on_alt_tab || self.surround_enabled()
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
            .map(|s| (*s).to_string())
            .collect(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstantReplayMode {
    #[default]
    EnableForListed,
    DisableForListed,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstantReplayExitAction {
    TurnOn,
    TurnOff,
    #[default]
    DoNothing,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct InstantReplayCfg {
    pub enabled: bool,
    pub mode: InstantReplayMode,
    pub on_exit: InstantReplayExitAction,
    pub apps: Vec<String>,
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
    #[serde(default)]
    pub instant_replay: InstantReplayCfg,
}

impl Config {
    pub fn normalize(&mut self) -> bool {
        migrate_legacy_fields(self)
    }
}

const LEGACY_DEFAULT_OVERLAY_EXCLUDE: &[&str] = &[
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
];

fn default_overlay_exclude() -> Vec<String> {
    [
        "gamebar.exe",
        "gamebarftserver.exe",
        "gameoverlayui.exe",
        "nvidia overlay.exe",
        "nvidia share.exe",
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
            instant_replay: InstantReplayCfg::default(),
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
    pub windows: Vec<SavedWindow>,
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
        windows: Vec::new(),
    })
}

pub fn write_revert(
    path: &Path,
    pid: u32,
    source: &str,
    profile: Profile,
    windows: Vec<SavedWindow>,
) -> Result<()> {
    let created_unix_s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let rf = RevertFile {
        session_id: generate_id(),
        pid,
        created_unix_s,
        source: source.into(),
        profile,
        windows,
    };
    write_atomic(path, &serde_json::to_vec_pretty(&rf)?)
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

    let (mod_prefix, trailing_key) = if let Some(prefix) = trimmed.strip_suffix("++") {
        (prefix.trim(), Some("+"))
    } else if trimmed.len() >= 7
        && trimmed
            .get(trimmed.len() - 7..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case("numpad+"))
    {
        let before = trimmed[..trimmed.len() - 7].trim_end();
        let prefix = before.strip_suffix('+')?;
        (prefix.trim(), Some("numpad+"))
    } else {
        (trimmed, None)
    };

    if let Some(key_tok) = trailing_key {
        vk = parse_virtual_key(key_tok);
        vk?;
    }

    for raw_part in mod_prefix.split('+') {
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
            b'=' | b'+' => Some(0xBB),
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

fn normalize_opt_string(opt: &mut Option<String>) -> bool {
    match opt {
        Some(val) => {
            let trimmed = val.trim();
            if trimmed.is_empty() {
                *opt = None;
                true
            } else if trimmed.len() != val.len() {
                *val = trimmed.to_string();
                true
            } else {
                false
            }
        }
        None => false,
    }
}

fn normalize_exe_path(opt: &mut Option<String>) -> bool {
    match opt {
        Some(val) => {
            let trimmed = val.trim();
            if trimmed.is_empty() {
                *opt = None;
                true
            } else {
                let normalized = trimmed.replace('/', "\\").to_ascii_lowercase();
                if normalized != *val {
                    *val = normalized;
                    true
                } else {
                    false
                }
            }
        }
        None => false,
    }
}

pub fn migrate_legacy_fields(config: &mut Config) -> bool {
    let mut changed = false;

    if config.schema_version < CURRENT_SCHEMA_VERSION {
        config.schema_version = CURRENT_SCHEMA_VERSION;
        changed = true;
    }

    let clamped_poll = config.poll_ms.clamp(250, 60_000);
    if clamped_poll != config.poll_ms {
        config.poll_ms = clamped_poll;
        changed = true;
    }

    let clamped_timeout = config.launch_timeout_s.clamp(10, 3600);
    if clamped_timeout != config.launch_timeout_s {
        config.launch_timeout_s = clamped_timeout;
        changed = true;
    }

    let clamped_alttab = config.alt_tab_delay_s.min(60);
    if clamped_alttab != config.alt_tab_delay_s {
        config.alt_tab_delay_s = clamped_alttab;
        changed = true;
    }

    let clamped_fs_delay = config.fullscreen.delay_s.clamp(1, 60);
    if clamped_fs_delay != config.fullscreen.delay_s {
        config.fullscreen.delay_s = clamped_fs_delay;
        changed = true;
    }

    let trimmed_hotkey = config.restore_hotkey.trim().to_string();
    if trimmed_hotkey != config.restore_hotkey {
        config.restore_hotkey = trimmed_hotkey;
        changed = true;
    }

    for (key, prof) in &mut config.profiles {
        if prof.name != *key {
            prof.name.clone_from(key);
            changed = true;
        }
    }

    let mut seen_ids = HashSet::new();
    for rule in &mut config.rules {
        let trimmed_id = rule.id.trim().to_string();
        if trimmed_id.is_empty() || !seen_ids.insert(trimmed_id.clone()) {
            let fresh = generate_id();
            seen_ids.insert(fresh.clone());
            rule.id = fresh;
            changed = true;
        } else if trimmed_id != rule.id {
            rule.id = trimmed_id;
            changed = true;
        }

        let trimmed_exe = rule.exe.trim().to_string();
        if trimmed_exe != rule.exe {
            rule.exe = trimmed_exe;
            changed = true;
        }

        let trimmed_profile = rule.profile.trim().to_string();
        if trimmed_profile != rule.profile {
            rule.profile = trimmed_profile;
            changed = true;
        }

        changed |= normalize_exe_path(&mut rule.exe_path);
        changed |= normalize_opt_string(&mut rule.window_title);
        changed |= normalize_opt_string(&mut rule.launch);
        changed |= normalize_opt_string(&mut rule.launch_args);
        changed |= normalize_opt_string(&mut rule.pre_launch);
        changed |= normalize_opt_string(&mut rule.post_exit);
        changed |= normalize_opt_string(&mut rule.keep_monitor);

        if let Some(sr) = &mut rule.surround {
            let clamped_w = sr.width.clamp(640, 7680);
            let clamped_h = sr.height.clamp(480, 4320);
            let clamped_hz = sr.refresh.clamp(24, 1000);
            let clamped_bezel = sr.bezel_px.clamp(0, 500);
            if sr.width != clamped_w
                || sr.height != clamped_h
                || sr.refresh != clamped_hz
                || sr.bezel_px != clamped_bezel
            {
                sr.width = clamped_w;
                sr.height = clamped_h;
                sr.refresh = clamped_hz;
                sr.bezel_px = clamped_bezel;
                changed = true;
            }
            if sr.enabled {
                if rule.restore_on_alt_tab {
                    rule.restore_on_alt_tab = false;
                    changed = true;
                }
                if rule.isolate {
                    rule.isolate = false;
                    changed = true;
                }
                if rule.keep_monitor.is_some() {
                    rule.keep_monitor = None;
                    changed = true;
                }
            }
        }

        if (rule.isolate || rule.restore_on_alt_tab || rule.surround_enabled())
            && !rule.revert_on_exit
        {
            rule.revert_on_exit = true;
            changed = true;
        }
    }

    for rule in &mut config.fullscreen.rules {
        let trimmed_id = rule.id.trim().to_string();
        if trimmed_id.is_empty() || !seen_ids.insert(trimmed_id.clone()) {
            let fresh = generate_id();
            seen_ids.insert(fresh.clone());
            rule.id = fresh;
            changed = true;
        } else if trimmed_id != rule.id {
            rule.id = trimmed_id;
            changed = true;
        }

        let trimmed_exe = rule.exe.trim().to_string();
        if trimmed_exe != rule.exe {
            rule.exe = trimmed_exe;
            changed = true;
        }

        changed |= normalize_exe_path(&mut rule.exe_path);
        changed |= normalize_opt_string(&mut rule.window_title);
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
                let fresh = generate_id();
                seen_ids.insert(fresh.clone());
                config.fullscreen.rules.push(FullscreenRule {
                    id: fresh,
                    exe: trimmed,
                    exe_path: None,
                    window_title: None,
                    enabled: true,
                });
            }
        }
        changed = true;
    }

    if config.overlay_exclude.len() == LEGACY_DEFAULT_OVERLAY_EXCLUDE.len()
        && config
            .overlay_exclude
            .iter()
            .zip(LEGACY_DEFAULT_OVERLAY_EXCLUDE.iter())
            .all(|(entry, legacy)| entry.eq_ignore_ascii_case(legacy))
    {
        config.overlay_exclude = default_overlay_exclude();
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

static CONFIG_DIR: OnceLock<PathBuf> = OnceLock::new();
static CONFIG_SAVE_LOCK: Mutex<()> = Mutex::new(());

pub fn lock_save() -> MutexGuard<'static, ()> {
    CONFIG_SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn dir() -> Result<PathBuf> {
    if let Some(d) = CONFIG_DIR.get() {
        return Ok(d.clone());
    }
    let base = known_roaming_appdata().context("could not resolve roaming AppData directory")?;
    let d = base.join("sim-display");
    fs::create_dir_all(&d)?;
    let _ = CONFIG_DIR.set(d.clone());
    Ok(d)
}
pub fn config_path() -> Result<PathBuf> {
    Ok(dir()?.join("config.json"))
}

pub fn revert_path() -> Result<PathBuf> {
    Ok(dir()?.join("revert.json"))
}

/// Constant-time byte-slice comparison for tokens and checksums.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn log_path() -> Result<PathBuf> {
    Ok(dir()?.join("log.txt"))
}

#[allow(dead_code)]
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
                    None,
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
                None,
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

fn strip_utf8_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)
}

fn parse_and_normalize_with_flag(bytes: &[u8]) -> Result<(Config, bool)> {
    let bytes = strip_utf8_bom(bytes);
    if let Some(version) = future_schema_version(bytes) {
        anyhow::bail!(
            "config schema version {version} is newer than supported version {CURRENT_SCHEMA_VERSION}"
        );
    }
    let mut cfg = serde_json::from_slice::<Config>(bytes)?;
    let changed = cfg.normalize();
    Ok((cfg, changed))
}

pub fn parse_and_normalize(bytes: &[u8]) -> Result<Config> {
    parse_and_normalize_with_flag(bytes).map(|(cfg, _)| cfg)
}

pub fn parse_and_validate_import(bytes: &[u8]) -> Result<Config> {
    let bytes = strip_utf8_bom(bytes);
    let raw: serde_json::Value =
        serde_json::from_slice(bytes).context("invalid JSON configuration file")?;
    let Some(obj) = raw.as_object() else {
        anyhow::bail!("configuration backup must be a JSON object");
    };
    if !obj.contains_key("schema_version")
        && !obj.contains_key("profiles")
        && !obj.contains_key("rules")
    {
        anyhow::bail!(
            "file does not look like a Sim Display configuration (expected schema_version, profiles, or rules)"
        );
    }
    if let Some(version) = obj
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .filter(|&v| v > u64::from(CURRENT_SCHEMA_VERSION))
    {
        anyhow::bail!(
            "config schema version {version} is newer than supported version {CURRENT_SCHEMA_VERSION}"
        );
    }
    let mut cfg: Config = serde_json::from_value(raw)?;
    cfg.normalize();
    Ok(cfg)
}

fn future_schema_version(bytes: &[u8]) -> Option<u64> {
    #[derive(Deserialize)]
    struct SchemaVersionOnly {
        schema_version: Option<u64>,
    }
    serde_json::from_slice::<SchemaVersionOnly>(strip_utf8_bom(bytes))
        .ok()?
        .schema_version
        .filter(|&version| version > u64::from(CURRENT_SCHEMA_VERSION))
}
pub fn load() -> Result<Config> {
    let p = config_path()?;
    let _lock = acquire_config_lock()?;
    let bytes = match fs::read(&p) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(err) => return Err(err).with_context(|| format!("read {}", p.display())),
    };
    if let Some(version) = future_schema_version(&bytes) {
        anyhow::bail!(
            "config schema version {version} is newer than supported version {CURRENT_SCHEMA_VERSION}; the file was left unchanged"
        );
    }
    match parse_and_normalize_with_flag(&bytes) {
        Ok((cfg, changed)) => {
            if changed {
                let _ = serde_json::to_vec_pretty(&cfg).map(|body| write_atomic(&p, &body));
            }
            Ok(cfg)
        }
        Err(parse_err) => {
            let dur = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            let bak = p.with_file_name(format!(
                "config.json.corrupt.{}-{:09}-{}.bak",
                dur.as_secs(),
                dur.subsec_nanos(),
                std::process::id()
            ));
            let _ = fs::rename(&p, &bak);
            Err(parse_err.context(format!(
                "corrupt config moved to {}; using defaults",
                bak.display()
            )))
        }
    }
}

pub fn save(c: &Config) -> Result<()> {
    let p = config_path()?;
    let _lock = acquire_config_lock()?;
    if c.schema_version > CURRENT_SCHEMA_VERSION {
        anyhow::bail!(
            "refusing to save config schema version {} with support for version {}",
            c.schema_version,
            CURRENT_SCHEMA_VERSION
        );
    }
    match fs::read(&p) {
        Ok(existing) => {
            if let Some(version) = future_schema_version(&existing) {
                anyhow::bail!(
                    "refusing to overwrite config schema version {version} with support for version {CURRENT_SCHEMA_VERSION}"
                );
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err).with_context(|| format!("read {}", p.display())),
    }
    let mut normalized = c.clone();
    normalized.normalize();
    let body = serde_json::to_vec_pretty(&normalized)?;
    write_atomic(&p, &body)
}

pub fn timestamp() -> String {
    #[cfg(windows)]
    {
        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    }
    #[cfg(not(windows))]
    {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let days = (secs / 86_400) as i64;
        let rem = secs % 86_400;
        let hour = rem / 3600;
        let min = (rem % 3600) / 60;
        let sec = rem % 60;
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
        format!("{year:04}-{m:02}-{d:02} {hour:02}:{min:02}:{sec:02}Z")
    }
}
pub const fn app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_config_schema_is_rejected_without_normalizing_away_its_version() {
        let newer = format!(r#"{{"schema_version":{}}}"#, CURRENT_SCHEMA_VERSION + 1);
        let err = parse_and_normalize(newer.as_bytes()).unwrap_err();
        assert!(err.to_string().contains("newer than supported version"));
        assert_eq!(
            future_schema_version(newer.as_bytes()),
            Some(u64::from(CURRENT_SCHEMA_VERSION + 1))
        );
    }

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
            poll_ms: 10,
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
            exe: " iracing.exe ".into(),
            exe_path: Some("   ".into()),
            window_title: None,
            profile: "Sim".into(),
            revert_on_exit: false,
            enabled: true,
            window: None,
            launch: None,
            launch_args: None,
            pre_launch: None,
            post_exit: None,
            hdr: None,
            isolate: true,
            keep_monitor: None,
            restore_on_alt_tab: false,
            surround: None,
        });
        cfg.fullscreen.include.push("lmu.exe".into());

        assert!(cfg.normalize());
        assert_eq!(cfg.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(cfg.poll_ms, 250);
        assert_eq!(cfg.profiles["Sim"].name, "Sim");
        assert_eq!(cfg.rules[0].exe, "iracing.exe");
        assert_eq!(cfg.rules[0].exe_path, None);
        assert!(cfg.rules[0].revert_on_exit);
        assert!(!cfg.rules[0].id.is_empty());
        assert!(cfg.fullscreen.include.is_empty());
        assert_eq!(cfg.fullscreen.rules.len(), 1);
        assert_eq!(cfg.fullscreen.rules[0].exe, "lmu.exe");
        assert!(!cfg.fullscreen.rules[0].id.is_empty());
    }

    #[test]
    fn overlay_exclude_defaults_and_legacy_migration() {
        let defaults = default_overlay_exclude();
        for app in [
            "discord.exe",
            "simhubwpf.exe",
            "rtss.exe",
            "rtsshooksloader64.exe",
            "msiafterburner.exe",
        ] {
            assert!(!defaults.iter().any(|entry| entry.eq_ignore_ascii_case(app)));
        }

        let mut legacy_cfg = Config {
            overlay_exclude: LEGACY_DEFAULT_OVERLAY_EXCLUDE
                .iter()
                .map(|s| s.to_string())
                .collect(),
            ..Default::default()
        };
        assert!(legacy_cfg.normalize());
        assert_eq!(legacy_cfg.overlay_exclude, defaults);

        let mut custom_cfg = Config {
            overlay_exclude: vec!["gamebar.exe".into(), "discord.exe".into()],
            ..Default::default()
        };
        assert!(!custom_cfg.normalize());
        assert_eq!(custom_cfg.overlay_exclude, ["gamebar.exe", "discord.exe"]);
    }

    #[test]
    fn revert_bytes_parses_structured_and_legacy_profiles() {
        let profile = Profile {
            name: "desktop".into(),
            ..Default::default()
        };
        let legacy = serde_json::to_vec(&profile).unwrap();
        let parsed_legacy = parse_revert_bytes(&legacy).unwrap();
        assert_eq!(parsed_legacy.source, "legacy");
        assert_eq!(parsed_legacy.profile.name, "desktop");

        let rf = RevertFile {
            session_id: "abc".into(),
            pid: 42,
            created_unix_s: 12345,
            source: "engine".into(),
            profile,
            windows: vec![SavedWindow {
                hwnd: 99,
                pid: 1234,
                class_name: "Notepad".into(),
                flags: 2,
                show_cmd: 1,
                normal_rect: [0, 0, 800, 600],
                min_pos: [-1, -1],
                max_pos: [-1, -1],
            }],
        };
        let modern = serde_json::to_vec(&rf).unwrap();
        let parsed_modern = parse_revert_bytes(&modern).unwrap();
        assert_eq!(parsed_modern.pid, 42);
        assert_eq!(parsed_modern.windows.len(), 1);
        assert_eq!(parsed_modern.windows[0].pid, 1234);
        assert_eq!(parsed_modern.windows[0].class_name, "Notepad");
        assert_eq!(parsed_modern.windows[0].flags, 2);

        // Backward compatibility: older SavedWindow JSON without pid/class_name/flags
        let legacy_win =
            br#"{"hwnd":7,"show_cmd":1,"normal_rect":[0,0,10,10],"min_pos":[0,0],"max_pos":[0,0]}"#;
        let parsed_win: SavedWindow = serde_json::from_slice(legacy_win).unwrap();
        assert_eq!(parsed_win.hwnd, 7);
        assert_eq!(parsed_win.pid, 0);
        assert_eq!(parsed_win.flags, 0);
        assert!(parsed_win.class_name.is_empty());
    }

    #[test]
    fn hotkey_parser_supports_plus_and_numpad_plus() {
        let (_, vk_plus) = parse_hotkey("Ctrl+Alt++").unwrap();
        assert_eq!(vk_plus, 0xBB);
        let (_, vk_np_plus) = parse_hotkey("Ctrl+Alt+Numpad+").unwrap();
        assert_eq!(vk_np_plus, 0x6B);
        assert!(parse_hotkey("Ctrl+Alt+").is_none());
        assert!(parse_hotkey("++").is_none());
        assert!(parse_hotkey("Numpad+").is_none());
    }

    #[test]
    fn non_ascii_hotkey_is_rejected_without_panic() {
        assert!(parse_hotkey("ctrl+őőőő").is_none());
    }

    #[test]
    fn utf8_bom_is_stripped_when_parsing_config() {
        let bom_cfg = b"\xef\xbb\xbf{\"schema_version\":2,\"profiles\":{},\"rules\":[]}";
        assert!(parse_and_normalize(bom_cfg).is_ok());
        let newer = format!(
            "\u{feff}{{\"schema_version\":{}}}",
            CURRENT_SCHEMA_VERSION + 1
        );
        assert_eq!(
            future_schema_version(newer.as_bytes()),
            Some(u64::from(CURRENT_SCHEMA_VERSION + 1))
        );
    }

    #[test]
    fn surround_rule_disables_alt_tab_and_forces_revert() {
        let mut cfg = Config::default();
        cfg.rules.push(Rule {
            exe: "Le Mans Ultimate.exe".into(),
            revert_on_exit: false,
            isolate: true,
            keep_monitor: Some("display-1".into()),
            restore_on_alt_tab: true,
            surround: Some(SurroundRule {
                enabled: true,
                monitors: Vec::new(),
                width: 1920,
                height: 1080,
                refresh: 240,
                bezel_px: 0,
            }),
            ..Default::default()
        });
        assert!(cfg.normalize());
        assert!(!cfg.rules[0].restore_on_alt_tab);
        assert!(!cfg.rules[0].isolate);
        assert!(cfg.rules[0].keep_monitor.is_none());
        assert!(cfg.rules[0].revert_on_exit);
        assert!(cfg.rules[0].surround_enabled());
    }

    #[test]
    fn import_validation_rejects_unrelated_json_and_future_schema() {
        assert!(parse_and_validate_import(b"{}").is_err());
        assert!(parse_and_validate_import(br#"{"foo":1}"#).is_err());
        assert!(parse_and_validate_import(b"[]").is_err());
        assert!(parse_and_validate_import(b"not json").is_err());
        let newer = format!(r#"{{"schema_version":{}}}"#, CURRENT_SCHEMA_VERSION + 1);
        assert!(parse_and_validate_import(newer.as_bytes()).is_err());

        let min_schema = format!(r#"{{"schema_version":{CURRENT_SCHEMA_VERSION}}}"#);
        assert!(parse_and_validate_import(min_schema.as_bytes()).is_ok());
        assert!(parse_and_validate_import(br#"{"profiles":{}}"#).is_ok());
        assert!(parse_and_validate_import(br#"{"rules":[]}"#).is_ok());
    }
}
