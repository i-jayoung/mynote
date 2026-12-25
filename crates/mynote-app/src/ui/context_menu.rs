//! Floating right-click context menus (notes, folders, tags) and folder dropdown picker.

use super::MyNoteApp;
use super::helpers::Pressable as _;
use super::helpers::ease_out_cubic;
use super::state::{ContextMenuKind, CryptoDialogMode, FolderDialogMode, TagDialogMode};
use crate::backend::open_in_explorer;
use crate::theme as t;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt, AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, deferred, div, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as LucideIcon;
use std::time::Duration;

// Keep action icons independent of the label, including on hover and in submenus.
pub(super) fn menu_icon(name: impl Into<Icon>, destructive: bool) -> Icon {
    Icon::new(name)
        .xsmall()
        .text_color(if destructive { t::red() } else { t::fg2() })
}

fn archive_item(archive: bool) -> gpui::Stateful<gpui::Div> {
    if archive {
        super::cascade::item("归档笔记", LucideIcon::Archive, false)
    } else {
        super::cascade::item("取消归档", LucideIcon::ArchiveRestore, false)
    }
}

pub(super) fn label_width(w: &Window, text: &str) -> f32 {
    let s = text.lines().next().unwrap_or_default();
    f32::from(
        w.text_system()
            .shape_line(
                s.to_owned().into(),
                px(12.5),
                &[w.text_style().to_run(s.len())],
                None,
            )
            .width,
    )
    .ceil()
}
impl MyNoteApp {
    pub(super) fn render_context_menu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (menu, closing) = if let Some(ref m) = self.context_menu {
            (m, false)
        } else {
            (self.closing_context_menu.as_ref()?, true)
        };

