use super::*;
use mynote_core::todos::TodoItem;

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub(in crate::ui) enum Destination {
    #[default]
    New,
    Folder(String),
    Note(String),
    Today,
    Todo,
}

#[derive(Default, Clone)]
pub(super) struct Plan {
    pub target: Destination,
    pub tags: Vec<String>,
    pub files: Vec<Attachment>,
}

enum Saved {
    Note(Box<Note>, Option<mynote_core::vault::UndoNote>),
    Todos(Vec<mynote_core::todos::Delta>),
}

impl Plan {
    fn write(&self, a: &MyNoteApp, text: &str) -> Result<Saved, &'static str> {
        // Keep the daily note lookup and append serialized with other modifications.
        #[allow(clippy::readonly_write_lock)]
        let vault = a.backend.vault.write().unwrap();
        if vault.locked() || vault.root() != a.config.vault_path {
            return Err("请先解锁原笔记库");
        }
        a.validate_attachments(&self.files)?;
        a.backend.mark_internal_write();
        match &self.target {
            Destination::Todo => {
                if !self.files.is_empty() {
                    return Err("独立待办只支持文字，请先移除附件或改为保存笔记");
                }
                let date = mynote_core::clock::local_now().date().to_string();
                let suffix = self
                    .tags
                    .iter()
                    .map(|tag| format!(" #{tag}"))
                    .collect::<String>();
                let changes = text
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| {
                        let value = s.strip_prefix("- [ ] ").unwrap_or(s);
                        (
                            None,
                            Some(TodoItem::new(format!("{value}{suffix}"), date.clone())),
                        )
                    })
                    .collect::<Vec<_>>();
                if changes.is_empty() {
                    return Err("请先输入待办内容");
                }
                vault
                    .change_todos(&changes)
                    .map_err(|_| "待办保存失败，内容已保留")?;
                Ok(Saved::Todos(changes))
            }
            Destination::Note(id) => {
                let current = vault.get_note(id).map_err(|_| "原笔记已移除，请重新选择")?;
                if current.id != *id {
                    return Err("原笔记已移除，请重新选择");
                }
                let password = a.backend.unlocked_password(id);
                if current.encrypted {
                    if password.is_none() {
                        return Err("请先在主窗口解锁此笔记");
                    }
                    if !self.files.is_empty() {
                        return Err("单篇加密不保护独立附件，请移除附件后重试");
                    }
                }
                let input = UpdateNoteInput {
                    append: Some(with_links(&self.files, text, &vault)?),
                    tags: (!self.tags.is_empty())
                        .then(|| current.tags.iter().chain(&self.tags).cloned().collect()),
                    ..Default::default()
                };
                let note = if current.encrypted {
                    vault.update_encrypted_checked(
                        id,
                        input,
                        password.as_deref().unwrap(),
                        Some(&current),
                    )
                } else {
                    vault.update_checked(id, input, Some(&current))
                }
                .map_err(|_| "笔记有变化或无法写入，请重新确认后重试")?;
                let change = mynote_core::vault::UndoNote::content(current, &note, "撤销追加");
                Ok(Saved::Note(Box::new(note), change))
            }
            Destination::Today => {
                let now = mynote_core::clock::local_now();
                let record = format!("{} · {text}", now.strftime("%H:%M"));
                let files = super::super::attachments::asset_inputs(&self.files);
                let mut previous = None;
                let (note, _, _) = vault
                    .daily_note_recording_previous(
                        now.date(),
                        Some(&record),
                        &self.tags,
                        &files,
                        &mut previous,
                    )
                    .map_err(|_| "无法追加，请检查今日笔记是否已加密或只读")?;
                let change = previous
                    .and_then(|old| mynote_core::vault::UndoNote::content(old, &note, "撤销追加"));
                Ok(Saved::Note(Box::new(note), change))
            }
            Destination::New | Destination::Folder(_) => {
                let folder = if let Destination::Folder(path) = &self.target {
                    if !vault
                        .list_folders()
                        .map_err(|_| "读取文件夹失败")?
                        .iter()
                        .any(|f| &f.path == path)
                    {
                        return Err("原文件夹已移除，请重新选择");
                    }
                    Some(path.clone())
                } else {
                    None
                };
                let (title, body) = if text.is_empty() {
                    (
                        self.files
                            .first()
                            .map(|f| f.name.clone())
                            .unwrap_or_default(),
                        String::new(),
                    )
                } else {
                    capture_parts(text)
                };
                vault
                    .create_note(CreateNoteInput {
                        title: Some(title),
                        body: Some(with_links(&self.files, &body, &vault)?),
                        folder,
                        tags: Some(self.tags.clone()),
                        ..Default::default()
                    })
                    .map(|note| Saved::Note(Box::new(note), None))
                    .map_err(|_| "保存失败，内容已保留，请重试")
            }
        }
    }
}

impl MyNoteApp {
    pub(super) fn commit_capture(
        &mut self,
        text: &str,
        plan: &Plan,
        c: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if !available(self, c) || self.batch_busy || self.todos.busy {
            return Err("当前空间忙，请稍后重试");
        }
        if matches!(plan.target, Destination::Note(_) | Destination::Today) {
            self.flush_save_sync(c);
            if self.saving || !self.flush_desktop_cards(c) {
                return Err("笔记有未保存的更改，请稍后重试");
            }
        }
        let result = plan.write(self, text)?;
        self.guard.local_change(&self.config, true);
        match result {
            Saved::Note(note, change) => {
                if note.encrypted {
                    self.backend
                        .cache_decrypted_body(&note.id, note.updated, note.body.clone());
                }
                self.update_catalog_note(&note);
                self.refresh_vault_data(c);
                desktop_card::DesktopCardManager::sync_note(&note.id, c);
                if let Some(change) = change {
                    self.offer_note_undo("已追加快速记录", vec![change], c);
                } else if !note.encrypted {
                    self.offer_creation(&note, "已保存快速记录", c);
                } else {
                    self.show_toast("已追加至加密笔记", false, c);
                }
            }
            Saved::Todos(items) => {
                self.load_todos(c);
                self.offer_captured_todos(items, c);
            }
        }
        self.workspace.capture_destination = plan.target.clone();
        self.checkpoint_workspace(true, c);
        c.notify();
        Ok(())
    }
}
