//! Write-only cloud capture. Neither the vault key nor the capture key is sent to the Worker.
use super::{B64, KeyManager, id, seal, unseal, valid_id};
use crate::{
    CreateNoteInput,
    frontmatter::{Frontmatter, ms_to_iso, serialize_markdown},
    vault::{DEFAULT_FOLDER, normalize_folder, sanitize_filename},
};
use anyhow::{Result, ensure};
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub const ENDPOINT: &str = "https://mynote.demoo.org/v1/notes";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub vault: String,
    pub epoch: String,
    pub id: String,
    pub ciphertext: String,
}
impl Envelope {
    fn aad(&self) -> String {
        format!(
            "mynote-capture-v1/{}/{}/{}",
            self.vault, self.epoch, self.id
        )
    }
    pub fn markdown(&self, keys: &KeyManager) -> Result<(String, String)> {
        ensure!(
            self.vault == keys.header.id && valid_id(&self.epoch) && valid_id(&self.id),
            "投递目标无效"
        );
        let key = keys.sub(&format!("capture-v1/{}", self.epoch));
        let data = unseal(&key, self.aad().as_bytes(), &B64.decode(&self.ciphertext)?)?;
        let (n, time): (CreateNoteInput, i64) = serde_json::from_slice(&data)?;
        let folder = validate(&n)?;
        let title = n.title.unwrap_or_default().trim().to_string();
        let path = format!(
            "{folder}/{}-{}.md",
            sanitize_filename(&title),
            &self.id[..12]
        );
        crate::secure_vault::path_ok(&path)?;
        let fm = Frontmatter {
            id: format!("capture-{}", self.id),
            title,
            created: ms_to_iso(time),
            updated: ms_to_iso(time),
            pinned: n.pinned.unwrap_or_default(),
            encrypted: false,
            archived_at: None,
            ignore_tasks: false,
            kind: None,
            source: if n.source.as_deref() == Some("mcp") {
                "mcp"
            } else {
                "api"
            }
            .into(),
            tags: n.tags.unwrap_or_default(),
        };
        Ok((path, serialize_markdown(&fm, &n.body.unwrap_or_default())))
    }
}

fn validate(n: &CreateNoteInput) -> Result<String> {
    ensure!(
        n.title.as_ref().is_some_and(|s| !s.trim().is_empty())
            || n.body.as_ref().is_some_and(|s| !s.trim().is_empty()),
        "标题和正文不能同时为空"
    );
    let folder = normalize_folder(n.folder.as_deref().unwrap_or(DEFAULT_FOLDER));
    let folder = if folder.is_empty() {
        DEFAULT_FOLDER.into()
    } else {
        folder
    };
    crate::secure_vault::path_ok(&folder)?;
    ensure!(
        folder.len() <= 1024
            && folder.split('/').all(|p| !p.starts_with('.')
                && !p.eq_ignore_ascii_case("assets")
                && sanitize_filename(p) == p),
        "文件夹无效"
    );
    Ok(folder)
}

pub struct Writer {
    vault: String,
    epoch: String,
    key: Zeroizing<[u8; 32]>,
}
impl Writer {
    pub fn for_vault(keys: &KeyManager, epoch: &str) -> Result<Self> {
        ensure!(valid_id(epoch), "投递版本无效");
        Ok(Self {
            vault: keys.header.id.clone(),
            epoch: epoch.into(),
            key: keys.sub(&format!("capture-v1/{epoch}")),
        })
    }
    pub fn export(&self) -> String {
        format!(
            "mn1.{}.{}.{}",
            self.vault,
            self.epoch,
            B64.encode(self.key.as_slice())
        )
    }
    pub fn parse(raw: &str) -> Result<Self> {
        let parts = raw.trim().split('.').collect::<Vec<_>>();
        ensure!(
            parts.len() == 4 && parts[0] == "mn1" && valid_id(parts[1]) && valid_id(parts[2]),
            "云端投递凭据无效"
        );
        let data = Zeroizing::new(B64.decode(parts[3])?);
        Ok(Self {
            vault: parts[1].into(),
            epoch: parts[2].into(),
            key: Zeroizing::new(data.as_slice().try_into()?),
        })
    }
    pub fn vault_id(&self) -> &str {
        &self.vault
    }
    pub fn bearer(&self) -> String {
        B64.encode(Sha256::digest(self.key.as_slice()))
    }
    pub fn encrypt(&self, n: CreateNoteInput) -> Result<Envelope> {
        validate(&n)?;
        let data = Zeroizing::new(serde_json::to_vec(&(n, crate::clock::now_ms()))?);
        ensure!(data.len() <= 512 * 1024, "单条云端投递不得超过 512 KiB");
        let mut env = Envelope {
            vault: self.vault.clone(),
            epoch: self.epoch.clone(),
            id: id(),
            ciphertext: String::new(),
        };
        env.ciphertext = B64.encode(seal(&self.key, env.aad().as_bytes(), &data)?);
        Ok(env)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capture_is_bound_to_vault_epoch_and_request() -> Result<()> {
        let (k, _) = KeyManager::create(super::super::VaultMode::Secure, "fixture-test-pass")?;
        let key = Writer::for_vault(&k, &id())?;
        let client = Writer::parse(&key.export())?;
        let mut packet = client.encrypt(CreateNoteInput {
            body: Some("私密记录".into()),
            ..Default::default()
        })?;
        assert!(!serde_json::to_string(&packet)?.contains("私密记录"));
        assert!(packet.markdown(&k)?.1.contains("私密记录"));
        packet.id = id();
        assert!(packet.markdown(&k).is_err());
        assert!(
            client
                .encrypt(CreateNoteInput {
                    folder: Some("../private".into()),
                    body: Some("bad".into()),
                    ..Default::default()
                })
                .is_err()
        );
        Ok(())
    }
}
