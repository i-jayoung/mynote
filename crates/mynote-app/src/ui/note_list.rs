//! Middle note list column with real-time filter, native scrollbar, animations, and right-click trigger.

use super::MyNoteApp;
use super::helpers::Pressable as _;
use super::helpers::{ease_out_cubic, fmt_rel_time};
use super::state::ContextMenuKind;
use crate::theme as t;
use gpui::AppContext as _;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt, AnyElement, Context, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, ScrollHandle, SharedString, SpringAnimation,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, InteractiveElementExt as _, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as LucideIcon;
use std::time::{Duration, Instant};

fn note_accent(trash: bool, source: &str, folder: &str, title: &str) -> gpui::Hsla {
    if trash {
        return t::red();
    }
    if matches!(source, "api" | "mcp") {
        return t::violet();
    }
    if super::list_sort::daily(folder, title) {
        return gpui::rgb(0x77b8f5).into();
    }
    t::amber()
}

const CARD_HEIGHT: f32 = 92.;
const GAP: f32 = 4.;
const STRIDE: f32 = CARD_HEIGHT + GAP;

#[derive(Default)]
pub(super) struct ListFollow {
    pub(super) sort_anchor: ScrollHandle,
    #[cfg(all(test, windows))]
    pub(super) title_anchor: ScrollHandle,
    #[cfg(all(test, windows))]
    pub(super) search_anchor: ScrollHandle,
    #[cfg(all(test, windows))]
    pub(super) result_badge: Option<usize>,
    scroll: ScrollHandle,
    last: Option<Selection>,
    viewport: (f32, f32),
    motion: Option<Reorder>,
    pending_reveal: Option<String>,
}

struct Selection {
    id: String,
    view: usize,
    index: usize,
    updated: i64,
}

struct Reorder {
    start: Instant,
    duration: Duration,
    from: usize,
    to: usize,
    scroll_from: f32,
    scroll_to: f32,
    last_scroll: f32,
}

#[derive(Clone, Copy)]
struct Frame {
    from: usize,
    to: usize,
    card_top: f32,
}

impl Frame {
    // Move the gap with the selected card. Each crossed row moves just one slot.
    fn row_shift(self, index: usize) -> f32 {
        if index > self.to && index <= self.from {
            -(self.card_top - (index - 1) as f32 * STRIDE).clamp(0., STRIDE)
        } else if index >= self.from && index < self.to {
            ((index + 1) as f32 * STRIDE - self.card_top).clamp(0., STRIDE)
        } else {
            0.
        }
    }
}

impl Reorder {
    fn new(from: usize, to: usize, scroll: f32, height: f32, now: Instant) -> Self {
        let top = to as f32 * STRIDE;
        let scroll_to = if top < scroll {
            top
        } else if top + CARD_HEIGHT > scroll + height {
            (top + CARD_HEIGHT - height).min(top)
        } else {
            scroll
        };
        let rows = from.abs_diff(to) as f32;
        Self {
            start: now,
            duration: Duration::from_millis((460. + 65. * rows.sqrt()).min(920.) as u64),
            from,
            to,
            scroll_from: scroll,
            scroll_to,
            last_scroll: scroll,
        }
    }

    fn sample(&self, t: f32) -> (Frame, f32) {
        // One clock for the viewport and the card, with zero velocity at both ends.
        let u = t * t * (3. - 2. * t);
        let card_top = (self.from as f32 * (1. - u) + self.to as f32 * u) * STRIDE;
        let scroll = self.scroll_from * (1. - u) + self.scroll_to * u;
        (
            Frame {
                from: self.from,
                to: self.to,
                card_top,
            },
            scroll,
        )
    }
}

fn reveal_scroll_target(
    top: f32,
    bottom: f32,
    scroll: f32,
    height: f32,
    max_scroll: f32,
) -> Option<f32> {
    if height <= 0. || (top >= scroll && bottom <= scroll + height) {
        return None;
    }
    let raw = if bottom <= scroll || top >= scroll + height {
        top - (height - CARD_HEIGHT).max(0.) * 0.30
    } else if top < scroll {
        top
    } else {
        bottom - height
    };
    Some(raw.clamp(0., max_scroll.max(0.)))
}

