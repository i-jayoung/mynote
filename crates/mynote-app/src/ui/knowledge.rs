use super::helpers::Pressable as _;
use super::*;
use chrono::Local;
use gpui::{AnyElement, StatefulInteractiveElement};
use gpui_component::Icon;
use gpui_component::scroll::ScrollableElement as _;
use gpui_kit_assets::IconName as Symbol;
use mynote_core::knowledge::{TaskLine, template};
use std::time::Instant;

pub(super) struct Dock {
    pub width: f32,
    pub content_width: f32,
    pub relations: bool,
    pub stack: bool,
}

fn dock_layout(available: f32, split: bool, height: f32, outline: bool, progress: f32) -> Dock {
    let available = available.max(0.);
    let limit = (available * 0.45).min((available - 220.).max(available * 0.38));
    let content_width = (available * 0.32).clamp(213., 310.).min(limit).floor();
    let base = if outline { 224_f32.min(limit) } else { 0. };
    let width = (base + (content_width - base) * progress).round();
    Dock {
        width,
        content_width,
        relations: progress > 0.,
        stack: split
            && height >= 690.
            && available - (if progress > 0. { content_width } else { base }) < 460.,
    }
}

#[derive(Default)]
pub(super) struct Relations {
    target: String,
    links: Vec<usize>,
    duplicates: Vec<usize>,
    references: Vec<usize>,
    related: Vec<usize>,
    missing: Vec<(String, bool)>,
}

impl Relations {
    fn build(notes: &[NoteSummary], search: &search::Index, target: &NoteSummary) -> Self {
        use mynote_core::knowledge::LinkMap;
        let map = LinkMap::new(notes);
        let mut result = Self {
            target: target.id.clone(),
            ..Default::default()
        };
        let mut outgoing = HashSet::new();
        if let Some(doc) = search.knowledge.get(&target.id) {
            for key in &doc.links {
                if let Some(id) = map.resolve(key) {
                    outgoing.insert(id);
                } else {
                    result.missing.push((key.clone(), map.ambiguous(key)));
                }
            }
        }
        result.missing.sort();
        let mut related = Vec::new();
        for (i, n) in notes.iter().enumerate() {
            if n.id == target.id || n.encrypted {
                continue;
            }
            let incoming = search
                .knowledge
                .get(&n.id)
                .is_some_and(|doc| map.references(doc, &target.id));
            let linked = outgoing.contains(n.id.as_str());
            if linked {
                result.links.push(i);
            }
            if incoming {
                result.references.push(i);
            }
            if search.same_body(&target.id, &n.id) {
                result.duplicates.push(i);
                continue;
            }
            if linked || incoming {
                continue;
            }
            let tags = n
                .tags
                .iter()
                .filter(|tag| target.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)))
                .count();
            let score =
                tags * 2 + usize::from(!target.folder.is_empty() && n.folder == target.folder);
            if score > 0 {
                related.push((score, i));
            }
        }
        related.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        result.related = related.into_iter().take(8).map(|(_, i)| i).collect();
        result
    }
}

pub(super) fn wiki_path(note: &NoteSummary) -> String {
    let path = note.rel_path.replace('\\', "/");
    let path = path.strip_suffix(".md").unwrap_or(&path);
    if path.contains('/') {
        path.into()
    } else {
        format!("./{path}")
    }
}

pub(super) fn format_wiki_link(path: &str, selected: Option<&str>) -> String {
    let alias = selected
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains(['\n', '\r', '[', ']', '|']) && *s != path);
    match alias {
        Some(text) => format!("[[{path}|{text}]]"),
        None => format!("[[{path}]]"),
    }
}

impl MyNoteApp {
    pub(super) fn show_knowledge(&self) -> bool {
        !self.focus_mode
            && !self.is_trash_view()
            && self
                .active_note
                .as_ref()
                .is_some_and(|note| !note.encrypted)
    }

    fn relation_progress(&self, now: Instant) -> f32 {
        let target = if self.tab_ui.knowledge { 1. } else { 0. };
        let Some((start, from)) = self.tab_ui.knowledge_motion else {
            return target;
        };
        let elapsed = now.saturating_duration_since(start).as_secs_f32();
        let fraction = (elapsed / 0.18).min(1.);
        if fraction >= 1. {
            target
        } else {
            from + (target - from) * ease_out_cubic(fraction)
        }
    }

