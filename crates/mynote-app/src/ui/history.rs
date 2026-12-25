use super::helpers::Pressable as _;
use super::helpers::action_btn;
use super::*;
use gpui::StatefulInteractiveElement;
use gpui_component::scroll::ScrollableElement as _;
use mynote_core::history::Revision;

pub(super) struct History {
    note: Note,
    versions: Vec<Revision>,
    selected: usize,
    pub(super) list_scroll: ScrollHandle,
    pub(super) diff_scroll: ScrollHandle,
}

impl History {
    pub(super) fn new(note: Note, versions: Vec<Revision>) -> Self {
        Self {
            note,
            versions,
            selected: 0,
            list_scroll: ScrollHandle::new(),
            diff_scroll: ScrollHandle::new(),
        }
    }
}

pub(super) fn changed_region<'body>(
    left: &'body str,
    right: &'body str,
) -> (&'body str, &'body str) {
    let start: usize = left
        .split_inclusive('\n')
        .zip(right.split_inclusive('\n'))
        .take_while(|(old, new)| old == new)
        .map(|(old, _)| old.len())
        .sum();
    let old = &left[start..];
    let new = &right[start..];
    let end: usize = old
        .split_inclusive('\n')
        .rev()
        .zip(new.split_inclusive('\n').rev())
        .take_while(|(a, b)| a == b)
        .map(|(line, _)| line.len())
        .sum();
    (&old[..old.len() - end], &new[..new.len() - end])
}

struct Change {
    old: std::ops::Range<usize>,
    current: std::ops::Range<usize>,
}

fn changes(old: &str, current: &str) -> Vec<Change> {
    let (before, after) = changed_region(old, current);
    if before.is_empty() && after.is_empty() {
        return Vec::new();
    }
    let prefix = before.as_ptr() as usize - old.as_ptr() as usize;
    let original = before.split_inclusive('\n').collect::<Vec<_>>();
    let latest = after.split_inclusive('\n').collect::<Vec<_>>();
    let width = latest.len() + 1;
    let size = (original.len() + 1).saturating_mul(width);
    if size > 300_000 {
        return vec![Change {
            old: prefix..prefix + before.len(),
            current: prefix..prefix + after.len(),
        }];
    }
    let mut lengths = vec![0usize; size];
    for row in (0..original.len()).rev() {
        for col in (0..latest.len()).rev() {
            let pos = row * width + col;
            lengths[pos] = if original[row] == latest[col] {
                1 + lengths[pos + width + 1]
            } else {
                lengths[pos + width].max(lengths[pos + 1])
            };
        }
    }
    let (mut row, mut col, mut left, mut right) = (0, 0, prefix, prefix);
    let mut result = Vec::new();
    while row < original.len() || col < latest.len() {
        if row < original.len() && col < latest.len() && original[row] == latest[col] {
            left += original[row].len();
            right += latest[col].len();
            row += 1;
            col += 1;
            continue;
        }
        let start = (left, right);
        while row < original.len() || col < latest.len() {
            if row < original.len() && col < latest.len() && original[row] == latest[col] {
                break;
            }
            let pos = row * width + col;
            if col == latest.len()
                || (row < original.len() && lengths[pos + width] >= lengths[pos + 1])
            {
                left += original[row].len();
                row += 1;
            } else {
                right += latest[col].len();
                col += 1;
            }
        }
        result.push(Change {
            old: start.0..left,
            current: start.1..right,
        });
    }
    result
}

