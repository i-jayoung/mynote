//! Floating right-click context menus (notes, folders, tags) and folder dropdown picker.

use super::helpers::ease_out_cubic;
use super::state::{ContextMenuKind, CryptoDialogMode, FolderDialogMode, TagDialogMode};
use super::MyNoteApp;
use crate::backend::open_in_explorer;
use crate::theme as t;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    deferred, div, px, Animation, AnimationExt, AnyElement, Context, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{h_flex, v_flex, Icon, IconName, Sizable as _};
use gpui_kit_assets::IconName as LucideIcon;
use std::time::Duration;

impl MyNoteApp {
    pub(super) fn render_context_menu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (menu, closing) = if let Some(ref m) = self.context_menu {
            (m, false)
        } else if let Some(ref m) = self.closing_context_menu {
            (m, true)
        } else {
            return None;
        };

        let bounds = window.viewport_size();
        let (menu_w, menu_h) = match &menu.kind {
            ContextMenuKind::Note { .. } if self.is_trash_view() => (px(176.), px(90.)),
            ContextMenuKind::Note { .. } => (px(220.), px(430.)),
            ContextMenuKind::Folder { .. } => (px(188.), px(210.)),
            ContextMenuKind::FolderSection => (px(164.), px(56.)),
            ContextMenuKind::Tag { .. } => (px(168.), px(136.)),
            ContextMenuKind::TagSection => (px(164.), px(56.)),
        };
        let left = menu
            .position
            .x
            .min((bounds.width - menu_w - px(12.)).max(px(8.)));
        let top = menu
            .position
            .y
            .min((bounds.height - menu_h - px(12.)).max(px(42.)));

