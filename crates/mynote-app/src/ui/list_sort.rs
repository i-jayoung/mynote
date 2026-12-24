//! Per-view presentation order. Never rearrange the catalog or saved todo document.
use super::{MyNoteApp, helpers::Pressable as _, state::ContextMenuKind};
use crate::theme as t;
use gpui::{prelude::*, *};
use gpui_component::{Icon, Sizable as _, h_flex};
use mynote_core::NoteSummary;
use pinyin::ToPinyin;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    hash::{DefaultHasher, Hash, Hasher},
};

pub(super) const SORT_MENU_WIDTH: f32 = 174.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(super) enum ListSort {
    Kind,
    Source,
    Modified,
    Created,
    Title,
    #[default]
    #[serde(other)]
    Default,
}
impl ListSort {
    const OPTIONS: [Self; 6] = [
        Self::Default,
        Self::Kind,
        Self::Source,
        Self::Modified,
        Self::Created,
        Self::Title,
    ];
    fn label(self) -> &'static str {
        match self {
            Self::Default => "默认排序",
            Self::Kind => "类型",
            Self::Source => "来源",
            Self::Modified => "修改日期",
            Self::Created => "创建日期",
            Self::Title => "首字母 A–Z",
        }
    }
}

pub(super) fn daily(folder: &str, title: &str) -> bool {
    folder.starts_with("每日笔记/")
        && title.len() == 10
        && jiff::civil::Date::strptime("%Y-%m-%d", title)
            .is_ok_and(|date| folder == date.strftime("每日笔记/%Y/%m").to_string())
}

pub(super) fn kind(n: &NoteSummary) -> u8 {
    if n.encrypted {
        3
    } else if n.folder == "模板" {
        2
    } else if daily(&n.folder, &n.title) {
        1
    } else {
        0
    }
}
pub(super) fn source(n: &NoteSummary) -> u8 {
    match n.source.as_str() {
        "api" => 1,
        "mcp" => 2,
        _ => 0,
    }
}

pub(super) fn title_key(title: &str) -> (bool, String) {
    let mut key = String::with_capacity(title.len());
    for ch in title.trim().chars() {
        if let Some(py) = ch.to_pinyin() {
            key.push_str(py.plain());
        } else {
            key.extend(ch.to_lowercase());
        }
    }
    (!key.starts_with(|c: char| c.is_ascii_alphabetic()), key)
}

// Cache only the permutation. A note edit, changed filter result or reordered
// visit list invalidates the relevant keys without keeping any plaintext here.
#[derive(Default)]
pub(super) struct OrderCache {
    fingerprint: u64,
    indices: Vec<usize>,
}
impl OrderCache {
    pub fn ordered<'a>(
        &mut self,
        rows: Vec<&'a NoteSummary>,
        sort: ListSort,
    ) -> Vec<&'a NoteSummary> {
        let mut hash = DefaultHasher::new();
        sort.hash(&mut hash);
        for n in &rows {
            n.id.hash(&mut hash);
            match sort {
                ListSort::Kind => (&n.title, &n.folder, n.encrypted).hash(&mut hash),
                ListSort::Source => n.source.hash(&mut hash),
                ListSort::Modified => n.updated.hash(&mut hash),
                ListSort::Created => n.created.hash(&mut hash),
                ListSort::Title => n.title.hash(&mut hash),
                ListSort::Default => return rows,
            }
        }
        let fingerprint = hash.finish();
        if self.fingerprint != fingerprint || self.indices.len() != rows.len() {
            self.indices.clear();
            self.indices.extend(0..rows.len());
            match sort {
                ListSort::Kind => self.indices.sort_by_cached_key(|&i| kind(rows[i])),
                ListSort::Source => self.indices.sort_by_key(|&i| source(rows[i])),
                ListSort::Modified => self.indices.sort_by_key(|&i| Reverse(rows[i].updated)),
                ListSort::Created => self.indices.sort_by_key(|&i| Reverse(rows[i].created)),
                ListSort::Title => self
                    .indices
                    .sort_by_cached_key(|&i| title_key(&rows[i].title)),
                ListSort::Default => return rows,
            }
            self.fingerprint = fingerprint;
        }
        self.indices.iter().map(|&i| rows[i]).collect()
    }
}