    pub(super) fn relation_dock(&mut self, window: &Window, cx: &App) -> Dock {
        let size = window.viewport_size();
        let sidebar = if self.focus_mode {
            0.
        } else {
            self.widths().iter().sum::<f32>() + 4.
        };
        let progress = if self.show_knowledge() {
            if cx.reduce_motion() {
                self.tab_ui.knowledge_motion = None;
            }
            let value = self.relation_progress(cx.background_executor().now());
            if value == if self.tab_ui.knowledge { 1. } else { 0. } {
                self.tab_ui.knowledge_motion = None;
            } else {
                window.request_animation_frame();
            }
            value
        } else {
            0.
        };
        dock_layout(
            f32::from(size.width) - sidebar,
            self.mode == EditorMode::Split,
            size.height.into(),
            self.outline_enabled(),
            progress,
        )
    }

    pub(super) fn toggle_knowledge(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let from = self.relation_progress(now);
        self.tab_ui.knowledge_motion = (!cx.reduce_motion()).then_some((now, from));
        self.tab_ui.knowledge = !self.tab_ui.knowledge;
        if self.tab_ui.knowledge {
            self.tab_ui.repair = None;
            self.tab_ui.knowledge_scroll.set_offset(Default::default());
        }
        cx.notify();
    }
    pub(super) fn open_link_note_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_note.is_none() || self.is_trash_view() || self.is_active_note_locked() {
            return;
        }
        self.link_picker_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        self.open_overlay(ActiveOverlay::LinkNote, cx);
    }

    pub(super) fn linkable_notes(&self, q: &str) -> Vec<NoteSummary> {
        let query = q.trim().to_lowercase();
        let active_id = self.active_note.as_ref().map(|n| n.id.as_str());
        let mut matches = self
            .notes
            .iter()
            .filter(|note| {
                !note.encrypted
                    && active_id != Some(note.id.as_str())
                    && (query.is_empty()
                        || self.search.matches(&note.id, &query)
                        || note.rel_path.to_lowercase().contains(&query))
            })
            .collect::<Vec<_>>();
        if !query.is_empty() {
            matches.sort_by_cached_key(|note| {
                let title = note.title.to_lowercase();
                (
                    title != query,
                    !title.contains(&query),
                    !note.rel_path.to_lowercase().contains(&query),
                )
            });
        }
        matches.into_iter().take(80).cloned().collect()
    }

    pub(super) fn linked_note_ids(&self) -> HashSet<String> {
        let Some(active) = self.active_note.as_ref() else {
            return HashSet::new();
        };
        let Some(doc) = self.search.knowledge.get(&active.id) else {
            return HashSet::new();
        };
        let map = mynote_core::knowledge::LinkMap::new(&self.notes);
        doc.links
            .iter()
            .filter_map(|key| map.resolve(key).map(str::to_string))
            .collect()
    }

    pub(super) fn insert_internal_note_link(
        &mut self,
        target: &NoteSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_note.is_none() || self.is_trash_view() || self.is_active_note_locked() {
            return;
        }
        if self.mode == EditorMode::Preview {
            self.set_editor_mode(EditorMode::Edit, window, cx);
        } else {
            self.ensure_body_input_synced(window, cx);
        }
        let path = wiki_path(target);
        let selected = {
            let input = self.body_input.read(cx);
            let range = input.selected_range();
            if !range.is_empty()
                && range.end <= input.text().len()
                && input.text().is_char_boundary(range.start)
                && input.text().is_char_boundary(range.end)
            {
                Some(input.text().slice(range).to_string())
            } else {
                None
            }
        };
        let snippet = format_wiki_link(&path, selected.as_deref());
        self.body_input.update(cx, |s, cx| {
            s.replace(snippet, window, cx);
            s.focus(window, cx);
        });
        self.on_editor_keystroke(false, true, cx);
        self.pull_editor_draft_into_active(cx);
        if let Some(ref note) = self.active_note {
            self.search.update(note);
        }
        self.sync_preview_and_stats(false, cx);
        let title = if target.title.trim().is_empty() {
            "无标题"
        } else {
            target.title.as_str()
        };
        self.show_toast(format!("已关联「{title}」"), false, cx);
    }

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
            .id("wiki-suggestions")
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .occlude()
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
                    && (note.rel_path.to_lowercase().contains(&lower)
                        || note.title.to_lowercase().contains(&lower))
            })
            .take(5)
            .enumerate()
        {
            let path = wiki_path(note);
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
        .with_animation(
            "wiki-appear",
            Animation::new(Duration::from_millis(115)).with_easing(ease_out_cubic),
            |row, p| row.opacity(p),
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
                if self.catalog_job.is_some() {
                    self.catalog_edits.insert(updated.id.clone());
                }
                self.search.update(&updated);
                if let Some(entry) = self.notes.iter_mut().find(|note| note.id == id) {
                    *entry = NoteSummary::from(&updated);
                }
                if self.active_note.as_ref().is_some_and(|note| note.id == id) {
                    self.passive_select(Some(id.to_owned()), window, cx);
                }
                desktop_card::DesktopCardManager::sync_note(id, cx);
                self.show_toast(
                    if task.checked {
                        "已重新打开待办"
                    } else {
                        "已完成待办"
                    },
                    false,
                    cx,
                );
            }
            Err(_) => {
                self.refresh_vault_data(cx);
                self.show_toast("任务已变更或写入失败，请核对原文", false, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn task_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        const ROW: f32 = 62.;
        let scroll = &self.tab_ui.task_scroll;
        let height = f32::from(scroll.bounds().size.height);
        let top = -f32::from(scroll.offset().y);
        self.tab_ui.task_viewport = (top, height);
        let mut matches = Vec::new();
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
                matches.push((note, task));
            }
        }
        let len = matches.len();
        let top = top.min((len as f32 * ROW - height).max(0.));
        let start = ((top / ROW).floor() as usize).saturating_sub(3).min(len);
        let end = (start + (height / ROW).ceil() as usize + 8).min(len);
        let mut rows = Vec::new();
        for (index, (note, task)) in matches.into_iter().enumerate().take(end).skip(start) {
            let id = note.id.clone();
            let toggle_id = id.clone();
            let toggle = task.clone();
            let offset = task.offset;
            let checked = task.checked;
            let hint = task.text.clone();
            rows.push(
                h_flex()
                    .id(SharedString::from(format!("task-{}-{offset}", note.id)))
                    .h(px(ROW))
                    .overflow_hidden()
                    .tooltip(move |_, cx| {
                        cx.new(|_| super::tab_view::TabBadge(index, hint.clone()))
                            .into()
                    })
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
                            .flex_shrink_0()
                            .pressable()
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
                            .child(if checked { "✓" } else { "" })
                            .with_spring(
                                "task-status",
                                gpui::SpringAnimation::new(gpui::SpringConfig::new(970., 60., 1.))
                                    .to(px(if checked { 1. } else { 0. }))
                                    .with_epsilon(0.01),
                                |item, p| item.bg(t::amber().opacity(f32::from(p) * 0.16)),
                            ),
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
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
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
        v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .child(
                h_flex()
                    .px(px(10.))
                    .flex_shrink_0()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(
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
                                        this.tab_ui.task_scroll.set_offset(Default::default());
                                        cx.notify();
                                    },
                                ))
                            }),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .child(
                        v_flex()
                            .id("tasks-list")
                            .size_full()
                            .px(px(10.))
                            .track_scroll(&self.tab_ui.task_scroll)
                            .overflow_y_scroll()
                            .pt(px(8.))
                            .when(start > 0, |list| {
                                list.child(div().h(px(start as f32 * ROW)).flex_shrink_0())
                            })
                            .when(len == 0, |list| {
                                list.child(
                                    div()
                                        .p(px(14.))
                                        .text_color(t::fg3())
                                        .text_size(px(12.))
                                        .child("没有匹配的任务"),
                                )
                            })
                            .children(rows)
                            .when(end < len, |list| {
                                list.child(div().h(px((len - end) as f32 * ROW)).flex_shrink_0())
                            })
                            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                            .with_animation(
                                ("task-filter-enter", self.tab_ui.task_filter),
                                Animation::new(Duration::from_millis(130))
                                    .with_easing(ease_out_cubic),
                                |list, p| list.opacity(0.60 + p * 0.40),
                            ),
                    )
                    .vertical_scrollbar(&self.tab_ui.task_scroll),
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
        self.flush_save_sync(cx);
        if !self.saving {
            self.show_toast("已更新本文中的链接", false, cx);
        }
    }

    pub(super) fn knowledge_panel(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let Some(target) = self
            .active_note
            .as_ref()
            .and_then(|note| self.notes.iter().find(|item| item.id == note.id))
        else {
            return div().into_any_element();
        };
        // Rebuild only on note/index changes, never for each animation frame.
        let mut cache = self.search.relations.borrow_mut();
        if cache.as_ref().is_none_or(|r| r.target != target.id) {
            *cache = Some(Relations::build(&self.notes, &self.search, target));
        }
        let data = cache.as_ref().unwrap();
        let mut panel = v_flex()
            .id("knowledge-panel")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.tab_ui.knowledge_scroll)
            .pl(px(8.))
            .pr(px(13.))
            .py(px(8.))
            .gap(px(3.));
        if self.catalog_job.is_some() {
            panel = panel.child(
                div()
                    .text_size(px(12.))
                    .text_color(t::fg3())
                    .child("正在整理链接…"),
            );
        }
        let sections = [
            ("文内链接", Symbol::ArrowUpRight, &data.links),
            ("反向链接", Symbol::ArrowDownLeft, &data.references),
            ("相关笔记", Symbol::Network, &data.related),
            ("重复正文", Symbol::Files, &data.duplicates),
        ];
        if self.catalog_job.is_none()
            && data.missing.is_empty()
            && sections.iter().all(|(_, _, items)| items.is_empty())
        {
            panel = panel.child(
                v_flex()
                    .px(px(10.))
                    .py(px(24.))
                    .gap(px(9.))
                    .text_size(px(12.))
                    .text_color(t::fg3())
                    .child(Icon::new(Symbol::Link).size(px(20.)).text_color(t::amber()))
                    .child(div().text_color(t::fg()).child("还没有关联笔记"))
                    .child("在正文输入 [[，选择一篇笔记建立链接。"),
            );
        }
        let mut groups = Vec::new();
        for (section, icon, items) in sections {
            if items.is_empty() {
                continue;
            }
            groups.push(
                self.relation_header(section, icon, items.len(), cx)
                    .into_any_element(),
            );
            if self.tab_ui.collapsed_relations.contains(section) {
                continue;
            }
            let mut group = v_flex().flex_shrink_0().w_full().gap(px(2.));
            for (index, &position) in items.iter().enumerate() {
                let Some(note) = self.notes.get(position) else {
                    continue;
                };
                let id = note.id.clone();
                let hint = if note.snippet.is_empty() {
                    note.rel_path.clone()
                } else {
                    format!("{}\n{}", note.rel_path, note.snippet)
                };
                let middle_id = id.clone();
                group = group.child(
                    v_flex()
                        .id((section, index))
                        .tooltip(move |_, cx| {
                            cx.new(|_| super::tab_view::TabBadge(index, hint.clone()))
                                .into()
                        })
                        .pressable()
                        .flex_shrink_0()
                        .rounded(px(6.))
                        .px(px(10.))
                        .py(px(6.))
                        .overflow_hidden()
                        .gap(px(3.))
                        .hover(|hover| hover.bg(t::bg3()))
                        .on_mouse_down(
                            gpui::MouseButton::Middle,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.tab_change(window, cx, |space| space.jump(&middle_id, true));
                                if this.active_note.as_ref().map(|n| n.id.as_str())
                                    == Some(middle_id.as_str())
                                {
                                    this.ensure_note_visible_in_list(&middle_id, window, cx);
                                }
                            }),
                        )
                        .on_click(
                            cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                                let modifiers = event.modifiers();
                                let keep = if cfg!(target_os = "macos") {
                                    modifiers.platform
                                } else {
                                    modifiers.control
                                };
                                this.tab_change(window, cx, |space| space.jump(&id, keep));
                                if this.active_note.as_ref().map(|n| n.id.as_str())
                                    == Some(id.as_str())
                                {
                                    this.ensure_note_visible_in_list(&id, window, cx);
                                }
                            }),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(t::fg())
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(if note.title.is_empty() {
                                    "无标题".into()
                                } else {
                                    note.title.clone()
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(t::fg3())
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(if note.folder.is_empty() {
                                    "根目录".into()
                                } else {
                                    note.folder.clone()
                                }),
                        ),
                );
            }
            let animation: SharedString =
                format!("relation-rows-{section}-{}", self.note_switch_seq).into();
            groups.push(
                group
                    .with_animation(
                        animation,
                        Animation::new(Duration::from_millis(140)).with_easing(ease_out_cubic),
                        |rows, progress| {
                            rows.opacity(progress)
                                .relative()
                                .top(px((1. - progress) * 4.))
                        },
                    )
                    .into_any_element(),
            );
        }
        let repairing = self
            .tab_ui
            .repair
            .as_ref()
            .filter(|key| data.missing.iter().any(|(link, _)| link == *key));
        if repairing.is_none() {
            panel = panel.children(groups.drain(..));
        }
        if !data.missing.is_empty() {
            panel = panel.child(self.relation_header(
                "待修复链接",
                Symbol::Unlink,
                data.missing.len(),
                cx,
            ));
        }
        if !self.tab_ui.collapsed_relations.contains("待修复链接") {
            let broken = &data.missing;
            let selected = broken
                .iter()
                .enumerate()
                .filter(|(_, (link, _))| repairing == Some(link));
            let others = broken
                .iter()
                .enumerate()
                .filter(|(_, (link, _))| repairing != Some(link));
            for (i, (link, ambiguous)) in selected.chain(others) {
                let key = link.clone();
                panel = panel.child(
                    div()
                        .id(("repair", i))
                        .flex_shrink_0()
                        .p(px(7.))
                        .rounded(px(6.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(12.))
                        .text_color(t::fg2())
                        .pressable()
                        .hover(|it| it.text_color(t::amber()))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.tab_ui.repair =
                                (app.tab_ui.repair.as_ref() != Some(&key)).then(|| key.clone());
                            app.tab_ui.knowledge_scroll.set_offset(Default::default());
                            cx.notify();
                        }))
                        .child(format!(
                            "{} · {link}",
                            if *ambiguous {
                                "选择同名笔记"
                            } else {
                                "修复"
                            }
                        )),
                );
                if self.tab_ui.repair.as_ref() == Some(link) {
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
                                && (n.rel_path.to_lowercase().contains(&query)
                                    || n.title.to_lowercase().contains(&query))
                        })
                        .take(8)
                        .enumerate()
                    {
                        let path = wiki_path(dest);
                        let old = link.clone();
                        panel = panel.child(
                            div()
                                .id(("repair-destination", i * 8 + j))
                                .flex_shrink_0()
                                .p(px(6.))
                                .rounded(px(6.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .hover(|row| row.bg(t::bg3()))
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
        panel = panel.children(groups);
        v_flex()
            .id("relations-drawer")
            .flex_shrink_0()
            .h_full()
            .w(px(width))
            .overflow_hidden()
            .bg(t::bg1())
            .border_l_1()
            .border_color(t::line())
            .child(
                h_flex()
                    .h(px(42.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .gap(px(7.))
                    .border_b_1()
                    .border_color(t::line())
                    .text_size(px(13.))
                    .text_color(t::fg())
                    .child(Icon::new(Symbol::Link).size(px(15.)).text_color(t::amber()))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("关联笔记"),
                    )
                    .child(
                        div()
                            .id("close-relations")
                            .flex_shrink_0()
                            .size(px(24.))
                            .rounded(px(5.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|h| h.bg(t::bg3()))
                            .pressable()
                            .on_click(cx.listener(|app, _, _, cx| app.toggle_knowledge(cx)))
                            .child(
                                gpui_component::Icon::new(gpui_kit_assets::IconName::X)
                                    .size(px(14.)),
                            ),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .child(panel)
                    .vertical_scrollbar(&self.tab_ui.knowledge_scroll),
            )
            .with_animation(
                "relations-enter",
                Animation::new(Duration::from_millis(155)).with_easing(ease_out_cubic),
                |panel, progress| panel.opacity(progress),
            )
            .into_any_element()
    }

    fn relation_header(
        &self,
        section: &'static str,
        icon: Symbol,
        count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let collapsed = self.tab_ui.collapsed_relations.contains(section);
        h_flex()
            .id(section)
            .pressable()
            .flex_shrink_0()
            .h(px(32.))
            .rounded(px(6.))
            .px(px(7.))
            .gap(px(6.))
            .text_size(px(12.))
            .text_color(t::fg2())
            .hover(|row| row.bg(t::bg3()).text_color(t::fg()))
            .child(Icon::new(icon).size(px(14.)).text_color(t::amber()))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(section),
            )
            .child(
                div()
                    .px(px(6.))
                    .rounded_full()
                    .bg(t::bg3())
                    .text_size(px(11.))
                    .child(count.to_string()),
            )
            .child(
                Icon::new(if collapsed {
                    Symbol::ChevronRight
                } else {
                    Symbol::ChevronDown
                })
                .size(px(13.)),
            )
            .on_click(cx.listener(move |app, _, _, cx| {
                if !app.tab_ui.collapsed_relations.remove(section) {
                    app.tab_ui.collapsed_relations.insert(section);
                }
                cx.notify();
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_reserves_body_space_and_replaces_outline() {
        for available in [320., 460., 640., 700., 960., 1500.] {
            let mut previous = 0.;
            for step in 0..=20 {
                let dock = dock_layout(available, false, 800., false, step as f32 / 20.);
                assert!(dock.width >= previous && dock.width <= available * 0.46);
                previous = dock.width;
            }
            assert!(previous > 0.);
            let both = dock_layout(available, true, 800., true, 1.);
            assert_eq!(both.width, previous);
            assert_eq!(both.stack, available - previous < 460.);
        }
    }

    #[test]
    fn relations_are_directional_and_invalidated_on_edit() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let vault = mynote_core::Vault::open(dir.path().into())?;
        let mut index = search::Index::default();
        let mut notes = Vec::new();
        for (title, body) in [
            ("项目", "[[计划]] [[已移除]]"),
            ("计划", "[[项目#说明|查看]]"),
            ("重复", "[[计划]] [[已移除]]"),
            ("附件", "[[项目]]"),
        ] {
            let note = vault.create_note(CreateNoteInput {
                title: Some(title.into()),
                body: Some(body.into()),
                ..Default::default()
            })?;
            index.update(&note);
            notes.push(NoteSummary::from(&note));
        }
        let data = Relations::build(&notes, &index, &notes[0]);
        assert_eq!(data.links, [1]);
        assert_eq!(data.references, [1, 3]);
        assert_eq!(data.duplicates, [2]);
        assert_eq!(data.missing, [("已移除".to_string(), false)]);
        *index.relations.get_mut() = Some(data);
        let mut changed = vault.get_note(&notes[1].id)?;
        changed.body.clear();
        index.update(&changed);
        assert!(index.relations.borrow().is_none());
        let updated = Relations::build(&notes, &index, &notes[0]);
        assert_eq!(updated.references, [3]);
        assert_eq!(updated.links, [1]);
        Ok(())
    }

    #[test]
    fn format_wiki_link_supports_plain_and_selected_alias() {
        assert_eq!(format_wiki_link("工作/计划", None), "[[工作/计划]]");
        assert_eq!(format_wiki_link("工作/计划", Some("   ")), "[[工作/计划]]");
        assert_eq!(
            format_wiki_link("工作/计划", Some("项目排期")),
            "[[工作/计划|项目排期]]"
        );
        assert_eq!(
            format_wiki_link("工作/计划", Some("工作/计划")),
            "[[工作/计划]]"
        );
        assert_eq!(
            format_wiki_link("工作/计划", Some("多行\n选区")),
            "[[工作/计划]]"
        );
    }
}
