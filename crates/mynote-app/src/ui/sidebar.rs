//! Left navigation rail: New Note, smart views, nested folders, tag CRUD, and version and sync footer.

use super::MyNoteApp;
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
use gpui_kit_assets::IconName as Symbol;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

fn navigation_accent(view: &str) -> gpui::Hsla {
    match view {
        "api" => t::violet(),
        "archive" => t::archive_green(),
        "trash" => t::red(),
        _ => t::amber(),
    }
}

// Resolve background and foreground in the same frame. Only the thin
// indicator follows a spring, so an old row never retains the selection fill.
fn navigation_row(row: gpui::Stateful<gpui::Div>, active: bool) -> gpui::Stateful<gpui::Div> {
    let row = row.cursor_pointer();
    if active {
        row.bg(t::list_selected())
            .text_color(t::list_selected_text())
            // Keep GPUI tracking pointer exits while selected. Otherwise the
            // next text layout can reuse hover from before the click.
            .hover(|s| s)
    } else {
        row.hover(|s| s.bg(t::list_hover()).text_color(t::fg()))
    }
}

const FOLDER_DURATION: Duration = Duration::from_millis(220);
const NEW_NOTE_LABEL: &str = "新建笔记";
const NAV_LABEL_SIZE: f32 = 13.;
const NEW_NOTE_PADDING: f32 = 10.;
const NEW_NOTE_GAP: f32 = 8.;
const NEW_NOTE_ICON: f32 = 14.;

struct FolderMotion {
    started: Instant,
    from: f32,
}

#[cfg(all(test, windows))]
type NavProbe = std::rc::Rc<
    std::cell::RefCell<HashMap<&'static str, (gpui::Bounds<gpui::Pixels>, gpui::Hsla)>>,
>;

// Text runs are shaped during layout, before the row background is painted.
#[cfg(all(test, windows))]
#[derive(IntoElement)]
struct NavLabelProbe {
    rows: NavProbe,
    key: &'static str,
    label: &'static str,
}

#[cfg(all(test, windows))]
impl gpui::RenderOnce for NavLabelProbe {
    fn render(self, window: &mut Window, _: &mut gpui::App) -> impl IntoElement {
        self.rows.borrow_mut().entry(self.key).or_default().1 = window.text_style().color;
        self.label
    }
}

#[derive(Default)]
pub(super) struct FolderTree {
    #[cfg(all(test, windows))]
    pub(super) nav_probe: NavProbe,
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
    // Derive a layout minimum without overwriting the user's saved divider position.
    pub(super) fn measure_sidebar(&mut self, window: &Window) {
        let badge = mynote_core::format_shortcut_display(&self.config.shortcuts.new_note);
        if self.tab_ui.sidebar_min_width > 0. && self.tab_ui.new_note_badge == badge {
            return;
        }
        let mut run = window.text_style().to_run(NEW_NOTE_LABEL.len());
        run.font.weight = gpui::FontWeight::MEDIUM;
        let title = window.text_system().shape_line(
            NEW_NOTE_LABEL.into(),
            px(NAV_LABEL_SIZE),
            &[run],
            None,
        );
        // Outer gutter, button padding, two gaps, icon and three vertical borders.
        self.tab_ui.sidebar_min_width = 4. * NEW_NOTE_PADDING
            + NEW_NOTE_GAP
            + NEW_NOTE_ICON
            + 3.
            + f32::from(title.width).ceil()
            + if badge.is_empty() {
                0.
            } else {
                NEW_NOTE_GAP + super::helpers::kbd_chip_width(window, &badge)
            };
        self.tab_ui.new_note_badge = badge;
    }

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
        let archived = self
            .notes
            .iter()
            .filter(|n| n.archived_at.is_some())
            .count();
        let total = self.notes.len() - archived;
        let pinned = self
            .notes
            .iter()
            .filter(|n| n.pinned && n.archived_at.is_none())
            .count();
        let trash_cnt = self.trash_notes.len();
        let selected = if self
            .tab_ui
            .today_selection
            .as_ref()
            .is_some_and(|(day, id)| {
                self.active_note.as_ref().is_some_and(|note| note.id == *id)
                    && *day == mynote_core::clock::local_now().date()
            }) {
            "today"
        } else {
            self.view.as_str()
        };

        const ROW_HEIGHT: f32 = 32.;
        const GAP: f32 = 2.;
        const DIVIDER_HEIGHT: f32 = 7.;
        const HEADER_TOP: f32 = 14.;
        const HEADER_HEIGHT: f32 = 22.;
        const HEADER_BOTTOM: f32 = 4.;

