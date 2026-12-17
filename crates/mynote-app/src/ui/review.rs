use super::helpers::action_btn;
use super::*;
use gpui::StatefulInteractiveElement;
use gpui_component::scroll::ScrollableElement as _;
use mynote_core::review::Proposal;

pub(super) struct Review {
    id: String,
    caption: String,
    index: usize,
    count: usize,
    preview: Option<(Note, Note)>,
}

impl Review {
    pub(super) fn references(&self, id: &str) -> bool {
        self.preview
            .as_ref()
            .is_some_and(|(before, after)| before.id == id || after.id == id)
    }
}

fn describe(note: &Note, names: super::folder_names::FolderNames) -> String {
    format!(
        "{} / {}   ·   {}   ·   {}",
        names.label(&note.folder),
        note.title,
        if note.pinned { "置顶" } else { "未置顶" },
        if note.tags.is_empty() {
            "无标签".into()
        } else {
            format!("#{}", note.tags.join(" #"))
        }
    )
}

impl MyNoteApp {
    pub(super) fn open_reviews(&mut self, index: usize, cx: &mut Context<Self>) {
        self.flush_save_sync(cx);
        if self.saving || self.guard.locked {
            return;
        }
        let result = (|| -> anyhow::Result<Option<Review>> {
            let vault = self.backend.vault.read().unwrap();
            let pending = vault.pending_reviews()?;
            let count = pending.len();
            let index = index.min(count.saturating_sub(1));
            let Some(item): Option<&Proposal> = pending.get(index) else {
                return Ok(None);
            };
            let time = chrono::DateTime::from_timestamp_millis(item.time)
                .map(|time| {
                    time.with_timezone(&chrono::Local)
                        .format("%m-%d %H:%M")
                        .to_string()
                })
                .unwrap_or_default();
            Ok(Some(Review {
                id: item.id.clone(),
                index,
                count,
                preview: vault.preview_review(item).ok(),
                caption: format!(
                    "{} / {}   ·   {}   ·   {}",
                    index + 1,
                    count,
                    item.source,
                    time
                ),
            }))
        })();
        match result {
            Ok(review) => {
                self.review = review;
                self.open_overlay(ActiveOverlay::Reviews, cx);
            }
            Err(_) => self.show_toast("无法读取本机审阅记录", false, cx),
        }
    }

    fn decide_review(&mut self, approve: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.guard.locked || self.overlay != ActiveOverlay::Reviews {
            return;
        }
        let Some(review) = &self.review else { return };
        let index = review.index;
        let id = review.id.clone();
        if approve {
            self.flush_save_sync(cx);
            if self.saving || !self.flush_desktop_cards(cx) {
                return;
            }
        }
        let result = self
            .backend
            .vault
            .write()
            .unwrap()
            .resolve_review(&id, approve);
        match result {
            Ok(Some(note)) => {
                self.guard.local_change(&self.config, true);
                self.refresh_vault_data(cx);
                desktop_card::DesktopCardManager::sync_note(&note.id, cx);
                if self
                    .active_note
                    .as_ref()
                    .is_some_and(|active| active.id == note.id)
                {
                    self.passive_select(Some(note.id), window, cx);
                }
                self.show_toast("已批准并保存修改", false, cx);
            }
            Ok(None) => self.show_toast("已拒绝提案", false, cx),
            Err(_) => self.show_toast("未能确认修改，请核对原文与提案状态", false, cx),
        }
        self.open_reviews(index, cx);
    }

    pub(super) fn review_modal(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(review) = &self.review else {
            return self
                .empty_library_panel(
                    window,
                    cx,
                    gpui_kit_assets::IconName::ClipboardCheck,
                    "AI 与 API 修改审阅",
                    "暂无待审提案",
                    "需要你确认的修改会出现在这里。",
                )
                .into_any_element();
        };
        let size = window.viewport_size();
        let mut panel = v_flex()
            .w(px(780.).min(size.width - px(40.)))
            .h(px(520.).min(size.height - px(70.)))
            .p(px(18.))
            .gap(px(16.))
            .rounded(px(11.))
            .bg(t::bg2())
            .text_color(t::fg())
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child("AI 与 API 修改审阅")
                    .child(
                        action_btn("exit-reviews", "关闭", false)
                            .on_click(cx.listener(|this, _, _, cx| this.close_overlay(cx))),
                    ),
            );
        let index = review.index;
        panel = panel.child(
            h_flex()
                .items_center()
                .gap(px(12.))
                .text_size(px(13.))
                .child(review.caption.clone())
                .when(index > 0, |row| {
                    row.child(action_btn("prev-proposal", "上一条", false).on_click(
                        cx.listener(move |this, _, _, cx| this.open_reviews(index - 1, cx)),
                    ))
                })
                .when(index + 1 < review.count, |row| {
                    row.child(action_btn("next-proposal", "下一条", false).on_click(
                        cx.listener(move |this, _, _, cx| this.open_reviews(index + 1, cx)),
                    ))
                }),
        );
        if let Some((current, proposed)) = &review.preview {
            let (old, new) = history::changed_region(&current.body, &proposed.body);
            panel = panel.child(
                v_flex()
                    .id(("review-body", index))
                    .flex_1()
                    .min_h(px(0.))
                    .pr(px(super::SCROLL_GUTTER))
                    .overflow_y_scrollbar()
                    .id(("review-scroll", index))
                    .text_size(px(13.))
                    .gap(px(10.))
                    .child(format!("原文   {}", describe(current, self.folder_names)))
                    .child(
                        div()
                            .bg(t::amber_bg())
                            .p(px(10.))
                            .rounded(px(6.))
                            .child(old.to_owned()),
                    )
                    .child(format!("提案   {}", describe(proposed, self.folder_names)))
                    .child(
                        div()
                            .bg(t::violet_bg())
                            .p(px(10.))
                            .rounded(px(6.))
                            .child(new.to_owned()),
                    )
                    .child("批准后的完整正文")
                    .child(div().bg(t::bg1()).p(px(10.)).child(proposed.body.clone())),
            );
        } else {
            panel = panel.child(
                div()
                    .flex_1()
                    .child("原文已变更或无法读取。请拒绝此提案，再让客户端重新提交。"),
            );
        }
        panel
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(action_btn("reject-review", "拒绝", false).on_click(
                        cx.listener(|this, _, window, cx| this.decide_review(false, window, cx)),
                    ))
                    .when(review.preview.is_some(), |row| {
                        row.child(action_btn("approve-review", "批准修改", true).on_click(
                            cx.listener(|this, _, window, cx| this.decide_review(true, window, cx)),
                        ))
                    }),
            )
            .into_any_element()
    }
}