        let mut rows: Vec<AnyElement> = Vec::new();
        match &menu.kind {
            ContextMenuKind::Note {
                note_id,
                title,
                pinned,
                encrypted,
                folder,
                file_path,
            } => {
                if self.is_trash_view() {
                    let id_restore = note_id.clone();
                    let id_del = note_id.clone();
                    let title_del = title.clone();
                    rows.push(
                        h_flex()
                            .id("ctx-restore")
                            .h(px(30.))
                            .px(px(10.))
                            .gap(px(8.))
                            .items_center()
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .text_color(t::teal())
                            .hover(|s| s.bg(t::teal_bg()))
                            .active(|a| a.bg(t::teal_bg_hover()))
                            .cursor_pointer()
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
                            .px(px(10.))
                            .gap(px(8.))
                            .items_center()
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .text_color(t::red())
                            .hover(|s| s.bg(t::red_bg()))
                            .active(|a| a.bg(t::red_bg_hover()))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request_purge_note(id_del.clone(), title_del.clone(), cx);
                            }))
                            .child("彻底删除")
                            .into_any_element(),
                    );
                } else {
                    let id_open = note_id.clone();
                    let id_pin = note_id.clone();
                    let id_del = note_id.clone();
                    let title_del = title.clone();
                    let fp_copy = file_path.clone();
                    let fp_open = file_path.clone();
                    let pin_label = if *pinned { "取消置顶" } else { "置顶笔记" };

                    rows.push(
                        h_flex()
                            .id("ctx-open")
                            .h(px(30.))
                            .px(px(10.))
                            .gap(px(8.))
                            .items_center()
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .text_color(t::fg())
                            .hover(|s| s.bg(t::bg3()))
                            .active(|a| a.bg(t::bg4()))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.context_menu = None;
                                this.select_note(Some(id_open.clone()), window, cx);
                            }))
                            .child(Icon::new(IconName::File).xsmall().text_color(t::fg3()))
                            .child("打开笔记")
                            .into_any_element(),
                    );
                    rows.push(
                        h_flex()
                            .id("ctx-pin")
                            .h(px(30.))
                            .px(px(10.))
                            .gap(px(8.))
                            .items_center()
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .text_color(t::fg())
                            .hover(|s| s.bg(t::bg3()))
                            .active(|a| a.bg(t::bg4()))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.context_menu = None;
                                this.toggle_pin_by_id(&id_pin, cx);
                            }))
                            .child(Icon::new(IconName::Star).xsmall().text_color(t::amber()))
                            .child(pin_label)
                            .into_any_element(),
                    );
                    if !*encrypted {
                        let id_enc = note_id.clone();
                        let title_enc = title.clone();
                        rows.push(
                            h_flex()
                                .id("ctx-encrypt")
                                .h(px(30.))
                                .px(px(10.))
                                .gap(px(8.))
                                .items_center()
                                .rounded(px(6.))
                                .text_size(px(12.5))
                                .text_color(t::fg())
                                .hover(|s| s.bg(t::bg3()))
                                .active(|a| a.bg(t::bg4()))
                                .cursor_pointer()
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
                                .child(Icon::new(LucideIcon::Lock).xsmall().text_color(t::amber()))
                                .child("加密笔记")
                                .into_any_element(),
                        );
                    } else {
                        let is_unlocked = self.unlocked_passwords.contains_key(note_id);
                        if is_unlocked {
                            let id_lock = note_id.clone();
                            rows.push(
                                h_flex()
                                    .id("ctx-lock-now")
                                    .h(px(30.))
                                    .px(px(10.))
                                    .gap(px(8.))
                                    .items_center()
                                    .rounded(px(6.))
                                    .text_size(px(12.5))
                                    .text_color(t::amber())
                                    .hover(|s| s.bg(t::amber_bg()))
                                    .active(|a| a.bg(t::amber_bg_hover()))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.context_menu = None;
                                        this.lock_note(&id_lock, window, cx);
                                    }))
                                    .child(
                                        Icon::new(LucideIcon::Lock)
                                            .xsmall()
                                            .text_color(t::amber()),
                                    )
                                    .child("立即锁定")
                                    .into_any_element(),
                            );
                        } else {
                            let id_unlock = note_id.clone();
                            rows.push(
                                h_flex()
                                    .id("ctx-unlock")
                                    .h(px(30.))
                                    .px(px(10.))
                                    .gap(px(8.))
                                    .items_center()
                                    .rounded(px(6.))
                                    .text_size(px(12.5))
                                    .text_color(t::teal())
                                    .hover(|s| s.bg(t::teal_bg()))
                                    .active(|a| a.bg(t::teal_bg_hover()))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.context_menu = None;
                                        this.select_note(Some(id_unlock.clone()), window, cx);
                                    }))
                                    .child(
                                        Icon::new(LucideIcon::LockOpen)
                                            .xsmall()
                                            .text_color(t::teal()),
                                    )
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
                                .px(px(10.))
                                .gap(px(8.))
                                .items_center()
                                .rounded(px(6.))
                                .text_size(px(12.5))
                                .text_color(t::fg())
                                .hover(|s| s.bg(t::bg3()))
                                .active(|a| a.bg(t::bg4()))
                                .cursor_pointer()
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
                                .child(
                                    Icon::new(LucideIcon::KeyRound)
                                        .xsmall()
                                        .text_color(t::fg3()),
                                )
                                .child("修改密码")
                                .into_any_element(),
                        );
                        let id_dec = note_id.clone();
                        let title_dec = title.clone();
                        rows.push(
                            h_flex()
                                .id("ctx-decrypt")
                                .h(px(30.))
                                .px(px(10.))
                                .gap(px(8.))
                                .items_center()
                                .rounded(px(6.))
                                .text_size(px(12.5))
                                .text_color(t::fg2())
                                .hover(|s| s.bg(t::bg3()).text_color(t::fg()))
                                .active(|a| a.bg(t::bg4()))
                                .cursor_pointer()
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
                                .child(
                                    Icon::new(LucideIcon::LockOpen)
                                        .xsmall()
                                        .text_color(t::fg3()),
                                )
                                .child("取消加密")
                                .into_any_element(),
                        );
                    }
                    rows.push(
                        h_flex()
                            .id("ctx-copy-path")
                            .h(px(30.))
                            .px(px(10.))
                            .gap(px(8.))
                            .items_center()
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .text_color(t::fg())
                            .hover(|s| s.bg(t::bg3()))
                            .active(|a| a.bg(t::bg4()))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.context_menu = None;
                                this.copy_str(fp_copy.clone(), "文件路径已复制", cx);
                            }))
                            .child(Icon::new(IconName::Copy).xsmall().text_color(t::fg3()))
                            .child("复制文件路径")
                            .into_any_element(),
                    );
                    rows.push(
                        h_flex()
                            .id("ctx-reveal")
                            .h(px(30.))
                            .px(px(10.))
                            .gap(px(8.))
                            .items_center()
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .text_color(t::fg())
                            .hover(|s| s.bg(t::bg3()))
                            .active(|a| a.bg(t::bg4()))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.context_menu = None;
                                open_in_explorer(&fp_open);
                                cx.notify();
                            }))
                            .child(
                                Icon::new(IconName::ExternalLink)
                                    .xsmall()
                                    .text_color(t::fg3()),
                            )
                            .child(if cfg!(target_os = "macos") {
                                "在访达中显示"
                            } else {
                                "在资源管理器中显示"
                            })
                            .into_any_element(),
                    );

                    let other_folders: Vec<AnyElement> = self
                        .ordered_folders()
                        .into_iter()
                        .filter(|f| f.path != *folder)
                        .enumerate()
                        .map(|(i, f)| {
                            let nid = note_id.clone();
                            let target_f = f.path.clone();
                            let indent = px(10. + (f.depth as f32) * 12.);
                            h_flex()
                                .id(("ctx-mv", i))
                                .h(px(28.))
                                .flex_shrink_0()
                                .pl(indent)
                                .pr(px(8.))
                                .gap(px(8.))
                                .items_center()
                                .rounded(px(6.))
                                .text_size(px(12.))
                                .text_color(t::fg2())
                                .hover(|s| s.bg(t::bg3()).text_color(t::fg()))
                                .active(|a| a.bg(t::bg4()).text_color(t::fg()))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.context_menu = None;
                                    this.move_note_to_folder(&nid, target_f.clone(), cx);
                                }))
                                .child(Icon::new(IconName::Folder).xsmall().text_color(t::fg3()))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(format!("移到 {}", f.name)),
                                )
                                .into_any_element()
                        })
                        .collect();
                    if !other_folders.is_empty() {
                        rows.push(div().h(px(1.)).my(px(3.)).bg(t::line()).into_any_element());
                        rows.push(
                            div()
                                .px(px(10.))
                                .py(px(2.))
                                .text_size(px(11.))
                                .text_color(t::fg3())
                                .child("移动到文件夹")
                                .into_any_element(),
                        );
                        rows.push(
                            div()
                                .id("ctx-move-scroll")
                                .w_full()
                                .max_h(px(148.))
                                .overflow_y_scrollbar()
                                .child(
                                    v_flex()
                                        .w_full()
                                        .pr(px(12.))
                                        .gap(px(2.))
                                        .children(other_folders),
                                )
                                .into_any_element(),
                        );
                    }
                    rows.push(div().h(px(1.)).my(px(3.)).bg(t::line()).into_any_element());
                    rows.push(
                        h_flex()
                            .id("ctx-delete")
                            .h(px(30.))
                            .px(px(10.))
                            .gap(px(8.))
                            .items_center()
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .text_color(t::red())
                            .hover(|s| s.bg(t::red_bg()))
                            .active(|a| a.bg(t::red_bg_hover()))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request_delete_note(id_del.clone(), title_del.clone(), cx);
                            }))
                            .child(Icon::new(IconName::Delete).xsmall().text_color(t::red()))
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
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::fg())
                        .hover(|s| s.bg(t::bg3()))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.context_menu = None;
                            this.create_new_note(None, None, Some(p_note.clone()), window, cx);
                        }))
                        .child(Icon::new(IconName::File).xsmall().text_color(t::amber()))
                        .child("在此新建笔记")
                        .into_any_element(),
                );
                rows.push(
                    h_flex()
                        .id("ctx-f-sub")
                        .h(px(30.))
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::fg())
                        .hover(|s| s.bg(t::bg3()))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.context_menu = None;
                            this.open_folder_dialog(
                                FolderDialogMode::Create(p_sub.clone()),
                                window,
                                cx,
                            );
                        }))
                        .child(Icon::new(IconName::Plus).xsmall().text_color(t::amber()))
                        .child("新建子文件夹")
                        .into_any_element(),
                );
                rows.push(
                    h_flex()
                        .id("ctx-f-top")
                        .h(px(30.))
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::fg2())
                        .hover(|s| s.bg(t::bg3()).text_color(t::fg()))
                        .active(|a| a.bg(t::bg4()).text_color(t::fg()))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.context_menu = None;
                            this.open_folder_dialog(
                                FolderDialogMode::Create(String::new()),
                                window,
                                cx,
                            );
                        }))
                        .child(Icon::new(IconName::Folder).xsmall().text_color(t::fg3()))
                        .child("新建顶级文件夹")
                        .into_any_element(),
                );
                rows.push(div().h(px(1.)).my(px(3.)).bg(t::line()).into_any_element());
                rows.push(
                    h_flex()
                        .id("ctx-f-ren")
                        .h(px(30.))
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::fg())
                        .hover(|s| s.bg(t::bg3()))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.context_menu = None;
                            this.open_folder_dialog(
                                FolderDialogMode::Rename(p_ren.clone()),
                                window,
                                cx,
                            );
                        }))
                        .child(
                            div()
                                .w(px(14.))
                                .text_size(px(12.))
                                .text_color(t::fg3())
                                .child("✎"),
                        )
                        .child("重命名文件夹")
                        .into_any_element(),
                );
                if can_del {
                    rows.push(
                        h_flex()
                            .id("ctx-f-del")
                            .h(px(30.))
                            .px(px(10.))
                            .gap(px(8.))
                            .items_center()
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .text_color(t::red())
                            .hover(|s| s.bg(t::red_bg()))
                            .active(|a| a.bg(t::red_bg_hover()))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request_delete_folder(p_del.clone(), cx);
                            }))
                            .child(Icon::new(IconName::Delete).xsmall().text_color(t::red()))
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
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::fg())
                        .hover(|s| s.bg(t::bg3()))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.context_menu = None;
                            this.open_folder_dialog(
                                FolderDialogMode::Create(String::new()),
                                window,
                                cx,
                            );
                        }))
                        .child(Icon::new(IconName::Plus).xsmall().text_color(t::amber()))
                        .child("新建文件夹")
                        .into_any_element(),
                );
            }
            ContextMenuKind::Tag { name } => {
                let t_ren = name.clone();
                let t_del = name.clone();
                rows.push(
                    h_flex()
                        .id("ctx-t-new")
                        .h(px(30.))
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::fg())
                        .hover(|s| s.bg(t::bg3()))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.context_menu = None;
                            this.open_tag_dialog(TagDialogMode::AddToActive, window, cx);
                        }))
                        .child(Icon::new(IconName::Plus).xsmall().text_color(t::amber()))
                        .child("新建标签")
                        .into_any_element(),
                );
                rows.push(
                    h_flex()
                        .id("ctx-t-ren")
                        .h(px(30.))
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::fg())
                        .hover(|s| s.bg(t::bg3()))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.context_menu = None;
                            this.open_tag_dialog(
                                TagDialogMode::RenameGlobal(t_ren.clone()),
                                window,
                                cx,
                            );
                        }))
                        .child(
                            div()
                                .w(px(14.))
                                .text_size(px(12.))
                                .text_color(t::fg3())
                                .child("✎"),
                        )
                        .child("重命名标签")
                        .into_any_element(),
                );
                rows.push(div().h(px(1.)).my(px(3.)).bg(t::line()).into_any_element());
                rows.push(
                    h_flex()
                        .id("ctx-t-del")
                        .h(px(30.))
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::red())
                        .hover(|s| s.bg(t::red_bg()))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.request_delete_tag(t_del.clone(), cx);
                        }))
                        .child(Icon::new(IconName::Delete).xsmall().text_color(t::red()))
                        .child("删除标签")
                        .into_any_element(),
                );
            }
            ContextMenuKind::TagSection => {
                rows.push(
                    h_flex()
                        .id("ctx-ts-new")
                        .h(px(30.))
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .text_size(px(12.5))
                        .text_color(t::fg())
                        .hover(|s| s.bg(t::bg3()))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.context_menu = None;
                            this.open_tag_dialog(TagDialogMode::AddToActive, window, cx);
                        }))
                        .child(Icon::new(IconName::Plus).xsmall().text_color(t::amber()))
                        .child("新建标签")
                        .into_any_element(),
                );
            }
        }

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
                            .on_mouse_move(|_, _, cx| cx.stop_propagation())
                    })
                    .child(
                        v_flex()
                            .id("ctx-panel")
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
                                    .on_scroll(|_, _, cx| cx.stop_propagation())
                            })
                            .children(rows)
                            .with_animation(
                                anim_id,
                                Animation::new(Duration::from_millis(if closing {
                                    140
                                } else {
                                    160
                                }))
                                .with_easing(ease_out_cubic),
                                move |el, d| {
                                    if closing {
                                        let k = 1.0 - d;
                                        el.opacity(k).mt(px(d * -6.0))
                                    } else {
                                        el.opacity(d).mt(px((1.0 - d) * -6.0))
                                    }
                                },
                            ),
                    ),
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
        } else if let Some(ref d) = self.closing_folder_dropdown {
            (d, true)
        } else {
            return None;
        };
        let cur_folder = self.active_note.as_ref()?.folder.clone();
        let bounds = window.viewport_size();
        let menu_w = px(236.);
        let menu_h = px(280.);
        let left = (dd.position.x - px(24.))
            .max(px(12.))
            .min((bounds.width - menu_w - px(12.)).max(px(12.)));
        let top = (dd.position.y + px(18.))
            .min((bounds.height - menu_h - px(12.)).max(px(48.)));

        let rows: Vec<AnyElement> = self
            .ordered_folders()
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
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_folder_dropdown(cx);
                        this.move_active_to_folder(target_f.clone(), cx);
                    }))
                    .child(
                        Icon::new(IconName::Folder)
                            .xsmall()
                            .text_color(if is_cur { t::amber() } else { t::fg3() }),
                    )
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
                                        .pr(px(14.))
                                        .gap(px(2.))
                                        .children(rows),
                                ),
                        )
                        .child(
                            div()
                                .p(px(5.))
                                .border_t_1()
                                .border_color(t::line())
                                .child(
                                    h_flex()
                                        .id("fdd-new-folder")
                                        .h(px(30.))
                                        .px(px(10.))
                                        .gap(px(8.))
                                        .items_center()
                                        .rounded(px(6.))
                                        .text_size(px(12.5))
                                        .text_color(t::amber())
                                        .hover(|s| s.bg(t::amber_bg()))
                                        .active(|a| a.bg(t::amber_bg_hover()))
                                        .cursor_pointer()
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
                            Animation::new(Duration::from_millis(if closing { 150 } else { 200 }))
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
