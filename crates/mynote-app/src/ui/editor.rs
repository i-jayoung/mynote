//! Right editor workspace: breadcrumbs, 3-mode switcher (Edit / Split / Preview),
//! Markdown formatting toolbar, title/tags metadata, Rope Textarea, and native Markdown TextView.

use super::MyNoteApp;
use super::helpers::Pressable as _;
use super::helpers::{FormInput, ease_out_cubic, fmt_date};
use super::state::{CryptoDialogMode, EditorMode, FolderDropdownState, TagDialogMode};
use crate::theme as t;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt, AnyElement, AppContext as _, Bounds, ClipboardItem, ContentMask,
    Context, Corners, Entity, Focusable as _, HighlightStyle, ImageSource, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, Overflow, ParentElement, Pixels, Render,
    SharedString, SpringAnimation, StatefulInteractiveElement, StyleRefinement, Styled,
    Subscription, Window, canvas, div, fill, point, px, rems, rgb, rgba, size,
};
use gpui_component::highlighter::HighlightTheme;
use gpui_component::input::{Input, InputState, Textarea, TextareaState};
use gpui_component::scroll::Scrollbar;
use gpui_component::text::{TextView, TextViewStyle};
use gpui_component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as LucideIcon;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Scope feedback to this fence. Replacing the task cancels its previous
/// timer, so a second click always gets the full confirmation interval.
pub(super) fn copy_code_button(
    source: SharedString,
    offset: usize,
    label: &'static str,
    window: &mut Window,
    cx: &mut gpui::App,
) -> impl IntoElement {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    source.hash(&mut hash);
    let key = format!("copy-status-{offset}-{:x}", hash.finish());
    let feedback = window.use_keyed_state(key, cx, |_, _| None::<gpui::Task<()>>);
    let copied = feedback.read(cx).is_some();
    div()
        .id(("code-copy", offset))
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(if label == "复制" { 54. } else { 66. }))
        .px(px(7.))
        .py(px(2.))
        .rounded(px(5.))
        .bg(t::bg3())
        .border_1()
        .border_color(if copied { t::teal() } else { t::line2() })
        .text_size(px(11.))
        .text_color(if copied { t::teal() } else { t::fg2() })
        .when(!copied, |button| {
            button.hover(|h| {
                h.bg(t::bg4())
                    .border_color(t::amber().opacity(0.6))
                    .text_color(t::amber())
            })
        })
        .active(|a| a.bg(t::amber_bg()))
        .pressable()
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            cx.write_to_clipboard(ClipboardItem::new_string(source.to_string()));
            feedback.update(cx, |timer, cx| {
                *timer = Some(cx.spawn(async move |weak, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(1600))
                        .await;
                    let _ = weak.update(cx, |timer, cx| {
                        *timer = None;
                        cx.notify();
                    });
                }));
                cx.notify();
            });
        })
        .child(if copied { "已复制" } else { label })
}

fn breadcrumb(folder: &str, title: &str, local_path: Option<&str>) -> (String, String) {
    let title = if title.trim().is_empty() {
        "无标题"
    } else {
        title
    };
    if let Some(path) = local_path.filter(|path| !path.is_empty()) {
        let label = path.replace('/', "  ›  ");
        // A filename can be shortened or sanitized independently of the note title.
        let filename = path.rsplit('/').next().unwrap_or(path);
        let hint = if filename.strip_suffix(".md").unwrap_or(filename) == title {
            label.clone()
        } else {
            format!("{title}\n{label}")
        };
        return (label, hint);
    }
    let label = if folder.is_empty() {
        title.to_owned()
    } else {
        format!("{}  ›  {title}", folder.replace('/', "  ›  "))
    };
    (label.clone(), label)
}

