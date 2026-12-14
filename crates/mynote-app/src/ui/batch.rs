use super::helpers::{FormInput, action_btn};
use super::*;
use gpui::StatefulInteractiveElement;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Selection {
    pub ids: BTreeSet<String>,
    pub view: String,
    anchor: Option<String>,
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Move,
    Tag,
    Pin,
    Unpin,
    Delete,
    Restore,
}

impl MyNoteApp {
    pub(super) fn select_batch(&mut self, id: String, range: bool, cx: &mut Context<Self>) {
        self.batch.view = self.view.clone();
        if range {
            let anchor = self
                .batch
                .anchor
                .as_ref()
                .or_else(|| self.active_note.as_ref().map(|note| &note.id));
            let list = self.filtered_notes(cx);
            let start = list.iter().position(|note| Some(&note.id) == anchor);
            let end = list.iter().position(|note| note.id == id);
            if let (Some(start), Some(end)) = (start, end) {
                let ids = list[start.min(end)..=start.max(end)]
                    .iter()
                    .map(|note| note.id.clone())
                    .collect();
                self.batch.ids = ids;
                cx.notify();
                return;
            }
        }
        self.batch.anchor = Some(id.clone());
        if !self.batch.ids.remove(&id) {
            self.batch.ids.insert(id);
        }
        cx.notify();
    }

    pub(super) fn batch_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        h_flex()
            .items_center()
            .flex_wrap()
            .gap(px(6.))
            .px(px(12.))
            .py(px(6.))
            .text_size(px(12.))
            .text_color(t::amber())
            .child(format!("已选 {} 篇", self.batch.ids.len()))
            .child(
                action_btn("batch-options", "批量操作", true).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.batch_input
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        this.open_overlay(ActiveOverlay::Batch, cx);
                    },
                )),
            )
            .child(
                action_btn("batch-reset", "取消", false).on_click(cx.listener(|this, _, _, cx| {
                    this.batch = Default::default();
                    cx.notify();
                })),
            )
    }

    pub(super) fn batch_modal(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let actions = if self.is_trash_view() {
            vec![("恢复", Action::Restore)]
        } else {
            vec![
                ("移动", Action::Move),
                ("添加标签", Action::Tag),
                ("置顶笔记", Action::Pin),
                ("取消置顶", Action::Unpin),
                ("删除", Action::Delete),
            ]
        };
        v_flex()
            .w(px(464.))
            .p(px(18.))
            .rounded(px(10.))
            .gap(px(14.))
            .bg(t::bg2())
            .text_color(t::fg())
            .child(format!("批量操作 · {} 篇", self.batch.ids.len()))
            .when(!self.is_trash_view(), |panel| {
                panel.child(FormInput::new(&self.batch_input))
            })
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(
                        actions
                            .into_iter()
                            .enumerate()
                            .map(|(index, (name, action))| {
                                action_btn(("batch-action", index), name, false).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        let ids = this.batch.ids.iter().cloned().collect();
                                        if matches!(action, Action::Delete) {
                                            if this.notes.iter().any(|note| {
                                                note.encrypted && this.batch.ids.contains(&note.id)
                                            }) {
                                                this.show_toast(
                                                    "所选笔记包含加密笔记，请先取消加密或取消选中",
                                                    false,
                                                    cx,
                                                );
                                                return;
                                            }
                                            this.open_overlay(
                                                ActiveOverlay::ConfirmDelete(DeleteTarget::Batch(
                                                    ids,
                                                )),
                                                cx,
                                            );
                                        } else {
                                            this.apply_batch(ids, action, window, cx);
                                        }
                                    }),
                                )
                            }),
                    )
                    .child(
                        action_btn("exit-batch", "关闭", false)
                            .on_click(cx.listener(|this, _, _, cx| this.close_overlay(cx))),
                    ),
            )
    }

    pub(super) fn apply_batch(
        &mut self,
        ids: Vec<String>,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.guard.locked || self.is_trash_view() != matches!(action, Action::Restore) {
            return;
        }
        let value = self.batch_input.read(cx).value().trim().to_owned();
        if matches!(action, Action::Tag | Action::Move)
            && value.trim_start_matches('#').trim().is_empty()
        {
            self.show_toast("请先输入目标目录或标签", false, cx);
            return;
        }
        self.flush_save_sync(cx);
        if self.saving || !self.flush_desktop_cards(cx) {
            return;
        }
        self.close_overlay(cx);
        let mut completed = Vec::new();
        let count = ids.len();
        self.backend.mark_internal_write();
        {
            // Vault writes through &self. Readers must not observe a partial batch.
            #[allow(clippy::readonly_write_lock)]
            let vault = self.backend.vault.write().unwrap();
            if matches!(action, Action::Delete) {
                for id in &ids {
                    let reason = match vault.get_note(id) {
                        Ok(note) if note.id == *id && !note.encrypted => continue,
                        Ok(note) if note.encrypted => "请先取消笔记加密再批量删除",
                        _ => "笔记已变更，请重新选择",
                    };
                    drop(vault);
                    self.show_toast(reason, false, cx);
                    return;
                }
            }
            for id in ids {
                let result = match action {
                    Action::Restore => vault.restore_note(&id),
                    Action::Delete => vault.delete_checked(&id, true),
                    _ => {
                        let Ok(note) = vault.get_note(&id) else {
                            continue;
                        };
                        if note.id != id {
                            continue;
                        }
                        let mut input = UpdateNoteInput::default();
                        match action {
                            Action::Move => input.folder = Some(value.clone()),
                            Action::Tag => {
                                let mut tags = note.tags.clone();
                                tags.push(value.clone());
                                input.tags = Some(tags);
                            }
                            Action::Pin | Action::Unpin => {
                                input.pinned = Some(matches!(action, Action::Pin))
                            }
                            _ => unreachable!(),
                        }
                        vault.update_from(&id, input, Some(&note), "批量操作")
                    }
                };
                if result.is_ok() {
                    completed.push(id);
                }
            }
        }
        for id in &completed {
            self.batch.ids.remove(id);
            if matches!(action, Action::Delete) {
                self.backend.remove_unlocked_password(id);
            }
            desktop_card::DesktopCardManager::sync_note(id, cx);
        }
        if !completed.is_empty() {
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
            if self
                .active_note
                .as_ref()
                .is_some_and(|note| completed.contains(&note.id))
            {
                let next = if self.is_trash_view() {
                    self.trash_notes.first().map(|note| note.id.clone())
                } else {
                    self.workspace.id().map(str::to_owned)
                };
                self.passive_select(next, window, cx);
            }
        }
        self.show_toast(
            format!(
                "已完成 {} 篇，未完成 {} 篇",
                completed.len(),
                count - completed.len()
            ),
            false,
            cx,
        );
        cx.notify();
    }
}
