mod desktop;
use super::AppBackend;
use anyhow::{Context, Result, ensure};
use desktop::Desktop;
pub(crate) use desktop::merge::{canonical_workspace, workspace as merge_workspace};
use mynote_core::credentials;
use mynote_core::{
    AppConfig, Vault, VaultEvent, config_file_path,
    key_manager::{Header, KeyManager, VaultMode, valid_id},
    secure_vault, snapshot,
};
use mynote_sync::{
    client::{CloudClient, CloudVault},
    engine::{self, SyncEngine},
};
use std::{fs, path::PathBuf};

pub const SERVICE: &str = "https://mynote.demoo.org";

/// Sessions and cache paths are scoped to exactly one origin. Never forward a session
/// or automatically upload an existing local directory to a different service.
pub(super) fn select_service(c: &mut AppConfig) -> bool {
    if c.local_path.is_some() && c.local_desktop.is_none() {
        // Older releases shared these preferences with the local vault.
        c.local_desktop = Some((
            std::mem::take(&mut c.shortcuts),
            std::mem::take(&mut c.desktop_cards),
            c.lock_minutes,
        ));
        c.lock_minutes = 5;
        if c.server == SERVICE {
            return true;
        }
    }
    if c.server == SERVICE {
        return false;
    }
    if c.local_path.is_some() {
        return_local(c);
    }
    c.server = SERVICE.to_owned();
    c.username.clear();
    c.account_owner = false;
    true
}

fn cache_root(url: &str, user: &str, id: &str) -> Result<PathBuf> {
    ensure!(valid_id(id), "云端空间编号无效");
    let scope = mynote_sync::protocol::digest(format!("{url}\0{user}").as_bytes());
    Ok(config_file_path()
        .parent()
        .unwrap()
        .join("account-cache")
        .join(scope)
        .join(id))
}
fn cache_id(c: &AppConfig) -> Result<&str> {
    let id = c.linked.get(&c.vault_path).context("未连接账号")?;
    ensure!(
        c.local_path.is_some()
            && c.secure
            && cache_root(&c.server, &c.username, id)? == c.vault_path,
        "缓存位置异常"
    );
    Ok(id)
}
pub fn cache_secret(c: &AppConfig) -> Result<Zeroizing<String>> {
    let raw = credentials::load(&format!("cache-{}", cache_id(c)?))?;
    Ok(Zeroizing::new(std::str::from_utf8(&raw)?.to_string()))
}
pub(super) fn return_local(c: &mut AppConfig) {
    let from_scope = mynote_core::app_lock::scope(c);
    let root = c.vault_path.clone();
    c.profiles.insert(root.clone(), c.backup.clone());
    c.linked.remove(&root);
    // Keep a restored replica paused across logout until the user explicitly resumes.
    c.vault_path = c.local_path.take().unwrap();
    c.secure = secure_vault::is_secure(&c.vault_path);
    c.folder_order = std::mem::take(&mut c.local_order);
    c.cloud_writer.clear();
    if let Some((keys, cards, idle)) = c.local_desktop.take() {
        c.shortcuts = keys;
        c.desktop_cards = cards;
        c.lock_minutes = idle;
    }
    c.backup = c.profiles.get(&c.vault_path).cloned().unwrap_or_default();
    c.encrypted_backup = !c.secure && c.vault_path.join(".mynote/sync.json").exists();
    c.username.clear();
    c.account_owner = false;
    c.switch_api_space(&from_scope, "local");
}

use zeroize::Zeroizing;

#[derive(Clone)]
pub enum Command {
    Login,
    Logout,
    AccountPassword,
    AddMember,
    Devices,
    Revoke(String),
    Sync(bool),
    Verify,
    RotateWriter,
    Pause,
    Acknowledge,
    Switch,
    Unlock,
    Recover,
    RestoreCopy(super::backup::Job),
}
#[derive(Default)]
pub struct Form {
    pub user: String,
    pub name: String,
    pub account: Zeroizing<String>,
    pub member: String,
    pub password: Zeroizing<String>,
    pub new: Zeroizing<String>,
    pub folder: PathBuf,
}
#[derive(Clone, Default)]
pub struct Meter {
    pub root: PathBuf,
    pub report: Option<engine::Report>,
    pub note_conflicts: Vec<(String, Option<String>)>,
    pub received: usize,
    pub bytes: usize,
    pub sending: usize,
    pub fetching: usize,
}
impl Meter {
    fn record(&mut self, e: engine::Transfer) {
        use engine::Transfer::*;
        match e {
            Upload(bytes) => self.sending = bytes,
            Download(n) => self.fetching = n,
            Committed => {
                self.bytes += self.sending;
                self.sending = 0;
                if let Some(r) = &mut self.report {
                    r.pending = r.pending.saturating_sub(1);
                    r.sent += 1
                }
            }
            Verified(n, size) => {
                self.received += n;
                self.bytes += size;
                self.fetching = 0
            }
            Queue(pending, incoming, conflicts) => {
                let r = self.report.get_or_insert_with(Default::default);
                r.pending = pending;
                r.incoming = incoming;
                r.conflicts = conflicts
            }
        }
    }
}
#[derive(Default)]
pub struct Outcome {
    pub message: String,
    pub code: Option<String>,
    pub refresh: bool,
    pub switched: bool,
    pub sync_complete: bool,
    pub devices: Option<(String, Vec<serde_json::Value>, Vec<Header>)>,
}
impl AppBackend {
    pub(super) fn save_config(&self, c: &AppConfig) -> Result<()> {
        #[cfg(test)]
        return c.save_to(&self.card_config_dir.path().join("config.json"));
        #[cfg(not(test))]
        c.save()
    }

