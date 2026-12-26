use anyhow::{Context, Result, anyhow};
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

fn def_quick_capture() -> String {
    "ctrl-alt-q".into()
}
fn def_toggle_window() -> String {
    "ctrl-alt-e".into()
}
fn def_desktop_card() -> String {
    "ctrl-alt-w".into()
}
fn def_new_note() -> String {
    "ctrl-alt-n".into()
}
fn def_open_palette() -> String {
    "ctrl-alt-k".into()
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
fn def_lock_app() -> String {
    "ctrl-l".into()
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
    #[serde(default)]
    pub keymap_version: u8,
    #[serde(default = "def_quick_capture")]
    pub quick_capture: String,
    #[serde(default = "def_desktop_card")]
    pub desktop_card: String,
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
    #[serde(default = "def_lock_app")]
    pub lock_app: String,
    #[serde(default = "def_next_note")]
    pub next_note: String,
    #[serde(default = "def_prev_note")]
    pub prev_note: String,
    #[serde(default = "workspace_keys")]
    pub workspace: [String; 18],
}

fn workspace_keys() -> [String; 18] {
    let keys = [
        "ctrl-t",
        "ctrl-w",
        "ctrl-shift-t",
        "ctrl-tab",
        "ctrl-shift-tab",
        "ctrl-shift-h",
        "alt-left",
        "alt-right",
        "ctrl-enter",
        "ctrl-1",
        "ctrl-2",
        "ctrl-3",
        "ctrl-4",
        "ctrl-5",
        "ctrl-6",
        "ctrl-7",
        "ctrl-8",
        "ctrl-9",
    ];
    keys.map(String::from)
}

impl Default for ShortcutConfig {
    fn default() -> Self {
        Self {
            keymap_version: 1,
            quick_capture: def_quick_capture(),
            desktop_card: def_desktop_card(),
            toggle_window: def_toggle_window(),
            new_note: def_new_note(),
            open_palette: def_open_palette(),
            cycle_mode: def_cycle_mode(),
            toggle_focus: def_toggle_focus(),
            open_settings: def_open_settings(),
            save_now: def_save_now(),
            encrypt_note: def_encrypt_note(),
            lock_app: def_lock_app(),
            next_note: def_next_note(),
            prev_note: def_prev_note(),
            workspace: workspace_keys(),
        }
    }
}

impl ShortcutConfig {
    /// Normalizes legacy `"Ctrl+Shift+Space"` style entries loaded from older config files.
    pub fn normalize_all(&mut self) {
        // Serde supplies defaults for missing fields. An explicit empty string
        // means the user cleared the shortcut, including in synced profiles.
        let fix = |s: &mut String, fallback: fn() -> String| {
            if !s.is_empty() {
                *s = normalize_shortcut(s).unwrap_or_else(|_| fallback());
            }
        };
        fix(&mut self.quick_capture, def_quick_capture);
        fix(&mut self.desktop_card, def_desktop_card);
        fix(&mut self.toggle_window, def_toggle_window);
        fix(&mut self.new_note, def_new_note);
        fix(&mut self.open_palette, def_open_palette);
        fix(&mut self.cycle_mode, def_cycle_mode);
        fix(&mut self.toggle_focus, def_toggle_focus);
        fix(&mut self.open_settings, def_open_settings);
        fix(&mut self.save_now, def_save_now);
        fix(&mut self.encrypt_note, def_encrypt_note);
        fix(&mut self.lock_app, def_lock_app);
        fix(&mut self.next_note, def_next_note);
        fix(&mut self.prev_note, def_prev_note);
        for (key, fallback) in self.workspace.iter_mut().zip(workspace_keys()) {
            if !key.is_empty() {
                *key = normalize_shortcut(key).unwrap_or(fallback);
            }
        }
        if self.keymap_version == 0 {
            self.migrate_shortcuts();
            self.keymap_version = 1;
        }
    }

    // Only migrate legacy bindings once. Later choices, including explicit
    // Command/Windows combinations, must survive both reload and cloud sync.
    fn migrate_shortcuts(&mut self) {
        let defaults = Self::default();
        let mut fields: Vec<(&mut String, String, &[&str])> = vec![
            (&mut self.quick_capture, defaults.quick_capture, &["alt-q"]),
            (&mut self.desktop_card, defaults.desktop_card, &["alt-w"]),
            (&mut self.toggle_window, defaults.toggle_window, &["alt-e"]),
            (
                &mut self.new_note,
                defaults.new_note,
                &["ctrl-n", "cmd-n", "ctrl-shift-n"],
            ),
            (
                &mut self.open_palette,
                defaults.open_palette,
                &["ctrl-k", "cmd-k"],
            ),
            (&mut self.cycle_mode, defaults.cycle_mode, &["cmd-e"]),
            (&mut self.toggle_focus, defaults.toggle_focus, &["cmd-\\"]),
            (&mut self.open_settings, defaults.open_settings, &["cmd-,"]),
            (&mut self.save_now, defaults.save_now, &["cmd-s"]),
            (
                &mut self.encrypt_note,
                defaults.encrypt_note,
                &["shift-cmd-s"],
            ),
            (&mut self.prev_note, defaults.prev_note, &[]),
            (&mut self.next_note, defaults.next_note, &[]),
        ];
        let mac_workspace: [&[&str]; 18] = [
            &["cmd-t"],
            &["cmd-w"],
            &["shift-cmd-t"],
            &[],
            &[],
            &["shift-cmd-h"],
            &["cmd-["],
            &["cmd-]"],
            &["cmd-enter"],
            &["cmd-1"],
            &["cmd-2"],
            &["cmd-3"],
            &["cmd-4"],
            &["cmd-5"],
            &["cmd-6"],
            &["cmd-7"],
            &["cmd-8"],
            &["cmd-9"],
        ];
        fields.extend(
            self.workspace
                .iter_mut()
                .zip(defaults.workspace)
                .zip(mac_workspace)
                .map(|((k, d), old)| (k, d, old)),
        );
        let mut taken: std::collections::HashSet<String> =
            fields.iter().map(|(k, _, _)| (**k).clone()).collect();
        // Lock is new. A pre-existing user binding always has priority.
        if taken.contains(&self.lock_app) {
            self.lock_app.clear();
        }
        taken.insert(self.lock_app.clone());
        for (key, default, old) in fields {
            if !old.contains(&key.as_str()) {
                continue;
            }
            if taken.insert(default.clone()) {
                *key = default;
            } else if matches!(default.as_str(), "ctrl-alt-n" | "ctrl-alt-k") {
                // Never promote a legacy editor shortcut to a system-wide binding.
                key.clear();
            }
        }
    }
}

/// Normalizes a user-typed shortcut like `"Ctrl+Shift+Space"`, `"⌘⇧S"`, or `"alt down"`
/// into GPUI canonical keybinding syntax (`"ctrl-shift-space"`, `"shift-cmd-s"` / `"ctrl-alt-q"`, `"alt-down"`).
pub fn normalize_shortcut(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("快捷键不能为空"));
    }

    // Preserve a trailing literal `-` or `+` main key (e.g., `"ctrl--"` or `"cmd++"`).
    let (body, trailing_key): (&str, Option<&str>) = if trimmed == "-" || trimmed == "+" {
        ("", Some(trimmed))
    } else if let Some(prefix) = trimmed.strip_suffix("--") {
        (prefix, Some("-"))
    } else if let Some(prefix) = trimmed.strip_suffix("+-") {
        (prefix, Some("-"))
    } else if let Some(prefix) = trimmed.strip_suffix(" -") {
        (prefix, Some("-"))
    } else if let Some(prefix) = trimmed.strip_suffix("++") {
        (prefix, Some("+"))
    } else if let Some(prefix) = trimmed.strip_suffix("-+") {
        (prefix, Some("+"))
    } else if let Some(prefix) = trimmed.strip_suffix(" +") {
        (prefix, Some("+"))
    } else {
        (trimmed, None)
    };

    let mut tokens: Vec<String> = Vec::new();
    for seg in body.split(|c: char| c == '+' || c == '-' || c.is_whitespace()) {
        let seg = seg.trim();
        if seg.is_empty() {
            continue;
        }
        // Expand compact macOS modifier symbols like `"⌘⇧S"` into individual tokens.
        let mut rest = seg;
        while let Some(ch) = rest.chars().next() {
            if matches!(ch, '⌘' | '⌥' | '⌃' | '⇧') {
                tokens.push(ch.to_string());
                rest = &rest[ch.len_utf8()..];
            } else {
                break;
            }
        }
        if !rest.is_empty() {
            tokens.push(rest.to_lowercase());
        }
    }
    if let Some(tk) = trailing_key {
        tokens.push(tk.to_string());
    }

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
            "ctrl" | "control" | "⌃" => ctrl = true,
            "alt" | "option" | "⌥" => alt = true,
            "shift" | "⇧" => shift = true,
            "cmd" | "command" | "super" | "win" | "meta" | "platform" | "⌘" => meta = true,
            "secondary" => {
                if cfg!(target_os = "macos") {
                    meta = true;
                } else {
                    ctrl = true;
                }
            }
            other => {
                let mapped = match other {
                    "arrowup" | "↑" => "up".to_string(),
                    "arrowdown" | "↓" => "down".to_string(),
                    "arrowleft" | "←" => "left".to_string(),
                    "arrowright" | "→" => "right".to_string(),
                    "esc" => "escape".to_string(),
                    "return" | "↩" => "enter".to_string(),
                    "comma" => ",".to_string(),
                    "period" => ".".to_string(),
                    "backslash" => "\\".to_string(),
                    "slash" => "/".to_string(),
                    "minus" => "-".to_string(),
                    "plus" => "+".to_string(),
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
    if main_key == "tab" && !ctrl && !alt && !meta {
        return Err(anyhow!("Tab 和 Shift+Tab 用于切换输入框和调整缩进"));
    }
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

/// Formats canonical GPUI shortcut syntax for UI badges on the current OS.
/// - Windows/Linux: `"ctrl-shift-s"` -> `"Ctrl Shift S"`, `"cmd-n"` -> `"Win N"`
/// - macOS: `"cmd-shift-s"` -> `"⇧⌘S"`, `"alt-down"` -> `"⌥↓"`, `"ctrl-alt-q"` -> `"⌃⌥Q"`
pub fn format_shortcut_display(canonical: &str) -> String {
    format_shortcut_display_for(canonical, cfg!(target_os = "macos"))
}

/// Formats canonical GPUI shortcut syntax for UI badges on a specific platform (`is_macos`).
pub fn format_shortcut_display_for(canonical: &str, is_macos: bool) -> String {
    let trimmed = canonical.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    // Preserve a trailing literal `-` key (e.g., `"ctrl--"`).
    let (head, literal_dash) = if trimmed == "-" {
        ("", true)
    } else if let Some(prefix) = trimmed.strip_suffix("--") {
        (prefix, true)
    } else {
        (trimmed, false)
    };

    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut cmd = false;
    let mut main_key: Option<String> = None;

    for raw in head.split('-').filter(|s| !s.is_empty()) {
        match raw.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" | "option" => alt = true,
            "shift" => shift = true,
            "cmd" | "command" | "super" | "win" | "meta" | "platform" => cmd = true,
            "secondary" => {
                if is_macos {
                    cmd = true;
                } else {
                    ctrl = true;
                }
            }
            other => main_key = Some(other.to_string()),
        }
    }
    if literal_dash {
        main_key = Some("-".to_string());
    }

    let fmt_key = |k: &str| -> String {
        match k {
            "space" => "Space".to_string(),
            "up" => "↑".to_string(),
            "down" => "↓".to_string(),
            "left" => "←".to_string(),
            "right" => "→".to_string(),
            "enter" => {
                if is_macos {
                    "↩".to_string()
                } else {
                    "Enter".to_string()
                }
            }
            "escape" => "Esc".to_string(),
            "backspace" => {
                if is_macos {
                    "⌫".to_string()
                } else {
                    "Backspace".to_string()
                }
            }
            "tab" => {
                if is_macos {
                    "⇥".to_string()
                } else {
                    "Tab".to_string()
                }
            }
            s if s.chars().count() == 1 => s.to_uppercase(),
            s => {
                let mut ch = s.chars();
                match ch.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + ch.as_str(),
                    None => String::new(),
                }
            }
        }
    };

    if is_macos {
        // Apple HIG standard modifier order: Control (⌃), Option (⌥), Shift (⇧), Command (⌘)
        let mut mods = String::new();
        if ctrl {
            mods.push('⌃');
        }
        if alt {
            mods.push('⌥');
        }
        if shift {
            mods.push('⇧');
        }
        if cmd {
            mods.push('⌘');
        }
        if let Some(k) = main_key {
            let disp = fmt_key(&k);
            if mods.is_empty() {
                disp
            } else if disp.chars().count() > 1 {
                format!("{mods} {disp}")
            } else {
                format!("{mods}{disp}")
            }
        } else {
            mods
        }
    } else {
        let mut parts = Vec::new();
        if ctrl {
            parts.push("Ctrl".to_string());
        }
        if alt {
            parts.push("Alt".to_string());
        }
        if shift {
            parts.push("Shift".to_string());
        }
        if cmd {
            parts.push("Win".to_string());
        }
        if let Some(k) = main_key {
            parts.push(fmt_key(&k));
        }
        parts.join(" ")
    }
}

