//! Temporary, non-serializable receipts. Validate the changed field or the
//! exact file under the vault write guard before performing the inverse.
use super::*;

// A destructive command waits in the UI, with no writes during the grace
// period. Recheck the exact tree under the same write lock as the deletion.
#[derive(PartialEq)]
pub struct RemovalGuard {
    path: PathBuf,
    files: Vec<(PathBuf, u64, std::time::SystemTime)>,
    objects: Vec<(String, Option<String>)>,
}
impl Vault {
    pub fn prepare_removal(&self, folder: Option<&str>) -> Result<RemovalGuard> {
        let _guard = self.write_guard()?;
        self.removal_snapshot(folder)
    }

    fn removal_snapshot(&self, folder: Option<&str>) -> Result<RemovalGuard> {
        let path = match folder {
            Some(s) => self.safe_join(&normalize_folder(s))?,
            None => self.root.join(".trash"),
        };
        anyhow::ensure!(path != self.root && self.is_folder(&path)?, "原目录已变化");
        let mut files = Vec::new();
        let mut objects = Vec::new();
        if self.secure() {
            objects = self.subtree_versions(&path)?;
        } else {
            self.check_local_path(&path)?;
            for entry in WalkDir::new(&path).follow_links(false).sort_by_file_name() {
                let entry = entry?;
                anyhow::ensure!(!entry.path_is_symlink(), "目录包含链接");
                let meta = entry.metadata()?;
                files.push((entry.into_path(), meta.len(), meta.modified()?));
            }
        }
        Ok(RemovalGuard {
            path,
            files,
            objects,
        })
    }

    pub(super) fn verify_removal(
        &self,
        folder: Option<&str>,
        expected: Option<&RemovalGuard>,
    ) -> Result<()> {
        if let Some(expected) = expected {
            anyhow::ensure!(
                self.removal_snapshot(folder)? == *expected,
                "目录内容已变化，已取消删除"
            );
        }
        Ok(())
    }
}

pub struct UndoNote {
    id: String,
    change: Change,
}
enum Change {
    Pin(bool),
    Content {
        before: Box<Note>,
        stamp: u64,
        label: &'static str,
    },
    Tags {
        before: Vec<String>,
        after: Vec<String>,
    },
    Folder {
        before: String,
        after: String,
    },
    Created {
        stamp: u64,
    },
    Relocated {
        from: PathBuf,
        to: PathBuf,
        stamp: u64,
        restore: bool,
    },
}
impl UndoNote {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn created(note: &Note) -> Self {
        Self {
            id: note.id.clone(),
            change: Change::Created {
                stamp: note_stamp(note),
            },
        }
    }
    pub fn content(before: Note, after: &Note, label: &'static str) -> Option<Self> {
        if before.encrypted || after.encrypted || before.id != after.id {
            return None;
        }
        Some(Self {
            id: after.id.clone(),
            change: Change::Content {
                before: Box::new(before),
                stamp: note_stamp(after),
                label,
            },
        })
    }
    pub fn metadata(before: &Note, after: &Note) -> Option<Self> {
        let change = if before.pinned != after.pinned {
            Change::Pin(before.pinned)
        } else if before.folder != after.folder {
            Change::Folder {
                before: before.folder.clone(),
                after: after.folder.clone(),
            }
        } else if before.tags != after.tags {
            Change::Tags {
                before: before.tags.clone(),
                after: after.tags.clone(),
            }
        } else {
            return None;
        };
        Some(Self {
            id: before.id.clone(),
            change,
        })
    }
    pub(super) fn tags(id: String, before: Vec<String>, after: Vec<String>) -> Self {
        Self {
            id,
            change: Change::Tags { before, after },
        }
    }
    pub fn label(&self) -> &'static str {
        match self.change {
            Change::Content { label, .. } => label,
            Change::Pin(false) => "撤销置顶",
            Change::Pin(true) => "撤销取消置顶",
            Change::Tags { .. } => "撤销标签修改",
            Change::Folder { .. } => "撤销移动",
            Change::Created { .. } => "撤销新建",
            Change::Relocated { restore: true, .. } => "撤销删除",
            Change::Relocated { restore: false, .. } => "撤销恢复",
        }
    }
}

fn note_stamp(note: &Note) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    (
        &note.id,
        &note.rel_path,
        &note.title,
        &note.body,
        &note.tags,
        note.pinned,
        note.ignore_tasks,
        note.encrypted,
        note.archived_at,
        note.created,
        note.updated,
    )
        .hash(&mut h);
    h.finish()
}
impl Vault {
    pub fn recycle_with_undo(&self, id: &str, restore: bool) -> Result<UndoNote> {
        let _guard = self.write_guard()?;
        let note = if restore {
            self.get_trash_note(id)?
        } else {
            self.get_note(id)?
        };
        anyhow::ensure!(note.id == id, "笔记身份已变化");
        self.recycle_locked(note, restore)
    }