    pub fn update_settings(&self, f: impl FnOnce(&mut AppConfig)) -> Result<()> {
        let mut guard = self.config.write().unwrap();
        let mut c = guard.clone();
        f(&mut c);
        self.save_config(&c)?;
        *guard = c;
        Ok(())
    }
    pub fn vault_signal(&self, kind: &str) {
        if kind == "vault_changed" {
            let cfg = self.config.read().unwrap();
            if let Some(tx) = self.api_port_tx.lock().unwrap().as_ref() {
                let _ = tx.send(if cfg.local_api() { cfg.api_port } else { 0 });
            }
        }
        self.emit_event(VaultEvent {
            kind: kind.into(),
            note_id: None,
            title: None,
            source: Some("sync".into()),
        })
    }
    fn switch(&self, next: Vault) -> Result<()> {
        let mut old = self.vault.write().unwrap();
        let path = next.root().to_owned();
        self.update_settings(|c| {
            c.profiles.insert(c.vault_path.clone(), c.backup.clone());
            c.encrypted_backup = !next.secure() && path.join(".mynote/sync.json").is_file();
            c.vault_path = path.clone();
            c.secure = next.secure();
            c.folder_order.clear();
            c.backup = c.profiles.get(&path).cloned().unwrap_or_default();
            if next.secure() && !c.secure_paths.contains(&path) {
                c.secure_paths.push(path.clone());
            }
        })?;
        old.lock();
        self.clear_unlocked_passwords();
        *old = next;
        self.api_log.write().unwrap().clear();
        self.vault_signal("vault_changed");
        Ok(())
    }
    pub fn execute(&self, cmd: Command, f: Form) -> Result<Outcome> {
        self.execute_reporting(cmd, f, &mut |_| {})
    }
    fn execute_reporting(
        &self,
        cmd: Command,
        f: Form,
        progress: &mut dyn FnMut(usize),
    ) -> Result<Outcome> {
        use Command::*;
        let c = self.config.read().unwrap().clone();
        let path = &c.vault_path;
        let linked = c.linked.get(path);
        let mut out = Outcome::default();
        let message: String;
        let client = || CloudClient::resume(&c.server);
        let inspect = |cl: &CloudClient| -> Result<_> {
            Ok(Some((cl.device().to_string(), cl.devices()?, cl.vaults()?)))
        };
        let pass = f.password.as_str();
        match cmd {
            Login => {
                ensure!(
                    !f.user.is_empty() && !f.account.is_empty(),
                    "请输入用户名和密码"
                );
                if c.local_path.is_some() {
                    ensure!(c.username == f.user, "请先退出当前账号");
                }
                if let Err(wait) = self.auth_limiter.check("cloud:login") {
                    anyhow::bail!(
                        "{}",
                        super::AuthRateLimiter::format_lockout_zh("账号登录", wait)
                    );
                }
                self.set_transition_stage("正在验证账号凭据…");
                let (cl, k, secret, owner) =
                    match CloudClient::sign_in(&c.server, &f.user, &f.account, &f.name) {
                        Ok(ok) => {
                            self.auth_limiter.record_success("cloud:login");
                            ok
                        }
                        Err(e) => {
                            self.set_transition_stage("");
                            if e.to_string() == "用户名或密码不正确"
                                && let Some(lock_secs) =
                                    self.auth_limiter.record_decrypt_failure("cloud:login")
                            {
                                anyhow::bail!(
                                    "{}",
                                    super::AuthRateLimiter::format_lockout_zh(
                                        "账号登录",
                                        lock_secs
                                    )
                                );
                            }
                            return Err(e);
                        }
                    };
                self.set_transition_stage("正在初始化加密云端空间…");
                let id = k.header.id.clone();
                let cache = cache_root(&c.server, &f.user, &id)?;
                let prepare = || -> Result<(Vault, Option<Desktop>)> {
                    if c.local_path.is_some() {
                        ensure!(cache == *path, "账号空间已变更，已保留旧缓存");
                    }
                    fs::create_dir_all(cache.parent().unwrap())?;
                    let local = c.local_path.as_ref().unwrap_or(path);
                    let base = cache.parent().unwrap().canonicalize()?;
                    ensure!(
                        !base.starts_with(local.canonicalize()?)
                            && !local.canonicalize()?.starts_with(&base),
                        "本地笔记目录与云端缓存不能嵌套"
                    );
                    let next = Vault::open_cache(&cache, k)?;
                    credentials::store(&format!("cache-{id}"), secret.as_bytes())?;
                    cl.persist()?;
                    let desktop = if c.local_path.is_none() {
                        Desktop::prepare(&next, &CloudVault::connect(&c.server, &id)?)?
                    } else {
                        None
                    };
                    Ok((next, desktop))
                };
                let (next, desktop) = match prepare() {
                    Ok(v) => v,
                    Err(e) => {
                        self.set_transition_stage("");
                        let _ = cl.end_session();
                        return Err(e);
                    }
                };
                let mut old = self.vault.write().unwrap();
                ensure!(old.root() == path, "笔记目录已更改，请重新登录");
                self.update_settings(|cfg| {
                    let from_scope = mynote_core::app_lock::scope(cfg);
                    let switching_from_local = cfg.local_path.is_none();
                    if switching_from_local {
                        cfg.profiles.insert(path.clone(), cfg.backup.clone());
                        cfg.local_path = Some(path.clone());
                        cfg.local_order = std::mem::take(&mut cfg.folder_order);
                        cfg.local_desktop = Some((
                            std::mem::take(&mut cfg.shortcuts),
                            std::mem::take(&mut cfg.desktop_cards),
                            cfg.lock_minutes,
                        ));
                        cfg.lock_minutes = 5;
                        if let Some(profile) = desktop {
                            profile.apply(cfg);
                        }
                        cfg.backup = cfg.profiles.get(&cache).cloned().unwrap_or_default();
                    }
                    cfg.username = f.user;
                    cfg.account_owner = owner;
                    cfg.vault_path = cache.clone();
                    cfg.secure = true;
                    cfg.encrypted_backup = true;
                    cfg.linked.insert(cache, id);
                    if switching_from_local {
                        let to_scope = mynote_core::app_lock::scope(cfg);
                        cfg.switch_api_space(&from_scope, &to_scope);
                    }
                })?;
                old.lock();
                self.clear_unlocked_passwords();
                *old = next;
                self.sync_app_lock_for_space(&self.config.read().unwrap().clone());
                self.vault_signal("vault_changed");
                drop(old);
                self.api_log.write().unwrap().clear();
                // Wait for full cloud sync to finish before returning & revealing the main workspace.
                self.set_transition_stage("正在同步全部云端笔记与附件…");
                let initial_sync =
                    self.execute_reporting(Sync(false), Form::default(), &mut |count| {
                        self.set_transition_stage(format!(
                            "正在同步笔记与附件，已校验 {count} 个加密对象…"
                        ));
                    });
                self.set_transition_stage("");
                out.switched = true;
                out.sync_complete = initial_sync
                    .as_ref()
                    .is_ok_and(|result| result.sync_complete);
                message = match initial_sync {
                    Ok(_) if out.sync_complete => "已登录并同步完成".into(),
                    Ok(status) => format!("已登录，{}", status.message),
                    Err(_) if c.paused.contains(&self.config.read().unwrap().vault_path) => {
                        "已登录，同步已暂停".into()
                    }
                    Err(_) => "已登录，云端同步稍后将自动重试".into(),
                };
            }
            Logout => {
                if let Some(local) = c.local_path.as_ref() {
                    self.set_transition_stage("正在同步未保存的云端更改…");
                    let id = cache_id(&c)?;
                    ensure!(
                        local.is_dir()
                            && (!c.secure_paths.contains(local) || secure_vault::is_secure(local)),
                        "原本地目录不可用，请先恢复该目录"
                    );
                    verify_link(&c, local)?;
                    let next = Vault::open(local.clone())?;
                    let synced = !c.paused.contains(path)
                        && self.execute(Sync(false), Form::default()).is_ok();
                    self.set_transition_stage("正在安全清理云端缓存并切回本地…");
                    let mut old = self.vault.write().unwrap();
                    ensure!(old.root() == path, "空间已更改");
                    let clean =
                        synced
                            && !old.locked()
                            && (|| -> Result<bool> {
                                let mut db = SyncEngine::open(&path.join("state.sqlite"), id)?;
                                db.stage(&mut old, false)?;
                                let counts = db.counts()?;
                                Ok(counts.pending == 0
                                    && counts.incoming == 0
                                    && counts.conflicts == 0)
                            })()
                            .unwrap_or(false);
                    if !clean {
                        Desktop::retain(&c, &old)?;
                    }
                    self.update_settings(return_local)?;
                    old.lock();
                    self.clear_unlocked_passwords();
                    *old = next;
                    self.sync_app_lock_for_space(&self.config.read().unwrap().clone());
                    self.vault_signal("vault_changed");
                    drop(old);
                    self.api_log.write().unwrap().clear();
                    out.switched = true;
                    let remote = client().and_then(|cl| cl.end_session());
                    let forgot = CloudClient::forget_url(&c.server).is_ok()
                        & credentials::store(&format!("cache-{id}"), b"revoked").is_ok();
                    let cleared = clean && remove_cache(&c).is_ok();
                    self.set_transition_stage("");
                    message = if !forgot {
                        "已退出，请检查系统凭据存储"
                    } else if !cleared {
                        "已退出，保留加密缓存。请再次登录原账号完成同步。"
                    } else if remote.is_err() {
                        "本机已退出，远程会话未确认撤销"
                    } else {
                        "已退出，已返回本地笔记"
                    }
                    .into();
                } else {
                    self.set_transition_stage("正在退出云端会话…");
                    client()?.logout()?;
                    self.update_settings(|cfg| cfg.username.clear())?;
                    self.set_transition_stage("");
                    message = "已退出".into();
                }
            }
            AddMember => {
                ensure!(c.account_owner, "只有管理员可以创建账号");
                client()?.create_member(&f.member, &f.account)?;
                message = "账号已创建，新账号有独立的云端空间".into();
            }
            AccountPassword => {
                let cl = client()?;
                if c.local_path.is_some() {
                    ensure!(!pass.is_empty(), "请输入当前密码");
                    ensure!(
                        f.account.chars().count() >= 10 && f.account.as_str() != pass,
                        "新密码至少 10 个字符，且不能与当前密码相同"
                    );
                    cl.confirm_password(&c.server, &c.username, pass)?;
                    let mut keys = secure_vault::header(path)?.unlock(&cache_secret(&c)?)?;
                    let secret = cl.change_home_password(&c.username, &f.account, &mut keys)?;
                    self.vault.read().unwrap().adopt_header(keys.header)?;
                    credentials::store(&format!("cache-{}", cache_id(&c)?), secret.as_bytes())?;
                } else {
                    cl.change_password(&c.username, &f.account)?;
                }
                message = "密码已更新，其他设备需重新登录".into();
            }
            Devices | Revoke(_) => {
                let cl = client()?;
                if let Revoke(id) = cmd {
                    cl.revoke(&id)?;
                }
                out.devices = inspect(&cl)?;
                message = String::new();
            }
            Pause => {
                message = "已更新同步设置".into();
                self.update_settings(|c| {
                    if c.paused.contains(path) {
                        c.paused.retain(|v| v != path)
                    } else {
                        c.paused.push(path.clone())
                    }
                })?;
            }
            Switch | RestoreCopy(_) => {
                ensure!(
                    c.local_path.is_none() || matches!(cmd, RestoreCopy(_)),
                    "请先退出云端账号"
                );
                let v = self.vault.read().unwrap();
                let dest = &f.folder;
                ensure!(
                    !dest.canonicalize()?.starts_with(path.canonicalize()?)
                        && !path.canonicalize()?.starts_with(dest.canonicalize()?),
                    "不能嵌套笔记库"
                );
                let next = match cmd {
                    Switch => {
                        ensure!(
                            !c.secure_paths.contains(dest) || secure_vault::is_secure(dest),
                            "安全库文件缺失，拒绝作为普通库打开"
                        );
                        verify_link(&c, dest)?;
                        Vault::open(dest.clone())?
                    }
                    RestoreCopy(job) => {
                        use super::backup::Job;
                        use mynote_core::backup::BackupProvider;
                        ensure!(fs::read_dir(dest)?.next().is_none(), "请选择空目录");
                        let data = match job {
                            Job::Restore(name)
                                if c.backup.provider == mynote_core::BackupProviderKind::Cloud =>
                            {
                                CloudVault::connect(&c.server, linked.context("请先连接云端库")?)?
                                    .download(&name)?
                            }
                            Job::Restore(name) => {
                                mynote_core::backup::download_backup(&c.backup, path, &name)?
                            }
                            Job::Import(file) => fs::read(file)?,
                            _ => anyhow::bail!("不支持的快照"),
                        };
                        if data.starts_with(b"MyNoteBackup") {
                            let h = snapshot::split(&data)?.0;
                            let tree = if pass.is_empty() {
                                engine::with_keys(&v, |k| snapshot::decrypt(&data, k))?
                            } else {
                                snapshot::decrypt(
                                    &data,
                                    &h.unlock(pass).or_else(|_| h.recover(pass))?,
                                )?
                            };
                            let (k, code) = KeyManager::create(VaultMode::Secure, &f.new)?;
                            out.code = Some(code);
                            Vault::create_secure(dest, k, &tree)?
                        } else {
                            mynote_core::restore_backup_archive(&data, dest)?;
                            Vault::open(dest.clone())?
                        }
                    }
                    _ => unreachable!(),
                };
                drop(v);
                if c.local_path.is_none() {
                    self.switch(next)?;
                    out.switched = true;
                }
                message = "已完成".into();
            }
            Unlock => {
                if let Err(wait) = self.auth_limiter.check("vault:unlock") {
                    anyhow::bail!(
                        "{}",
                        super::AuthRateLimiter::format_lockout_zh("安全库解锁", wait)
                    );
                }
                match self.vault.read().unwrap().unlock(pass) {
                    Ok(()) => {
                        self.auth_limiter.record_success("vault:unlock");
                        out.refresh = true;
                        message = "已解锁".into();
                    }
                    Err(e) => {
                        if let Some(lock_secs) =
                            self.auth_limiter.record_decrypt_failure("vault:unlock")
                        {
                            anyhow::bail!(
                                "{}",
                                super::AuthRateLimiter::format_lockout_zh("安全库解锁", lock_secs)
                            );
                        }
                        return Err(e);
                    }
                }
            }
            Recover => {
                ensure!(c.secure && c.local_path.is_none(), "请先选择旧版加密库");
                ensure!(f.new.chars().count() >= 10, "新主密码至少 10 个字符");
                if let Err(wait) = self.auth_limiter.check("vault:recover") {
                    anyhow::bail!(
                        "{}",
                        super::AuthRateLimiter::format_lockout_zh("恢复密钥验证", wait)
                    );
                }
                // rewrap installs the unlocked store and rotates the recovery code atomically.
                let recovered = self.vault.write().unwrap().rewrap(pass, &f.new, true, true);
                match recovered {
                    Ok(code) => {
                        self.auth_limiter.record_success("vault:recover");
                        out.code = code;
                        out.refresh = true;
                        message = "已恢复，请离线保存新的恢复密钥".into();
                    }
                    Err(e) => {
                        if let Some(lock_secs) =
                            self.auth_limiter.record_decrypt_failure("vault:recover")
                        {
                            anyhow::bail!(
                                "{}",
                                super::AuthRateLimiter::format_lockout_zh(
                                    "恢复密钥验证",
                                    lock_secs
                                )
                            );
                        }
                        return Err(e);
                    }
                }
            }
            Sync(_) | Verify | Acknowledge | RotateWriter => {
                let id = linked.context("尚未连接云端库")?;
                let base = config_file_path().parent().unwrap().join("sync");
                fs::create_dir_all(&base)?;
                let key = mynote_sync::protocol::digest(
                    format!(
                        "{}:{id}:{}:{}",
                        c.server,
                        path.display(),
                        c.replicas.get(path).map_or("", String::as_str)
                    )
                    .as_bytes(),
                );
                let db_path = if c.local_path.is_some() {
                    cache_id(&c)?;
                    path.join("state.sqlite")
                } else {
                    base.join(format!("{key}.sqlite"))
                };
                let mut db = SyncEngine::open(&db_path, id)?;
                let meter = self.transfer.clone();
                let counts = db.counts()?;
                *meter.lock().unwrap() = Meter {
                    root: path.clone(),
                    report: Some(counts),
                    ..Default::default()
                };
                db.watch(move |e| meter.lock().unwrap().record(e));
                if matches!(cmd, Verify) {
                    db.verify_queue()?
                }
                if matches!(cmd, Acknowledge) {
                    db.acknowledge()?;
                }
                ensure!(!c.paused.contains(path), "已暂停同步");
                verify_link(&c, path)?;
                let remote = match CloudVault::connect(&c.server, id) {
                    Ok(r) => r,
                    Err(e) => {
                        let mut v = self.vault.write().unwrap();
                        if v.root() == path && !v.locked() {
                            let staged = db.stage(&mut v, matches!(cmd, Sync(true)))?;
                            self.transfer.lock().unwrap().report = Some(staged);
                        }
                        return Err(e);
                    }
                };
                let profile = if c.local_path.is_some() && !self.vault.read().unwrap().locked() {
                    self.sync_desktop(&c, &remote, matches!(cmd, RotateWriter))
                } else {
                    Ok(())
                };
                let r = db.run_with_progress(
                    &self.vault,
                    path,
                    &remote,
                    matches!(cmd, Sync(true)),
                    progress,
                )?;
                let conflicts = if r.conflicts > 0 {
                    let vault = self.vault.read().unwrap();
                    if vault.root() == c.vault_path && !vault.locked() {
                        db.note_conflicts(&vault).unwrap_or_default()
                    } else {
                        Vec::new()
                    }
                } else {
                    Vec::new()
                };
                {
                    let mut meter = self.transfer.lock().unwrap();
                    meter.report = Some(r.clone());
                    meter.note_conflicts = conflicts;
                }
                profile?;
                out.refresh = r.changed;
                if c.local_path.is_none() && !self.vault.read().unwrap().locked() {
                    let h = remote
                        .client
                        .vaults()?
                        .into_iter()
                        .find(|h| &h.id == id)
                        .context("云端库不可用")?;
                    let local = if c.secure {
                        secure_vault::header(path)?
                    } else {
                        engine::plain_header(path)?
                    };
                    if h.generation > local.generation {
                        if c.secure {
                            self.vault.read().unwrap().adopt_header(h)?;
                        } else {
                            let mut k = KeyManager::load_plain(local)?;
                            k.check_header(&h)?;
                            k.header = h;
                            engine::remember(path, &k)?;
                        }
                    } else if h.generation < local.generation {
                        let k = engine::with_keys(&self.vault.read().unwrap(), |k| {
                            k.check_header(&h)?;
                            Ok(CloudClient::envelope(k))
                        })?;
                        remote.client.upload_envelope(id, k)?;
                    } else {
                        ensure!(h == local, "两台设备同时更改主密码，请保留恢复密钥并核对");
                    }
                }
                out.sync_complete = r.incoming == 0 && r.pending == 0 && r.conflicts == 0;
                message = if out.sync_complete {
                    "已同步".into()
                } else {
                    format!(
                        "{} · 待上传 {} · 待下载 {} · 冲突 {}",
                        if r.incoming > 0 {
                            "等待解锁"
                        } else if r.conflicts > 0 {
                            "请查看冲突副本"
                        } else {
                            "待同步"
                        },
                        r.pending,
                        r.incoming,
                        r.conflicts
                    )
                };
            }
        }
        out.message = message;
        Ok(out)
    }
}

