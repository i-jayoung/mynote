use crate::{Note, Vault, secure_vault::atomic};
use anyhow::{Result, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf};
use zeroize::Zeroizing;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Revision {
    pub time: i64,
    pub source: String,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub metadata: Option<(String, Vec<String>, bool)>,
}

impl Vault {
    fn history_path(&self, id: &str) -> Result<PathBuf> {
        let key = format!("{:x}", Sha256::digest(id.as_bytes()));
        Ok(self.data_dir()?.join("history").join(key))
    }

    fn write_history(
        &self,
        id: &str,
        revisions: &[Revision],
        password: Option<&str>,
    ) -> Result<()> {
        let path = self.history_path(id)?;
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let raw = Zeroizing::new(serde_json::to_string(&(id, revisions))?);
        let ciphertext;
        let payload = if let Some(password) = password {
            ciphertext = crate::encrypt_note_body(&raw, password)?;
            ciphertext.as_bytes()
        } else {
            raw.as_bytes()
        };
        let sealed = if self.secure() {
            self.with_keys(|keys| keys.seal("revision", id, payload))?
        } else {
            crate::credentials::seal_local(&path.to_string_lossy(), payload)?
        };
        atomic(&path, &sealed)
    }

    fn read_history(&self, id: &str, password: Option<&str>) -> Result<Vec<Revision>> {
        let path = self.history_path(id)?;
        if !path.try_exists()? {
            return Ok(Vec::new());
        }
        let data = fs::read(&path)?;
        let raw = if self.secure() {
            self.with_keys(|keys| keys.open("revision", id, &data))?
        } else {
            crate::credentials::open_local(&path.to_string_lossy(), &data)?
        };
        let inner = std::str::from_utf8(&raw)?;
        let plaintext;
        let json = if crate::is_encrypted_payload(inner) {
            let secret = password.ok_or_else(|| anyhow::anyhow!("本机历史需要原笔记密码"))?;
            plaintext = Zeroizing::new(crate::decrypt_note_body(inner, secret)?);
            plaintext.as_str()
        } else {
            inner
        };
        let (stored_id, revisions): (String, Vec<Revision>) = serde_json::from_str(json)?;
        ensure!(stored_id == id, "历史与笔记不匹配");
        Ok(revisions)
    }

    pub fn revisions(&self, id: &str, password: Option<&str>) -> Result<Vec<Revision>> {
        let note = self.get_note(id)?;
        ensure!(note.id == id, "找不到指定的笔记");
        if note.encrypted {
            let secret = password.ok_or_else(|| anyhow::anyhow!("请先解锁笔记"))?;
            let _verified = Zeroizing::new(crate::decrypt_note_body(&note.body, secret)?);
        }
        let mut entries = self.read_history(id, password)?;
        for entry in &mut entries {
            if entry.source.starts_with("草稿/") {
                entry.source = "异常草稿".into();
            }
        }
        Ok(entries)
    }

    pub fn checkpoint_draft(
        &self,
        note: &Note,
        password: Option<&str>,
        session: &str,
    ) -> Result<()> {
        let _guard = self.write_guard()?;
        let disk = self.get_note(&note.id)?;
        ensure!(
            disk.id == note.id && disk.encrypted == note.encrypted,
            "笔记身份或加密状态已变化"
        );
        let secret = if note.encrypted {
            let password = password.ok_or_else(|| anyhow::anyhow!("请先解锁笔记"))?;
            let _verified = Zeroizing::new(crate::decrypt_note_body(&disk.body, password)?);
            Some(password)
        } else {
            None
        };
        self.remember_revision(note, &format!("草稿/{session}"), secret)
    }

    fn history_file_stamp(&self, id: &str) -> Option<(Option<std::time::SystemTime>, u64)> {
        let path = self.history_path(id).ok()?;
        let meta = fs::metadata(path).ok()?;
        Some((meta.modified().ok(), meta.len()))
    }

    pub(crate) fn can_skip_edit_revision(&self, id: &str) -> bool {
        let Some((mtime, len)) = self.history_file_stamp(id) else {
            return false;
        };
        if mtime.is_none() {
            return false;
        }
        let now = Utc::now().timestamp_millis();
        self.edit_history_cache
            .lock()
            .ok()
            .and_then(|cache| cache.get(id).copied())
            .is_some_and(|(cached_mtime, cached_len, cached_time)| {
                cached_mtime == mtime
                    && cached_len == len
                    && (0..300_000).contains(&(now - cached_time))
            })
    }

    fn invalidate_edit_history_cache(&self, id: &str) {
        if let Ok(mut cache) = self.edit_history_cache.lock() {
            cache.remove(id);
        }
    }

    pub fn finish_draft(&self, id: &str, password: Option<&str>, session: &str) -> Result<()> {
        let _guard = self.write_guard()?;
        self.invalidate_edit_history_cache(id);
        let mut entries = self.read_history(id, password)?;
        let source = format!("草稿/{session}");
        let count = entries.len();
        entries.retain(|entry| entry.source != source);
        if entries.len() != count {
            self.write_history(id, &entries, password)?;
        }
        Ok(())
    }

