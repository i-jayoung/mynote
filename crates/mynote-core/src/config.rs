use anyhow::{Context, Result, anyhow};
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

fn def_quick_capture() -> String {
    "alt-q".into()
}
fn def_toggle_window() -> String {
    "alt-e".into()
}
fn def_new_note() -> String {
    "ctrl-n".into()
}
fn def_open_palette() -> String {
    "ctrl-k".into()
}
fn def_cycle_mode() -> String {
    "ctrl-e".into()
}
fn def_toggle_focus() -> String {
    "ctrl-\\".into()
}
fn def_open_settings() -> String {
    "ctrl-,".into()
}
fn def_save_now() -> String {
    "ctrl-s".into()
}
fn def_encrypt_note() -> String {
    "ctrl-shift-s".into()
}
fn def_next_note() -> String {
    "alt-down".into()
}
fn def_prev_note() -> String {
    "alt-up".into()
}
fn def_backup_remote_dir() -> String {
    "MyNoteBackups".into()
}
fn def_s3_region() -> String {
    "auto".into()
}
fn def_git_branch() -> String {
    "main".into()
}
fn def_keep_count() -> usize {
    10
}
fn def_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum BackupProviderKind {
    #[default]
    Local,
    WebDav,
    S3,
    Git,
    Cloud,
}

impl BackupProviderKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "本地目录",
            Self::WebDav => "WebDAV",
            Self::S3 => "S3 对象存储",
            Self::Git => "Git 仓库",
            Self::Cloud => "同步云端",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum BackupInterval {
    #[default]
    Manual,
    Every1Hour,
    Every6Hours,
    Daily,
}

