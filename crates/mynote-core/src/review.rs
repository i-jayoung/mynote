use crate::{Note, UpdateNoteInput, Vault};
use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::fs;

#[derive(Serialize, Deserialize, Default)]
struct Queue {
    pending: Vec<Proposal>,
    resolved: Vec<(String, bool)>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Proposal {
    pub id: String,
    pub source: String,
    pub note_id: String,
    pub time: i64,
    base: [u8; 32],
    input: UpdateNoteInput,
}

fn digest(note: &Note) -> Result<[u8; 32]> {
    Ok(Sha256::digest(serde_json::to_vec(note)?).into())
}

impl UpdateNoteInput {
    pub fn only_append(&self) -> bool {
        self.append
            .as_ref()
            .is_some_and(|text| !text.trim().is_empty())
            && self.body.is_none()
            && self.title.is_none()
            && self.folder.is_none()
            && self.pinned.is_none()
            && self.tags.is_none()
    }
}

impl Vault {
    fn queue(&self) -> Result<Queue> {
        self.read_private("reviews")
    }
    fn save_queue(&self, queue: &Queue) -> Result<()> {
        self.write_private("reviews", queue)
    }

    pub fn propose(&self, id: &str, input: UpdateNoteInput, source: &str) -> Result<String> {
        self.propose_for(id, input, source, None)
    }

    pub(crate) fn propose_for(
        &self,
        id: &str,
        input: UpdateNoteInput,
        source: &str,
        client: Option<&crate::clients::Client>,
    ) -> Result<String> {
        let _guard = self.write_guard()?;
        let note = self.get_note(id)?;
        if let Some(client) = client {
            ensure!(
                client.allows(&note.folder)
                    && input
                        .folder
                        .as_ref()
                        .is_none_or(|folder| client.allows(folder)),
                "没有目录权限"
            );
        }
        ensure!(!note.encrypted, "该笔记已加密，无法提交修改");
        let mut next = note.clone();
        Self::apply_fields(&mut next, input.clone());
        let base = digest(&note)?;
        ensure!(digest(&next)? != base, "没有实际修改");
        let mut queue = self.queue()?;
        ensure!(queue.pending.len() < 64, "待审提案已满");
        let id = crate::generate_token();
        queue.pending.push(Proposal {
            id: id.clone(),
            source: source.into(),
            note_id: note.id,
            time: chrono::Utc::now().timestamp_millis(),
            input,
            base,
        });
        self.save_queue(&queue)?;
        Ok(id)
    }

    pub fn pending_reviews(&self) -> Result<Vec<Proposal>> {
        Ok(self.queue()?.pending)
    }

    pub fn review_status(&self, id: &str) -> Result<&'static str> {
        let queue = self.queue()?;
        if queue.pending.iter().any(|item| item.id == id) {
            return Ok("pending");
        }
        match queue.resolved.iter().find(|(key, _)| key == id) {
            Some((_, true)) => Ok("approved"),
            Some((_, false)) => Ok("rejected"),
            None => Err(anyhow!("未找到提案")),
        }
    }

    pub fn preview_review(&self, item: &Proposal) -> Result<(Note, Note)> {
        let current = self.get_note(&item.note_id)?;
        ensure!(
            !current.encrypted && digest(&current)? == item.base,
            "原文已变化，请重新提交提案"
        );
        let mut next = current.clone();
        Self::apply_fields(&mut next, item.input.clone());
        Ok((current, next))
    }

    pub fn resolve_review(&self, id: &str, approve: bool) -> Result<Option<Note>> {
        let _guard = self.write_guard()?;
        let mut queue = self.queue()?;
        let index = queue
            .pending
            .iter()
            .position(|item| item.id == id)
            .ok_or_else(|| anyhow!("提案已处理"))?;
        let item = queue.pending.remove(index);
        let note = if approve {
            let (current, _) = self.preview_review(&item)?;
            Some(self.apply_locked(&item.note_id, item.input, Some(&current), &item.source)?)
        } else {
            None
        };
        queue.resolved.insert(0, (item.id, approve));
        queue.resolved.truncate(100);
        self.save_queue(&queue)?;
        Ok(note)
    }

    pub(crate) fn cancel_reviews(&self, id: &str) -> Result<()> {
        let mut queue = self.queue()?;
        let count = queue.pending.len();
        queue.pending.retain(|item| item.note_id != id);
        if count != queue.pending.len() {
            self.save_queue(&queue)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CreateNoteInput;
    #[test]
    fn review_is_local_conditional_and_one_shot() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::open(dir.path().into())?;
        let note = vault.create_note(CreateNoteInput {
            body: Some("old".into()),
            ..Default::default()
        })?;
        let submit = || {
            vault.propose(
                &note.id,
                UpdateNoteInput {
                    body: Some("proposed secret".into()),
                    ..Default::default()
                },
                "MCP",
            )
        };
        let first = submit()?;
        let second = submit()?;
        assert!(
            !String::from_utf8_lossy(&fs::read(vault.data_dir()?.join("reviews"))?)
                .contains("proposed secret")
        );
        assert_eq!(vault.get_note(&note.id)?.body, note.body);
        assert_eq!(vault.review_status(&first)?, "pending");
        let other = Vault::open(dir.path().into())?;
        other.resolve_review(&first, true)?;
        assert_eq!(vault.review_status(&first)?, "approved");
        assert!(vault.resolve_review(&first, true).is_err());
        assert!(vault.resolve_review(&second, true).is_err());
        vault.resolve_review(&second, false)?;
        assert_eq!(vault.review_status(&second)?, "rejected");
        assert_eq!(vault.revisions(&note.id, None)?[0].source, "MCP");
        assert_eq!(vault.get_note(&note.id)?.body.trim(), "proposed secret");
        Ok(())
    }
}