        // Track the spring target as we lay out the rows, including group spacing.
        let mut next_y = 0.;
        let mut active_sidebar_target = None;
        let mut nav_rows = Vec::with_capacity(10);
        let mut add_nav = |id: &'static str,
                           view_key: &'static str,
                           label: &'static str,
                           icon: Icon,
                           count: usize| {
            if matches!(view_key, "today" | "archive") {
                nav_rows.push(
                    v_flex()
                        .h(px(DIVIDER_HEIGHT))
                        .flex_shrink_0()
                        .px(px(8.))
                        .justify_center()
                        .child(div().h(px(1.)).bg(t::line()))
                        .into_any_element(),
                );
                next_y += DIVIDER_HEIGHT + GAP;
            }
            let primary = view_key == "all";
            let active = selected == view_key;
            let height = if primary { 36. } else { ROW_HEIGHT };
            let bottom = if primary { 8. } else { 0. };
            if active {
                active_sidebar_target = Some((next_y, height));
            }
            next_y += height + bottom + GAP;

            let (text_color, icon_color) = match view_key {
                _ if active => (t::list_selected_text(), navigation_accent(view_key)),
                "all" => (t::fg(), t::fg2()),
                "pinned" | "tasks" => (t::fg2(), t::fg3()),
                _ => (t::fg2().opacity(0.82), t::fg3().opacity(0.85)),
            };
            #[cfg(all(test, windows))]
            let label = NavLabelProbe {
                rows: self.folder_tree.nav_probe.clone(),
                key: view_key,
                label,
            };
            let row = h_flex()
                .id(id)
                .when(view_key == "tasks", |s| {
                    let hint = format!("未完成 {count} 项，逾期 {} 项", self.todos.late);
                    s.tooltip(move |_, cx| {
                        cx.new(|_| super::tab_view::TabBadge(0, hint.clone()))
                            .into()
                    })
                })
                .h(px(height))
                .mb(px(bottom))
                .flex_shrink_0()
                .pl(px(14.))
                .pr(px(9.))
                .gap(px(8.))
                .items_center()
                .rounded(px(7.))
                .text_color(text_color)
                .when(primary && !active, |s| s.bg(t::bg2()))
                .map(|row| navigation_row(row, active))
                .when(view_key == "archive", |row| {
                    row.drag_over::<super::split::ListDrag>(|s, _, _, _| s.bg(t::list_selected()))
                        .drag_over::<super::archive::ArchiveDrag>(|s, _, _, _| {
                            s.bg(t::list_selected())
                        })
                        .drag_over::<super::tab_view::TabBadge>(|s, _, _, _| {
                            s.bg(t::list_selected())
                        })
                        .on_drop(cx.listener(|a, data: &super::split::ListDrag, w, c| {
                            a.archive_notes(vec![data.0.clone()], true, w, c)
                        }))
                        .on_drop(cx.listener(|a, data: &super::archive::ArchiveDrag, w, c| {
                            a.archive_notes(data.0.clone(), true, w, c)
                        }))
                        .on_drop(cx.listener(|a, data: &super::tab_view::TabBadge, w, c| {
                            if let Some(id) = a
                                .workspace
                                .tabs
                                .iter()
                                .find(|tab| tab.key.0 == data.0)
                                .and_then(|tab| tab.id.clone())
                            {
                                a.archive_notes(vec![id], true, w, c);
                            }
                        }))
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.flush_save_sync(cx);
                    if this.saving {
                        return;
                    }
                    if view_key == "tasks" {
                        this.tab_ui.today_selection = None;
                        this.open_tasks(window, cx);
                        cx.notify();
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
                    this.tab_ui.today_selection = None;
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
                .child(icon.xsmall().text_color(icon_color))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(NAV_LABEL_SIZE))
                        .when(primary, |s| s.font_weight(gpui::FontWeight::SEMIBOLD))
                        .child(label),
                )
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
                });
            #[cfg(all(test, windows))]
            let row = {
                let probe = self.folder_tree.nav_probe.clone();
                row.child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |bounds, (), _, _| {
                            probe.borrow_mut().entry(view_key).or_default().0 = bounds;
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            };
            nav_rows.push(row.into_any_element());
        };

        add_nav(
            "nav-all",
            "all",
            "全部笔记",
            Icon::new(Symbol::Files),
            total,
        );
        add_nav(
            "nav-pinned",
            "pinned",
            "置顶笔记",
            Icon::new(IconName::Star),
            pinned,
        );
        add_nav(
            "nav-tasks",
            "tasks",
            "待办事项",
            Icon::new(Symbol::SquareCheck),
            self.todos.pending,
        );
        add_nav(
            "nav-today",
            "today",
            "今日笔记",
            Icon::new(Symbol::Calendar),
            0,
        );
        add_nav(
            "nav-recent",
            "recent",
            "最近访问",
            Icon::new(Symbol::Clock),
            0,
        );
        add_nav(
            "nav-api",
            "api",
            "来自 AI / API",
            Icon::new(IconName::Bot),
            0,
        );
        add_nav(
            "nav-archive",
            "archive",
            "已归档",
            Icon::new(Symbol::Archive),
            archived,
        );
        add_nav(
            "nav-trash",
            "trash",
            "回收站",
            Icon::new(IconName::Delete),
            trash_cnt,
        );

