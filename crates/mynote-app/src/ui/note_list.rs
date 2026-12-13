//! Middle note list column with real-time filter, native scrollbar, animations, and right-click trigger.

use super::helpers::{ease_out_cubic, fmt_rel_time};
use super::state::ContextMenuKind;
use super::MyNoteApp;
use crate::theme as t;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, px, Animation, AnimationExt, AnyElement, Context, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, SharedString, SpringAnimation, SpringConfig,
    StatefulInteractiveElement, Styled,
};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{h_flex, v_flex, Icon, IconName, Sizable as _};
use gpui_kit_assets::IconName as LucideIcon;
use std::time::Duration;

impl MyNoteApp {
    pub(super) fn render_note_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.filtered_notes(cx);
        let active_id = self.active_note.as_ref().map(|n| n.id.clone());
        let count_label = if list.is_empty() {
            String::new()
        } else {
            format!("{} 篇", list.len())
        };

        let active_idx = active_id
            .as_deref()
            .and_then(|aid| list.iter().position(|n| n.id == aid));

        let active_bar_color = active_idx
            .and_then(|i| list.get(i))
            .map(|n| {
                if n.source == "mcp" {
                    t::violet()
                } else if n.source == "api" {
                    t::teal()
                } else {
                    t::amber()
                }
            })
            .unwrap_or_else(t::amber);

        // Continuous physics spring selection backdrop + inset amber indicator (92px card + 4px gap = 96px stride)
        let sliding_indicator: Option<AnyElement> = active_idx.map(|curr| {
            let to_y = (curr as f32) * 96.0_f32;
            div()
                .absolute()
                .left(px(8.))
                .right(px(16.))
                .h(px(92.))
                .pl(px(5.))
                .rounded(px(8.))
                .bg(t::bg3())
                .flex()
                .items_center()
                .child(
                    div()
                        .w(px(3.))
                        .h(px(32.))
                        .rounded(px(2.))
                        .bg(active_bar_color),
                )
                .with_spring(
                    "note-active-spring",
                    SpringAnimation::new(SpringConfig::new(420.0, 38.0, 1.0))
                        .to(px(to_y))
                        .with_epsilon(0.25),
                    |el, y| el.top(y),
                )
                .into_any_element()
        });

