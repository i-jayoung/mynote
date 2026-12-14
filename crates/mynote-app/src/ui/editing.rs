use mynote_core::{CreateNoteInput, Note, UpdateNoteInput, Vault};

#[derive(Default)]
pub(super) struct Draft {
    session: String,
    pending: bool,
}

impl Draft {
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
        let outcome = save(vault, draft, base, password);
        if outcome.0.is_err() {
            self.checkpoint(vault, draft, password);
        } else if self.pending
            && vault
                .finish_draft(&draft.id, password, &self.session)
                .is_ok()
        {
            self.pending = false;
        }
        outcome
    }
}

pub(super) fn save(
    vault: &Vault,
    draft: &Note,
    base: Option<&Note>,
    password: Option<&str>,
) -> (anyhow::Result<Note>, bool, bool, bool) {
    let disk = match vault.get_note(&draft.id) {
        Ok(note) if note.id == draft.id => note,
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
        let (saved, merged, conflict, _) = save(&vault, &draft, Some(&original), None);
        let saved = saved?;
        assert!(merged && !conflict && saved.body.contains("追加") && saved.body.contains("修改"));
        draft.body = "重叠\n乙\n丙\n".into();
        let (copy, _, conflict, _) = save(&vault, &draft, Some(&original), None);
        assert!(conflict);
        assert_ne!(copy?.id, original.id);
        assert_eq!(vault.get_note(&original.id)?.body, saved.body);
        Ok(())
    }
}
