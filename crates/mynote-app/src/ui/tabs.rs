use super::workspace::{Position, Tab, Workspace};
use super::*;
use gpui::{Pixels, Point};
use std::time::Instant;

// Persist the other device's tab session for the next launch without moving
// focus, discarding undo history or closing a note that is being edited.
struct RemoteSession {
    current: (Vec<Tab>, usize),
    incoming: (Vec<Tab>, usize),
}

#[derive(Default)]
pub(super) struct TabUi {
    pub pick_side: bool,
    pub pick_first: Option<bool>,
    pub sidebar_min_width: f32,
    pub new_note_badge: String,
    pub passive: bool,
    pub typing: super::typewriter::Follow,
    pub wiki: super::wiki::Links,
    #[cfg(all(test, windows))]
    pub typewriter_button: ScrollHandle,
    #[cfg(all(test, windows))]
    pub modal_bounds: ScrollHandle,
    #[cfg(all(test, windows))]
    pub test_mac_titlebar: bool,
    #[cfg(all(test, windows))]
    pub reminder_button: ScrollHandle,
    pub task_scroll: ScrollHandle,
    pub task_viewport: (f32, f32),
    pub knowledge_scroll: ScrollHandle,
    pub reveal: bool,
    pub scroll: ScrollHandle,
    pub rail: super::tab_view::Rail,
    pub menu: Option<(Option<usize>, Point<Pixels>)>,
    pub menu_scroll: ScrollHandle,
    pub menu_cursor: Option<usize>,
    pub templates: bool,
    pub calendar: Option<jiff::civil::Date>,
    // Today's shortcut selects a note without replacing the current list filter.
    pub today_selection: Option<(jiff::civil::Date, String)>,
    pub knowledge: bool,
    pub knowledge_motion: Option<(Instant, f32)>,
    pub outline_motion: Option<(Instant, f32)>,
    pub collapsed_relations: HashSet<&'static str>,
    pub suggestions: Option<String>,
    pub repair: Option<String>,

    pub resizing: Option<usize>,
    pub bounds: Option<[f32; 4]>,
    pub(super) last_sync: Option<Instant>,
    fingerprint: Option<u64>,
    // One background writer per workspace. A final save cancels or joins it.
    pending_save: Option<Arc<std::sync::Mutex<bool>>>,
    pub(super) blocked: bool,
    pub(super) write_failed: bool,
    pub(super) awaiting_workspace: bool,
    remote_session: Option<RemoteSession>,
}

pub(crate) fn initial_bounds(
    cx: &App,
    config: &mynote_core::AppConfig,
) -> Option<gpui::Bounds<Pixels>> {
    let bytes = std::fs::read(config.window_path()).ok()?;
    let [left, top, width, height]: [f32; 4] = serde_json::from_slice(&bytes).ok()?;
    let screens = cx.displays();
    let screen = screens
        .iter()
        .map(|display| display.visible_bounds())
        .find(|bounds| {
            px(left) >= bounds.left()
                && px(top) >= bounds.top()
                && px(left) < bounds.right()
                && px(top) < bounds.bottom()
        })?;
    let (mut left, mut width, mut height) = (left, width, height);
    // Upgrade untouched legacy 1240x800 default bounds to the wider 1340x820 layout.
    if (width - 1240.).abs() < 1. && (height - 800.).abs() < 1. {
        left = (left - 50.).max(f32::from(screen.left()));
        width = 1340.;
        height = 820.;
    }
    let width = px(width.max(780.)).min(screen.size.width);
    let height = px(height.max(480.)).min(screen.size.height);
    Some(gpui::Bounds {
        origin: gpui::point(
            px(left).min(screen.right() - width).max(screen.left()),
            px(top).min(screen.bottom() - height).max(screen.top()),
        ),
        size: gpui::size(width, height),
    })
}