impl MyNoteApp {
    pub(super) fn render_editor(
        &self,
        dock: super::knowledge::Dock,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let note = self.active_note.as_ref();
        let has_note = note.is_some();
        let in_trash = self.is_trash_view();
        let is_encrypted = note.map(|n| n.encrypted).unwrap_or(false);
        let is_locked = self.is_active_note_locked();

        let task_source = self.body_input.clone();
        let task_allowed = !self.guard.locked
            && !self.is_trash_view()
            && self.active_note.as_ref().is_some_and(|n| !n.encrypted);
        let paste_target = cx.weak_entity();
        let note_seq = self.note_switch_seq;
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
                .when(!on, |s| {
                    s.text_color(t::fg3()).hover(|h| h.text_color(t::fg2()))
                })
                .pressable()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_editor_mode(target, window, cx);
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
                .pressable()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.insert_markdown_snippet(snippet, window, cx);
                }))
                .child(label)
        };

        let words = self.cached_words;
        let lines = self.cached_lines;
        let show_outline_toggle = has_note && !is_locked && self.mode != EditorMode::Edit;
        let outline_count = self.cached_outline.len();

        v_flex()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .w_full()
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
                    .child({
                        let local_storage = super::show_local_storage(&self.config);
                        div()
                            .id("ed-crumbs")
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(12.5))
                            .text_color(t::fg2())
                            .truncate()
                            .when(local_storage, |s| {
                                s.hover(|h| h.text_color(t::fg()))
                                    .active(|a| a.text_color(t::amber()))
                                    .pressable()
                            })
                            .when_some(note, |s, n| {
                                let (crumb_text, hint) = breadcrumb(
                                    &n.folder,
                                    &n.title,
                                    local_storage.then_some(n.rel_path.as_str()),
                                );
                                s.tooltip(move |_, cx| {
                                    cx.new(|_| super::tab_view::TabBadge(0, hint.clone())).into()
                                })
                                .when(local_storage, |el| {
                                    let fp = n.file_path.clone();
                                    el.on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_str(fp.clone(), "文件路径已复制", cx);
                                    }))
                                })
                                .child(crumb_text)
                            })
                    })
                    .child(
                        h_flex()
                            .relative()
                            .flex_shrink_0()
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
                                        SpringAnimation::new(super::helpers::selection_spring())
                                            .to(px(seg_to_x))
                                            .with_epsilon(0.25),
                                        |el, x| el.left(x),
                                    ),
                            )
                            .child(seg_btn("m-edit", "编辑", EditorMode::Edit, self.mode, cx))
                            .child(seg_btn("m-split", "分栏", EditorMode::Split, self.mode, cx))
                            .child(seg_btn("m-prev", "预览", EditorMode::Preview, self.mode, cx)),
                    )
                    .child(
                        // Fixed-width slot so switching Edit / Split / Preview never shifts the mode segmented control horizontally
                        div()
                            .w(px(68.))
                            .h(px(28.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(show_outline_toggle, |slot| {
                                let active = self.is_outline_open();
                                slot.child(
                                    h_flex()
                                        .id("btn-outline-toggle")
                                        .w_full()
                                        .h_full()
                                        .px(px(6.))
                                        .gap(px(4.))
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(7.))
                                        .border_1()
                                        .when(active, |b| {
                                            b.bg(t::amber_bg())
                                                .border_color(t::amber().opacity(0.45))
                                                .text_color(t::amber())
                                                .hover(|h| h.bg(t::amber_bg_hover()))
                                        })
                                        .when(!active, |b| {
                                            b.bg(t::bg0())
                                                .border_color(t::line())
                                                .text_color(t::fg2())
                                                .hover(|h| h.bg(t::bg3()).text_color(t::fg()))
                                        })
                                        .pressable()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_outline(cx)
                                        }))
                                        .text_size(px(12.))
                                        .font_weight(if active {
                                            gpui::FontWeight::MEDIUM
                                        } else {
                                            gpui::FontWeight::NORMAL
                                        })
                                        .child("大纲")
                                        .when(outline_count > 0, |r| {
                                            r.child(
                                                div()
                                                    .px(px(4.5))
                                                    .rounded_full()
                                                    .bg(if active {
                                                        rgba(0xe3b25f36).into()
                                                    } else {
                                                        t::bg3()
                                                    })
                                                    .text_size(px(10.))
                                                    .child(format!("{outline_count}")),
                                            )
                                        }),
                                )
                            }),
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
                                        b.bg(t::unlocked_bg())
                                            .text_color(t::unlocked())
                                            .hover(|h| h.bg(t::unlocked_bg_hover()))
                                            .active(|a| a.bg(t::bg4()))
                                    })
                                    .when(!is_encrypted, |b| {
                                        b.text_color(t::fg3())
                                            .hover(|h| h.bg(t::bg3()).text_color(t::amber()))
                                            .active(|a| a.bg(t::bg4()))
                                    })
                                    .pressable()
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
                                    .pressable()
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
                                .pressable()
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
                                .pressable()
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
                                        .pressable()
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
                                        .pressable()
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
                        .bg(t::unlocked_bg())
                        .border_b_1()
                        .border_color(t::line())
                        .child(
                            h_flex()
                                .gap(px(7.))
                                .items_center()
                                .child(
                                    Icon::new(LucideIcon::LockOpen)
                                        .xsmall()
                                        .text_color(t::unlocked()),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(t::unlocked())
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
                                        .pressable()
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
                                        .pressable()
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
                                        .pressable()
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
                        .child(fmt_btn("fmt-h1", "H1", "\n# 标题\n", cx))
                        .child(fmt_btn("fmt-h2", "H2", "\n## 二级标题\n", cx))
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
                        .child(div().id("edit-table").pressable().px(px(6.)).py(px(4.)).text_size(px(12.)).text_color(t::fg2())
                            .hover(|hover|hover.text_color(t::amber()))
                            .on_click(cx.listener(|this,_,window,cx|this.open_table(window,cx))).child("编辑表格"))
                        .child(fmt_btn("fmt-hr", "分割线", "\n---\n", cx))
                        .child(fmt_btn("fmt-link", "链接", "[链接文字](https://)", cx))
                        .child(
                            div()
                                .id("fmt-wiki-link")
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(5.))
                                .text_size(px(12.))
                                .text_color(t::fg2())
                                .hover(|s| s.bg(t::bg3()).text_color(t::amber()))
                                .active(|a| a.bg(t::bg4()).text_color(t::amber()))
                                .pressable()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_link_note_picker(window, cx);
                                }))
                                .child("关联"),
                        )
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
                                        .pressable()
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
                                            .child(self.smooth_input(
                                                &self.unlock_input,
                                                FormInput::new(&self.unlock_input)
                                                    .small()
                                                    .mask_toggle(),
                                            )),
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
                                                    .pressable()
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
                                                        .pressable()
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
                                                el.pressable()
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
                                                .pressable()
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
                                .relative()
                                .flex_1()
                                .min_h(px(0.))
                                .min_w(px(0.))
                                .h_full()
                                .overflow_hidden()
                                .when(dock.stack, |row| row.flex_col())
                                .when(self.mode != EditorMode::Preview, |p| {
                                    p.child(
                                        v_flex()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .min_h(px(0.))
                                            .when(dock.stack, |pane| pane.w_full())
                                            .when(!dock.stack, |pane| pane.h_full())
                                            .child(
                                                v_flex()
                                                    .flex_shrink_0()
                                                    .w_full()
                                                    .px(px(32.))
                                                    .pt(px(22.))
                                                    .pb(px(12.))
                                                    .gap(px(12.))
                                                    .child(
                                                        div()
                                                            .relative()
                                                            .flex_shrink_0()
                                                            .w_full()
                                                            .child(
                                                                Input::new(&self.title_input)
                                                                    .appearance(false)
                                                                    .bordered(false)
                                                                    .h(px(46.))
                                                                    .text_size(px(26.))
                                                                    .line_height(px(38.))
                                                                    .font_weight(
                                                                        gpui::FontWeight::BOLD,
                                                                    ),
                                                            )
                                                            .children(
                                                                self.caret_for(&self.title_input),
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
                                                            .pressable()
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
                                                                .bg(t::teal_bg())
                                                                .text_color(t::teal())
                                                                .child("由 MCP 写入"),
                                                        )
                                                    })
                                                    .children(tag_pills)
                                                    .when(!in_trash, |meta_row| {
                                                        meta_row.child(
                                                            div()
                                                                .relative()
                                                                .w(px(108.))
                                                                .child(FormInput::new(&self.tag_input).xsmall())
                                                                .children(
                                                                    self.caret_for(&self.tag_input),
                                                                ),
                                                        )
                                                    }),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .relative()
                                                    .flex_1()
                                                    .min_h(px(0.))
                                                    .w_full()
                                                    .on_mouse_down(gpui::MouseButton::Left,cx.listener(|this,_,_,_|this.tab_ui.typing.interrupt()))
                                                    .child(
                                                        Textarea::new(&self.body_input)
                                                            .context_menu(move|menu,_,cx|{
                                                                let input=task_source.read(cx);
                                                                let menu=gpui_component::input::default_context_menu(menu,input.context_menu_capabilities());
                                                                if task_allowed&&!input.selected_range().is_empty(){menu.separator().menu("添加到待办",Box::new(super::TodoFromSelection))}else{menu}
                                                            })
                                                            .on_paste(move |item,window,cx|{
                                                                let Some(image)=item.entries().iter().find_map(|entry|match entry{
                                                                    gpui::ClipboardEntry::Image(image)=>Some(image.clone()),
                                                                    _=>None,
                                                                }) else {return false};
                                                                let target=paste_target.clone();
                                                                window.defer(cx,move|window,cx|{
                                                                    let _=target.update(cx,|this,cx|{
                                                                        if this.note_switch_seq!=note_seq || this.guard.locked || this.is_trash_view() || this.active_note.is_none(){return}
                                                                        if this.active_note.as_ref().is_some_and(|note|note.encrypted) {
                                                                            this.show_toast("单篇加密不保护独立附件，已取消粘贴图片",false,cx);
                                                                            return;
                                                                        }
                                                                        if image.bytes().len()>32*1024*1024 {
                                                                            this.show_toast("图片超过 32 MB，无法粘贴",false,cx);
                                                                            return;
                                                                        }
                                                                        let name=format!("image.{}",image.format().extension());
                                                                        let saved=this.backend.vault.read().unwrap().save_asset(&name,image.bytes());
                                                                        match saved{
                                                                            Ok(path)=>this.insert_markdown_snippet(&format!("![图片]({path})"),window,cx),
                                                                            Err(_)=>this.show_toast("保存图片失败",false,cx)
                                                                        }
                                                                    });
                                                                });
                                                                true
                                                            })
                                                            .appearance(false)
                                                            .bordered(false)
                                                            .pl(px(32.))
                                                            .pr(px(32.))
                                                            .pb(px(16. + self.tab_ui.typing.inset))
                                                            .h_full(),
                                                    )
                                                    // The textarea consumes wheel events. Observe them above it,
                                                    // then read its actual offset after native scrolling finishes.
                                                    .when(self.workspace.typewriter, |area| area.child(
                                                        div().absolute().inset_0().on_scroll(cx.listener(|this, _, window, cx| {
                                                            this.tab_ui.typing.interrupt();
                                                            if this.tab_ui.typing.inset > 0. {
                                                                let app = cx.weak_entity();
                                                                window.defer(cx, move |_, cx| {
                                                                    let _ = app.update(cx, |app, cx| app.manual_scroll(cx));
                                                                });
                                                            }
                                                        }))
                                                    ))
                                                    .children(self.wiki_layer(false, cx))
                                                    .children(self.task_highlight(cx)).children(self.caret_for(&self.body_input)),
                                            ),
                                    )
                                })
                                .when(self.mode != EditorMode::Edit, |p| {
                                    let md_style = build_markdown_style(cx.theme().highlight_theme.clone());
                                    let inline_code_refinement = StyleRefinement::default()
                                        .bg(rgb(0x282b36))
                                        .border_1()
                                        .border_color(rgb(0x3b4052))
                                        .rounded(px(5.))
                                        .px(px(5.))
                                        .py(px(1.))
                                        .text_color(rgb(0xf2c879));
                                    let blockquote_refinement = StyleRefinement::default()
                                        .border_l_4()
                                        .border_color(t::amber())
                                        .bg(rgba(0xe3b25f12))
                                        .rounded_r(px(8.))
                                        .px(px(14.))
                                        .py(px(10.))
                                        .text_color(rgb(0xd8d5cd));
                                    let list_refinement = StyleRefinement::default()
                                        .text_color(t::amber());

                                    let vault_root = self.config.vault_path.clone();
                                    let note_dir = PathBuf::from(&n.file_path)
                                        .parent()
                                        .map(|p| p.to_path_buf())
                                        .unwrap_or_else(|| vault_root.clone());
                                    let scroll_for_reveal = self.preview_scroll.clone();

                                    let is_full_preview = self.mode == EditorMode::Preview;
                                    let secure_images=self.config.secure.then(||self.backend.clone());
                                    let md_view = TextView::new(&self.preview_state)
                                        .style(md_style)
                                        .inline_code_style(inline_code_refinement)
                                        .blockquote_style(blockquote_refinement)
                                        .list_style(list_refinement)
                                        .markdown_extensions(
                                            super::markdown_ext::mynote_markdown_extensions(),
                                        )
                                        .selectable(true)
                                        .stream_fade(!is_full_preview)
                                        .image_source(move |uri| {
                                            let raw = uri.as_ref();
                                            if raw.starts_with("http://")
                                                || raw.starts_with("https://")
                                                || raw.starts_with("//")
                                                || raw.starts_with("data:")
                                                || raw.starts_with("file://")
                                            {
                                                return ImageSource::from(uri.clone());
                                            }
                                            let raw_decoded = raw.replace("%20", " ");
                                            let rel = raw_decoded.trim_start_matches("./");
                                            if std::path::Path::new(rel).is_absolute()
                                                || std::path::Path::new(rel)
                                                    .components()
                                                    .any(|c| matches!(c, std::path::Component::ParentDir))
                                            {
                                                return ImageSource::from(uri.clone());
                                            }
                                            if let Some(backend)=&secure_images && rel.starts_with("assets/") {
                                                let vault=backend.vault.read().unwrap();
                                                if vault.root()==vault_root && vault.secure() && !vault.locked()
                                                    && let Some(ext)=std::path::Path::new(rel).extension().and_then(|value|value.to_str())
                                                    && let Some(format)=gpui::ImageFormat::from_mime_type(&format!("image/{ext}"))
                                                    && let Ok(bytes)=vault.bytes(rel)
                                                    && bytes.len()<=32*1024*1024 {
                                                    return ImageSource::from(std::sync::Arc::new(gpui::Image::from_bytes(format,bytes)));
                                                }
                                                return ImageSource::from(SharedString::from("data:,"));
                                            }
                                            let from_note = note_dir.join(rel);
                                            if from_note.starts_with(&vault_root) && from_note.exists() {
                                                return ImageSource::from(from_note);
                                            }
                                            let from_vault = vault_root.join(rel);
                                            if from_vault.starts_with(&vault_root) && from_vault.exists() {
                                                return ImageSource::from(from_vault);
                                            }
                                            let from_assets = vault_root.join("assets").join(rel);
                                            if from_assets.starts_with(&vault_root) && from_assets.exists() {
                                                return ImageSource::from(from_assets);
                                            }
                                            ImageSource::from(uri.clone())
                                        })
                                        .code_block_actions(|block, window, cx| {
                                            let lang_label = block
                                                .lang()
                                                .map(|l| l.trim().to_ascii_uppercase())
                                                .filter(|l| !l.is_empty());
                                            let code_text = block.code();
                                            let offset = block.span.map(|s| s.start).unwrap_or(0);
                                            h_flex()
                                                .gap(px(6.))
                                                .items_center()
                                                .when_some(lang_label, |row, lang| {
                                                    row.child(
                                                        div()
                                                            .px(px(6.))
                                                            .py(px(1.5))
                                                            .rounded(px(4.))
                                                            .bg(t::bg3())
                                                            .text_size(px(10.5))
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(t::fg2())
                                                            .child(lang),
                                                    )
                                                })
                                                .child(copy_code_button(
                                                    code_text, offset, "复制", window, cx,
                                                ))
                                        })
                                        .on_reveal(move |line, _, _| {
                                            let viewport = scroll_for_reveal.bounds();
                                            let mut offset = scroll_for_reveal.offset();
                                            let target_top = viewport.top() + px(28.);
                                            offset.y -= line.top() - target_top;
                                            let min_y = -scroll_for_reveal.max_offset().y;
                                            offset.y = offset.y.clamp(min_y, px(0.));
                                            scroll_for_reveal.set_offset(offset);
                                        })
                                        .on_task_toggle(cx.listener(
                                            |this,
                                             ev: &gpui_component::text::TaskToggleEvent,
                                             window,
                                             cx| {
                                                this.toggle_markdown_task(
                                                    ev.marker_range(),
                                                    ev.checked(),
                                                    window,
                                                    cx,
                                                );
                                            },
                                        ));

                                    let preview_pane = div()
                                        .relative()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .min_h(px(0.))
                                        .when(dock.stack, |pane| pane.w_full().border_t_1())
                                        .when(!dock.stack, |pane| pane.h_full())
                                        .when(!is_full_preview, |s| {
                                            s.when(!dock.stack, |pane| pane.border_l_1()).border_color(t::line()).bg(t::bg2())
                                        })
                                        .child(
                                            div()
                                                .id("md-preview-scroll")
                                                .size_full()
                                                .overflow_y_scroll()
                                                .track_scroll(&self.preview_scroll)
                                                .when(is_full_preview && !in_trash, |pane| {
                                                    pane.on_click(cx.listener(
                                                        |this, ev: &gpui::ClickEvent, window, cx| {
                                                            if ev.standard_click() && ev.click_count() == 2 {
                                                                cx.stop_propagation();
                                                                this.set_editor_mode(EditorMode::Edit, window, cx);
                                                                this.body_input.update(cx, |s, cx| s.focus(window, cx));
                                                            }
                                                        },
                                                    ))
                                                })
                                                .on_scroll(cx.listener(|this, _, _, cx| {
                                                    this.schedule_outline_scroll_sync(cx);
                                                }))
                                                .child(
                                                    v_flex()
                                                        .w_full()
                                                        .when(is_full_preview, |col| {
                                                            col.max_w(px(820.)).mx_auto()
                                                        })
                                                        .px(px(36.))
                                                        .py(px(28.))
                                                        .pb(px(64.))
                                                        .gap(px(16.))
                                                        .child(
                                                            v_flex()
                                                                .flex_shrink_0()
                                                                .gap(px(10.))
                                                                .pb(px(14.))
                                                                .border_b_1()
                                                                .border_color(t::line())
                                                                .child(
                                                                    div()
                                                                        .text_size(px(26.))
                                                                        .line_height(px(36.))
                                                                        .font_weight(
                                                                            gpui::FontWeight::BOLD,
                                                                        )
                                                                        .text_color(t::fg())
                                                                        .child(if n.title.is_empty() {
                                                                            "无标题".to_string()
                                                                        } else {
                                                                            n.title.clone()
                                                                        }),
                                                                )
                                                                .when(is_full_preview, |hdr| {
                                                                    hdr.child(
                                                                        h_flex()
                                                                            .flex_wrap()
                                                                            .gap(px(10.))
                                                                            .items_center()
                                                                            .text_size(px(12.))
                                                                            .text_color(t::fg3())
                                                                            .child(if n.folder.is_empty() {
                                                                                "根目录".to_string()
                                                                            } else {
                                                                                n.folder.clone()
                                                                            })
                                                                            .child("·")
                                                                            .child(format!(
                                                                                "更新于 {}",
                                                                                fmt_date(n.updated)
                                                                            ))
                                                                            .when(
                                                                                !n.tags.is_empty(),
                                                                                |r| {
                                                                                    r.children(
                                                                                        n.tags.iter().map(|tg| {
                                                                                            div()
                                                                                                .px(px(7.))
                                                                                                .py(px(1.5))
                                                                                                .rounded(px(5.))
                                                                                                .bg(t::bg1())
                                                                                                .border_1()
                                                                                                .border_color(t::line())
                                                                                                .text_size(px(11.))
                                                                                                .text_color(t::amber())
                                                                                                .child(format!("#{tg}"))
                                                                                        }),
                                                                                    )
                                                                                },
                                                                            ),
                                                                    )
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .w_full()
                                                                .font_family(crate::markdown_font::FAMILY)
                                                                .text_size(px(14.5))
                                                                .line_height(px(25.))
                                                                .text_color(t::fg())
                                                                .child(md_view),
                                                        ),
                                                ),
                                        )
                                        .children(self.wiki_layer(true, cx))
                                        .child(Scrollbar::vertical(&self.preview_scroll));

                                    p.child(preview_pane)
                                })
                                .when(self.tab_ui.suggestions.is_some() && !in_trash && self.mode != EditorMode::Preview,
                                    |row| row.child(self.link_suggestions(cx)))
                                .with_animation(
                                    ed_anim_id,
                                    Animation::new(Duration::from_millis(180))
                                        .with_easing(ease_out_cubic),
                                    |el, d| el.opacity(0.82 + 0.18 * d),
                                ),
                        ).when(dock.width > 0., |row| {
                            row.child(div().flex_shrink_0().h_full().w(px(dock.width)).overflow_hidden()
                                .child(if dock.relations {
                                    self.knowledge_panel(dock.content_width, cx)
                                } else {
                                    self.render_outline_panel(cx).into_any_element()
                                }))
                        })
                    }),
            )
            .child(
                h_flex()
                    .h(px(28.))
                    .flex_shrink_0()
                    .px(px(16.))
                    .gap(px(10.))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .items_center()
                    .border_t_1()
                    .border_color(t::line())
                    .text_size(px(11.5))
                    .text_color(t::fg3())
                    .when(has_note && !is_locked, |s| {
                        s.child(div().flex_1().min_w(px(0.)).overflow_hidden().text_ellipsis()
                            .child(format!("{words} 字  ·  {lines} 行  ·  阅读约 {} 分钟",words.div_ceil(350).max(1))))
                    })
                    .when(has_note && is_locked, |s| s.child("已加密锁定"))
                    .when(has_note && !is_locked && !in_trash && self.mode != EditorMode::Preview, |row| {
                        let button = div().id("typewriter-mode").pressable();
                        #[cfg(all(test, windows))]
                        let button = button.track_scroll(&self.tab_ui.typewriter_button);
                        row.child(button
                            .text_color(if self.workspace.typewriter { t::amber() } else { t::fg2() })
                            .hover(|hover| hover.text_color(t::amber()))
                            .on_click(cx.listener(|this,_,window,cx| this.toggle_typewriter(window,cx))).child("打字机"))
                    })
                    .when(has_note && !is_locked && !in_trash && !self.focus_mode, |row| {
                        row.child(div().id("note-history").pressable().text_color(t::fg2())
                            .hover(|hover| hover.text_color(t::amber()))
                            .on_click(cx.listener(|this,_,_,cx| this.open_history(cx))).child("版本历史"))
                    })
                    .when(!in_trash && !self.focus_mode && note.is_some_and(|note| !note.encrypted), |row| {
                        row.child(div().id("asset-browser").pressable().text_color(t::fg2())
                            .hover(|hover|hover.text_color(t::amber()))
                            .on_click(cx.listener(|this,_,_,cx|this.open_assets(cx))).child("附件"))
                        .child(div().id("knowledge-toggle").pressable()
                            .text_color(if self.tab_ui.knowledge { t::amber() } else { t::fg2() })
                            .on_click(cx.listener(|this,_,_,cx|this.toggle_knowledge(cx)))
                            .child("关联笔记"))
                    })
                    .when(!has_note || is_locked, |s|s.child(div().flex_1()))
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .w(px(84.))
                            .justify_end()
                            .gap(px(6.))
                            .items_center()
                            .child({
                                let dot_id: SharedString = if self.saving {
                                    format!("status-dot-typing-{}", self.save_done_seq).into()
                                } else {
                                    format!("status-dot-saved-{}", self.save_done_seq).into()
                                };
                                div()
                                    .w(px(6.5))
                                    .h(px(6.5))
                                    .rounded_full()
                                    .bg(if self.saving { t::amber() } else { t::teal() })
                                    .with_animation(
                                        dot_id,
                                        Animation::new(Duration::from_millis(260))
                                            .with_easing(ease_out_cubic),
                                        |el, d| el.opacity(0.35 + 0.65 * d),
                                    )
                            })
                            .child(
                                div()
                                    .text_color(if self.saving { t::amber() } else { t::fg3() })
                                    .child(if self.save_failed {
                                        "保存失败"
                                    } else if self.saving {
                                        "保存中"
                                    } else {
                                        "已保存"
                                    }),
                            ),
                    ),
            )
    }

    fn render_outline_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let headings = &self.cached_outline;
        let min_level = headings.iter().map(|h| h.level).min().unwrap_or(1);

        v_flex()
            .w_full()
            .flex_shrink_0()
            .h_full()
            .bg(t::bg1())
            .border_l_1()
            .border_color(t::line())
            .child(
                h_flex()
                    .h(px(40.))
                    .flex_shrink_0()
                    .px(px(14.))
                    .border_b_1()
                    .border_color(t::line())
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t::fg())
                                    .child("大纲"),
                            )
                            .when(!headings.is_empty(), |r| {
                                r.child(
                                    div()
                                        .px(px(6.))
                                        .py(px(1.))
                                        .rounded_full()
                                        .bg(t::bg3())
                                        .text_size(px(10.5))
                                        .text_color(t::fg3())
                                        .child(format!("{}", headings.len())),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("outline-close")
                            .size(px(22.))
                            .rounded(px(5.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.))
                            .text_color(t::fg3())
                            .hover(|h| h.bg(t::bg3()).text_color(t::fg()))
                            .pressable()
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_outline(cx)))
                            .child("×"),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .child(
                        // Each heading is a direct child so GPUI can reveal its measured bounds.
                        v_flex()
                            .id("outline-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.outline_scroll)
                            .p(px(10.))
                            .pr(px(super::SCROLL_GUTTER))
                            .gap(px(2.))
                            .when(headings.is_empty(), |col| {
                                col.child(
                                    v_flex()
                                        .py(px(28.))
                                        .px(px(8.))
                                        .items_center()
                                        .gap(px(6.))
                                        .text_size(px(12.))
                                        .text_color(t::fg3())
                                        .child("暂无标题大纲")
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(t::fg3().opacity(0.75))
                                                .child("使用 # / ## 标题自动生成"),
                                        ),
                                )
                            })
                            .children(headings.iter().enumerate().map(|(idx, h)| {
                                let depth = h.level.saturating_sub(min_level).min(4) as f32;
                                let indent = px(8. + depth * 12.);
                                let is_active = self.active_outline_idx == Some(idx);
                                h_flex()
                                    .id(("outline-item", idx))
                                    .w_full()
                                    .min_h(px(28.))
                                    .flex_shrink_0()
                                    .pl(indent)
                                    .pr(px(8.))
                                    .py(px(5.))
                                    .gap(px(7.))
                                    .items_center()
                                    .rounded(px(6.))
                                    .when(is_active, |row| {
                                        row.bg(t::amber_bg())
                                            .text_color(t::amber())
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                    })
                                    .when(!is_active, |row| {
                                        row.text_color(if h.level <= 2 {
                                            t::fg()
                                        } else {
                                            t::fg2()
                                        })
                                        .font_weight(if h.level == 1 {
                                            gpui::FontWeight::SEMIBOLD
                                        } else {
                                            gpui::FontWeight::NORMAL
                                        })
                                        .hover(|s| s.bg(t::bg3()).text_color(t::fg()))
                                    })
                                    .pressable()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.jump_to_outline_heading(idx, cx);
                                    }))
                                    .child(
                                        div()
                                            .w(px(2.5))
                                            .h(px(if is_active { 14. } else { 8. }))
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .bg(if is_active {
                                                t::amber()
                                            } else if h.level <= 2 {
                                                t::line2()
                                            } else {
                                                t::line()
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .text_size(px(if h.level <= 2 { 12.5 } else { 12. }))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(h.text.clone()),
                                    )
                            })),
                    )
                    .child(Scrollbar::vertical(&self.outline_scroll)),
            )
    }
}

