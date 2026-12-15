use super::*;
use gpui::StatefulInteractiveElement;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Selection {
    pub enabled: bool,
    pub ids: BTreeSet<String>,
    pub view: String,
    anchor: Option<String>,
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Untag,
    Move,
    Tag,
    Pin,
    Unpin,
    Delete,
    Restore,
}

impl MyNoteApp {
    pub(super) fn select_batch(&mut self, id: String, range: bool, cx: &mut Context<Self>) {
        self.batch.enabled = true;
        self.batch.view = self.view.clone();
        if range {
            let anchor = self
                .batch
                .anchor
                .as_ref()
                .or_else(|| (self.view == "tasks").then_some(&self.workspace.todo.selected))
                .or_else(|| self.active_note.as_ref().map(|note| &note.id));
            let list = self.row_keys(cx);
            let start = list.iter().position(|note| Some(note) == anchor);
            let end = list.iter().position(|note| *note == id);
            if let (Some(start), Some(end)) = (start, end) {
                let ids = list[start.min(end)..=start.max(end)]
                    .iter()
                    .cloned()
                    .collect();
                self.batch.ids = ids;
                cx.notify();
                return;
            }
        }
        self.batch.anchor = Some(id.clone());
        if !self.batch.ids.remove(&id) {
            self.batch.ids.insert(id);
        } else if self.batch.ids.is_empty() {
            self.batch = Default::default();
            self.todos.stamp = None;
            self.todos.menu = None;
            self.context_menu = None;
        }
        cx.notify();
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
        if ids.is_empty() || self.batch_busy {
            return;
        }
        let value = self.batch_input.read(cx).value().trim().to_owned();
        self.apply_batch_value(ids, action, value, window, cx);
    }
    pub(super) fn apply_batch_value(
        &mut self,
        ids: Vec<String>,
        action: Action,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.guard.locked
            || self.batch_busy
            || ids.is_empty()
            || self.is_trash_view() != matches!(action, Action::Restore)
        {
            return;
        }
        let tag = self.view.strip_prefix("t:").unwrap_or_default().to_owned();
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
        self.batch_busy = true;
        let root = self.config.vault_path.clone();
        let backend = self.backend.clone();
        let backend_check = backend.clone();
        let page = self.view.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let completed = cx
                .background_executor()
                .spawn(async move {
                    let Ok(vault) = backend.vault.read() else {
                        return completed;
                    };
                    if vault.locked() || vault.root() != root {
                        return completed;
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
                                    Action::Untag => {
                                        input.tags = Some(
                                            note.tags
                                                .iter()
                                                .filter(|s| **s != tag)
                                                .cloned()
                                                .collect(),
                                        )
                                    }
                                    Action::Move => input.folder = Some(value.clone()),
                                    Action::Tag => {
                                        let mut tags = note.tags.clone();
                                        if !tags.contains(&value) {
                                            tags.push(value.clone());
                                        }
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
                    completed
                })
                .await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.batch_busy = false;
                if this.guard.locked || !Arc::ptr_eq(&this.backend, &backend_check) {
                    return;
                }
                for id in &completed {
                    if this.view == page {
                        this.batch.ids.remove(id);
                    }
                    if matches!(action, Action::Delete) {
                        this.backend.remove_unlocked_password(id);
                    }
                    desktop_card::DesktopCardManager::sync_note(id, cx);
                }
                if this.batch.ids.is_empty() {
                    this.batch = Default::default()
                }
                if !completed.is_empty() {
                    if matches!(action, Action::Restore | Action::Delete) {
                        let ids: HashSet<_> = completed.iter().map(String::as_str).collect();
                        let restoring = matches!(action, Action::Restore);
                        if restoring {
                            this.trash_notes.retain(|n| !ids.contains(n.id.as_str()))
                        } else {
                            this.notes.retain(|n| !ids.contains(n.id.as_str()));
                            // The startup catalog may still be incomplete.
                            this.workspace.retain_notes(|id| !ids.contains(id));
                            if this.catalog_job.is_some() || this.refresh_job.is_some() {
                                this.catalog_edits.extend(completed.iter().cloned())
                            }
                        }
                        this.todos.stamp = None;
                        if !this.saving
                            && this.save_inflight.is_none()
                            && this.is_trash_view() == restoring
                            && this
                                .active_note
                                .as_ref()
                                .is_some_and(|n| ids.contains(n.id.as_str()))
                        {
                            let target = if restoring {
                                this.trash_notes.first().map(|n| n.id.clone())
                            } else {
                                this.workspace.id().map(str::to_owned).or_else(|| {
                                    this.filtered_notes(cx).first().map(|n| n.id.clone())
                                })
                            };
                            this.passive_select(target, window, cx);
                        }
                    }
                    this.guard.local_change(&this.config, true);
                    this.refresh_vault_async(true, window, cx);
                }
                this.show_toast(
                    format!(
                        "已完成 {} 篇，未完成 {} 篇",
                        completed.len(),
                        count - completed.len()
                    ),
                    false,
                    cx,
                );
                cx.notify();
            });
        })
        .detach();
    }
}

