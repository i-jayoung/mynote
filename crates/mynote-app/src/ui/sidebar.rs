//! Left navigation rail: New Note, smart views, nested folders, tag CRUD, and version and sync footer.

use super::MyNoteApp;
use super::helpers::Pressable as _;
use super::helpers::{ease_out_cubic, kbd_chip};
use super::state::{ContextMenuKind, SettingsTab};
use crate::theme as t;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnimationExt, AnyElement, AppContext as _, Context, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, Render, SpringAnimation,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

fn navigation_accent(view: &str) -> gpui::Hsla {
    match view {
        "api" => t::violet(),
        "trash" => t::red(),
        _ => t::amber(),
    }
}

const FOLDER_DURATION: Duration = Duration::from_millis(220);

struct FolderMotion {
    started: Instant,
    from: f32,
}

#[derive(Default)]
pub(super) struct FolderTree {
    pub(super) collapsed: HashSet<String>,
    motions: HashMap<String, FolderMotion>,
}

impl FolderTree {
    pub(super) fn toggle(&mut self, path: &str, now: Instant) {
        let from = self.openness(path, now);
        if !self.collapsed.remove(path) {
            self.collapsed.insert(path.to_owned());
        }
        self.motions
            .insert(path.to_owned(), FolderMotion { started: now, from });
    }

    fn openness(&self, path: &str, now: Instant) -> f32 {
        let target = if self.collapsed.contains(path) {
            0.0
        } else {
            1.0
        };
        let Some(motion) = self.motions.get(path) else {
            return target;
        };
        let progress = now
            .duration_since(motion.started)
            .div_duration_f32(FOLDER_DURATION);
        motion.from + (target - motion.from) * ease_out_cubic(progress.min(1.0))
    }

    // A folder's own toggle only affects its descendants, never its own row.
    fn row_fraction(&self, mut parent: Option<&str>, now: Instant) -> Option<f32> {
        let mut fraction = 1.0;
        while let Some(path) = parent {
            if self.motions.contains_key(path) {
                fraction *= self.openness(path, now);
            } else if self.collapsed.contains(path) {
                return None;
            }
            parent = path.rsplit_once('/').map(|(ancestor, _)| ancestor);
        }
        Some(fraction)
    }