fn build_markdown_style(highlight_theme: std::sync::Arc<HighlightTheme>) -> TextViewStyle {
    let mut code_block = StyleRefinement::default()
        .bg(t::bg0())
        .border_1()
        .border_color(t::line2())
        .rounded(px(9.))
        .p(px(14.))
        .max_h(px(460.));
    code_block.overflow.y = Some(Overflow::Scroll);

    let mut table = StyleRefinement::default()
        .bg(t::bg1())
        .border_1()
        .border_color(t::line2())
        .rounded(px(8.));
    table.overflow.x = Some(Overflow::Scroll);

    let table_head = StyleRefinement::default()
        .bg(t::bg3())
        .text_color(t::fg())
        .font_weight(gpui::FontWeight::SEMIBOLD);

    let table_cell = StyleRefinement::default().px(px(12.)).py(px(8.));

    let mut style = TextViewStyle::default()
        .paragraph_gap(rems(0.9))
        .heading_font_size(|level, _base| match level {
            1 => px(24.),
            2 => px(20.),
            3 => px(17.),
            4 => px(15.),
            5 => px(14.),
            _ => px(13.),
        })
        .code_block(code_block)
        .table(table)
        .table_head(table_head)
        .table_cell(table_cell)
        .inline_code(HighlightStyle {
            color: Some(rgb(0xf2c879).into()),
            background_color: Some(rgb(0x282b36).into()),
            ..Default::default()
        });
    style.heading_base_font_size = px(15.);
    style.highlight_theme = highlight_theme;
    style.is_dark = true;
    style
}

