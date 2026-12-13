//! Left navigation rail: New Note, smart views, nested folders, tag CRUD, and version and sync footer.

use super::MyNoteApp;
use super::helpers::{ease_out_cubic, kbd_chip};
use super::state::{ContextMenuKind, SettingsTab};
use crate::theme as t;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt, AnyElement, AppContext as _, Context, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, Render, SharedString, SpringAnimation,
    SpringConfig, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use std::time::Duration;

#[derive(Clone)]
struct DragFolder {
    path: String,
    name: String,
}

struct DragFolderBadge {
    name: String,
}

impl Render for DragFolderBadge {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .px(px(10.))
            .py(px(5.))
            .gap(px(6.))
            .items_center()
            .rounded(px(7.))
            .bg(t::bg3())
            .border_1()
            .border_color(t::amber())
            .text_size(px(12.5))
            .text_color(t::fg())
            .child(Icon::new(IconName::Folder).xsmall().text_color(t::amber()))
            .child(self.name.clone())
    }
}

impl MyNoteApp {
    pub(super) fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let total = self.notes.len();
        let pinned = self.notes.iter().filter(|n| n.pinned).count();
        let api_cnt = self
            .notes
            .iter()
            .filter(|n| n.source == "api" || n.source == "mcp")
            .count();
        let trash_cnt = self.trash_notes.len();

