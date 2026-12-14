use super::helpers::Pressable as _;
use super::*;
use chrono::Local;
use gpui::{AnyElement, StatefulInteractiveElement};
use mynote_core::knowledge::{TaskLine, template};

impl MyNoteApp {
    pub(super) fn link_prefix(&self, cx: &App) -> Option<String> {
        let input = self.body_input.read(cx);
        let end = input.cursor();
        let text = input.text();
        let mut start = end.saturating_sub(180);
        while start < end && !text.is_char_boundary(start) {
            start += 1;
        }
        let tail = text.slice(start..end).to_string();
        let (before, query) = tail.rsplit_once("[[")?;
        if before.ends_with('\\') || query.contains(['[', ']', '|', '#', '\n', '\r', '`']) {
            return None;
        }
        Some(query.to_owned())
    }

    pub(super) fn link_suggestions(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(query) = self.tab_ui.suggestions.clone() else {
            return div().into_any_element();
        };
        let lower = query.to_lowercase();
        let mut row = h_flex()
            .gap(px(6.))
            .w_full()
            .overflow_hidden()
            .bg(t::bg1())
            .px(px(10.))
            .py(px(6.))
            .text_size(px(12.))
            .text_color(t::amber());
        for (index, note) in self
            .notes
            .iter()
            .filter(|note| {
                !note.encrypted
                    && self
                        .active_note
                        .as_ref()
                        .is_none_or(|active| active.id != note.id)
                    && note.rel_path.to_lowercase().contains(&lower)
            })
            .take(5)
            .enumerate()
        {
            let path = note.rel_path.trim_end_matches(".md").replace('\\', "/");
            let label = path.clone();
            let expected = query.clone();
            row = row.child(
                div()
                    .id(("link-option", index))
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .rounded(px(5.))
                    .p(px(5.))
                    .pressable()
                    .hover(|item| item.bg(t::bg3()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.link_prefix(cx).as_ref() != Some(&expected) {
                            return;
                        }
                        this.body_input.update(cx, |input, cx| {
                            let end = input.cursor();
                            let trailing = input
                                .text()
                                .slice(end..)
                                .chars()
                                .take(2)
                                .take_while(|letter| *letter == ']')
                                .count();
                            input.set_selected_range(end - expected.len()..end + trailing, cx);
                            input.replace(format!("{path}]]"), window, cx);
                            input.focus(window, cx);
                        });
                        this.on_editor_keystroke(false, true, cx);
                    }))
                    .child(label),
            );
        }
        row.child(
            div()
                .id("close-suggestions")
                .pressable()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tab_ui.suggestions = None;
                    cx.notify();
                }))
                .child("收起"),
        )
        .into_any_element()
    }

    pub(super) fn apply_template(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let note = self.backend.vault.read().unwrap().get_note(id);
        let Ok(note) = note else {
            self.show_toast("模板已失效", false, cx);
            return;
        };
        if note.encrypted || note.id != id || note.folder != "模板" {
            return;
        }
        let title = format!("{} {}", note.title, Local::now().format("%Y-%m-%d"));
        let (body, cursor) = template(&note.body, &title, Local::now());
        self.tab_ui.templates = false;
        self.create_new_note(Some(title), Some(body), Some("收件箱".into()), window, cx);
        if let Some(offset) = cursor
            && self
                .active_note
                .as_ref()
                .is_some_and(|note| note.body.is_char_boundary(offset))
        {
            self.body_input.update(cx, |input, cx| {
                input.set_selected_range(offset..offset, cx);
                input.focus(window, cx);
            });
        }
    }

    fn change_task(
        &mut self,
        id: &str,
        task: &TaskLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_save_sync(cx);
        if self.saving {
            return;
        }
        let saved = self.backend.vault.write().unwrap().toggle_task(id, task);
        match saved {
            Ok(updated) => {
                self.guard.local_change(&self.config, true);
                self.search.update(&updated);
                if let Some(entry) = self.notes.iter_mut().find(|note| note.id == id) {
                    *entry = NoteSummary::from(&updated);
                }
                if self.active_note.as_ref().is_some_and(|note| note.id == id) {
                    self.passive_select(Some(id.to_owned()), window, cx);
                }
                desktop_card::DesktopCardManager::sync_note(id, cx);
            }
            Err(_) => {
                self.refresh_vault_data(cx);
                self.show_toast("任务已变更或写入失败，请核对原文", false, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn task_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut rows = Vec::new();
        let today = Local::now().date_naive().to_string();
        let query = self.search_input.read(cx).value().trim().to_lowercase();
        for note in &self.notes {
            let Some(doc) = self.search.knowledge.get(&note.id) else {
                continue;
            };
            for task in &doc.tasks {
                if (self.tab_ui.task_filter == 1 && task.checked)
                    || (self.tab_ui.task_filter == 2 && !task.checked)
                    || (self.tab_ui.task_filter == 3
                        && !task.text.contains(&today)
                        && note.title != today)
                {
                    continue;
                }
                if !query.is_empty()
                    && !format!(
                        "{} {} {} {}",
                        note.title,
                        task.text,
                        note.folder,
                        note.tags.join(" ")
                    )
                    .to_lowercase()
                    .contains(&query)
                {
                    continue;
                }
                let id = note.id.clone();
                let toggle_id = id.clone();
                let toggle = task.clone();
                let offset = task.offset;
                let index = rows.len();
                rows.push(
                    h_flex()
                        .id(("task", index))
                        .items_center()
                        .gap(px(9.))
                        .flex_shrink_0()
                        .p(px(9.))
                        .rounded(px(7.))
                        .pressable()
                        .hover(|hover| hover.bg(t::bg3()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_from_list(id.clone(), false, window, cx);
                            if !this.saving
                                && this.active_note.as_ref().is_some_and(|note| {
                                    note.id == id
                                        && !note.encrypted
                                        && note.body.is_char_boundary(offset)
                                })
                            {
                                this.set_editor_mode(EditorMode::Edit, window, cx);
                                this.body_input.update(cx, |input, cx| {
                                    input.set_selected_range(offset..offset, cx);
                                    input.focus(window, cx);
                                });
                            }
                        }))
                        .child(
                            div()
                                .id(("task-check", index))
                                .size(px(18.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .border_1()
                                .border_color(t::amber())
                                .rounded(px(4.))
                                .text_color(t::amber())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.change_task(&toggle_id, &toggle, window, cx);
                                }))
                                .child(if task.checked { "✓" } else { "" }),
                        )
                        .child(
                            v_flex()
                                .min_w(px(0.))
                                .flex_1()
                                .gap(px(5.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .text_color(if task.checked { t::fg3() } else { t::fg() })
                                        .child(if task.text.is_empty() {
                                            "未命名任务".into()
                                        } else {
                                            task.text.clone()
                                        }),
                                )
                                .child(
                                    div()
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(px(11.))
                                        .text_color(t::fg3())
                                        .child(format!("{} · 第 {} 行", note.title, task.line)),
                                ),
                        ),
                );
            }
        }
        v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .px(px(10.))
            .child(
                h_flex().flex_wrap().gap(px(6.)).children(
                    ["全部", "未完成", "已完成", "今天"]
                        .into_iter()
                        .enumerate()
                        .map(|(index, label)| {
                            helpers::action_btn(
                                ("task-filter", index),
                                label,
                                self.tab_ui.task_filter == index,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.tab_ui.task_filter = index;
                                    cx.notify();
                                },
                            ))
                        }),
                ),
            )
            .child(
                v_flex()
                    .id("tasks-list")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .pt(px(8.))
                    .when(rows.is_empty(), |list| {
                        list.child(
                            div()
                                .p(px(14.))
                                .text_color(t::fg3())
                                .text_size(px(12.))
                                .child("没有匹配的任务"),
                        )
                    })
                    .children(rows),
            )
    }

    fn repair_link(&mut self, old: &str, new: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_trash_view() || self.is_active_note_locked() {
            return;
        }
        self.flush_save_sync(cx);
        if self.saving {
            return;
        }
        let Some(note) = &self.active_note else {
            return;
        };
        let Some(body) = mynote_core::knowledge::Document::retarget(note, old, new) else {
            self.show_toast("链接已变化或目标路径不受支持", false, cx);
            return;
        };
        if self.mode == EditorMode::Preview {
            self.set_editor_mode(EditorMode::Edit, window, cx);
        }
        self.body_input.update(cx, |input, cx| {
            input.set_selected_range(0..input.text().len(), cx);
            input.replace(body, window, cx);
            input.focus(window, cx);
        });
        self.tab_ui.repair = None;
        self.on_editor_keystroke(false, true, cx);
    }

    pub(super) fn knowledge_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(target) = self
            .active_note
            .as_ref()
            .and_then(|note| self.notes.iter().find(|item| item.id == note.id))
        else {
            return div().into_any_element();
        };
        let unique = self
            .notes
            .iter()
            .filter(|note| note.title.eq_ignore_ascii_case(&target.title))
            .count()
            == 1;
        let mut duplicates = Vec::new();
        let mut links = Vec::new();
        let mut related = Vec::new();
        let mut references = Vec::new();
        let outgoing = self.search.knowledge.get(&target.id);
        let mut missing = outgoing.map(|doc| doc.links.clone()).unwrap_or_default();
        let mut titles = std::collections::HashMap::new();
        for note in &self.notes {
            *titles.entry(note.title.to_lowercase()).or_insert(0usize) += 1;
            missing.remove(&note.title.to_lowercase());
            missing.remove(&note.rel_path.trim_end_matches(".md").to_lowercase());
            missing.remove(&format!("{}/{}", note.folder, note.title).to_lowercase());
        }
        for note in &self.notes {
            if note.id == target.id || note.encrypted {
                continue;
            }
            let incoming = self
                .search
                .knowledge
                .get(&note.id)
                .is_some_and(|doc| doc.references(target, unique));
            let linked = outgoing.is_some_and(|doc| {
                doc.references(note, titles.get(&note.title.to_lowercase()) == Some(&1))
            });
            if self.search.same_body(&target.id, &note.id) {
                duplicates.push(note);
            }
            if incoming {
                references.push(note);
            }
            if linked {
                links.push(note);
            }
            let tags = note
                .tags
                .iter()
                .filter(|tag| target.tags.contains(tag))
                .count();
            let score = 4 * usize::from(incoming || linked)
                + 2 * tags
                + usize::from(note.folder == target.folder);
            if score > 0 {
                related.push((score, note));
            }
        }
        related.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        let mut panel = v_flex()
            .id("knowledge-panel")
            .h_full()
            .w(px(218.))
            .flex_shrink_0()
            .bg(t::bg1())
            .border_l_1()
            .border_color(t::line())
            .overflow_y_scroll()
            .p(px(12.))
            .gap(px(6.));
        for (section, items) in [
            ("文内链接", links),
            ("重复正文", duplicates),
            ("反向链接", references),
            (
                "相关笔记",
                related.into_iter().take(8).map(|(_, note)| note).collect(),
            ),
        ] {
            panel = panel.child(
                div()
                    .py(px(8.))
                    .text_size(px(12.))
                    .text_color(t::amber())
                    .child(format!("{section} · {}", items.len())),
            );
            for (index, note) in items.into_iter().enumerate() {
                let id = note.id.clone();
                let hint = note.snippet.clone();
                panel = panel.child(
                    v_flex()
                        .id((section, index))
                        .tooltip(move |_, cx| {
                            cx.new(|_| super::tab_view::TabBadge(index, hint.clone()))
                                .into()
                        })
                        .pressable()
                        .flex_shrink_0()
                        .rounded(px(6.))
                        .p(px(7.))
                        .gap(px(3.))
                        .hover(|hover| hover.bg(t::bg3()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.tab_change(window, cx, |space| space.jump(&id, false))
                        }))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(t::fg())
                                .child(note.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(t::fg3())
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(note.folder.clone()),
                        ),
                );
            }
        }
        if !missing.is_empty() {
            let mut broken = missing.into_iter().collect::<Vec<_>>();
            broken.sort();
            panel = panel.child(
                div()
                    .py(px(8.))
                    .text_size(px(12.))
                    .text_color(t::amber())
                    .child(format!("失效链接 · {}", broken.len())),
            );
            for (i, link) in broken.into_iter().enumerate() {
                let key = link.clone();
                panel = panel.child(
                    div()
                        .id(("repair", i))
                        .text_size(px(12.))
                        .text_color(t::fg2())
                        .pressable()
                        .hover(|it| it.text_color(t::amber()))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.tab_ui.repair =
                                (app.tab_ui.repair.as_ref() != Some(&key)).then(|| key.clone());
                            cx.notify();
                        }))
                        .child(format!("修复 · {link}")),
                );
                if self.tab_ui.repair.as_ref() == Some(&link) {
                    let query = self.search_input.read(cx).value().trim().to_lowercase();
                    panel = panel.child(
                        div()
                            .text_size(px(11.))
                            .text_color(t::fg3())
                            .child("在左侧搜索目标，点击下方路径更新本文全部同名链接"),
                    );
                    for (j, dest) in self
                        .notes
                        .iter()
                        .filter(|n| {
                            !n.encrypted
                                && n.id != target.id
                                && n.rel_path.to_lowercase().contains(&query)
                        })
                        .take(8)
                        .enumerate()
                    {
                        let path = dest.rel_path.trim_end_matches(".md").to_owned();
                        let old = link.clone();
                        panel = panel.child(
                            div()
                                .id(("repair-destination", j))
                                .pressable()
                                .text_size(px(12.))
                                .text_color(t::amber())
                                .child(path.clone())
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    app.repair_link(&old, &path, window, cx)
                                })),
                        );
                    }
                }
            }
        }
        panel.into_any_element()
    }
}