// GPUI Base 0.13 indexes plain text runs from the first visible line, but
// supplies the IME range in document bytes. A neutral decoration makes it
// intersect the marked range with the visible document range before shaping.
pub(super) fn sync_ime_runs(input: &mut TextareaState, cx: &mut Context<TextareaState>) {
    use gpui_component::input::TextDecoration;
    let length = input.text().len();
    if input.is_composing() && length > 0 {
        let range = 0..length;
        if input.decorations().is_empty() || input.decorations()[0].range != range {
            input.set_decorations(vec![TextDecoration::new(range, Default::default())], cx);
        }
    } else if !input.decorations().is_empty() {
        input.set_decorations(Vec::new(), cx);
    }
}

/// Snapshot of an input's live caret geometry (all O(1), zero text allocation).
#[derive(Clone, Copy)]
struct CaretSample {
    focused: bool,
    composing: bool,
    has_selection: bool,
    text_len: usize,
    cursor: usize,
    scroll_x: Pixels,
    scroll_y: Pixels,
    caret: Bounds<Pixels>,
    clip: Bounds<Pixels>,
}

enum CaretTarget {
    Textarea(Entity<TextareaState>),
    Input(Entity<InputState>),
}

impl CaretTarget {
    fn sample(&self, window: &Window, cx: &gpui::App) -> Option<CaretSample> {
        match self {
            CaretTarget::Textarea(entity) => {
                let st = entity.read(cx);
                let focused = st.focus_handle(cx).is_focused(window);
                let geom = st.prepaint_caret_geometry()?;
                let scroll = st.scroll_offset();
                Some(CaretSample {
                    focused,
                    composing: st.is_composing(),
                    has_selection: !st.selected_range().is_empty(),
                    text_len: st.text().len(),
                    cursor: st.cursor(),
                    scroll_x: scroll.x,
                    scroll_y: scroll.y,
                    caret: geom.cursor_bounds(),
                    clip: geom.input_bounds(),
                })
            }
            CaretTarget::Input(entity) => {
                let st = entity.read(cx);
                let focused = st.focus_handle(cx).is_focused(window);
                let geom = st.prepaint_caret_geometry()?;
                let scroll = st.scroll_offset();
                Some(CaretSample {
                    focused,
                    composing: st.is_composing(),
                    has_selection: !st.selected_range().is_empty(),
                    text_len: st.text().len(),
                    cursor: st.cursor(),
                    scroll_x: scroll.x,
                    scroll_y: scroll.y,
                    caret: geom.cursor_bounds(),
                    clip: geom.input_bounds(),
                })
            }
        }
    }
}