// Never recursively delete a selected directory. Only discard our own cache files.
fn remove_cache(c: &AppConfig) -> Result<()> {
    let id = cache_id(c)?;
    let path = &c.vault_path;
    ensure!(
        secure_vault::header(path)?.id == id
            && path.canonicalize()? == path.parent().unwrap().canonicalize()?.join(id),
        "缓存位置不匹配"
    );
    let mut files = vec![];
    for entry in fs::read_dir(path)? {
        let e = entry?;
        let name = e.file_name().to_string_lossy().into_owned();
        if matches!(name.as_str(), "objects" | "assets" | "trash") {
            ensure!(
                e.file_type()?.is_dir()
                    && e.path().canonicalize()? == path.canonicalize()?.join(name),
                "缓存子目录异常"
            );
            for f in fs::read_dir(e.path())? {
                let f = f?;
                ensure!(
                    f.file_type()?.is_file()
                        && f.file_name()
                            .to_string_lossy()
                            .strip_suffix(".enc")
                            .is_some_and(valid_id),
                    "非缓存文件"
                );
                files.push(f.path());
            }
        } else {
            ensure!(
                e.file_type()?.is_file()
                    && matches!(
                        name.as_str(),
                        "index.enc"
                            | "vault.meta"
                            | "desktop-base.enc"
                            | "desktop-pending.enc"
                            | "window.json"
                            | "state.sqlite"
                            | "state.sqlite-shm"
                            | "state.sqlite-wal"
                    ),
                "非缓存文件"
            );
            files.push(e.path());
        }
    }
    // Detach first so interruption during cleanup can never cause a half-empty replica to sync.
    let retired = path.with_file_name(format!("discard-{}", mynote_core::key_manager::id()));
    fs::rename(path, &retired)?;
    for file in files {
        fs::remove_file(retired.join(file.strip_prefix(path)?))?;
    }
    for dir in ["objects", "assets", "trash"] {
        fs::remove_dir(retired.join(dir))?;
    }
    fs::remove_dir(retired)?;
    Ok(())
}
pub(super) fn verify_link(c: &AppConfig, path: &std::path::Path) -> Result<()> {
    if let Some(id) = c.linked.get(path) {
        let header = if secure_vault::is_secure(path) {
            secure_vault::header(path)?
        } else {
            engine::plain_header(path)?
        };
        ensure!(&header.id == id, "关联目录已被替换，拒绝传播删除或写入");
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn recovery_rotates_code_and_leaves_vault_unlocked() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("secure");
    let (key, code) = KeyManager::create(VaultMode::Secure, "old-password")?;
    let vault = Vault::create_secure(&path, key, &Default::default())?;
    vault.lock();
    let backend = AppBackend::new(
        AppConfig {
            vault_path: path.clone(),
            secure: true,
            ..Default::default()
        },
        vault,
    );
    let recover = |password: &str| {
        backend.execute(
            Command::Recover,
            Form {
                password: Zeroizing::new(code.clone()),
                new: Zeroizing::new(password.into()),
                ..Default::default()
            },
        )
    };
    assert!(recover("").is_err());
    assert!(backend.vault.read().unwrap().locked());
    let next = recover("new-password")?.code.unwrap();
    assert_ne!(code, next);
    assert!(!backend.vault.read().unwrap().locked());
    let header = secure_vault::header(&path)?;
    assert!(header.recover(&code).is_err());
    header.recover(&next)?;
    Vault::open(path)?.unlock("new-password")?;
    Ok(())
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "requires fresh local worker at port 8814 or MYNOTE_TEST_PORT"]
fn desktop_switch() -> Result<()> {
    use mynote_core::{CreateNoteInput, SearchFilter};
    let port = std::env::var("MYNOTE_TEST_PORT")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(8814);
    let url = format!("http://127.0.0.1:{port}");
    let url = url.as_str();
    let user = "test-account";
    let pw = "test-account-password";
    let local = tempfile::tempdir()?;
    let path = local.path().to_path_buf();
    let cfg = AppConfig {
        api_enabled: true,
        api_opt_in: true,
        lock_minutes: 11,
        folder_order: vec!["local".into()],
        server: url.into(),
        vault_path: path.clone(),
        ..Default::default()
    };
    let note = |title: &str| CreateNoteInput {
        title: Some(title.into()),
        body: Some(format!("Body of {title}")),
        ..Default::default()
    };
    let vault = Vault::open(path.clone())?;
    let original = vault.create_note(note("local only"))?;
    let backend = AppBackend::new(cfg, vault);
    CloudClient::login(
        url,
        user,
        pw,
        "local-only-fixture-for-integration-tests",
        "init",
    )?
    .logout()?;
    let login = |name: &str| {
        backend.execute(
            Command::Login,
            Form {
                user: name.into(),
                account: Zeroizing::new(pw.to_owned()),
                name: "test".into(),
                ..Default::default()
            },
        )
    };
    let local_token = backend.config.read().unwrap().api_token.clone();
    login(user)?;
    let sync = || backend.execute(Command::Sync(false), Form::default());
    sync()?;
    // Cloud space starts with API disabled and its own isolated token, and can be enabled independently.
    assert!(!backend.config.read().unwrap().local_api());
    assert_ne!(backend.config.read().unwrap().api_token, local_token);
    backend.set_api_enabled(true)?;
    assert!(backend.config.read().unwrap().local_api());
    let mcp_info = backend.get_mcp_info();
    assert!(mcp_info.stdio_config_json.contains("--cloud"));
    assert!(mcp_info.stdio_config_json.contains("MYNOTE_MCP_TOKEN"));
    assert!(mcp_info.stdio_config_json.contains("MYNOTE_CLOUD_KEY"));
    assert!(mcp_info.http_config_json.contains("X-MyNote-Vault"));
    desktop::check_two_devices(&backend, url, user, pw)?;
    backend.update_settings(|c| {
        assert_eq!(c.lock_minutes, 5);
        assert!(c.folder_order.is_empty());
        c.folder_order = vec!["account a".into()];
        c.shortcuts.new_note = "ctrl-alt-m".into();
        c.lock_minutes = 13;
    })?;
    let workspace = {
        let v = backend.vault.read().unwrap();
        let path = v.data_dir()?.join("workspace.enc");
        fs::create_dir_all(path.parent().unwrap())?;
        let ws = v.with_keys(|k| {
            k.seal(
                "desktop-workspace",
                &k.header.id,
                br##"{"reminders":{"alarm-a":{"target":{"Note":"a"},"due":1900000000000,"repeat":1,"lead":10,"snooze":null}},"smart_searches":["#project-a"],"searches":["account-a-only"],"widths":[221,308],"capture_destination":{"Folder":"account a"},"tabs":[{"id":"a","pinned":false,"temporary":false,"back":[],"forward":[]},{"id":"b","pinned":false,"temporary":false,"back":[],"forward":[],"side":{"first":true,"preview":false,"ratio":0.375}}],"active":0}"##,
            )
        })?;
        fs::write(&path, ws)?;
        path
    };
    let cache = backend.vault.read().unwrap().root().to_owned();
    let id = {
        let v = backend.vault.read().unwrap();
        assert!(v.list_notes(&SearchFilter::default())?.is_empty());
        let n = v.create_note(note("private note"))?;
        v.encrypt_note(&n.id, "note-password")?;
        let mut draft = v.decrypt_note_content(&n.id, "note-password", false)?;
        draft.encrypted = true;
        draft.body = "unsaved fixture".into();
        v.checkpoint_draft(&draft, Some("note-password"), "test")?;
        n.id
    };
    let c = backend.config.read().unwrap().clone();
    let disk = Vault::open(cache.clone())?;
    assert!(disk.locked());
    disk.unlock(&cache_secret(&c)?)?;
    assert!(disk.get_note(&id)?.encrypted);
    drop(disk);
    let other = "account-b";
    backend.execute(
        Command::AddMember,
        Form {
            member: other.into(),
            account: Zeroizing::new(pw.to_owned()),
            ..Default::default()
        },
    )?;
    let logout = || backend.execute(Command::Logout, Form::default());
    logout()?;
    assert!(!cache.exists());
    assert_eq!(
        backend.vault.read().unwrap().get_note(&original.id)?.title,
        "local only"
    );
    fs::remove_file(&workspace)?;
    let history_path = workspace
        .parent()
        .unwrap()
        .join("history")
        .join(mynote_sync::protocol::digest(id.as_bytes()));
    fs::remove_file(&history_path)?;
    {
        let local = backend.config.read().unwrap();
        assert_eq!(local.folder_order, ["local"]);
        assert!(local.local_api() && local.cloud_writer.is_empty());
        assert_eq!(local.api_token, local_token);
        assert_eq!(local.lock_minutes, 11);
    }
    use mynote_core::key_manager::capture::Writer;
    let writer = Writer::parse(&c.cloud_writer)?;
    let envelope = writer.encrypt(note("closed desktop"))?;
    let http = reqwest::blocking::Client::new();
    let send = |bearer: String| {
        http.post(format!("{url}/v1/notes"))
            .bearer_auth(bearer)
            .json(&envelope)
            .send()
    };
    assert_eq!(send("invalid".into())?.status(), 401);
    let mut corrupt = writer.encrypt(note("unauthenticated"))?;
    corrupt.id = mynote_core::key_manager::id();
    assert!(
        http.post(format!("{url}/v1/notes"))
            .bearer_auth(writer.bearer())
            .json(&corrupt)
            .send()?
            .status()
            .is_success()
    );
    assert_eq!(
        http.post(format!("{url}/v1/notes"))
            .bearer_auth(writer.bearer())
            .json(&note("plaintext"))
            .send()?
            .status(),
        401
    );
    assert!(send(writer.bearer())?.status().is_success());
    assert!(send(writer.bearer())?.status().is_success());
    login(other)?;
    sync()?;
    let b = backend.config.read().unwrap().clone();
    assert_ne!(b.cloud_writer, c.cloud_writer);
    assert_ne!(
        backend
            .vault
            .read()
            .unwrap()
            .data_dir()?
            .join("workspace.enc"),
        workspace
    );
    assert!(b.folder_order.is_empty());
    {
        let v = backend.vault.read().unwrap();
        let path = v.data_dir()?.join("workspace.enc");
        if path.exists() {
            let bytes =
                v.with_keys(|k| k.open("desktop-workspace", &k.header.id, &fs::read(path)?))?;
            let ws = serde_json::from_slice::<serde_json::Value>(&bytes)?;
            assert!(ws["reminders"].get("alarm-a").is_none());
            assert!(!ws.to_string().contains("account-a-only"));
        }
    }
    assert_eq!(
        send(Writer::parse(&b.cloud_writer)?.bearer())?.status(),
        401
    );
    assert!(
        backend
            .vault
            .read()
            .unwrap()
            .list_notes(&SearchFilter::default())?
            .is_empty()
    );
    logout()?;
    login(user)?;
    sync()?;
    {
        let v = backend.vault.read().unwrap();
        let a = backend.config.read().unwrap();
        assert_eq!(a.shortcuts.new_note, "ctrl-alt-m");
        assert_eq!(a.folder_order, ["account a"]);
        assert_eq!(a.lock_minutes, 13);
        let bytes =
            v.with_keys(|k| k.open("desktop-workspace", &k.header.id, &fs::read(&workspace)?))?;
        let restored = serde_json::from_slice::<serde_json::Value>(&bytes)?;
        assert_eq!(restored["reminders"]["alarm-a"]["lead"], 10);
        assert_eq!(restored["smart_searches"][0], "#project-a");
        assert_eq!(restored["searches"][0], "account-a-only");
        assert_eq!(restored["widths"][1], 308);
        assert_eq!(restored["capture_destination"]["Folder"], "account a");
        assert_eq!(restored["tabs"][1]["side"]["ratio"], 0.375);
        assert_eq!(
            v.get_note(&format!("capture-{}", envelope.id))?.title,
            "closed desktop"
        );
        assert_eq!(
            send(writer.bearer())?.json::<serde_json::Value>()?["status"],
            "merged"
        );
        assert!(
            v.revisions(&id, Some("note-password"))?
                .iter()
                .any(|r| r.body == "unsaved fixture")
        );
        assert!(v.decrypt_note_content(&id, "wrong", false).is_err());
        assert!(
            v.decrypt_note_content(&id, "note-password", false)?
                .body
                .contains("Body of private note")
        );
        v.create_note(note("offline"))?;
    }
    backend.execute(Command::RotateWriter, Form::default())?;
    assert_eq!(send(writer.bearer())?.status(), 401);
    backend.execute(Command::Pause, Form::default())?;
    logout()?;
    assert!(cache.exists());
    login(user)?;
    assert!(sync().is_err(), "restore pause must survive logout");
    backend.execute(Command::Pause, Form::default())?;
    sync()?;
    assert_eq!(
        backend
            .vault
            .read()
            .unwrap()
            .list_notes(&SearchFilter::default())?
            .len(),
        3
    );
    let change = |old: &str| {
        backend.execute(
            Command::AccountPassword,
            Form {
                password: Zeroizing::new(old.into()),
                account: Zeroizing::new("test-change-password".into()),
                ..Default::default()
            },
        )
    };
    assert!(change("wrong").is_err());
    change(pw)?;
    logout()?;
    assert!(!cache.exists());
    assert_eq!(backend.config.read().unwrap().vault_path, path);
    backend.execute(
        Command::Login,
        Form {
            user: user.into(),
            account: Zeroizing::new("test-change-password".into()),
            name: "test-2".into(),
            ..Default::default()
        },
    )?;
    sync()?;
    assert!(backend.vault.read().unwrap().get_note(&id)?.encrypted);
    logout()?;
    Ok(())
}

#[test]
fn sign_in_only_uses_the_configured_production_domain() {
    let mut cfg = AppConfig::default();
    assert!(select_service(&mut cfg));
    assert_eq!(cfg.server, "https://mynote.demoo.org");
    cfg.username = "sample".into();
    assert!(!select_service(&mut cfg));
    assert_eq!(cfg.username, "sample");

    let local = cfg.vault_path.clone();
    cfg.server = "https://other.example.org".into();
    cfg.local_path = Some(local.clone());
    cfg.vault_path = "unrelated-cache".into();
    cfg.account_owner = true;
    assert!(select_service(&mut cfg));
    assert_eq!(cfg.server, SERVICE);
    assert_eq!(cfg.vault_path, local);
    assert!(cfg.local_path.is_none() && cfg.username.is_empty() && !cfg.account_owner);
}