    // Read the trash and the live IDs once, while holding the same guard
    // as the moves. Never restore two files carrying the same ID.
    pub fn restore_many_with_undo(&self, ids: &[String]) -> Result<Vec<UndoNote>> {
        let _guard = self.write_guard()?;
        let mut live = self.live_ids()?;
        let mut trash = std::collections::HashMap::new();
        for note in self.scan_trash_notes()? {
            trash
                .entry(note.id.clone())
                .and_modify(|n| *n = None)
                .or_insert(Some(note));
        }
        let mut done = Vec::new();
        for id in ids {
            if let Some(Some(note)) = trash.remove(id)
                && !live.contains(id)
                && let Ok(receipt) = self.recycle_locked(note, true)
            {
                live.insert(id.clone());
                done.push(receipt);
            }
        }
        Ok(done)
    }

    fn live_ids(&self) -> Result<std::collections::HashSet<String>> {
        Ok(self.scan_all_notes()?.into_iter().map(|n| n.id).collect())
    }

    fn recycle_locked(&self, note: Note, restore: bool) -> Result<UndoNote> {
        let id = note.id.clone();
        let original = PathBuf::from(&note.file_path);
        let stamp = content_hash(&self.bytes(&self.vpath(&original)?)?);
        let destination = if restore {
            self.restore_locked(note)?.file_path.into()
        } else {
            self.trash_locked(&note)?
        };
        Ok(UndoNote {
            id,
            change: Change::Relocated {
                from: destination,
                to: original,
                stamp,
                restore: !restore,
            },
        })
    }

    pub fn undo_note(&self, receipt: UndoNote) -> Result<()> {
        let _guard = self.write_guard()?;
        self.undo_locked(receipt, None)
    }

    pub fn undo_notes(&self, receipts: Vec<UndoNote>) -> Result<Vec<String>> {
        let _guard = self.write_guard()?;
        let mut live = if receipts
            .iter()
            .any(|r| matches!(r.change, Change::Relocated { restore: true, .. }))
        {
            Some(self.live_ids()?)
        } else {
            None
        };
        let mut done = Vec::new();
        for receipt in receipts {
            let id = receipt.id.clone();
            if self.undo_locked(receipt, live.as_ref()).is_ok() {
                if let Some(ids) = &mut live {
                    ids.insert(id.clone());
                }
                done.push(id);
            }
        }
        Ok(done)
    }

    fn undo_locked(
        &self,
        receipt: UndoNote,
        live: Option<&std::collections::HashSet<String>>,
    ) -> Result<()> {
        let UndoNote { id, change } = receipt;
        if let Change::Relocated {
            from,
            to,
            stamp,
            restore,
        } = change
        {
            self.check_local_path(&from)?;
            self.check_local_path(&to)?;
            anyhow::ensure!(
                !self.exists(&to)? && content_hash(&self.bytes(&self.vpath(&from)?)?) == stamp,
                "文件已被修改或原位置已占用"
            );
            if restore {
                anyhow::ensure!(
                    match live {
                        Some(ids) => !ids.contains(&id),
                        None => !self.find_note(&id)?.is_some_and(|n| n.id == id),
                    },
                    "笔记已被恢复"
                );
            }
            let parent = to.parent().context("无效路径")?;
            if restore {
                anyhow::ensure!(
                    parent == self.root() || self.is_folder(parent)?,
                    "原文件夹已移除"
                );
            } else {
                self.mkdir(parent)?;
            }
            self.move_or_drop(&from, Some(&to))?;
            if restore {
                self.remember_path(&id, &to);
            } else {
                self.forget_path(&id);
            }
            return Ok(());
        }
        let current = self.get_note(&id)?;
        anyhow::ensure!(current.id == id, "笔记身份已变化");
        let mut input = UpdateNoteInput::default();
        match change {
            Change::Content { before, stamp, .. }
                if !current.encrypted && note_stamp(&current) == stamp =>
            {
                if before.folder != current.folder {
                    anyhow::ensure!(
                        before.folder.is_empty()
                            || self.is_folder(&self.safe_join(&before.folder)?)?,
                        "原文件夹已移除"
                    );
                    input.folder = Some(before.folder);
                }
                if before.title != current.title {
                    input.title = Some(before.title);
                }
                input.body = Some(before.body);
                input.tags = Some(before.tags);
                input.pinned = Some(before.pinned);
            }
            Change::Pin(before) if current.pinned != before => input.pinned = Some(before),
            Change::Tags { before, after } if current.tags == after => input.tags = Some(before),
            Change::Folder { before, after } if current.folder == after => {
                anyhow::ensure!(
                    before.is_empty() || self.is_folder(&self.safe_join(&before)?)?,
                    "原文件夹已移除"
                );
                input.folder = Some(before);
            }
            Change::Created { stamp } if !current.encrypted && note_stamp(&current) == stamp => {
                self.trash_locked(&current)?;
                return Ok(());
            }
            _ => anyhow::bail!("笔记状态已变化"),
        }
        self.apply_locked(&id, input, Some(&current), "撤销")?;
        Ok(())
    }

