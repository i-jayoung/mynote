//! Modal overlays: Command Palette, Quick Capture, Folder/Tag dialogs, and Delete Confirmation.

use super::MyNoteApp;
use super::helpers::Pressable as _;
use super::helpers::{FormInput, ease_out_cubic, kbd_chip};
use super::state::{
    ActiveOverlay, CryptoDialogMode, DeleteTarget, FolderDialogMode, SettingsTab, TagDialogMode,
};
use crate::theme as t;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt, AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, deferred, div, px,
};
use gpui_component::input::Textarea;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{FocusTrapElement, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as LucideIcon;
use std::time::Duration;

pub(super) fn library_modal_size(window: &Window) -> gpui::Size<gpui::Pixels> {
    let viewport = window.viewport_size();
    gpui::size(
        (viewport.width - px(40.)).clamp(px(0.), px(850.)),
        (viewport.height - px(70.)).clamp(px(0.), px(540.)),
    )
}

impl MyNoteApp {
    pub(super) fn empty_library_panel(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
        icon: LucideIcon,
        heading: &'static str,
        title: &'static str,
        help: &'static str,
    ) -> impl IntoElement + use<> {
        let size = library_modal_size(window);
        v_flex()
            .w(size.width.min(px(460.)))
            .max_h(size.height)
            .rounded(px(13.))
            .border_1()
            .border_color(t::line2())
            .bg(t::bg2())
            .overflow_hidden()
            .child(
                h_flex()
                    .px(px(18.))
                    .py(px(12.))
                    .border_b_1()
                    .border_color(t::line())
                    .items_center()
                    .justify_between()
                    .text_size(px(14.))
                    .text_color(t::fg())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(heading)
                    .child(
                        div()
                            .id("empty-close")
                            .pressable()
                            .p(px(6.))
                            .rounded(px(6.))
                            .text_color(t::fg2())
                            .hover(|s| s.bg(t::bg4()))
                            .child(Icon::new(LucideIcon::X).small())
                            .on_click(cx.listener(|a, _, _, cx| a.close_overlay(cx))),
                    ),
            )
            .child(
                v_flex()
                    .px(px(20.))
                    .py(px(28.))
                    .items_center()
                    .gap(px(9.))
                    .child(
                        div()
                            .p(px(12.))
                            .rounded(px(14.))
                            .bg(if matches!(icon, LucideIcon::ClipboardCheck) {
                                t::violet_bg()
                            } else {
                                t::amber_bg()
                            })
                            .text_color(if matches!(icon, LucideIcon::ClipboardCheck) {
                                t::violet()
                            } else {
                                t::amber()
                            })
                            .child(Icon::new(icon).size(px(24.))),
                    )
                    .child(
                        div()
                            .mt(px(4.))
                            .text_size(px(16.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t::fg())
                            .child(title),
                    )
                    .child(
                        div()
                            .text_center()
                            .text_size(px(13.))
                            .text_color(t::fg2())
                            .child(help),
                    ),
            )
    }

    pub(super) fn render_overlay(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (target_overlay, closing) = if self.overlay != ActiveOverlay::None {
            (&self.overlay, false)
        } else {
            (self.closing_overlay.as_ref()?, true)
        };

        let content: AnyElement = match target_overlay {
            ActiveOverlay::None => return None,
            ActiveOverlay::Todo => self.todo_modal(cx).into_any_element(),
            ActiveOverlay::Assets => self.asset_modal(window, cx).into_any_element(),
            ActiveOverlay::Table => self.table_modal(window, cx).into_any_element(),
            ActiveOverlay::Reviews => self.review_modal(window, cx).into_any_element(),
            ActiveOverlay::History => self.history_modal(window, cx).into_any_element(),
            ActiveOverlay::Palette => self.render_palette_modal(window, cx).into_any_element(),
            ActiveOverlay::LinkNote => self.render_link_note_modal(window, cx).into_any_element(),
            ActiveOverlay::QuickCapture => self.render_capture_modal(cx).into_any_element(),
            ActiveOverlay::FolderDialog { mode } => {
                self.render_folder_modal(mode, cx).into_any_element()
            }
            ActiveOverlay::TagDialog { mode } => self.render_tag_modal(mode, cx).into_any_element(),
            ActiveOverlay::CryptoDialog { mode } => {
                self.render_crypto_modal(mode, cx).into_any_element()
            }
            ActiveOverlay::ConfirmDelete(target) => self
                .render_confirm_delete_modal(target, cx)
                .into_any_element(),
            ActiveOverlay::ConfirmBackup | ActiveOverlay::BackupExitFailed => {
                self.render_backup_confirmation(cx).into_any_element()
            }
            ActiveOverlay::ConfirmClose => self.render_confirm_close_modal(cx).into_any_element(),
            ActiveOverlay::Settings(tab) => self
                .render_settings_modal(*tab, window, cx)
                .into_any_element(),
        };

        let anim_id: SharedString = format!("overlay-anim-{}", self.overlay_seq).into();
        let bg_anim_id: SharedString = format!("overlay-bg-{}", self.overlay_seq).into();
        let card_dur = if matches!(target_overlay, ActiveOverlay::Todo) {
            160
        } else if closing {
            170
        } else {
            240
        };
        let bg_dur = if closing { 160 } else { 180 };
        // Command Palette stays anchored near the upper third (Spotlight style) so dynamic search
        // results grow downward without jumping; all other dialogs center cleanly in the viewport.
        let is_palette = matches!(
            target_overlay,
            ActiveOverlay::Palette | ActiveOverlay::LinkNote
        );
        let palette_top_pad = (window.viewport_size().height * 0.14).clamp(px(56.), px(110.));

        let card = div().id("overlay-card-wrap");
        #[cfg(all(test, windows))]
        let card = card.track_scroll(&self.tab_ui.modal_bounds);
        Some(
            deferred(
                div()
                    .id("overlay-backdrop")
                    .absolute()
                    .inset_0()
                    .bg(t::backdrop())
                    .flex()
                    .justify_center()
                    .when(is_palette, |s| s.items_start().pt(palette_top_pad))
                    .when(!is_palette, |s| s.items_center().p(px(16.)))
                    .when(!closing, |s| {
                        s.occlude()
                            .cursor_default()
                            .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_overlay(cx);
                            }))
                            .on_scroll(|_, _, cx| cx.stop_propagation())
                            .on_mouse_move(|_, _, cx| cx.stop_propagation())
                    })
                    .child(
                        card.when(!closing, |s| {
                            s.occlude()
                                .cursor_default()
                                .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .on_scroll(|_, _, cx| cx.stop_propagation())
                        })
                        .child(content)
                        .with_animation(
                            anim_id,
                            Animation::new(Duration::from_millis(card_dur))
                                .with_easing(ease_out_cubic),
                            move |el, delta| {
                                if closing {
                                    let k = 1.0 - delta;
                                    let dy = if is_palette {
                                        delta * -18.0
                                    } else {
                                        delta * 10.0
                                    };
                                    el.opacity(k).mt(px(dy))
                                } else {
                                    let dy = if is_palette {
                                        (1.0 - delta) * -22.0
                                    } else {
                                        (1.0 - delta) * 14.0
                                    };
                                    el.opacity(delta).mt(px(dy))
                                }
                            },
                        ),
                    )
                    .tab_group()
                    .focus_trap("modal-tab-scope", &self.overlay_focus)
                    .with_animation(
                        bg_anim_id,
                        Animation::new(Duration::from_millis(bg_dur)).with_easing(ease_out_cubic),
                        move |el, delta| el.opacity(if closing { 1.0 - delta } else { delta }),
                    ),
            )
            .with_priority(20)
            .into_any_element(),
        )
    }

    fn render_link_note_modal(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let q = self.link_picker_input.read(cx).value().trim().to_string();
        let matches = self.linkable_notes(&q);
        let linked = self.linked_note_ids();
        let list_max_h = (window.viewport_size().height * 0.54).clamp(px(180.), px(420.));

        let note_rows: Vec<AnyElement> = matches
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let target = n.clone();
                let path = super::knowledge::wiki_path(n);
                let is_linked = linked.contains(&n.id);
                let title = if n.title.trim().is_empty() {
                    "无标题".to_string()
                } else {
                    n.title.clone()
                };
                h_flex()
                    .id(("link-pick-note", i))
                    .h(px(38.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .gap(px(10.))
                    .items_center()
                    .rounded(px(7.))
                    .hover(|s| s.bg(t::bg3()))
                    .active(|a| a.bg(t::bg4()))
                    .pressable()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_overlay(cx);
                        this.insert_internal_note_link(&target, window, cx);
                    }))
                    .child(
                        Icon::new(LucideIcon::Link)
                            .xsmall()
                            .text_color(if is_linked { t::teal() } else { t::amber() }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(13.))
                            .text_color(t::fg())
                            .child(title),
                    )
                    .when(is_linked, |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(t::teal_bg())
                                .text_size(px(10.5))
                                .text_color(t::teal())
                                .child("已关联"),
                        )
                    })
                    .child(
                        div()
                            .max_w(px(210.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(11.5))
                            .text_color(t::fg3())
                            .child(format!("[[{path}]]")),
                    )
                    .into_any_element()
            })
            .collect();

        v_flex()
            .w(px(560.))
            .rounded(px(12.))
            .bg(t::bg2())
            .border_1()
            .border_color(t::line2())
            .overflow_hidden()
            .child(
                h_flex()
                    .px(px(14.))
                    .pt(px(12.))
                    .pb(px(8.))
                    .gap(px(8.))
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap(px(7.))
                            .items_center()
                            .child(Icon::new(LucideIcon::Link).xsmall().text_color(t::amber()))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t::fg())
                                    .child("关联内部笔记"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(t::fg3())
                            .child("选择笔记插入 [[路径]] 双向链接 · Enter 确认"),
                    ),
            )
            .child(
                div()
                    .px(px(12.))
                    .pb(px(10.))
                    .border_b_1()
                    .border_color(t::line())
                    .child(self.smooth_input(
                        &self.link_picker_input,
                        FormInput::new(&self.link_picker_input),
                    )),
            )
            .child(
                div()
                    .id("link-pick-scroll")
                    .max_h(list_max_h)
                    .overflow_y_scrollbar()
                    .child(
                        v_flex()
                            .w_full()
                            .pl(px(6.))
                            .pr(px(super::SCROLL_GUTTER))
                            .py(px(6.))
                            .gap(px(2.))
                            .when(note_rows.is_empty(), |col| {
                                col.child(
                                    v_flex()
                                        .py(px(28.))
                                        .items_center()
                                        .gap(px(5.))
                                        .text_size(px(12.5))
                                        .text_color(t::fg3())
                                        .child(if q.is_empty() {
                                            "暂无可关联的其他普通笔记"
                                        } else {
                                            "没有找到匹配的笔记"
                                        })
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(t::fg3().opacity(0.75))
                                                .child("提示：单篇加密笔记不参与双向链接索引"),
                                        ),
                                )
                            })
                            .when(!note_rows.is_empty(), |col| col.children(note_rows)),
                    ),
            )
    }

    fn render_palette_modal(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let q = self.palette_input.read(cx).value().trim().to_string();
        let matches = self.palette_matching_notes(&q);

        let note_rows: Vec<AnyElement> = matches
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let id = n.id.clone();
                h_flex()
                    .id(("pal-note", i))
                    .h(px(36.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .gap(px(10.))
                    .items_center()
                    .rounded(px(7.))
                    .hover(|s| s.bg(t::bg3()))
                    .active(|a| a.bg(t::bg4()))
                    .pressable()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_overlay(cx);
                        this.open_search_result(id.clone(), false, window, cx);
                    }))
                    .child(Icon::new(IconName::File).xsmall().text_color(t::amber()))
                    .child(div().flex_1().text_size(px(13.)).text_color(t::fg()).child(
                        if n.title.is_empty() {
                            "无标题".to_string()
                        } else {
                            n.title.clone()
                        },
                    ))
                    .when_some(
                        self.search.snippet(&n.id, &q.to_lowercase()),
                        |row, snippet| {
                            row.child(
                                div()
                                    .max_w(px(245.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(11.5))
                                    .text_color(t::amber())
                                    .child(snippet),
                            )
                        },
                    )
                    .child(
                        div()
                            .max_w(px(100.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(11.5))
                            .text_color(t::fg3())
                            .child(self.folder_names.label(&n.folder)),
                    )
                    .into_any_element()
            })
            .collect();

        type CommandAction = Box<dyn Fn(&mut MyNoteApp, &mut Window, &mut Context<MyNoteApp>)>;
        let cmd_row = |id: &'static str,
                       label: &'static str,
                       shortcut: &str,
                       on_click: CommandAction,
                       cx: &mut Context<Self>| {
            h_flex()
                .id(id)
                .h(px(34.))
                .flex_shrink_0()
                .px(px(12.))
                .gap(px(10.))
                .items_center()
                .rounded(px(7.))
                .hover(|s| s.bg(t::bg3()))
                .active(|a| a.bg(t::bg4()))
                .pressable()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close_overlay(cx);
                    on_click(this, window, cx);
                }))
                .child(
                    Icon::new(IconName::ChevronRight)
                        .xsmall()
                        .text_color(t::fg3()),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(px(13.))
                        .text_color(t::fg2())
                        .child(label),
                )
                .when(!shortcut.is_empty(), |s| s.child(kbd_chip(shortcut)))
        };

        let vp = window.viewport_size();
        let pal_w = (vp.width - px(32.)).min(px(580.)).max(px(300.));
        let pal_max_h = (vp.height - px(180.)).min(px(380.)).max(px(160.));

        v_flex()
            .w(pal_w)
            .rounded(px(12.))
            .bg(t::bg2())
            .border_1()
            .border_color(t::line2())
            .overflow_hidden()
            .child(
                div().p(px(12.)).border_b_1().border_color(t::line()).child(
                    self.smooth_input(&self.palette_input, FormInput::new(&self.palette_input)),
                ),
            )
            .child(
                div()
                    .id("pal-scroll")
                    .max_h(pal_max_h)
                    .overflow_y_scrollbar()
                    .child(
                        v_flex()
                            .w_full()
                            .pl(px(6.))
                            .pr(px(super::SCROLL_GUTTER))
                            .py(px(6.))
                            .gap(px(2.))
                            .when(!note_rows.is_empty(), |s| {
                                let res_anim_id: SharedString =
                                    format!("pal-res-{}", q.len()).into();
                                s.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(10.))
                                        .py(px(4.))
                                        .text_size(px(11.5))
                                        .text_color(t::fg3())
                                        .child("笔记"),
                                )
                                .child(
                                    v_flex()
                                        .w_full()
                                        .gap(px(2.))
                                        .children(note_rows)
                                        .with_animation(
                                            res_anim_id,
                                            Animation::new(Duration::from_millis(160))
                                                .with_easing(ease_out_cubic),
                                            |el, d| el.opacity(0.4 + 0.6 * d),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(10.))
                                    .pt(px(8.))
                                    .pb(px(4.))
                                    .text_size(px(11.5))
                                    .text_color(t::fg3())
                                    .child("命令"),
                            )
                            .child(cmd_row(
                                "cmd-new",
                                "新建笔记",
                                &mynote_core::format_shortcut_display(
                                    &self.config.shortcuts.new_note,
                                ),
                                Box::new(|t, w, cx| t.create_new_note(None, None, None, w, cx)),
                                cx,
                            ))
                            .child(cmd_row(
                                "cmd-encrypt",
                                "加密 / 锁定当前笔记",
                                &mynote_core::format_shortcut_display(
                                    &self.config.shortcuts.encrypt_note,
                                ),
                                Box::new(|t, w, cx| t.trigger_encrypt_or_lock_active(w, cx)),
                                cx,
                            ))
                            .child(cmd_row(
                                "cmd-folder",
                                "新建文件夹",
                                "",
                                Box::new(|t, w, cx| {
                                    t.open_folder_dialog(
                                        FolderDialogMode::Create(String::new()),
                                        w,
                                        cx,
                                    )
                                }),
                                cx,
                            ))
                            .child(cmd_row(
                                "cmd-mcp",
                                "打开 AI 与 MCP 设置",
                                "",
                                Box::new(|t, _, cx| t.open_settings(SettingsTab::Mcp, cx)),
                                cx,
                            ))
                            .child(cmd_row(
                                "cmd-sim",
                                "模拟 AI 写入一条笔记",
                                "",
                                Box::new(|t, _, cx| {
                                    if let Err(e) = t.backend.simulate_api_write() {
                                        t.show_toast(e.to_string(), true, cx);
                                    } else {
                                        t.refresh_vault_data(cx);
                                    }
                                }),
                                cx,
                            )),
                    ),
            )
    }

    fn render_capture_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w(px(540.))
            .rounded(px(12.))
            .bg(t::bg2())
            .border_1()
            .border_color(t::line2())
            .overflow_hidden()
            .child(
                h_flex()
                    .px(px(16.))
                    .pt(px(14.))
                    .pb(px(8.))
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t::amber())
                            .child("⚡ 快速记录"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(t::fg3())
                            .child("存入「默认文件夹」"),
                    ),
            )
            .child(
                div()
                    .relative()
                    .h(px(150.))
                    .w_full()
                    .child(
                        Textarea::new(&self.capture_input)
                            .appearance(false)
                            .bordered(false)
                            .pl(px(14.))
                            .pr(px(16.))
                            .pb(px(10.))
                            .h_full(),
                    )
                    .children(self.caret_for(&self.capture_input)),
            )
            .child(
                h_flex()
                    .px(px(16.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(t::line())
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(px(11.5))
                            .text_color(t::fg3())
                            .child(format!(
                                "{} 保存 · Esc 取消",
                                mynote_core::format_shortcut_display("secondary-enter")
                            )),
                    )
                    .children([false, true].map(|save| {
                        let (id, label) = if save {
                            ("btn-cap-save", "保存笔记")
                        } else {
                            ("capture-today", "追加到今日")
                        };
                        super::helpers::action_btn(id, label, save)
                            .h(px(30.))
                            .py(px(0.))
                            .px(px(13.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.5))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if save {
                                    this.save_quick_capture(window, cx);
                                } else {
                                    this.append_today(window, cx);
                                }
                            }))
                    })),
            )
    }

    fn render_folder_modal(
        &self,
        mode: &FolderDialogMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (title, desc) = match mode {
            FolderDialogMode::Create(p) if p.is_empty() => (
                "新建文件夹".to_string(),
                "支持多级路径，例如「工作/项目A」。",
            ),
            FolderDialogMode::Create(p) => (
                format!("在「{}」下新建子文件夹", self.folder_names.label(p)),
                "直接输入子文件夹名称即可（自动归属到该父文件夹下）。",
            ),
            FolderDialogMode::Rename(old) => (
                format!("重命名「{}」", self.folder_names.label(old)),
                "输入新的文件夹路径：",
            ),
        };

        v_flex()
            .w(px(420.))
            .p(px(20.))
            .gap(px(12.))
            .rounded(px(12.))
            .bg(t::bg2())
            .border_1()
            .border_color(t::line2())
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t::fg())
                    .child(title),
            )
            .child(div().text_size(px(12.5)).text_color(t::fg3()).child(desc))
            .child(self.smooth_input(
                &self.folder_input,
                FormInput::new(&self.folder_input).small(),
            ))
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(4.))
                    .child(
                        div()
                            .id("fd-cancel")
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(7.))
                            .bg(t::bg3())
                            .border_1()
                            .border_color(t::line2())
                            .text_size(px(12.5))
                            .text_color(t::fg2())
                            .hover(|h| h.bg(t::bg4()).border_color(t::fg3()).text_color(t::fg()))
                            .active(|a| a.bg(t::bg2()))
                            .pressable()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_overlay(cx);
                            }))
                            .child("取消"),
                    )
                    .child(
                        div()
                            .id("fd-ok")
                            .px(px(14.))
                            .py(px(6.))
                            .rounded(px(7.))
                            .bg(t::amber())
                            .text_size(px(12.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t::bg0())
                            .hover(|h| h.bg(t::amber_hover()))
                            .active(|a| a.bg(t::amber_active()))
                            .pressable()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_folder_dialog(window, cx);
                            }))
                            .child("确定"),
                    ),
            )
    }

    fn render_tag_modal(&self, mode: &TagDialogMode, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, desc) = match mode {
            TagDialogMode::RenameGlobal(old) => (
                format!("重命名标签 #{}", old),
                "将同步更新所有包含该标签的笔记。",
            ),
        };

        v_flex()
            .w(px(400.))
            .p(px(20.))
            .gap(px(12.))
            .rounded(px(12.))
            .bg(t::bg2())
            .border_1()
            .border_color(t::line2())
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t::fg())
                    .child(title),
            )
            .child(div().text_size(px(12.5)).text_color(t::fg3()).child(desc))
            .child(self.smooth_input(
                &self.tag_modal_input,
                FormInput::new(&self.tag_modal_input).small(),
            ))
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(4.))
                    .child(
                        div()
                            .id("td-cancel")
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(7.))
                            .bg(t::bg3())
                            .border_1()
                            .border_color(t::line2())
                            .text_size(px(12.5))
                            .text_color(t::fg2())
                            .hover(|h| h.bg(t::bg4()).border_color(t::fg3()).text_color(t::fg()))
                            .active(|a| a.bg(t::bg2()))
                            .pressable()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_overlay(cx);
                            }))
                            .child("取消"),
                    )
                    .child(
                        div()
                            .id("td-ok")
                            .px(px(14.))
                            .py(px(6.))
                            .rounded(px(7.))
                            .bg(t::amber())
                            .text_size(px(12.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t::bg0())
                            .hover(|h| h.bg(t::amber_hover()))
                            .active(|a| a.bg(t::amber_active()))
                            .pressable()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_tag_dialog(window, cx);
                            }))
                            .child("确定"),
                    ),
            )
    }

    fn render_crypto_modal(
        &self,
        mode: &CryptoDialogMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        fn display_name(t: &str) -> &str {
            if t.is_empty() { "无标题" } else { t }
        }
        let (title, desc, confirm_label, show_confirm, show_confirm2) = match mode {
            CryptoDialogMode::Encrypt { title, .. } => (
                format!("加密笔记「{}」", display_name(title)),
                "正文将在本地加密保存。请牢记密码，忘记后无法恢复内容。",
                "确认加密",
                true,
                false,
            ),
            CryptoDialogMode::DecryptRemove { title, .. } => (
                format!("取消加密「{}」", display_name(title)),
                "验证当前密码后，将永久解密并以普通 Markdown 格式保存。",
                "确认取消加密",
                false,
                false,
            ),
            CryptoDialogMode::ChangePassword { title, .. } => (
                format!("修改密码「{}」", display_name(title)),
                "输入当前密码与新密码，将使用新密码重新加密笔记正文。",
                "确认修改",
                true,
                true,
            ),
        };

        v_flex()
            .w(px(430.))
            .p(px(22.))
            .gap(px(12.))
            .rounded(px(12.))
            .bg(t::bg2())
            .border_1()
            .border_color(t::line2())
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t::fg())
                    .child(title),
            )
            .child(div().text_size(px(12.5)).text_color(t::fg3()).child(desc))
            .child(
                self.smooth_input(
                    &self.crypto_pass_input,
                    FormInput::new(&self.crypto_pass_input)
                        .small()
                        .mask_toggle(),
                ),
            )
            .when(show_confirm, |s| {
                s.child(
                    self.smooth_input(
                        &self.crypto_confirm_input,
                        FormInput::new(&self.crypto_confirm_input)
                            .small()
                            .mask_toggle(),
                    ),
                )
            })
            .when(show_confirm2, |s| {
                s.child(
                    self.smooth_input(
                        &self.crypto_confirm2_input,
                        FormInput::new(&self.crypto_confirm2_input)
                            .small()
                            .mask_toggle(),
                    ),
                )
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(4.))
                    .child(
                        div()
                            .id("cr-cancel")
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(7.))
                            .bg(t::bg3())
                            .border_1()
                            .border_color(t::line2())
                            .text_size(px(12.5))
                            .text_color(t::fg2())
                            .hover(|h| h.bg(t::bg4()).border_color(t::fg3()).text_color(t::fg()))
                            .active(|a| a.bg(t::bg2()))
                            .pressable()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_overlay(cx);
                            }))
                            .child("取消"),
                    )
                    .child(
                        div()
                            .id("cr-ok")
                            .px(px(14.))
                            .py(px(6.))
                            .rounded(px(7.))
                            .bg(t::amber())
                            .text_size(px(12.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t::bg0())
                            .hover(|h| h.bg(t::amber_hover()))
                            .active(|a| a.bg(t::amber_active()))
                            .pressable()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_crypto_dialog(window, cx);
                            }))
                            .child(confirm_label),
                    ),
            )
    }

    fn render_confirm_close_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w(px(440.))
            .p(px(22.))
            .gap(px(12.))
            .rounded(px(12.))
            .bg(t::bg2())
            .border_1()
            .border_color(t::line2())
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t::fg())
                    .child("关闭 MyNote？"),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(t::fg2())
                    .child(if cfg!(target_os = "macos") {
                        "隐藏到顶部菜单栏后，全局快捷键、本地 API 和 MCP 服务将继续在后台运行；点击顶部菜单栏图标或程序坞图标可随时恢复窗口。"
                    } else {
                        "最小化到系统托盘后，全局快捷键、本地 API 和 MCP 服务将继续在后台运行；点击右下角托盘图标可随时恢复窗口。"
                    }),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(8.))
                    .child(
                        div()
                            .id("close-cancel")
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(7.))
                            .bg(t::bg3())
                            .border_1()
                            .border_color(t::line2())
                            .text_size(px(12.5))
                            .text_color(t::fg2())
                            .hover(|s| s.bg(t::bg4()).border_color(t::fg3()).text_color(t::fg()))
                            .active(|a| a.bg(t::bg2()))
                            .pressable()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_overlay(cx);
                            }))
                            .child("取消"),
                    )
                    .child(
                        div()
                            .id("close-tray")
                            .px(px(14.))
                            .py(px(6.))
                            .rounded(px(7.))
                            .bg(t::amber())
                            .text_size(px(12.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t::bg0())
                            .hover(|h| h.bg(t::amber_hover()))
                            .active(|a| a.bg(t::amber_active()))
                            .pressable()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.minimize_to_tray(window, cx);
                            }))
                            .child(if cfg!(target_os = "macos") {
                                "隐藏到菜单栏"
                            } else {
                                "最小化到托盘"
                            }),
                    )
                    .child(
                        div()
                            .id("close-quit")
                            .px(px(13.))
                            .py(px(6.))
                            .rounded(px(7.))
                            .bg(t::red())
                            .text_size(px(12.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t::fg())
                            .hover(|h| h.bg(t::red_hover()))
                            .active(|a| a.bg(t::red_active()))
                            .pressable()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.quit_app(cx);
                            }))
                            .child("退出程序"),
                    ),
            )
    }

    fn render_confirm_delete_modal(
        &self,
        target: &DeleteTarget,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (title, desc) = match target {
            DeleteTarget::Note { title, .. } => {
                let name = if title.is_empty() {
                    "无标题"
                } else {
                    title.as_str()
                };
                (
                    format!("确认删除笔记「{}」？", name),
                    "笔记将移入左侧「回收站」，可随时恢复。".to_string(),
                )
            }
            DeleteTarget::PurgeNote { title, .. } => {
                let name = if title.is_empty() {
                    "无标题"
                } else {
                    title.as_str()
                };
                (
                    format!("确认彻底删除「{}」？", name),
                    "该文件将从磁盘永久删除，无法恢复！".to_string(),
                )
            }
            DeleteTarget::Batch(ids) => (
                format!("确认删除 {} 篇笔记？", ids.len()),
                "笔记将移入回收站，可批量恢复。".to_string(),
            ),
            DeleteTarget::EmptyTrash(count) => (
                format!("确认清空回收站（共 {} 篇笔记）？", count),
                "回收站中的所有笔记将被永久删除，无法恢复！".to_string(),
            ),
            DeleteTarget::Folder(path) => (
                format!("确认删除文件夹「{}」？", self.folder_names.label(path)),
                if self.config.secure {
                    "该文件夹将被删除，其中的笔记将移入左侧「回收站」。".to_string()
                } else if cfg!(target_os = "macos") {
                    "该文件夹及其中的所有笔记都将移入废纸篓。".to_string()
                } else {
                    "该文件夹及其中的所有笔记都将移入系统回收站。".to_string()
                },
            ),
            DeleteTarget::Tag(tag) => (
                format!("确认删除标签 #{}？", tag),
                "将从整个笔记库所有包含该标签的笔记中移除，此操作不会删除笔记本身。".to_string(),
            ),
        };

        v_flex()
            .w(px(420.))
            .p(px(22.))
            .gap(px(12.))
            .rounded(px(12.))
            .bg(t::bg2())
            .border_1()
            .border_color(t::line2())
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t::fg())
                    .child(title),
            )
            .child(div().text_size(px(12.5)).text_color(t::fg2()).child(desc))
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(8.))
                    .child(
                        div()
                            .id("del-cancel")
                            .px(px(13.))
                            .py(px(6.))
                            .rounded(px(7.))
                            .bg(t::bg3())
                            .border_1()
                            .border_color(t::line2())
                            .text_size(px(12.5))
                            .text_color(t::fg())
                            .hover(|s| s.bg(t::bg4()).border_color(t::fg3()))
                            .active(|a| a.bg(t::bg2()))
                            .pressable()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_overlay(cx);
                            }))
                            .child("取消"),
                    )
                    .child(
                        div()
                            .id("del-confirm")
                            .px(px(14.))
                            .py(px(6.))
                            .rounded(px(7.))
                            .bg(t::red())
                            .text_size(px(12.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t::fg())
                            .hover(|h| h.bg(t::red_hover()))
                            .active(|a| a.bg(t::red_active()))
                            .pressable()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_delete(window, cx);
                            }))
                            .child("确认删除"),
                    ),
            )
    }
}
