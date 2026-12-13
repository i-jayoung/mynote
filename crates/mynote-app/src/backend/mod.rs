//! Application backend services: vault state, HTTP API, file watcher, and global hotkeys.

pub mod api;
pub mod backup;
pub mod card_window;
pub mod hotkeys;
pub mod icon_art;
pub mod image_loader;
#[cfg(target_os = "macos")]
pub mod mac;
pub mod sync;
pub mod tray;
pub mod watcher;

use chrono::Utc;
use mynote_core::{
    ApiLogEntry, AppConfig, CreateNoteInput, DesktopCardState, MigrationReport, Note,
    ShortcutConfig, Vault, VaultEvent, copy_vault_contents, generate_token,
};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use tokio::sync::broadcast;
use zeroize::Zeroizing;

pub use hotkeys::HotkeySignal;
pub use tray::{
    TraySignal, apply_window_branding, hide_current_process_window, register_main_window,
    show_current_process_window, toggle_current_process_window,
};

#[derive(Debug, Clone)]
pub enum CardToMainAction {
    VaultMutated {
        note_id: String,
        immediate_sync: bool,
    },
    CardRegistryChanged,
}

const SKILL_TEMPLATE: &str = include_str!("../../../../skills/mynote/SKILL.md");

/// Metadata rendered in the Settings -> AI & MCP panel.
#[derive(Debug, Clone)]
pub struct McpInfo {
    pub stdio_config_json: String,
    pub http_config_json: String,
    pub skill_target_path: String,
    pub skill_installed: bool,
}

/// Shared application state accessed by the GPUI frontend and background services.
pub struct AppBackend {
    pub config: RwLock<AppConfig>,
    pub vault: RwLock<Vault>,
    pub events: broadcast::Sender<VaultEvent>,
    pub api_log: RwLock<Vec<ApiLogEntry>>,
    pub api_port_tx: Mutex<Option<tokio::sync::watch::Sender<u16>>>,
    pub api_bind_error: RwLock<Option<String>>,
    pub hotkey_rx: Mutex<Option<mpsc::Receiver<HotkeySignal>>>,
    pub hotkey_reload_tx: Mutex<Option<mpsc::Sender<(String, String, String)>>>,
    pub tray_rx: Mutex<Option<mpsc::Receiver<TraySignal>>>,
    pub card_action_tx: mpsc::Sender<CardToMainAction>,
    pub card_action_rx: Mutex<Option<mpsc::Receiver<CardToMainAction>>>,
    pub unlocked_passwords: RwLock<HashMap<String, Zeroizing<String>>>,
    pub unlocked_plaintexts: RwLock<HashMap<String, (i64, Zeroizing<String>)>>,
    pub open_card_note_ids: RwLock<HashSet<String>>,
    pub active_note_dir: RwLock<Option<PathBuf>>,
    pub last_internal_write_ms: AtomicI64,
}

impl AppBackend {
    /// Loads configuration, opens the vault, and spawns background API/watcher/hotkey threads.
    pub fn start() -> anyhow::Result<Arc<Self>> {
        let mut config = AppConfig::load()?;
        if sync::select_service(&mut config) {
            config.save()?;
        }
        // A purged cache is not a deleted cloud library. Never open it as a new local folder.
        if config.local_path.is_some() && !config.vault_path.exists() {
            sync::return_local(&mut config);
            config.save()?;
        }
        anyhow::ensure!(
            !config.secure || mynote_core::secure_vault::is_secure(&config.vault_path),
            "安全笔记库不可用，已阻止创建普通库"
        );
        config.secure = mynote_core::secure_vault::is_secure(&config.vault_path);
        sync::verify_link(&config, &config.vault_path)?;
        let vault = Vault::open(config.vault_path.clone())?;
        if config.local_path.is_some() {
            if let Ok(secret) = sync::cache_secret(&config) {
                let _ = vault.unlock(&secret);
            }
        }
        let (tx, _) = broadcast::channel(128);
        let (card_tx, card_rx) = mpsc::channel::<CardToMainAction>();
        let backend = Arc::new(Self {
            config: RwLock::new(config),
            vault: RwLock::new(vault),
            events: tx,
            api_log: RwLock::new(Vec::new()),
            api_port_tx: Mutex::new(None),
            api_bind_error: RwLock::new(None),
            hotkey_rx: Mutex::new(None),
            hotkey_reload_tx: Mutex::new(None),
            tray_rx: Mutex::new(None),
            card_action_tx: card_tx,
            card_action_rx: Mutex::new(Some(card_rx)),
            unlocked_passwords: RwLock::new(HashMap::new()),
            unlocked_plaintexts: RwLock::new(HashMap::new()),
            open_card_note_ids: RwLock::new(HashSet::new()),
            active_note_dir: RwLock::new(None),
            last_internal_write_ms: AtomicI64::new(0),
        });

        api::spawn_api_server(backend.clone());
        watcher::spawn_vault_watcher(backend.clone());
        #[cfg(not(target_os = "macos"))]
        hotkeys::spawn_global_hotkeys(backend.clone());
        #[cfg(not(target_os = "macos"))]
        tray::spawn_tray_icon(backend.clone());

        Ok(backend)
    }

