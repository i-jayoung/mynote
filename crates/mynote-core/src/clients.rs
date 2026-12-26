use crate::{Vault, credentials, secure_vault::atomic};
use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use zeroize::Zeroizing;

#[derive(Clone, Serialize, Deserialize)]
pub struct Client {
    pub id: String,
    pub scope: Option<String>,
    pub transport: String,
    pub created: i64,
    fingerprint: [u8; 32],
}

impl Client {
    pub(crate) fn allows(&self, folder: &str) -> bool {
        self.scope.as_ref().is_none_or(|scope| {
            let folder = crate::vault::normalize_folder(folder);
            !folder
                .split('/')
                .any(|part| part == ".." || part.starts_with('.'))
                && (folder == *scope
                    || folder
                        .strip_prefix(scope)
                        .is_some_and(|rest| rest.starts_with('/')))
        })
    }

    pub(crate) fn scoped_tool(name: &str) -> bool {
        matches!(
            name,
            "list_notes"
                | "read_note"
                | "create_note"
                | "append_to_note"
                | "update_note"
                | "archive_note"
                | "get_proposal_status"
                | "search_notes"
                | "list_tasks"
                | "list_templates"
                | "get_backlinks"
        )
    }

    pub(crate) fn tool(&self, name: &str) -> bool {
        self.scope.is_none() || Self::scoped_tool(name)
    }
}

impl Vault {
    pub(crate) fn read_private<T: serde::de::DeserializeOwned + Default>(
        &self,
        name: &str,
    ) -> Result<T> {
        let path = self.data_dir()?.join(name);
        if !path.try_exists()? {
            return Ok(T::default());
        }
        let sealed = fs::read(&path)?;
        let bytes = if self.secure() {
            self.with_keys(|keys| keys.open(name, "v1", &sealed))?
        } else {
            credentials::open_local(&path.to_string_lossy(), &sealed)?
        };
        let (kind, value): (String, T) = serde_json::from_slice(&bytes)?;
        ensure!(kind == name, "本机记录类型不符");
        Ok(value)
    }

    pub(crate) fn write_private(&self, name: &str, value: &impl Serialize) -> Result<()> {
        let path = self.data_dir()?.join(name);
        let bytes = Zeroizing::new(serde_json::to_vec(&(name, value))?);
        ensure!(bytes.len() <= 8 * 1024 * 1024, "本机记录容量已满");
        let sealed = if self.secure() {
            self.with_keys(|keys| keys.seal(name, "v1", &bytes))?
        } else {
            credentials::seal_local(&path.to_string_lossy(), &bytes)?
        };
        atomic(&path, &sealed)
    }

    pub fn clients(&self) -> Result<Vec<Client>> {
        self.read_private("mcp-clients")
    }

    pub fn grant_mcp(&self, transport: &str, scope: Option<String>) -> Result<String> {
        let _guard = self.write_guard()?;
        ensure!(matches!(transport, "HTTP" | "Stdio"), "未知的客户端类型");
        if let Some(folder) = scope.as_deref() {
            ensure!(
                !folder.is_empty()
                    && self
                        .list_folders()?
                        .iter()
                        .any(|entry| entry.path == folder),
                "授权目录不存在"
            );
        }
        let mut clients = self.clients()?;
        ensure!(clients.len() < 100, "请先撤销旧的客户端");
        let token = crate::generate_token();
        clients.push(Client {
            id: crate::key_manager::id(),
            scope,
            transport: transport.into(),
            created: crate::clock::now_ms(),
            fingerprint: Sha256::digest(token.as_bytes()).into(),
        });
        self.write_private("mcp-clients", &clients)?;
        Ok(token)
    }

    pub fn revoke_mcp(&self, id: &str) -> Result<()> {
        let _guard = self.write_guard()?;
        let mut clients = self.clients()?;
        clients.retain(|client| client.id != id);
        self.write_private("mcp-clients", &clients)
    }

    pub fn authorize_mcp(&self, token: &str) -> Result<Client> {
        ensure!(!token.is_empty() && !self.locked(), "需要客户端授权");
        let digest: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        self.clients()?
            .into_iter()
            .find(|client| client.fingerprint == digest)
            .ok_or_else(|| anyhow!("请在 MyNote 中重新授权"))
    }
}
