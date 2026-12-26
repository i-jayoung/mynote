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
pub mod updates;
pub mod watcher;

use mynote_core::{
    ApiLogEntry, AppConfig, CreateNoteInput, DesktopCardState, MigrationReport, Note,
    ShortcutConfig, Vault, VaultEvent, copy_vault_contents, generate_token,
};
use serde_json::json;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use zeroize::Zeroizing;

#[derive(Default)]
struct ScopeThrottle {
    failures: u32,
    last_failure: Option<Instant>,
    locked_until: Option<Instant>,
}

/// Thread-safe progressive rate limiter & brute-force lockout guard shared across
/// per-note decryption, secure vault unlock, cloud sign-in, and local HTTP API IP auth.
#[derive(Default)]
pub struct AuthRateLimiter {
    scopes: Mutex<HashMap<String, ScopeThrottle>>,
    ip_windows: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl AuthRateLimiter {
    /// Returns `Err(remaining_seconds)` if `scope` is currently locked out.
    pub fn check(&self, scope: &str) -> Result<(), u64> {
        let mut map = self.scopes.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if let Some(entry) = map.get_mut(scope) {
            if let Some(until) = entry.locked_until {
                if until > now {
                    return Err(until.duration_since(now).as_secs().max(1));
                }
                entry.locked_until = None;
            }
            // Reset stale failure streak after 15 minutes of inactivity
            if entry
                .last_failure
                .is_some_and(|t| now.duration_since(t) > Duration::from_secs(900))
            {
                entry.failures = 0;
                entry.last_failure = None;
            }
        }
        Ok(())
    }

    /// Records a failed authentication/decryption attempt and returns `Some(lock_secs)`
    /// when a progressive cooldown threshold is triggered.
    pub fn record_failure(&self, scope: &str, thresholds: &[(u32, u64)]) -> Option<u64> {
        let mut map = self.scopes.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let entry = map.entry(scope.to_string()).or_default();
        if entry
            .last_failure
            .is_some_and(|t| now.duration_since(t) > Duration::from_secs(900))
        {
            entry.failures = 0;
        }
        entry.failures = entry.failures.saturating_add(1);
        entry.last_failure = Some(now);

        let lock_secs = thresholds
            .iter()
            .rev()
            .find(|(min_fails, _)| entry.failures >= *min_fails)
            .map(|(_, secs)| *secs);
        if let Some(secs) = lock_secs {
            entry.locked_until = Some(now + Duration::from_secs(secs));
        }
        lock_secs
    }

    /// Standard progressive lockout for local note decryption & vault unlock (5→30s, 8→120s, 12+→600s).
    pub fn record_decrypt_failure(&self, scope: &str) -> Option<u64> {
        self.record_failure(scope, &[(5, 30), (8, 120), (12, 600)])
    }

    /// Progressive IP lockout for HTTP API / MCP Bearer auth failures (5→60s, 10→300s, 15+→900s).
    pub fn record_api_ip_failure(&self, ip_scope: &str) -> Option<u64> {
        self.record_failure(ip_scope, &[(5, 60), (10, 300), (15, 900)])
    }

    /// Clears failure history & active lockout immediately upon valid authentication.
    pub fn record_success(&self, scope: &str) {
        let mut map = self.scopes.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(scope);
    }

    /// Sliding-window per-IP request rate check (`max_per_min` requests in 60 seconds).
    pub fn check_ip_rate(&self, ip: &str, max_per_min: usize) -> Result<(), u64> {
        let mut windows = self.ip_windows.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let cutoff = now.checked_sub(Duration::from_secs(60)).unwrap_or(now);
        let q = windows.entry(ip.to_string()).or_default();
        while q.front().is_some_and(|&t| t < cutoff) {
            q.pop_front();
        }
        if q.len() >= max_per_min {
            let oldest = q.front().copied().unwrap_or(now);
            let wait = Duration::from_secs(60)
                .saturating_sub(now.duration_since(oldest))
                .as_secs()
                .max(1);
            return Err(wait);
        }
        q.push_back(now);
        Ok(())
    }

    pub fn format_lockout_zh(action: &str, secs: u64) -> String {
        if secs >= 60 {
            let mins = secs / 60;
            let rem = secs % 60;
            if rem == 0 {
                format!("尝试次数过多，{action}已临时锁定，请 {mins} 分钟后再试")
            } else {
                format!("尝试次数过多，{action}已临时锁定，请 {mins} 分 {rem} 秒后再试")
            }
        } else {
            format!("尝试次数过多，{action}已临时锁定，请 {secs} 秒后再试")
        }
    }
}

pub use hotkeys::HotkeySignal;
pub use tray::{
    TraySignal, apply_window_branding, hide_current_process_window, register_main_window,
    show_current_process_window, toggle_current_process_window,
};

#[derive(Debug, Clone)]
pub enum CardToMainAction {
    TodosChanged(std::path::PathBuf),
    VaultMutated {
        updated: Option<Box<Note>>,
        immediate_sync: bool,
    },
    CardRegistryChanged,
    CardSettingsChanged(PathBuf),
    RemoteCardsChanged(PathBuf, Vec<mynote_core::config::DesktopCardState>),
    WorkspaceChanged(PathBuf, Box<(serde_json::Value, serde_json::Value)>),
}

const SKILL_TEMPLATE: &str = include_str!("../../../../skills/mynote/SKILL.md");

/// Metadata rendered in the Settings -> AI & MCP panel.
#[derive(Debug, Clone)]
pub struct McpClientInfo {
    pub id: String,
    pub transport: String,
    pub scope: Option<String>,
    pub created: i64,
}

#[derive(Debug, Clone)]
pub struct McpInfo {
    pub clients: Vec<McpClientInfo>,
    pub stdio_config_json: String,
    pub scoped_stdio_config_json: String,
    pub cloud_only_config_json: String,
    pub http_config_json: String,
    pub skill_target_path: String,
    pub skill_installed: bool,
}

/// Shared application state accessed by the GPUI frontend and background services.
pub struct AppBackend {
    pub updates: Mutex<updates::Updater>,
    pub config: RwLock<AppConfig>,
    pub vault: RwLock<Vault>,
    pub events: broadcast::Sender<VaultEvent>,
    pub api_log: RwLock<Vec<ApiLogEntry>>,
    pub api_port_tx: Mutex<Option<tokio::sync::watch::Sender<u16>>>,
    pub api_bind_error: RwLock<Option<String>>,
    pub app_locked: AtomicBool,
    pub hotkey_rx: Mutex<Option<mpsc::Receiver<HotkeySignal>>>,
    pub hotkey_reload_tx: Mutex<Option<mpsc::Sender<hotkeys::Bindings>>>,
    pub hotkey_failures: RwLock<Vec<String>>,
    pub tray_rx: Mutex<Option<mpsc::Receiver<TraySignal>>>,
    pub card_action_tx: mpsc::Sender<CardToMainAction>,
    pub card_action_rx: Mutex<Option<mpsc::Receiver<CardToMainAction>>>,
    pub unlocked_passwords: RwLock<HashMap<String, Zeroizing<String>>>,
    pub unlocked_plaintexts: RwLock<HashMap<String, (i64, Zeroizing<String>)>>,
    pub open_card_note_ids: RwLock<HashSet<String>>,
    card_config_dirty: AtomicBool,
    card_config_writer: Mutex<()>,
    #[cfg(test)]
    pub(crate) card_config_dir: tempfile::TempDir,
    pub active_note_dir: RwLock<Option<PathBuf>>,
    pub last_internal_write_ms: AtomicI64,
    pub auth_limiter: AuthRateLimiter,
    pub transfer: Arc<Mutex<sync::Meter>>,
    pub sync_transition_stage: RwLock<String>,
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
        if config.local_path.is_some()
            && let Ok(secret) = sync::cache_secret(&config)
        {
            let _ = vault.unlock(&secret);
        }
        let _ = std::thread::Builder::new()
            .name("update-cache".into())
            .spawn(|| {
                if let Err(error) = updates::startup() {
                    eprintln!("无法清理更新缓存，{error}");
                }
            });
        let backend = Arc::new(Self::new(config, vault));
        {
            let cfg = backend.config.read().unwrap().clone();
            backend.sync_app_lock_for_space(&cfg);
        }
        api::spawn_api_server(backend.clone());
        watcher::spawn_vault_watcher(backend.clone());
        #[cfg(not(target_os = "macos"))]
        hotkeys::spawn_global_hotkeys(backend.clone());
        #[cfg(not(target_os = "macos"))]
        tray::spawn_tray_icon(backend.clone());