    pub fn emit_event(&self, ev: VaultEvent) {
        let _ = self.events.send(ev);
    }

    pub fn unlocked_password(&self, note_id: &str) -> Option<String> {
        self.unlocked_passwords
            .read()
            .ok()
            .and_then(|g| g.get(note_id).map(|p| p.as_str().to_string()))
    }

    pub fn is_note_unlocked(&self, note_id: &str) -> bool {
        self.unlocked_passwords
            .read()
            .map(|g| g.contains_key(note_id))
            .unwrap_or(false)
    }

    pub fn set_unlocked_password(&self, note_id: impl Into<String>, password: String) {
        if let Ok(mut g) = self.unlocked_passwords.write() {
            g.insert(note_id.into(), Zeroizing::new(password));
        }
    }

    pub fn cached_decrypted_body(&self, note_id: &str, updated: i64) -> Option<String> {
        self.unlocked_plaintexts.read().ok().and_then(|g| {
            let (ts, body) = g.get(note_id)?;
            (*ts == updated).then(|| body.as_str().to_string())
        })
    }

    pub fn cache_decrypted_body(&self, note_id: impl Into<String>, updated: i64, body: String) {
        if let Ok(mut g) = self.unlocked_plaintexts.write() {
            g.insert(note_id.into(), (updated, Zeroizing::new(body)));
        }
    }

    pub fn remove_unlocked_password(&self, note_id: &str) {
        if let Ok(mut g) = self.unlocked_passwords.write() {
            g.remove(note_id);
        }
        if let Ok(mut g) = self.unlocked_plaintexts.write() {
            g.remove(note_id);
        }
    }

    pub fn clear_unlocked_passwords(&self) {
        if let Ok(mut g) = self.unlocked_passwords.write() {
            g.clear();
        }
        if let Ok(mut g) = self.unlocked_plaintexts.write() {
            g.clear();
        }
    }

    pub fn is_note_on_desktop(&self, note_id: &str) -> bool {
        self.open_card_note_ids
            .read()
            .map(|g| g.contains(note_id))
            .unwrap_or(false)
    }

    pub fn set_active_note_dir(&self, dir: Option<PathBuf>) {
        if let Ok(mut g) = self.active_note_dir.write() {
            *g = dir;
        }
    }

    pub fn save_desktop_cards_config(&self, cards: Vec<DesktopCardState>) {
        use std::sync::atomic::AtomicU64;
        static SAVE_GEN: AtomicU64 = AtomicU64::new(0);
        static SAVE_LOCK: std::sync::OnceLock<Mutex<()>> = std::sync::OnceLock::new();

        let snapshot = {
            let Ok(mut cfg) = self.config.write() else {
                return;
            };
            if cfg.desktop_cards == cards {
                return;
            }
            cfg.desktop_cards = cards;
            cfg.clone()
        };
        let seq = SAVE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
        // Persist config.json off the UI thread so pin/dock/drag interactions never stall rendering.
        std::thread::spawn(move || {
            let lock = SAVE_LOCK.get_or_init(|| Mutex::new(()));
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            if SAVE_GEN.load(Ordering::Acquire) == seq {
                let _ = snapshot.save();
            }
        });
    }

    /// Marks an internal write initiated by MyNote so the filesystem watcher
    /// suppresses self-triggered full-vault rescans and redundant sync resets.
    pub fn mark_internal_write(&self) {
        self.last_internal_write_ms
            .store(Utc::now().timestamp_millis(), Ordering::Release);
    }

    pub fn is_recent_internal_write(&self, window_ms: i64) -> bool {
        let last = self.last_internal_write_ms.load(Ordering::Acquire);
        if last <= 0 {
            return false;
        }
        let now = Utc::now().timestamp_millis();
        now >= last && (now - last) < window_ms
    }