        let ordered_folders = self.ordered_folders();
        let visible_folders: Vec<_> = ordered_folders
            .iter()
            .filter_map(|f| {
                self.folder_tree
                    .row_fraction(f.parent.as_deref(), now)
                    .map(|fraction| (f, fraction))
            })
            .collect();

        if let Some(target_path) = selected.strip_prefix("f:") {
            next_y += HEADER_TOP + HEADER_HEIGHT + HEADER_BOTTOM + GAP;
            for (folder, fraction) in &visible_folders {
                if folder.path == target_path {
                    active_sidebar_target = Some((next_y, ROW_HEIGHT * fraction));
                    break;
                }
                next_y += (ROW_HEIGHT + GAP) * fraction;
            }
        }

        let sidebar_indicator: Option<AnyElement> =
            active_sidebar_target.map(|(target_y, height)| {
                let bar_color = navigation_accent(selected);
                div()
                    .absolute()
                    .left(px(15.))
                    .w(px(2.5))
                    .h(px(16_f32.min(height)))
                    .rounded(px(2.))
                    .bg(bar_color)
                    .with_spring(
                        "sidebar-active-spring",
                        SpringAnimation::new(super::helpers::selection_spring())
                            .to(px(target_y + (height - 16.).max(0.) * 0.5))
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
                let active = selected == format!("f:{}", f.path);
                let has_children = ordered_folders
                    .iter()
                    .any(|other| other.parent.as_deref() == Some(f.path.as_str()));
                let chevron_collapsed = self.folder_tree.collapsed.contains(&f.path);
                let indent = px(11. + (f.depth as f32) * 14.);
                let can_del = f.path != self.folder_names.root();

                h_flex()
                    .id(("folder-row", idx))
                    .group("folder-item")
                    .h(px(ROW_HEIGHT * fraction))
                    .when(fraction < 1., |row| {
                        row.opacity(fraction).mt(px(-GAP * (1. - fraction)))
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
                    .text_color(t::fg2())
                    .map(|row| navigation_row(row, active))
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
                        this.tab_ui.today_selection = None;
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
                            .cursor_pointer()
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
                let active = selected == format!("t:{}", tag.name);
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
                            .hover(|s| s) // Track pointer exits as in navigation_row.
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
                        this.tab_ui.today_selection = None;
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
                div()
                    .flex_shrink_0()
                    .px(px(NEW_NOTE_PADDING))
                    .pt(px(10.))
                    .child(
                        h_flex()
                            .id("btn-new-note")
                            .h(px(34.))
                            .px(px(NEW_NOTE_PADDING))
                            .gap(px(NEW_NOTE_GAP))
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
                            .child(
                                Icon::new(IconName::Plus)
                                    .size(px(NEW_NOTE_ICON))
                                    .text_color(t::amber()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .whitespace_nowrap()
                                    .text_size(px(NAV_LABEL_SIZE))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(t::fg())
                                    .child(NEW_NOTE_LABEL),
                            )
                            .when(!self.tab_ui.new_note_badge.is_empty(), |row| {
                                row.child(kbd_chip(&self.tab_ui.new_note_badge))
                            }),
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
                            .gap(px(GAP))
                            .pl(px(10.))
                            .pr(px(16.))
                            .pb(px(12.))
                            .children(nav_rows)
                            .child(
                                h_flex()
                                    .id("folder-section-header")
                                    .h(px(HEADER_HEIGHT))
                                    .flex_shrink_0()
                                    .mt(px(HEADER_TOP))
                                    .mb(px(HEADER_BOTTOM))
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
                            .children(sidebar_indicator)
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
                            .cursor_pointer()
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
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(t::fg()))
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
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.open_sync_center(cx)))
                            .items_center()
                            .gap(px(if compact_footer { 4. } else { 6. }))
                            .whitespace_nowrap()
                            .child(sync_dot)
                            .child(sync_label),
                    )
                    .when(self.app_lock.enabled(), |row| {
                        let key =
                            mynote_core::format_shortcut_display(&self.config.shortcuts.lock_app);
                        let hint = if key.is_empty() {
                            "立即锁定应用".to_string()
                        } else {
                            format!("立即锁定应用  {key}")
                        };
                        row.child(
                            h_flex()
                                .id("btn-app-lock")
                                .size(px(if compact_footer { 22. } else { 28. }))
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .text_color(t::fg3())
                                .hover(|s| s.bg(t::hover_subtle()).text_color(t::amber()))
                                .cursor_pointer()
                                .child(Icon::new(Symbol::Lock).size(px(14.)))
                                .tooltip(move |_, cx| {
                                    cx.new(|_| super::tab_view::TabBadge(0, hint.clone()))
                                        .into()
                                })
                                .on_click(cx.listener(|this, _, w, cx| this.lock_app(w, cx))),
                        )
                    })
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
                            .hover(|s| s.bg(t::hover_subtle()).text_color(t::amber()))
                            .active(|a| a.bg(t::bg4()))
                            .cursor_pointer()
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
