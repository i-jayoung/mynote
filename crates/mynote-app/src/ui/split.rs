//! Two notes in the same window. The companion is a normal retained tab, with
//! its own input entities, undo history, save timer and scroll handles.
use super::helpers::Pressable as _;
use super::workspace::{Position, Side};
use super::*;
use gpui::{AnyElement, MouseButton, StatefulInteractiveElement, point};
use gpui_component::input::{Input, Textarea};
use gpui_component::scroll::Scrollbar;
use gpui_component::text::TextView;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit_assets::IconName as I;

// Keep list drags distinct from tab reordering. The title follows the pointer
// even when the drag started at the far edge of a wide note card.
pub(super) struct ListDrag(pub String);
pub(super) struct DragLabel(pub gpui::Point<gpui::Pixels>, pub String);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .left(self.0.x + px(12.))
            .top(self.0.y + px(14.))
            .bg(t::bg3())
            .border_1()
            .border_color(t::line2())
            .rounded(px(6.))
            .px(px(10.))
            .py(px(6.))
            .text_size(px(12.))
            .text_color(t::fg())
            .max_w(px(220.))
            .truncate()
            .child(self.1.clone())
    }
}

pub(super) struct Editor {
    base: Note,
    root: std::path::PathBuf,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    title_caret: Entity<editor::SmoothCaretOverlay>,
    body_caret: Entity<editor::SmoothCaretOverlay>,
    preview: Entity<TextViewState>,
    preview_focus: FocusHandle,
    scroll: ScrollHandle,
    dirty: bool,
    pub(super) recheck: bool,
    draft: editing::Draft,
    timer: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl MyNoteApp {
    pub(super) fn export_side_title(&self, c: &App) -> Option<String> {
        Some(self.side_editor.as_ref()?.title.read(c).value().to_string())
    }

    pub(super) fn export_side(&self, c: &App) -> Option<(String, String)> {
        let (_, body) = self.asset_side()?;
        Some((self.export_side_title(c)?, body.read(c).value().to_string()))
    }

    pub(super) fn asset_side(&self) -> Option<(&Note, &Entity<TextareaState>)> {
        let s = self.side_editor.as_ref()?;
        if !self.split_visible()
            || s.root != self.config.vault_path
            || self.workspace.side()?.0 != s.base.id
        {
            return None;
        }
        Some((&s.base, &s.body))
    }

    pub(super) fn split_eligible(&self, note: &NoteSummary) -> bool {
        !note.encrypted || self.backend.is_note_unlocked(&note.id)
    }

    pub(super) fn side_pending(&self, id: &str) -> bool {
        self.side_editor
            .as_ref()
            .is_some_and(|s| s.base.id == id && s.dirty)
    }

    fn split_candidate(&self, id: &str) -> bool {
        self.notes
            .iter()
            .find(|n| n.id == id)
            .is_some_and(|n| self.split_eligible(n))
    }

    fn accept_split(&mut self, id: &str, c: &mut Context<Self>) -> bool {
        if self.is_trash_view() {
            return false;
        }
        if self.is_active_note_locked() || !self.split_candidate(id) {
            self.show_toast("请先打开并解锁笔记再分屏", false, c);
            return false;
        }
        true
    }

    pub(super) fn split_visible(&self) -> bool {
        !self.is_trash_view()
            && !self.is_active_note_locked()
            && self.active_note.as_ref().is_some_and(|n| {
                self.workspace
                    .side()
                    .is_some_and(|(id, _)| id != n.id && self.split_candidate(id))
            })
    }

    pub(super) fn side_focused(&self, w: &Window, c: &App) -> bool {
        self.side_editor.as_ref().is_some_and(|s| {
            s.body.read(c).focus_handle(c).is_focused(w)
                || s.title.read(c).focus_handle(c).is_focused(w)
                || s.preview_focus.is_focused(w)
        })
    }

    fn side_layout(&mut self) -> Option<&mut Side> {
        self.workspace.tabs.iter_mut().find_map(|t| t.side.as_mut())
    }

    pub(super) fn pick_split(&mut self, w: &mut Window, c: &mut Context<Self>) {
        self.tab_ui.menu = None;
        self.context_menu = None;
        if self.is_trash_view() {
            self.show_toast("请先退出回收站再分屏", false, c);
            return;
        }
        if self.is_active_note_locked() {
            self.show_toast("请先解锁当前笔记", false, c);
            return;
        }
        if self
            .notes
            .iter()
            .filter(|n| self.split_eligible(n))
            .nth(1)
            .is_none()
        {
            self.show_toast(
                "需要两篇可直接打开的笔记，请先解锁加密笔记或新建笔记",
                false,
                c,
            );
            return;
        }
        if self.active_note.is_none() {
            let next = self
                .workspace
                .recent
                .iter()
                .find_map(|r| {
                    self.notes
                        .iter()
                        .find(|n| n.id == r.id && self.split_eligible(n))
                })
                .or_else(|| self.notes.iter().find(|n| self.split_eligible(n)))
                .map(|n| n.id.clone());
            if let Some(id) = next {
                self.open_from_list(id, true, w, c);
            }
        }
        if self.active_note.is_none() {
            return;
        }
        if self.is_active_note_locked() {
            self.show_toast("请先解锁当前笔记", false, c);
            return;
        }
        self.open_palette(w, c);
        self.tab_ui.pick_side = true;
        c.notify();
    }

    pub(super) fn split_with(
        &mut self,
        id: &str,
        first: Option<bool>,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        self.tab_ui.menu = None;
        self.context_menu = None;
        if !self.accept_split(id, c) {
            return;
        }
        self.flush_save_sync(c);
        if self.saving || !self.flush_desktop_cards(c) {
            return;
        }
        if self.active_note.is_none() {
            let other = self
                .workspace
                .tabs
                .iter()
                .filter_map(|t| t.id.as_ref())
                .find(|v| *v != id && self.split_candidate(v))
                .cloned()
                .or_else(|| {
                    self.notes
                        .iter()
                        .find(|n| n.id != id && self.split_eligible(n))
                        .map(|n| n.id.clone())
                });
            if let Some(other) = other {
                self.open_from_list(other, true, w, c);
            }
        }
        if self.is_active_note_locked() {
            return;
        }
        if self.active_note.as_ref().is_none_or(|n| n.id == id) {
            if let Some((_, layout)) = self.workspace.side()
                && let Some(first) = first
            {
                if layout.first == first {
                    self.swap_split(c);
                }
                return;
            }
            self.pick_split(w, c);
            return;
        }
        self.capture_position(c);
        let mut layout = self.workspace.side().map(|(_, s)| s).unwrap_or_default();
        if let Some(first) = first {
            layout.first = first;
        }
        if self
            .workspace
            .side()
            .is_none_or(|(current, _)| current != id)
        {
            layout.preview = self
                .workspace
                .positions
                .get(id)
                .is_some_and(|p| p.mode == EditorMode::Preview);
        }
        self.workspace.pair(id, layout);
        self.workspace.record(id, mynote_core::clock::now_ms());
        self.tab_ui.reveal = true;
        self.tab_ui.suggestions = None;
        self.checkpoint_workspace(true, c);
        c.notify();
    }

    pub(super) fn swap_split(&mut self, c: &mut Context<Self>) {
        if let Some(layout) = self.side_layout() {
            layout.first = !layout.first;
            layout.ratio = 1. - layout.ratio;
            c.notify();
        }
    }

    // Selecting the companion's tab promotes it to the full editor in place.
    // Never leave two writers for a single id.
    pub(super) fn change_split_active(
        &mut self,
        old: Option<&str>,
        next: Option<&str>,
        c: &mut Context<Self>,
    ) {
        let Some((id, mut layout)) = self.workspace.side() else {
            return;
        };
        if Some(id) != next {
            return;
        }
        self.capture_side_position(c);
        self.workspace.clear_side();
        if let Some(old) = old
            && Some(old) != next
            && self.split_candidate(old)
            && let Some(tab) = self
                .workspace
                .tabs
                .iter_mut()
                .find(|t| t.id.as_deref() == Some(old))
        {
            tab.temporary = false;
            layout.first = !layout.first;
            layout.preview = self.mode == EditorMode::Preview;
            tab.side = Some(layout);
        }
        self.side_editor = None;
    }

    pub(super) fn end_split(&mut self, keep_side: bool, w: &mut Window, c: &mut Context<Self>) {
        self.flush_save_sync(c);
        if self.saving {
            return;
        }
        self.capture_side_position(c);
        let next = self.workspace.side().map(|(id, _)| id.to_owned());
        self.workspace.clear_side();
        self.side_editor = None;
        self.tab_ui.resizing = None;
        if keep_side && let Some(id) = next {
            self.open_from_list(id, true, w, c);
        }
        self.checkpoint_workspace(true, c);
        c.notify();
    }

    pub(super) fn capture_side_position(&mut self, c: &App) {
        let Some(s) = &self.side_editor else { return };
        let Some((id, layout)) = self.workspace.side() else {
            return;
        };
        if s.base.encrypted || id != s.base.id || self.workspace.id() == Some(id) {
            return;
        }
        let input = s.body.read(c);
        let pos = Position {
            mode: if layout.preview {
                EditorMode::Preview
            } else {
                EditorMode::Edit
            },
            selection: input.selected_range(),
            scroll: input.scroll_offset().y.into(),
            preview: s.scroll.offset().y.into(),
            outline: self
                .workspace
                .positions
                .get(id)
                .map_or([false; 2], |p| p.outline),
        };
        self.workspace.positions.insert(id.to_owned(), pos);
    }

    pub(super) fn clear_protected_side(&mut self, id: Option<&str>) {
        if self.workspace.side().is_some_and(|(other, _)| {
            id.map_or_else(
                || {
                    self.active_note.as_ref().is_some_and(|n| n.encrypted)
                        || self.notes.iter().any(|n| n.id == other && n.encrypted)
                },
                |id| id == other || self.workspace.id() == Some(id),
            )
        }) {
            self.workspace.clear_side();
            self.tab_ui.resizing = None;
        }
        if self
            .side_editor
            .as_ref()
            .is_some_and(|s| id.map_or(s.base.encrypted, |id| id == s.base.id))
        {
            self.side_editor = None;
        }
    }

    fn side_changed(&mut self, c: &mut Context<Self>) {
        let Some(s) = &mut self.side_editor else {
            return;
        };
        s.dirty = true;
        s.timer = Some(c.spawn(async move |weak, c| {
            c.background_executor()
                .timer(Duration::from_millis(480))
                .await;
            let _ = weak.update(c, |a, c| {
                a.flush_side(c);
            });
        }));
        c.notify();
    }

    pub(super) fn flush_side(&mut self, c: &mut Context<Self>) -> bool {
        let Some(s) = &mut self.side_editor else {
            return true;
        };
        if !s.dirty {
            return true;
        }
        let mut note = s.base.clone();
        note.body = s.body.read(c).value().to_string();
        note.title = s.title.read(c).value().to_string();
        if note.body == s.base.body && note.title == s.base.title {
            s.dirty = false;
            return true;
        }
        let pwd = self.backend.unlocked_password(&note.id);
        let (result, merged, conflict, same) = {
            let v = self.backend.vault.read().unwrap();
            if s.root != self.config.vault_path
                || v.root() != s.root
                || v.locked()
                || (note.encrypted && pwd.is_none())
            {
                return false;
            }
            self.backend.mark_internal_write();
            s.draft.save(&v, &note, Some(&s.base), pwd.as_deref())
        };
        self.backend.mark_internal_write();
        let Ok(saved) = result else {
            self.show_toast("分屏笔记保存失败，已保留编辑内容，请重试", false, c);
            return false;
        };
        s.dirty = false;
        if saved.encrypted
            && let Some(password) = pwd
        {
            if conflict {
                self.backend
                    .set_unlocked_password(saved.id.clone(), password);
            }
            self.backend
                .cache_decrypted_body(&saved.id, saved.updated, saved.body.clone());
        }
        if conflict || merged {
            self.side_editor = None;
            if conflict {
                let layout = self.workspace.side().map(|(_, s)| s).unwrap_or_default();
                self.workspace.pair(&saved.id, layout);
            }
            self.show_toast(
                if conflict {
                    "分屏笔记已另存为冲突副本"
                } else {
                    "分屏笔记已合并远端更改"
                },
                false,
                c,
            );
        } else {
            s.base = saved.clone();
        }
        if !same {
            self.guard.local_change(&self.config, true);
        }
        if !conflict && !same {
            self.follow_saved_tasks(&saved, c);
        }
        self.update_catalog_note(&saved);
        desktop_card::DesktopCardManager::sync_note(&saved.id, c);
        c.notify();
        true
    }
}

impl MyNoteApp {
    pub(super) fn prepare_side(&mut self, w: &mut Window, c: &mut Context<Self>) {
        // Restored layouts and remote changes can bypass the interactive picker.
        if let Some((id, _)) = self.workspace.side() {
            let meta = self.notes.iter().find(|n| n.id == id);
            if self.is_active_note_locked()
                || meta.is_some_and(|n| !self.split_eligible(n))
                || (meta.is_none() && self.catalog_job.is_none())
            {
                if self.flush_side(c) {
                    self.workspace.clear_side();
                    self.tab_ui.resizing = None;
                    self.side_editor = None;
                    self.checkpoint_workspace(true, c);
                }
                return;
            }
        }
        if !self.split_visible() {
            if self.side_editor.as_ref().is_some_and(|s| !s.dirty) {
                self.capture_side_position(c);
                self.side_editor = None;
            }
            return;
        }
        let (id, layout) = self.workspace.side().unwrap();
        let Some(meta) = self.notes.iter().find(|n| n.id == id) else {
            return;
        };
        if let Some(s) = &self.side_editor
            && s.base.id == id
            && s.root == self.config.vault_path
            && (s.dirty
                || (!s.recheck
                    && s.base.updated == meta.updated
                    && s.base.encrypted == meta.encrypted
                    && s.base.rel_path == meta.rel_path))
        {
            return;
        }
        let id = id.to_owned();
        if !self.flush_side(c) {
            return;
        }
        let note = {
            let v = self.backend.vault.read().unwrap();
            if v.locked() || v.root() != self.config.vault_path {
                return;
            }
            let Ok(mut n) = v.get_note(&id) else {
                return;
            };
            if n.id != id {
                return;
            }
            if n.encrypted {
                let Some(password) = self.backend.unlocked_password(&id) else {
                    self.workspace.clear_side();
                    return;
                };
                let Ok(clear) = v.decrypt_note_content(&id, &password, false) else {
                    self.backend.remove_unlocked_password(&id);
                    self.workspace.clear_side();
                    return;
                };
                n = clear;
            }
            n
        };
        if let Some(s) = &mut self.side_editor
            && s.root == self.config.vault_path
            && s.base.id == note.id
            && s.base.encrypted == note.encrypted
            && s.base.title == note.title
            && s.base.body == note.body
        {
            s.base = note;
            s.recheck = false;
            return;
        }
        self.capture_side_position(c);
        self.side_editor = None;
        let title = c.new(|cx| {
            let mut input = InputState::new(w, cx).placeholder("无标题");
            input.set_value(note.title.clone(), w, cx);
            input
        });
        let body = c.new(|cx| {
            let mut input = TextareaState::new(w, cx)
                .placeholder("开始写作…")
                .soft_wrap(true);
            input.set_value(note.body.clone(), w, cx);
            input
        });
        let scroll = ScrollHandle::new();
        if !note.encrypted
            && let Some(pos) = self.workspace.positions.get(&note.id)
        {
            let clamp = |i: usize| note.body.floor_char_boundary(i.min(note.body.len()));
            body.update(c, |s, c| {
                s.set_selected_range(clamp(pos.selection.start)..clamp(pos.selection.end), c);
                s.set_scroll_offset(point(px(0.), px(pos.scroll)), c);
            });
            scroll.set_offset(point(px(0.), px(pos.preview)));
        }
        let preview = c.new(|cx| {
            let md = if layout.preview {
                rich_html::prepare(&note.body).to_string()
            } else {
                String::new()
            };
            TextViewState::markdown(&md, cx).hit_testable(true)
        });
        let title_caret = c.new(|cx| editor::SmoothCaretOverlay::for_input(&title, t::bg2(), cx));
        let body_caret = c.new(|cx| editor::SmoothCaretOverlay::for_textarea(&body, t::bg2(), cx));
        let subs = vec![
            c.subscribe_in(&title, w, |a, src, ev: &InputEvent, w, c| {
                let Some(s) = a.side_editor.as_ref().filter(|s| s.title == *src) else {
                    return;
                };
                match ev {
                    InputEvent::Change => a.side_changed(c),
                    InputEvent::PressEnter { .. } => s.body.update(c, |b, c| b.focus(w, c)),
                    _ => {}
                }
            }),
            c.subscribe_in(&body, w, |a, src, ev: &InputEvent, _, c| {
                if matches!(ev, InputEvent::Change)
                    && a.side_editor.as_ref().is_some_and(|s| s.body == *src)
                {
                    a.follow_slash(src, true, c);
                    a.side_changed(c);
                }
            }),
            c.observe(&body, |_, entity, c| {
                let input = entity.read(c);
                if input.is_composing() || !input.decorations().is_empty() {
                    entity.update(c, editor::sync_ime_runs);
                }
            }),
        ];
        self.side_editor = Some(Editor {
            base: note,
            root: self.config.vault_path.clone(),
            title,
            body,
            preview,
            preview_focus: c.focus_handle(),
            scroll,
            title_caret,
            body_caret,
            dirty: false,
            recheck: false,
            draft: editing::Draft::companion(),
            timer: None,
            _subscriptions: subs,
        });
    }