impl MyNoteApp {
    pub(super) fn remember_window(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self
            .tab_ui
            .last_sync
            .is_some_and(|last| last.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        if let gpui::WindowBounds::Windowed(bounds) = window.window_bounds() {
            let rect = [
                f32::from(bounds.origin.x),
                f32::from(bounds.origin.y),
                f32::from(bounds.size.width),
                f32::from(bounds.size.height),
            ];
            if self.tab_ui.bounds != Some(rect)
                && rect[2] >= 480.
                && rect[3] >= 320.
                && let Ok(data) = serde_json::to_vec(&rect)
            {
                use std::sync::atomic::{AtomicU64, Ordering};
                static WINDOW_SAVE_GEN: AtomicU64 = AtomicU64::new(0);
                static WINDOW_SAVE_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> =
                    std::sync::OnceLock::new();

                self.tab_ui.bounds = Some(rect);
                let seq = WINDOW_SAVE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
                let path = self.config.window_path();
                let root = self.config.vault_path.clone();
                cx.spawn(async move |weak, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            let lock = WINDOW_SAVE_LOCK.get_or_init(|| std::sync::Mutex::new(()));
                            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                            if WINDOW_SAVE_GEN.load(Ordering::Acquire) == seq {
                                return Some(mynote_core::secure_vault::atomic(&path, &data));
                            }
                            None
                        })
                        .await;
                    if let Some(saved) = result {
                        let _ = weak.update(cx, |this, cx| {
                            if this.config.vault_path != root || this.tab_ui.bounds != Some(rect) {
                                return;
                            }
                            if saved.is_err() {
                                this.tab_ui.bounds = None;
                            } else if this.config.local_path.is_some() {
                                this.guard.local_change(&this.config, false);
                                cx.notify();
                            }
                        });
                    }
                })
                .detach();
            }
        }
    }

    pub(super) fn widths(&self) -> [f32; 2] {
        let [sidebar, list] = self.workspace.widths.unwrap_or([232., 304.]);
        [
            sidebar.clamp(172., 360.).max(self.tab_ui.sidebar_min_width),
            list.clamp(245., 490.),
        ]
    }

    pub(super) fn divider(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id(("resize-column", index))
            .w(px(4.))
            .flex_shrink_0()
            .h_full()
            .cursor(gpui::CursorStyle::ResizeColumn)
            .when(index == 0, |bar| bar.bg(t::bg0()))
            .when(index == 1, |bar| bar.absolute().top_0().right_0())
            .hover(|hover| hover.bg(t::amber().opacity(0.65)))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    if event.click_count == 2 {
                        this.workspace.widths = None;
                        this.tab_ui.resizing = None;
                    } else {
                        this.tab_ui.resizing = Some(index);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }
    pub(super) fn capture_position(&mut self, cx: &App) {
        self.capture_side_position(cx);
        if self.is_trash_view() || self.is_active_note_locked() {
            return;
        }
        let Some(note) = self.active_note.as_ref() else {
            return;
        };
        if note.encrypted || self.workspace.id() != Some(&note.id) {
            return;
        }
        let input = self.body_input.read(cx);
        let mut position = Position {
            mode: self.mode,
            selection: input.selected_range(),
            scroll: input.scroll_offset().y.into(),
            preview: self.preview_scroll.offset().y.into(),
            outline: [self.outline_open_preview, self.outline_open_split],
        };
        if self.mode == EditorMode::Preview {
            let cached = self.workspace.positions.get(&note.id);
            position.selection = cached
                .map(|item| item.selection.clone())
                .unwrap_or_default();
            position.scroll = cached.map_or(0., |item| item.scroll);
        }
        self.workspace.positions.insert(note.id.clone(), position);
    }

    pub(super) fn restore_position(&self, cx: &mut Context<Self>) {
        if self.is_trash_view() || self.is_active_note_locked() {
            return;
        }
        let Some(note) = self.active_note.as_ref().filter(|note| !note.encrypted) else {
            return;
        };
        let Some(position) = self.workspace.positions.get(&note.id) else {
            return;
        };
        let clamp = |offset: usize| note.body.floor_char_boundary(offset.min(note.body.len()));
        if self.mode != EditorMode::Preview {
            let start = clamp(position.selection.start);
            let end = clamp(position.selection.end).max(start);
            self.body_input.update(cx, |input, cx| {
                input.set_selected_range(start..end, cx);
                input.set_scroll_offset(gpui::point(px(0.), px(position.scroll)), cx);
            });
        }
        self.preview_scroll
            .set_offset(gpui::point(px(0.), px(position.preview)));
    }

    pub(super) fn checkpoint_card_change(&mut self, cx: &mut Context<Self>) {
        self.tab_ui.last_sync = None;
        self.checkpoint_workspace(false, cx);
    }

    fn checkpoint_snapshot(&mut self) -> std::borrow::Cow<'_, Workspace> {
        if let Some(session) = &self.tab_ui.remote_session {
            if self.workspace.tabs == session.current.0
                && self.workspace.active == session.current.1
            {
                let mut saved = self.workspace.clone();
                saved.tabs.clone_from(&session.incoming.0);
                saved.active = session.incoming.1;
                return std::borrow::Cow::Owned(saved);
            }
            self.tab_ui.remote_session = None;
        }
        std::borrow::Cow::Borrowed(&self.workspace)
    }

    pub(super) fn receive_workspace(
        &mut self,
        before: serde_json::Value,
        after: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if self.tab_ui.blocked || self.tab_ui.awaiting_workspace {
            return;
        }
        self.workspace
            .collapsed
            .clone_from(&self.folder_tree.collapsed);
        let Ok(mut live) = serde_json::to_value(self.checkpoint_snapshot().as_ref()) else {
            return;
        };
        crate::backend::sync::canonical_workspace(&mut live);
        let merged = crate::backend::sync::merge_workspace(&before, &live, &after);
        let tabs_changed = merged["tabs"] != live["tabs"] || merged["active"] != live["active"];
        let card_changed = merged["todo"]["desktop"] != live["todo"]["desktop"];
        let Ok(mut ws) = serde_json::from_value::<Workspace>(merged) else {
            self.show_toast("无法应用云端工作区，请检查客户端版本", false, cx);
            return;
        };
        if tabs_changed {
            self.tab_ui.remote_session = Some(RemoteSession {
                current: (self.workspace.tabs.clone(), self.workspace.active),
                incoming: (std::mem::take(&mut ws.tabs), ws.active),
            });
        }
        ws.tabs = std::mem::take(&mut self.workspace.tabs);
        ws.active = self.workspace.active;
        let sort = self.list_sort();
        self.folder_tree.collapsed.clone_from(&ws.collapsed);
        self.workspace = ws;
        self.finder.invalidate();
        self.todos.stamp = None;
        if sort != self.list_sort() {
            self.prev_selected_idx = None;
            self.view_switch_seq = self.view_switch_seq.wrapping_add(1);
            if self.view == "tasks" {
                self.reset_task_order();
            } else {
                self.note_list_follow.reset_order(self.view_switch_seq);
            }
        }
        if card_changed {
            self.reset_synced_todo_card(cx);
        }
        self.tab_ui.fingerprint = None;
        self.checkpoint_workspace(true, cx);
        cx.notify();
    }

    pub(super) fn checkpoint_workspace(&mut self, force: bool, cx: &mut Context<Self>) {
        self.try_checkpoint_workspace(force, cx);
    }

    // True means the exact snapshot is already durable. Background saves return false.
    pub(super) fn try_checkpoint_workspace(&mut self, force: bool, cx: &mut Context<Self>) -> bool {
        if self.guard.locked
            || self.tab_ui.awaiting_workspace
            || (!force && (self.catalog_job.is_some() || self.tab_ui.pending_save.is_some()))
            || self.tab_ui.blocked
            || (!force
                && self
                    .tab_ui
                    .last_sync
                    .is_some_and(|last| last.elapsed() < Duration::from_secs(2)))
        {
            return false;
        }
        self.tab_ui.last_sync = Some(Instant::now());
        self.capture_position(cx);
        self.workspace
            .collapsed
            .clone_from(&self.folder_tree.collapsed);
        let Ok(bytes) = serde_json::to_vec(self.checkpoint_snapshot().as_ref()) else {
            return false;
        };
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        let hash = hasher.finish();
        if self.tab_ui.pending_save.is_none() && self.tab_ui.fingerprint == Some(hash) {
            self.tab_ui.write_failed = false;
            return true;
        }
        if force {
            if let Some(pending) = self.tab_ui.pending_save.take() {
                // The previous write could already have replaced the file, even
                // when the new state matches the last acknowledged fingerprint.
                *pending.lock().unwrap_or_else(|e| e.into_inner()) = true;
                self.tab_ui.fingerprint = None;
            }
            let result = {
                let vault = self.backend.vault.read().unwrap();
                if vault.root() != self.config.vault_path || vault.locked() {
                    return false;
                }
                Workspace::save_bytes(&vault, &bytes)
            };
            if result.is_ok() {
                if self.config.local_path.is_some() {
                    self.guard.schedule_sync(Instant::now());
                }
                self.tab_ui.fingerprint = Some(hash);
                self.tab_ui.write_failed = false;
            } else {
                self.tab_ui.write_failed = true;
                self.show_toast("暂时无法保存工作区，将自动重试", false, cx);
            }
            return result.is_ok();
        }
        // Periodic checkpoints run asynchronously with `try_read()` so a background cloud sync
        // holding `vault.write()` can NEVER stall the UI thread or trigger "Not Responding".
        let pending = Arc::new(std::sync::Mutex::new(false));
        self.tab_ui.pending_save = Some(pending.clone());
        let writer = pending.clone();
        let backend = self.backend.clone();
        let root = self.config.vault_path.clone();
        let data = zeroize::Zeroizing::new(bytes);
        cx.spawn(async move |weak, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let cancelled = writer.lock().unwrap_or_else(|e| e.into_inner());
                    if *cancelled {
                        return Ok(false);
                    }
                    let Ok(vault) = backend.vault.try_read() else {
                        return Ok(false);
                    };
                    if vault.root() != root || vault.locked() {
                        return Ok(false);
                    }
                    Workspace::save_bytes(&vault, &data).map(|()| true)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if !this
                    .tab_ui
                    .pending_save
                    .as_ref()
                    .is_some_and(|p| Arc::ptr_eq(p, &pending))
                {
                    return;
                }
                this.tab_ui.pending_save = None;
                match outcome {
                    Ok(true) => {
                        if this.config.local_path.is_some() {
                            this.guard
                                .schedule_sync(Instant::now() + Duration::from_secs(2));
                        }
                        this.tab_ui.fingerprint = Some(hash);
                        this.tab_ui.write_failed = false;
                    }
                    Ok(false) => {}
                    Err(_) => {
                        if !this.tab_ui.write_failed {
                            this.show_toast("暂时无法保存工作区，将自动重试", false, cx);
                        }
                        this.tab_ui.write_failed = true;
                    }
                }
            });
        })
        .detach();
        false
    }

    pub(super) fn passive_select(
        &mut self,
        id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tab_ui.passive = true;
        self.select_note(id, window, cx);
        self.tab_ui.passive = false;
    }

    pub(super) fn recent_notes(&self, query: &str) -> Vec<&NoteSummary> {
        let notes: HashMap<_, _> = self.notes.iter().map(|note| (&note.id, note)).collect();
        self.workspace
            .recent
            .iter()
            .filter_map(|visit| notes.get(&visit.id).copied())
            .filter(|note| note.archived_at.is_none() && self.search_note(note, query))
            .collect()
    }

    pub(super) fn open_recent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_save_sync(cx);
        if self.saving {
            return;
        }
        if self.is_trash_view() {
            self.view = "all".into();
            self.passive_select(self.workspace.id().map(String::from), window, cx);
        }
        self.tab_ui.today_selection = None;
        self.view = "recent".into();
        self.view_switch_seq = self.view_switch_seq.wrapping_add(1);
        self.search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    pub(super) fn open_from_list(
        &mut self,
        id: String,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.last_created_id = None;
        if self.active_note.as_ref().map(|note| &note.id) != Some(&id) {
            if keep && !self.is_trash_view() {
                self.tab_change(window, cx, |space| space.open(&id, true));
                return;
            }
            self.select_note(Some(id), window, cx);
        } else if !self.is_trash_view() {
            if keep {
                self.workspace.promote();
            }
            self.workspace.record(&id, mynote_core::clock::now_ms());
            cx.notify();
        }
    }

    // Navigation and ordinary typing never produce an operation toast.
    pub(super) fn edit_tabs(
        &mut self,
        w: &mut Window,
        c: &mut Context<Self>,
        message: &str,
        change: impl FnOnce(&mut Workspace),
    ) {
        let before = (
            self.workspace.tabs.clone(),
            self.workspace.active,
            self.workspace.closed.clone(),
        );
        self.tab_change(w, c, change);
        let expected = (self.workspace.tabs.clone(), self.workspace.closed.clone());
        if before.0 == expected.0 && before.2 == expected.1 {
            return;
        }
        self.offer_undo(message, "撤销标签页操作", c, move |a, w, c| {
            if a.workspace.tabs != expected.0
                || a.workspace.closed != expected.1
                || before
                    .0
                    .iter()
                    .filter_map(|t| t.id.as_ref())
                    .any(|id| !a.notes.iter().any(|n| &n.id == id))
            {
                a.undo_changed(c);
                return;
            }
            a.tab_change(w, c, |ws| {
                ws.tabs = before.0;
                ws.active = before.1;
                ws.closed = before.2;
            });
            a.tab_ui.reveal = true;
            a.show_toast("已撤销标签页操作", false, c);
        });
    }

    pub(super) fn tab_change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Workspace),
    ) {
        self.tab_ui.menu = None;
        self.tab_ui.templates = false;
        self.tab_ui.calendar = None;
        self.flush_save_sync(cx);
        if self.saving {
            return;
        }
        self.capture_position(cx);
        let previous_key = self
            .workspace
            .tabs
            .get(self.workspace.active)
            .map(|tab| tab.key.0);
        let previous_index = self.workspace.active;
        let mut next = self.workspace.clone();
        change(&mut next);
        let target = next.id().map(str::to_owned);
        let old_view = self.view.clone();
        let old = std::mem::replace(&mut self.workspace, next);
        if self.is_trash_view() {
            self.view = "all".into();
        }
        if old_view == "trash" || self.active_note.as_ref().map(|note| &note.id) != target.as_ref()
        {
            self.select_note(target.clone(), window, cx);
            if self.active_note.as_ref().map(|note| &note.id) != target.as_ref() {
                self.workspace = old;
                self.view = old_view;
            }
        }
        // Closing a background tab must not scroll a manually browsed strip back.
        self.tab_ui.reveal |= previous_key
            != self
                .workspace
                .tabs
                .get(self.workspace.active)
                .map(|tab| tab.key.0)
            || (previous_index != self.workspace.active
                && self.tab_ui.rail.contains(previous_index));
        cx.notify();
    }

    pub(super) fn activate_tab(
        &mut self,
        index: usize,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if index >= self.workspace.tabs.len() {
            return;
        }
        self.tab_ui.reveal = true;
        if !self.is_trash_view() && index == self.workspace.active {
            self.tab_ui.menu = None;
            if keep {
                self.workspace.promote();
            }
            if let Some(id) = self.active_note.as_ref().map(|n| n.id.clone()) {
                self.ensure_note_visible_in_list(&id, window, cx);
            }
            cx.notify();
            return;
        }
        self.tab_change(window, cx, |space| {
            space.active = index;
            if keep {
                space.promote();
            }
        });
        if let Some(id) = self.active_note.as_ref().map(|n| n.id.clone()) {
            self.ensure_note_visible_in_list(&id, window, cx);
        }
    }

    pub(super) fn navigate(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay != ActiveOverlay::None || !self.workspace.can_navigate(back) {
            return;
        }
        let backend = self.backend.clone();
        self.tab_change(window, cx, |space| {
            let vault = backend.vault.read().unwrap();
            space.navigate(back, |id| {
                vault.get_note(id).is_ok_and(|note| note.id == id)
            });
        });
        if let Some(id) = self.active_note.as_ref().map(|n| n.id.clone()) {
            self.ensure_note_visible_in_list(&id, window, cx);
        }
    }

    pub(super) fn go_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.todos.detail = None;
        self.tab_change(window, cx, Workspace::home);
        if self.active_note.is_none() && !self.saving {
            self.tab_ui.reveal = true;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    pub(super) fn workspace_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        let mods = key.modifiers;
        if !mods.control && !mods.platform && !mods.alt && !key.key.starts_with('f') {
            return false;
        }
        let Some(command) = self
            .config
            .shortcuts
            .workspace
            .iter()
            .position(|spec| super::state::shortcut_matches(event, spec))
        else {
            return false;
        };
        if command == 8 && self.overlay == ActiveOverlay::Palette {
            self.choose_result(true, window, cx);
            return true;
        }
        if self.overlay != ActiveOverlay::None {
            return false;
        }
        let len = self.workspace.tabs.len();
        let active = if command == 1 && self.side_focused(window, cx) {
            self.workspace
                .tabs
                .iter()
                .position(|t| t.side.is_some())
                .unwrap_or(self.workspace.active)
        } else {
            self.workspace.active
        };
        match command {
            0 => self.go_home(window, cx),
            1 if self
                .workspace
                .tabs
                .get(active)
                .is_some_and(|tab| tab.pinned) =>
            {
                self.show_toast("请先取消固定标签页", false, cx)
            }
            1 => self.edit_tabs(window, cx, "已关闭标签页", |space| {
                space.close(active)
            }),
            2 if self.workspace.closed.is_empty() => {
                self.show_toast("没有可恢复的标签页", false, cx)
            }
            2 => {
                self.edit_tabs(window, cx, "已重新打开标签页", Workspace::reopen);
                if self.workspace.tabs.len() > len
                    && let Some(id) = self.active_note.as_ref().map(|n| n.id.clone())
                {
                    self.ensure_note_visible_in_list(&id, window, cx);
                }
            }
            3 | 4 if len > 0 => self.activate_tab(
                (active + if command == 3 { 1 } else { len - 1 }) % len,
                false,
                window,
                cx,
            ),
            5 => self.open_recent(window, cx),
            6 | 7 => self.navigate(command == 6, window, cx),
            9..=17 => self.activate_tab(
                if command == 17 {
                    len.saturating_sub(1)
                } else {
                    command - 9
                },
                false,
                window,
                cx,
            ),
            _ => return false,
        }
        true
    }

    pub(super) fn open_search_result(
        &mut self,
        id: String,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if std::mem::take(&mut self.tab_ui.pick_side) {
            let first = self.tab_ui.pick_first.take();
            self.split_with(&id, first, window, cx);
            return;
        }
        let query = super::finder::terms(&self.palette_input.read(cx).value());
        if self.is_trash_view() {
            self.view = "all".into();
        }
        self.tab_change(window, cx, |space| space.jump(&id, keep));
        if self.active_note.as_ref().map(|n| n.id.as_str()) == Some(id.as_str()) {
            self.ensure_note_visible_in_list(&id, window, cx);
        }
        if query.is_empty() || self.saving || self.is_active_note_locked() {
            return;
        }
        if let Some(note) = self.active_note.as_ref().filter(|note| note.id == id)
            && let Some(range) = super::search::locate(&note.body, &query)
        {
            if self.mode == EditorMode::Preview {
                self.set_editor_mode(EditorMode::Split, window, cx);
            }
            self.body_input.update(cx, |input, cx| {
                input.set_selected_range(range, cx);
                input.focus(window, cx);
            });
        }
    }
}