        Ok(backend)
    }

    pub(crate) fn new(config: AppConfig, vault: Vault) -> Self {
        let (tx, _) = broadcast::channel(128);
        let (card_tx, card_rx) = mpsc::channel::<CardToMainAction>();
        Self {
            updates: Mutex::new(updates::Updater::new()),
            config: RwLock::new(config),
            vault: RwLock::new(vault),
            events: tx,
            api_log: RwLock::new(Vec::new()),
            api_port_tx: Mutex::new(None),
            api_bind_error: RwLock::new(None),
            app_locked: AtomicBool::new(false),
            hotkey_rx: Mutex::new(None),
            hotkey_reload_tx: Mutex::new(None),
            hotkey_failures: RwLock::new(Vec::new()),
            tray_rx: Mutex::new(None),
            card_action_tx: card_tx,
            card_action_rx: Mutex::new(Some(card_rx)),
            unlocked_passwords: RwLock::new(HashMap::new()),
            unlocked_plaintexts: RwLock::new(HashMap::new()),
            open_card_note_ids: RwLock::new(HashSet::new()),
            card_config_dirty: AtomicBool::new(false),
            card_config_writer: Mutex::new(()),
            #[cfg(test)]
            card_config_dir: tempfile::tempdir().unwrap(),
            active_note_dir: RwLock::new(None),
            last_internal_write_ms: AtomicI64::new(0),
            auth_limiter: AuthRateLimiter::default(),
            transfer: Default::default(),
            sync_transition_stage: RwLock::new(String::new()),
        }
    }