    pub(super) fn switch_pane_mode(&mut self, side: bool, w: &mut Window, c: &mut Context<Self>) {
        if side {
            if !self.flush_side(c) {
                return;
            }
            let Some(layout) = self.side_layout() else {
                return;
            };
            layout.preview = !layout.preview;
            let preview = layout.preview;
            if let Some(s) = &self.side_editor {
                if preview {
                    let md = rich_html::prepare(&s.base.body);
                    s.preview.update(c, |p, c| p.set_text(&md, c));
                    w.focus(&s.preview_focus, c);
                } else {
                    s.body.update(c, |b, c| b.focus(w, c));
                }
            }
        } else {
            let mode = if self.mode == EditorMode::Preview {
                EditorMode::Edit
            } else {
                EditorMode::Preview
            };
            self.set_editor_mode(mode, w, c);
            if mode == EditorMode::Preview {
                w.focus(&self.focus_handle, c);
            } else {
                self.body_input.update(c, |b, c| b.focus(w, c));
            }
        }
        c.notify();
    }
    pub(super) fn split_area(&self, w: &Window) -> (f32, f32, bool) {
        let left = if self.focus_mode {
            0.
        } else {
            self.widths().iter().sum::<f32>() + 4.
        };
        let width = f32::from(w.viewport_size().width) - left;
        let stacked = width < 575.;
        if stacked {
            let top = if self.focus_mode { 38. } else { 74. };
            (
                top,
                (f32::from(w.viewport_size().height) - top - 7.).max(1.),
                true,
            )
        } else {
            (left, width - 7., false)
        }
    }
    pub(super) fn resize_split(&mut self, p: gpui::Point<gpui::Pixels>, w: &Window) {
        let (offset, span, stacked) = self.split_area(w);
        if let Some(layout) = self.side_layout() {
            let at = f32::from(if stacked { p.y } else { p.x });
            layout.ratio = bounded_ratio((at - offset - 3.5) / span, span, stacked);
        }
    }
}
fn bounded_ratio(ratio: f32, span: f32, stacked: bool) -> f32 {
    let min = ((if stacked { 148.0_f32 } else { 255. }) / span).min(0.5);
    if ratio.is_finite() {
        ratio.clamp(min, 1. - min)
    } else {
        0.5
    }
}

fn button(id: &'static str, icon: I, hint: &'static str) -> gpui::Stateful<gpui::Div> {
    h_flex()
        .id(id)
        .size(px(28.))
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .flex_shrink_0()
        .text_color(t::fg2())
        .pressable()
        .hover(|s| s.bg(t::bg4()).text_color(t::fg()))
        .tooltip(move |_, c| c.new(|_| tab_view::TabBadge(0, hint.to_string())).into())
        .child(Icon::new(icon).size(px(15.)))
}

impl MyNoteApp {
    pub(super) fn split_button(&self, c: &mut Context<Self>) -> AnyElement {
        let split = self.split_visible();
        let locked = self.is_active_note_locked();
        button(
            "two-notes",
            I::Columns2,
            if locked {
                "请先解锁当前笔记再分屏"
            } else if split {
                "退出分屏，保留标签页"
            } else {
                "双笔记分屏"
            },
        )
        .mx(px(2.))
        .when(locked, |s| s.opacity(0.45))
        .when(split, |s| s.bg(t::amber_bg()).text_color(t::amber()))
        .on_click(c.listener(move |a, _, w, c| {
            if split {
                a.end_split(false, w, c)
            } else {
                a.pick_split(w, c)
            }
        }))
        .into_any_element()
    }

