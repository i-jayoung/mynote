use mynote_core::{CreateNoteInput, Note, UpdateNoteInput, Vault};

#[derive(Default)]
pub(super) struct Draft {
    recover_deleted: bool,
    session: String,
    pending: bool,
    last_saved: Option<Note>,
    adopted_created: Option<Note>,
}

impl Draft {
    // Only the companion can disappear when refreshing the tab list. The main
    // editor and desktop cards stay open so their users can restore and retry.
    pub fn companion() -> Self {
        Self {
            recover_deleted: true,
            ..Default::default()
        }
    }

    pub fn record_adopted_created(&mut self, note: Note) {
        self.last_saved = Some(note.clone());
        self.adopted_created = Some(note);
    }

    pub fn take_adopted_created(&mut self) -> Option<Note> {
        self.adopted_created.take()
    }

    pub fn checkpoint(&mut self, vault: &Vault, note: &Note, password: Option<&str>) {
        if self.session.is_empty() {
            self.session = mynote_core::generate_token();
        }
        if vault
            .checkpoint_draft(note, password, &self.session)
            .is_ok()
        {
            self.pending = true;
        }
    }

    pub fn save(
        &mut self,
        vault: &Vault,
        draft: &Note,
        base: Option<&Note>,
        password: Option<&str>,
    ) -> (anyhow::Result<Note>, bool, bool, bool) {
        // If an async save completed just before a foreground flush cancelled its UI callback,
        // use that newer own-save snapshot as the base so we never create spurious conflicts.
        let effective_base = match (base, self.last_saved.as_ref()) {
            (Some(b), Some(last))
                if b.id == draft.id && last.id == draft.id && last.updated > b.updated =>
            {
                Some(last)
            }
            (None, Some(last)) if last.id == draft.id => Some(last),
            _ => base,
        };
        let outcome = save(vault, draft, effective_base, password, self.recover_deleted);
        if outcome.0.is_err() {
            self.checkpoint(vault, draft, password);
        } else {
            if let Ok(ref saved) = outcome.0
                && !outcome.2
            {
                self.last_saved = Some(saved.clone());
            }
            if self.pending
                && vault
                    .finish_draft(&draft.id, password, &self.session)
                    .is_ok()
            {
                self.pending = false;
            }
        }
        outcome
    }
}