impl MyNoteApp {
    fn row_keys(&self, cx: &App) -> Vec<String> {
        if self.view == "tasks" {
            self.todos.rows.iter().map(|i| i.key.clone()).collect()
        } else {
            self.filtered_notes(cx)
                .iter()
                .map(|i| i.id.clone())
                .collect()
        }
    }
    pub(super) fn select_all_rows(&mut self, cx: &mut Context<Self>) {
        let ids = self.row_keys(cx);
        if ids.is_empty() {
            self.batch = Default::default();
            cx.notify();
            return;
        }
        self.batch.enabled = true;
        self.batch.view = self.view.clone();
        self.batch.anchor = ids.first().cloned();
        self.batch.ids = ids.into_iter().collect();
        cx.notify()
    }
    pub(super) fn delete_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.batch.ids.is_empty() || self.is_trash_view() {
            return;
        }
        if self.view == "tasks" {
            self.todo_action("删除", w, cx);
            return;
        }
        if self
            .notes
            .iter()
            .any(|n| n.encrypted && self.batch.ids.contains(&n.id))
        {
            self.show_toast("请先取消选中加密笔记", false, cx);
            return;
        }
        self.open_overlay(
            ActiveOverlay::ConfirmDelete(DeleteTarget::Batch(
                self.batch.ids.iter().cloned().collect(),
            )),
            cx,
        )
    }
    pub(super) fn note_batch_menu(
        &mut self,
        id: &str,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        if !self.batch.ids.contains(id) {
            self.batch.ids.clear();
            self.select_batch(id.to_owned(), false, cx)
        }
        self.open_context_menu(ContextMenuKind::Batch, position, cx)
    }
    pub(super) fn selection_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let active = self.batch.enabled;
        h_flex()
            .h(px(28.))
            .items_center()
            .gap(px(10.))
            .text_size(px(12.))
            .text_color(t::amber())
            .child(
                div()
                    .flex_1()
                    .text_size(px(15.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t::fg())
                    .child(if active {
                        format!(
                            "已选 {} {}",
                            self.batch.ids.len(),
                            if self.view == "tasks" { "项" } else { "篇" }
                        )
                    } else {
                        "待办事项".to_owned()
                    }),
            )
            .when(self.view == "tasks", |r| {
                use gpui_component::Sizable as _;
                r.child(
                    div()
                        .id("desktop-todos")
                        .p(px(5.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(t::bg4()))
                        .child(gpui_component::Icon::new(gpui_kit_assets::IconName::Pin).small())
                        .on_click(cx.listener(move |a, _, w, c| {
                            if active {
                                a.todo_action("钉到桌面", w, c)
                            } else {
                                a.show_todo_card(w, c)
                            }
                        })),
                )
            })
            .when(!active, |r| {
                r.child(
                    div()
                        .id("new-todo")
                        .px(px(7.))
                        .py(px(5.))
                        .rounded(px(7.))
                        .bg(t::amber_bg())
                        .hover(|s| s.bg(t::amber_bg_hover()))
                        .child("＋新增待办")
                        .on_click(cx.listener(|a, _, w, c| a.new_todo(String::new(), w, c))),
                )
            })
            .when(active, |r| {
                r.child(
                    div()
                        .id("pick-all")
                        .child("全选")
                        .on_click(cx.listener(|a, _, w, c| {
                            w.focus(&a.list_focus, c);
                            a.select_all_rows(c)
                        })),
                )
                .child(
                    div()
                        .id("pick-exit")
                        .child("取消")
                        .text_color(t::fg2())
                        .on_click(cx.listener(|a, _, _, c| {
                            a.batch = Default::default();
                            c.notify()
                        })),
                )
            })
            .with_animation(
                ("multi-header", active as usize),
                Animation::new(Duration::from_millis(160)),
                |r, d| r.opacity(0.45 + 0.55 * d),
            )
    }
    pub(super) fn pick_box(&self, checked: bool, idx: usize) -> impl IntoElement + use<> {
        h_flex()
            .flex_shrink_0()
            .justify_center()
            .items_center()
            .size(px(if self.view == "tasks" { 17. } else { 16. }))
            .rounded(px(4.))
            .border_1()
            .border_color(if checked { t::amber() } else { t::fg3() })
            .text_color(t::bg0())
            .text_size(px(12.))
            .when(checked, |s| s.bg(t::amber()).child("✓"))
            .with_animation(
                ("pick-box", idx),
                Animation::new(Duration::from_millis(160)).with_easing(ease_out_cubic),
                |e, d| e.opacity(0.55 + 0.45 * d),
            )
    }
    pub(super) fn batch_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tasks = self.view == "tasks";
        let names = if tasks {
            vec!["完成", "取消完成", "改期", "编辑", "删除"]
        } else if self.is_trash_view() {
            vec!["恢复"]
        } else if self.view == "recent" {
            vec!["移除记录", "移动", "置顶", "删除"]
        } else if self.view.starts_with("t:") {
            vec!["移除标签", "标签", "移动", "删除"]
        } else {
            vec![
                "移动",
                "标签",
                if self.view == "pinned" {
                    "取消置顶"
                } else {
                    "置顶"
                },
                "删除",
            ]
        };
        h_flex()
            .w_full()
            .flex_shrink_0()
            .h(px(46.))
            .px(px(9.))
            .items_center()
            .justify_between()
            .border_t_1()
            .border_color(t::line())
            .bg(t::bg2())
            .children(names.into_iter().enumerate().map(|(i, label)| {
                let enabled = !self.batch_busy
                    && !self.batch.ids.is_empty()
                    && (label != "改期"
                        || self
                            .todos
                            .rows
                            .iter()
                            .any(|r| r.item.is_some() && self.batch.ids.contains(&r.key)));
                div()
                    .id(("row-action", i))
                    .px(px(4.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .text_color(if label == "删除" { t::red() } else { t::fg() })
                    .when(!enabled, |s| s.opacity(0.38))
                    .when(enabled, |s| {
                        s.hover(|s| s.bg(t::bg4())).on_click(cx.listener(
                            move |a, ev: &gpui::ClickEvent, w, c| {
                                if label == "删除" {
                                    a.delete_selection(w, c)
                                } else if tasks {
                                    a.todo_action(label, w, c)
                                } else if label == "移除记录" {
                                    a.workspace.recent.retain(|v| !a.batch.ids.contains(&v.id));
                                    a.batch = Default::default();
                                    a.checkpoint_workspace(true, c);
                                    c.notify()
                                } else {
                                    let action = match label {
                                        "置顶" => Action::Pin,
                                        "取消置顶" => Action::Unpin,
                                        "移除标签" => Action::Untag,
                                        "恢复" => Action::Restore,
                                        _ => {
                                            a.batch_input.update(c, |i, c| i.set_value("", w, c));
                                            a.open_context_menu(
                                                if label == "标签" {
                                                    ContextMenuKind::Labels
                                                } else {
                                                    ContextMenuKind::Move
                                                },
                                                ev.position(),
                                                c,
                                            );
                                            return;
                                        }
                                    };
                                    a.apply_batch(
                                        a.batch.ids.iter().cloned().collect(),
                                        action,
                                        w,
                                        c,
                                    )
                                }
                            },
                        ))
                    })
                    .child(label)
            }))
            .with_animation(
                "batch-footer",
                Animation::new(Duration::from_millis(180)).with_easing(ease_out_cubic),
                |e, p| e.opacity(p),
            )
    }
}
