//! Lazy, independently scrolling branches shared by single-note and selection menus.
use super::batch::Action;
use super::context_menu::label_width;
use super::*;
use gpui::{AnyElement, Bounds, Pixels, StatefulInteractiveElement, canvas};
use gpui_component::{Icon, Sizable as _, scroll::Scrollbar};
use gpui_kit_assets::IconName as I;
use std::{cell::Cell, rc::Rc};

#[derive(Clone, PartialEq)]
enum Branch {
    Folder(String),
    Tags,
}
struct PendingHover {
    depth: usize,
    branch: Option<Branch>,
    rect: Bounds<Pixels>,
    _task: Task<()>,
}

#[derive(Default)]
pub(super) struct Cascade {
    path: Vec<(Branch, Bounds<Pixels>)>,
    hover: Option<PendingHover>,
    keyboard: Option<(usize, usize)>,
    scrolls: std::cell::RefCell<HashMap<String, ScrollHandle>>,
    folders: HashMap<String, Vec<(String, String)>>,
}
impl Cascade {
    pub(super) fn cancel_hover(&mut self) {
        self.hover = None;
    }
    pub(super) fn scroll(&self, key: &str) -> ScrollHandle {
        self.scrolls
            .borrow_mut()
            .entry(key.to_owned())
            .or_default()
            .clone()
    }
    pub(super) fn reset_filter(&mut self) {
        self.keyboard = None;
        self.scroll("#tags/").set_offset(Default::default())
    }
    pub fn prepare(&mut self, folders: &[FolderInfo], order: &[String], default_folder: &str) {
        let rank: HashMap<_, _> = order
            .iter()
            .enumerate()
            .map(|(i, f)| (f.as_str(), i))
            .collect();
        for f in folders {
            self.folders
                .entry(f.parent.clone().unwrap_or_default())
                .or_default()
                .push((f.path.clone(), f.name.clone()));
        }
        for list in self.folders.values_mut() {
            list.sort_by_key(|(p, _)| {
                (
                    rank.get(p.as_str()).copied().unwrap_or(usize::MAX),
                    p != default_folder,
                )
            });
        }
    }
}
pub(super) fn split() -> AnyElement {
    div()
        .h(px(1.))
        .my(px(3.))
        .flex_shrink_0()
        .bg(t::line())
        .into_any_element()
}
pub(super) fn item(name: &'static str, icon: I, red: bool) -> gpui::Stateful<gpui::Div> {
    h_flex()
        .id(name)
        .items_center()
        .h(px(30.))
        .flex_shrink_0()
        .gap(px(8.))
        .px(px(10.))
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(12.5))
        .text_color(if red { t::red() } else { t::fg() })
        .hover(move |s| s.bg(if red { t::red_bg() } else { t::bg4() }))
        .child(
            Icon::new(icon)
                .xsmall()
                .text_color(if red { t::red() } else { t::fg2() }),
        )
        .child(name)
}
impl MyNoteApp {
    pub(super) fn tags_open(&self) -> bool {
        self.context_menu.as_ref().is_some_and(|m| {
            matches!(m.kind, ContextMenuKind::Labels)
                || matches!(self.cascade.path.first(), Some((Branch::Tags, _)))
        })
    }
    pub(super) fn pop_cascade(&mut self, cx: &mut Context<Self>) -> bool {
        self.cascade.hover = None;
        self.cascade.keyboard = None;
        let popped = self.cascade.path.pop().is_some();
        if popped {
            cx.notify()
        }
        popped
    }
    pub(super) fn pick_destination(
        &mut self,
        value: String,
        tag: bool,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        if self.guard.locked || self.is_trash_view() || self.batch_busy {
            return;
        }
        let Some(menu) = self.context_menu.take() else {
            return;
        };
        self.cascade = Default::default();
        c.notify();
        let ids = match menu.kind {
            ContextMenuKind::Note {
                note_id, folder, ..
            } => {
                if !tag {
                    if value != folder {
                        self.move_note_to_folder(&note_id, value, c)
                    }
                    return;
                }
                vec![note_id]
            }
            ContextMenuKind::Batch | ContextMenuKind::Labels | ContextMenuKind::Move => {
                self.batch.ids.iter().cloned().collect()
            }
            _ => return,
        };
        self.apply_batch_value(
            ids,
            if tag { Action::Tag } else { Action::Move },
            value,
            w,
            c,
        )
    }
    // Moving across a gap must leave time to reach the child. A row or a deeper
    // panel cancels this timer on entry, including when the menu opens leftward.
    pub(super) fn leave_branches(&mut self, depth: usize, w: &mut Window, c: &mut Context<Self>) {
        if self
            .cascade
            .hover
            .as_ref()
            .is_some_and(|p| p.depth == depth && p.branch.is_none() && p.rect == Bounds::default())
        {
            return;
        }
        self.cascade.hover = None;
        if self.cascade.path.len() <= depth {
            return;
        }
        let seq = self.context_menu_seq;
        let task = c.spawn_in(w, async move |weak, c| {
            c.background_executor()
                .timer(Duration::from_millis(160))
                .await;
            let _ = Self::update_owner(&weak, c, |a, _, c| {
                if a.context_menu.as_ref().map(|m| m.seq) == Some(seq) {
                    a.cascade.hover = None;
                    a.cascade.keyboard = None;
                    a.cascade.path.truncate(depth);
                    c.notify();
                }
            });
        });
        self.cascade.hover = Some(PendingHover {
            depth,
            branch: None,
            rect: Bounds::default(),
            _task: task,
        });
    }
    #[cfg(all(test, windows))]
    pub(super) fn open_depth(&self) -> usize {
        self.cascade.path.len()
    }
    fn arm_branch(
        &mut self,
        depth: usize,
        next: Option<Branch>,
        rect: Bounds<Pixels>,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        // Motion within the same row must neither restart nor starve the timer.
        if self.cascade.hover.as_ref().is_some_and(|pending| {
            pending.depth == depth && pending.branch == next && pending.rect == rect
        }) {
            return;
        }
        if self.cascade.path.get(depth).map(|(b, _)| b) == next.as_ref() {
            self.leave_branches(depth + 1, w, c);
            return;
        }
        self.cascade.hover = None;
        let seq = self.context_menu_seq;
        self.cascade.keyboard = None;
        let delay = if self.cascade.path.len() > depth {
            160
        } else {
            85
        };
        let branch = next.clone();
        let task = c.spawn_in(w, async move |weak, c| {
            c.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            let _ = Self::update_owner(&weak, c, move |a, w, c| {
                if a.context_menu.as_ref().map(|m| m.seq) != Some(seq) {
                    return;
                }
                a.cascade.hover = None;
                if depth > a.cascade.path.len() || !rect.contains(&w.mouse_position()) {
                    return;
                }
                a.cascade.path.truncate(depth);
                if let Some(next) = next {
                    if next == Branch::Tags {
                        a.batch_input.update(c, |i, c| i.set_value("", w, c));
                    }
                    a.cascade.path.push((next, rect));
                }
                c.notify()
            });
        });
        self.cascade.hover = Some(PendingHover {
            depth,
            branch,
            rect,
            _task: task,
        });
    }
    fn branch_row(
        &self,
        row: gpui::Stateful<gpui::Div>,
        rect: Rc<Cell<Bounds<Pixels>>>,
        next: Option<Branch>,
        depth: usize,
        c: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let copy = rect.clone();
        let motion_rect = rect.clone();
        let motion_branch = next.clone();
        let hot = next.is_some() && self.cascade.path.get(depth).map(|(b, _)| b) == next.as_ref();
        row.relative()
            .when(hot, |r| r.bg(t::bg4()))
            .child(
                canvas(move |b, _, _| copy.set(b), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            // Enter covers layout changes under a stationary pointer. Motion also
            // recovers a cancelled hover without making the user exit the row.
            .on_mouse_move(c.listener(move |a, _, w, c| {
                c.stop_propagation();
                a.arm_branch(depth, motion_branch.clone(), motion_rect.get(), w, c)
            }))
            .on_hover(c.listener(move |a, over: &bool, w, c| {
                if *over {
                    a.arm_branch(depth, next.clone(), rect.get(), w, c)
                }
            }))
    }
    pub(super) fn tag_trigger(&self, c: &mut Context<Self>) -> AnyElement {
        let anchor = Rc::new(Cell::new(Bounds::default()));
        self.branch_row(
            item("添加标签", I::Tag, false)
                .child(div().flex_1())
                .child(Icon::new(I::ChevronRight).xsmall()),
            anchor.clone(),
            Some(Branch::Tags),
            0,
            c,
        )
        .on_click(c.listener(move |a, _, w, c| {
            if !a.tags_open() {
                a.cascade.hover = None;
                a.cascade.path = vec![(Branch::Tags, anchor.get())];
                a.batch_input.update(c, |i, c| i.set_value("", w, c));
            }
            a.batch_input.update(c, |i, c| i.focus(w, c));
            c.notify()
        }))
        .into_any_element()
    }
    pub(super) fn folder_width(&self, parent: &str, w: &Window, limit: usize) -> f32 {
        let Some(items) = self.cascade.folders.get(parent) else {
            return 134.;
        };
        let content = items
            .iter()
            .map(|(path, n)| {
                label_width(w, n)
                    + if self.cascade.folders.contains_key(path) {
                        77.
                    } else {
                        56.
                    }
            })
            .fold(104., f32::max);
        (content
            + if items.len() > limit {
                SCROLL_GUTTER
            } else {
                0.
            })
        .min(254.)
    }
    pub(super) fn folder_region(
        &self,
        parent: &str,
        depth: usize,
        limit: usize,
        c: &mut Context<Self>,
    ) -> Option<(AnyElement, f32)> {
        let entries = self.cascade.folders.get(parent)?;
        let height = entries.len().min(limit) as f32 * 32.;
        let scrollable = entries.len() > limit;
        let scroll = self.cascade.scroll(parent);
        let current = match self.context_menu.as_ref().map(|m| &m.kind) {
            Some(ContextMenuKind::Note { folder, .. }) => Some(folder.as_str()),
            _ => None,
        };
        let rows = entries
            .iter()
            .enumerate()
            .map(|(idx, (path, name))| {
                let target = path.clone();
                let here = current == Some(path.as_str());
                let has = self.cascade.folders.contains_key(path);
                let arrow = path.clone();
                let rect = Rc::new(Cell::new(Bounds::default()));
                let anchor = rect.clone();
                let row = h_flex()
                    .id(SharedString::from(format!("folder-choice-{path}")))
                    .items_center()
                    .h(px(32.))
                    .flex_shrink_0()
                    .px(px(9.))
                    .gap(px(8.))
                    .cursor_pointer()
                    .rounded(px(6.))
                    .text_size(px(12.5))
                    .when(self.cascade.keyboard == Some((depth, idx)), |s| {
                        s.bg(t::bg4())
                    })
                    .text_color(if here { t::amber() } else { t::fg2() })
                    .hover(|s| s.bg(t::bg4()).text_color(t::fg()))
                    .child(Icon::new(I::Folder).xsmall())
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(name.clone()),
                    )
                    .when(has, |r| {
                        r.child(
                            div()
                                .id("branch-arrow")
                                .p(px(2.))
                                .rounded(px(4.))
                                .hover(|s| s.bg(t::bg3()))
                                .child(Icon::new(I::ChevronRight).xsmall())
                                .on_click(c.listener(move |a, _, _, c| {
                                    c.stop_propagation();
                                    a.cascade.hover = None;
                                    a.cascade.path.truncate(depth);
                                    a.cascade
                                        .path
                                        .push((Branch::Folder(arrow.clone()), anchor.get()));
                                    c.notify()
                                })),
                        )
                    });
                self.branch_row(
                    row,
                    rect,
                    has.then(|| Branch::Folder(path.clone())),
                    depth,
                    c,
                )
                .on_click(
                    c.listener(move |a, _, w, c| a.pick_destination(target.clone(), false, w, c)),
                )
            })
            .collect::<Vec<_>>();
        let parent = parent.to_owned();
        let scrolled = scroll.clone();
        let list = v_flex()
            .id(SharedString::from(format!("branches-{parent}")))
            .size_full()
            .track_scroll(&scroll)
            .overflow_y_scroll()
            .when(scrollable, |r| r.pr(px(SCROLL_GUTTER)))
            .children(rows);
        Some((
            div()
                .relative()
                .h(px(height))
                .flex_shrink_0()
                .w_full()
                .on_scroll(c.listener(move |a, ev: &gpui::ScrollEvent, w, c| {
                    if !scrollable {
                        c.stop_propagation();
                        return;
                    }
                    a.cascade.hover = None;
                    a.cascade.keyboard = None;
                    if a.cascade.path.len() > depth {
                        a.cascade.path.truncate(depth);
                        c.notify()
                    }
                    // A small scroll can leave the pointer inside the same row,
                    // which does not produce another hover-enter event.
                    let y = ev.position.y - scrolled.bounds().top() - scrolled.offset().y;
                    let idx = (f32::from(y) / 32.) as usize;
                    if let Some(mut rect) = scrolled.bounds_for_item(idx)
                        && let Some((path, _)) = a
                            .cascade
                            .folders
                            .get(&parent)
                            .and_then(|rows| rows.get(idx))
                        && a.cascade.folders.contains_key(path)
                    {
                        rect.origin += scrolled.offset();
                        if rect.contains(&ev.position) {
                            a.arm_branch(depth, Some(Branch::Folder(path.clone())), rect, w, c);
                        }
                    }
                    c.stop_propagation()
                }))
                .child(list)
                .when(scrollable, |el| el.child(Scrollbar::vertical(&scroll)))
                .into_any_element(),
            height,
        ))
    }
    fn matching_tags(&self, c: &App) -> Vec<String> {
        let query = self
            .batch_input
            .read(c)
            .value()
            .trim()
            .trim_start_matches('#')
            .to_lowercase();
        self.tags
            .iter()
            .filter(|t| query.is_empty() || t.name.to_lowercase().contains(&query))
            .map(|t| t.name.clone())
            .collect()
    }
    pub(super) fn cascade_key(&mut self, key: &str, w: &mut Window, c: &mut Context<Self>) -> bool {
        let Some(menu) = self.context_menu.as_ref() else {
            return false;
        };
        if !matches!(
            menu.kind,
            ContextMenuKind::Note { .. }
                | ContextMenuKind::Batch
                | ContextMenuKind::Move
                | ContextMenuKind::Labels
        ) || self.is_trash_view()
        {
            return false;
        }
        let tags = self.tags_open();
        let depth = self.cascade.path.len();
        if tags && self.batch_input.read(c).is_composing() {
            return false;
        }
        if key == "left" && depth > 0 && !tags {
            return self.pop_cascade(c);
        }
        if !matches!(
            key,
            "down" | "up" | "home" | "end" | "pageup" | "pagedown" | "enter" | "right"
        ) {
            return false;
        }
        let index = self
            .cascade
            .keyboard
            .filter(|&(d, _)| d == depth)
            .map(|(_, ix)| ix);
        if tags && matches!(key, "home" | "end" | "right") {
            return false;
        }
        let parent = match self.cascade.path.last() {
            Some((Branch::Folder(p), _)) => p.as_str(),
            _ => "",
        };
        let names = if tags {
            self.matching_tags(c)
        } else {
            Vec::new()
        };
        let entries = self.cascade.folders.get(parent);
        let len = if tags {
            names.len()
        } else {
            entries.map_or(0, Vec::len)
        };
        if len == 0 {
            return false;
        }
        let scroll = self.cascade.scroll(if tags { "#tags/" } else { parent });
        let page = (f32::from(scroll.bounds().size.height) / 32.).max(1.) as usize;
        let pos = index.unwrap_or(0).min(len - 1);
        self.cascade.hover = None;
        let ix = match key {
            "enter" | "right" => {
                if index.is_none() {
                    return false;
                }
                let value = if tags {
                    names[pos].clone()
                } else {
                    entries.unwrap()[pos].0.clone()
                };
                if key == "enter" {
                    self.pick_destination(value, tags, w, c)
                } else if self.cascade.folders.contains_key(&value)
                    && let Some(rect) = scroll.bounds_for_item(pos)
                {
                    self.cascade.path.push((Branch::Folder(value), rect));
                    self.cascade.keyboard = Some((depth + 1, 0));
                    c.notify()
                }
                return true;
            }
            "pageup" => pos.saturating_sub(page),
            "pagedown" => (pos + page).min(len - 1),
            "home" => 0,
            "end" => len - 1,
            "up" if index.is_none() || pos == 0 => len - 1,
            "up" => pos - 1,
            "down" if index.is_none() => 0,
            _ => (pos + 1) % len,
        };
        self.cascade.keyboard = Some((depth, ix));
        scroll.scroll_to_item(ix);
        c.notify();
        true
    }
    pub(super) fn tag_region(&self, limit: usize, c: &mut Context<Self>) -> (AnyElement, f32) {
        let names = self.matching_tags(c);
        let scroll = self.cascade.scroll("#tags/");
        let count = names.len();
        let h = count.clamp(1, limit) as f32 * 32.;
        let list = v_flex()
            .id(("tag-options", self.context_menu_seq))
            .size_full()
            .track_scroll(&scroll)
            .overflow_y_scroll()
            .when(count > limit, |r| r.pr(px(SCROLL_GUTTER)))
            .when(count == 0, |r| {
                r.child(
                    div()
                        .p(px(7.))
                        .text_color(t::fg3())
                        .text_size(px(12.))
                        .child("回车添加新标签"),
                )
            })
            .children(names.into_iter().enumerate().map(|(i, t)| {
                let value = t;
                h_flex()
                    .id(("pick-tag", i))
                    .when(
                        self.cascade.keyboard == Some((self.cascade.path.len(), i)),
                        |s| s.bg(t::bg4()),
                    )
                    .items_center()
                    .cursor_pointer()
                    .gap(px(8.))
                    .px(px(10.))
                    .flex_shrink_0()
                    .h(px(32.))
                    .rounded(px(6.))
                    .hover(|r| r.bg(t::bg4()))
                    .text_color(t::fg())
                    .text_size(px(12.5))
                    .child(Icon::new(I::Tag).xsmall())
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(value.clone()),
                    )
                    .on_click(
                        c.listener(move |a, _, w, c| a.pick_destination(value.clone(), true, w, c)),
                    )
            }));
        let list = div()
            .relative()
            .w_full()
            .h(px(h))
            .flex_shrink_0()
            .child(list)
            .when(count > limit, |s| s.child(Scrollbar::vertical(&scroll)));
        (
            v_flex()
                .gap(px(6.))
                .child(helpers::FormInput::new(&self.batch_input))
                .child(list)
                .into_any_element(),
            h + 40.,
        )
    }
    pub(super) fn flyouts(&self, w: &Window, c: &mut Context<Self>) -> Vec<AnyElement> {
        let viewport = w.viewport_size();
        let mut out = Vec::new();
        let mut open_left = false;
        for (d, (branch, r)) in self.cascade.path.iter().enumerate() {
            let limit = (((f32::from(viewport.height) - 110.) / 32.) as usize).clamp(1, 9);
            let (child, h, width) = match branch {
                Branch::Folder(path) => {
                    let Some((child, h)) = self.folder_region(path, d + 1, limit, c) else {
                        break;
                    };
                    (child, h, self.folder_width(path, w, limit))
                }
                Branch::Tags => {
                    let (child, h) = self.tag_region(limit, c);
                    (child, h, 206.)
                }
            };
            let width = px(width);
            let right = r.right() + px(4.);
            let left = r.left() - width - px(4.);
            // Continue in the current direction until we reach the next edge.
            open_left = (open_left && left >= px(6.)) || right + width > viewport.width - px(8.);
            let x = if open_left { left } else { right };
            let y = (r.top() - px(6.))
                .min(viewport.height - px(h + 20.))
                .max(px(40.));
            out.push(
                v_flex()
                    .id(("flyout", d))
                    .absolute()
                    .left(x.max(px(6.)))
                    .top(y)
                    .w(width)
                    .p(px(5.))
                    .occlude()
                    .rounded(px(9.))
                    .bg(t::bg2())
                    .border_1()
                    .border_color(t::line2())
                    .shadow_lg()
                    .on_mouse_move(c.listener(move |a, _, w, c| {
                        c.stop_propagation();
                        a.leave_branches(d + 1, w, c);
                    }))
                    .on_any_mouse_down(|_, _, c| c.stop_propagation())
                    .on_scroll(|_, _, c| c.stop_propagation())
                    .child(child)
                    .into_any_element(),
            );
        }
        out
    }
}