// Exact integration of a critically damped spring. Retargeting carries velocity
// into the next keystroke; changing direction never overshoots the new target.
fn glide(x: f32, v: f32, target: f32, dt: f32) -> (f32, f32) {
    let d = (x - target).clamp(-94., 94.);
    let v = if v * d > 0. { 0. } else { v };
    let k = 36. + (d.abs() * 0.15).min(14.);
    let c = v + k * d;
    let decay = (-k * dt).exp();
    let gap = (d + c * dt) * decay;
    if gap * d <= 0. || gap.abs() < 0.18 {
        (target, 0.)
    } else {
        (target + gap, (v - k * c * dt) * decay)
    }
}

struct InkFadeRect {
    line: Option<gpui::ShapedLine>,
    left: f32,
    width: f32,
    top: f32,
    height: f32,
    started: Instant,
}

#[derive(Default)]
struct SmoothCaretAnimState {
    initialized: bool,
    cur_x: f32,
    cur_y: f32,
    cur_h: f32,
    prev_target_x: f32,
    prev_target_y: f32,
    prev_text_len: usize,
    prev_cursor: usize,
    velocity: f32,
    prev_scroll_x: f32,
    prev_scroll_y: f32,
    prev_clip_x: f32,
    prev_clip_y: f32,
    last_frame: Option<Instant>,
    ink_fades: Vec<InkFadeRect>,
}