    pub(crate) fn protect_history(
        &self,
        id: &str,
        old: Option<&str>,
        new: Option<&str>,
    ) -> Result<()> {
        self.invalidate_edit_history_cache(id);
        let revisions = self.read_history(id, old)?;
        if !revisions.is_empty() {
            self.write_history(id, &revisions, new)?;
        }
        Ok(())
    }

    pub(crate) fn remember_revision(
        &self,
        note: &Note,
        source: &str,
        password: Option<&str>,
    ) -> Result<()> {
        ensure!(
            !note.encrypted || password.is_some(),
            "无法记录未解锁笔记的历史"
        );
        if source == "编辑" && self.can_skip_edit_revision(&note.id) {
            return Ok(());
        }
        if source != "编辑" {
            self.invalidate_edit_history_cache(&note.id);
        }
        let mut entries = self.read_history(&note.id, password)?;
        if source.starts_with("草稿/") {
            entries.retain(|entry| entry.source != source);
        }
        let time = Utc::now().timestamp_millis();
        if let Some(latest) = entries.first() {
            if latest.title == note.title
                && latest.body == note.body
                && latest.source == source
                && latest
                    .metadata
                    .as_ref()
                    .is_some_and(|(folder, tags, pinned)| {
                        folder == &note.folder && tags == &note.tags && *pinned == note.pinned
                    })
                && !latest.source.starts_with("草稿/")
            {
                if source == "编辑"
                    && let Some((mtime, len)) = self.history_file_stamp(&note.id)
                    && let Ok(mut cache) = self.edit_history_cache.lock()
                {
                    cache.insert(note.id.clone(), (mtime, len, latest.time));
                }
                return Ok(());
            }
            if source == "编辑"
                && latest.source == source
                && (0..300_000).contains(&(time - latest.time))
            {
                if let Some((mtime, len)) = self.history_file_stamp(&note.id)
                    && let Ok(mut cache) = self.edit_history_cache.lock()
                {
                    cache.insert(note.id.clone(), (mtime, len, latest.time));
                }
                return Ok(());
            }
        }
        entries.insert(
            0,
            Revision {
                title: note.title.clone(),
                body: note.body.clone(),
                metadata: Some((note.folder.clone(), note.tags.clone(), note.pinned)),
                source: source.to_string(),
                time,
            },
        );
        let mut bytes = 0;
        entries.truncate(100);
        entries.retain(|entry| {
            let first = bytes == 0;
            bytes += entry.title.len() + entry.body.len() + 1;
            first || (bytes <= 16 * 1024 * 1024 && time - entry.time <= 90 * 86_400_000)
        });
        self.write_history(&note.id, &entries, password)?;
        if source == "编辑"
            && let Some((mtime, len)) = self.history_file_stamp(&note.id)
            && let Ok(mut cache) = self.edit_history_cache.lock()
        {
            cache.insert(note.id.clone(), (mtime, len, time));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CreateNoteInput, UpdateNoteInput};

    #[test]
    fn draft_survives_reopen_without_overwriting_the_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::open(dir.path().into())?;
        let mut note = vault.create_note(CreateNoteInput {
            body: Some("原文".into()),
            ..Default::default()
        })?;
        note.body = "输入中".into();
        vault.checkpoint_draft(&note, None, "first")?;
        note.body = "输入完成".into();
        vault.checkpoint_draft(&note, None, "first")?;
        let other = Vault::open(dir.path().into())?;
        assert_eq!(other.get_note(&note.id)?.body.trim(), "原文");
        let revisions = other.revisions(&note.id, None)?;
        assert_eq!(revisions.len(), 1);
        assert_eq!(revisions[0].body, "输入完成");
        assert_eq!(revisions[0].source, "异常草稿");
        other.finish_draft(&note.id, None, "second")?;
        assert_eq!(other.revisions(&note.id, None)?.len(), 1);
        vault.finish_draft(&note.id, None, "first")?;
        assert!(vault.revisions(&note.id, None)?.is_empty());
        Ok(())
    }

    #[test]
    fn history_survives_password_transitions_without_cleartext() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::open(dir.path().to_owned())?;
        let note = vault.create_note(CreateNoteInput {
            body: Some("本机版本历史秘密".into()),
            ..Default::default()
        })?;
        vault.update_note(
            &note.id,
            UpdateNoteInput {
                body: Some("新版".into()),
                ..Default::default()
            },
        )?;
        let bytes = fs::read(vault.history_path(&note.id)?)?;
        assert!(!String::from_utf8_lossy(&bytes).contains("本机版本历史秘密"));
        assert_eq!(vault.revisions(&note.id, None)?[0].body, note.body);
        vault.encrypt_note(&note.id, "pass")?;
        assert!(vault.revisions(&note.id, None).is_err());
        assert!(vault.read_history(&note.id, None).is_err());
        vault.change_note_password(&note.id, "pass", "new")?;
        assert_eq!(vault.revisions(&note.id, Some("new"))?[0].body, note.body);
        vault.remove_note_encryption(&note.id, "new")?;
        assert_eq!(vault.revisions(&note.id, None)?[0].body, note.body);
        Ok(())
    }
}
