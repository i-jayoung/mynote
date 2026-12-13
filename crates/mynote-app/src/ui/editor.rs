//! Right editor workspace: breadcrumbs, 3-mode switcher (Edit / Split / Preview),
//! Markdown formatting toolbar, title/tags metadata, Rope Textarea, and native Markdown TextView.

use super::helpers::{ease_out_cubic, fmt_date};
use super::state::{CryptoDialogMode, EditorMode, FolderDropdownState, TagDialogMode};
use super::MyNoteApp;
use crate::theme as t;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, Animation, AnimationExt, AnyElement, Context, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, SharedString, SpringAnimation, SpringConfig,
    StatefulInteractiveElement, Styled,
};
use gpui_component::input::{Input, Textarea};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::text::TextView;
use gpui_component::{h_flex, v_flex, Icon, IconName, Sizable as _};
use gpui_kit_assets::IconName as LucideIcon;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Duration;

impl MyNoteApp {
    pub(super) fn render_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let note = self.active_note.as_ref();
        let has_note = note.is_some();
        let in_trash = self.is_trash_view();
        let is_encrypted = note.map(|n| n.encrypted).unwrap_or(false);
        let is_locked = self.is_active_note_locked();

        let mode_index = |m: EditorMode| -> f32 {
            match m {
                EditorMode::Edit => 0.0,
                EditorMode::Split => 1.0,
                EditorMode::Preview => 2.0,
            }
        };
        let seg_w = 48.0_f32;
        let seg_to_x = 2.0 + mode_index(self.mode) * seg_w;