    fn pane(&self, side: bool, w: &Window, c: &mut Context<Self>) -> AnyElement {
        let (id, layout) = self.workspace.side().unwrap();
        let s = self.side_editor.as_ref().filter(|s| {
            s.base.id == id && (!s.base.encrypted || self.backend.is_note_unlocked(id))
        });
        let n = if side {
            s.map(|s| &s.base)
        } else {
            self.active_note.as_ref()
        };
        let meta = self.notes.iter().find(|n| n.id == id);
        let caption = if side {
            meta.map(|n| n.title.clone())
        } else {
            n.map(|n| n.title.clone())
        }
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "无标题".into());
        let preview = if side {
            layout.preview
        } else {
            self.mode == EditorMode::Preview
        };
        let busy = if side {
            s.is_some_and(|s| s.dirty)
        } else {
            self.saving
        };
        let accent = if side { t::teal() } else { t::amber() };
        let mut panel = v_flex()
            .id(if side { "peer-pane" } else { "primary-pane" })
            .size_full()
            .min_w(px(0.))
            .min_h(px(0.))
            .overflow_hidden()
            .bg(t::bg2())
            .child(
                h_flex()
                    .w_full()
                    .h(px(40.))
                    .flex_shrink_0()
                    .items_center()
                    .px(px(8.))
                    .gap(px(4.))
                    .bg(t::bg1())
                    .border_b_1()
                    .border_color(t::line2())
                    .child(
                        div()
                            .w(px(3.))
                            .h(px(14.))
                            .rounded(px(2.))
                            .bg(accent)
                            .flex_shrink_0(),
                    )
                    .child(
                        h_flex()
                            .id("choose-pane")
                            .min_w(px(0.))
                            .flex_1()
                            .px(px(5.))
                            .gap(px(5.))
                            .items_center()
                            .rounded(px(5.))
                            .h(px(27.))
                            .pressable()
                            .hover(|s| s.bg(t::bg3()))
                            .on_click(c.listener(move |a, _, w, c| {
                                if side {
                                    a.pick_split(w, c)
                                } else {
                                    a.open_palette(w, c)
                                }
                            }))
                            .when(n.is_some_and(|n| n.encrypted) || n.is_none(), |h| {
                                h.child(Icon::new(I::Lock).xsmall().text_color(t::amber()))
                            })
                            .child(
                                div()
                                    .min_w(px(0.))
                                    .text_size(px(12.))
                                    .text_color(t::fg2())
                                    .truncate()
                                    .child(caption),
                            )
                            .child(Icon::new(I::ChevronDown).xsmall().text_color(t::fg3())),
                    )
                    .when(busy, |h| {
                        h.child(div().size(px(6.)).rounded(px(3.)).bg(accent))
                    })
                    .when(n.is_some(), |h| h.child(self.export_button(side, false, c)))
                    .when(n.is_some(), |h| {
                        h.child(
                            button(
                                "toggle-pane-mode",
                                if preview { I::Pencil } else { I::Eye },
                                if preview { "编辑" } else { "预览 Markdown" },
                            )
                            .when(preview, |s| s.text_color(accent).bg(t::bg3()))
                            .on_click(c.listener(move |a, _, w, c| a.switch_pane_mode(side, w, c))),
                        )
                    })
                    .child(
                        button("close-pane", I::X, "收起此窗格，保留标签页")
                            .on_click(c.listener(move |a, _, w, c| a.end_split(!side, w, c))),
                    ),
            );
        let Some(n) = n else {
            let key = id.to_owned();
            return panel
                .child(
                    v_flex()
                        .flex_1()
                        .gap(px(12.))
                        .items_center()
                        .justify_center()
                        .text_color(t::fg2())
                        .text_size(px(13.))
                        .child("暂时无法读取笔记")
                        .child(helpers::action_btn("side-open", "重新打开", true).on_click(
                            c.listener(move |a, _, w, c| a.open_from_list(key.clone(), true, w, c)),
                        )),
                )
                .into_any_element();
        };
        let (title, body, md, scroll, tc, bc) = if side {
            let e = s.unwrap();
            (
                &e.title,
                &e.body,
                &e.preview,
                &e.scroll,
                Some(e.title_caret.clone()),
                Some(e.body_caret.clone()),
            )
        } else {
            (
                &self.title_input,
                &self.body_input,
                &self.preview_state,
                &self.preview_scroll,
                self.caret_for(&self.title_input),
                self.caret_for(&self.body_input),
            )
        };
        let content = if preview {
            let owner = c.weak_entity();
            let md_view = TextView::new(md)
                .on_link_click(move |url,ev,_,cx|{
                    if matches!(ev,gpui::ClickEvent::Mouse(e) if !matches!(e.up.button,MouseButton::Left|MouseButton::Middle))
                        || matches!(ev,gpui::ClickEvent::Touch(e) if e.long_press){return;}
                    if url.starts_with("assets/") || url.starts_with("./assets/"){
                        let _=owner.update(cx,|a,c|a.export_attachment(url,side,c));
                     }else if let Some(fragment)=url.strip_prefix('#'){
                        let _=owner.update(cx,|a,c|{
                            if !side {
                                if fragment.is_empty(){a.preview_scroll.set_offset(Default::default());c.notify();}
                                else if let Some(i)=editor::anchor_index(&a.cached_outline,fragment){a.jump_to_outline_heading(i,c);}
                            } else if let Some(pane)=a.side_editor.as_ref(){
                                if fragment.is_empty(){pane.scroll.set_offset(Default::default());c.notify();return;}
                                let outline=super::parse_markdown_outline(&pane.body.read(c).value());
                                if let Some(i)=editor::anchor_index(&outline,fragment){
                                    Self::reveal_heading(&pane.preview,&pane.scroll,&outline[i],c);
                                }
                            }
                        });
                    }else if editor::external_link(url){cx.open_url(url);}
                })
                .style(editor::build_markdown_style(
                    c.theme().highlight_theme.clone(),
                ))
                .markdown_extensions(markdown_ext::mynote_markdown_extensions())
                .image_source(self.note_image_source(&n.file_path))
                .selectable(true)
                .stream_fade(false);
            let focus = if side {
                s.unwrap().preview_focus.clone()
            } else {
                self.focus_handle.clone()
            };
            div()
                .flex_1()
                .min_h(px(0.))
                .relative()
                .w_full()
                .child(
                    div()
                        .id("pane-read")
                        .when(side, |d| d.track_focus(&focus))
                        .on_mouse_down(MouseButton::Left, move |_, w, c| w.focus(&focus, c))
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(scroll)
                        .px(px(20.))
                        .py(px(14.))
                        .child(md_view),
                )
                .child(Scrollbar::vertical(scroll))
                .into_any_element()
        } else {
            v_flex()
                .flex_1()
                .w_full()
                .min_h(px(0.))
                .overflow_hidden()
                .child(
                    div()
                        .w_full()
                        .pt(px(9.))
                        .px(px(19.))
                        .relative()
                        .flex_shrink_0()
                        .child(
                            Input::new(title)
                                .appearance(false)
                                .bordered(false)
                                .h(px(41.))
                                .text_size(px(21.))
                                .line_height(px(30.))
                                .font_weight(gpui::FontWeight::SEMIBOLD),
                        )
                        .children(tc),
                )
                .child(
                    div()
                        .flex_1()
                        .relative()
                        .w_full()
                        .min_h(px(0.))
                        .overflow_hidden()
                        .child(
                            Textarea::new(body)
                                .on_paste(super::attachments::paste_handler(
                                    c.weak_entity(),
                                    self.note_switch_seq,
                                    side,
                                    body.clone(),
                                ))
                                .appearance(false)
                                .bordered(false)
                                .pl(px(20.))
                                .pr(px(20.))
                                .pb(px(16.))
                                .h_full(),
                        )
                        .when(!side, |s| s.children(self.task_highlight(c)))
                        .children(bc),
                )
                .into_any_element()
        };
        let focused = body.read(c).focus_handle(c).is_focused(w)
            || title.read(c).focus_handle(c).is_focused(w);
        panel = panel.child(content).child(
            h_flex()
                .h(px(28.))
                .flex_shrink_0()
                .w_full()
                .px(px(14.))
                .gap(px(8.))
                .border_t_1()
                .border_color(t::line())
                .text_size(px(11.))
                .text_color(t::fg3())
                .items_center()
                .child(Icon::new(I::Folder).xsmall())
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .child(self.folder_names.label(&n.folder)),
                )
                .when(!n.encrypted, |row| {
                    row.child(
                        div()
                            .id(if side {
                                "peer-assets"
                            } else {
                                "primary-assets"
                            })
                            .pressable()
                            .text_color(t::fg2())
                            .hover(|s| s.text_color(t::amber()))
                            .on_click(c.listener(move |a, _, _, c| a.open_note_assets(side, c)))
                            .child("附件"),
                    )
                })
                .child(
                    div()
                        .when(focused, |s| s.text_color(accent))
                        .child(if busy {
                            "待保存"
                        } else if preview {
                            "预览"
                        } else {
                            "编辑"
                        }),
                ),
        );
        if c.reduce_motion() {
            return panel.into_any_element();
        }
        // Animate only the replaced pane. Resizing must never restart the transition.
        panel
            .with_animation(
                SharedString::from(format!("pane-{}-{}-{preview}", n.id, side == layout.first)),
                Animation::new(Duration::from_millis(crate::ui::motion::SPLIT))
                    .with_easing(ease_out_cubic),
                |s, p| s.opacity(0.72 + 0.28 * p),
            )
            .into_any_element()
    }

    fn render_split(&self, w: &Window, c: &mut Context<Self>) -> AnyElement {
        let (_, layout) = self.workspace.side().unwrap();
        let (_, span, stacked) = self.split_area(w);
        let extent = px((bounded_ratio(layout.ratio, span, stacked) * span).round());
        let bar = div()
            .id("split-divider")
            .flex_shrink_0()
            .bg(t::bg0())
            .flex()
            .items_center()
            .justify_center()
            .when(stacked, |d| {
                d.h(px(7.)).w_full().cursor(gpui::CursorStyle::ResizeRow)
            })
            .when(!stacked, |d| {
                d.w(px(7.)).h_full().cursor(gpui::CursorStyle::ResizeColumn)
            })
            .hover(|d| d.bg(t::amber_bg_hover()))
            .when(self.tab_ui.resizing == Some(2), |d| {
                d.bg(t::amber_bg_hover())
            })
            .on_mouse_down(
                MouseButton::Right,
                c.listener(|a, e: &gpui::MouseDownEvent, _, c| {
                    c.stop_propagation();
                    a.tab_ui.resizing = None;
                    a.open_context_menu(ContextMenuKind::SplitDivider, e.position, c);
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                c.listener(|a, e: &gpui::MouseDownEvent, _, c| {
                    if cfg!(target_os = "macos") && e.modifiers.control {
                        c.stop_propagation();
                        a.open_context_menu(ContextMenuKind::SplitDivider, e.position, c);
                        return;
                    }
                    if e.click_count == 2 {
                        if let Some(layout) = a.side_layout() {
                            layout.ratio = 0.5;
                        }
                        a.tab_ui.resizing = None;
                    } else {
                        a.tab_ui.resizing = Some(2);
                    }
                    c.stop_propagation();
                    c.notify();
                }),
            )
            .child(
                div()
                    .rounded(px(2.))
                    .bg(t::fg3())
                    .when(stacked, |s| s.w(px(30.)).h(px(2.)))
                    .when(!stacked, |s| s.w(px(2.)).h(px(30.))),
            );
        let panel = div()
            .flex()
            .when(stacked, |s| s.flex_col())
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .w_full()
            .overflow_hidden()
            .child(
                div()
                    .flex_shrink_0()
                    .when(stacked, |s| s.w_full().h(extent))
                    .when(!stacked, |s| s.h_full().w(extent))
                    .child(self.pane(layout.first, w, c)),
            )
            .child(bar)
            .child(
                div()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .flex_1()
                    .when(stacked, |s| s.w_full())
                    .when(!stacked, |s| s.h_full())
                    .child(self.pane(!layout.first, w, c)),
            );
        panel.into_any_element()
    }

    pub(super) fn note_surface(&mut self, w: &mut Window, c: &mut Context<Self>) -> AnyElement {
        let child = if self.split_visible() {
            self.render_split(w, c)
        } else if self.active_note.is_none() && !self.is_trash_view() {
            if let Some(detail) = self.todo_detail(c) {
                detail
            } else {
                self.render_home(w, c)
            }
        } else {
            let dock = self.relation_dock(w, c);
            self.render_editor(dock, c).into_any_element()
        };
        v_flex()
            .id("note-drop")
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .w_full()
            .relative()
            .child(child)
            .when(
                c.has_active_drag() && !self.is_trash_view() && !self.is_active_note_locked(),
                |d| d.child(self.drop_targets(w, c)),
            )
            .into_any_element()
    }

    fn drop_note(&mut self, id: &str, first: bool, w: &mut Window, c: &mut Context<Self>) {
        if !self.accept_split(id, c) {
            return;
        }
        if self.split_visible()
            && let Some((other, layout)) = self.workspace.side()
        {
            let main = self.workspace.id() == Some(id);
            if main || other == id {
                let currently_first = if main { !layout.first } else { layout.first };
                if first != currently_first {
                    self.swap_split(c);
                }
                return;
            }
            // Replacing the primary tab must leave the companion's live inputs intact.
            if first != layout.first {
                self.open_from_list(id.to_owned(), true, w, c);
                return;
            }
        }
        if self.workspace.id() == Some(id) {
            let next = self
                .workspace
                .tabs
                .iter()
                .rev()
                .filter_map(|t| t.id.as_ref())
                .find(|v| v.as_str() != id && self.split_candidate(v))
                .cloned();
            if let Some(other) = next {
                self.split_with(&other, Some(!first), w, c);
            } else {
                self.pick_split(w, c);
                self.tab_ui.pick_first = Some(!first);
            }
        } else {
            self.split_with(id, Some(first), w, c);
        }
    }

    fn drop_targets(&self, w: &Window, c: &mut Context<Self>) -> impl IntoElement + use<> {
        let (_, span, stacked) = self.split_area(w);
        let ratio = self
            .workspace
            .side()
            .filter(|_| self.split_visible())
            .map_or(0.5, |(_, s)| s.ratio);
        let extent = px((bounded_ratio(ratio, span, stacked) * span).round() + 3.5);
        let mut layer = div()
            .absolute()
            .inset_0()
            .flex()
            .when(stacked, |d| d.flex_col());
        for first in [true, false] {
            let label = match (stacked, first) {
                (false, true) => "放在左侧",
                (false, false) => "放在右侧",
                (true, true) => "放在上方",
                (true, false) => "放在下方",
            };
            let target = div()
                .id(if first { "drop-first" } else { "drop-second" })
                .when(first && stacked, |d| d.h(extent).w_full().flex_shrink_0())
                .when(first && !stacked, |d| d.w(extent).h_full().flex_shrink_0())
                .when(!first, |d| d.flex_1().min_w(px(0.)).min_h(px(0.)))
                .flex()
                .items_center()
                .justify_center()
                .border_2()
                .border_color(t::amber())
                .bg(t::amber().opacity(0.10))
                .opacity(0.)
                .drag_over::<ListDrag>(|s, _, _, _| s.opacity(1.))
                .drag_over::<tab_view::TabBadge>(|s, _, _, _| s.opacity(1.))
                .on_drop(c.listener(move |a, data: &ListDrag, w, c| {
                    a.drop_note(&data.0, first, w, c);
                }))
                .on_drop(c.listener(move |a, data: &tab_view::TabBadge, w, c| {
                    if let Some(id) = a
                        .workspace
                        .tabs
                        .iter()
                        .find(|t| t.key.0 == data.0)
                        .and_then(|t| t.id.clone())
                    {
                        a.drop_note(&id, first, w, c);
                    }
                }))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(7.))
                        .px(px(13.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .bg(t::bg1())
                        .shadow_md()
                        .text_color(t::amber())
                        .text_size(px(13.))
                        .child(Icon::new(I::Columns2).small())
                        .child(label),
                );
            layer = layer.child(target);
        }
        layer
    }
}

#[cfg(all(test, windows))]
pub(super) async fn check_pair(
    view: &Entity<MyNoteApp>,
    handle: gpui::AnyWindowHandle,
    ids: &[String],
    cx: &mut gpui::AsyncApp,
) {
    for step in 0..14 {
        cx.update(|c| {
            c.update_window(handle, |_, w, c| {
                if step >= 9 {
                    let app = view.read(c);
                    let (left, span, stacked) = app.split_area(w);
                    assert!(!stacked);
                    let arrow = point(
                        w.viewport_size().width - px(16.),
                        app.tab_ui.scroll.bounds().center().y,
                    );
                    match step {
                        9 | 10 => {
                            let id = &ids[step - 9];
                            let row = app
                                .filtered_notes(c)
                                .iter()
                                .position(|n| &n.id == id)
                                .unwrap();
                            let from = app.note_list_follow.card_center(row);
                            let to = point(
                                px(left + span * if step == 9 { 0.25 } else { 0.75 }),
                                px(348.),
                            );
                            smoke::mouse_gesture(from, to, Default::default(), w, c);
                            let app = view.read(c);
                            assert_eq!(
                                app.workspace.side().map(|(id, l)| (id, l.first)),
                                Some((ids[0].as_str(), true)),
                                "list drag {step} from {from:?}"
                            );
                            assert_eq!(
                                app.workspace.id(),
                                Some(if step == 9 {
                                    ids[2].as_str()
                                } else {
                                    ids[1].as_str()
                                })
                            );
                        }
                        11 => {
                            let divider = point(px(left + span * 0.5 + 3.5), px(348.));
                            w.dispatch_event(
                                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                                    position: divider,
                                    button: MouseButton::Right,
                                    click_count: 1,
                                    ..Default::default()
                                }),
                                c,
                            );
                            w.draw(c).clear(c);
                            assert!(matches!(
                                view.read(c).context_menu.as_ref().map(|m| &m.kind),
                                Some(ContextMenuKind::SplitDivider)
                            ));
                            smoke::click_at(divider + point(px(46.), px(21.)), w, c);
                            assert!(!view.read(c).workspace.side().unwrap().1.first);
                        }
                        12 => {
                            smoke::click_at(arrow, w, c);
                            assert!(matches!(view.read(c).tab_ui.menu, Some((None, _))));
                        }
                        _ => {
                            assert!(app.tab_ui.menu_scroll.bounds().top() > arrow.y);
                            smoke::click_at(arrow, w, c);
                            assert!(view.read(c).tab_ui.menu.is_none());
                        }
                    }
                    return;
                }
                if matches!(step,1|6){
                    w.draw(c).clear(c);
                    let side=step==1;
                    let expected=&ids[if side{1}else{2}];
                    let button=view.read(c).export_anchors[side as usize].bounds();
                    assert!(button.size.width >= px(24.));
                    smoke::click_at(button.center(),w,c);
                    w.draw(c).clear(c);
                    assert!(matches!(view.read(c).context_menu.as_ref().map(|m|&m.kind),
                        Some(ContextMenuKind::Export{note_id,side:s}) if note_id==expected && *s==side
                    ));
                    view.update(c,|a,c|a.close_context_menu(c));
                }
                view.update(c, |a, c| match step {
                    0 => {
                        a.open_from_list(ids[0].clone(), true, w, c);
                        a.split_with(&ids[1], None, w, c);
                    }
                    1 => {
                        assert!(a.split_visible());
                        let side = a.side_editor.as_ref().unwrap();
                        assert_ne!(a.body_input.entity_id(), side.body.entity_id());
                        assert_eq!(side.base.id, ids[1]);
                        side.body.update(c, |s, c| s.insert("乙侧编辑", w, c));
                        a.insert_attachments(
                            &[super::attachments::Attachment {
                                name: "副窗格.pdf".into(),
                                data: Arc::new(b"side-only".to_vec()),
                                image: false,
                            }],
                            true,
                            w,
                            c,
                        );
                        a.body_input.update(c, |s, c| s.insert("甲侧编辑", w, c));
                    }
                    2 => {
                        a.flush_save_sync(c);
                        assert!(!a.saving);
                        let v = a.backend.vault.read().unwrap();
                        for (index, word) in ["甲侧编辑", "乙侧编辑"].into_iter().enumerate()
                        {
                            let body = v.get_note(&ids[index]).unwrap().body;
                            assert_eq!(
                                a.export_content(index == 1, c).unwrap().1.trim_end(),
                                body.trim_end()
                            );
                            assert_eq!(body.contains("[副窗格.pdf](assets/"), index == 1);
                            assert!(body.contains(word), "{index}: {body}");
                            assert!(!body.contains(if index == 0 {
                                "乙侧编辑"
                            } else {
                                "甲侧编辑"
                            }));
                        }
                        drop(v);
                        a.swap_split(c);
                        a.resize_split(point(px(825.), px(345.)), w);
                        let state = a.workspace.side().unwrap().1;
                        assert!(state.first && state.ratio != 0.5);
                        a.switch_pane_mode(true, w, c);
                    }
                    3 => {
                        assert!(a.workspace.side().unwrap().1.preview);
                        assert!(a.side_focused(w, c));
                        a.cycle_mode(w, c);
                        assert!(!a.workspace.side().unwrap().1.preview);
                        a.open_from_list(ids[1].clone(), true, w, c);
                    }
                    4 => {
                        assert_eq!(a.workspace.side().unwrap().0, ids[0]);
                        assert_eq!(a.active_note.as_ref().unwrap().id, ids[1]);
                        assert!(!a.workspace.side().unwrap().1.first);
                        a.split_with(&ids[2], None, w, c);
                        a.workspace.widths = Some([350., 470.]);
                    }
                    5 => {
                        assert!(a.split_area(w).2);
                        assert_eq!(a.side_editor.as_ref().unwrap().base.id, ids[2]);
                        a.end_split(true, w, c);
                    }
                    6 => {
                        assert!(a.workspace.side().is_none() && a.side_editor.is_none());
                        assert_eq!(a.workspace.id(), Some(ids[2].as_str()));
                        a.go_home(w, c);
                        a.tab_ui.templates = true;
                    }
                    7 => {
                        a.tab_ui.templates = false;
                        a.tab_ui.calendar = Some(mynote_core::clock::local_now().date());
                    }
                    _ => {
                        a.tab_ui.calendar = None;
                        a.workspace.widths = None;
                        a.open_from_list(ids[2].clone(), true, w, c);
                    }
                });
                w.draw(c).clear(c);
            })
            .unwrap();
        });
        cx.background_executor()
            .timer(Duration::from_millis(265))
            .await;
    }
    eprintln!(
        "native dual editor, preview, resize, swap, tab promotion, replacement, close and home passed"
    );
}