pub(super) fn save(
    vault: &Vault,
    draft: &Note,
    base: Option<&Note>,
    password: Option<&str>,
    recover_deleted: bool,
) -> (anyhow::Result<Note>, bool, bool, bool) {
    let disk = match vault.find_note(&draft.id) {
        Ok(Some(note)) if note.id == draft.id => note,
        Ok(None)
            if recover_deleted
                && base.is_some_and(|b| b.id == draft.id && b.encrypted == draft.encrypted) =>
        {
            if draft.encrypted && password.is_none() {
                return (Err(anyhow::anyhow!("笔记已锁定")), false, false, false);
            }
            let copy = vault.create_with_password(
                CreateNoteInput {
                    title: Some(format!("{}（冲突副本）", draft.title)),
                    body: Some(draft.body.clone()),
                    tags: Some(draft.tags.clone()),
                    ..Default::default()
                },
                password,
            );
            return (copy, false, true, false);
        }
        Ok(_) => return (Err(anyhow::anyhow!("笔记身份已改变")), false, false, false),
        Err(error) => return (Err(error), false, false, false),
    };
    if disk.encrypted != draft.encrypted {
        return (Err(anyhow::anyhow!("加密状态已更改")), false, false, false);
    }
    let mut input = UpdateNoteInput {
        title: Some(draft.title.clone()),
        body: Some(draft.body.clone()),
        ..Default::default()
    };
    if !draft.encrypted
        && draft.title == disk.title
        && draft.body.replace("\r\n", "\n") == disk.body.replace("\r\n", "\n")
    {
        return (Ok(disk), false, false, true);
    }
    let diverged = base.is_none_or(|original| {
        original.id != disk.id
            || original.encrypted != disk.encrypted
            || original.title != disk.title
            || if disk.encrypted {
                original.updated != disk.updated
            } else {
                original.body != disk.body
            }
    });
    if !diverged
        && draft.encrypted
        && let Some(original) = base
        && original.title == draft.title
        && original.body.replace("\r\n", "\n") == draft.body.replace("\r\n", "\n")
    {
        return (Ok(original.clone()), false, false, true);
    }
    if diverged {
        let merged = base
            .filter(|original| original.id == disk.id && !original.encrypted && !disk.encrypted)
            .and_then(|original| {
                let title = if original.title == draft.title {
                    &disk.title
                } else if original.title == disk.title || disk.title == draft.title {
                    &draft.title
                } else {
                    return None;
                };
                let body = mynote_sync::merge::three_way_merge_text(
                    &original.body,
                    &draft.body,
                    &disk.body,
                )?;
                Some((title.clone(), body))
            });
        if let Some((title, body)) = merged {
            input.title = Some(title);
            input.body = Some(body);
        } else {
            if draft.encrypted && password.is_none() {
                return (Err(anyhow::anyhow!("笔记已锁定")), false, false, false);
            }
            let copy = vault.create_with_password(
                CreateNoteInput {
                    title: Some(format!("{}（冲突副本）", draft.title)),
                    body: Some(draft.body.clone()),
                    tags: Some(draft.tags.clone()),
                    folder: Some(disk.folder),
                    ..Default::default()
                },
                password,
            );
            return (copy, false, true, false);
        }
    }
    let result = if draft.encrypted {
        password
            .ok_or_else(|| anyhow::anyhow!("笔记已锁定"))
            .and_then(|secret| {
                vault.update_encrypted_checked(&draft.id, input, secret, Some(&disk))
            })
    } else {
        vault.update_checked(&draft.id, input, Some(&disk))
    };
    (result, diverged, false, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleted_draft_becomes_a_new_copy_without_restoring_the_original() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let vault = Vault::open(root.path().into())?;
        let base = vault.create_note(CreateNoteInput {
            title: Some("计划".into()),
            ..Default::default()
        })?;
        let mut draft = base.clone();
        draft.body = "本机未保存的修改".into();
        vault.delete_note(&base.id)?;
        assert!(
            Draft::default()
                .save(&vault, &draft, Some(&base), None)
                .0
                .is_err()
        );
        let (copy, _, conflict, _) = Draft::companion().save(&vault, &draft, Some(&base), None);
        let copy = copy?;
        assert!(conflict && copy.id != base.id);
        assert!(vault.find_note(&base.id)?.is_none());
        assert_eq!(vault.get_note(&copy.id)?.body.trim(), draft.body);
        Ok(())
    }

    #[test]
    fn local_edits_merge_with_append_and_preserve_overlaps() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let vault = Vault::open(root.path().into())?;
        let original = vault.create_note(CreateNoteInput {
            title: Some("计划".into()),
            body: Some("甲\n乙\n丙\n".into()),
            ..Default::default()
        })?;
        let mut draft = original.clone();
        draft.body = "修改\n乙\n丙\n".into();
        vault.update_note(
            &original.id,
            UpdateNoteInput {
                append: Some("追加".into()),
                ..Default::default()
            },
        )?;
        let (saved, merged, conflict, _) = save(&vault, &draft, Some(&original), None, false);
        let saved = saved?;
        assert!(merged && !conflict && saved.body.contains("追加") && saved.body.contains("修改"));
        draft.body = "重叠\n乙\n丙\n".into();
        let (copy, _, conflict, _) = save(&vault, &draft, Some(&original), None, false);
        assert!(conflict);
        assert_ne!(copy?.id, original.id);
        assert_eq!(vault.get_note(&original.id)?.body, saved.body);
        Ok(())
    }

    #[test]
    fn encrypted_saves_skip_noop_reject_wrong_password_and_avoid_false_conflicts()
    -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let vault = Vault::open(root.path().into())?;
        let created = vault.create_note(CreateNoteInput {
            title: Some("私密便签".into()),
            body: Some("初始内容".into()),
            ..Default::default()
        })?;
        vault.encrypt_note(&created.id, "secret-123")?;
        let unlocked = vault.decrypt_note_content(&created.id, "secret-123", false)?;

        // No-op encrypted save must not rewrite disk or bump timestamp
        let mut draft_state = Draft::default();
        let (same, merged, conflict, same_content) =
            draft_state.save(&vault, &unlocked, Some(&unlocked), Some("secret-123"));
        let same = same?;
        assert!(!merged && !conflict && same_content);
        assert_eq!(same.updated, unlocked.updated);

        // First edit records revision and caches verified cipher + edit window
        let mut edited1 = unlocked.clone();
        edited1.body = "第一次修改".into();
        let (saved1, _, conflict1, same1) =
            draft_state.save(&vault, &edited1, Some(&unlocked), Some("secret-123"));
        let saved1 = saved1?;
        assert!(!conflict1 && !same1);
        assert_eq!(saved1.id, created.id);
        assert_eq!(
            vault
                .decrypt_note_content(&created.id, "secret-123", false)?
                .body,
            "第一次修改"
        );
        assert_eq!(vault.revisions(&created.id, Some("secret-123"))?.len(), 1);

        // Second rapid edit (simulating stale UI base after cancelled async save)
        // must use Draft's last_saved without spurious conflict, and still reject wrong password
        let mut edited2 = edited1.clone();
        edited2.body = "第二次快速修改".into();
        let (wrong_res, _, _, _) =
            draft_state.save(&vault, &edited2, Some(&unlocked), Some("wrong-pass"));
        assert!(wrong_res.is_err());

        let (saved2, _, conflict2, same2) =
            draft_state.save(&vault, &edited2, Some(&unlocked), Some("secret-123"));
        let saved2 = saved2?;
        assert!(!conflict2 && !same2);
        assert_eq!(saved2.id, created.id);
        assert_eq!(
            vault
                .decrypt_note_content(&created.id, "secret-123", false)?
                .body,
            "第二次快速修改"
        );
        Ok(())
    }
}