impl MyNoteApp {
    pub(super) fn list_sort(&self) -> ListSort {
        self.workspace
            .list_sorts
            .get(&self.view)
            .copied()
            .unwrap_or_default()
    }
    fn choose_sort(&mut self, sort: ListSort, cx: &mut Context<Self>) {
        self.close_context_menu(cx);
        let before = self.list_sort();
        if before == sort {
            return;
        }
        let view = self.view.clone();
        self.set_list_sort(&view, sort, cx);
        self.offer_undo(
            "已更改列表排序",
            "撤销排序",
            cx,
            move |a, _, c| {
                if a.workspace
                    .list_sorts
                    .get(&view)
                    .copied()
                    .unwrap_or_default()
                    != sort
                {
                    a.undo_changed(c);
                    return;
                }
                a.set_list_sort(&view, before, c);
                a.show_toast("已恢复列表排序", false, c);
            },
        );
    }
    fn set_list_sort(&mut self, view: &str, sort: ListSort, cx: &mut Context<Self>) {
        if sort == ListSort::Default {
            self.workspace.list_sorts.remove(view);
        } else {
            self.workspace.list_sorts.insert(view.to_owned(), sort);
        }
        self.checkpoint_workspace(true, cx);
        if self.view != view {
            return;
        }
        self.prev_selected_idx = None;
        self.view_switch_seq = self.view_switch_seq.wrapping_add(1);
        if self.view == "tasks" {
            self.reset_task_order();
        } else {
            self.note_list_follow.reset_order(self.view_switch_seq);
        }
        cx.notify();
    }
    pub(super) fn sort_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let sort = self.list_sort();
        let active = sort != ListSort::Default
            || matches!(
                self.context_menu.as_ref().map(|m| &m.kind),
                Some(ContextMenuKind::ListSort)
            );
        let hint = format!("排序 · {}", sort.label());
        div()
            .id("list-sort")
            .track_scroll(&self.note_list_follow.sort_anchor)
            .size(px(super::helpers::FIELD_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(9.))
            .border_1()
            .border_color(if active {
                t::amber().opacity(0.45)
            } else {
                t::line2()
            })
            .bg(if active { t::amber_bg() } else { t::bg0() })
            .text_color(if active { t::amber() } else { t::fg2() })
            .hover(|s| s.border_color(t::amber()).text_color(t::amber()))
            .pressable()
            .tooltip(move |_, cx| {
                cx.new(|_| super::tab_view::TabBadge(0, hint.clone()))
                    .into()
            })
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                let b = this.note_list_follow.sort_anchor.bounds();
                this.open_context_menu(
                    ContextMenuKind::ListSort,
                    point(
                        b.origin.x + b.size.width - px(SORT_MENU_WIDTH),
                        b.origin.y + b.size.height + px(4.),
                    ),
                    cx,
                )
            }))
            .child(Icon::new(gpui_kit_assets::IconName::ArrowUpDown).small())
    }
    pub(super) fn sort_menu_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        ListSort::OPTIONS
            .into_iter()
            .enumerate()
            .map(|(i, sort)| {
                let selected = sort == self.list_sort();
                let hint = match sort {
                    ListSort::Default if self.view == "archive" => "最新在前",
                    ListSort::Modified | ListSort::Created => "最新在前",
                    ListSort::Title => "拼音",
                    _ => "",
                };
                h_flex()
                    .id(("sort-option", i))
                    .h(px(30.))
                    .items_center()
                    .gap(px(7.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .text_size(px(12.5))
                    .when(selected, |s| {
                        s.bg(t::list_selected()).text_color(t::list_selected_text())
                    })
                    .list_feedback(selected)
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_sort(sort, cx)))
                    .child(div().w(px(13.)).text_color(t::amber()).child(if selected {
                        "✓"
                    } else {
                        ""
                    }))
                    .child(div().flex_1().child(
                        if sort == ListSort::Default && self.view == "archive" {
                            "归档时间"
                        } else {
                            sort.label()
                        },
                    ))
                    .child(div().text_color(t::fg2()).text_size(px(10.5)).child(hint))
                    .into_any_element()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{ListSort, NoteSummary, OrderCache, title_key};
    fn note(
        id: &str,
        name: &str,
        kind: &str,
        folder: &str,
        created: i64,
        updated: i64,
    ) -> NoteSummary {
        NoteSummary {
            id: id.into(),
            title: name.into(),
            source: kind.into(),
            folder: folder.into(),
            created,
            updated,
            pinned: false,
            encrypted: false,
            archived_at: None,
            ignore_tasks: false,
            word_count: 0,
            snippet: String::new(),
            tags: vec![],
            file_path: String::new(),
            rel_path: String::new(),
        }
    }
    #[test]
    fn stable_per_view_sorting_and_cache_invalidation() {
        let mut rows = [
            note("a", "2026-12-15", "user", "每日笔记/2026/12", 1, 7),
            note("b", "总结", "mcp", "模板", 4, 3),
            note("c", "安静", "api", "收件箱", 3, 4),
            note("d", "Beta", "user", "工作", 2, 4),
        ];
        let mut cache = OrderCache::default();
        let mut order = |data: &[NoteSummary], sort| {
            cache
                .ordered(data.iter().collect(), sort)
                .iter()
                .map(|n| n.id.as_str())
                .collect::<String>()
        };
        assert_eq!(order(&rows, ListSort::Default), "abcd");
        assert_eq!(order(&rows, ListSort::Kind), "cdab");
        assert_eq!(order(&rows, ListSort::Source), "adcb");
        assert_eq!(order(&rows, ListSort::Modified), "acdb");
        assert_eq!(order(&rows, ListSort::Created), "bcda");
        assert_eq!(order(&rows, ListSort::Title), "cdba");
        rows[1].title = "AAA".to_owned();
        assert_eq!(order(&rows, ListSort::Title), "bcda");
        assert_eq!(order(&rows[1..], ListSort::Title), "bcd");
        assert_eq!(title_key(" Apple "), title_key("apple"));
    }
    #[test]
    fn workspace_defaults_and_sort_round_trip() {
        use super::super::workspace::Workspace;
        let mut w: Workspace = serde_json::from_str("{}").unwrap();
        assert!(w.list_sorts.is_empty());
        w.list_sorts.insert("tasks".into(), ListSort::Title);
        w.list_sorts.insert("recent".into(), ListSort::Modified);
        let read: Workspace = serde_json::from_slice(&serde_json::to_vec(&w).unwrap()).unwrap();
        assert_eq!(w.list_sorts, read.list_sorts);
    }
}