/// Persisted position and state for a floating desktop note card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopCardState {
    pub note_id: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub dock_y: f32,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub docked: bool,
}

/// Per-space loopback HTTP API configuration (device-local, never synced to cloud).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceApiConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub opt_in: bool,
    pub token: String,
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
    /// Per-space isolated API enablement & Bearer tokens, keyed by `app_lock::scope`.
    #[serde(default)]
    pub space_api: std::collections::BTreeMap<String, SpaceApiConfig>,
    /// Derived only after an authenticated account sync. Never serialize this capability.
    #[serde(skip)]
    pub cloud_writer: String,
    #[serde(default)]
    pub local_desktop: Option<(ShortcutConfig, Vec<DesktopCardState>, u32)>,
    #[serde(default)]
    pub protected_order: String,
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
    #[serde(default)]
    pub desktop_cards: Vec<DesktopCardState>,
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
            space_api: Default::default(),
            cloud_writer: String::new(),
            local_desktop: None,
            protected_order: String::new(),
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
            desktop_cards: Vec::new(),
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
    /// Returns true when the loopback HTTP API (`127.0.0.1:<api_port>`) is enabled
    /// for the currently active space (either local vault or unlocked cloud account).
    pub fn local_api(&self) -> bool {
        self.api_enabled
    }

    /// Saves the active space's API switch & Bearer token and loads the target space's
    /// isolated API configuration. Never reuses a token or opt-in across spaces.
    pub fn switch_api_space(&mut self, from_scope: &str, to_scope: &str) {
        if from_scope == to_scope {
            return;
        }
        self.space_api.insert(
            from_scope.to_owned(),
            SpaceApiConfig {
                enabled: self.api_enabled,
                opt_in: self.api_opt_in,
                token: std::mem::take(&mut self.api_token),
            },
        );
        let next = self
            .space_api
            .remove(to_scope)
            .unwrap_or_else(|| SpaceApiConfig {
                enabled: false,
                opt_in: false,
                token: generate_token(),
            });
        self.api_enabled = next.enabled && next.opt_in;
        self.api_opt_in = next.opt_in;
        self.api_token = if next.token.is_empty() {
            generate_token()
        } else {
            next.token
        };
    }

    pub fn window_path(&self) -> PathBuf {
        if self.local_path.is_some() {
            return self.vault_path.join("window.json");
        }
        config_file_path().with_file_name("window.json")
    }
    fn secrets(&mut self, writing: bool) -> Result<bool> {
        use sha2::{Digest, Sha256};
        static REFS: std::sync::LazyLock<
            std::sync::Mutex<std::collections::HashMap<[u8; 32], String>>,
        > = std::sync::LazyLock::new(Default::default);
        let mut refs = REFS.lock().unwrap_or_else(|e| e.into_inner());
        let mut changed = false;
        let mut fields = vec![&mut self.api_token, &mut self.protected_order];
        for space in self.space_api.values_mut() {
            fields.push(&mut space.token);
        }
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
    fn enforce_api_preference(&mut self) -> bool {
        self.api_enabled &= self.api_opt_in;
        for entry in self.space_api.values_mut() {
            entry.enabled &= entry.opt_in;
        }
        // Upgrading while logged into a cloud account from a pre-isolation config:
        // move the legacy local API switch/token back to the "local" slot and
        // initialize this cloud space disabled with its own fresh token.
        if self.local_path.is_some() && !self.space_api.contains_key("local") {
            self.space_api.insert(
                "local".into(),
                SpaceApiConfig {
                    enabled: self.api_enabled,
                    opt_in: self.api_opt_in,
                    token: std::mem::take(&mut self.api_token),
                },
            );
            self.api_enabled = false;
            self.api_opt_in = false;
            self.api_token = generate_token();
            return true;
        }
        false
    }
    pub fn load() -> Result<Self> {
        let path = config_file_path();
        if path.exists() {
            let raw = fs::read_to_string(&path)
                .with_context(|| format!("Failed to read config: {}", path.display()))?;
            let mut cfg: AppConfig = serde_json::from_str(&raw)
                .with_context(|| format!("Failed to parse config: {}", path.display()))?;
            let mut migrated = cfg.secrets(false)?;
            migrated |= cfg.enforce_api_preference();
            cfg.shortcuts.normalize_all();
            if let Some((shortcuts, _, _)) = &mut cfg.local_desktop {
                shortcuts.normalize_all();
            }
            if !cfg.protected_order.is_empty() {
                (cfg.folder_order, cfg.local_order) = serde_json::from_str(&cfg.protected_order)?;
                cfg.protected_order.clear();
            }
            if migrated {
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
        self.save_to(&config_file_path())
    }

    pub fn save_to(&self, path: &std::path::Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut redacted = self.clone();
        if redacted.secure
            && (!redacted.folder_order.is_empty() || !redacted.local_order.is_empty())
        {
            redacted.protected_order =
                serde_json::to_string(&(&redacted.folder_order, &redacted.local_order))?;
            redacted.folder_order.clear();
            redacted.local_order.clear();
        }
        redacted.secrets(true)?;
        let raw = serde_json::to_string_pretty(&redacted)?;
        crate::secure_vault::atomic(path, raw.as_bytes())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obsolete_selection_binding_is_ignored_without_changing_other_shortcuts() {
        let mut keys: ShortcutConfig = serde_json::from_value(serde_json::json!({
            "captureSelection": "Ctrl+Alt+S",
            "toggleWindow": "Ctrl+Alt+S",
            "quickCapture": "Ctrl+Alt+M"
        }))
        .unwrap();
        keys.normalize_all();
        assert_eq!(keys.toggle_window, "ctrl-alt-s");
        assert_eq!(keys.quick_capture, "ctrl-alt-m");
        assert!(
            serde_json::to_value(keys)
                .unwrap()
                .get("captureSelection")
                .is_none()
        );
    }

    #[test]
    fn old_shortcuts_gain_workspace_bindings_without_replacing_custom_keys() {
        let mut shortcuts: ShortcutConfig =
            serde_json::from_value(serde_json::json!({"newNote":"Ctrl+Alt+M"})).unwrap();
        shortcuts.normalize_all();
        assert_eq!(shortcuts.new_note, "ctrl-alt-m");
        assert_eq!(shortcuts.workspace, workspace_keys());
        assert_eq!(
            shortcuts
                .workspace
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            18
        );
    }

    #[test]
    fn tab_navigation_cannot_be_overridden_by_shortcuts() {
        assert!(normalize_shortcut("Tab").is_err());
        assert!(normalize_shortcut("Shift+Tab").is_err());
        assert_eq!(normalize_shortcut("Ctrl+Tab").unwrap(), "ctrl-tab");
        let mut keys = ShortcutConfig {
            new_note: "tab".into(),
            quick_capture: "shift-tab".into(),
            ..Default::default()
        };
        keys.normalize_all();
        assert_eq!(keys.new_note, def_new_note());
        assert_eq!(keys.quick_capture, def_quick_capture());
    }

    #[test]
    fn obsolete_typing_switch_is_ignored() {
        let mut legacy = serde_json::to_value(AppConfig::default()).unwrap();
        legacy["typingMotion"] = false.into();
        let config: AppConfig = serde_json::from_value(legacy).unwrap();
        assert!(
            serde_json::to_value(config)
                .unwrap()
                .get("typingMotion")
                .is_none()
        );
    }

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
    fn api_settings_and_tokens_are_isolated_per_space_and_upgrade_safely() {
        let mut cfg = AppConfig {
            api_enabled: true,
            api_opt_in: true,
            ..Default::default()
        };
        let local_token = cfg.api_token.clone();

        // Simulate upgrading while already logged into a cloud account from a pre-isolation build.
        cfg.local_path = Some(cfg.vault_path.clone());
        cfg.server = "https://mynote.demoo.org".into();
        cfg.username = "alice".into();
        assert!(cfg.enforce_api_preference());
        assert!(!cfg.local_api());
        assert_ne!(cfg.api_token, local_token);
        assert_eq!(cfg.space_api["local"].token, local_token);
        assert!(cfg.space_api["local"].enabled);

        // Enable API in Alice's cloud space with her own isolated token.
        let alice_scope = crate::app_lock::scope(&cfg);
        cfg.api_enabled = true;
        cfg.api_opt_in = true;
        let alice_token = cfg.api_token.clone();

        // Switching back to local restores local token & switch, preserving Alice's settings.
        cfg.local_path = None;
        cfg.username.clear();
        cfg.switch_api_space(&alice_scope, "local");
        assert!(cfg.local_api());
        assert_eq!(cfg.api_token, local_token);

        // Switching to Bob's cloud space starts disabled with a brand-new token.
        cfg.local_path = Some(cfg.vault_path.clone());
        cfg.username = "bob".into();
        let bob_scope = crate::app_lock::scope(&cfg);
        cfg.switch_api_space("local", &bob_scope);
        assert!(!cfg.local_api());
        assert_ne!(cfg.api_token, local_token);
        assert_ne!(cfg.api_token, alice_token);

        // Switching back to Alice restores Alice's own API state & token.
        cfg.username = "alice".into();
        cfg.switch_api_space(&bob_scope, &alice_scope);
        assert!(cfg.local_api());
        assert_eq!(cfg.api_token, alice_token);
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
        assert_eq!(normalize_shortcut("⌘⇧S").unwrap(), "shift-cmd-s");
        assert_eq!(normalize_shortcut("ctrl--").unwrap(), "ctrl--");
        assert_eq!(normalize_shortcut("cmd++").unwrap(), "cmd-+");
        assert_eq!(
            format_shortcut_display_for("ctrl-shift-space", false),
            "Ctrl Shift Space"
        );
        assert_eq!(
            format_shortcut_display_for("ctrl-shift-s", false),
            "Ctrl Shift S"
        );
        assert_eq!(format_shortcut_display_for("alt-down", false), "Alt ↓");
        assert_eq!(format_shortcut_display_for("cmd-k", true), "⌘K");
        assert_eq!(format_shortcut_display_for("shift-cmd-s", true), "⇧⌘S");
        assert_eq!(format_shortcut_display_for("ctrl-alt-q", true), "⌃⌥Q");
        assert_eq!(format_shortcut_display_for("alt-down", true), "⌥↓");
        assert_eq!(
            format_shortcut_display_for("cmd-shift-space", true),
            "⇧⌘ Space"
        );
        assert_eq!(format_shortcut_display_for("cmd-enter", true), "⌘↩");
        assert_eq!(format_shortcut_display_for("ctrl--", false), "Ctrl -");
        assert!(normalize_shortcut("ctrl+shift").is_err());
        assert!(normalize_shortcut("").is_err());

        let defaults = ShortcutConfig::default();
        assert_eq!(defaults.quick_capture, "ctrl-alt-q");
        assert_eq!(defaults.toggle_window, "ctrl-alt-e");
        assert_eq!(defaults.encrypt_note, "ctrl-shift-s");
        let mut parsed: ShortcutConfig = serde_json::from_str("{}").unwrap();
        parsed.normalize_all();
        assert_eq!(parsed, defaults);
    }

    #[test]
    fn cleared_shortcuts_survive_migration_and_reload() {
        let mut keys: ShortcutConfig = serde_json::from_value(serde_json::json!({
            "newNote": "", "openPalette": "", "cycleMode": "", "lockApp": ""
        }))
        .unwrap();
        keys.workspace[0].clear();
        keys.normalize_all();
        let mut saved: ShortcutConfig =
            serde_json::from_slice(&serde_json::to_vec(&keys).unwrap()).unwrap();
        saved.normalize_all();
        for spec in [
            &saved.new_note,
            &saved.open_palette,
            &saved.cycle_mode,
            &saved.lock_app,
            &saved.workspace[0],
        ] {
            assert!(spec.is_empty());
        }
        assert_eq!(saved.quick_capture, def_quick_capture());
    }

    #[test]
    fn migration_preserves_custom_keys_and_does_not_claim_editor_shortcuts() {
        let mut keys: ShortcutConfig = serde_json::from_value(serde_json::json!({
            "newNote": "ctrl-n", "saveNow": "ctrl-alt-n", "cycleMode":"cmd-j",
            "openPalette": "cmd-k", "encryptNote": "ctrl-alt-k", "prevNote": "ctrl-l"
        }))
        .unwrap();
        keys.workspace[0] = "cmd-y".into();
        keys.workspace[1] = "cmd-w".into();
        keys.normalize_all();
        assert!(
            keys.new_note.is_empty() && keys.open_palette.is_empty() && keys.lock_app.is_empty()
        );
        assert_eq!(keys.prev_note, "ctrl-l");
        assert_eq!(keys.workspace[0], "cmd-y");
        assert_eq!(keys.workspace[1], "ctrl-w");
        assert_eq!(keys.cycle_mode, "cmd-j");
        assert_eq!(keys.save_now, "ctrl-alt-n");
        assert_eq!(keys.encrypt_note, "ctrl-alt-k");
    }

    #[test]
    fn shortcut_upgrade_is_applied_once_in_each_space() {
        let mut keys: ShortcutConfig = serde_json::from_value(serde_json::json!({
            "newNote": "Ctrl+Shift+N", "openPalette": "Win+K", "desktopCard": "alt-w",
            "quickCapture": "alt-q", "toggleWindow": "alt-e", "saveNow": "cmd-s"
        }))
        .unwrap();
        keys.normalize_all();
        assert_eq!(keys, ShortcutConfig::default());
        keys.new_note = "ctrl-shift-n".into();
        keys.normalize_all();
        assert_eq!(keys.new_note, "ctrl-shift-n");
    }
}
