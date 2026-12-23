//! Only explicitly portable preferences enter the end-to-end encrypted profile.
//! Device tokens, local paths and backup credentials never enter this object.
pub(super) mod merge;
mod records;
use super::*;
use mynote_core::{
    config::{DesktopCardState, ShortcutConfig},
    key_manager::{
        capture::{Envelope, Writer},
        id,
    },
};
use mynote_sync::{Remote, protocol::digest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Desktop {
    shortcuts: ShortcutConfig,
    desktop_cards: Vec<DesktopCardState>,
    folder_order: Vec<String>,
    lock_minutes: u32,
    records: records::Records,
    workspace: Option<Value>,
    window: Option<[f32; 4]>,
}

impl Desktop {
    fn read(c: &AppConfig, v: &Vault) -> Result<Self> {
        ensure!(
            c.vault_path == v.root() && c.local_path.is_some(),
            "空间已切换"
        );
        let path = v.data_dir()?.join("workspace.enc");
        let mut workspace = if path.try_exists()? {
            let bytes = fs::read(path)?;
            Some(v.with_keys(|k| {
                Ok(serde_json::from_slice(&k.open(
                    "desktop-workspace",
                    &k.header.id,
                    &bytes,
                )?)?)
            })?)
        } else {
            None
        };
        if let Some(ws) = &mut workspace {
            merge::canonical_workspace(ws);
        }
        let window = fs::read(c.window_path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        Ok(Self {
            shortcuts: c.shortcuts.clone(),
            desktop_cards: c.desktop_cards.clone(),
            folder_order: c.folder_order.clone(),
            lock_minutes: c.lock_minutes,
            records: Default::default(),
            workspace,
            window,
        })
    }
    pub(super) fn apply(mut self, c: &mut AppConfig) {
        self.shortcuts.normalize_all();
        c.shortcuts = self.shortcuts;
        c.desktop_cards = self.desktop_cards;
        c.folder_order = self.folder_order;
        c.lock_minutes = self.lock_minutes;
    }
    fn encode(&self, v: &Vault, domain: &str) -> Result<Vec<u8>> {
        v.with_keys(|k| k.seal(domain, &k.header.id, &serde_json::to_vec(self)?))
    }
    fn decode(v: &Vault, bytes: Vec<u8>, h: &str) -> Result<Self> {
        ensure!(digest(&bytes) == h, "云端布局校验失败");
        v.with_keys(|k| {
            Ok(serde_json::from_slice(&k.open(
                "desktop-profile",
                &k.header.id,
                &bytes,
            )?)?)
        })
    }
    pub(super) fn prepare(v: &Vault, remote: &CloudVault) -> Result<Option<Self>> {
        let pending = v.root().join("desktop-pending.enc");
        if pending.try_exists()? {
            return v.with_keys(|k| {
                Ok(Some(serde_json::from_slice(&k.open(
                    "desktop-pending",
                    &k.header.id,
                    &fs::read(pending)?,
                )?)?))
            });
        }
        let head = remote.desktop()?;
        let Some(h) = head["profile"].as_str() else {
            return Ok(None);
        };
        let mut desktop = Self::decode(v, remote.fetch(h)?, h)?;
        if let Some(ws) = &mut desktop.workspace {
            merge::canonical_workspace(ws);
        }
        records::restore(v, remote, &desktop.records)?;
        if let Some(workspace) = &desktop.workspace {
            let path = v.data_dir()?.join("workspace.enc");
            fs::create_dir_all(path.parent().unwrap())?;
            let bytes = v.with_keys(|k| {
                k.seal(
                    "desktop-workspace",
                    &k.header.id,
                    &serde_json::to_vec(workspace)?,
                )
            })?;
            secure_vault::atomic(&path, &bytes)?;
        }
        if let Some(bounds) = desktop.window {
            secure_vault::atomic(&v.root().join("window.json"), &serde_json::to_vec(&bounds)?)?;
        }
        desktop.baseline(v, h)?;
        Ok(Some(desktop))
    }
    fn baseline(&self, v: &Vault, hash: &str) -> Result<()> {
        let bytes = v.with_keys(|k| {
            k.seal(
                "desktop-baseline",
                &k.header.id,
                &serde_json::to_vec(&(hash, self))?,
            )
        })?;
        secure_vault::atomic(&v.root().join("desktop-base.enc"), &bytes)
    }
    pub(super) fn retain(c: &AppConfig, v: &Vault) -> Result<()> {
        if !v.locked() {
            let bytes = Self::read(c, v)?.encode(v, "desktop-pending")?;
            secure_vault::atomic(&v.root().join("desktop-pending.enc"), &bytes)?;
        }
        Ok(())
    }
}

impl AppBackend {
    fn receive_desktop(
        &self,
        c: &AppConfig,
        remote: &CloudVault,
        local: &Desktop,
        profile: &Desktop,
    ) -> Result<()> {
        records::pull(self, c, remote, &local.records, &profile.records)?;
        // No network calls while the vault/config locks are held. Recheck
        // the space and retain edits made while requests were in flight.
        // Workspace checkpoints hold a shared vault lock while writing.
        // Exclude them until the new workspace is committed.
        #[expect(clippy::readonly_write_lock)]
        let v = self.vault.write().unwrap();
        ensure!(v.root() == c.vault_path && !v.locked(), "空间已切换");
        if local.folder_order != profile.folder_order
            || local.shortcuts != profile.shortcuts
            || local.desktop_cards != profile.desktop_cards
            || local.lock_minutes != profile.lock_minutes
        {
            let mut cards_changed = false;
            self.edit_preferences(&c.vault_path, |live| {
                if live.folder_order == local.folder_order {
                    live.folder_order.clone_from(&profile.folder_order);
                }
                if live.shortcuts == local.shortcuts {
                    live.shortcuts.clone_from(&profile.shortcuts);
                    live.shortcuts.normalize_all();
                }
                if live.desktop_cards == local.desktop_cards {
                    cards_changed = live.desktop_cards != profile.desktop_cards;
                    live.desktop_cards.clone_from(&profile.desktop_cards);
                }
                if live.lock_minutes == local.lock_minutes {
                    live.lock_minutes = profile.lock_minutes;
                }
            })?;
            if cards_changed {
                let _ =
                    self.card_action_tx
                        .send(crate::backend::CardToMainAction::RemoteCardsChanged(
                            c.vault_path.clone(),
                            local.desktop_cards.clone(),
                        ));
            }
        }
        if local.workspace != profile.workspace
            && let Some(next) = &profile.workspace
        {
            let before = local.workspace.as_ref().unwrap_or(&Value::Null);
            let live = Desktop::read(c, &v)?.workspace.unwrap_or(Value::Null);
            let after = merge::workspace(before, &live, next);
            if live != after {
                let bytes = v.with_keys(|k| {
                    k.seal(
                        "desktop-workspace",
                        &k.header.id,
                        &serde_json::to_vec(&after)?,
                    )
                })?;
                let path = v.data_dir()?.join("workspace.enc");
                fs::create_dir_all(path.parent().unwrap())?;
                secure_vault::atomic(&path, &bytes)?;
                let _ =
                    self.card_action_tx
                        .send(crate::backend::CardToMainAction::WorkspaceChanged(
                            c.vault_path.clone(),
                            Box::new((live, after)),
                        ));
            }
        }
        if local.window != profile.window
            && let Some(bounds) = profile.window
        {
            let current = fs::read(c.window_path())
                .ok()
                .and_then(|b| serde_json::from_slice::<[f32; 4]>(&b).ok());
            if current == local.window {
                secure_vault::atomic(&c.window_path(), &serde_json::to_vec(&bounds)?)?;
            }
        }
        Ok(())
    }

    pub(super) fn sync_desktop(
        &self,
        c: &AppConfig,
        remote: &CloudVault,
        rotate: bool,
    ) -> Result<()> {
        ensure!(c.local_path.is_some(), "本地空间不参与账号布局同步");
        let mut head = remote.desktop()?;
        let epoch = if rotate {
            id()
        } else {
            head["epoch"].as_str().map(str::to_owned).unwrap_or_else(id)
        };
        let (writer, mut local, base) = {
            let v = self.vault.read().unwrap();
            ensure!(v.root() == c.vault_path, "空间已切换");
            let path = v.root().join("desktop-base.enc");
            let mut base: Option<(String, Value)> = if path.try_exists()? {
                Some(v.with_keys(|k| {
                    Ok(serde_json::from_slice(&k.open(
                        "desktop-baseline",
                        &k.header.id,
                        &fs::read(path)?,
                    )?)?)
                })?)
            } else {
                None
            };
            if let Some((_, value)) = &mut base {
                merge::canonical_workspace(&mut value["workspace"]);
            }
            (
                v.with_keys(|k| Writer::for_vault(k, &epoch))?,
                Desktop::read(c, &v)?,
                base,
            )
        };
        let verifier = digest(writer.bearer().as_bytes());
        ensure!(
            rotate || head["epoch"].is_null() || head["verifier"] == verifier,
            "云端投递身份校验失败"
        );
        local.records = records::upload(
            self,
            c,
            remote,
            base.as_ref().and_then(|(_, b)| b.get("records")),
        )?;
        let current = serde_json::to_value(&local)?;
        let hash = head["profile"].as_str();
        // A push without note edits can be a layout-only update. Read a new
        // remote head even when this device has nothing to upload.
        let remote_changed = hash.is_some_and(|h| base.as_ref().is_none_or(|(old, _)| old != h));
        if rotate
            || hash.is_none()
            || remote_changed
            || base.as_ref().is_none_or(|(_, prev)| prev != &current)
        {
            let incoming = if let Some(h) = hash.filter(|_| remote_changed) {
                let bytes = remote.fetch(h)?;
                let v = self.vault.read().unwrap();
                ensure!(v.root() == c.vault_path, "空间已切换");
                let mut value = serde_json::to_value(Desktop::decode(&v, bytes, h)?)?;
                merge::canonical_workspace(&mut value["workspace"]);
                Some(value)
            } else {
                None
            };
            let merged = match (&incoming, &base) {
                (Some(other), Some((_, old))) => merge::profile(old, &current, other),
                (Some(other), None) => other.clone(),
                _ => current.clone(),
            };
            let profile: Desktop = serde_json::from_value(merged.clone())?;
            let revision = if !rotate && incoming.as_ref() == Some(&merged) {
                // Pure downloads must not generate another revision or wake peers.
                hash.context("云端布局版本缺失")?.to_owned()
            } else {
                let bytes = {
                    let v = self.vault.read().unwrap();
                    ensure!(v.root() == c.vault_path, "空间已切换");
                    profile.encode(&v, "desktop-profile")?
                };
                let saved = remote.save_desktop(
                    json!({"base":head["revision"],"epoch":epoch,"verifier":verifier}),
                    &bytes,
                )?;
                saved["profile"]
                    .as_str()
                    .context("布局上传失败")?
                    .to_owned()
            };
            if current != merged {
                self.receive_desktop(c, remote, &local, &profile)?;
            }
            let v = self.vault.read().unwrap();
            ensure!(v.root() == c.vault_path, "空间已切换");
            profile.baseline(&v, &revision)?;
        }
        let pending = c.vault_path.join("desktop-pending.enc");
        if pending.try_exists()? {
            fs::remove_file(pending)?;
        }
        if c.cloud_writer != writer.export() {
            let mut cfg = self.config.write().unwrap();
            ensure!(cfg.vault_path == c.vault_path, "空间已切换");
            cfg.cloud_writer = writer.export();
        }
        for _ in 0..8 {
            let items = head["pending"].as_array().context("投递列表异常")?;
            for item in items {
                let env: Envelope = serde_json::from_value(item.clone())?;
                let operation = {
                    let v = self.vault.read().unwrap();
                    ensure!(v.root() == c.vault_path && !v.locked(), "空间已切换");
                    v.with_keys(|k| engine::capture_operation(k, &env))
                };
                match operation {
                    Ok((op, bytes)) => remote.promote(&op, &bytes)?,
                    Err(_) => remote.quarantine(&env.id)?,
                }
            }
            if items.len() < 4 {
                return Ok(());
            }
            head = remote.desktop()?;
        }
        ensure!(
            head["pending"].as_array().is_some_and(Vec::is_empty),
            "仍有新投递待合并"
        );
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn check_two_devices(
    first: &AppBackend,
    url: &str,
    user: &str,
    password: &str,
) -> Result<()> {
    use mynote_sync::realtime::{RealtimeSignal, spawn_realtime_listener};
    use std::time::Duration;
    let (client, keys, _, _) = CloudClient::sign_in(url, user, password, "second-desktop")?;
    let remote = CloudVault {
        id: keys.header.id.clone(),
        client,
    };
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("device-b");
    let vault = Vault::open_cache(&path, keys)?;
    let mut config = AppConfig {
        server: url.into(),
        username: user.into(),
        secure: true,
        vault_path: path.clone(),
        local_path: Some(dir.path().join("private-local")),
        local_order: vec!["only on device B".into()],
        ..Default::default()
    };
    Desktop::prepare(&vault, &remote)?
        .context("initial profile missing")?
        .apply(&mut config);
    let second = AppBackend::new(config, vault);
    let sync_b = || {
        let cfg = second.config.read().unwrap().clone();
        second.sync_desktop(&cfg, &remote, false)
    };
    let sync_a = || first.execute(Command::Sync(false), Form::default());
    let root = first.config.read().unwrap().vault_path.clone();
    let mut shortcuts = first.config.read().unwrap().shortcuts.clone();
    let original = shortcuts.clone();
    let events = spawn_realtime_listener(url.into(), remote.id.clone());
    assert!(matches!(
        events.rx.recv_timeout(Duration::from_secs(8))?,
        RealtimeSignal::Connected
    ));
    let order = vec![
        "每日笔记".to_string(),
        "每日笔记/2026".into(),
        "代购".into(),
        "默认文件夹".into(),
    ];
    second.set_folder_order(&path, order.clone())?;
    sync_b()?;
    assert!(matches!(
        events.rx.recv_timeout(Duration::from_secs(8))?,
        RealtimeSignal::RemoteChanged
    ));
    let revision = remote.desktop()?["revision"].clone();
    sync_a()?;
    {
        let a = first.config.read().unwrap();
        assert_eq!(a.folder_order, order);
        assert_eq!(a.local_order, ["local"]);
    }
    assert_eq!(
        remote.desktop()?["revision"],
        revision,
        "download echoed a profile back"
    );
    // Changes made independently between two syncs must survive in both directions.
    shortcuts.lock_app.clear();
    first.update_shortcuts(&root, shortcuts.clone())?;
    second.set_folder_order(&path, vec!["代购".into(), "每日笔记".into()])?;
    sync_b()?;
    sync_a()?;
    sync_b()?;
    assert_eq!(
        first.config.read().unwrap().folder_order,
        ["代购", "每日笔记"]
    );
    assert_eq!(second.config.read().unwrap().shortcuts, shortcuts);
    assert_eq!(
        second.config.read().unwrap().local_order,
        ["only on device B"]
    );
    assert!(first.set_folder_order(&path, vec!["stale".into()]).is_err());
    first.set_folder_order(&root, Vec::new())?;
    first.update_shortcuts(&root, original.clone())?;
    sync_a()?;
    sync_b()?;
    assert!(second.config.read().unwrap().folder_order.is_empty());
    assert_eq!(second.config.read().unwrap().shortcuts, original);
    // A profile-only update also carries per-view sorting, folder folding,
    // todo preferences, window/card placement and encrypted history records.
    let workspace = json!({
        "widths":[212.0,331.0],"list_sorts":{"f:代购":"Title"},
        "collapsed":["默认文件夹","每日笔记"],"typewriter":true,
        "todo":{"desktop":{"hidden":true,"collapsed":true}}
    });
    let history = {
        let v = second.vault.read().unwrap();
        let mut note = v.create_note(mynote_core::CreateNoteInput {
            title: Some("draft fixture".into()),
            ..Default::default()
        })?;
        note.body = "unpublished draft".into();
        v.checkpoint_draft(&note, None, "fixture")?;
        let data = v.with_keys(|k| {
            k.seal(
                "desktop-workspace",
                &k.header.id,
                &serde_json::to_vec(&workspace)?,
            )
        })?;
        let dir = v.data_dir()?;
        fs::write(dir.join("workspace.enc"), data)?;
        fs::write(path.join("window.json"), b"[20,30,1200,720]")?;
        let name = digest(note.id.as_bytes());
        (name.clone(), fs::read(dir.join("history").join(name))?)
    };
    let cards = vec![DesktopCardState {
        note_id: "card-fixture".into(),
        x: 25.,
        y: 40.,
        width: 330.,
        height: 310.,
        dock_y: 22.,
        pinned: true,
        docked: false,
    }];
    second.update_settings(|cfg| cfg.desktop_cards.clone_from(&cards))?;
    sync_b()?;
    let incoming_revision = remote.desktop()?["revision"].clone();
    sync_a()?;
    {
        let v = first.vault.read().unwrap();
        let cfg = first.config.read().unwrap();
        let synced = Desktop::read(&cfg, &v)?;
        let mut expected = workspace;
        merge::canonical_workspace(&mut expected);
        assert_eq!(synced.workspace, Some(expected));
        assert_eq!(synced.desktop_cards, cards);
        assert_eq!(synced.window, Some([20., 30., 1200., 720.]));
        assert_eq!(
            fs::read(v.data_dir()?.join("history").join(history.0))?,
            history.1
        );
        assert!(cfg.local_desktop.as_ref().unwrap().1.is_empty());
    }
    sync_a()?;
    assert_eq!(remote.desktop()?["revision"], incoming_revision);
    second.update_settings(|cfg| cfg.desktop_cards.clear())?;
    sync_b()?;
    sync_a()?;
    assert!(first.config.read().unwrap().desktop_cards.is_empty());
    let rev = remote.desktop()?["revision"].clone();
    sync_a()?;
    sync_b()?;
    assert_eq!(remote.desktop()?["revision"], rev);
    remote.client.end_session()?;
    Ok(())
}