impl BackupInterval {
    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "关闭定时",
            Self::Every1Hour => "每 1 小时",
            Self::Every6Hours => "每 6 小时",
            Self::Daily => "每天一次",
        }
    }

    pub fn interval_ms(self) -> Option<i64> {
        match self {
            Self::Manual => None,
            Self::Every1Hour => Some(3_600_000),
            Self::Every6Hours => Some(6 * 3_600_000),
            Self::Daily => Some(24 * 3_600_000),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum GitHostKind {
    #[default]
    GitHub,
    Gitee,
}

impl GitHostKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::Gitee => "Gitee",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LocalBackupConfig {
    #[serde(default)]
    pub target_dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebDavBackupConfig {
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default = "def_backup_remote_dir")]
    pub remote_dir: String,
}

impl Default for WebDavBackupConfig {
    fn default() -> Self {
        Self {
            endpoint: String::new(),
            username: String::new(),
            password: String::new(),
            remote_dir: def_backup_remote_dir(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct S3BackupConfig {
    #[serde(default)]
    pub endpoint: String,
    #[serde(default = "def_s3_region")]
    pub region: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub access_key_id: String,
    #[serde(default)]
    pub secret_access_key: String,
    #[serde(default = "def_backup_remote_dir")]
    pub prefix: String,
    #[serde(default = "def_true")]
    pub path_style: bool,
}

impl Default for S3BackupConfig {
    fn default() -> Self {
        Self {
            endpoint: String::new(),
            region: def_s3_region(),
            bucket: String::new(),
            access_key_id: String::new(),
            secret_access_key: String::new(),
            prefix: def_backup_remote_dir(),
            path_style: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitBackupConfig {
    #[serde(default)]
    pub host: GitHostKind,
    #[serde(default)]
    pub repo: String,
    #[serde(default = "def_git_branch")]
    pub branch: String,
    #[serde(default)]
    pub token: String,
    #[serde(default = "def_backup_remote_dir")]
    pub remote_dir: String,
}

impl Default for GitBackupConfig {
    fn default() -> Self {
        Self {
            host: GitHostKind::GitHub,
            repo: String::new(),
            branch: def_git_branch(),
            token: String::new(),
            remote_dir: def_backup_remote_dir(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupConfig {
    #[serde(default)]
    pub provider: BackupProviderKind,
    #[serde(default)]
    pub interval: BackupInterval,
    #[serde(default)]
    pub backup_on_close: bool,
    #[serde(default = "def_keep_count")]
    pub keep_count: usize,
    #[serde(default)]
    pub include_trash: bool,
    #[serde(default)]
    pub local: LocalBackupConfig,
    #[serde(default)]
    pub webdav: WebDavBackupConfig,
    #[serde(default)]
    pub s3: S3BackupConfig,
    #[serde(default)]
    pub git: GitBackupConfig,
    #[serde(default)]
    pub last_backup_at: Option<i64>,
    #[serde(default)]
    pub last_backup_status: Option<String>,
    #[serde(default)]
    pub last_backup_fingerprint: Option<String>,
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self {
            provider: BackupProviderKind::Local,
            interval: BackupInterval::Manual,
            backup_on_close: false,
            keep_count: def_keep_count(),
            include_trash: false,
            local: LocalBackupConfig::default(),
            webdav: WebDavBackupConfig::default(),
            s3: S3BackupConfig::default(),
            git: GitBackupConfig::default(),
            last_backup_at: None,
            last_backup_status: None,
            last_backup_fingerprint: None,
        }
    }
}

impl BackupConfig {
    /// Returns true if the currently selected provider has the minimum required fields filled.
    pub fn is_configured(&self) -> bool {
        match self.provider {
            BackupProviderKind::Local => !self.local.target_dir.trim().is_empty(),
            BackupProviderKind::WebDav => {
                !self.webdav.endpoint.trim().is_empty() && !self.webdav.username.trim().is_empty()
            }
            BackupProviderKind::S3 => {
                !self.s3.endpoint.trim().is_empty()
                    && !self.s3.bucket.trim().is_empty()
                    && !self.s3.access_key_id.trim().is_empty()
                    && !self.s3.secret_access_key.trim().is_empty()
            }
            BackupProviderKind::Cloud => true,
            BackupProviderKind::Git => {
                !self.git.repo.trim().is_empty() && !self.git.token.trim().is_empty()
            }
        }
    }
}

/// Customizable keyboard shortcuts (stored in GPUI canonical lowercase `-` format).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutConfig {
    #[serde(default = "def_quick_capture")]
    pub quick_capture: String,
    #[serde(default = "def_toggle_window")]
    pub toggle_window: String,
    #[serde(default = "def_new_note")]
    pub new_note: String,
    #[serde(default = "def_open_palette")]
    pub open_palette: String,
    #[serde(default = "def_cycle_mode")]
    pub cycle_mode: String,
    #[serde(default = "def_toggle_focus")]
    pub toggle_focus: String,
    #[serde(default = "def_open_settings")]
    pub open_settings: String,
    #[serde(default = "def_save_now")]
    pub save_now: String,
    #[serde(default = "def_encrypt_note")]
    pub encrypt_note: String,
    #[serde(default = "def_next_note")]
    pub next_note: String,
    #[serde(default = "def_prev_note")]
    pub prev_note: String,
}

impl Default for ShortcutConfig {
    fn default() -> Self {
        Self {
            quick_capture: def_quick_capture(),
            toggle_window: def_toggle_window(),
            new_note: def_new_note(),
            open_palette: def_open_palette(),
            cycle_mode: def_cycle_mode(),
            toggle_focus: def_toggle_focus(),
            open_settings: def_open_settings(),
            save_now: def_save_now(),
            encrypt_note: def_encrypt_note(),
            next_note: def_next_note(),
            prev_note: def_prev_note(),
        }
    }
}

impl ShortcutConfig {
    /// Normalizes legacy `"Ctrl+Shift+Space"` style entries loaded from older config files.
    pub fn normalize_all(&mut self) {
        let fix = |s: &mut String, fallback: fn() -> String| {
            if let Ok(norm) = normalize_shortcut(s) {
                *s = norm;
            } else {
                *s = fallback();
            }
        };
        fix(&mut self.quick_capture, def_quick_capture);
        fix(&mut self.toggle_window, def_toggle_window);
        fix(&mut self.new_note, def_new_note);
        fix(&mut self.open_palette, def_open_palette);
        fix(&mut self.cycle_mode, def_cycle_mode);
        fix(&mut self.toggle_focus, def_toggle_focus);
        fix(&mut self.open_settings, def_open_settings);
        fix(&mut self.save_now, def_save_now);
        fix(&mut self.encrypt_note, def_encrypt_note);
        fix(&mut self.next_note, def_next_note);
        fix(&mut self.prev_note, def_prev_note);
    }
}

/// Normalizes a user-typed shortcut like `"Ctrl+Shift+Space"` or `"alt down"`
/// into GPUI canonical keybinding syntax (`"ctrl-shift-space"`, `"alt-down"`).
pub fn normalize_shortcut(raw: &str) -> Result<String> {
    let tokens: Vec<String> = raw
        .trim()
        .split(|c: char| c == '+' || c == '-' || c.is_whitespace())
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    if tokens.is_empty() {
        return Err(anyhow!("快捷键不能为空"));
    }

    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut meta = false;
    let mut key: Option<String> = None;

    for tok in tokens {
        match tok.as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" | "option" => alt = true,
            "shift" => shift = true,
            "cmd" | "super" | "win" | "meta" => meta = true,
            other => {
                let mapped = match other {
                    "arrowup" | "↑" => "up".to_string(),
                    "arrowdown" | "↓" => "down".to_string(),
                    "arrowleft" | "←" => "left".to_string(),
                    "arrowright" | "→" => "right".to_string(),
                    "esc" => "escape".to_string(),
                    "return" => "enter".to_string(),
                    "comma" => ",".to_string(),
                    "period" => ".".to_string(),
                    "backslash" => "\\".to_string(),
                    "slash" => "/".to_string(),
                    _ => other.to_string(),
                };
                if key.is_some() {
                    return Err(anyhow!("只能包含一个主键，例如 ctrl-shift-n"));
                }
                key = Some(mapped);
            }
        }
    }

    let main_key = key.ok_or_else(|| anyhow!("缺少主键，例如 ctrl-n 或 alt-up"))?;
    let mut parts = Vec::new();
    if ctrl {
        parts.push("ctrl".to_string());
    }
    if alt {
        parts.push("alt".to_string());
    }
    if shift {
        parts.push("shift".to_string());
    }
    if meta {
        parts.push("cmd".to_string());
    }
    parts.push(main_key);
    Ok(parts.join("-"))
}

/// Formats `"ctrl-shift-space"` -> `"Ctrl Shift Space"` for UI badges.
pub fn format_shortcut_display(canonical: &str) -> String {
    canonical
        .split('-')
        .filter(|s| !s.is_empty())
        .map(|part| match part {
            "ctrl" => "Ctrl".to_string(),
            "alt" => "Alt".to_string(),
            "shift" => "Shift".to_string(),
            "cmd" => "Win".to_string(),
            "space" => "Space".to_string(),
            "up" => "↑".to_string(),
            "down" => "↓".to_string(),
            "left" => "←".to_string(),
            "right" => "→".to_string(),
            "enter" => "Enter".to_string(),
            "escape" => "Esc".to_string(),
            s if s.len() == 1 => s.to_uppercase(),
            s => {
                let mut ch = s.chars();
                match ch.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + ch.as_str(),
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub vault_path: PathBuf,
    #[serde(default)]
    pub api_enabled: bool,
    // Pre-release builds defaulted to true and never recorded user consent.
    #[serde(default)]
    pub api_opt_in: bool,
    pub api_port: u16,
    pub api_token: String,
    #[serde(default)]
    pub shortcuts: ShortcutConfig,
    #[serde(default)]
    pub folder_order: Vec<String>,
    #[serde(default)]
    pub backup: BackupConfig,
    #[serde(default)]
    pub profiles: std::collections::BTreeMap<PathBuf, BackupConfig>,
    #[serde(default = "default_idle")]
    pub lock_minutes: u32,
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub server: String,
    #[serde(default)]
    pub username: String,
    /// Only set while viewing an account's disposable, encrypted desktop cache.
    #[serde(default)]
    pub local_path: Option<PathBuf>,
    #[serde(default)]
    pub account_owner: bool,
    #[serde(default)]
    pub local_order: Vec<String>,
    #[serde(default)]
    pub linked: std::collections::BTreeMap<PathBuf, String>,
    #[serde(default)]
    pub paused: Vec<PathBuf>,
    #[serde(default)]
    pub encrypted_backup: bool,
    #[serde(default)]
    pub replicas: std::collections::BTreeMap<PathBuf, String>,
    #[serde(default)]
    pub secure_paths: Vec<PathBuf>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let default_vault = dirs::document_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("MyNote");
        Self {
            vault_path: default_vault,
            api_enabled: false,
            api_opt_in: false,
            api_port: 7878,
            api_token: generate_token(),
            shortcuts: ShortcutConfig::default(),
            folder_order: Vec::new(),
            backup: BackupConfig::default(),
            profiles: Default::default(),
            lock_minutes: 5,
            secure: false,
            server: String::new(),
            username: String::new(),
            local_path: None,
            account_owner: false,
            local_order: Vec::new(),
            linked: Default::default(),
            paused: vec![],
            encrypted_backup: false,
            replicas: Default::default(),
            secure_paths: vec![],
        }
    }
}

pub fn generate_token() -> String {
    const CHARS: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut rng = rand::thread_rng();
    let s: String = (0..24)
        .map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char)
        .collect();
    format!("mn_{}", s)
}

pub fn config_file_path() -> PathBuf {
    let base = dirs::config_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("mynote").join("config.json")
}

fn default_idle() -> u32 {
    5
}
impl AppConfig {
    fn secrets(&mut self, writing: bool) -> Result<bool> {
        use sha2::{Digest, Sha256};
        static REFS: std::sync::LazyLock<
            std::sync::Mutex<std::collections::HashMap<[u8; 32], String>>,
        > = std::sync::LazyLock::new(Default::default);
        let mut refs = REFS.lock().unwrap();
        let mut changed = false;
        let mut fields = vec![&mut self.api_token];
        for c in self.profiles.values_mut().chain([&mut self.backup]) {
            fields.extend([
                &mut c.webdav.password,
                &mut c.git.token,
                &mut c.s3.access_key_id,
                &mut c.s3.secret_access_key,
            ]);
        }
        for value in fields {
            if value.is_empty() {
                continue;
            }
            if writing {
                let hash: [u8; 32] = Sha256::digest(value.as_bytes()).into();
                let name = if let Some(n) = refs.get(&hash) {
                    n.clone()
                } else {
                    let name = crate::key_manager::id();
                    crate::credentials::store(&name, value.as_bytes())?;
                    refs.insert(hash, name.clone());
                    name
                };
                *value = format!("mynote-credential://{name}");
            } else if let Some(name) = value.strip_prefix("mynote-credential://") {
                let raw = crate::credentials::load(name)?;
                refs.insert(Sha256::digest(&raw).into(), name.to_owned());
                *value = String::from_utf8(raw.to_vec())?;
            } else {
                changed = true;
            }
        }
        Ok(changed)
    }
    fn enforce_api_preference(&mut self) {
        self.api_enabled &= self.api_opt_in;
    }
    pub fn load() -> Result<Self> {
        let path = config_file_path();
        if path.exists() {
            let raw = fs::read_to_string(&path)
                .with_context(|| format!("Failed to read config: {}", path.display()))?;
            let mut cfg: AppConfig = serde_json::from_str(&raw)
                .with_context(|| format!("Failed to parse config: {}", path.display()))?;
            cfg.enforce_api_preference();
            cfg.shortcuts.normalize_all();
            if cfg.secrets(false)? {
                cfg.save()?;
            }
            Ok(cfg)
        } else {
            let cfg = AppConfig::default();
            cfg.save()?;
            Ok(cfg)
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = config_file_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut redacted = self.clone();
        if redacted.secure {
            redacted.folder_order.clear();
        }
        redacted.secrets(true)?;
        let raw = serde_json::to_string_pretty(&redacted)?;
        crate::secure_vault::atomic(&path, raw.as_bytes())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_only_opens_after_explicit_opt_in() {
        let mut c = AppConfig::default();
        assert!(!c.api_enabled);
        c.api_enabled = true;
        let mut old = serde_json::to_value(&c).unwrap();
        old.as_object_mut().unwrap().remove("apiOptIn");
        let mut upgraded: AppConfig = serde_json::from_value(old).unwrap();
        upgraded.enforce_api_preference();
        assert!(!upgraded.api_enabled);
        c.api_opt_in = true;
        c.enforce_api_preference();
        assert!(c.api_enabled);
    }
    #[test]
    fn test_normalize_and_display_shortcuts() {
        assert_eq!(
            normalize_shortcut("Ctrl+Shift+Space").unwrap(),
            "ctrl-shift-space"
        );
        assert_eq!(normalize_shortcut("alt ↑").unwrap(), "alt-up");
        assert_eq!(normalize_shortcut("CTRL + N").unwrap(), "ctrl-n");
        assert_eq!(normalize_shortcut("Ctrl+Shift+S").unwrap(), "ctrl-shift-s");
        assert_eq!(
            format_shortcut_display("ctrl-shift-space"),
            "Ctrl Shift Space"
        );
        assert_eq!(format_shortcut_display("ctrl-shift-s"), "Ctrl Shift S");
        assert_eq!(format_shortcut_display("alt-down"), "Alt ↓");
        assert!(normalize_shortcut("ctrl+shift").is_err());
        assert!(normalize_shortcut("").is_err());

        let defaults = ShortcutConfig::default();
        assert_eq!(defaults.quick_capture, "alt-q");
        assert_eq!(defaults.toggle_window, "alt-e");
        assert_eq!(defaults.encrypt_note, "ctrl-shift-s");
        let parsed: ShortcutConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed.quick_capture, "alt-q");
        assert_eq!(parsed.toggle_window, "alt-e");
        assert_eq!(parsed.encrypt_note, "ctrl-shift-s");
    }
}