        let seg_btn = |id: &'static str,
                       label: &'static str,
                       target: EditorMode,
                       current: EditorMode,
                       cx: &mut Context<Self>| {
            let on = current == target;
            div()
                .id(id)
                .w(px(seg_w))
                .h(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .text_size(px(12.))
                .when(on, |s| {
                    s.text_color(t::fg()).font_weight(gpui::FontWeight::MEDIUM)
                })
                .when(!on, |s| s.text_color(t::fg3()).hover(|h| h.text_color(t::fg2())))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_editor_mode(target, cx);
                }))
                .child(label)
        };

        let fmt_btn = |id: &'static str,
                       label: &'static str,
                       snippet: &'static str,
                       cx: &mut Context<Self>| {
            div()
                .id(id)
                .px(px(8.))
                .py(px(3.))
                .rounded(px(5.))
                .text_size(px(12.))
                .text_color(t::fg2())
                .hover(|s| s.bg(t::bg3()).text_color(t::fg()))
                .active(|a| a.bg(t::bg4()).text_color(t::amber()))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.insert_markdown_snippet(snippet, window, cx);
                }))
                .child(label)
        };

        let (words, lines) = match note {
            Some(n) => (
                n.body.chars().filter(|c| !c.is_whitespace()).count(),
                n.body.lines().count().max(1),
            ),
            None => (0, 0),
        };

        let md_source: SharedString = note.map(|n| n.body.clone()).unwrap_or_default().into();
        let md_hash = {
            let mut hasher = DefaultHasher::new();
            md_source.as_ref().hash(&mut hasher);
            hasher.finish()
        };
        let md_id: SharedString = format!(
            "md-preview-{}-{:x}",
            note.map(|n| n.id.as_str()).unwrap_or("none"),
            md_hash
        )
        .into();

        v_flex()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .bg(t::bg2())
            .child(
                h_flex()
                    .h(px(46.))
                    .flex_shrink_0()
                    .px(px(16.))
                    .gap(px(10.))
                    .items_center()
                    .border_b_1()
                    .border_color(t::line())
                    .child(
                        div()
                            .id("ed-crumbs")
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(12.5))
                            .text_color(t::fg2())
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .hover(|h| h.text_color(t::fg()))
                            .active(|a| a.text_color(t::amber()))
                            .cursor_pointer()
                            .when_some(note, |s, n| {
                                let fp = n.file_path.clone();
                                s.on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_str(fp.clone(), "文件路径已复制", cx);
                                }))
                                .child(n.rel_path.replace('/', "  ›  "))
                            }),
                    )
                    .child(
                        h_flex()
                            .relative()
                            .p(px(2.))
                            .rounded(px(7.))
                            .bg(t::bg0())
                            .border_1()
                            .border_color(t::line())
                            .child(
                                div()
                                    .absolute()
                                    .top(px(2.))
                                    .w(px(seg_w))
                                    .h(px(24.))
                                    .rounded(px(5.))
                                    .bg(t::bg3())
                                    .with_spring(
                                        "mode-pill-spring",
                                        SpringAnimation::new(SpringConfig::new(480.0, 38.0, 1.0))
                                            .to(px(seg_to_x))
                                            .with_epsilon(0.25),
                                        |el, x| el.left(x),
                                    ),
                            )
                            .child(seg_btn("m-edit", "编辑", EditorMode::Edit, self.mode, cx))
                            .child(seg_btn("m-split", "分栏", EditorMode::Split, self.mode, cx))
                            .child(seg_btn("m-prev", "预览", EditorMode::Preview, self.mode, cx)),
                    )
                    .when(has_note, |s| {
                        let pinned = note.map(|n| n.pinned).unwrap_or(false);
                        let pin_anim_id: SharedString = format!("pin-btn-{}", self.pin_anim_seq).into();
                        s.when(!in_trash, |s2| {
                            s2.child(
                                div()
                                    .id("btn-lock")
                                    .w(px(30.))
                                    .h(px(30.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(7.))
                                    .when(is_encrypted && is_locked, |b| {
                                        b.bg(t::amber_bg())
                                            .text_color(t::amber())
                                            .hover(|h| h.bg(t::amber_bg_hover()))
                                            .active(|a| a.bg(t::bg4()))
                                    })
                                    .when(is_encrypted && !is_locked, |b| {
                                        b.bg(t::teal_bg())
                                            .text_color(t::teal())
                                            .hover(|h| h.bg(t::teal_bg_hover()))
                                            .active(|a| a.bg(t::bg4()))
                                    })
                                    .when(!is_encrypted, |b| {
                                        b.text_color(t::fg3())
                                            .hover(|h| h.bg(t::bg3()).text_color(t::amber()))
                                            .active(|a| a.bg(t::bg4()))
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.trigger_encrypt_or_lock_active(window, cx);
                                    }))
                                    .child(
                                        Icon::new(if is_encrypted && !is_locked {
                                            LucideIcon::LockOpen
                                        } else {
                                            LucideIcon::Lock
                                        })
                                        .xsmall(),
                                    ),
                            )
                        })
                        .when(!in_trash, |s2| {
                            s2.child(
                                div()
                                    .id("btn-pin")
                                    .w(px(30.))
                                    .h(px(30.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(7.))
                                    .when(pinned, |b| {
                                        b.bg(t::amber_bg())
                                            .text_color(t::amber())
                                            .hover(|h| h.bg(t::amber_bg_hover()))
                                            .active(|a| a.bg(t::bg4()))
                                    })
                                    .when(!pinned, |b| {
                                        b.text_color(t::fg3())
                                            .hover(|h| h.bg(t::bg3()).text_color(t::fg()))
                                            .active(|a| a.bg(t::bg4()))
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_pin(cx)))
                                    .child(Icon::new(IconName::Star).xsmall())
                                    .with_animation(
                                        pin_anim_id,
                                        Animation::new(Duration::from_millis(220))
                                            .with_easing(ease_out_cubic),
                                        |el, d| el.opacity(0.55 + 0.45 * d),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .id("btn-focus")
                                .w(px(30.))
                                .h(px(30.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(7.))
                                .when(self.focus_mode, |b| {
                                    b.bg(t::amber_bg())
                                        .text_color(t::amber())
                                        .hover(|h| h.bg(t::amber_bg_hover()))
                                        .active(|a| a.bg(t::bg4()))
                                })
                                .when(!self.focus_mode, |b| {
                                    b.text_color(t::fg3())
                                        .hover(|h| h.bg(t::bg3()).text_color(t::fg()))
                                        .active(|a| a.bg(t::bg4()))
                                })
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_focus_mode(true, cx);
                                }))
                                .child(Icon::new(IconName::Maximize).xsmall()),
                        )
                        .child(
                            div()
                                .id("btn-del")
                                .w(px(30.))
                                .h(px(30.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(7.))
                                .text_color(t::fg3())
                                .hover(|h| h.bg(t::red_bg()).text_color(t::red()))
                                .active(|a| a.bg(t::red_bg_hover()).text_color(t::red()))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _window, cx| {
                                    this.delete_active_note(cx);
                                }))
                                .child(Icon::new(IconName::Delete).xsmall()),
                        )
                    }),
            )
            .when(in_trash && has_note, |s| {
                let nid_res = note.map(|n| n.id.clone()).unwrap_or_default();
                let nid_del = nid_res.clone();
                let ntitle_del = note.map(|n| n.title.clone()).unwrap_or_default();
                s.child(
                    h_flex()
                        .h(px(38.))
                        .flex_shrink_0()
                        .px(px(16.))
                        .gap(px(10.))
                        .items_center()
                        .justify_between()
                        .bg(t::red_bg())
                        .border_b_1()
                        .border_color(t::line())
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(t::fg())
                                .child("此笔记位于回收站中，可恢复到原文件夹或彻底删除。"),
                        )
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .id("trash-restore-btn")
                                        .px(px(10.))
                                        .py(px(4.))
                                        .rounded(px(6.))
                                        .bg(t::teal_bg())
                                        .text_size(px(12.))
                                        .text_color(t::teal())
                                        .hover(|h| h.bg(t::teal_bg_hover()))
                                        .active(|a| a.opacity(0.8))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.restore_trash_note(&nid_res, window, cx);
                                        }))
                                        .child("恢复笔记"),
                                )
                                .child(
                                    div()
                                        .id("trash-purge-btn")
                                        .px(px(10.))
                                        .py(px(4.))
                                        .rounded(px(6.))
                                        .bg(t::red())
                                        .text_size(px(12.))
                                        .text_color(t::fg())
                                        .hover(|h| h.bg(t::red_hover()))
                                        .active(|a| a.bg(t::red_active()))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.request_purge_note(
                                                nid_del.clone(),
                                                ntitle_del.clone(),
                                                cx,
                                            );
                                        }))
                                        .child("彻底删除"),
                                ),
                        ),
                )
            })
            .when(has_note && !in_trash && is_encrypted && !is_locked, |s| {
                let nid_lock = note.map(|n| n.id.clone()).unwrap_or_default();
                let nid_ch = nid_lock.clone();
                let nid_dec = nid_lock.clone();
                let ntitle_ch = note.map(|n| n.title.clone()).unwrap_or_default();
                let ntitle_dec = ntitle_ch.clone();
                s.child(
                    h_flex()
                        .h(px(36.))
                        .flex_shrink_0()
                        .px(px(16.))
                        .gap(px(10.))
                        .items_center()
                        .justify_between()
                        .bg(t::teal_bg())
                        .border_b_1()
                        .border_color(t::line())
                        .child(
                            h_flex()
                                .gap(px(7.))
                                .items_center()
                                .child(
                                    Icon::new(LucideIcon::LockOpen)
                                        .xsmall()
                                        .text_color(t::teal()),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(t::fg())
                                        .child("已临时解锁 · 编辑内容将自动加密保存"),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .id("enc-lock-now")
                                        .px(px(9.))
                                        .py(px(3.))
                                        .rounded(px(6.))
                                        .bg(t::amber())
                                        .text_size(px(11.5))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(t::bg0())
                                        .hover(|h| h.bg(t::amber_hover()))
                                        .active(|a| a.bg(t::amber_active()))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.lock_note(&nid_lock, window, cx);
                                        }))
                                        .child("立即锁定"),
                                )
                                .child(
                                    div()
                                        .id("enc-change-pwd")
                                        .px(px(9.))
                                        .py(px(3.))
                                        .rounded(px(6.))
                                        .bg(t::bg3())
                                        .border_1()
                                        .border_color(t::line2())
                                        .text_size(px(11.5))
                                        .text_color(t::fg2())
                                        .hover(|h| h.bg(t::bg4()).text_color(t::fg()))
                                        .active(|a| a.bg(t::bg2()))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.open_crypto_dialog(
                                                CryptoDialogMode::ChangePassword {
                                                    note_id: nid_ch.clone(),
                                                    title: ntitle_ch.clone(),
                                                },
                                                window,
                                                cx,
                                            );
                                        }))
                                        .child("修改密码"),
                                )
                                .child(
                                    div()
                                        .id("enc-remove")
                                        .px(px(9.))
                                        .py(px(3.))
                                        .rounded(px(6.))
                                        .bg(t::bg3())
                                        .border_1()
                                        .border_color(t::line2())
                                        .text_size(px(11.5))
                                        .text_color(t::fg2())
                                        .hover(|h| h.bg(t::red_bg()).border_color(t::red()).text_color(t::red()))
                                        .active(|a| a.bg(t::red_bg_hover()))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.open_crypto_dialog(
                                                CryptoDialogMode::DecryptRemove {
                                                    note_id: nid_dec.clone(),
                                                    title: ntitle_dec.clone(),
                                                },
                                                window,
                                                cx,
                                            );
                                        }))
                                        .child("取消加密"),
                                ),
                        ),
                )
            })
            .when(
                has_note && !in_trash && !is_locked && self.mode != EditorMode::Preview,
                |s| {
                let fmt_anim_id: SharedString = format!("fmt-bar-{}", self.mode_switch_seq).into();
                s.child(
                    h_flex()
                        .min_h(px(34.))
                        .flex_shrink_0()
                        .flex_wrap()
                        .px(px(16.))
                        .py(px(3.))
                        .gap(px(3.))
                        .items_center()
                        .bg(t::bg1())
                        .border_b_1()
                        .border_color(t::line())
                        .child(fmt_btn("fmt-h2", "H2", "\n## 标题\n", cx))
                        .child(fmt_btn("fmt-h3", "H3", "\n### 小节\n", cx))
                        .child(fmt_btn("fmt-b", "粗体", "**粗体**", cx))
                        .child(fmt_btn("fmt-i", "斜体", "*斜体*", cx))
                        .child(fmt_btn("fmt-s", "删除线", "~~删除线~~", cx))
                        .child(fmt_btn("fmt-c", "代码", "`code`", cx))
                        .child(fmt_btn("fmt-task", "待办", "\n- [ ] 待办事项", cx))
                        .child(fmt_btn("fmt-quote", "引用", "\n> 引用内容\n", cx))
                        .child(fmt_btn("fmt-cb", "代码块", "\n```rust\n\n```\n", cx))
                        .child(fmt_btn(
                            "fmt-tbl",
                            "表格",
                            "\n| 列 1 | 列 2 | 列 3 |\n| --- | --- | --- |\n| 内容 | 内容 | 内容 |\n",
                            cx,
                        ))
                        .child(fmt_btn("fmt-link", "链接", "[链接文字](https://)", cx))
                        .with_animation(
                            fmt_anim_id,
                            Animation::new(Duration::from_millis(200)).with_easing(ease_out_cubic),
                            |el, d| el.opacity(d).mt(px((1.0 - d) * -6.0)),
                        ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .flex()
                    .when(!has_note, |s| {
                        s.items_center().justify_center().child(
                            v_flex()
                                .items_center()
                                .gap(px(12.))
                                .text_color(t::fg3())
                                .child("没有打开的笔记")
                                .child(
                                    div()
                                        .id("ed-empty-new")
                                        .px(px(14.))
                                        .py(px(7.))
                                        .rounded(px(7.))
                                        .bg(t::amber())
                                        .text_color(t::bg0())
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .hover(|h| h.bg(t::amber_hover()))
                                        .active(|a| a.bg(t::amber_active()))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.create_new_note(None, None, None, window, cx);
                                        }))
                                        .child("新建笔记"),
                                ),
                        )
                    })
                    .when_some(note, |s, n| {
                        if is_locked {
                            let nid_dec = n.id.clone();
                            let ntitle_dec = n.title.clone();
                            let display_title = if n.title.is_empty() {
                                "无标题".to_string()
                            } else {
                                n.title.clone()
                            };
                            let lock_anim_id: SharedString =
                                format!("lock-screen-{}", self.note_switch_seq).into();
                            return s.items_center().justify_center().child(
                                v_flex()
                                    .w(px(390.))
                                    .p(px(28.))
                                    .gap(px(14.))
                                    .items_center()
                                    .rounded(px(14.))
                                    .bg(t::bg1())
                                    .border_1()
                                    .border_color(t::line2())
                                    .child(
                                        div()
                                            .w(px(50.))
                                            .h(px(50.))
                                            .rounded(px(99.))
                                            .bg(t::amber_bg())
                                            .border_1()
                                            .border_color(t::amber())
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                Icon::new(LucideIcon::Lock)
                                                    .size(px(22.))
                                                    .text_color(t::amber()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(17.))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(t::fg())
                                            .child(display_title),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(t::fg3())
                                            .child("此笔记已加密保护，请输入密码解锁"),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .mt(px(4.))
                                            .child(
                                                Input::new(&self.unlock_input)
                                                    .small()
                                                    .mask_toggle(),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .gap(px(8.))
                                            .mt(px(4.))
                                            .child(
                                                div()
                                                    .id("btn-unlock-submit")
                                                    .flex_1()
                                                    .h(px(34.))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .rounded(px(8.))
                                                    .bg(t::amber())
                                                    .text_size(px(13.))
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(t::bg0())
                                                    .hover(|h| h.bg(t::amber_hover()))
                                                    .active(|a| a.bg(t::amber_active()))
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.unlock_active_note(window, cx);
                                                        },
                                                    ))
                                                    .child("解锁笔记"),
                                            )
                                            .when(!in_trash, |b| {
                                                b.child(
                                                    div()
                                                        .id("btn-unlock-remove")
                                                        .h(px(34.))
                                                        .px(px(12.))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .rounded(px(8.))
                                                        .bg(t::bg3())
                                                        .border_1()
                                                        .border_color(t::line2())
                                                        .text_size(px(12.5))
                                                        .text_color(t::fg2())
                                                        .hover(|h| {
                                                            h.bg(t::bg4())
                                                                .border_color(t::fg3())
                                                                .text_color(t::fg())
                                                        })
                                                        .active(|a| a.bg(t::bg2()))
                                                        .cursor_pointer()
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.open_crypto_dialog(
                                                                    CryptoDialogMode::DecryptRemove {
                                                                        note_id: nid_dec.clone(),
                                                                        title: ntitle_dec.clone(),
                                                                    },
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .child("取消加密"),
                                                )
                                            }),
                                    )
                                    .with_animation(
                                        lock_anim_id,
                                        Animation::new(Duration::from_millis(220))
                                            .with_easing(ease_out_cubic),
                                        |el, d| el.opacity(d).mt(px((1.0 - d) * 10.0)),
                                    ),
                            );
                        }

                        let tag_pills: Vec<AnyElement> = n
                            .tags
                            .iter()
                            .enumerate()
                            .map(|(i, tg)| {
                                let t_rm = tg.clone();
                                let t_ren = tg.clone();
                                let is_new_tag = self.last_added_tag.as_deref() == Some(tg.as_str());
                                let pill = h_flex()
                                    .id(("note-tag", i))
                                    .h(px(24.))
                                    .px(px(8.))
                                    .gap(px(5.))
                                    .items_center()
                                    .rounded(px(6.))
                                    .bg(t::bg1())
                                    .border_1()
                                    .border_color(t::line())
                                    .hover(|h| h.border_color(t::line2()))
                                    .text_size(px(11.5))
                                    .text_color(t::fg2())
                                    .child(
                                        div()
                                            .id(("note-tag-name", i))
                                            .when(!in_trash, |el| {
                                                el.cursor_pointer()
                                                    .hover(|h| h.text_color(t::amber()))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.open_tag_dialog(
                                                                TagDialogMode::RenameGlobal(
                                                                    t_ren.clone(),
                                                                ),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                            })
                                            .child(format!("#{}", tg)),
                                    )
                                    .when(!in_trash, |pill_row| {
                                        pill_row.child(
                                            div()
                                                .id(("rm-tag", i))
                                                .text_color(t::fg3())
                                                .hover(|h| h.text_color(t::red()))
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.remove_tag_from_active(&t_rm, cx);
                                                }))
                                                .child("×"),
                                        )
                                    });
                                if is_new_tag {
                                    let tag_anim_id: SharedString = format!("new-tag-{}", tg).into();
                                    pill.with_animation(
                                        tag_anim_id,
                                        Animation::new(Duration::from_millis(240))
                                            .with_easing(ease_out_cubic),
                                        |el, d| el.opacity(d).ml(px((1.0 - d) * -8.0)),
                                    )
                                    .into_any_element()
                                } else {
                                    pill.into_any_element()
                                }
                            })
                            .collect();

                        let ed_anim_id: SharedString = format!(
                            "ed-swap-{}-{}",
                            self.note_switch_seq, self.mode_switch_seq
                        )
                        .into();
                        let dropdown_open = self.folder_dropdown.is_some();

                        s.child(
                            h_flex()
                                .flex_1()
                                .min_h(px(0.))
                                .w_full()
                                .when(self.mode != EditorMode::Preview, |p| {
                                    p.child(
                                        v_flex()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .h_full()
                                            .child(
                                                v_flex()
                                                    .flex_shrink_0()
                                                    .w_full()
                                                    .px(px(32.))
                                                    .pt(px(22.))
                                                    .pb(px(12.))
                                                    .gap(px(12.))
                                                    .child(
                                                        div().flex_shrink_0().w_full().child(
                                                            Input::new(&self.title_input)
                                                                .appearance(false)
                                                                .bordered(false)
                                                                .h(px(46.))
                                                                .text_size(px(26.))
                                                                .line_height(px(38.))
                                                                .font_weight(
                                                                    gpui::FontWeight::BOLD,
                                                                ),
                                                        ),
                                                    )
                                                    .child(
                                                        h_flex()
                                                            .flex_shrink_0()
                                                            .flex_wrap()
                                                            .gap(px(8.))
                                                            .pb(px(12.))
                                                            .border_b_1()
                                                            .border_color(t::line())
                                                            .items_center()
                                                            .text_size(px(12.))
                                                            .text_color(t::fg3())
                                                    .child(
                                                        h_flex()
                                                            .id("folder-dropdown-trigger")
                                                            .h(px(26.))
                                                            .px(px(9.))
                                                            .gap(px(6.))
                                                            .items_center()
                                                            .rounded(px(6.))
                                                            .bg(t::bg1())
                                                            .border_1()
                                                            .when(dropdown_open, |b| {
                                                                b.border_color(t::amber())
                                                                    .bg(t::bg3())
                                                                    .text_color(t::fg())
                                                            })
                                                            .when(!dropdown_open, |b| {
                                                                b.border_color(t::line2())
                                                                    .text_color(t::fg2())
                                                                    .hover(|h| {
                                                                        h.border_color(t::amber())
                                                                            .bg(t::bg3())
                                                                            .text_color(t::fg())
                                                                    })
                                                            })
                                                            .active(|a| a.bg(t::bg4()))
                                                            .cursor_pointer()
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                cx.listener(
                                                                    |this,
                                                                     ev: &MouseDownEvent,
                                                                     _,
                                                                     cx| {
                                                                        if this.is_trash_view() {
                                                                            return;
                                                                        }
                                                                        cx.stop_propagation();
                                                                        if this
                                                                            .folder_dropdown
                                                                            .is_some()
                                                                        {
                                                                            this.close_folder_dropdown(cx);
                                                                        } else {
                                                                            this.closing_folder_dropdown = None;
                                                                            this.folder_dropdown_close_task = None;
                                                                            this.modal_focus_pending = true;
                                                                            this.folder_dropdown_seq =
                                                                                this.folder_dropdown_seq
                                                                                    .wrapping_add(1);
                                                                            this.folder_dropdown =
                                                                                Some(FolderDropdownState {
                                                                                    position: ev.position,
                                                                                    seq: this
                                                                                        .folder_dropdown_seq,
                                                                                });
                                                                            cx.notify();
                                                                        }
                                                                    },
                                                                ),
                                                            )
                                                            .child(
                                                                Icon::new(IconName::Folder)
                                                                    .xsmall()
                                                                    .text_color(t::amber()),
                                                            )
                                                            .child(if n.folder.is_empty() {
                                                                "根目录".to_string()
                                                            } else {
                                                                n.folder.clone()
                                                            })
                                                            .child(
                                                                Icon::new(IconName::ChevronDown)
                                                                    .xsmall()
                                                                    .text_color(t::fg3()),
                                                            ),
                                                    )
                                                    .child(format!("创建于 {}", fmt_date(n.created)))
                                                    .when(n.source == "api", |b| {
                                                        b.child(
                                                            div()
                                                                .px(px(6.))
                                                                .py(px(1.))
                                                                .rounded(px(4.))
                                                                .bg(t::teal_bg())
                                                                .text_color(t::teal())
                                                                .child("由 API 写入"),
                                                        )
                                                    })
                                                    .when(n.source == "mcp", |b| {
                                                        b.child(
                                                            div()
                                                                .px(px(6.))
                                                                .py(px(1.))
                                                                .rounded(px(4.))
                                                                .bg(t::violet_bg())
                                                                .text_color(t::violet())
                                                                .child("由 MCP 写入"),
                                                        )
                                                    })
                                                    .children(tag_pills)
                                                    .when(!in_trash, |meta_row| {
                                                        meta_row.child(
                                                            div()
                                                                .w(px(108.))
                                                                .rounded(px(6.))
                                                                .border_1()
                                                                .border_color(t::line())
                                                                .bg(t::bg1())
                                                                .child(
                                                                    Input::new(&self.tag_input)
                                                                        .xsmall()
                                                                        .appearance(false)
                                                                        .bordered(false),
                                                                ),
                                                        )
                                                    }),
                                                    ),
                                            )
                                            .child(
                                                div().flex_1().min_h(px(0.)).w_full().child(
                                                    Textarea::new(&self.body_input)
                                                        .appearance(false)
                                                        .bordered(false)
                                                        .pl(px(32.))
                                                        .pr(px(32.))
                                                        .pb(px(16.))
                                                        .h_full(),
                                                ),
                                            ),
                                    )
                                })
                                .when(self.mode != EditorMode::Edit, |p| {
                                    let preview_pane = div()
                                        .id("md-preview-scroll")
                                        .flex_1()
                                        .min_w(px(0.))
                                        .h_full()
                                        .overflow_y_scrollbar()
                                        .when(self.mode == EditorMode::Split, |s| {
                                            s.border_l_1().border_color(t::line()).bg(t::bg1())
                                        })
                                        .child(
                                            v_flex()
                                                .w_full()
                                                .px(px(36.))
                                                .py(px(24.))
                                                .gap(px(14.))
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .text_size(px(24.))
                                                        .font_weight(gpui::FontWeight::BOLD)
                                                        .text_color(t::fg())
                                                        .child(if n.title.is_empty() {
                                                            "无标题".to_string()
                                                        } else {
                                                            n.title.clone()
                                                        }),
                                                )
                                                .child(
                                                    div().flex_shrink_0().w_full().child(
                                                        TextView::markdown(
                                                            md_id.clone(),
                                                            md_source.clone(),
                                                        )
                                                        .selectable(true)
                                                        .on_task_toggle(cx.listener(
                                                            |this, ev: &gpui_component::text::TaskToggleEvent, window, cx| {
                                                                this.toggle_markdown_task(
                                                                    ev.marker_range(),
                                                                    ev.checked(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                    ),
                                                ),
                                        );
                                    p.child(preview_pane)
                                })
                                .with_animation(
                                    ed_anim_id,
                                    Animation::new(Duration::from_millis(180))
                                        .with_easing(ease_out_cubic),
                                    |el, d| el.opacity(0.45 + 0.55 * d),
                                ),
                        )
                    }),
            )
            .child(
                h_flex()
                    .h(px(28.))
                    .flex_shrink_0()
                    .px(px(16.))
                    .gap(px(16.))
                    .items_center()
                    .border_t_1()
                    .border_color(t::line())
                    .text_size(px(11.5))
                    .text_color(t::fg3())
                    .when(has_note && !is_locked, |s| {
                        s.child(format!("{} 字", words))
                            .child(format!("{} 行", lines))
                    })
                    .when(has_note && is_locked, |s| s.child("已加密锁定"))
                    .child(div().flex_1())
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .items_center()
                            .child(
                                div()
                                    .w(px(6.))
                                    .h(px(6.))
                                    .rounded(px(99.))
                                    .bg(if self.saving { t::amber() } else { t::teal() }),
                            )
                            .child(if self.saving { "正在保存" } else { "已保存" }),
                    ),
            )
    }
}