/// Zero-overhead GPU smooth-caret & character ink-fade overlay for every `Textarea` and `Input`.
///
/// Observes the underlying input entity directly (never triggers `MyNoteApp::render`),
/// glides a crisp 2px rounded warm-amber caret smoothly between positions (like VS Code
/// smooth caret / Typora), masks the snapped native caret while mid-glide to avoid any
/// double-caret flicker, and softly fades newly typed characters in over 198ms.
pub(super) struct SmoothCaretOverlay {
    target: Rc<CaretTarget>,
    bg: gpui::Hsla,
    anim: Rc<RefCell<SmoothCaretAnimState>>,
    _sub: Subscription,
}

impl SmoothCaretOverlay {
    pub fn for_textarea(
        entity: &Entity<TextareaState>,
        bg: gpui::Hsla,
        cx: &mut Context<Self>,
    ) -> Self {
        let _sub = cx.observe(entity, |_, _, cx| cx.notify());
        Self {
            target: Rc::new(CaretTarget::Textarea(entity.clone())),
            bg,
            anim: Rc::new(RefCell::new(SmoothCaretAnimState::default())),
            _sub,
        }
    }

    pub fn for_input(entity: &Entity<InputState>, bg: gpui::Hsla, cx: &mut Context<Self>) -> Self {
        let _sub = cx.observe(entity, |_, _, cx| cx.notify());
        Self {
            target: Rc::new(CaretTarget::Input(entity.clone())),
            bg,
            anim: Rc::new(RefCell::new(SmoothCaretAnimState::default())),
            _sub,
        }
    }