    pub fn emit_event(&self, ev: VaultEvent) {
        let _ = self.events.send(ev);
    }

    pub fn set_app_locked(&self, locked: bool) {
        self.app_locked.store(locked, Ordering::Release);
    }

    pub fn is_app_locked(&self) -> bool {
        self.app_locked.load(Ordering::Acquire)
    }

    /// Returns true if external API / MCP access must be blocked with HTTP 423.
    pub fn api_locked(&self) -> bool {
        self.is_app_locked() || self.vault.read().unwrap().locked()
    }

    /// Initializes the backend's app-lock gate for `cfg`'s space before serving requests.
    pub fn sync_app_lock_for_space(&self, cfg: &AppConfig) {
        let scope = mynote_core::app_lock::scope(cfg);
        #[cfg(test)]
        let path = self
            .card_config_dir
            .path()
            .join(format!("app-lock-{scope}.json"));
        #[cfg(not(test))]
        let path = mynote_core::config_file_path().with_file_name(format!("app-lock-{scope}.json"));
        let locked = match mynote_core::app_lock::Profile::load(&path) {
            Ok(profile) => profile.enabled() && profile.options.startup,
            Err(_) => true,
        };
        self.set_app_locked(locked);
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

    pub fn set_transition_stage(&self, msg: impl Into<String>) {
        if let Ok(mut g) = self.sync_transition_stage.write() {
            *g = msg.into();
        }
    }

    pub fn transition_stage(&self) -> String {
        self.sync_transition_stage
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    // Patch one card. Other saved cards may still be waiting for native windows.
    pub fn save_desktop_card(
        self: &Arc<Self>,
        root: &std::path::Path,
        id: &str,
        state: Option<DesktopCardState>,
    ) {
        {
            let mut cfg = self.config.write().unwrap();
            if cfg.vault_path != root {
                return;
            }
            let cards = &mut cfg.desktop_cards;
            if cards.iter().find(|s| s.note_id == id) == state.as_ref() {
                return;
            }
            cards.retain(|s| s.note_id != id);
            if let Some(state) = state {
                cards.push(state);
                cards.sort_by(|a, b| a.note_id.cmp(&b.note_id));
            }
            self.card_config_dirty.store(true, Ordering::Release);
            if cfg.local_path.is_some() {
                let _ = self
                    .card_action_tx
                    .send(CardToMainAction::CardSettingsChanged(root.to_owned()));
            }
        }
        let backend = self.clone();
        std::thread::spawn(move || {
            if backend.flush_desktop_cards_config().is_err() {
                eprintln!("[MyNote] Could not save desktop card state");
            }
        });
    }

    pub fn flush_desktop_cards_config(&self) -> anyhow::Result<()> {
        let _writer = self.card_config_writer.lock().unwrap();
        if self.card_config_dirty.load(Ordering::Acquire) {
            let cfg = self.config.read().unwrap();
            // Native smoke tests must never overwrite the installed app's config.
            #[cfg(not(test))]
            cfg.save()?;
            #[cfg(test)]
            cfg.save_to(&self.card_config_dir.path().join("config.json"))?;
            self.card_config_dirty.store(false, Ordering::Release);
        }
        Ok(())
    }

    /// Marks an internal write initiated by MyNote so the filesystem watcher
    /// suppresses self-triggered full-vault rescans and redundant sync resets.
    pub fn mark_internal_write(&self) {
        self.last_internal_write_ms
            .store(mynote_core::clock::now_ms(), Ordering::Release);
    }

    pub fn is_recent_internal_write(&self, window_ms: i64) -> bool {
        let last = self.last_internal_write_ms.load(Ordering::Acquire);
        if last <= 0 {
            return false;
        }
        let now = mynote_core::clock::now_ms();
        now >= last && (now - last) < window_ms
    }

    pub fn record_api_log(&self, method: &str, path: &str, status: u16) {
        let entry = ApiLogEntry {
            time: mynote_core::clock::now_ms(),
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
        self.save_config(&next)?;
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
        let mut next = cfg.clone();
        next.api_token = generate_token();
        self.save_config(&next)?;
        *cfg = next.clone();
        self.vault_signal("api_token_changed");
        Ok(next)
    }

    fn edit_preferences(
        &self,
        root: &std::path::Path,
        edit: impl FnOnce(&mut AppConfig),
    ) -> anyhow::Result<AppConfig> {
        let mut cfg = self.config.write().unwrap();
        anyhow::ensure!(cfg.vault_path == root, "空间已切换");
        let mut updated = cfg.clone();
        edit(&mut updated);
        self.save_config(&updated)?;
        *cfg = updated.clone();
        Ok(updated)
    }

    pub fn set_folder_order(
        &self,
        root: &std::path::Path,
        order: Vec<String>,
    ) -> anyhow::Result<AppConfig> {
        self.edit_preferences(root, |c| c.folder_order = order)
    }

    pub fn update_shortcuts(
        &self,
        root: &std::path::Path,
        shortcuts: ShortcutConfig,
    ) -> anyhow::Result<AppConfig> {
        let cfg_clone = self.edit_preferences(root, |c| c.shortcuts = shortcuts)?;
        self.reload_hotkeys(&cfg_clone);
        Ok(cfg_clone)
    }
    pub fn reload_hotkeys(&self, cfg_clone: &AppConfig) {
        if let Ok(guard) = self.hotkey_reload_tx.lock()
            && let Some(ref tx) = *guard
        {
            let _ = tx.send(hotkeys::bindings(&cfg_clone.shortcuts));
        }
    }

    pub fn get_mcp_info(&self) -> McpInfo {
        let cfg = self.config.read().unwrap().clone();
        let stdio_bin = resolve_mcp_binary();
        let http_url = format!("http://127.0.0.1:{}/mcp", cfg.api_port);
        let vault_id = cfg.linked.get(&cfg.vault_path).cloned().or_else(|| {
            cfg.secure
                .then(|| mynote_core::secure_vault::header(&cfg.vault_path).ok())
                .flatten()
                .map(|h| h.id)
        });
        let cloud_only_config = json!({
            "mcpServers": {
                "mynote": {
                    "command": stdio_bin,
                    "args": ["--cloud"],
                    "env": { "MYNOTE_CLOUD_KEY": "<cloud-writer-key>" }
                }
            }
        });
        let (stdio_config, scoped_stdio_config) = if cfg.local_path.is_some() {
            let mut cloud_args = vec!["--cloud".to_owned()];
            if let Some(id) = vault_id.as_deref() {
                cloud_args.push("--vault-id".to_owned());
                cloud_args.push(id.to_owned());
            }
            let scoped = json!({
                "mcpServers": {
                    "mynote": {
                        "command": stdio_bin,
                        "args": cloud_args,
                        "env": { "MYNOTE_MCP_TOKEN": "<client-token>" }
                    }
                }
            });
            let full = if !cfg.cloud_writer.is_empty() {
                json!({
                    "mcpServers": {
                        "mynote": {
                            "command": stdio_bin,
                            "args": cloud_args,
                            "env": {
                                "MYNOTE_MCP_TOKEN": "<client-token>",
                                "MYNOTE_CLOUD_KEY": "<cloud-writer-key>"
                            }
                        }
                    }
                })
            } else {
                scoped.clone()
            };
            (full, scoped)
        } else {
            let mut args = vec![
                "--vault".to_owned(),
                cfg.vault_path.to_string_lossy().into_owned(),
            ];
            if cfg.secure {
                // The cache can disappear on logout. Never recreate it as a plaintext vault.
                args.push("--secure".to_owned());
            }
            let local = json!({
                "mcpServers": {
                    "mynote": {
                        "command": stdio_bin,
                        "args": args,
                        "env": { "MYNOTE_MCP_TOKEN": "<client-token>" }
                    }
                }
            });
            (local.clone(), local)
        };
        let mut http_headers = serde_json::Map::new();
        http_headers.insert("Authorization".into(), json!("Bearer <client-token>"));
        if cfg.secure
            && let Some(id) = vault_id
        {
            http_headers.insert("X-MyNote-Vault".into(), json!(id));
        }
        let http_config = json!({
            "mcpServers": {
                "mynote": {
                    "url": http_url,
                    "headers": http_headers
                }
            }
        });
        let skill_path = default_skill_path();
        McpInfo {
            clients: self
                .vault
                .read()
                .unwrap()
                .clients()
                .unwrap_or_default()
                .into_iter()
                .map(|client| McpClientInfo {
                    id: client.id,
                    transport: client.transport,
                    scope: client.scope,
                    created: client.created,
                })
                .collect(),
            stdio_config_json: serde_json::to_string_pretty(&stdio_config).unwrap_or_default(),
            scoped_stdio_config_json: serde_json::to_string_pretty(&scoped_stdio_config)
                .unwrap_or_default(),
            cloud_only_config_json: serde_json::to_string_pretty(&cloud_only_config)
                .unwrap_or_default(),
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
        anyhow::ensure!(
            self.config.read().unwrap().local_api(),
            "请先开启当前空间的本机 API 服务"
        );
        anyhow::ensure!(!self.api_locked(), "当前空间已锁定，请先解锁");
        let now = mynote_core::clock::local_now()
            .strftime("%m月%d日 %H:%M")
            .to_string();
        let note = self.vault.read().unwrap().create_note(CreateNoteInput {
            title: Some(format!("AI 自动化摘要 {}", now)),
            folder: None,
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
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let candidate = dir.join(if cfg!(windows) {
            "mynote-mcp.exe"
        } else {
            "mynote-mcp"
        });
        if candidate.exists() {
            return candidate.to_string_lossy().to_string();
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

#[cfg(test)]
mod rate_limit_tests {
    use super::AuthRateLimiter;

    #[test]
    fn progressive_decrypt_lockout_and_success_reset() {
        let limiter = AuthRateLimiter::default();
        let scope = "note:secret-1";

        for _ in 0..4 {
            assert!(limiter.check(scope).is_ok());
            assert!(limiter.record_decrypt_failure(scope).is_none());
        }
        // 5th failure triggers 30s lockout
        assert_eq!(limiter.record_decrypt_failure(scope), Some(30));
        assert!(limiter.check(scope).is_err());

        // Reaching 8th failure escalates to 120s
        assert_eq!(limiter.record_decrypt_failure(scope), Some(30));
        assert_eq!(limiter.record_decrypt_failure(scope), Some(30));
        assert_eq!(limiter.record_decrypt_failure(scope), Some(120));

        // Successful auth clears lockout immediately
        limiter.record_success(scope);
        assert!(limiter.check(scope).is_ok());
    }

    #[test]
    fn ip_rate_limit_blocks_after_quota() {
        let limiter = AuthRateLimiter::default();
        assert!(limiter.check_ip_rate("127.0.0.1", 3).is_ok());
        assert!(limiter.check_ip_rate("127.0.0.1", 3).is_ok());
        assert!(limiter.check_ip_rate("127.0.0.1", 3).is_ok());
        assert!(limiter.check_ip_rate("127.0.0.1", 3).is_err());
        // Different IP remains unaffected
        assert!(limiter.check_ip_rate("10.0.0.2", 3).is_ok());
    }

    #[test]
    fn api_ip_auth_lockout_and_formatting() {
        let limiter = AuthRateLimiter::default();
        let ip_scope = "api-ip:192.168.1.50";
        for _ in 0..4 {
            assert!(limiter.record_api_ip_failure(ip_scope).is_none());
        }
        assert_eq!(limiter.record_api_ip_failure(ip_scope), Some(60));
        assert!(limiter.check(ip_scope).is_err());
        assert!(AuthRateLimiter::format_lockout_zh("笔记解密", 30).contains("30 秒"));
        assert!(AuthRateLimiter::format_lockout_zh("登录", 120).contains("2 分钟"));
    }
}