impl ListFollow {
    #[cfg(all(test, windows))]
    pub(super) fn card_center(&self, index: usize) -> gpui::Point<gpui::Pixels> {
        let bounds = self.scroll.bounds();
        gpui::point(
            bounds.center().x,
            bounds.top() + self.scroll.offset().y + px(index as f32 * STRIDE + CARD_HEIGHT / 2.),
        )
    }

    pub(super) fn viewport_changed(&self) -> bool {
        self.viewport
            != (
                self.scroll.offset().y.into(),
                self.scroll.bounds().size.height.into(),
            )
    }

    pub(super) fn reset_order(&mut self, view: usize) {
        // A sort changes the row positions, not which note is open.
        if let Some(last) = self.last.as_mut() {
            last.view = view;
        }
        self.pending_reveal = None;
        self.scroll.set_offset(Default::default());
        self.motion = None;
    }

    pub(super) fn reset(&mut self) {
        self.last = None;
        self.motion = None;
    }

    /// Requests scrolling the middle note list so the card for `id` enters the visible viewport.
    pub(super) fn reveal(&mut self, id: impl Into<String>) {
        self.pending_reveal = Some(id.into());
        self.motion = None;
    }

    fn update(
        &mut self,
        current: Option<Selection>,
        list_len: usize,
        recent: bool,
        reduce_motion: bool,
    ) -> Option<Frame> {
        let previous = std::mem::replace(&mut self.last, current);
        let now = Instant::now();
        let mut offset = self.scroll.offset();
        let scroll = f32::from(-offset.y);
        let height = f32::from(self.scroll.bounds().size.height);
        let switched_note = match (&previous, self.last.as_ref()) {
            (Some(old), Some(new)) => old.id != new.id || old.view != new.view,
            (None, Some(_)) => true,
            _ => false,
        };
        if !recent
            && let Some(new) = self.last.as_ref()
            && (self.pending_reveal.as_deref() == Some(new.id.as_str()) || switched_note)
        {
            self.motion = None;
            if height > 0. {
                self.pending_reveal = None;
                let top = new.index as f32 * STRIDE;
                let bottom = top + CARD_HEIGHT;
                let content_h = (list_len as f32 * STRIDE - GAP + 12.).max(0.);
                let max_scroll =
                    f32::from(self.scroll.max_offset().y).max((content_h - height).max(0.));
                if let Some(target) = reveal_scroll_target(top, bottom, scroll, height, max_scroll)
                {
                    offset.y = px(-target);
                    self.scroll.set_offset(offset);
                }
            } else {
                // Viewport height is not measured yet on the first frame; keep pending until layout settles.
                self.pending_reveal = Some(new.id.clone());
            }
            return None;
        }
        if recent || (self.last.is_none() && list_len > 0) {
            self.pending_reveal = None;
        }
        match (previous, self.last.as_ref()) {
            (Some(old), Some(new)) if old.id == new.id && old.view == new.view => {
                if old.index != new.index {
                    // Only follow an edited note, never a row displaced by other notes.
                    self.motion = (old.updated != new.updated && height > 0.)
                        .then(|| Reorder::new(old.index, new.index, scroll, height, now));
                }
            }
            _ => self.motion = None,
        }

        let motion = self.motion.as_mut()?;
        // Scrollbar dragging or trackpad input takes precedence over automatic motion.
        if (scroll - motion.last_scroll).abs() > 0.5 {
            self.motion = None;
            return None;
        }
        let t = if reduce_motion {
            1.
        } else {
            (now.duration_since(motion.start).as_secs_f32() / motion.duration.as_secs_f32()).min(1.)
        };
        let (frame, top) = motion.sample(t);
        motion.last_scroll = top.clamp(0., f32::from(self.scroll.max_offset().y));
        offset.y = px(-motion.last_scroll);
        self.scroll.set_offset(offset);
        if t >= 1. {
            self.motion = None;
            return None;
        }
        Some(frame)
    }
}