impl MyNoteApp {
    pub(super) fn open_history(&mut self, cx: &mut Context<Self>) {
        self.flush_save_sync(cx);
        if self.saving || self.is_active_note_locked() || self.is_trash_view() {
            return;
        }
        let Some(note) = self.active_note.clone() else {
            return;
        };
        let root = self.config.vault_path.clone();
        let backend = self.backend.clone();
        let generation = self.note_switch_seq;
        self.open_overlay(ActiveOverlay::History, cx);
        let sequence = self.overlay_seq;
        cx.spawn(async move |weak, cx| {
            let id = note.id.clone();
            let versions = cx
                .background_executor()
                .spawn(async move {
                    let password = backend.unlocked_password(&id);
                    let vault = backend.vault.read().unwrap();
                    anyhow::ensure!(vault.root() == root, "笔记库已切换");
                    vault.revisions(&id, password.as_deref())
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.overlay != ActiveOverlay::History
                    || this.overlay_seq != sequence
                    || this.guard.locked
                {
                    return;
                }
                if this.is_active_note_locked() || this.note_switch_seq != generation {
                    this.close_overlay(cx);
                    return;
                }
                match versions {
                    Ok(versions) => this.history = Some(History::new(note, versions)),
                    Err(_) => {
                        this.close_overlay(cx);
                        this.show_toast("本机历史无法读取，原记录已保留", false, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn restore_revision(
        &mut self,
        copy: bool,
        part: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(history) = &self.history else { return };
        let Some(mut version) = history.versions.get(history.selected).cloned() else {
            return;
        };
        let base = history.note.clone();
        if let Some(index) = part {
            let Some(change) = changes(&version.body, &base.body).into_iter().nth(index) else {
                return;
            };
            let mut body = base.body.clone();
            body.replace_range(change.current, &version.body[change.old]);
            version.body = body;
            version.title.clone_from(&base.title);
        }
        if self.saving
            || self.is_active_note_locked()
            || self
                .active_note
                .as_ref()
                .is_none_or(|note| note.id != base.id)
        {
            self.close_overlay(cx);
            return;
        }
        let password = self.backend.unlocked_password(&base.id);
        let result = (|| -> anyhow::Result<Note> {
            // Exclude sync and editor saves during the read, compare and restore.
            #[allow(clippy::readonly_write_lock)]
            let vault = self.backend.vault.write().unwrap();
            let raw = vault.get_note(&base.id)?;
            anyhow::ensure!(
                raw.id == base.id && raw.encrypted == base.encrypted,
                "笔记已变更"
            );
            let secret = if base.encrypted {
                Some(
                    password
                        .as_deref()
                        .ok_or_else(|| anyhow::anyhow!("笔记已锁定"))?,
                )
            } else {
                None
            };
            if copy {
                return vault.create_with_password(
                    CreateNoteInput {
                        title: Some(format!("{}（历史副本）", version.title)),
                        body: Some(version.body),
                        folder: Some(raw.folder),
                        tags: Some(raw.tags),
                        ..Default::default()
                    },
                    secret,
                );
            }
            let mut input = UpdateNoteInput {
                title: Some(version.title),
                body: Some(version.body),
                ..Default::default()
            };
            if part.is_none()
                && let Some((folder, tags, pinned)) = version.metadata
            {
                input.folder = Some(folder);
                input.tags = Some(tags);
                input.pinned = Some(pinned);
            }
            if let Some(password) = secret {
                anyhow::ensure!(
                    raw.updated == base.updated
                        && raw.title == base.title
                        && mynote_core::decrypt_note_body(&raw.body, password)? == base.body,
                    "原文已变更"
                );
                vault.update_encrypted_checked(&base.id, input, password, Some(&raw))
            } else {
                vault.update_from(&base.id, input, Some(&base), "版本恢复")
            }
        })();
        match result {
            Ok(note) => {
                self.close_overlay(cx);
                self.guard.local_change(&self.config, true);
                self.refresh_vault_data(cx);
                desktop_card::DesktopCardManager::sync_note(&note.id, cx);
                self.select_note(Some(note.id.clone()), window, cx);
                self.workspace.promote();
                if copy && !note.encrypted {
                    self.offer_creation(&note, "已创建历史副本", cx);
                } else if let Some(change) =
                    mynote_core::vault::UndoNote::content(base, &note, "撤销版本恢复")
                {
                    self.offer_note_undo("已恢复该版本", vec![change], cx);
                } else {
                    self.show_toast(
                        if copy {
                            "已创建历史副本"
                        } else {
                            "已恢复该版本"
                        },
                        false,
                        cx,
                    );
                }
            }
            Err(_) => self.show_toast("恢复未完成，请检查原文变化及写入权限", false, cx),
        }
    }

    pub(super) fn history_modal(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let size = super::modals::library_modal_size(window);
        let mut body = v_flex()
            .w(size.width)
            .h(size.height)
            .p(px(16.))
            .gap(px(14.))
            .rounded(px(11.))
            .bg(t::bg2())
            .text_color(t::fg())
            .child(
                super::modals::panel_header()
                    .justify_between()
                    .items_center()
                    .child("本机版本历史")
                    .child(
                        super::modals::panel_close("exit-history")
                            .on_click(cx.listener(|this, _, _, cx| this.close_overlay(cx))),
                    ),
            );
        let Some(history) = &self.history else {
            return body.child("正在读取历史记录…").into_any_element();
        };
        let Some(selected) = history.versions.get(history.selected) else {
            return self
                .empty_library_panel(
                    window,
                    cx,
                    gpui_kit_assets::IconName::Clock,
                    "本机版本历史",
                    "暂无可恢复的版本",
                    "下次编辑并保存这篇笔记时，将保留修改前的内容。",
                )
                .into_any_element();
        };
        let mut versions = v_flex()
            .size_full()
            .pr(px(super::SCROLL_GUTTER))
            .id("versions")
            .track_scroll(&history.list_scroll)
            .overflow_y_scroll()
            .gap(px(5.));
        for (index, entry) in history.versions.iter().enumerate() {
            let time = mynote_core::clock::local_at(entry.time)
                .map(|date| date.strftime("%m-%d %H:%M").to_string())
                .unwrap_or_default();
            versions = versions.child(
                div()
                    .id(("revision", index))
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .p(px(8.))
                    .rounded(px(5.))
                    .pressable()
                    .text_size(px(12.))
                    .when(index == history.selected, |row| {
                        row.bg(t::amber_bg()).text_color(t::amber())
                    })
                    .hover(|hover| hover.bg(t::bg3()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(history) = this.history.as_mut().filter(|h| h.selected != index)
                        {
                            history.selected = index;
                            history.diff_scroll.set_offset(Default::default());
                        }
                        cx.notify();
                    }))
                    .child(format!("{time} · {}", entry.source)),
            );
        }
        let mut diff = v_flex()
            .id(("history-diff", history.selected))
            .size_full()
            .pr(px(super::SCROLL_GUTTER))
            .track_scroll(&history.diff_scroll)
            .overflow_y_scroll()
            .gap(px(10.))
            .text_size(px(13.))
            .child(format!("历史标题 · {}", selected.title))
            .child(format!("当前标题 · {}", history.note.title));
        if let Some((folder, tags, pinned)) = &selected.metadata {
            let describe = |folder: &str, tags: &[String], pinned: bool| {
                format!(
                    "{} · {} · {}",
                    self.folder_names.label(folder),
                    if pinned { "置顶" } else { "未置顶" },
                    tags.join("、")
                )
            };
            diff = diff
                .child(format!("历史属性 · {}", describe(folder, tags, *pinned)))
                .child(format!(
                    "当前属性 · {}",
                    describe(
                        &history.note.folder,
                        &history.note.tags,
                        history.note.pinned
                    )
                ));
        }
        for (index, change) in changes(&selected.body, &history.note.body)
            .into_iter()
            .enumerate()
        {
            diff = diff
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_between()
                        .child(format!("第 {} 处 · 历史内容与当前内容", index + 1))
                        .child(
                            action_btn(("restore-hunk", index), "只恢复此处", false).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.restore_revision(false, Some(index), window, cx)
                                }),
                            ),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .rounded(px(6.))
                        .p(px(10.))
                        .bg(t::teal_bg())
                        .child(selected.body[change.old].to_owned()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .rounded(px(6.))
                        .p(px(10.))
                        .bg(t::amber_bg())
                        .child(history.note.body[change.current].to_owned()),
                );
        }
        diff = diff.child("完整历史正文").child(
            div()
                .flex_shrink_0()
                .p(px(10.))
                .bg(t::bg1())
                .child(selected.body.clone()),
        );
        body = body.child(
            h_flex()
                .flex_1()
                .min_h(px(0.))
                .gap(px(12.))
                .child(
                    div()
                        .relative()
                        .w(px(198.))
                        .flex_shrink_0()
                        .h_full()
                        .child(versions)
                        .vertical_scrollbar(&history.list_scroll),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w(px(0.))
                        .h_full()
                        .child(diff)
                        .vertical_scrollbar(&history.diff_scroll),
                ),
        );
        body.child(
            h_flex()
                .justify_end()
                .gap(px(8.))
                .child(
                    action_btn("restore-version-copy", "另存为新笔记", false).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.restore_revision(true, None, window, cx)
                        }),
                    ),
                )
                .child(
                    action_btn("restore-version", "恢复整个版本", true).on_click(cx.listener(
                        |this, _, window, cx| this.restore_revision(false, None, window, cx),
                    )),
                ),
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn partial_restore_preserves_unrelated_changes() {
        let old = "相同\n第一处\n相同段落\n第二处\n";
        let latest = "相同\n已改\n相同段落\n结尾\n";
        let chunks = super::changes(old, latest);
        assert_eq!(chunks.len(), 2);
        let mut merged = latest.to_owned();
        for change in chunks.into_iter().rev() {
            merged.replace_range(change.current, &old[change.old]);
        }
        assert_eq!(merged, old);
        for (before, after) in [
            ("甲\n尾", "甲\n插入\n尾"),
            ("头\n删\n尾", "头\n尾"),
            ("", "追加"),
            ("删除", ""),
        ] {
            let mut restored = after.to_owned();
            for change in super::changes(before, after).into_iter().rev() {
                restored.replace_range(change.current, &before[change.old]);
            }
            assert_eq!(restored, before);
        }
    }

    #[test]
    fn comparison_strips_only_unchanged_whole_lines() {
        assert_eq!(
            super::changed_region("头\n旧\n尾", "头\n新\n尾"),
            ("旧\n", "新\n")
        );
        assert_eq!(
            super::changed_region("头\n尾", "头\n插入\n尾"),
            ("", "插入\n")
        );
        assert_eq!(super::changed_region("相同", "相同"), ("", ""));
    }
}