    pub fn record_api_log(&self, method: &str, path: &str, status: u16) {
        let entry = ApiLogEntry {
            time: Utc::now().timestamp_millis(),
            method: method.to_string(),
            path: path.to_string(),
            status,
        };
        if let Ok(mut guard) = self.api_log.write() {
            guard.insert(0, entry);
            guard.truncate(30);
        }
    }

    pub fn set_vault_path(&self, path: PathBuf) -> anyhow::Result<(AppConfig, MigrationReport)> {
        let c = self.config.read().unwrap().clone();
        anyhow::ensure!(
            !c.secure
                && !c.linked.contains_key(&c.vault_path)
                && !mynote_core::secure_vault::is_secure(&path),
            "请先退出云端账号，或在存储位置打开已有笔记库"
        );
        let (old_root, migration_state) = {
            let mut vault_guard = self.vault.write().unwrap();
            let old_root = vault_guard.root().to_path_buf();

            // Phase 1: copy & verify all vault contents into the new folder without touching old_root.
            let state = copy_vault_contents(&old_root, &path)?;
            if state.report.same_path {
                drop(vault_guard);
                let cfg_clone = self.config.read().unwrap().clone();
                return Ok((cfg_clone, state.report));
            }

            // Phase 2: switch active vault to the new folder.
            let new_vault = Vault::open(path.clone())?;
            *vault_guard = new_vault;
            (old_root, state)
        };

        let cfg_clone = {
            let mut cfg = self.config.write().unwrap();
            let prev_path = cfg.vault_path.clone();
            cfg.vault_path = path;
            if let Err(e) = cfg.save() {
                cfg.vault_path = prev_path;
                drop(cfg);
                if let Ok(restored) = Vault::open(old_root) {
                    *self.vault.write().unwrap() = restored;
                }
                return Err(e);
            }
            cfg.clone()
        };

        // Phase 3: remove migrated files & empty folders from old_root after new vault + config are active.
        let report = migration_state.cleanup_source();

        if default_skill_path().exists() {
            let _ = self.install_ai_skill();
        }
        self.emit_event(VaultEvent {
            kind: "vault_changed".into(),
            note_id: None,
            title: None,
            source: Some("user".into()),
        });
        Ok((cfg_clone, report))
    }

    fn configure_api(&self, port: Option<u16>, enabled: Option<bool>) -> anyhow::Result<AppConfig> {
        let mut cfg = self.config.write().unwrap();
        let mut next = cfg.clone();
        if let Some(port) = port {
            anyhow::ensure!(port > 0, "端口号必须在 1 ~ 65535 之间");
            next.api_port = port;
        }
        if let Some(enabled) = enabled {
            next.api_enabled = enabled;
            next.api_opt_in = enabled;
        }
        if next.api_enabled && (!cfg.api_enabled || cfg.api_port != next.api_port) {
            std::net::TcpListener::bind(("127.0.0.1", next.api_port))
                .map_err(|_| anyhow::anyhow!("本机端口 {} 不可用，请换一个端口", next.api_port))?;
        }
        next.save()?;
        let changed = next.api_enabled != cfg.api_enabled || cfg.api_port != next.api_port;
        *cfg = next.clone();
        if changed {
            *self.api_bind_error.write().unwrap() = None;
            if let Some(tx) = self.api_port_tx.lock().unwrap().as_ref() {
                let _ = tx.send(if next.api_enabled { next.api_port } else { 0 });
            }
        }
        Ok(next)
    }

    pub fn set_api_enabled(&self, enabled: bool) -> anyhow::Result<AppConfig> {
        self.configure_api(None, Some(enabled))
    }
    pub fn set_api_port(&self, port: u16) -> anyhow::Result<AppConfig> {
        let cfg = self.configure_api(Some(port), None)?;
        if default_skill_path().exists() {
            let _ = self.install_ai_skill();
        }
        Ok(cfg)
    }

    pub fn regenerate_token(&self) -> anyhow::Result<AppConfig> {
        let mut cfg = self.config.write().unwrap();
        cfg.api_token = generate_token();
        cfg.save()?;
        Ok(cfg.clone())
    }

    pub fn set_folder_order(&self, order: Vec<String>) -> anyhow::Result<AppConfig> {
        let mut cfg = self.config.write().unwrap();
        cfg.folder_order = order;
        cfg.save()?;
        Ok(cfg.clone())
    }