    fn advance(&mut self, now: Instant, reduce_motion: bool) -> bool {
        self.motions.retain(|_, motion| {
            !reduce_motion && now.duration_since(motion.started) < FOLDER_DURATION
        });
        !self.motions.is_empty()
    }
}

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
    pub(super) fn render_sidebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let now = cx.background_executor().now();
        if self.folder_tree.advance(now, cx.reduce_motion()) {
            window.request_animation_frame();
        }
        let compact_footer = self.widths()[0] < 210.;
        let (sync_label, sync_dot) =
            super::security::sync_indicator(self.guard.display_status(), cx.reduce_motion());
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
                       cx: &mut Context<Self>| {
            let icon_color = if active {
                navigation_accent(view_key)
            } else {
                t::fg3()
            };
            h_flex()
                .id(id)
                .when(view_key == "tasks", |s| {
                    let hint = format!("未完成 {count} 项，逾期 {} 项", self.todos.late);
                    s.tooltip(move |_, cx| {
                        cx.new(|_| super::tab_view::TabBadge(0, hint.clone()))
                            .into()
                    })
                })
                .h(px(32.))
                .flex_shrink_0()
                .pl(px(14.))
                .pr(px(9.))
                .gap(px(8.))
                .items_center()
                .rounded(px(7.))
                .when(active, |s| s.text_color(t::list_selected_text()))
                .when(!active, |s| s.text_color(t::fg2()))
                .list_feedback(active)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.flush_save_sync(cx);
                    if this.saving {
                        return;
                    }
                    if view_key == "tasks" {
                        this.open_tasks(window, cx);
                        this.view = "tasks".into();
                        return;
                    }
                    if view_key == "today" {
                        this.today(window, cx);
                        return;
                    }
                    if view_key == "recent" {
                        this.open_recent(window, cx);
                        return;
                    }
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
                .child(
                    match view_key {
                        "recent" => Icon::new(gpui_kit_assets::IconName::Clock),
                        "today" => Icon::new(gpui_kit_assets::IconName::Calendar),
                        _ => Icon::new(icon),
                    }
                    .xsmall()
                    .text_color(icon_color),
                )
                .child(div().flex_1().text_size(px(13.)).child(label))
                .when(count > 0, |s| {
                    s.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(if view_key == "tasks" && self.todos.late > 0 {
                                t::red()
                            } else if active {
                                t::list_selected_count()
                            } else {
                                t::fg3()
                            })
                            .child(count.to_string()),
                    )
                })
        };

        let ordered_folders = self.ordered_folders();
        let visible_folders: Vec<_> = ordered_folders
            .iter()
            .filter_map(|f| {
                self.folder_tree
                    .row_fraction(f.parent.as_deref(), now)
                    .map(|fraction| (f, fraction))
            })
            .collect();

        let active_sidebar_target: Option<f32> = match self.view.as_str() {
            "recent" => Some(0.),
            "all" => Some(34.),
            "pinned" => Some(68.),
            "tasks" => Some(102.),
            "api" => Some(136.),
            "trash" => Some(170.),
            v if v.starts_with("f:") => {
                let target_path = &v[2..];
                visible_folders
                    .iter()
                    .position(|(f, _)| f.path == target_path)
                    .map(|vis_idx| 246.0 + (vis_idx as f32) * 34.0)
            }
            _ => None,
        };

        let sidebar_spring_pill: Option<AnyElement> = active_sidebar_target.map(|target_y| {
            let target_y = target_y + 34.;
            let bar_color = navigation_accent(&self.view);
            div()
                .absolute()
                .left(px(10.))
                .right(px(16.))
                .h(px(32.))
                .pl(px(5.))
                .rounded(px(7.))
                .bg(t::list_selected())
                .flex()
                .items_center()
                .child(div().w(px(2.5)).h(px(16.)).rounded(px(2.)).bg(bar_color))
                .with_spring(
                    "sidebar-active-spring",
                    SpringAnimation::new(super::helpers::selection_spring())
                        .to(px(target_y))
                        .with_epsilon(0.25),
                    |el, y| el.top(y),
                )
                .into_any_element()
        });

        let folder_rows: Vec<AnyElement> = visible_folders
            .iter()
            .enumerate()
            .map(|(idx, &(f, fraction))| {
                let f_path = f.path.clone();
                let f_toggle = f.path.clone();
                let f_drop = f.path.clone();
                let f_ctx = f.path.clone();
                let active = self.view == format!("f:{}", f.path);
                let has_children = ordered_folders
                    .iter()
                    .any(|other| other.parent.as_deref() == Some(f.path.as_str()));
                let chevron_collapsed = self.folder_tree.collapsed.contains(&f.path);
                let indent = px(11. + (f.depth as f32) * 14.);
                let can_del = f.path != self.folder_names.root();

                h_flex()
                    .id(("folder-row", idx))
                    .group("folder-item")
                    .h(px(32. * fraction))
                    .when(fraction < 1., |row| {
                        row.opacity(fraction).mt(px(-2. * (1. - fraction)))
                    })
                    .flex_shrink_0()
                    .overflow_hidden()
                    .pl(indent)
                    .pr(px(9.))
                    .gap(px(5.))
                    .items_center()
                    .rounded(px(7.))
                    .border_t_2()
                    .border_color(gpui::transparent_black())
                    .when(active, |s| s.text_color(t::list_selected_text()))
                    .when(!active, |s| s.text_color(t::fg2()))
                    .list_feedback(active)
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
                            .pressable()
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
                                .text_color(if active {
                                    t::list_selected_count()
                                } else {
                                    t::fg3()
                                })
                                .child(f.note_count.to_string()),
                        )
                    })
                    .into_any_element()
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
                    .pressable()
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
            .w(px(self.widths()[0]))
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
                        .pressable()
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
                                "nav-today",
                                "today",
                                "今日笔记",
                                IconName::File,
                                0,
                                false,
                                cx,
                            ))
                            .child(nav_row(
                                "nav-recent",
                                "recent",
                                "最近访问",
                                IconName::File,
                                self.workspace.recent.len(),
                                self.view == "recent",
                                cx,
                            ))
                            .child(nav_row(
                                "nav-all",
                                "all",
                                "全部笔记",
                                IconName::File,
                                total,
                                self.view == "all",
                                cx,
                            ))
                            .child(nav_row(
                                "nav-pinned",
                                "pinned",
                                "置顶笔记",
                                IconName::Star,
                                pinned,
                                self.view == "pinned",
                                cx,
                            ))
                            .child(nav_row(
                                "nav-tasks",
                                "tasks",
                                "待办事项",
                                IconName::File,
                                self.todos.pending,
                                self.view == "tasks",
                                cx,
                            ))
                            .child(nav_row(
                                "nav-api",
                                "api",
                                "来自 AI / API",
                                IconName::Bot,
                                api_cnt,
                                self.view == "api",
                                cx,
                            ))
                            .child(nav_row(
                                "nav-trash",
                                "trash",
                                "回收站",
                                IconName::Delete,
                                trash_cnt,
                                self.view == "trash",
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
                                    .when(cfg!(target_os = "macos"), |el| {
                                        el.on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                                if ev.modifiers.control {
                                                    cx.stop_propagation();
                                                    this.open_context_menu(
                                                        ContextMenuKind::FolderSection,
                                                        ev.position,
                                                        cx,
                                                    );
                                                }
                                            }),
                                        )
                                    })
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
                                        .child("暂无标签"),
                                )
                            }),
                    ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .mx(px(if compact_footer { 4. } else { 10. }))
                    .mb(px(10.))
                    .mt(px(6.))
                    .pt(px(8.))
                    .border_t_1()
                    .border_color(t::line())
                    .gap(px(if compact_footer { 2. } else { 4. }))
                    .items_center()
                    .child(
                        h_flex()
                            .id("about-updates")
                            .pressable()
                            .rounded(px(7.))
                            .hover(|s| s.bg(t::hover_subtle()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_settings(SettingsTab::Updates, cx);
                            }))
                            .flex_1()
                            .h(px(30.))
                            .px(px(if compact_footer { 2. } else { 8. }))
                            .whitespace_nowrap()
                            .items_center()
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
                    .when(
                        self.config.secure && self.config.local_path.is_none(),
                        |r| {
                            r.child(
                                div()
                                    .id("lock-vault")
                                    .pressable()
                                    .text_size(px(11.))
                                    .text_color(t::fg3())
                                    .child("锁定")
                                    .on_click(cx.listener(|this, _, w, cx| this.lock_vault(w, cx))),
                            )
                        },
                    )
                    .child(
                        h_flex()
                            .id("sync-link")
                            .h(px(30.))
                            .px(px(if compact_footer { 2. } else { 6. }))
                            .rounded(px(7.))
                            .text_size(px(11.5))
                            .text_color(if self.guard.status.starts_with("同步失败") {
                                t::amber()
                            } else {
                                t::fg3()
                            })
                            .hover(|s| s.bg(t::hover_subtle()).text_color(t::fg()))
                            .pressable()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_settings(SettingsTab::Account, cx)
                            }))
                            .items_center()
                            .gap(px(if compact_footer { 4. } else { 6. }))
                            .whitespace_nowrap()
                            .child(sync_dot)
                            .child(sync_label),
                    )
                    .child(
                        div()
                            .id("btn-settings")
                            .w(px(if compact_footer { 24. } else { 30. }))
                            .h(px(30.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(7.))
                            .text_color(t::fg3())
                            .hover(|s| s.bg(t::bg3()).text_color(t::fg()))
                            .active(|a| a.bg(t::bg4()))
                            .pressable()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_settings(SettingsTab::Shortcuts, cx);
                            }))
                            .child(Icon::new(IconName::Settings).xsmall()),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapse_after_reopening_inbox_only_shrinks_grandchildren() {
        let mut tree = FolderTree::default();
        let inbox = "收件箱";
        let test = "收件箱/test";
        let mut now = Instant::now();
        tree.toggle(inbox, now);
        now += FOLDER_DURATION;
        assert!(!tree.advance(now, false));
        assert_eq!(tree.row_fraction(Some(test), now), None);
        tree.toggle(inbox, now);
        now += FOLDER_DURATION;
        assert!(!tree.advance(now, false));
        assert_eq!(tree.row_fraction(Some(test), now), Some(1.0));

        tree.toggle(test, now);
        let mut previous = 1.0;
        for step in 1..5 {
            let frame = now + FOLDER_DURATION * step / 5;
            assert!(tree.advance(frame, false));
            assert_eq!(tree.row_fraction(Some(inbox), frame), Some(1.0));
            let child = tree.row_fraction(Some(test), frame).unwrap();
            assert!(child > 0.0 && child < previous);
            previous = child;
        }
        now += FOLDER_DURATION;
        assert!(!tree.advance(now, false));
        assert_eq!(tree.row_fraction(Some(inbox), now), Some(1.0));
        assert_eq!(tree.row_fraction(Some(test), now), None);
    }

    #[test]
    fn reversing_and_overlapping_toggles_preserve_progress() {
        let mut tree = FolderTree::default();
        let mut now = Instant::now();
        tree.toggle("a", now);
        now += FOLDER_DURATION / 4;
        let partial = tree.row_fraction(Some("a"), now).unwrap();
        assert!(partial > 0.0 && partial < 1.0);
        tree.toggle("a", now);
        assert_eq!(tree.row_fraction(Some("a"), now), Some(partial));
        now += FOLDER_DURATION / 4;
        let reopening = tree.row_fraction(Some("a"), now).unwrap();
        tree.toggle("a/b", now);
        assert!(reopening > partial && reopening < 1.0);
        assert_eq!(tree.row_fraction(Some("a"), now), Some(reopening));
        assert_eq!(tree.row_fraction(Some("a/b"), now), Some(reopening));
        assert_eq!(tree.row_fraction(Some("another"), now), Some(1.0));
        assert!(!tree.advance(now, true));
        assert_eq!(tree.row_fraction(Some("a"), now), Some(1.0));
        assert_eq!(tree.row_fraction(Some("a/b"), now), None);
    }
}