    pub fn reset(&mut self) {
        *self.anim.borrow_mut() = SmoothCaretAnimState::default();
    }
}

impl Render for SmoothCaretOverlay {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let target = self.target.clone();
        let bg = self.bg;
        let anim = self.anim.clone();
        div().absolute().inset_0().child(
            canvas(
                move |_bounds, _window, _cx| (),
                move |_bounds, (), window, cx| {
                    let Some(sample) = target.sample(window, cx) else {
                        return;
                    };
                    let mut st = anim.borrow_mut();
                    if !sample.focused || cx.reduce_motion() {
                        *st = Default::default();
                        return;
                    }
                    // Retain the geometry from before preedit. The first committed frame
                    // can then animate the whole word, without painting over IME marks.
                    if sample.composing {
                        st.ink_fades.clear();
                        st.velocity = 0.;
                        st.last_frame = None;
                        st.cur_x = st.prev_target_x;
                        st.cur_y = st.prev_target_y;
                        return;
                    }
                    if sample.has_selection {
                        st.velocity = 0.;
                        st.initialized = false;
                        st.ink_fades.clear();
                        st.last_frame = None;
                        return;
                    }

                    let now = Instant::now();
                    let dt = st
                        .last_frame
                        .map(|prev| now.duration_since(prev).as_secs_f32().clamp(0.001, 0.05))
                        .unwrap_or(0.008);
                    st.last_frame = Some(now);

                    let tx: f32 = sample.caret.origin.x.into();
                    let ty: f32 = sample.caret.origin.y.into();
                    let tw: f32 = sample.caret.size.width.into();
                    let th: f32 = sample.caret.size.height.into();
                    let sx: f32 = sample.scroll_x.into();
                    let sy: f32 = sample.scroll_y.into();
                    let cx_origin: f32 = sample.clip.origin.x.into();
                    let cy_origin: f32 = sample.clip.origin.y.into();

                    if !st.initialized {
                        st.initialized = true;
                        st.cur_x = tx;
                        st.cur_y = ty;
                        st.cur_h = th;
                        st.prev_target_x = tx;
                        st.prev_target_y = ty;
                        st.prev_text_len = sample.text_len;
                        st.prev_cursor = sample.cursor;
                        st.prev_scroll_x = sx;
                        st.prev_scroll_y = sy;
                        st.prev_clip_x = cx_origin;
                        st.prev_clip_y = cy_origin;
                        st.last_frame = None;
                        return;
                    }

                    // Keep caret & active ink-fade veils locked cleanly to scrolling, modal motion, and focus-mode sliding
                    let dsx = (sx - st.prev_scroll_x) + (cx_origin - st.prev_clip_x);
                    let dsy = (sy - st.prev_scroll_y) + (cy_origin - st.prev_clip_y);
                    if dsx.abs() > 0.01 || dsy.abs() > 0.01 {
                        st.cur_x += dsx;
                        st.prev_target_x += dsx;
                        st.cur_y += dsy;
                        st.prev_target_y += dsy;
                        for f in &mut st.ink_fades {
                            f.left += dsx;
                            f.top += dsy;
                        }
                        st.prev_scroll_x = sx;
                        st.prev_scroll_y = sy;
                        st.prev_clip_x = cx_origin;
                        st.prev_clip_y = cy_origin;
                    }

                    // Detect newly typed character / IME commit on the same line -> soft fade-in reveal;
                    // on deletion, immediately clear pending ink-fade veils so rapid Backspace feels crisp.
                    let dx_target = tx - st.prev_target_x;
                    let dy_target = ty - st.prev_target_y;
                    if sample.text_len < st.prev_text_len
                        || (sample.text_len == st.prev_text_len && sample.cursor != st.prev_cursor)
                    {
                        st.ink_fades.clear();
                    } else if sample.text_len > st.prev_text_len
                        && sample.cursor.checked_sub(st.prev_cursor)
                            == Some(sample.text_len - st.prev_text_len)
                        && sample.text_len - st.prev_text_len <= 96
                        && dx_target > 1.5
                        && dx_target < 220.0
                        && dy_target.abs() < 2.5
                    {
                        let fade_left = (st.prev_target_x - 0.5).max(0.0);
                        // Only shape a bounded new run from an unmasked textarea. Fall
                        // back to a veil for kerning/ligature or font mismatches.
                        let line = if let CaretTarget::Textarea(entity) = target.as_ref() {
                            let input = entity.read(cx);
                            let text = input.text();
                            if sample.cursor <= text.len()
                                && text.is_char_boundary(st.prev_cursor)
                                && text.is_char_boundary(sample.cursor)
                            {
                                let raw = text.slice(st.prev_cursor..sample.cursor).to_string();
                                if raw.chars().any(char::is_control) || raw.trim().is_empty() {
                                    None
                                } else {
                                    let style = window.text_style();
                                    let mut run = style.to_run(raw.len());
                                    run.color = t::fg();
                                    let raw: SharedString = raw.into();
                                    let mut line = window.text_system().shape_line(
                                        raw.clone(),
                                        px(14.),
                                        std::slice::from_ref(&run),
                                        None,
                                    );
                                    let ratio = dx_target / f32::from(line.width);
                                    if (0.78..1.4).contains(&ratio) && (ratio - 1.).abs() > 0.015 {
                                        line = window.text_system().shape_line(
                                            raw,
                                            px(14. * ratio),
                                            &[run],
                                            None,
                                        )
                                    }
                                    ((f32::from(line.width) - dx_target).abs() < 0.9)
                                        .then_some(line)
                                }
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        st.ink_fades.push(InkFadeRect {
                            line,
                            left: fade_left,
                            width: dx_target + 1.5,
                            top: ty,
                            height: th,
                            started: now,
                        });
                        if st.ink_fades.len() > 24 {
                            st.ink_fades.remove(0);
                        }
                    }

                    if dy_target.abs() > 2.5 {
                        st.ink_fades.clear();
                        st.velocity = 0.;
                        st.cur_x = tx;
                        st.cur_y = if dy_target.abs() < th * 1.8 {
                            ty - 3. * dy_target.signum()
                        } else {
                            ty
                        };
                        st.cur_h = th;
                    }
                    if (tx - st.cur_x).abs() > 220. || (ty - st.cur_y).abs() > th {
                        st.cur_x = tx;
                        st.cur_y = ty;
                        st.cur_h = th;
                        st.velocity = 0.;
                    } else {
                        (st.cur_x, st.velocity) = glide(st.cur_x, st.velocity, tx, dt);
                        let factor = 1. - (-45. * dt).exp();
                        st.cur_y += (ty - st.cur_y) * factor;
                        st.cur_h += (th - st.cur_h) * factor;
                    }

                    st.prev_target_x = tx;
                    st.prev_target_y = ty;
                    st.prev_text_len = sample.text_len;
                    st.prev_cursor = sample.cursor;

                    // Prune finished ink-fade reveals (> 198ms)
                    const FADE_MS: f32 = 198.0;
                    st.ink_fades
                        .retain(|f| now.duration_since(f.started).as_secs_f32() * 1000.0 < FADE_MS);

                    let dist = (tx - st.cur_x).hypot(ty - st.cur_y);
                    let gliding = dist > 0.2;
                    let fading = !st.ink_fades.is_empty();

                    if !gliding && !fading {
                        st.cur_x = tx;
                        st.cur_y = ty;
                        st.cur_h = th;
                        // Reset last_frame when resting so the first frame of the next keystroke
                        // uses an 8ms step even after a long pause.
                        st.last_frame = None;
                        st.velocity = 0.;
                        return;
                    }

                    let clip = ContentMask {
                        bounds: sample.clip,
                    };
                    window.with_content_mask(Some(clip), |window| {
                        // 1. Subtle character ink-fade reveal veil (dissolves background over newly inserted glyphs)
                        for f in &st.ink_fades {
                            let p = (now.duration_since(f.started).as_secs_f32() * 1000.0
                                / FADE_MS)
                                .clamp(0.0, 1.0);
                            let ease = 1.0 - (1.0 - p).powi(2);
                            let veil_alpha = (1.0 - ease) * 0.57;
                            let rect = Bounds::new(
                                point(px(f.left), px(f.top)),
                                size(px(f.width), px(f.height)),
                            );
                            if let Some(line) = &f.line {
                                window.with_content_mask(Some(ContentMask { bounds: rect }), |w| {
                                    w.paint_layer(|w| {
                                        w.paint_quad(fill(rect, bg));
                                        let _ = line.paint(
                                            point(px(f.left + 0.5), px(f.top + 2.4 * (1. - ease))),
                                            px(f.height),
                                            gpui::TextAlign::Left,
                                            None,
                                            w,
                                            cx,
                                        );
                                    });
                                });
                            }
                            window.paint_quad(fill(rect, bg.opacity(veil_alpha)));
                            // Whisper-soft warm amber sheen while emerging
                            let sheen_alpha = (1.0 - ease) * 0.08;
                            window.paint_quad(
                                fill(rect, t::amber().opacity(sheen_alpha))
                                    .corner_radii(Corners::all(px(3.))),
                            );
                        }

                        // 2. While mid-glide, tightly mask only the snapped native caret at target
                        // so only ONE crisp smooth caret shows on both 1x Windows and 2x macOS Retina.
                        if gliding {
                            let mask_bounds = Bounds::new(
                                point(px(tx - 0.25), px(ty - 0.5)),
                                size(px(tw.max(1.5) + 0.5), px(th + 1.0)),
                            );
                            window.paint_quad(fill(mask_bounds, bg));

                            // Soft ambient glow around the gliding caret
                            let glow_bounds = Bounds::new(
                                point(px(st.cur_x - 2.0), px(st.cur_y)),
                                size(px(6.0), px(st.cur_h)),
                            );
                            window.paint_quad(
                                fill(glow_bounds, t::amber().opacity(0.18))
                                    .corner_radii(Corners::all(px(3.))),
                            );

                            // Crisp 2px rounded warm-amber gliding caret
                            let caret_bounds = Bounds::new(
                                point(
                                    px(st.cur_x - (st.velocity.max(0.) * 0.004).min(2.)),
                                    px(st.cur_y),
                                ),
                                size(px(2.0 + (st.velocity.abs() * 0.004).min(2.)), px(st.cur_h)),
                            );
                            window.paint_quad(
                                fill(caret_bounds, t::amber()).corner_radii(Corners::all(px(1.))),
                            );
                        }
                    });

                    // Request next frame ONLY while actively gliding or fading (0% idle CPU)
                    window.request_animation_frame();
                },
            )
            .size_full(),
        )
    }
}

#[cfg(test)]
mod breadcrumb_tests {
    use super::breadcrumb;
    #[test]
    fn smooth_caret_converges_at_multiple_refresh_rates() {
        for hz in [30., 60., 90., 120., 144.] {
            let (mut x, mut v) = (0., 0.);
            for target in [16., 48., 33., 500., 0.] {
                for _ in 0..hz as usize / 2 {
                    let (next, nv) = super::glide(x, v, target, 1. / hz);
                    assert!((next - target).abs() <= (x - target).abs());
                    assert!((next - target) * (x - target) >= 0.);
                    x = next;
                    v = nv;
                }
                assert_eq!((x, v), (target, 0.))
            }
        }
    }

    #[test]
    fn full_title_survives_filename_shortening_and_layout_truncation() {
        let title = "AI 自动化摘要 12 月 📚".repeat(10);
        let (label, hint) = breadcrumb("收件箱", &title, Some("收件箱/AI 自动化摘要.md"));
        assert_eq!(label, "收件箱  ›  AI 自动化摘要.md");
        assert_eq!(hint, format!("{title}\n{label}"));
        let (label, hint) = breadcrumb("工作/资料", &title, None);
        assert_eq!(label, format!("工作  ›  资料  ›  {title}"));
        assert_eq!(hint, label);
        assert_eq!(breadcrumb("", "", None).1, "无标题");
        assert_eq!(breadcrumb("", "计划", Some("计划.md")).1, "计划.md");
    }
}