impl MyNoteApp {
    fn list_header(&self, count_label: String, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tasks = self.view == "tasks";
        let batch = self.batch.enabled;
        let title = if batch {
            let unit = if tasks { "项" } else { "篇" };
            format!("已选 {} {unit}", self.batch.ids.len())
        } else {
            self.view_title()
        };
        // Keep the same title baseline and search position for every set of actions.
        let heading = div()
            .min_w(px(0.))
            .truncate()
            .text_size(px(15.))
            .line_height(px(24.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(t::fg())
            .child(title);
        #[cfg(all(test, windows))]
        let heading = heading
            .id("list-title")
            .track_scroll(&self.note_list_follow.title_anchor);
        h_flex()
            .w_full()
            .h(px(24.))
            .flex_shrink_0()
            .items_center()
            .gap(px(8.))
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .items_center()
                    .gap(px(8.))
                    .child(heading)
                    .when(!batch && !tasks && self.widths()[1] >= 300., |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(12.))
                                .text_color(t::fg3())
                                .child(count_label),
                        )
                    }),
            )
            .when(batch || tasks, |row| row.child(self.selection_actions(cx)))
            .when(!batch && self.view == "api", |row| {
                row.child(
                    div()
                        .id("review-proposals")
                        .pressable()
                        .text_size(px(12.))
                        .text_color(t::violet())
                        .on_click(cx.listener(|this, _, _, cx| this.open_reviews(0, cx)))
                        .child("审阅提案"),
                )
            })
            .when(!batch && self.view == "recent", |row| {
                row.child(
                    h_flex()
                        .gap(px(10.))
                        .text_size(px(11.5))
                        .text_color(t::fg2())
                        .child(
                            div()
                                .id("toggle-recent")
                                .pressable()
                                .hover(|hover| hover.text_color(t::amber()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workspace.paused = !this.workspace.paused;
                                    let paused = this.workspace.paused;
                                    this.offer_undo(
                                        if paused {
                                            "已暂停访问记录"
                                        } else {
                                            "已恢复访问记录"
                                        },
                                        "撤销切换",
                                        cx,
                                        move |a, _, c| {
                                            if a.workspace.paused != paused {
                                                a.undo_changed(c);
                                                return;
                                            }
                                            a.workspace.paused = !paused;
                                            a.checkpoint_workspace(true, c);
                                            a.show_toast("已恢复访问记录设置", false, c);
                                        },
                                    );
                                    this.checkpoint_workspace(true, cx);
                                    cx.notify();
                                }))
                                .child(if self.workspace.paused {
                                    "恢复记录"
                                } else {
                                    "暂停记录"
                                }),
                        )
                        .child(
                            div()
                                .id("clear-recent")
                                .pressable()
                                .hover(|hover| hover.text_color(t::red()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.forget_recent(|_| true, "已清空最近访问", cx);
                                    cx.notify();
                                }))
                                .child("清空"),
                        ),
                )
            })
            .when(
                !batch && self.is_trash_view() && !self.trash_notes.is_empty(),
                |s| {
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
                            .pressable()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.request_empty_trash(cx);
                            }))
                            .child("清空"),
                    )
                },
            )
    }

    pub(super) fn render_note_list(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut follow = std::mem::take(&mut self.note_list_follow);
        let tasks = self.view == "tasks";
        let list = if tasks {
            Vec::new()
        } else {
            self.filtered_notes(cx)
        };
        let active_id = self.active_note.as_ref().map(|n| n.id.clone());
        let count_label = if list.is_empty() {
            if self.catalog_job.is_some() && self.catalog_started.elapsed().as_millis() > 300 {
                "正在加载…".to_string()
            } else {
                String::new()
            }
        } else {
            format!("{} 篇", list.len())
        };

        let active_idx = active_id
            .as_deref()
            .and_then(|aid| list.iter().position(|n| n.id == aid));

        let recent = self.view == "recent";
        let frame = follow.update(
            active_idx.map(|index| Selection {
                id: list[index].id.clone(),
                view: self.view_switch_seq,
                index,
                updated: list[index].updated,
            }),
            list.len(),
            recent,
            cx.reduce_motion(),
        );
        if frame.is_some() {
            window.request_animation_frame();
        }

        let trash = self.is_trash_view();
        let active_bar_color = active_idx
            .map(|i| {
                let n = list[i];
                if self.view == "archive" {
                    t::archive_green()
                } else {
                    note_accent(trash, &n.source, &n.folder, &n.title)
                }
            })
            .unwrap_or_else(t::amber);
        let active_bar = || {
            div()
                .w(px(3.))
                .h(px(32.))
                .rounded(px(2.))
                .bg(active_bar_color)
        };

        let removing = self.archive.in_motion();
        if removing {
            window.request_animation_frame();
        }
        let frame = frame.filter(|_| !recent && !self.batch.enabled && !removing);
        let sliding_indicator: Option<AnyElement> = active_idx
            .filter(|_| !recent && !self.batch.enabled && !removing)
            .map(|curr| {
                let to_y = curr as f32 * STRIDE;
                let indicator = div()
                    .absolute()
                    .left(px(8.))
                    .right(px(16.))
                    .h(px(CARD_HEIGHT))
                    .pl(px(5.))
                    .rounded(px(8.))
                    .bg(t::list_selected())
                    .flex()
                    .items_center()
                    .child(active_bar());
                if let Some(frame) = frame {
                    return indicator.top(px(frame.card_top)).into_any_element();
                }
                indicator
                    .with_spring(
                        "note-active-spring",
                        SpringAnimation::new(super::helpers::selection_spring())
                            .to(px(to_y))
                            .with_epsilon(0.25),
                        |el, y| el.top(y),
                    )
                    .into_any_element()
            });

        let (background, foreground) = if frame.is_some() {
            (None, sliding_indicator)
        } else {
            (sliding_indicator, None)
        };
        // Keep the scroll extent stable without laying out every off-screen card each frame.
        let scroll = &follow.scroll;
        follow.viewport = (scroll.offset().y.into(), scroll.bounds().size.height.into());
        let visible = if !recent && scroll.bounds().size.height > px(0.) {
            let top = f32::from(-scroll.offset().y);
            let bottom = top + f32::from(scroll.bounds().size.height);
            let start = ((top / STRIDE) as usize).saturating_sub(2).min(list.len());
            let end = ((bottom / STRIDE).ceil() as usize + 2).min(list.len());
            start.min(end)..end
        } else if recent {
            0..list.len()
        } else {
            0..list.len().min(25)
        };
        let mut moving_card = None;
        // Only a moving card can need painting outside the virtualized range.
        let moving = active_idx.filter(|i| frame.is_some() && !visible.contains(i));
        let items: Vec<AnyElement> = visible
            .clone()
            .chain(moving)
            .filter_map(|idx| {
                let n = list[idx];
                let id = n.id.clone();
                let is_active = active_id.as_deref() == Some(n.id.as_str());
                let selected = if self.batch.enabled {
                    self.batch.ids.contains(&n.id)
                } else {
                    is_active
                };
                let is_just_created = self.last_created_id.as_deref() == Some(n.id.as_str());

                let ctx_id = n.id.clone();
                let ctx_title = n.title.clone();
                let ctx_pinned = n.pinned;
                let ctx_encrypted = n.encrypted;
                let ctx_folder = n.folder.clone();
                let ctx_fp = n.file_path.clone();
                let is_unlocked = n.encrypted && self.backend.is_note_unlocked(&n.id);
                let is_on_desktop = !self.is_trash_view() && self.backend.is_note_on_desktop(&n.id);
                let show_pin_btn = !self.is_trash_view() && (is_active || is_on_desktop);
                let pin_note_id = n.id.clone();
                let middle_id = n.id.clone();
                let remove_id = n.id.clone();
                let visit = (self.view == "recent")
                    .then(|| self.workspace.recent.iter().find(|visit| visit.id == n.id))
                    .flatten();

                let card = h_flex()
                    .id(("note-item", idx))
                    .h(px(CARD_HEIGHT))
                    .w_full()
                    .flex_shrink_0()
                    .pl(px(8.))
                    .items_center()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .list_feedback(selected)
                    .when(
                        !self.batch.enabled && !self.is_trash_view() && self.split_eligible(n),
                        |card| {
                            let title = if n.title.trim().is_empty() {
                                "无标题".to_owned()
                            } else {
                                n.title.clone()
                            };
                            card.on_drag(
                                super::split::ListDrag(n.id.clone()),
                                move |_, offset, _, cx| {
                                    cx.new(|_| super::split::DragLabel(offset, title.clone()))
                                },
                            )
                        },
                    )
                    .when(
                        !trash
                            && n.archived_at.is_none()
                            && ((!self.batch.enabled && !self.split_eligible(n))
                                || self.batch.ids.contains(&n.id)),
                        |card| {
                            let ids = if self.batch.enabled {
                                self.batch.ids.iter().cloned().collect()
                            } else {
                                vec![n.id.clone()]
                            };
                            let drag_title = if self.batch.enabled {
                                format!("{} 篇笔记", self.batch.ids.len())
                            } else {
                                n.title.clone()
                            };
                            card.on_drag(
                                super::archive::ArchiveDrag(ids),
                                move |_, offset, _, cx| {
                                    cx.new(|_| super::split::DragLabel(offset, drag_title.clone()))
                                },
                            )
                        },
                    )
                    .when(
                        (recent || removing) && is_active && !self.batch.enabled,
                        |row| {
                            row.relative().bg(t::list_selected()).child(
                                active_bar()
                                    .absolute()
                                    .left(px(5.))
                                    .top(px((CARD_HEIGHT - 32.) / 2.)),
                            )
                        },
                    )
                    .when(self.batch.enabled, |row| {
                        row.child(self.pick_box(self.batch.ids.contains(&n.id), idx))
                    })
                    .when(self.batch.ids.contains(&n.id), |row| {
                        row.bg(t::list_selected())
                            .border_1()
                            .border_color(if trash { t::red() } else { t::amber() })
                    })
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if this.batch.enabled {
                                this.note_batch_menu(&ctx_id, ev.position, cx);
                                return;
                            }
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
                                    if this.batch.enabled {
                                        this.note_batch_menu(&ctx_id2, ev.position, cx);
                                        return;
                                    }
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
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            if this.batch.enabled {
                                return;
                            }
                            this.open_from_list(middle_id.clone(), true, window, cx);
                        }),
                    )
                    .on_click(
                        cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                            this.close_context_menu(cx);
                            let modifiers = event.modifiers();
                            if this.batch.enabled
                                || modifiers.shift
                                || (if cfg!(target_os = "macos") {
                                    modifiers.platform
                                } else {
                                    modifiers.control
                                })
                            {
                                window.focus(&this.list_focus, cx);
                                this.select_batch(id.clone(), modifiers.shift, cx);
                            } else {
                                this.batch = Default::default();
                                this.open_from_list(
                                    id.clone(),
                                    event.click_count() >= 2,
                                    window,
                                    cx,
                                );
                            }
                        }),
                    )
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
                                                t::unlocked()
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
                                            .text_color(if selected {
                                                t::list_selected_text()
                                            } else {
                                                t::fg()
                                            })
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
                                            t::unlocked()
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
                                            .text_color(if selected {
                                                t::list_selected_meta()
                                            } else {
                                                t::fg3()
                                            })
                                            .child(
                                                if let Some(at) = n.archived_at.filter(|_| !trash) {
                                                    format!("{}归档", fmt_rel_time(at))
                                                } else {
                                                    visit.map_or_else(
                                                        || fmt_rel_time(n.updated),
                                                        |visit| fmt_rel_time(visit.time),
                                                    )
                                                },
                                            )
                                            .child(self.folder_names.label(&n.folder))
                                            .when(n.source == "api", |s| {
                                                s.child(
                                                    div()
                                                        .px(px(5.))
                                                        .rounded(px(4.))
                                                        .bg(t::violet_bg())
                                                        .text_color(t::violet())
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
                                    .when(visit.is_some(), |row| {
                                        row.child(
                                            div()
                                                .id(("forget-note", idx))
                                                .pressable()
                                                .text_size(px(11.))
                                                .text_color(t::fg3())
                                                .hover(|hover| hover.text_color(t::amber()))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.forget_recent(
                                                        |id| id == remove_id,
                                                        "已从最近访问移除",
                                                        cx,
                                                    );
                                                }))
                                                .child("移除"),
                                        )
                                    })
                                    .when(show_pin_btn, |s| {
                                        s.child(super::helpers::desktop_pin_button(
                                            ("note-desktop-pin", idx),
                                            &n.id,
                                            is_on_desktop,
                                            cx.listener(move |this, _, _, cx| {
                                                this.toggle_note_desktop_card(
                                                    pin_note_id.clone(),
                                                    cx,
                                                );
                                            }),
                                        ))
                                    }),
                            ),
                    );

                if let Some(progress) = self.archive.progress(&n.id) {
                    return Some(
                        div()
                            .w_full()
                            .flex_shrink_0()
                            .h(px(CARD_HEIGHT * (1. - progress)))
                            .mb(px(-GAP * progress))
                            .overflow_hidden()
                            .opacity(1. - progress)
                            .child(card.relative().left(px(-18. * progress)))
                            .into_any_element(),
                    );
                }
                if let Some(frame) = frame {
                    if is_active {
                        // Keep a slot in the layout, painting the moving card above its neighbors.
                        moving_card = Some(
                            div()
                                .absolute()
                                .left(px(8.))
                                .right(px(16.))
                                .top(px(frame.card_top))
                                .h(px(CARD_HEIGHT))
                                .occlude()
                                .child(card),
                        );
                        return visible
                            .contains(&idx)
                            .then(|| div().flex_shrink_0().h(px(CARD_HEIGHT)).into_any_element());
                    }
                    let shift = frame.row_shift(idx);
                    if shift != 0. {
                        return Some(card.relative().top(px(shift)).into_any_element());
                    }
                }
                Some(if is_just_created || self.archive.entering(&n.id) {
                    let create_anim_id: SharedString = format!("new-card-{}", n.id).into();
                    card.with_animation(
                        create_anim_id,
                        Animation::new(Duration::from_millis(crate::ui::motion::LIST))
                            .with_easing(ease_out_cubic),
                        |el, d| el.opacity(d).mt(px((1.0 - d) * -28.0)),
                    )
                    .into_any_element()
                } else {
                    card.into_any_element()
                })
            })
            .collect();

        let items = if recent && self.list_sort() == super::list_sort::ListSort::Default {
            let mut grouped = Vec::new();
            let mut last_group = None;
            for (note, row) in list.iter().zip(items) {
                let group = self
                    .workspace
                    .recent
                    .iter()
                    .find(|visit| visit.id == note.id)
                    .map(|visit| visit.group());
                if group != last_group {
                    grouped.push(
                        div()
                            .pl(px(10.))
                            .pt(px(8.))
                            .pb(px(3.))
                            .flex_shrink_0()
                            .text_size(px(11.5))
                            .text_color(t::fg3())
                            .child(group.unwrap_or("更早"))
                            .into_any_element(),
                    );
                    last_group = group;
                }
                grouped.push(row);
            }
            grouped
        } else {
            items
        };

        let list_len = list.len();
        drop(list);
        self.note_list_follow = follow;
        let reduce = cx.reduce_motion();
        let list_anim_id: SharedString = format!("list-view-{}", self.view_switch_seq).into();

        let has_query = !self.search_input.read(cx).value().trim().is_empty();
        let result_count = if tasks {
            self.todos.rows.len()
        } else {
            list_len
        };
        #[cfg(all(test, windows))]
        {
            self.note_list_follow.result_badge = has_query.then_some(result_count);
        }
        let search_focused = self.search_focused;
        let search_anim_id: SharedString = format!("search-focus-{}", self.search_focus_seq).into();

        v_flex()
            .track_focus(&self.list_focus)
            .w(px(self.widths()[1]))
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
                    .child(self.list_header(count_label, cx))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                h_flex()
                                    .id("note-search-box")
                                    .map(|field| {
                                        #[cfg(all(test, windows))]
                                        let field = field
                                            .track_scroll(&self.note_list_follow.search_anchor);
                                        field
                                    })
                                    .flex_1()
                                    .min_w(px(0.))
                                    .h(px(super::helpers::FIELD_HEIGHT))
                                    .px(px(10.))
                                    .gap(px(7.))
                                    .items_center()
                                    .rounded(px(10.))
                                    .bg(t::bg0())
                                    .border_1()
                                    .border_color(if has_query { t::line2() } else { t::line() })
                                    .when(!search_focused, |s| {
                                        s.hover(|h| h.bg(t::bg2()).border_color(t::line2()))
                                    })
                                    .when(search_focused, super::helpers::input_focus)
                                    .cursor_text()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.search_input
                                                .update(cx, |s, cx| s.focus(window, cx));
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
                                                .child(result_count.to_string()),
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
                                                .pressable()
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
                                        Animation::new(Duration::from_millis(
                                            crate::ui::motion::LIST,
                                        ))
                                        .with_easing(ease_out_cubic),
                                        |el, d| el.opacity(0.82 + 0.18 * d),
                                    ),
                            )
                            .child(self.sort_button(cx)),
                    ),
            )
            .when(tasks, |panel| panel.child(self.task_panel(cx)))
            .when(!tasks, |panel| {
                panel.child(
                    // Keep the track fixed to the viewport while the note cards scroll.
                    div()
                        .relative()
                        .flex_1()
                        .min_h(px(0.))
                        .w_full()
                        .child(
                            div()
                                .id("note-list-scroll")
                                .size_full()
                                .overflow_y_scroll()
                                .lock_scroll_axis()
                                .track_scroll(&self.note_list_follow.scroll)
                                .on_scroll(cx.listener(|this, _, _, cx| {
                                    this.note_list_follow.motion = None;
                                    cx.notify();
                                }))
                                .child(
                                    v_flex()
                                        .relative()
                                        .flex_shrink_0()
                                        .w_full()
                                        .gap(px(GAP))
                                        .pl(px(8.))
                                        .pr(px(16.))
                                        .pt(px(visible.start as f32 * STRIDE))
                                        .pb(px(24. + (list_len - visible.end) as f32 * STRIDE))
                                        .children(background)
                                        .when(
                                            items.is_empty()
                                                && self.view == "archive"
                                                && self.catalog_job.is_none(),
                                            |s| {
                                                s.child(
                                                    v_flex()
                                                        .w_full()
                                                        .px(px(12.))
                                                        .py(px(46.))
                                                        .gap(px(9.))
                                                        .items_center()
                                                        .text_color(t::fg3())
                                                        .text_size(px(12.))
                                                        .child(
                                                            gpui_component::Icon::new(
                                                                gpui_kit_assets::IconName::Archive,
                                                            )
                                                            .size(px(24.)),
                                                        )
                                                        .child(div().text_color(t::fg2()).child(
                                                            if has_query {
                                                                "没有匹配的归档笔记"
                                                            } else {
                                                                "还没有归档笔记"
                                                            },
                                                        ))
                                                        .child(if has_query {
                                                            "试试其他关键词"
                                                        } else {
                                                            "右键归档，或拖到左侧「已归档」"
                                                        }),
                                                )
                                            },
                                        )
                                        .when(
                                            items.is_empty()
                                                && (self.view != "archive"
                                                    || self.catalog_job.is_some()),
                                            |s| {
                                                s.child(
                                                    v_flex()
                                                        .flex_shrink_0()
                                                        .py(px(48.))
                                                        .items_center()
                                                        .gap(px(12.))
                                                        .text_color(t::fg3())
                                                        .text_size(px(12.5))
                                                        .child(if self.catalog_job.is_some() {
                                                            if self
                                                                .catalog_started
                                                                .elapsed()
                                                                .as_millis()
                                                                > 300
                                                            {
                                                                "正在读取笔记…"
                                                            } else {
                                                                ""
                                                            }
                                                        } else {
                                                            "这里还没有笔记"
                                                        })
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
                                                                .hover(|h| {
                                                                    h.bg(t::bg4())
                                                                        .border_color(t::fg3())
                                                                })
                                                                .active(|a| a.bg(t::bg2()))
                                                                .pressable()
                                                                .on_click(cx.listener(
                                                                    |this, _, window, cx| {
                                                                        this.create_new_note(
                                                                            None, None, None,
                                                                            window, cx,
                                                                        );
                                                                    },
                                                                ))
                                                                .child("新建笔记"),
                                                        ),
                                                )
                                            },
                                        )
                                        .children(items)
                                        .children(foreground)
                                        .children(moving_card)
                                        .with_animation(
                                            list_anim_id,
                                            Animation::new(Duration::from_millis(
                                                crate::ui::motion::LIST,
                                            ))
                                            .with_easing(ease_out_cubic),
                                            move |el, d| {
                                                el.opacity(if reduce {
                                                    1.
                                                } else {
                                                    0.35 + 0.65 * d
                                                })
                                            },
                                        ),
                                ),
                        )
                        .vertical_scrollbar(&self.note_list_follow.scroll),
                )
            })
            .when(self.batch.enabled, |panel| panel.child(self.batch_bar(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trash_overrides_source_and_daily_colors() {
        let folder = "每日笔记/2026/12";
        let date = "2026-12-15";
        for source in ["api", "mcp"] {
            assert_eq!(note_accent(false, source, folder, date), t::violet());
            assert_eq!(note_accent(true, source, folder, date), t::red());
        }
        assert_eq!(note_accent(true, "user", folder, date), t::red());
        assert_eq!(
            note_accent(false, "user", folder, date),
            gpui::Hsla::from(gpui::rgb(0x77b8f5))
        );
        for (path, title) in [
            ("模板", date),
            ("工作", date),
            (folder, "2026-12-32"),
            (folder, "2026-11-15"),
        ] {
            assert_eq!(note_accent(false, "user", path, title), t::amber());
        }
    }

    #[test]
    fn edited_card_stays_in_view_on_the_way_to_the_top() {
        for to in [0, 2] {
            let motion = Reorder::new(25, to, 22. * STRIDE, 480., Instant::now());
            let mut previous = motion.scroll_from;
            for step in 0..=100 {
                let (frame, scroll) = motion.sample(step as f32 / 100.);
                let y = frame.card_top - scroll;
                assert!((0.0..=480. - CARD_HEIGHT).contains(&y));
                assert!(scroll <= previous);
                previous = scroll;
            }
            assert_eq!(previous, to as f32 * STRIDE);
        }
    }

    #[test]
    fn visible_destination_does_not_scroll_and_only_crossed_rows_move() {
        let motion = Reorder::new(6, 3, 2. * STRIDE, 500., Instant::now());
        assert_eq!(motion.scroll_to, motion.scroll_from);
        let (start, _) = motion.sample(0.);
        let (end, _) = motion.sample(1.);
        for row in 0..9 {
            let shift = if (4..=6).contains(&row) { -STRIDE } else { 0. };
            assert_eq!(start.row_shift(row), shift);
            assert_eq!(end.row_shift(row), 0.);
        }
    }

    #[test]
    fn reveal_scroll_target_brings_offscreen_and_clipped_cards_into_view() {
        let height = 480.;
        let max_scroll = 30. * STRIDE - height;

        // Already completely visible: do not move viewport
        assert_eq!(
            reveal_scroll_target(
                2. * STRIDE,
                2. * STRIDE + CARD_HEIGHT,
                0.,
                height,
                max_scroll
            ),
            None
        );

        // Far below viewport (e.g. jumping to a linked note or daily note at row 20)
        let target_below = reveal_scroll_target(
            20. * STRIDE,
            20. * STRIDE + CARD_HEIGHT,
            0.,
            height,
            max_scroll,
        )
        .expect("must scroll down to reveal row 20");
        assert!(20. * STRIDE >= target_below);
        assert!(20. * STRIDE + CARD_HEIGHT <= target_below + height);

        // Far above viewport
        let target_above = reveal_scroll_target(
            2. * STRIDE,
            2. * STRIDE + CARD_HEIGHT,
            15. * STRIDE,
            height,
            max_scroll,
        )
        .expect("must scroll up to reveal row 2");
        assert!(2. * STRIDE >= target_above);
        assert!(2. * STRIDE + CARD_HEIGHT <= target_above + height);

        // Partially clipped at bottom edge: scroll minimum amount to fit card bottom
        let target_clip = reveal_scroll_target(
            5. * STRIDE,
            5. * STRIDE + CARD_HEIGHT,
            50.,
            height,
            max_scroll,
        )
        .expect("must nudge down for clipped card");
        assert_eq!(target_clip, 5. * STRIDE + CARD_HEIGHT - height);
    }
}