    pub fn update_shortcuts(&self, shortcuts: ShortcutConfig) -> anyhow::Result<AppConfig> {
        let cfg_clone = {
            let mut cfg = self.config.write().unwrap();
            cfg.shortcuts = shortcuts;
            cfg.save()?;
            cfg.clone()
        };
        if let Ok(guard) = self.hotkey_reload_tx.lock() {
            if let Some(ref tx) = *guard {
                let _ = tx.send((
                    cfg_clone.shortcuts.quick_capture.clone(),
                    cfg_clone.shortcuts.desktop_card.clone(),
                    cfg_clone.shortcuts.toggle_window.clone(),
                ));
            }
        }
        Ok(cfg_clone)
    }

    pub fn get_mcp_info(&self) -> McpInfo {
        let cfg = self.config.read().unwrap().clone();
        let stdio_bin = resolve_mcp_binary();
        let http_url = format!("http://127.0.0.1:{}/mcp", cfg.api_port);
        let stdio_config = json!({
            "mcpServers": {
                "mynote": {
                    "command": stdio_bin,
                    "args": ["--vault", cfg.vault_path.to_string_lossy()]
                }
            }
        });
        let http_config = json!({
            "mcpServers": {
                "mynote": {
                    "url": http_url,
                    "headers": {
                        "Authorization": format!("Bearer {}", cfg.api_token)
                    }
                }
            }
        });
        let skill_path = default_skill_path();
        McpInfo {
            stdio_config_json: serde_json::to_string_pretty(&stdio_config).unwrap_or_default(),
            http_config_json: serde_json::to_string_pretty(&http_config).unwrap_or_default(),
            skill_installed: skill_path.exists(),
            skill_target_path: skill_path.to_string_lossy().to_string(),
        }
    }

    pub fn install_ai_skill(&self) -> anyhow::Result<String> {
        let cfg = self.config.read().unwrap().clone();
        let target = default_skill_path();
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let content = SKILL_TEMPLATE
            .replace(
                "{{VAULT_PATH}}",
                if cfg.secure {
                    "受保护"
                } else {
                    cfg.vault_path.to_str().unwrap_or_default()
                },
            )
            .replace("{{API_PORT}}", &cfg.api_port.to_string());
        std::fs::write(&target, content)?;
        Ok(target.to_string_lossy().to_string())
    }

    pub fn simulate_api_write(&self) -> anyhow::Result<Note> {
        anyhow::ensure!(self.config.read().unwrap().api_enabled, "请先开启本地 API");
        let now = chrono::Local::now().format("%m月%d日 %H:%M").to_string();
        let note = self.vault.read().unwrap().create_note(CreateNoteInput {
            title: Some(format!("AI 自动化摘要 {}", now)),
            folder: Some("收件箱".into()),
            pinned: Some(false),
            source: Some("api".into()),
            tags: Some(vec!["AI".into(), "摘要".into()]),
            body: Some(
                "## 今日重点\n- 通过 MyNote 本地 API / MCP 自动写入\n- 纯 Rust GPUI 界面实时同步，无需刷新\n\n## 待办跟进\n- [ ] 检查本周工作笔记并归档\n- [ ] 在 Claude / Cursor 中测试 `mynote` MCP\n\n> 由本地 API `POST /v1/notes` 写入"
                    .into(),
            ),
        })?;
        self.record_api_log("POST", "/v1/notes", 201);
        self.emit_event(VaultEvent {
            kind: "created".into(),
            note_id: Some(note.id.clone()),
            title: Some(note.title.clone()),
            source: Some("api".into()),
        });
        Ok(note)
    }
}

/// Reveals a file or folder in the OS file manager.
pub fn open_in_explorer(path: &str) {
    #[cfg(target_os = "windows")]
    {
        let p = PathBuf::from(path);
        if p.is_file() {
            let _ = std::process::Command::new("explorer")
                .args(["/select,", path])
                .spawn();
        } else {
            let _ = std::process::Command::new("explorer").arg(path).spawn();
        }
    }
    #[cfg(target_os = "macos")]
    {
        let p = PathBuf::from(path);
        if p.is_file() {
            let _ = std::process::Command::new("open")
                .args(["-R", path])
                .spawn();
        } else {
            let _ = std::process::Command::new("open").arg(path).spawn();
        }
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

fn resolve_mcp_binary() -> String {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(if cfg!(windows) {
                "mynote-mcp.exe"
            } else {
                "mynote-mcp"
            });
            if candidate.exists() {
                return candidate.to_string_lossy().to_string();
            }
        }
    }
    if cfg!(windows) {
        "mynote-mcp.exe".into()
    } else {
        "mynote-mcp".into()
    }
}

fn default_skill_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".agents")
        .join("skills")
        .join("mynote")
        .join("SKILL.md")
}
