//! Only explicitly portable preferences enter the end-to-end encrypted profile.
//! Device tokens, local paths and backup credentials never enter this object.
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
        let workspace = if path.try_exists()? {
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
        let desktop = Self::decode(v, remote.fetch(h)?, h)?;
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
    pub(super) fn sync_desktop(
        &self,
        c: &AppConfig,
        remote: &CloudVault,
        rotate: bool,
    ) -> Result<()> {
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
            let base: Option<(String, Value)> = if path.try_exists()? {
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
        let changed = base.as_ref().is_none_or(|(_, prev)| prev != &current);
        if rotate || hash.is_none() || changed {
            let mut merged = current.clone();
            if let Some(h) = hash
                && base.as_ref().is_none_or(|(old, _)| old != h)
            {
                // Preserve fields changed only on another device, including on key rotation.
                let bytes = remote.fetch(h)?;
                let remote_value =
                    serde_json::to_value(Desktop::decode(&self.vault.read().unwrap(), bytes, h)?)?;
                for (key, val) in merged.as_object_mut().unwrap() {
                    if key == "records" {
                        for (name, record) in remote_value[key].as_object().unwrap() {
                            if base
                                .as_ref()
                                .is_none_or(|(_, prev)| prev[key][name] == val[name])
                            {
                                val[name] = record.clone();
                            }
                        }
                    } else if base.as_ref().is_none_or(|(_, prev)| prev[key] == *val) {
                        *val = remote_value[key].clone();
                    }
                }
            }
            let profile: Desktop = serde_json::from_value(merged)?;
            let bytes = {
                let v = self.vault.read().unwrap();
                ensure!(v.root() == c.vault_path, "空间已切换");
                profile.encode(&v, "desktop-profile")?
            };
            let saved = remote.save_desktop(
                json!({"base":head["revision"],"epoch":epoch,"verifier":verifier}),
                &bytes,
            )?;
            let v = self.vault.read().unwrap();
            ensure!(v.root() == c.vault_path, "空间已切换");
            local.baseline(
                &v,
                if current == serde_json::to_value(&profile)? {
                    saved["profile"].as_str().context("布局上传失败")?
                } else {
                    ""
                },
            )?;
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