    pub fn remove_empty_folder(&self, path: &str) -> Result<()> {
        let _guard = self.write_guard()?;
        let path = normalize_folder(path);
        let dir = self.safe_join(&path)?;
        anyhow::ensure!(
            dir != self.root && path != self.default_folder() && self.is_folder(&dir)?,
            "不能移除该文件夹"
        );
        if self.secure() {
            let prefix = format!("{path}/");
            anyhow::ensure!(
                !self
                    .virtual_paths()?
                    .iter()
                    .any(|(name, _)| name.starts_with(&prefix)),
                "文件夹已包含内容"
            );
            self.move_or_drop(&dir, None)?;
        } else {
            fs::remove_dir(dir)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(v: &Vault) -> Result<()> {
        let note = v.create_note(CreateNoteInput {
            title: Some("原题".into()),
            body: Some("原文".into()),
            tags: Some(vec!["A".into(), "B".into()]),
            ..Default::default()
        })?;
        let pinned = v.update_note(
            &note.id,
            UpdateNoteInput {
                pinned: Some(true),
                ..Default::default()
            },
        )?;
        let pin = UndoNote::metadata(&note, &pinned).unwrap();
        v.update_note(
            &note.id,
            UpdateNoteInput {
                body: Some("后写的正文".into()),
                ..Default::default()
            },
        )?;
        v.undo_note(pin)?;
        let latest = v.get_note(&note.id)?;
        assert!(!latest.pinned);
        assert_eq!(latest.body, "后写的正文");
        assert!(v.undo_note(UndoNote::created(&note)).is_err());
        let mut tags = v.rewrite_tag("#A", Some("#B"))?;
        assert_eq!(v.get_note(&note.id)?.tags, ["B"]);
        v.undo_note(tags.pop().unwrap())?;
        assert_eq!(v.get_note(&note.id)?.tags, note.tags);
        let deleted = v.recycle_with_undo(&note.id, false)?;
        v.undo_note(deleted)?;
        assert_eq!(v.get_note(&note.id)?.body, latest.body);
        v.recycle_with_undo(&note.id, false)?;
        let restored = v.recycle_with_undo(&note.id, true)?;
        v.undo_note(restored)?;
        assert!(v.get_trash_note(&note.id).is_ok());
        let old = v.restore_note(&note.id)?;
        let appended = v.update_note(
            &old.id,
            UpdateNoteInput {
                append: Some("附加".into()),
                ..Default::default()
            },
        )?;
        v.undo_note(UndoNote::content(old.clone(), &appended, "撤销追加").unwrap())?;
        assert_eq!(v.get_note(&note.id)?.body, old.body);
        let new = v.create_note(Default::default())?;
        v.undo_note(UndoNote::created(&new))?;
        assert!(v.get_trash_note(&new.id).is_ok());
        v.create_folder("空文件夹")?;
        let snapshot = v.prepare_removal(Some("空文件夹"))?;
        v.create_folder("空文件夹/新增")?;
        assert!(
            v.delete_folder_checked("空文件夹", Some(&snapshot))
                .is_err()
        );
        v.remove_empty_folder("空文件夹/新增")?;
        v.remove_empty_folder("空文件夹")?;
        let trash = v.prepare_removal(None)?;
        v.restore_note(&new.id)?;
        assert!(v.empty_trash_checked(Some(&trash)).is_err());
        let deletes = vec![
            v.recycle_with_undo(&note.id, false)?,
            v.recycle_with_undo(&new.id, false)?,
        ];
        assert_eq!(v.undo_notes(deletes)?.len(), 2);
        v.recycle_with_undo(&note.id, false)?;
        v.recycle_with_undo(&new.id, false)?;
        let restored =
            v.restore_many_with_undo(&[note.id.clone(), new.id.clone(), new.id.clone()])?;
        assert_eq!(restored.len(), 2);
        v.update_note(
            &new.id,
            UpdateNoteInput {
                body: Some("保留新修改".into()),
                ..Default::default()
            },
        )?;
        assert_eq!(
            v.undo_notes(restored)?.as_slice(),
            std::slice::from_ref(&note.id)
        );
        assert_eq!(v.get_note(&new.id)?.body, "保留新修改");
        v.create_folder("有内容/子目录")?;
        assert!(v.remove_empty_folder("有内容").is_err());
        Ok(())
    }
    #[test]
    fn undo_plain_and_protect_changed_notes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let v = Vault::open(temp.path().to_owned())?;
        round_trip(&v)?;
        let note = v.create_note(CreateNoteInput {
            title: Some("同名".into()),
            ..Default::default()
        })?;
        let deleted = v.recycle_with_undo(&note.id, false)?;
        let other = v.create_note(CreateNoteInput {
            title: Some("同名".into()),
            ..Default::default()
        })?;
        assert!(v.undo_note(deleted).is_err());
        assert!(v.get_note(&other.id).is_ok());
        assert!(v.get_trash_note(&note.id).is_ok());
        Ok(())
    }
    #[test]
    fn undo_in_secure_tree() -> Result<()> {
        use crate::key_manager::{KeyManager, VaultMode};
        let temp = tempfile::tempdir()?;
        let (key, _) = KeyManager::create(VaultMode::Secure, "password-1")?;
        round_trip(&Vault::create_secure(
            &temp.path().join("library"),
            key,
            &Default::default(),
        )?)
    }
}