        let bounds = window.viewport_size();
        let local_storage = super::show_local_storage(&self.config);
        use super::batch::Action;
        use super::cascade::{item, split};
        let limit = (((f32::from(bounds.height) - if local_storage { 480. } else { 414. }) / 32.)
            as usize)
            .clamp(2, 6);
        let measured = |label: &str| (label_width(window, label) + 58.).max(121.);
        let menu_w = px(match &menu.kind {
            ContextMenuKind::Export { .. } => super::export::WIDTH,
            ContextMenuKind::SplitDivider => measured("交换左右位置"),
            ContextMenuKind::ListSort => super::list_sort::SORT_MENU_WIDTH,
            ContextMenuKind::Note { .. } if self.is_trash_view() => measured("恢复笔记"),
            ContextMenuKind::Note { note_id, .. } => self
                .folder_width("", window, limit)
                .max(measured(if local_storage {
                    "在资源管理器中显示"
                } else if self.backend.is_note_on_desktop(note_id) {
                    "聚焦桌面卡片"
                } else {
                    "添加标签"
                }))
                .max(141.),
            ContextMenuKind::Batch => self.folder_width("", window, limit).max(149.),
            ContextMenuKind::Move => self.folder_width("", window, 9),
            ContextMenuKind::Labels => 206.,
            ContextMenuKind::Folder { .. } => measured("新建顶级文件夹"),
            ContextMenuKind::FolderSection => measured("新建文件夹"),
            ContextMenuKind::Tag { .. } => measured("重命名标签"),
        });
        let mut rows: Vec<AnyElement> = Vec::new();
        // Track exact rendered menu height (padding 5*2 + border 1*2 = 12) so the popup
        // anchors directly at the cursor and flips upward cleanly near the bottom edge.
        let mut est_h: f32 = 12.0;
        let add_row = |est_h: &mut f32, h: f32| {
            if *est_h > 12.0 {
                *est_h += 2.0; // v_flex gap(px(2.))
            }
            *est_h += h;
        };
        match &menu.kind {
            ContextMenuKind::Export { note_id, side } => {
                rows = self.export_rows(note_id, *side, cx)
            }
            ContextMenuKind::SplitDivider => {
                let label = if self.split_area(window).2 {
                    "交换上下位置"
                } else {
                    "交换左右位置"
                };
                rows.push(
                    item(label, LucideIcon::ArrowLeftRight, false)
                        .on_click(cx.listener(|a, _, _, c| {
                            a.close_context_menu(c);
                            a.swap_split(c);
                        }))
                        .into_any_element(),
                );
            }
            ContextMenuKind::Move => {
                if let Some((region, h)) = self.folder_region("", 0, 9, cx) {
                    rows.push(region);
                    add_row(&mut est_h, h)
                } else {
                    rows.push(
                        div()
                            .p(px(6.))
                            .text_size(px(12.))
                            .text_color(t::fg2())
                            .child("暂无文件夹")
                            .into_any_element(),
                    );
                    add_row(&mut est_h, 30.)
                }
            }
            ContextMenuKind::Labels => {
                let (region, h) = self.tag_region(9, cx);
                rows.push(region);
                add_row(&mut est_h, h)
            }
            ContextMenuKind::Batch => {
                let count = self.batch.ids.len();
                rows.push(
                    div()
                        .h(px(24.))
                        .px(px(10.))
                        .text_color(t::amber())
                        .text_size(px(12.))
                        .child(format!("已选 {count} 篇笔记"))
                        .into_any_element(),
                );
                add_row(&mut est_h, 24.);
                rows.push(split());
                add_row(&mut est_h, 7.);
                let mut actions = Vec::new();
                if self.is_trash_view() {
                    actions.push(("恢复笔记", LucideIcon::Clock, Action::Restore))
                } else {
                    let pinned = self
                        .notes
                        .iter()
                        .filter(|n| n.pinned && self.batch.ids.contains(&n.id))
                        .count();
                    if self.view != "archive" && pinned < count {
                        actions.push(("置顶笔记", LucideIcon::Star, Action::Pin))
                    }
                    if self.view != "archive" && pinned > 0 {
                        actions.push(("取消置顶", LucideIcon::PinOff, Action::Unpin))
                    }
                    if self.view.starts_with("t:") {
                        actions.push(("移除当前标签", LucideIcon::Tag, Action::Untag))
                    }
                }
                for (label, icon, action) in actions {
                    rows.push(
                        item(label, icon, false)
                            .on_click(cx.listener(move |a, _, w, c| {
                                a.context_menu = None;
                                a.apply_batch(a.batch.ids.iter().cloned().collect(), action, w, c);
                                c.notify()
                            }))
                            .into_any_element(),
                    );
                    add_row(&mut est_h, 30.)
                }
                if !self.is_trash_view() {
                    rows.push(self.tag_trigger(cx));
                    add_row(&mut est_h, 30.);
                    if let Some((region, h)) = self.folder_region("", 0, limit, cx) {
                        rows.push(split());
                        add_row(&mut est_h, 7.);
                        rows.push(
                            div()
                                .h(px(20.))
                                .px(px(10.))
                                .text_size(px(11.))
                                .text_color(t::fg3())
                                .child("移动到文件夹")
                                .into_any_element(),
                        );
                        add_row(&mut est_h, 20.);
                        rows.push(region);
                        add_row(&mut est_h, h)
                    }
                    rows.push(split());
                    add_row(&mut est_h, 7.);
                    let archive = self.view != "archive";
                    rows.push(
                        archive_item(archive)
                            .on_click(cx.listener(move |a, _, w, c| {
                                a.archive_notes(
                                    a.batch.ids.iter().cloned().collect(),
                                    archive,
                                    w,
                                    c,
                                )
                            }))
                            .into_any_element(),
                    );
                    add_row(&mut est_h, 30.);
                    rows.push(
                        item("删除笔记", LucideIcon::X, true)
                            .on_click(cx.listener(|a, _, w, c| {
                                a.context_menu = None;
                                a.delete_selection(w, c);
                                c.notify()
                            }))
                            .into_any_element(),
                    );
                    add_row(&mut est_h, 30.);
                }
            }
            ContextMenuKind::ListSort => rows = self.sort_menu_rows(cx),
            ContextMenuKind::Note {
                note_id,
                title,
                pinned,
                encrypted,
                folder: _,
                file_path,
            } => {
                let key = note_id.clone();
                rows.push(
                    h_flex()
                        .id("pick-note")
                        .h(px(30.))
                        .flex_shrink_0()
                        .px(px(10.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::fg())
                        .hover(|s| s.bg(t::bg3()))
                        .gap(px(8.))
                        .child(menu_icon(LucideIcon::SquareCheck, false))
                        .child("多选")
                        .on_click(cx.listener(move |a, _, w, c| {
                            a.context_menu = None;
                            w.focus(&a.list_focus, c);
                            a.select_batch(key.clone(), false, c)
                        }))
                        .into_any_element(),
                );
                if self.is_trash_view() {
                    let id_restore = note_id.clone();
                    let id_del = note_id.clone();
                    let title_del = title.clone();
                    rows.push(
                        h_flex()
                            .id("ctx-restore")
                            .h(px(30.))
                            .flex_shrink_0()
                            .px(px(10.))
                            .gap(px(8.))
                            .items_center()
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .text_color(t::teal())
                            .hover(|s| s.bg(t::teal_bg()))
                            .active(|a| a.bg(t::teal_bg_hover()))
                            .pressable()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.context_menu = None;
                                this.restore_trash_note(&id_restore, window, cx);
                            }))
                            .child("恢复笔记")
                            .into_any_element(),
                    );
                    rows.push(
                        h_flex()
                            .id("ctx-purge")
                            .h(px(30.))
                            .flex_shrink_0()
                            .px(px(10.))
                            .gap(px(8.))
                            .items_center()
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .text_color(t::red())
                            .hover(|s| s.bg(t::red_bg()))
                            .active(|a| a.bg(t::red_bg_hover()))
                            .pressable()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request_purge_note(id_del.clone(), title_del.clone(), cx);
                            }))
                            .child("彻底删除")
                            .into_any_element(),
                    );
                } else {
                    let archived = self
                        .notes
                        .iter()
                        .any(|n| &n.id == note_id && n.archived_at.is_some());
                    let reminder_id = note_id.clone();
                    let id_open = note_id.clone();
                    let id_pin = note_id.clone();
                    let id_desk = note_id.clone();
                    let id_desk_close = note_id.clone();
                    let is_on_desktop = self.backend.is_note_on_desktop(note_id);
                    let id_del = note_id.clone();
                    let title_del = title.clone();
                    let fp_copy = file_path.clone();
                    let fp_open = file_path.clone();
                    let pin_label = if *pinned {
                        "取消置顶"
                    } else {
                        "置顶笔记"
                    };

                    rows.push(
                        h_flex()
                            .id("ctx-open")
                            .h(px(30.))
                            .flex_shrink_0()
                            .px(px(10.))
                            .gap(px(8.))
                            .items_center()
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .text_color(t::fg())
                            .hover(|s| s.bg(t::bg3()))
                            .active(|a| a.bg(t::bg4()))
                            .pressable()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.context_menu = None;
                                this.select_note(Some(id_open.clone()), window, cx);
                            }))
                            .child(menu_icon(IconName::File, false))
                            .child("打开笔记")
                            .into_any_element(),
                    );
                    rows.push(
                        h_flex()
                            .id("ctx-reminder")
                            .h(px(30.))
                            .flex_shrink_0()
                            .px(px(10.))
                            .gap(px(10.))
                            .items_center()
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .text_color(t::fg())
                            .hover(|s| s.bg(t::bg3()))
                            .pressable()
                            .on_click(cx.listener(move |a, _, w, c| {
                                a.context_menu = None;
                                a.open_reminders(
                                    Some(super::reminders::Target::Note(reminder_id.clone())),
                                    w,
                                    c,
                                );
                            }))
                            .child(menu_icon(LucideIcon::Bell, false))
                            .child("设置提醒")
                            .into_any_element(),
                    );
                    if !archived {
                        rows.push(
                            h_flex()
                                .id("ctx-pin")
                                .h(px(30.))
                                .flex_shrink_0()
                                .px(px(10.))
                                .gap(px(8.))
                                .items_center()
                                .rounded(px(6.))
                                .text_size(px(12.5))
                                .text_color(t::fg())
                                .hover(|s| s.bg(t::bg3()))
                                .active(|a| a.bg(t::bg4()))
                                .pressable()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.context_menu = None;
                                    this.toggle_pin_by_id(&id_pin, cx);
                                }))
                                .child(menu_icon(IconName::Star, false))
                                .child(pin_label)
                                .into_any_element(),
                        );
                        rows.push(
                            h_flex()
                                .id("ctx-desktop-card")
                                .h(px(30.))
                                .flex_shrink_0()
                                .px(px(10.))
                                .gap(px(8.))
                                .items_center()
                                .rounded(px(6.))
                                .text_size(px(12.5))
                                .text_color(t::fg())
                                .hover(|s| s.bg(t::bg3()))
                                .active(|a| a.bg(t::bg4()))
                                .pressable()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.context_menu = None;
                                    this.open_note_desktop_card(id_desk.clone(), cx);
                                }))
                                .child(menu_icon(LucideIcon::Pin, false))
                                .child(if is_on_desktop {
                                    "聚焦桌面卡片"
                                } else {
                                    "钉到桌面"
                                })
                                .into_any_element(),
                        );
                        add_row(&mut est_h, 30.0);
                        add_row(&mut est_h, 30.);
                    }
                    if is_on_desktop {
                        rows.push(
                            h_flex()
                                .id("ctx-desktop-card-close")
                                .h(px(30.))
                                .flex_shrink_0()
                                .px(px(10.))
                                .gap(px(8.))
                                .items_center()
                                .rounded(px(6.))
                                .text_size(px(12.5))
                                .text_color(t::fg2())
                                .hover(|s| s.bg(t::bg3()).text_color(t::fg()))
                                .active(|a| a.bg(t::bg4()))
                                .pressable()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.context_menu = None;
                                    this.toggle_note_desktop_card(id_desk_close.clone(), cx);
                                }))
                                .child(menu_icon(LucideIcon::PinOff, false))
                                .child("关闭桌面卡片")
                                .into_any_element(),
                        );
                        add_row(&mut est_h, 30.0);
                    }
                    if !*encrypted {
                        let id_enc = note_id.clone();
                        let title_enc = title.clone();
                        rows.push(
                            h_flex()
                                .id("ctx-encrypt")
                                .h(px(30.))
                                .flex_shrink_0()
                                .px(px(10.))
                                .gap(px(8.))
                                .items_center()
                                .rounded(px(6.))
                                .text_size(px(12.5))
                                .text_color(t::fg())
                                .hover(|s| s.bg(t::bg3()))
                                .active(|a| a.bg(t::bg4()))
                                .pressable()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_crypto_dialog(
                                        CryptoDialogMode::Encrypt {
                                            note_id: id_enc.clone(),
                                            title: title_enc.clone(),
                                        },
                                        window,
                                        cx,
                                    );
                                }))
                                .child(menu_icon(LucideIcon::Lock, false))
                                .child("加密笔记")
                                .into_any_element(),
                        );
                    } else {
                        let is_unlocked = self.backend.is_note_unlocked(note_id);
                        if is_unlocked {
                            let id_lock = note_id.clone();
                            rows.push(
                                h_flex()
                                    .id("ctx-lock-now")
                                    .h(px(30.))
                                    .flex_shrink_0()
                                    .px(px(10.))
                                    .gap(px(8.))
                                    .items_center()
                                    .rounded(px(6.))
                                    .text_size(px(12.5))
                                    .text_color(t::amber())
                                    .hover(|s| s.bg(t::amber_bg()))
                                    .active(|a| a.bg(t::amber_bg_hover()))
                                    .pressable()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.context_menu = None;
                                        this.lock_note(&id_lock, window, cx);
                                    }))
                                    .child(menu_icon(LucideIcon::Lock, false))
                                    .child("立即锁定")
                                    .into_any_element(),
                            );
                        } else {
                            let id_unlock = note_id.clone();
                            rows.push(
                                h_flex()
                                    .id("ctx-unlock")
                                    .h(px(30.))
                                    .flex_shrink_0()
                                    .px(px(10.))
                                    .gap(px(8.))
                                    .items_center()
                                    .rounded(px(6.))
                                    .text_size(px(12.5))
                                    .text_color(t::unlocked())
                                    .hover(|s| s.bg(t::unlocked_bg()))
                                    .active(|a| a.bg(t::unlocked_bg_hover()))
                                    .pressable()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.context_menu = None;
                                        this.select_note(Some(id_unlock.clone()), window, cx);
                                    }))
                                    .child(menu_icon(LucideIcon::LockOpen, false))
                                    .child("解锁笔记")
                                    .into_any_element(),
                            );
                        }
                        let id_chpwd = note_id.clone();
                        let title_chpwd = title.clone();
                        rows.push(
                            h_flex()
                                .id("ctx-chpwd")
                                .h(px(30.))
                                .flex_shrink_0()
                                .px(px(10.))
                                .gap(px(8.))
                                .items_center()
                                .rounded(px(6.))
                                .text_size(px(12.5))
                                .text_color(t::fg())
                                .hover(|s| s.bg(t::bg3()))
                                .active(|a| a.bg(t::bg4()))
                                .pressable()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_crypto_dialog(
                                        CryptoDialogMode::ChangePassword {
                                            note_id: id_chpwd.clone(),
                                            title: title_chpwd.clone(),
                                        },
                                        window,
                                        cx,
                                    );
                                }))
                                .child(menu_icon(LucideIcon::KeyRound, false))
                                .child("修改密码")
                                .into_any_element(),
                        );
                        let id_dec = note_id.clone();
                        let title_dec = title.clone();
                        rows.push(
                            h_flex()
                                .id("ctx-decrypt")
                                .h(px(30.))
                                .flex_shrink_0()
                                .px(px(10.))
                                .gap(px(8.))
                                .items_center()
                                .rounded(px(6.))
                                .text_size(px(12.5))
                                .text_color(t::fg2())
                                .hover(|s| s.bg(t::bg3()).text_color(t::fg()))
                                .active(|a| a.bg(t::bg4()))
                                .pressable()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_crypto_dialog(
                                        CryptoDialogMode::DecryptRemove {
                                            note_id: id_dec.clone(),
                                            title: title_dec.clone(),
                                        },
                                        window,
                                        cx,
                                    );
                                }))
                                .child(menu_icon(LucideIcon::LockOpen, false))
                                .child("取消加密")
                                .into_any_element(),
                        );
                    }
                    if local_storage {
                        rows.push(
                            h_flex()
                                .id("ctx-copy-path")
                                .h(px(30.))
                                .flex_shrink_0()
                                .px(px(10.))
                                .gap(px(8.))
                                .items_center()
                                .rounded(px(6.))
                                .text_size(px(12.5))
                                .text_color(t::fg())
                                .hover(|s| s.bg(t::bg3()))
                                .active(|a| a.bg(t::bg4()))
                                .pressable()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.context_menu = None;
                                    this.copy_str(fp_copy.clone(), "文件路径已复制", cx);
                                }))
                                .child(menu_icon(IconName::Copy, false))
                                .child("复制文件路径")
                                .into_any_element(),
                        );
                        rows.push(
                            h_flex()
                                .id("ctx-reveal")
                                .h(px(30.))
                                .flex_shrink_0()
                                .px(px(10.))
                                .gap(px(8.))
                                .items_center()
                                .rounded(px(6.))
                                .text_size(px(12.5))
                                .text_color(t::fg())
                                .hover(|s| s.bg(t::bg3()))
                                .active(|a| a.bg(t::bg4()))
                                .pressable()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.context_menu = None;
                                    open_in_explorer(&fp_open);
                                    cx.notify();
                                }))
                                .child(menu_icon(IconName::ExternalLink, false))
                                .child(if cfg!(target_os = "macos") {
                                    "在访达中显示"
                                } else {
                                    "在资源管理器中显示"
                                })
                                .into_any_element(),
                        );
                    }

                    rows.push(self.tag_trigger(cx));
                    if let Some((region, h)) = self.folder_region("", 0, limit, cx) {
                        rows.push(split());
                        add_row(&mut est_h, 7.);
                        rows.push(
                            div()
                                .h(px(20.))
                                .px(px(10.))
                                .text_size(px(11.))
                                .text_color(t::fg3())
                                .child("移动到文件夹")
                                .into_any_element(),
                        );
                        add_row(&mut est_h, 20.);
                        rows.push(region);
                        add_row(&mut est_h, h);
                    }
                    add_row(&mut est_h, 7.0); // divider
                    add_row(&mut est_h, 30.0); // delete
                    rows.push(div().h(px(1.)).my(px(3.)).bg(t::line()).into_any_element());
                    let id_archive = note_id.clone();
                    rows.push(
                        archive_item(!archived)
                            .on_click(cx.listener(move |a, _, w, c| {
                                a.archive_notes(vec![id_archive.clone()], !archived, w, c)
                            }))
                            .into_any_element(),
                    );
                    add_row(&mut est_h, 30.);
                    rows.push(
                        h_flex()
                            .id("ctx-delete")
                            .h(px(30.))
                            .flex_shrink_0()
                            .px(px(10.))
                            .gap(px(8.))
                            .items_center()
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .text_color(t::red())
                            .hover(|s| s.bg(t::red_bg()))
                            .active(|a| a.bg(t::red_bg_hover()))
                            .pressable()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request_delete_note(id_del.clone(), title_del.clone(), cx);
                            }))
                            .child(menu_icon(IconName::Delete, true))
                            .child("删除笔记")
                            .into_any_element(),
                    );
                }
            }
            ContextMenuKind::Folder { path, can_delete } => {
                let p_note = path.clone();
                let p_sub = path.clone();
                let p_ren = path.clone();
                let p_del = path.clone();
                let can_del = *can_delete;

                rows.push(
                    h_flex()
                        .id("ctx-f-new-note")
                        .h(px(30.))
                        .flex_shrink_0()
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::fg())
                        .hover(|s| s.bg(t::bg3()))
                        .pressable()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.context_menu = None;
                            this.create_new_note(None, None, Some(p_note.clone()), window, cx);
                        }))
                        .child(menu_icon(IconName::File, false))
                        .child("在此新建笔记")
                        .into_any_element(),
                );
                rows.push(
                    h_flex()
                        .id("ctx-f-sub")
                        .h(px(30.))
                        .flex_shrink_0()
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::fg())
                        .hover(|s| s.bg(t::bg3()))
                        .pressable()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.context_menu = None;
                            this.open_folder_dialog(
                                FolderDialogMode::Create(p_sub.clone()),
                                window,
                                cx,
                            );
                        }))
                        .child(menu_icon(IconName::Plus, false))
                        .child("新建子文件夹")
                        .into_any_element(),
                );
                rows.push(
                    h_flex()
                        .id("ctx-f-top")
                        .h(px(30.))
                        .flex_shrink_0()
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::fg2())
                        .hover(|s| s.bg(t::bg3()).text_color(t::fg()))
                        .active(|a| a.bg(t::bg4()).text_color(t::fg()))
                        .pressable()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.context_menu = None;
                            this.open_folder_dialog(
                                FolderDialogMode::Create(String::new()),
                                window,
                                cx,
                            );
                        }))
                        .child(menu_icon(IconName::Folder, false))
                        .child("新建顶级文件夹")
                        .into_any_element(),
                );
                rows.push(div().h(px(1.)).my(px(3.)).bg(t::line()).into_any_element());
                rows.push(
                    h_flex()
                        .id("ctx-f-ren")
                        .h(px(30.))
                        .flex_shrink_0()
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::fg())
                        .hover(|s| s.bg(t::bg3()))
                        .pressable()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.context_menu = None;
                            this.open_folder_dialog(
                                FolderDialogMode::Rename(p_ren.clone()),
                                window,
                                cx,
                            );
                        }))
                        .child(menu_icon(LucideIcon::Pencil, false))
                        .child("重命名文件夹")
                        .into_any_element(),
                );
                if can_del {
                    rows.push(
                        h_flex()
                            .id("ctx-f-del")
                            .h(px(30.))
                            .flex_shrink_0()
                            .px(px(10.))
                            .gap(px(8.))
                            .items_center()
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .text_color(t::red())
                            .hover(|s| s.bg(t::red_bg()))
                            .active(|a| a.bg(t::red_bg_hover()))
                            .pressable()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request_delete_folder(p_del.clone(), cx);
                            }))
                            .child(menu_icon(IconName::Delete, true))
                            .child("删除文件夹")
                            .into_any_element(),
                    );
                }
            }
            ContextMenuKind::FolderSection => {
                rows.push(
                    h_flex()
                        .id("ctx-fs-new")
                        .h(px(30.))
                        .flex_shrink_0()
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::fg())
                        .hover(|s| s.bg(t::bg3()))
                        .pressable()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.context_menu = None;
                            this.open_folder_dialog(
                                FolderDialogMode::Create(String::new()),
                                window,
                                cx,
                            );
                        }))
                        .child(menu_icon(IconName::Plus, false))
                        .child("新建文件夹")
                        .into_any_element(),
                );
            }
            ContextMenuKind::Tag { name } => {
                let t_ren = name.clone();
                let t_del = name.clone();
                rows.push(
                    h_flex()
                        .id("ctx-t-ren")
                        .h(px(30.))
                        .flex_shrink_0()
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::fg())
                        .hover(|s| s.bg(t::bg3()))
                        .pressable()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.context_menu = None;
                            this.open_tag_dialog(
                                TagDialogMode::RenameGlobal(t_ren.clone()),
                                window,
                                cx,
                            );
                        }))
                        .child(menu_icon(LucideIcon::Pencil, false))
                        .child("重命名标签")
                        .into_any_element(),
                );
                rows.push(div().h(px(1.)).my(px(3.)).bg(t::line()).into_any_element());
                rows.push(
                    h_flex()
                        .id("ctx-t-del")
                        .h(px(30.))
                        .flex_shrink_0()
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::red())
                        .hover(|s| s.bg(t::red_bg()))
                        .pressable()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.request_delete_tag(t_del.clone(), cx);
                        }))
                        .child(menu_icon(IconName::Delete, true))
                        .child("删除标签")
                        .into_any_element(),
                );
            }
        }

        // Compute exact height for non-folder-list rows we pushed above
        match &menu.kind {
            ContextMenuKind::Batch | ContextMenuKind::Labels | ContextMenuKind::Move => {}
            ContextMenuKind::ListSort
            | ContextMenuKind::Export { .. }
            | ContextMenuKind::SplitDivider => {
                for _ in &rows {
                    add_row(&mut est_h, 30.);
                }
            }
            ContextMenuKind::Note { .. } if self.is_trash_view() => {
                add_row(&mut est_h, 30.);
                add_row(&mut est_h, 30.0);
                add_row(&mut est_h, 30.0);
            }
            ContextMenuKind::Note { encrypted, .. } => {
                // Multi-select, open, reminder, labels, crypto and optional local path actions.
                let action_rows =
                    4 + if *encrypted { 3 } else { 1 } + if local_storage { 2 } else { 0 };
                for _ in 0..action_rows {
                    add_row(&mut est_h, 30.0);
                }
            }
            ContextMenuKind::Folder { can_delete, .. } => {
                // 3 top actions + divider + rename + optional delete
                for _ in 0..3 {
                    add_row(&mut est_h, 30.0);
                }
                add_row(&mut est_h, 7.0);
                add_row(&mut est_h, 30.0);
                if *can_delete {
                    add_row(&mut est_h, 30.0);
                }
            }
            ContextMenuKind::FolderSection => {
                add_row(&mut est_h, 30.0);
            }
            ContextMenuKind::Tag { .. } => {
                add_row(&mut est_h, 30.0);
                add_row(&mut est_h, 7.0);
                add_row(&mut est_h, 30.0);
            }
        }

        let menu_h = px(est_h).min((bounds.height - px(54.)).max(px(64.)));
        let left = if menu.position.x + menu_w + px(12.) <= bounds.width {
            menu.position.x.max(px(8.))
        } else if menu.position.x >= menu_w + px(8.) {
            (menu.position.x - menu_w).max(px(8.))
        } else {
            (bounds.width - menu_w - px(12.)).max(px(8.))
        };
        let flipped_up = menu.position.y + menu_h + px(12.) > bounds.height
            && menu.position.y >= menu_h + px(42.);
        let top = if !flipped_up && menu.position.y + menu_h + px(12.) <= bounds.height {
            menu.position.y.max(px(42.))
        } else if flipped_up {
            (menu.position.y - menu_h).max(px(42.))
        } else {
            (bounds.height - menu_h - px(12.)).max(px(42.))
        };
        let reduced = cx.reduce_motion();
        let slide_px = if flipped_up { 6.0_f32 } else { -6.0_f32 };

        let anim_id: SharedString = format!("ctx-menu-{}", menu.seq).into();

        Some(
            deferred(
                div()
                    .id("ctx-backdrop")
                    .absolute()
                    .inset_0()
                    .when(!closing, |s| {
                        s.occlude()
                            .cursor_default()
                            .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_context_menu(cx);
                            }))
                            .on_scroll(|_, _, cx| cx.stop_propagation())
                            .on_mouse_move(cx.listener(|a, _, w, c| {
                                c.stop_propagation();
                                a.leave_branches(0, w, c);
                            }))
                    })
                    .child(
                        v_flex()
                            .id(("ctx-panel", menu.seq))
                            .shadow_lg()
                            .max_h(menu_h)
                            .when(menu_h < px(est_h), |s| s.overflow_y_scroll())
                            .absolute()
                            .left(left)
                            .top(top)
                            .w(menu_w)
                            .p(px(5.))
                            .gap(px(2.))
                            .rounded(px(9.))
                            .bg(t::bg2())
                            .border_1()
                            .border_color(t::line2())
                            .when(!closing, |s| {
                                s.occlude()
                                    .cursor_default()
                                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                                    .on_mouse_move(cx.listener(|a, _, w, c| {
                                        c.stop_propagation();
                                        a.leave_branches(0, w, c)
                                    }))
                                    .on_scroll(|_, _, cx| cx.stop_propagation())
                            })
                            .children(rows)
                            .with_animation(
                                anim_id,
                                Animation::new(Duration::from_millis(if closing {
                                    super::motion::EXIT
                                } else {
                                    super::motion::MENU
                                }))
                                .with_easing(ease_out_cubic),
                                move |el, d| {
                                    let d = if reduced { 1. } else { d };
                                    if closing {
                                        let k = 1.0 - d;
                                        el.opacity(k).mt(px(d * slide_px))
                                    } else {
                                        el.opacity(d).mt(px((1.0 - d) * slide_px))
                                    }
                                },
                            ),
                    )
                    .when(!closing, |s| s.children(self.flyouts(window, cx))),
            )
            .with_priority(15)
            .into_any_element(),
        )
    }

    pub(super) fn render_folder_dropdown(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (dd, closing) = if let Some(ref d) = self.folder_dropdown {
            (d, false)
        } else {
            (self.closing_folder_dropdown.as_ref()?, true)
        };
        let cur_folder = self.active_note.as_ref()?.folder.clone();
        let bounds = window.viewport_size();
        let ordered = self.ordered_folders();
        let menu_w = px(236.);
        let list_h = ((ordered.len() as f32) * 32.0 + 10.0).clamp(40.0, 210.0);
        let menu_h = px(32.0 + list_h + 42.0);
        let left = (dd.position.x - px(24.))
            .max(px(12.))
            .min((bounds.width - menu_w - px(12.)).max(px(12.)));
        let top = if dd.position.y + px(18.) + menu_h + px(12.) <= bounds.height {
            (dd.position.y + px(18.)).max(px(48.))
        } else {
            (bounds.height - menu_h - px(12.)).max(px(48.))
        };

        let rows: Vec<AnyElement> = ordered
            .into_iter()
            .enumerate()
            .map(|(i, f)| {
                let is_cur = f.path == cur_folder;
                let target_f = f.path.clone();
                let indent = px(10. + (f.depth as f32) * 14.);
                h_flex()
                    .id(("fdd-item", i))
                    .h(px(30.))
                    .flex_shrink_0()
                    .flex_shrink_0()
                    .pl(indent)
                    .pr(px(10.))
                    .gap(px(8.))
                    .items_center()
                    .rounded(px(6.))
                    .when(is_cur, |s| s.bg(t::amber_bg()).text_color(t::amber()))
                    .when(!is_cur, |s| {
                        s.text_color(t::fg2())
                            .hover(|h| h.bg(t::bg3()).text_color(t::fg()))
                            .active(|a| a.bg(t::bg4()).text_color(t::fg()))
                    })
                    .text_size(px(12.5))
                    .pressable()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_folder_dropdown(cx);
                        this.move_active_to_folder(target_f.clone(), cx);
                    }))
                    .child(Icon::new(IconName::Folder).xsmall().text_color(if is_cur {
                        t::amber()
                    } else {
                        t::fg3()
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(f.name),
                    )
                    .when(is_cur, |s| {
                        s.child(Icon::new(IconName::Check).xsmall().text_color(t::amber()))
                    })
                    .into_any_element()
            })
            .collect();

        let anim_id: SharedString = format!("fdd-anim-{}", dd.seq).into();

        Some(
            deferred(
                div()
                    .id("fdd-backdrop")
                    .absolute()
                    .inset_0()
                    .when(!closing, |s| {
                        s.occlude()
                            .cursor_default()
                            .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_folder_dropdown(cx);
                            }))
                            .on_scroll(|_, _, cx| cx.stop_propagation())
                            .on_mouse_move(|_, _, cx| cx.stop_propagation())
                    })
                    .child(
                        v_flex()
                            .id("fdd-panel")
                            .absolute()
                            .left(left)
                            .top(top)
                            .w(menu_w)
                            .rounded(px(10.))
                            .bg(t::bg2())
                            .border_1()
                            .border_color(t::line2())
                            .overflow_hidden()
                            .when(!closing, |s| {
                                s.occlude()
                                    .cursor_default()
                                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                                    .on_scroll(|_, _, cx| cx.stop_propagation())
                            })
                            .child(
                                div()
                                    .px(px(12.))
                                    .py(px(7.))
                                    .border_b_1()
                                    .border_color(t::line())
                                    .text_size(px(11.5))
                                    .text_color(t::fg3())
                                    .child("选择所属分组"),
                            )
                            .child(
                                div()
                                    .id("fdd-scroll")
                                    .max_h(px(210.))
                                    .overflow_y_scrollbar()
                                    .child(
                                        v_flex()
                                            .w_full()
                                            .p(px(5.))
                                            .pr(px(super::SCROLL_GUTTER))
                                            .gap(px(2.))
                                            .children(rows),
                                    ),
                            )
                            .child(
                                div().p(px(5.)).border_t_1().border_color(t::line()).child(
                                    h_flex()
                                        .id("fdd-new-folder")
                                        .h(px(30.))
                                        .flex_shrink_0()
                                        .px(px(10.))
                                        .gap(px(8.))
                                        .items_center()
                                        .rounded(px(6.))
                                        .text_size(px(12.5))
                                        .text_color(t::amber())
                                        .hover(|s| s.bg(t::amber_bg()))
                                        .active(|a| a.bg(t::amber_bg_hover()))
                                        .pressable()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.folder_dropdown = None;
                                            this.open_folder_dialog(
                                                FolderDialogMode::Create(String::new()),
                                                window,
                                                cx,
                                            );
                                        }))
                                        .child(
                                            Icon::new(IconName::Plus)
                                                .xsmall()
                                                .text_color(t::amber()),
                                        )
                                        .child("新建分组"),
                                ),
                            )
                            .with_animation(
                                anim_id,
                                Animation::new(Duration::from_millis(if closing {
                                    super::motion::EXIT
                                } else {
                                    super::motion::MENU
                                }))
                                .with_easing(ease_out_cubic),
                                move |el, d| {
                                    if closing {
                                        let k = 1.0 - d;
                                        el.opacity(k).mt(px(d * -10.0))
                                    } else {
                                        el.opacity(d).mt(px((1.0 - d) * -10.0))
                                    }
                                },
                            ),
                    ),
            )
            .with_priority(15)
            .into_any_element(),
        )
    }
}