        let items: Vec<AnyElement> = list
            .iter()
            .enumerate()
            .map(|(idx, n)| {
                let id = n.id.clone();
                let is_active = active_id.as_deref() == Some(n.id.as_str());
                let is_just_created = self.last_created_id.as_deref() == Some(n.id.as_str());

                let ctx_id = n.id.clone();
                let ctx_title = n.title.clone();
                let ctx_pinned = n.pinned;
                let ctx_encrypted = n.encrypted;
                let ctx_folder = n.folder.clone();
                let ctx_fp = n.file_path.clone();
                let is_unlocked = n.encrypted && self.backend.is_note_unlocked(&n.id);
                let is_on_desktop =
                    !self.is_trash_view() && self.backend.is_note_on_desktop(&n.id);
                let show_pin_btn = !self.is_trash_view() && (is_active || is_on_desktop);
                let pin_note_id = n.id.clone();

                let card = h_flex()
                    .id(("note-item", idx))
                    .h(px(92.))
                    .w_full()
                    .flex_shrink_0()
                    .pl(px(8.))
                    .items_center()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .when(!is_active, |s| s.hover(|h| h.bg(t::hover_subtle())))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.open_context_menu(
                                ContextMenuKind::Note {
                                    note_id: ctx_id.clone(),
                                    title: ctx_title.clone(),
                                    pinned: ctx_pinned,
                                    encrypted: ctx_encrypted,
                                    folder: ctx_folder.clone(),
                                    file_path: ctx_fp.clone(),
                                },
                                ev.position,
                                cx,
                            );
                        }),
                    )
                    .when(cfg!(target_os = "macos"), |el| {
                        let ctx_id2 = n.id.clone();
                        let ctx_title2 = n.title.clone();
                        let ctx_folder2 = n.folder.clone();
                        let ctx_fp2 = n.file_path.clone();
                        el.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                if ev.modifiers.control {
                                    cx.stop_propagation();
                                    this.open_context_menu(
                                        ContextMenuKind::Note {
                                            note_id: ctx_id2.clone(),
                                            title: ctx_title2.clone(),
                                            pinned: ctx_pinned,
                                            encrypted: ctx_encrypted,
                                            folder: ctx_folder2.clone(),
                                            file_path: ctx_fp2.clone(),
                                        },
                                        ev.position,
                                        cx,
                                    );
                                }
                            }),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_context_menu(cx);
                        this.last_created_id = None;
                        if this.active_note.as_ref().map(|n| n.id.as_str()) != Some(id.as_str()) {
                            this.select_note(Some(id.clone()), window, cx);
                        }
                    }))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .px(px(10.))
                            .py(px(10.))
                            .gap(px(5.))
                            .justify_center()
                            .child(
                                h_flex()
                                    .gap(px(5.))
                                    .items_center()
                                    .min_w(px(0.))
                                    .when(n.pinned, |s| {
                                        s.child(
                                            Icon::new(IconName::Star)
                                                .xsmall()
                                                .text_color(t::amber()),
                                        )
                                    })
                                    .when(n.encrypted, |s| {
                                        s.child(
                                            Icon::new(if is_unlocked {
                                                LucideIcon::LockOpen
                                            } else {
                                                LucideIcon::Lock
                                            })
                                            .xsmall()
                                            .text_color(if is_unlocked {
                                                t::teal()
                                            } else {
                                                t::amber()
                                            }),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .text_size(px(13.5))
                                            .line_height(px(20.))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(t::fg())
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(if n.title.is_empty() {
                                                "无标题".to_string()
                                            } else {
                                                n.title.clone()
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w(px(0.))
                                    .text_size(px(12.))
                                    .line_height(px(18.))
                                    .text_color(if n.encrypted {
                                        if is_unlocked {
                                            t::teal()
                                        } else {
                                            t::amber()
                                        }
                                    } else if n.snippet.is_empty() {
                                        t::fg3()
                                    } else {
                                        t::fg2()
                                    })
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(if n.encrypted {
                                        if is_unlocked {
                                            "已临时解锁 · 编辑将自动加密保存".to_string()
                                        } else {
                                            "已加密笔记 · 点击输入密码解锁".to_string()
                                        }
                                    } else if n.snippet.is_empty() {
                                        "空白笔记".to_string()
                                    } else {
                                        n.snippet.clone()
                                    }),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .h(px(22.))
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.))
                                    .child(
                                        h_flex()
                                            .gap(px(8.))
                                            .items_center()
                                            .min_w(px(0.))
                                            .text_size(px(11.))
                                            .line_height(px(16.))
                                            .text_color(t::fg3())
                                            .child(fmt_rel_time(n.updated))
                                            .child(n.folder.clone())
                                            .when(n.source == "api", |s| {
                                                s.child(
                                                    div()
                                                        .px(px(5.))
                                                        .rounded(px(4.))
                                                        .bg(t::teal_bg())
                                                        .text_color(t::teal())
                                                        .text_size(px(10.))
                                                        .child("API"),
                                                )
                                            })
                                            .when(n.source == "mcp", |s| {
                                                s.child(
                                                    div()
                                                        .px(px(5.))
                                                        .rounded(px(4.))
                                                        .bg(t::violet_bg())
                                                        .text_color(t::violet())
                                                        .text_size(px(10.))
                                                        .child("MCP"),
                                                )
                                            }),
                                    )
                                    .when(show_pin_btn, |s| {
                                        let pin_anim_id = SharedString::from(format!(
                                            "note-desk-pin-{}-{}",
                                            n.id, is_on_desktop
                                        ));
                                        s.child(
                                            div()
                                                .id(("note-desktop-pin", idx))
                                                .w(px(22.))
                                                .h(px(22.))
                                                .rounded(px(6.))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .flex_shrink_0()
                                                .cursor_pointer()
                                                .bg(if is_on_desktop {
                                                    t::amber_bg()
                                                } else {
                                                    gpui::transparent_black()
                                                })
                                                .hover(|h| {
                                                    h.bg(if is_on_desktop {
                                                        t::amber_bg_hover()
                                                    } else {
                                                        t::bg4()
                                                    })
                                                })
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation();
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.toggle_note_desktop_card(
                                                        pin_note_id.clone(),
                                                        cx,
                                                    );
                                                }))
                                                .child(
                                                    Icon::new(LucideIcon::Pin)
                                                        .size(px(12.5))
                                                        .text_color(if is_on_desktop {
                                                            t::amber()
                                                        } else {
                                                            t::fg2()
                                                        }),
                                                )
                                                .with_animation(
                                                    pin_anim_id,
                                                    Animation::new(Duration::from_millis(160))
                                                        .with_easing(ease_out_cubic),
                                                    |el, d| el.opacity(0.25 + 0.75 * d),
                                                ),
                                        )
                                    }),
                            ),
                    );

                if is_just_created {
                    let create_anim_id: SharedString = format!("new-card-{}", n.id).into();
                    card.with_animation(
                        create_anim_id,
                        Animation::new(Duration::from_millis(340)).with_easing(ease_out_cubic),
                        |el, d| el.opacity(d).mt(px((1.0 - d) * -28.0)),
                    )
                    .into_any_element()
                } else {
                    card.into_any_element()
                }
            })
            .collect();

        let list_anim_id: SharedString = format!("list-view-{}", self.view_switch_seq).into();

        let query_str = self.search_input.read(cx).value().to_string();
        let has_query = !query_str.trim().is_empty();
        let search_focused = self.search_focused;
        let search_anim_id: SharedString = format!("search-focus-{}", self.search_focus_seq).into();

        v_flex()
            .w(px(304.))
            .h_full()
            .flex_shrink_0()
            .bg(t::bg1())
            .border_r_1()
            .border_color(t::line())
            .child(
                v_flex()
                    .flex_shrink_0()
                    .p(px(14.))
                    .pb(px(10.))
                    .gap(px(10.))
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                h_flex()
                                    .items_baseline()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(t::fg())
                                            .child(self.view_title()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(t::fg3())
                                            .child(count_label),
                                    ),
                            )
                            .when(self.is_trash_view() && !self.trash_notes.is_empty(), |s| {
                                s.child(
                                    div()
                                        .id("btn-empty-trash")
                                        .px(px(8.))
                                        .py(px(3.))
                                        .rounded(px(6.))
                                        .bg(t::red_bg())
                                        .text_size(px(11.5))
                                        .text_color(t::red())
                                        .hover(|h| h.bg(t::red_bg_hover()))
                                        .active(|a| a.bg(t::red()).text_color(t::fg()))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.request_empty_trash(cx);
                                        }))
                                        .child("清空"),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .id("note-search-box")
                            .w_full()
                            .h(px(34.))
                            .px(px(10.))
                            .gap(px(7.))
                            .items_center()
                            .rounded(px(10.))
                            .bg(if search_focused { t::bg2() } else { t::bg0() })
                            .border_1()
                            .border_color(if search_focused {
                                t::amber().opacity(0.75)
                            } else if has_query {
                                t::line2()
                            } else {
                                t::line()
                            })
                            .when(!search_focused, |s| {
                                s.hover(|h| h.bg(t::bg2()).border_color(t::line2()))
                            })
                            .when(search_focused, |s| {
                                s.shadow(vec![gpui::BoxShadow {
                                    color: gpui::rgba(0xe3b25f26).into(),
                                    offset: gpui::point(px(0.), px(0.)),
                                    blur_radius: px(10.),
                                    spread_radius: px(1.),
                                    inset: false,
                                }])
                            })
                            .cursor_text()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.search_input.update(cx, |s, cx| s.focus(window, cx));
                                }),
                            )
                            .child(
                                Icon::new(IconName::Search)
                                    .xsmall()
                                    .flex_shrink_0()
                                    .text_color(if search_focused || has_query {
                                        t::amber()
                                    } else {
                                        t::fg3()
                                    }),
                            )
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .child(
                                        Input::new(&self.search_input)
                                            .xsmall()
                                            .appearance(false)
                                            .bordered(false),
                                    )
                                    .children(self.caret_for(&self.search_input)),
                            )
                            .when(has_query, |row| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(6.))
                                        .py(px(1.))
                                        .rounded_full()
                                        .bg(t::amber_bg())
                                        .text_size(px(10.5))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(t::amber())
                                        .child(format!("{}", list.len())),
                                )
                                .child(
                                    div()
                                        .id("btn-clear-search")
                                        .size(px(18.))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(t::bg3())
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(11.5))
                                        .text_color(t::fg2())
                                        .hover(|h| h.bg(t::red_bg()).text_color(t::red()))
                                        .active(|a| a.bg(t::red_bg_hover()))
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.search_input.update(cx, |s, cx| {
                                                    s.set_value("", window, cx);
                                                    s.focus(window, cx);
                                                });
                                                cx.notify();
                                            }),
                                        )
                                        .child("×"),
                                )
                            })
                            .with_animation(
                                search_anim_id,
                                Animation::new(Duration::from_millis(180))
                                    .with_easing(ease_out_cubic),
                                |el, d| el.opacity(0.82 + 0.18 * d),
                            ),
                    ),
            )
            .child(
                div()
                    .id("note-list-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .overflow_y_scrollbar()
                    .child(
                        v_flex()
                            .relative()
                            .w_full()
                            .gap(px(4.))
                            .pl(px(8.))
                            .pr(px(16.))
                            .pb(px(24.))
                            .children(sliding_indicator)
                            .when(items.is_empty(), |s| {
                                s.child(
                                    v_flex()
                                        .flex_shrink_0()
                                        .py(px(48.))
                                        .items_center()
                                        .gap(px(12.))
                                        .text_color(t::fg3())
                                        .text_size(px(12.5))
                                        .child("这里还没有笔记")
                                        .child(
                                            div()
                                                .id("empty-new-btn")
                                                .px(px(12.))
                                                .py(px(6.))
                                                .rounded(px(7.))
                                                .bg(t::bg3())
                                                .border_1()
                                                .border_color(t::line2())
                                                .text_color(t::fg())
                                                .hover(|h| h.bg(t::bg4()).border_color(t::fg3()))
                                                .active(|a| a.bg(t::bg2()))
                                                .cursor_pointer()
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.create_new_note(None, None, None, window, cx);
                                                }))
                                                .child("新建笔记"),
                                        ),
                                )
                            })
                            .children(items)
                            .with_animation(
                                list_anim_id,
                                Animation::new(Duration::from_millis(180))
                                    .with_easing(ease_out_cubic),
                                |el, d| el.opacity(0.35 + 0.65 * d),
                            ),
                    ),
            )
    }
}