#[cfg(all(test, windows))]
pub(super) fn check_protected_pair(
    a: &mut MyNoteApp,
    ids: &[String],
    w: &mut Window,
    c: &mut Context<MyNoteApp>,
) {
    a.end_split(false, w, c);
    a.open_from_list(ids[0].clone(), true, w, c);
    let id = &ids[1];
    let note = a
        .backend
        .vault
        .read()
        .unwrap()
        .encrypt_note(id, "test-only")
        .unwrap();
    a.update_catalog_note(&note);
    a.tab_ui.pick_side = true;
    a.palette_input.update(c, |i, c| i.set_value("", w, c));
    assert!(!a.finder_contains(id, c));
    a.tab_ui.pick_side = false;
    a.drop_note(id, true, w, c);
    assert!(a.workspace.side().is_none());
    a.workspace.pair(id, Side::default());
    a.prepare_side(w, c);
    assert!(a.workspace.side().is_none());
    a.backend.set_unlocked_password(id, "test-only".into());
    a.split_with(id, None, w, c);
    a.prepare_side(w, c);
    assert!(a.split_visible());
    let s = a.side_editor.as_mut().unwrap();
    assert_eq!(s.base.id, *id);
    s.body
        .update(c, |i, c| i.set_value("锁定前的最后一次输入", w, c));
    s.dirty = true;
    assert!(
        a.export_content(true, c)
            .unwrap()
            .1
            .contains("锁定前的最后一次输入")
    );
    a.lock_note(id, w, c);
    assert!(a.export_content(true, c).is_none());
    assert!(!a.split_visible() && a.workspace.side().is_none() && a.side_editor.is_none());
    let saved = a
        .backend
        .vault
        .read()
        .unwrap()
        .decrypt_note_content(id, "test-only", false)
        .unwrap();
    assert_eq!(saved.body.trim(), "锁定前的最后一次输入");
    a.open_from_list(id.clone(), true, w, c);
    assert!(a.is_active_note_locked());
    a.drop_note(&ids[0], false, w, c);
    assert!(a.workspace.side().is_none());
    a.unlock_input
        .update(c, |i, c| i.set_value("test-only", w, c));
    a.unlock_active_note(w, c);
    a.split_with(&ids[0], None, w, c);
    a.prepare_side(w, c);
    assert!(a.split_visible());
    a.relock_all_notes(w, c);
    a.prepare_side(w, c);
    assert!(!a.split_visible() && a.workspace.side().is_none() && a.side_editor.is_none());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pairing_survives_serialization_and_preserves_pins() {
        let mut ws = workspace::Workspace::default();
        ws.open("a", false);
        ws.pin(0);
        ws.open("b", false);
        ws.pair("a", Side::default());
        assert_eq!(ws.id(), Some("b"));
        assert!(ws.tabs[0].pinned && !ws.tabs[1].temporary);
        let mut restored: workspace::Workspace =
            serde_json::from_value(serde_json::to_value(&ws).unwrap()).unwrap();
        assert_eq!(restored.side().unwrap().0, "a");
        restored.pair("c", Side::default());
        assert_eq!(restored.tabs.len(), 3);
        assert_eq!(restored.side().unwrap().0, "c");
        restored.close(2);
        restored.reopen();
        assert!(restored.side().is_none());
        assert_eq!(restored.tabs.len(), 3);
    }
    #[test]
    fn divider_leaves_space_for_both_editors() {
        assert_eq!(bounded_ratio(-1., 800., false), 255. / 800.);
        assert_eq!(bounded_ratio(3., 800., true), 1. - 148. / 800.);
        assert_eq!(bounded_ratio(0.1, 125., true), 0.5);
        assert_eq!(bounded_ratio(f32::NAN, 800., true), 0.5);
    }
}