        let nav_row = |id: &'static str,
                       view_key: &'static str,
                       label: &'static str,
                       icon: IconName,
                       count: usize,
                       active: bool,
                       accent_teal: bool,
                       cx: &mut Context<Self>| {
            let icon_color = if active {
                if accent_teal { t::teal() } else { t::amber() }
            } else {
                t::fg3()
            };
            h_flex()
                .id(id)
                .h(px(32.))
                .flex_shrink_0()
                .pl(px(14.))
                .pr(px(9.))
                .gap(px(8.))
                .items_center()
                .rounded(px(7.))
                .when(active, |s| s.text_color(t::fg()))
                .when(!active, |s| {
                    s.text_color(t::fg2())
                        .hover(|h| h.bg(t::hover_subtle()).text_color(t::fg()))
                })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.view = view_key.into();
                    this.view_switch_seq = this.view_switch_seq.wrapping_add(1);
                    this.prev_selected_idx = None;
                    let list = this.filtered_notes(cx);
                    if !list
                        .iter()
                        .any(|n| Some(&n.id) == this.active_note.as_ref().map(|a| &a.id))
                    {
                        this.select_note(list.first().map(|n| n.id.clone()), window, cx);
                    }
                    cx.notify();
                }))
                .child(Icon::new(icon).xsmall().text_color(icon_color))
                .child(div().flex_1().text_size(px(13.)).child(label))
                .when(count > 0, |s| {
                    s.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(t::fg3())
                            .child(count.to_string()),
                    )
                })
        };

        let ordered_folders = self.ordered_folders();
        let visible_folders: Vec<_> = ordered_folders
            .iter()
            .filter(|f| {
                // Hide if any ancestor folder is collapsed
                let mut cur = f.parent.as_deref();
                while let Some(p) = cur {
                    if self.collapsed_folders.contains(p) {
                        return false;
                    }
                    cur = p.rfind('/').map(|i| &p[..i]);
                }
                true
            })
            .collect();

        // Compute exact Y coordinate of the active sidebar item for continuous physics spring glide:
        // Smart views: 4 rows * 34px stride (32px height + 2px gap) = 0, 34, 68, 102
        // Folder header: mt(14) + h(22) + mb(4) + gap(2) => folders start at y = 178.0, stride 34.0
        let active_sidebar_target: Option<(f32, bool)> = match self.view.as_str() {
            "all" => Some((0.0, false)),
            "pinned" => Some((34.0, false)),
            "api" => Some((68.0, true)),
            "trash" => Some((102.0, false)),
            v if v.starts_with("f:") => {
                let target_path = &v[2..];
                visible_folders
                    .iter()
                    .position(|f| f.path == target_path)
                    .map(|vis_idx| (178.0 + (vis_idx as f32) * 34.0, false))
            }
            _ => None,
        };

        let sidebar_spring_pill: Option<AnyElement> =
            active_sidebar_target.map(|(target_y, is_teal)| {
                let bar_color = if is_teal { t::teal() } else { t::amber() };
                div()
                    .absolute()
                    .left(px(10.))
                    .right(px(16.))
                    .h(px(32.))
                    .pl(px(5.))
                    .rounded(px(7.))
                    .bg(t::bg2())
                    .flex()
                    .items_center()
                    .child(div().w(px(2.5)).h(px(16.)).rounded(px(2.)).bg(bar_color))
                    .with_spring(
                        "sidebar-active-spring",
                        SpringAnimation::new(SpringConfig::new(420.0, 38.0, 1.0))
                            .to(px(target_y))
                            .with_epsilon(0.25),
                        |el, y| el.top(y),
                    )
                    .into_any_element()
            });

        let folder_rows: Vec<AnyElement> = visible_folders
            .iter()
            .enumerate()
            .map(|(idx, f)| {
                let f_path = f.path.clone();
                let f_toggle = f.path.clone();
                let f_drop = f.path.clone();
                let f_ctx = f.path.clone();
                let active = self.view == format!("f:{}", f.path);
                let has_children = ordered_folders
                    .iter()
                    .any(|other| other.parent.as_deref() == Some(f.path.as_str()));
                let is_collapsed = self.collapsed_folders.contains(&f.path);
                let is_collapsing_self = self.collapsing_folders.contains(&f.path);
                let chevron_collapsed = is_collapsed || is_collapsing_self;
                let indent = px(11. + (f.depth as f32) * 14.);
                let can_del = f.path != "收件箱";

                // Check if any ancestor is currently playing its collapse animation
                let is_collapsing_child = {
                    let mut cur = f.parent.as_deref();
                    let mut found = false;
                    while let Some(p) = cur {
                        if self.collapsing_folders.contains(p) {
                            found = true;
                            break;
                        }
                        cur = p.rfind('/').map(|i| &p[..i]);
                    }
                    found
                };

                let is_newly_expanded_child = !is_collapsing_child
                    && self
                        .last_expanded_folder
                        .as_deref()
                        .map(|p| f.path.starts_with(&format!("{}/", p)))
                        .unwrap_or(false);

                let row = h_flex()
                    .id(("folder-row", idx))
                    .group("folder-item")
                    .h(px(32.))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .pl(indent)
                    .pr(px(9.))
                    .gap(px(5.))
                    .items_center()
                    .rounded(px(7.))
                    .border_t_2()
                    .border_color(gpui::transparent_black())
                    .when(active, |s| s.text_color(t::fg()))
                    .when(!active, |s| {
                        s.text_color(t::fg2())
                            .hover(|h| h.bg(t::hover_subtle()).text_color(t::fg()))
                    })
                    .cursor_pointer()
                    .on_drag(
                        DragFolder {
                            path: f.path.clone(),
                            name: f.name.clone(),
                        },
                        |drag, _, _, cx| {
                            cx.new(|_| DragFolderBadge {
                                name: drag.name.clone(),
                            })
                        },
                    )
                    .drag_over::<DragFolder>(|style, _, _, _| style.border_color(t::amber()))
                    .on_drop(cx.listener(move |this, dragged: &DragFolder, _, cx| {
                        this.reorder_folder(&dragged.path, &f_drop, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.open_context_menu(
                                ContextMenuKind::Folder {
                                    path: f_ctx.clone(),
                                    can_delete: can_del,
                                },
                                ev.position,
                                cx,
                            );
                        }),
                    )
                    .when(cfg!(target_os = "macos"), |el| {
                        let f_ctx2 = f.path.clone();
                        el.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                if ev.modifiers.control {
                                    cx.stop_propagation();
                                    this.open_context_menu(
                                        ContextMenuKind::Folder {
                                            path: f_ctx2.clone(),
                                            can_delete: can_del,
                                        },
                                        ev.position,
                                        cx,
                                    );
                                }
                            }),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.view = format!("f:{}", f_path);
                        this.view_switch_seq = this.view_switch_seq.wrapping_add(1);
                        this.prev_selected_idx = None;
                        let list = this.filtered_notes(cx);
                        if !list
                            .iter()
                            .any(|n| Some(&n.id) == this.active_note.as_ref().map(|a| &a.id))
                        {
                            this.select_note(list.first().map(|n| n.id.clone()), window, cx);
                        }
                        cx.notify();
                    }))
                    .child(if has_children {
                        div()
                            .id(("f-chev", idx))
                            .w(px(16.))
                            .h(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .text_color(t::fg3())
                            .hover(|s| s.bg(t::bg4()).text_color(t::fg()))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_folder_collapse(&f_toggle, cx);
                            }))
                            .child(
                                Icon::new(if chevron_collapsed {
                                    IconName::ChevronRight
                                } else {
                                    IconName::ChevronDown
                                })
                                .xsmall(),
                            )
                            .into_any_element()
                    } else {
                        div().w(px(16.)).h(px(16.)).into_any_element()
                    })
                    .child(Icon::new(IconName::Folder).xsmall().text_color(if active {
                        t::amber()
                    } else {
                        t::fg3()
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(13.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(f.name.clone()),
                    )
                    .when(f.note_count > 0, |s| {
                        s.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(t::fg3())
                                .child(f.note_count.to_string()),
                        )
                    });

                if is_collapsing_child {
                    let anim_id: SharedString =
                        format!("f-col-{}-{}", self.folder_anim_seq, idx).into();
                    row.with_animation(
                        anim_id,
                        Animation::new(Duration::from_millis(220)).with_easing(ease_out_cubic),
                        |el, d| {
                            let k = 1.0 - d;
                            el.h(px(32.0 * k)).opacity(k).mt(px(-2.0 * d))
                        },
                    )
                    .into_any_element()
                } else if is_newly_expanded_child {
                    let anim_id: SharedString =
                        format!("f-exp-{}-{}", self.folder_anim_seq, idx).into();
                    row.with_animation(
                        anim_id,
                        Animation::new(Duration::from_millis(220)).with_easing(ease_out_cubic),
                        |el, d| el.h(px(32.0 * d)).opacity(d).mt(px(-2.0 * (1.0 - d))),
                    )
                    .into_any_element()
                } else {
                    row.into_any_element()
                }
            })
            .collect();

        let tag_chips: Vec<AnyElement> = self
            .tags
            .iter()
            .enumerate()
            .map(|(idx, tag)| {
                let tag_name = tag.name.clone();
                let tag_ctx = tag.name.clone();
                let active = self.view == format!("t:{}", tag.name);
                h_flex()
                    .id(("tag-chip", idx))
                    .h(px(26.))
                    .px(px(9.))
                    .gap(px(5.))
                    .items_center()
                    .rounded(px(6.))
                    .border_1()
                    .when(active, |s| {
                        s.bg(t::amber_bg())
                            .border_color(t::amber())
                            .text_color(t::amber())
                    })
                    .when(!active, |s| {
                        s.bg(t::bg1())
                            .border_color(t::line())
                            .text_color(t::fg2())
                            .hover(|h| h.bg(t::bg3()).text_color(t::fg()))
                    })
                    .text_size(px(11.5))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.open_context_menu(
                                ContextMenuKind::Tag {
                                    name: tag_ctx.clone(),
                                },
                                ev.position,
                                cx,
                            );
                        }),
                    )
                    .when(cfg!(target_os = "macos"), |el| {
                        let tag_ctx2 = tag.name.clone();
                        el.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                if ev.modifiers.control {
                                    cx.stop_propagation();
                                    this.open_context_menu(
                                        ContextMenuKind::Tag {
                                            name: tag_ctx2.clone(),
                                        },
                                        ev.position,
                                        cx,
                                    );
                                }
                            }),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.view = format!("t:{}", tag_name);
                        this.view_switch_seq = this.view_switch_seq.wrapping_add(1);
                        this.prev_selected_idx = None;
                        let list = this.filtered_notes(cx);
                        this.select_note(list.first().map(|n| n.id.clone()), window, cx);
                        cx.notify();
                    }))
                    .child(format!("#{}", tag.name))
                    .child(div().text_color(t::fg3()).child(tag.count.to_string()))
                    .into_any_element()
            })
            .collect();

        let has_tags = !tag_chips.is_empty();

        v_flex()
            .w(px(232.))
            .h_full()
            .flex_shrink_0()
            .bg(t::bg0())
            .border_r_1()
            .border_color(t::line())
            .child(
                div().flex_shrink_0().px(px(10.)).pt(px(10.)).child(
                    h_flex()
                        .id("btn-new-note")
                        .h(px(34.))
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(8.))
                        .bg(t::bg2())
                        .border_1()
                        .border_color(t::line())
                        .hover(|s| s.bg(t::bg3()).border_color(t::line2()))
                        .active(|a| a.bg(t::bg4()))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.create_new_note(None, None, None, window, cx);
                        }))
                        .child(Icon::new(IconName::Plus).xsmall().text_color(t::amber()))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(13.))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(t::fg())
                                .child("新建笔记"),
                        )
                        .child(kbd_chip(&mynote_core::format_shortcut_display(
                            &self.config.shortcuts.new_note,
                        ))),
                ),
            )
            .child(
                div()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .overflow_y_scrollbar()
                    .mt(px(10.))
                    .child(
                        v_flex()
                            .relative()
                            .w_full()
                            .gap(px(2.))
                            .pl(px(10.))
                            .pr(px(16.))
                            .pb(px(12.))
                            .children(sidebar_spring_pill)
                            .child(nav_row(
                                "nav-all",
                                "all",
                                "全部笔记",
                                IconName::File,
                                total,
                                self.view == "all",
                                false,
                                cx,
                            ))
                            .child(nav_row(
                                "nav-pinned",
                                "pinned",
                                "置顶",
                                IconName::Star,
                                pinned,
                                self.view == "pinned",
                                false,
                                cx,
                            ))
                            .child(nav_row(
                                "nav-api",
                                "api",
                                "来自 AI / API",
                                IconName::Bot,
                                api_cnt,
                                self.view == "api",
                                true,
                                cx,
                            ))
                            .child(nav_row(
                                "nav-trash",
                                "trash",
                                "回收站",
                                IconName::Delete,
                                trash_cnt,
                                self.view == "trash",
                                false,
                                cx,
                            ))
                            .child(
                                h_flex()
                                    .id("folder-section-header")
                                    .h(px(22.))
                                    .flex_shrink_0()
                                    .mt(px(14.))
                                    .mb(px(4.))
                                    .px(px(8.))
                                    .rounded(px(5.))
                                    .items_center()
                                    .justify_between()
                                    .hover(|s| s.bg(t::hover_subtle()))
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            this.open_context_menu(
                                                ContextMenuKind::FolderSection,
                                                ev.position,
                                                cx,
                                            );
                                        }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(t::fg3())
                                            .child("文件夹"),
                                    ),
                            )
                            .children(folder_rows)
                            .child(
                                h_flex()
                                    .id("tag-section-header")
                                    .flex_shrink_0()
                                    .mt(px(14.))
                                    .mb(px(6.))
                                    .px(px(8.))
                                    .py(px(3.))
                                    .rounded(px(5.))
                                    .items_center()
                                    .justify_between()
                                    .hover(|s| s.bg(t::hover_subtle()))
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            this.open_context_menu(
                                                ContextMenuKind::TagSection,
                                                ev.position,
                                                cx,
                                            );
                                        }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(t::fg3())
                                            .child("标签"),
                                    ),
                            )
                            .when(has_tags, |s| {
                                s.child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .flex_wrap()
                                        .gap(px(5.))
                                        .px(px(4.))
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                                cx.stop_propagation();
                                                this.open_context_menu(
                                                    ContextMenuKind::TagSection,
                                                    ev.position,
                                                    cx,
                                                );
                                            }),
                                        )
                                        .children(tag_chips),
                                )
                            })
                            .when(!has_tags, |s| {
                                s.child(
                                    div()
                                        .id("tag-empty-hint")
                                        .flex_shrink_0()
                                        .px(px(8.))
                                        .py(px(4.))
                                        .rounded(px(6.))
                                        .text_size(px(11.5))
                                        .text_color(t::fg3())
                                        .hover(|h| h.bg(t::hover_subtle()))
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                                cx.stop_propagation();
                                                this.open_context_menu(
                                                    ContextMenuKind::TagSection,
                                                    ev.position,
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child("右键新建标签"),
                                )
                            }),
                    ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .mx(px(10.))
                    .mb(px(10.))
                    .mt(px(6.))
                    .pt(px(8.))
                    .border_t_1()
                    .border_color(t::line())
                    .gap(px(4.))
                    .items_center()
                    .child(
                        h_flex()
                            .flex_1()
                            .h(px(30.))
                            .px(px(8.))
                            .gap(px(8.))
                            .items_center()
                            .child(div().w(px(7.)).h(px(7.)).rounded(px(99.)).bg(t::teal()))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(t::fg3())
                                    .child(concat!(
                                        "V",
                                        env!("CARGO_PKG_VERSION_MAJOR"),
                                        ".",
                                        env!("CARGO_PKG_VERSION_MINOR"),
                                        ".",
                                        env!("CARGO_PKG_VERSION_PATCH"),
                                    )),
                            ),
                    )
                    .when(self.config.secure && self.config.local_path.is_none(), |r| {
                        r.child(
                            div()
                                .id("lock-vault")
                                .cursor_pointer()
                                .text_size(px(11.))
                                .text_color(t::fg3())
                                .child("锁定")
                                .on_click(cx.listener(|this, _, w, cx| this.lock_vault(w, cx))),
                        )
                    })
                    .child(
                        h_flex()
                            .id("sync-link")
                            .h(px(30.))
                            .px(px(6.))
                            .rounded(px(7.))
                            .text_size(px(11.5))
                            .text_color(if self.guard.status.starts_with("同步失败") {
                                t::amber()
                            } else {
                                t::fg3()
                            })
                            .hover(|s| s.bg(t::hover_subtle()).text_color(t::fg()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_settings(SettingsTab::Account, cx)
                            }))
                            .child(self.guard.short_status()),
                    )
                    .child(
                        div()
                            .id("btn-settings")
                            .w(px(30.))
                            .h(px(30.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(7.))
                            .text_color(t::fg3())
                            .hover(|s| s.bg(t::bg3()).text_color(t::fg()))
                            .active(|a| a.bg(t::bg4()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_settings(SettingsTab::Storage, cx);
                            }))
                            .child(Icon::new(IconName::Settings).xsmall()),
                    ),
            )
    }
}
