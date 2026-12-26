//! Root GPUI view (`MyNoteApp`), keyboard actions, and core state/CRUD orchestration.

mod app_lock;
mod archive;
mod assets;
mod attachments;
mod backup;
mod batch;
mod todos;
#[cfg(windows)]
mod windows_motion;
const SCROLL_GUTTER: f32 = 16.;
mod capture;
mod cascade;
mod context_menu;
pub mod desktop_card;
mod editing;
mod editor;
mod export;
mod finder;
mod folder_names;
mod helpers;
mod history;
mod knowledge;
mod list_sort;
mod markdown_ext;
mod mermaid;
mod modals;
mod motion;
mod note_list;
mod reminders;
mod review;
mod rich_html;
mod search;
mod security;
mod settings;
mod sidebar;
mod slash;
#[cfg(all(test, windows))]
mod smoke;
mod split;
pub mod state;
mod sync_center;
mod tab_view;
mod table;
mod tabs;
mod titlebar;
mod typewriter;
mod undo;
mod updates;
mod wiki;
mod workspace;

pub(crate) use search::StartupCatalog;
pub(crate) use tabs::initial_bounds;

pub(crate) fn default_workspace_json() -> serde_json::Value {
    serde_json::to_value(workspace::Workspace::default()).expect("serialize default workspace")
}

fn show_local_storage(config: &mynote_core::AppConfig) -> bool {
    config.local_path.is_none() && config.username.is_empty()
}

use crate::backend::{
    AppBackend, AuthRateLimiter, CardToMainAction, HotkeySignal, McpInfo, TraySignal,
    apply_window_branding, hide_current_process_window, show_current_process_window,
    toggle_current_process_window,
};
use crate::theme as t;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt, App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle,
    Focusable, InteractiveElement, IntoElement, KeyBinding, KeyDownEvent, ParentElement, Render,
    ScrollHandle, SharedString, Styled, Subscription, Task, Window, actions, deferred, div, px,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use gpui_component::text::TextViewState;
use gpui_component::{h_flex, v_flex};
use helpers::ease_out_cubic;
use mynote_core::{
    ApiLogEntry, AppConfig, CreateNoteInput, FolderInfo, Note, NoteSummary, ShortcutConfig,
    TagInfo, UpdateNoteInput, normalize_shortcut,
};
use state::{
    ActiveOverlay, ContextMenuKind, ContextMenuState, CryptoDialogMode, DeleteTarget, EditorMode,
    FolderDialogMode, FolderDropdownState, OutlineHeading, SettingsTab, ShortcutField,
    TagDialogMode, ToastState, parse_markdown_outline,
};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

actions!(
    mynote,
    [
        TodoFromSelection,
        NewNote,
        OpenPalette,
        OpenQuickCapture,
        OpenDesktopCard,
        CycleEditorMode,
        ToggleFocusMode,
        OpenSettings,
        SaveNow,
        EncryptNote,
        NextNote,
        PrevNote,
    ]
);

/// Binds (or re-binds) all in-app GPUI keybindings from the user's `ShortcutConfig`.
/// Pass `prev` when updating at runtime so old keystrokes are cleanly unbound with `NoAction`
/// without wiping `gpui_component`'s built-in editor keybindings.
pub fn bind_app_shortcuts(prev: Option<&ShortcutConfig>, s: &ShortcutConfig, cx: &mut App) {
    app_lock::set_shortcut(&s.lock_app, cx);
    fn intern(v: &str) -> &'static str {
        static POOL: std::sync::LazyLock<std::sync::Mutex<HashSet<&'static str>>> =
            std::sync::LazyLock::new(Default::default);
        let mut guard = POOL.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&existing) = guard.get(v) {
            existing
        } else {
            let leaked: &'static str = Box::leak(v.to_string().into_boxed_str());
            guard.insert(leaked);
            leaked
        }
    }
    if let Some(old) = prev {
        let old_keys = [
            &old.new_note,
            &old.open_palette,
            &old.quick_capture,
            &old.desktop_card,
            &old.cycle_mode,
            &old.toggle_focus,
            &old.open_settings,
            &old.save_now,
            &old.encrypt_note,
            &old.next_note,
            &old.prev_note,
        ];
        cx.bind_keys(
            old_keys
                .into_iter()
                .filter(|k| !k.is_empty())
                .map(|k| KeyBinding::new(intern(k), gpui::NoAction, Some("MyNote"))),
        );
    }
    fn bind(key: &str, action: impl gpui::Action) -> Option<KeyBinding> {
        (!key.is_empty()).then(|| KeyBinding::new(intern(key), action, Some("MyNote")))
    }
    cx.bind_keys(
        [
            bind(&s.new_note, NewNote),
            bind(&s.open_palette, OpenPalette),
            bind(&s.quick_capture, OpenQuickCapture),
            bind(&s.desktop_card, OpenDesktopCard),
            bind(&s.cycle_mode, CycleEditorMode),
            bind(&s.toggle_focus, ToggleFocusMode),
            bind(&s.open_settings, OpenSettings),
            bind(&s.save_now, SaveNow),
            bind(&s.encrypt_note, EncryptNote),
            bind(&s.next_note, NextNote),
            bind(&s.prev_note, PrevNote),
        ]
        .into_iter()
        .flatten(),
    );
}

pub struct MyNoteApp {
    pub(super) backend: Arc<AppBackend>,
    focus_handle: FocusHandle,
    overlay_focus: FocusHandle,
    backup: backup::Panel,
    guard: security::Guard,
    app_lock: app_lock::AppLock,

    // Cached vault state
    pub(super) config: AppConfig,
    pub(super) notes: Vec<NoteSummary>,
    pub(super) trash_notes: Vec<NoteSummary>,
    pub(super) folders: Vec<FolderInfo>,
    folder_names: folder_names::FolderNames,
    pub(super) tags: Vec<TagInfo>,
    pub(super) api_log: Vec<ApiLogEntry>,
    pub(super) mcp_info: McpInfo,
    pub(super) active_note: Option<Note>,
    pub(super) active_note_base: Option<Note>,
    pub(super) pending_editor_sync: bool,

    // UI state
    pub(super) view: String, // "all" | "pinned" | "api" | "f:<path>" | "t:<tag>"
    pub(super) mode: EditorMode,
    pub(super) prev_mode: EditorMode,
    pub(super) focus_mode: bool,
    pub(super) focus_collapsing: bool,
    pub(super) overlay: ActiveOverlay,
    pub(super) closing_overlay: Option<ActiveOverlay>,
    pub(super) recording_shortcut: Option<ShortcutField>,
    folder_tree: sidebar::FolderTree,
    workspace: workspace::Workspace,
    tab_ui: tabs::TabUi,
    side_editor: Option<split::Editor>,
    search: search::Index,
    todos: todos::TodoUi,
    list_focus: FocusHandle,
    batch_busy: bool,
    archive: archive::Transition,
    undo: Option<undo::Pending>,
    catalog_started: std::time::Instant,
    pending_refresh: bool,
    open_request: u64,
    session: Arc<()>,
    catalog_job: Option<Task<()>>,
    refresh_job: Option<Task<()>>,
    catalog_edits: HashSet<String>,
    save_failed: bool,
    history: Option<history::History>,
    review: Option<review::Review>,
    table: Option<table::Table>,
    assets: assets::Browser,
    batch: batch::Selection,
    batch_input: Entity<InputState>,
    cascade: cascade::Cascade,
    pub(super) context_menu: Option<ContextMenuState>,
    pub(super) closing_context_menu: Option<ContextMenuState>,
    pub(super) context_menu_seq: usize,
    pub(super) folder_dropdown: Option<FolderDropdownState>,
    pub(super) closing_folder_dropdown: Option<FolderDropdownState>,
    pub(super) folder_dropdown_seq: usize,
    pub(super) show_token: bool,
    pub(super) saving: bool,
    pub(super) toast: Option<ToastState>,
    pub(super) toast_exiting: bool,
    pub(super) overlay_seq: usize,
    pub(super) note_switch_seq: usize,
    pub(super) prev_selected_idx: Option<usize>,
    pub(super) curr_selected_idx: Option<usize>,
    pub(super) switch_dir: f32, // 1.0 = down, -1.0 = up
    pub(super) view_switch_seq: usize,
    pub(super) mode_switch_seq: usize,
    pub(super) settings_tab_seq: usize,
    workspace_window: gpui::AnyWindowHandle,
    settings_window: Option<settings::SettingsWindow>,
    pub(super) focus_anim_seq: usize,
    pub(super) pin_anim_seq: usize,
    pub(super) last_added_tag: Option<String>,
    pub(super) toast_seq: usize,
    pub(super) workspace_reveal_seq: usize,
    pub(super) last_created_id: Option<String>,
    pub(super) modal_focus_pending: bool,
    suppress_editor_events: bool,

    // Cached Markdown preview (LRU), outline/stats cache, lazy Textarea sync & unified smooth caret overlays
    pub(super) preview_state: Entity<TextViewState>,
    preview_cache: Vec<(u64, Entity<TextViewState>)>,
    stats_cache: HashMap<u64, (usize, usize, Vec<OutlineHeading>)>,
    body_input_synced_hash: u64,
    note_list_follow: note_list::ListFollow,
    sort_cache: std::cell::RefCell<list_sort::OrderCache>,
    export_anchors: [ScrollHandle; 2],
    pub(super) preview_scroll: ScrollHandle,
    pub(super) outline_scroll: ScrollHandle,
    last_preview_scroll_y: gpui::Pixels,
    last_outline_target: Option<(usize, gpui::Pixels)>,
    outline_jump_lock_until: Option<std::time::Instant>,
    carets: HashMap<gpui::EntityId, Entity<editor::SmoothCaretOverlay>>,
    pub(super) outline_open_preview: bool,
    pub(super) outline_open_split: bool,
    pub(super) active_outline_idx: Option<usize>,
    pub(super) cached_outline: Vec<OutlineHeading>,
    pub(super) cached_words: usize,
    pub(super) cached_lines: usize,
    preview_synced_hash: u64,
    pub(super) search_focused: bool,
    pub(super) search_focus_seq: usize,
    pub(super) save_done_seq: usize,
    save_gen: u64,
    save_inflight: Option<Arc<AtomicBool>>,
    save_pending_rerun: bool,
    dirty_title: bool,
    dirty_body: bool,

    // GPUI input entities
    pub(super) search_input: Entity<InputState>,
    pub(super) title_input: Entity<InputState>,
    pub(super) body_input: Entity<TextareaState>,
    pub(super) tag_input: Entity<InputState>,
    pub(super) palette_input: Entity<InputState>,
    finder: finder::Finder,
    slash: slash::Slash,
    alarms: reminders::Alarms,
    sync_center: sync_center::Center,
    pub(super) link_picker_input: Entity<InputState>,
    capture: capture::State,
    pub(super) folder_input: Entity<InputState>,
    pub(super) tag_modal_input: Entity<InputState>,
    pub(super) unlock_input: Entity<InputState>,
    pub(super) crypto_pass_input: Entity<InputState>,
    pub(super) crypto_confirm_input: Entity<InputState>,
    pub(super) crypto_confirm2_input: Entity<InputState>,
    pub(super) api_port_input: Entity<InputState>,

    // Subscriptions & async tasks
    _subs: Vec<Subscription>,
    save_task: Option<Task<()>>,
    draft: Arc<std::sync::Mutex<editing::Draft>>,
    draft_task: Option<Task<()>>,
    preview_sync_task: Option<Task<()>>,
    toast_task: Option<Task<()>>,
    overlay_close_task: Option<Task<()>>,
    folder_dropdown_close_task: Option<Task<()>>,
    context_menu_close_task: Option<Task<()>>,
    focus_anim_task: Option<Task<()>>,
    _poll_task: Task<()>,
}

impl Focusable for MyNoteApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl MyNoteApp {
    // Rendering the desktop task card also tracks this entity. Closing that
    // card can clear GPUI's current-window mapping. Always target the window
    // captured by spawn_in, including while the main window is hidden.
    fn update_owner<R>(
        weak: &gpui::WeakEntity<Self>,
        cx: &mut gpui::AsyncWindowContext,
        update: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) -> R,
    ) -> anyhow::Result<R> {
        cx.update(|window, app| weak.update(app, |this, cx| update(this, window, cx)))?
    }

    pub fn new(backend: Arc<AppBackend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_catalog(backend, StartupCatalog::default(), window, cx)
    }

    pub(crate) fn with_catalog(
        backend: Arc<AppBackend>,
        startup: StartupCatalog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        #[cfg(windows)]
        let mut motion = windows_motion::Session::init(cx);
        let focus_handle = cx.focus_handle();

        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("筛选当前列表..."));
        let title_input = cx.new(|cx| InputState::new(window, cx).placeholder("无标题"));
        let body_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("开始写作，支持标准 Markdown（表格、任务清单、代码块高亮、引用）")
                .soft_wrap(true)
        });
        let tag_input = cx.new(|cx| InputState::new(window, cx).placeholder("+ 标签"));
        let palette_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索笔记、待办，或输入命令…"));
        let link_picker_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("搜索要关联的笔记标题、路径或标签...")
        });
        let folder_input = cx.new(|cx| InputState::new(window, cx).placeholder("例如：工作/项目A"));
        let tag_modal_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("例如：灵感、会议、待办"));
        let unlock_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("输入密码以解锁笔记...");
            s.set_masked(true, window, cx);
            s
        });
        let crypto_pass_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("输入密码");
            s.set_masked(true, window, cx);
            s
        });
        let crypto_confirm_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("再次确认密码");
            s.set_masked(true, window, cx);
            s
        });
        let crypto_confirm2_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("再次确认新密码");
            s.set_masked(true, window, cx);
            s
        });
        let init_port_str = backend.config.read().unwrap().api_port.to_string();
        let api_port_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("7878");
            s.set_value(init_port_str, window, cx);
            s
        });

        let preview_state = cx.new(|cx| TextViewState::markdown("", cx).hit_testable(true));
        let preview_scroll = ScrollHandle::new();
        let alarms = reminders::Alarms::new(window, cx);
        let mut carets = HashMap::new();
        for entity in [
            &search_input,
            &title_input,
            &tag_input,
            &palette_input,
            &alarms.input,
            &link_picker_input,
            &folder_input,
            &tag_modal_input,
            &unlock_input,
            &crypto_pass_input,
            &crypto_confirm_input,
            &crypto_confirm2_input,
            &api_port_input,
        ] {
            carets.insert(
                entity.entity_id(),
                cx.new(|cx| editor::SmoothCaretOverlay::for_input(entity, t::bg2(), cx)),
            );
        }
        {
            let entity = &body_input;
            carets.insert(
                entity.entity_id(),
                cx.new(|cx| editor::SmoothCaretOverlay::for_textarea(entity, t::bg2(), cx)),
            );
        }

        let mut subs = Vec::new();
        // Input widgets can consume navigation, deletion and editing keys before
        // capture_key_down. Count them as activity in every window.
        let owner = window.window_handle();
        reminders::listen(owner, cx);
        let app = cx.weak_entity();
        subs.push(cx.intercept_keystrokes(move |event, window, cx| {
            app_lock::touch(cx);
            if app_lock::locked(cx)
                || event.input_preference == gpui::InputPreference::CharacterInput
            {
                return;
            }
            let ev = KeyDownEvent {
                keystroke: event.keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            };
            if window.window_handle() != owner {
                if app
                    .update(cx, |a, c| a.settings_key(&ev, window, c))
                    .unwrap_or(false)
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                app_lock::card_key(&ev, window, cx);
                return;
            }
            let _ = app.update(cx, |this, cx| {
                this.guard.activity = std::time::Instant::now();
                if this.guard.locked
                    || this.guard.exclusive()
                    || this.guard.quitting.is_some()
                    || this.backup.blocked()
                {
                    return;
                }
                if this.recording_shortcut.is_some() && this.settings_window.is_none() {
                    this.handle_shortcut_keydown(&ev, cx);
                } else if this.app_lock_key(&ev, window, cx) {
                    return;
                } else if this.todo_enter(&ev, window, cx) {
                    this.submit_todo(window, cx);
                } else if this.finder_key(&ev, cx) || this.slash_key(&ev, window, cx) {
                    // Consume menu navigation before an input, tab or editor handles it.
                } else if state::shortcut_matches(&ev, "escape") {
                    this.dismiss_or_home(window, cx);
                } else if this.tab_list_key(&ev, window, cx) {
                    // Keep list navigation out of the underlying editor.
                } else if this.overlay == ActiveOverlay::None
                    && state::shortcut_matches(&ev, &this.config.shortcuts.cycle_mode)
                {
                    this.cycle_mode(window, cx);
                } else if !this.workspace_key(&ev, window, cx) {
                    return;
                }
                window.prevent_default();
                cx.stop_propagation();
            });
        }));
        let batch_input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索或添加标签"));
        subs.push(cx.subscribe_in(
            &batch_input,
            window,
            |a, input, event: &InputEvent, w, c| {
                if a.tags_open() {
                    match event {
                        InputEvent::Change => {
                            a.cascade.reset_filter();
                            c.notify()
                        }
                        InputEvent::PressEnter { .. } => {
                            let tag = input
                                .read(c)
                                .value()
                                .trim()
                                .trim_start_matches('#')
                                .trim()
                                .to_string();
                            if !tag.is_empty() {
                                a.pick_destination(tag, true, w, c)
                            }
                        }
                        _ => {}
                    }
                }
            },
        ));

        {
            subs.push(cx.observe(&body_input, |_, entity, cx| {
                let input = entity.read(cx);
                let composing = input.is_composing();
                if composing || !input.decorations().is_empty() {
                    entity.update(cx, editor::sync_ime_runs);
                }
            }));
        }

        subs.push(cx.subscribe_in(
            &search_input,
            window,
            |this, _, ev: &InputEvent, _window, cx| match ev {
                InputEvent::Change => {
                    this.prev_selected_idx = None;
                    this.note_list_follow.reset();
                    this.tab_ui.task_scroll.set_offset(Default::default());
                    this.batch = Default::default();
                    cx.notify();
                }
                InputEvent::Focus => {
                    this.search_focused = true;
                    this.search_focus_seq = this.search_focus_seq.wrapping_add(1);
                    cx.notify();
                }
                InputEvent::Blur => {
                    this.search_focused = false;
                    cx.notify();
                }
                _ => {}
            },
        ));

        subs.push(cx.subscribe_in(
            &title_input,
            window,
            |this, _entity, ev: &InputEvent, window, cx| {
                if this.suppress_editor_events {
                    return;
                }
                match ev {
                    InputEvent::Change => {
                        this.on_editor_keystroke(true, false, cx);
                    }
                    InputEvent::PressEnter { .. } => {
                        this.body_input.update(cx, |s, cx| s.focus(window, cx));
                    }
                    InputEvent::Focus | InputEvent::Blur => {}
                }
            },
        ));

        subs.push(cx.subscribe_in(
            &body_input,
            window,
            |this, _entity, ev: &InputEvent, _window, cx| {
                if this.suppress_editor_events {
                    return;
                }
                if matches!(ev, InputEvent::Change) {
                    this.follow_slash(_entity, false, cx);
                    this.on_editor_keystroke(false, true, cx);
                }
            },
        ));

        subs.push(cx.subscribe_in(
            &tag_input,
            window,
            |this, entity, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    let raw = entity
                        .read(cx)
                        .value()
                        .trim()
                        .trim_start_matches('#')
                        .to_string();
                    entity.update(cx, |s, cx| s.set_value("", window, cx));
                    if !raw.is_empty() {
                        this.add_tag_to_active(raw, cx);
                    }
                }
            },
        ));

        subs.push(
            cx.subscribe_in(&alarms.input, window, |this, _, ev: &InputEvent, _, cx| {
                if this.overlay == ActiveOverlay::Reminders
                    && this.alarms.editing()
                    && matches!(ev, InputEvent::PressEnter { .. })
                {
                    this.save_alarm(cx);
                }
            }),
        );
        subs.push(cx.subscribe_in(
            &palette_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.finder.history = false;
                    this.reset_finder(window, cx)
                }
                InputEvent::PressEnter { secondary, .. }
                    if this.overlay == ActiveOverlay::Palette =>
                {
                    this.choose_result(*secondary, window, cx)
                }
                _ => {}
            },
        ));

        subs.push(cx.subscribe_in(
            &link_picker_input,
            window,
            |this, entity, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => {
                    let q = entity.read(cx).value().trim().to_string();
                    if let Some(first) = this.linkable_notes(&q).into_iter().next() {
                        this.close_overlay(cx);
                        this.insert_internal_note_link(&first, window, cx);
                    }
                    cx.notify();
                }
                _ => {}
            },
        ));

        subs.push(cx.subscribe_in(
            &folder_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.confirm_folder_dialog(window, cx);
                }
            },
        ));

        subs.push(cx.subscribe_in(
            &tag_modal_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.confirm_tag_dialog(window, cx);
                }
            },
        ));

        subs.push(cx.subscribe_in(
            &unlock_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.unlock_active_note(window, cx);
                }
            },
        ));

        subs.push(cx.subscribe_in(
            &crypto_pass_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    match &this.overlay {
                        ActiveOverlay::CryptoDialog {
                            mode: CryptoDialogMode::DecryptRemove { .. },
                        } => this.confirm_crypto_dialog(window, cx),
                        ActiveOverlay::CryptoDialog { .. } => {
                            this.crypto_confirm_input
                                .update(cx, |s, cx| s.focus(window, cx));
                        }
                        _ => {}
                    }
                }
            },
        ));

        subs.push(cx.subscribe_in(
            &crypto_confirm_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    match &this.overlay {
                        ActiveOverlay::CryptoDialog {
                            mode: CryptoDialogMode::ChangePassword { .. },
                        } => {
                            this.crypto_confirm2_input
                                .update(cx, |s, cx| s.focus(window, cx));
                        }
                        ActiveOverlay::CryptoDialog { .. } => {
                            this.confirm_crypto_dialog(window, cx);
                        }
                        _ => {}
                    }
                }
            },
        ));

        subs.push(cx.subscribe_in(
            &crypto_confirm2_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.confirm_crypto_dialog(window, cx);
                }
            },
        ));

        subs.push(cx.subscribe_in(
            &api_port_input,
            window,
            |this, _, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.apply_api_port(cx);
                }
            },
        ));

        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            weak.update(cx, |this, cx| {
                if this.guard.locked || app_lock::locked(cx) {
                    this.quit_app(cx);
                } else if !this.backup.blocked() {
                    this.open_overlay(ActiveOverlay::ConfirmClose, cx);
                }
            })
            .is_err()
        });
        let backend_poll = backend.clone();
        let mut vault_rx = backend.events.subscribe();
        let poll_task = cx.spawn_in(window, async move |weak, cx| {
            // Re-apply Win32 taskbar title & icon once HWND is fully initialized
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            apply_window_branding();

            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;

                let mut got_capture = false;
                let mut got_new = false;
                let mut got_palette = false;
                let mut got_desktop_card = false;
                let mut got_toggle = false;
                let mut got_show = false;
                let mut got_quit = false;
                if let Ok(guard) = backend_poll.hotkey_rx.lock()
                    && let Some(ref rx) = *guard
                {
                    while let Ok(sig) = rx.try_recv() {
                        match sig {
                            HotkeySignal::NewNote => got_new = true,
                            HotkeySignal::OpenPalette => got_palette = true,
                            HotkeySignal::QuickCapture => got_capture = true,
                            HotkeySignal::DesktopCard => got_desktop_card = true,
                            HotkeySignal::ToggleWindow => got_toggle = true,
                        }
                    }
                }
                if let Ok(guard) = backend_poll.tray_rx.lock()
                    && let Some(ref rx) = *guard
                {
                    while let Ok(sig) = rx.try_recv() {
                        match sig {
                            TraySignal::ShowWindow => got_show = true,
                            TraySignal::QuickCapture => got_capture = true,
                            TraySignal::DesktopCard => got_desktop_card = true,
                            TraySignal::Quit => got_quit = true,
                        }
                    }
                }

                let mut card_actions = Vec::new();
                if let Ok(guard) = backend_poll.card_action_rx.lock()
                    && let Some(ref rx) = *guard
                {
                    while let Ok(act) = rx.try_recv() {
                        card_actions.push(act);
                    }
                }

                let mut ext_events = Vec::new();
                // One UI refresh per frame even for a large MCP batch. SSE still
                // receives individual events, and all affected cards are refreshed.
                while let Ok(ev) = vault_rx.try_recv() {
                    if matches!(ev.source.as_deref(), Some("mcp" | "api" | "fs")) {
                        ext_events.push(ev);
                    }
                }
                if ext_events.len() > 1 {
                    let last = ext_events.pop().unwrap();
                    ext_events.clear();
                    ext_events.push(mynote_core::VaultEvent {
                        note_id: None,
                        ..last
                    });
                }

                {
                    let ok = Self::update_owner(&weak, cx, |this, window, cx| {
                        #[cfg(windows)]
                        motion.refresh(cx);
                        this.poll_updates(cx);
                        this.poll_backup(window, cx);
                        if this.poll_security(window, cx) {
                            return;
                        }
                        if this.guard.quitting.is_some() {
                            return;
                        }
                        let wake = got_show
                            || got_new
                            || got_palette
                            || got_capture
                            || got_desktop_card
                            || got_toggle;
                        if this.guard.locked || this.guard.exclusive() {
                            if wake {
                                show_current_process_window();
                                window.activate_window();
                            }
                            if got_quit && !this.guard.exclusive() {
                                this.quit_app(cx);
                            }
                            return;
                        }
                        // The UI lock leaves this vault live. Keep consuming writes
                        // from external editors, sync and cards, but block UI actions.
                        let locked = app_lock::locked(cx);
                        if this.poll_reminders(locked, cx) && !cfg!(test) {
                            window.play_system_bell();
                        }
                        if locked && wake {
                            show_current_process_window();
                            window.activate_window();
                        }
                        this.drain_pending_refresh(window, cx);
                        if !locked {
                            if this.guard.running.is_none()
                                && let Some(previous) = this.guard.previous_cards.take()
                                && this.flush_desktop_cards(cx)
                            {
                                desktop_card::DesktopCardManager::apply_synced_cards(
                                    this.backend.clone(),
                                    &previous,
                                    cx,
                                );
                            }
                            this.todo_tick(window, cx);
                        }
                        let viewport_changed = if this.view == "tasks" {
                            let scroll = &this.tab_ui.task_scroll;
                            this.tab_ui.task_viewport
                                != (
                                    -f32::from(scroll.offset().y),
                                    f32::from(scroll.bounds().size.height),
                                )
                        } else {
                            this.note_list_follow.viewport_changed()
                        };
                        if viewport_changed {
                            cx.notify();
                        }
                        if !cfg!(test) {
                            this.remember_window(window, cx);
                        }
                        this.checkpoint_workspace(false, cx);
                        if this.backup.blocked() {
                            if got_quit {
                                this.close_backup(true, cx);
                            }
                            return;
                        }
                        if this.mode != EditorMode::Edit
                            && this.is_outline_open()
                            && !this.cached_outline.is_empty()
                            && this.preview_scroll.offset().y != this.last_preview_scroll_y
                        {
                            this.sync_active_outline_from_scroll(cx);
                        }
                        if !wake && !got_quit && card_actions.is_empty() && ext_events.is_empty() {
                            return;
                        }
                        if got_quit {
                            this.quit_app(cx);
                            return;
                        }
                        if wake && !locked {
                            app_lock::touch(cx);
                            this.guard.activity = std::time::Instant::now();
                            if (got_new
                                || got_palette
                                || got_capture
                                || got_desktop_card
                                || got_toggle)
                                && this.recording_shortcut.take().is_some()
                            {
                                this.show_toast("快捷键已被其他操作占用", false, cx);
                            } else if got_desktop_card {
                                desktop_card::DesktopCardManager::summon_from_hotkey(
                                    this.backend.clone(),
                                    cx,
                                );
                            } else if got_new || got_palette || got_capture {
                                if got_new || got_palette {
                                    show_current_process_window();
                                    window.activate_window();
                                }
                                this.open_from_shortcut(got_new, got_palette, window, cx);
                            } else if got_toggle {
                                if toggle_current_process_window() {
                                    window.activate_window();
                                } else if !this.prepare_tray(window, cx) {
                                    show_current_process_window();
                                    window.activate_window();
                                }
                            } else if got_show {
                                show_current_process_window();
                                window.activate_window();
                            }
                        }
                        for act in card_actions {
                            match act {
                                CardToMainAction::VaultMutated {
                                    updated,
                                    immediate_sync,
                                } => {
                                    this.guard.local_change(&this.config, immediate_sync);
                                    let fast_patched = if let Some(note) = updated.as_deref()
                                        && let Some(entry) =
                                            this.notes.iter_mut().find(|n| n.id == note.id)
                                        && !note.encrypted
                                        // A card save queued before encryption cannot restore plaintext.
                                        && !entry.encrypted
                                        && entry.file_path == note.file_path
                                        && entry.folder == note.folder
                                        && entry.tags == note.tags
                                    {
                                        if this.catalog_job.is_some() || this.refresh_job.is_some()
                                        {
                                            this.catalog_edits.insert(note.id.clone());
                                        }
                                        this.search.update(note);
                                        *entry = NoteSummary::from(note);
                                        this.notes.sort_by(|a, b| {
                                            b.pinned
                                                .cmp(&a.pinned)
                                                .then_with(|| b.updated.cmp(&a.updated))
                                        });
                                        if !this.saving
                                            && this.save_inflight.is_none()
                                            && this.active_note.as_ref().is_some_and(|cur| {
                                                cur.id == note.id
                                                    && (cur.title != note.title
                                                        || cur.body != note.body
                                                        || cur.updated != note.updated)
                                            })
                                        {
                                            let unlocked = !note.encrypted
                                                || this.backend.is_note_unlocked(&note.id);
                                            let body_for_ui = if unlocked {
                                                note.body.clone()
                                            } else {
                                                String::new()
                                            };
                                            this.active_note = Some(note.clone());
                                            this.active_note_base = Some(note.clone());
                                            this.suppress_editor_events = true;
                                            this.title_input.update(cx, |s, cx| {
                                                s.set_value(note.title.clone(), window, cx)
                                            });
                                            if this.mode != EditorMode::Preview {
                                                this.body_input.update(cx, |s, cx| {
                                                    s.set_value(body_for_ui.clone(), window, cx)
                                                });
                                                this.body_input_synced_hash = compute_content_hash(
                                                    &note.id,
                                                    if unlocked { &note.body } else { "" },
                                                );
                                            } else {
                                                this.body_input_synced_hash = 0;
                                            }
                                            this.suppress_editor_events = false;
                                            this.dirty_title = false;
                                            this.dirty_body = false;
                                            this.sync_preview_and_stats(false, cx);
                                        }
                                        true
                                    } else {
                                        false
                                    };
                                    if !fast_patched {
                                        this.refresh_vault_async(true, window, cx);
                                    }
                                }
                                CardToMainAction::TodosChanged(path) => {
                                    if this.config.vault_path == path {
                                        this.guard.local_change(&this.config, true);
                                        this.load_todos(cx);
                                    }
                                }
                                CardToMainAction::CardRegistryChanged => {
                                    cx.notify();
                                }
                                CardToMainAction::RemoteCardsChanged(root, previous) => {
                                    if this.config.local_path.is_some()
                                        && this.config.vault_path == root
                                    {
                                        this.guard.previous_cards.get_or_insert(previous);
                                    }
                                }
                                CardToMainAction::WorkspaceChanged(root, change) => {
                                    if this.config.local_path.is_some()
                                        && this.config.vault_path == root
                                    {
                                        let (before, after) = *change;
                                        this.receive_workspace(before, after, cx);
                                    }
                                }
                                CardToMainAction::CardSettingsChanged(path) => {
                                    if this.config.vault_path == path
                                        && this.config.local_path.is_some()
                                    {
                                        this.guard.local_change(&this.config, false);
                                    }
                                }
                            }
                        }
                        let mut need_async_refresh = false;
                        for ev in ext_events {
                            let src = ev.source.as_deref().unwrap_or("");
                            if src == "api" || src == "mcp" || src == "fs" {
                                desktop_card::DesktopCardManager::sync_from_vault_event(&ev, cx);
                                this.guard.local_change(&this.config, true);
                                // Single-file watcher events also send VaultMutated,
                                // which falls back to a scan when a patch is unsafe.
                                need_async_refresh |= src != "fs" || ev.note_id.is_none();
                                if !locked && (src == "api" || src == "mcp") {
                                    let actor = if src == "mcp" { "MCP" } else { "API" };
                                    if ev.kind == "created"
                                        && let Some(title) = ev.title
                                    {
                                        this.show_toast(
                                            format!("{actor} 写入了「{title}」"),
                                            true,
                                            cx,
                                        );
                                    } else if ev.kind == "todos_changed"
                                        && let Some(title) = ev.title
                                    {
                                        this.show_toast(
                                            format!("{actor} 更新了待办「{title}」"),
                                            true,
                                            cx,
                                        );
                                    }
                                }
                            }
                        }
                        if need_async_refresh {
                            this.refresh_vault_async(true, window, cx);
                        }
                        cx.notify();
                    });
                    if ok.is_err() {
                        break;
                    }
                }
            }
        });

        let config = backend.config.read().unwrap().clone();
        let mcp_info = backend.get_mcp_info();
        let api_log = backend.api_log.read().unwrap().clone();

        #[cfg(test)]
        let config_path = backend.card_config_dir.path().join("config.json");
        #[cfg(not(test))]
        let config_path = mynote_core::config_file_path();
        let app_lock = app_lock::AppLock::new(&config, config_path, &backend, cx);
        let mut app = Self {
            todos: Default::default(),
            list_focus: cx.focus_handle(),
            batch_busy: false,
            archive: Default::default(),
            undo: None,
            backend,
            focus_handle,
            overlay_focus: cx.focus_handle(),
            guard: security::Guard::new(&config, window, cx),
            app_lock,
            backup: backup::Panel::new(&config.backup, window, cx, &mut subs),
            config,
            notes: Vec::new(),
            trash_notes: Vec::new(),
            folders: Vec::new(),
            folder_names: Default::default(),
            tags: Vec::new(),
            api_log,
            mcp_info,
            active_note: None,
            active_note_base: None,
            workspace: Default::default(),
            tab_ui: Default::default(),
            side_editor: None,
            search: Default::default(),
            catalog_started: std::time::Instant::now(),
            pending_refresh: false,
            open_request: 0,
            session: Arc::new(()),
            catalog_job: None,
            refresh_job: None,
            catalog_edits: HashSet::new(),
            save_failed: false,
            history: None,
            review: None,
            table: None,
            assets: Default::default(),
            batch: Default::default(),
            batch_input,
            cascade: Default::default(),
            pending_editor_sync: false,
            view: "all".into(),
            mode: EditorMode::Edit,
            prev_mode: EditorMode::Edit,
            focus_mode: false,
            focus_collapsing: false,
            overlay: ActiveOverlay::None,
            closing_overlay: None,
            recording_shortcut: None,
            folder_tree: sidebar::FolderTree::default(),
            context_menu: None,
            closing_context_menu: None,
            context_menu_seq: 0,
            folder_dropdown: None,
            closing_folder_dropdown: None,
            folder_dropdown_seq: 0,
            show_token: false,
            saving: false,
            toast: None,
            toast_exiting: false,
            overlay_seq: 0,
            note_switch_seq: 0,
            prev_selected_idx: None,
            curr_selected_idx: Some(0),
            switch_dir: 1.0,
            view_switch_seq: 0,
            mode_switch_seq: 0,
            settings_tab_seq: 0,
            workspace_window: owner,
            settings_window: None,
            focus_anim_seq: 0,
            pin_anim_seq: 0,
            last_added_tag: None,
            toast_seq: 0,
            workspace_reveal_seq: 1,
            last_created_id: None,
            modal_focus_pending: false,
            suppress_editor_events: false,
            preview_state,
            preview_cache: Vec::new(),
            stats_cache: HashMap::new(),
            body_input_synced_hash: 0,
            preview_scroll,
            note_list_follow: Default::default(),
            sort_cache: Default::default(),
            export_anchors: Default::default(),
            outline_scroll: ScrollHandle::new(),
            last_preview_scroll_y: px(0.),
            last_outline_target: None,
            outline_jump_lock_until: None,
            carets,
            outline_open_preview: true,
            outline_open_split: false,
            active_outline_idx: None,
            cached_outline: Vec::new(),
            cached_words: 0,
            cached_lines: 0,
            preview_synced_hash: 0,
            search_focused: false,
            search_focus_seq: 0,
            save_done_seq: 0,
            save_gen: 0,
            save_inflight: None,
            save_pending_rerun: false,
            dirty_title: false,
            dirty_body: false,
            search_input,
            title_input,
            body_input,
            tag_input,
            palette_input,
            finder: Default::default(),
            slash: Default::default(),
            alarms,
            sync_center: Default::default(),
            link_picker_input,
            capture: Default::default(),
            folder_input,
            tag_modal_input,
            unlock_input,
            crypto_pass_input,
            crypto_confirm_input,
            crypto_confirm2_input,
            api_port_input,
            _subs: subs,
            save_task: None,
            draft: Default::default(),
            draft_task: None,
            preview_sync_task: None,
            toast_task: None,
            overlay_close_task: None,
            folder_dropdown_close_task: None,
            context_menu_close_task: None,
            focus_anim_task: None,
            _poll_task: poll_task,
        };

        app.guard.locked = app.backend.vault.read().unwrap().locked();
        if !app.guard.locked {
            app.start_catalog(startup, window, cx);
            app.load_todos(cx);
        }
        desktop_card::DesktopCardManager::register_main_window(
            window.window_handle(),
            cx.weak_entity(),
            cx,
        );
        if !app.guard.locked {
            desktop_card::DesktopCardManager::defer_restore(app.backend.clone(), cx);
        }
        app
    }

    fn caret_for<T: 'static>(
        &self,
        entity: &Entity<T>,
    ) -> Option<Entity<editor::SmoothCaretOverlay>> {
        self.carets.get(&entity.entity_id()).cloned()
    }

    fn smooth_input<T: 'static>(&self, entity: &Entity<T>, el: impl IntoElement) -> gpui::Div {
        div()
            .relative()
            .w_full()
            .child(el)
            .children(self.caret_for(entity))
    }

    fn start_catalog(
        &mut self,
        startup: StartupCatalog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.catalog_started = std::time::Instant::now();
        self.tab_ui.awaiting_workspace = true;
        let root = self.config.vault_path.clone();
        let Some((_, mut rx)) = startup
            .0
            .filter(|(p, _)| *p == root)
            .or_else(|| StartupCatalog::start(&self.backend).0)
        else {
            self.show_toast("无法启动索引", false, cx);
            return;
        };
        while let Ok(stage) = rx.try_recv() {
            if self.apply_stage(stage, window, cx) {
                return;
            }
        }
        self.catalog_job = Some(cx.spawn_in(window, async move |weak, cx| {
            while let Some(stage) = rx.recv().await {
                if Self::update_owner(&weak, cx, |this, w, c| {
                    if this.guard.locked
                        || this.config.vault_path != root
                        || this.apply_stage(stage, w, c)
                    {
                        this.catalog_job = None;
                        c.notify();
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(true)
                {
                    return;
                }
            }
            let _ = weak.update(cx, |this, c| {
                this.catalog_job = None;
                c.notify()
            });
        }));
    }
    fn apply_stage(
        &mut self,
        stage: search::Stage,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match stage {
            search::Stage::Session(workspace) => {
                self.tab_ui.awaiting_workspace = false;
                match *workspace {
                    Ok(Some(mut ws)) => {
                        self.merge_startup_card(&mut ws.todo);
                        ws.merge_startup(std::mem::take(&mut self.workspace));
                        self.folder_tree.collapsed.clone_from(&ws.collapsed);
                        self.workspace = ws;
                    }
                    Err(_) => {
                        self.tab_ui.blocked = true;
                        self.show_toast("无法读取工作区，已保留原文件", false, cx);
                    }
                    _ => (),
                }
                false
            }
            search::Stage::Failed => {
                self.show_toast("无法刷新索引，请检查笔记库读取权限", false, cx);
                true
            }
            search::Stage::Data(data) => {
                let search::Catalog {
                    mut notes,
                    mut index,
                    folders,
                    trash,
                    tags,
                    complete,
                } = *data;
                self.merge_catalog_edits(&mut notes, &mut index, complete);
                self.notes = notes;
                self.search = index;
                self.finder.invalidate();
                self.todos.stamp = None;
                if complete {
                    self.set_folders(folders);
                    self.trash_notes = trash;
                    self.tags = tags;
                    self.workspace
                        .retain(&self.notes.iter().map(|n| n.id.as_str()).collect());
                }
                if self.active_note.is_none() && !self.is_trash_view() && !self.saving {
                    let initial = self.workspace.id().map(str::to_owned).or_else(|| {
                        (self.workspace.tabs.is_empty() && self.workspace.closed.is_empty())
                            .then(|| {
                                self.notes
                                    .iter()
                                    .find(|n| n.archived_at.is_none())
                                    .map(|n| n.id.clone())
                            })
                            .flatten()
                    });
                    if let Some(id) = initial
                        && self.search.cached(&id).is_some()
                    {
                        self.passive_select(Some(id), w, cx);
                    } else if complete && let Some(id) = self.workspace.id().map(str::to_owned) {
                        self.passive_select(Some(id), w, cx);
                    }
                }
                cx.notify();
                complete
            }
        }
    }
    fn merge_catalog_edits(
        &mut self,
        notes: &mut Vec<NoteSummary>,
        index: &mut search::Index,
        complete: bool,
    ) {
        if self.catalog_edits.is_empty() {
            return;
        }
        notes.retain(|n| !self.catalog_edits.contains(&n.id));
        for n in self
            .notes
            .iter()
            .filter(|n| self.catalog_edits.contains(&n.id))
        {
            index.transfer(&n.id, &mut self.search);
            notes.push(n.clone())
        }
        notes.sort_by_key(|n| std::cmp::Reverse((n.pinned, n.updated)));
        if complete {
            self.catalog_edits.clear()
        }
    }

    /// Refreshes vault notes, folders, trash, search index, and optionally reloads the
    /// active note completely off the UI thread so external file changes and cloud sync
    /// completions never block the UI thread or trigger "Not Responding".
    pub(super) fn refresh_vault_async(
        &mut self,
        reload_active: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.guard.locked {
            return;
        }
        let backend = self.backend.clone();
        let root = self.config.vault_path.clone();
        let scan_root = root.clone();
        if self.catalog_job.is_some() || self.refresh_job.is_some() {
            self.pending_refresh = true;
            return;
        }
        self.pending_refresh = false;
        self.load_todos(cx);
        let active_id = if reload_active && !self.saving && self.save_inflight.is_none() {
            self.active_note.as_ref().map(|n| n.id.clone())
        } else {
            None
        };
        let active_sequence = self.note_switch_seq;
        let check_active_id = active_id.clone();
        let in_trash = self.is_trash_view();

        self.refresh_job = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                        let vault = backend.vault.read().ok()?;
                        if vault.root() != scan_root || vault.locked() {
                            return None;
                        }
                        let mut index = search::Index::default();
                        let mut notes = Vec::<NoteSummary>::new();
                        let folders = vault
                            .visit_catalog(|note| {
                                index.update(note);
                                notes.push(note.into());
                                true
                            })
                            .ok()?;
                        notes.sort_by_key(|n| std::cmp::Reverse((n.pinned, n.updated)));
                        let tags = mynote_core::Vault::count_tags(
                            notes
                                .iter()
                                .filter(|n| n.archived_at.is_none())
                                .flat_map(|n| n.tags.iter().cloned()),
                        );
                        if !vault.secure() {
                            let _ = vault.index_catalog(&notes);
                        }
                        let trash = vault.list_trash().unwrap_or_default();

                        let active_fetch = check_active_id.map(|aid| {
                            let fetched = if in_trash {
                                vault.get_trash_note(&aid)
                            } else {
                                vault.get_note(&aid)
                            };
                            match fetched {
                                Ok(mut fresh) => {
                                    let mut unlock_revoked = false;
                                    if fresh.encrypted {
                                        if let Some(cached) =
                                            backend.cached_decrypted_body(&aid, fresh.updated)
                                        {
                                            fresh.body = cached;
                                        } else if let Some(pwd) = backend.unlocked_password(&aid) {
                                            match vault.decrypt_note_content(&aid, &pwd, in_trash) {
                                                Ok(dec) => fresh = dec,
                                                Err(_) => unlock_revoked = true,
                                            }
                                        }
                                    }
                                    Ok((fresh, unlock_revoked))
                                }
                                Err(e) => Err(e),
                            }
                        });
                        drop(vault);
                        let config = backend.config.read().unwrap().clone();
                        let api_log = backend.api_log.read().unwrap().clone();
                        let mcp_info = backend.get_mcp_info();
                        Some((
                            notes,
                            tags,
                            index,
                            trash,
                            folders,
                            config,
                            api_log,
                            mcp_info,
                            active_fetch,
                        ))
                    }))
                    .ok()
                    .flatten()
                })
                .await;

            let _ = Self::update_owner(&weak, cx, |this, window, cx| {
                this.refresh_job = None;

                if this.guard.locked || this.config.vault_path != root {
                    cx.notify();
                    return;
                }
                let Some((
                    mut notes,
                    tags,
                    mut index,
                    trash,
                    folders,
                    config,
                    api_log,
                    mcp_info,
                    active_fetch,
                )) = result
                else {
                    cx.notify();
                    return;
                };
                let active_changed = active_id
                    .as_ref()
                    .is_some_and(|id| this.catalog_edits.contains(id));
                this.merge_catalog_edits(&mut notes, &mut index, true);
                this.notes = notes;
                // A remote archive changes only metadata. Do not reload the editor
                // or displace its caret when this is the only difference.
                for live in [&mut this.active_note, &mut this.active_note_base]
                    .into_iter()
                    .flatten()
                {
                    if let Some(summary) = this.notes.iter().find(|n| n.id == live.id) {
                        live.archived_at = summary.archived_at;
                    }
                }
                this.search = index;
                this.finder.invalidate();
                this.todos.stamp = None;
                this.trash_notes = trash;
                this.set_folders(folders);
                if let Some(side) = &mut this.side_editor {
                    side.recheck = true;
                }
                if let Some((id, _)) = this.workspace.side()
                    && this.side_pending(id)
                    && !this.notes.iter().any(|n| n.id == id)
                {
                    this.flush_side(cx);
                }
                this.workspace
                    .retain(&this.notes.iter().map(|note| note.id.as_str()).collect());
                this.tags = tags;
                this.config = config;
                this.api_log = api_log;
                this.mcp_info = mcp_info;

                if reload_active
                    && !active_changed
                    && this.note_switch_seq == active_sequence
                    && !this.saving
                    && this.save_inflight.is_none()
                    && in_trash == this.is_trash_view()
                    && let (Some(aid), Some(fetched)) = (active_id, active_fetch)
                    && this.active_note.as_ref().map(|n| n.id.as_str()) == Some(aid.as_str())
                {
                    match fetched {
                        Ok((mut fresh, unlock_revoked)) => {
                            if unlock_revoked {
                                this.backend.remove_unlocked_password(&aid);
                            }
                            let locked = fresh.encrypted && !this.backend.is_note_unlocked(&aid);
                            if locked {
                                fresh.body = String::new();
                            }
                            let changed = this
                                .active_note
                                .as_ref()
                                .map(|cur| {
                                    cur.body != fresh.body
                                        || cur.ignore_tasks != fresh.ignore_tasks
                                        || cur.title != fresh.title
                                        || cur.pinned != fresh.pinned
                                        || cur.updated != fresh.updated
                                        || cur.rel_path != fresh.rel_path
                                        || cur.tags != fresh.tags
                                        || cur.folder != fresh.folder
                                        || cur.encrypted != fresh.encrypted
                                })
                                .unwrap_or(true);
                            if changed && locked {
                                this.discard_protected_views(&aid, cx);
                                this.display_note(Some(fresh), window, cx);
                            } else if changed {
                                if fresh.encrypted {
                                    this.backend.cache_decrypted_body(
                                        &aid,
                                        fresh.updated,
                                        fresh.body.clone(),
                                    );
                                }
                                let body_for_ui = fresh.body.clone();
                                let new_hash = compute_content_hash(&fresh.id, &body_for_ui);
                                this.suppress_editor_events = true;
                                this.title_input.update(cx, |s, cx| {
                                    s.set_value(fresh.title.clone(), window, cx)
                                });
                                if this.mode != EditorMode::Preview {
                                    this.body_input
                                        .update(cx, |s, cx| s.set_value(body_for_ui, window, cx));
                                    this.body_input_synced_hash = new_hash;
                                } else {
                                    this.body_input_synced_hash = 0;
                                }
                                this.suppress_editor_events = false;
                                this.active_note_base = Some(fresh.clone());
                                this.active_note = Some(fresh);
                                this.sync_preview_and_stats(false, cx);
                            }
                        }
                        Err(_) => {
                            this.backend.remove_unlocked_password(&aid);
                            let next = this.filtered_notes(cx).first().map(|n| n.id.clone());
                            this.passive_select(next, window, cx);
                        }
                    }
                } else if reload_active
                    && !this.saving
                    && this.save_inflight.is_none()
                    && this.active_note.is_none()
                    && this.workspace.tabs.is_empty()
                    && !this.is_trash_view()
                    && let Some(first_id) = this
                        .notes
                        .iter()
                        .find(|n| n.archived_at.is_none())
                        .map(|n| n.id.clone())
                {
                    this.passive_select(Some(first_id), window, cx);
                }
                this.drain_pending_refresh(window, cx);
                cx.notify();
            });
        }));
    }

    // Drain invalidations at scan completion as well as on the periodic tick.
    // Multiple writes during one scan need only one follow-up read.
    fn drain_pending_refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_refresh
            && self.catalog_job.is_none()
            && self.refresh_job.is_none()
            && !self.guard.locked
            && !self.guard.exclusive()
            && self.guard.quitting.is_none()
        {
            self.refresh_vault_async(true, window, cx);
        }
    }

    /// Coalesce invalidations without walking the vault on the window thread.
    pub(super) fn refresh_vault_data(&mut self, cx: &mut Context<Self>) {
        self.pending_refresh = true;
        if let Ok(config) = self.backend.config.try_read() {
            self.config = config.clone()
        }
        cx.notify();
    }
    fn update_catalog_note(&mut self, n: &Note) {
        self.track_change("笔记", Some(&n.id));
        if self.catalog_job.is_some() || self.refresh_job.is_some() {
            self.catalog_edits.insert(n.id.clone());
        }
        self.search.update(n);
        let summary = NoteSummary::from(n);
        if let Some(row) = self.notes.iter_mut().find(|r| r.id == n.id) {
            *row = summary
        } else {
            self.notes.push(summary)
        }
        self.notes
            .sort_by_key(|n| std::cmp::Reverse((n.pinned, n.updated)));
    }
    fn write_metadata(
        &mut self,
        id: String,
        input: UpdateNoteInput,
        message: String,
        cx: &mut Context<Self>,
    ) {
        if self.batch_busy {
            self.show_toast("正在保存笔记，请稍后再试", false, cx);
            return;
        }
        let backend = self.backend.clone();
        let root = self.config.vault_path.clone();
        let session = self.session.clone();
        let base = self.search.cached(&id).cloned();
        let pin_only = input.pinned.is_some() && input.tags.is_none() && input.folder.is_none();
        if let Some(pinned) = input.pinned
            && let Some(row) = self.notes.iter_mut().find(|n| n.id == id)
        {
            row.pinned = pinned;
            self.pin_anim_seq = self.pin_anim_seq.wrapping_add(1)
        }
        self.batch_busy = true;
        backend.mark_internal_write();
        cx.spawn(async move |weak, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move {
                    let v = backend.vault.read().ok()?;
                    if v.locked() || v.root() != root {
                        return None;
                    }
                    let original = base.or_else(|| v.get_note(&id).ok())?;
                    if original.id != id {
                        return None;
                    }
                    let updated = v.update_from(&id, input, Some(&original), "user").ok()?;
                    let change = mynote_core::vault::UndoNote::metadata(&original, &updated);
                    Some((updated, change))
                })
                .await;
            let _ = weak.update(cx, |a, c| {
                if !Arc::ptr_eq(&a.session, &session) {
                    return;
                }
                a.batch_busy = false;
                if a.guard.locked {
                    return;
                }
                if let Some((n, change)) = saved {
                    a.guard.local_change(&a.config, true);
                    a.update_catalog_note(&n);
                    desktop_card::DesktopCardManager::sync_note(&n.id, c);
                    if !a.saving
                        && a.save_inflight.is_none()
                        && a.active_note.as_ref().is_some_and(|v| v.id == n.id)
                    {
                        a.apply_active_meta_update(n)
                    }
                    a.offer_note_undo(message, change.into_iter().collect(), c);
                    if pin_only {
                        return;
                    }
                } else {
                    a.show_toast("笔记已变更或写入失败，正在刷新", false, c)
                }
                a.refresh_vault_data(c)
            });
        })
        .detach();
        cx.notify()
    }

    /// Returns folders in hierarchical tree order, sorted by `config.folder_order` among siblings.
    pub(super) fn ordered_folders(&self) -> Vec<FolderInfo> {
        let order = &self.config.folder_order;
        let rank = |path: &str| -> (usize, bool, String) {
            if let Some(pos) = order.iter().position(|p| p == path) {
                (pos, false, path.to_string())
            } else {
                let not_inbox = path.split('/').next() != Some(self.folder_names.root());
                (usize::MAX, not_inbox, path.to_string())
            }
        };

        fn collect_children(
            parent: Option<&str>,
            all: &[FolderInfo],
            rank: &dyn Fn(&str) -> (usize, bool, String),
            out: &mut Vec<FolderInfo>,
        ) {
            let mut kids: Vec<&FolderInfo> = all
                .iter()
                .filter(|f| f.parent.as_deref() == parent)
                .collect();
            kids.sort_by_key(|f| rank(&f.path));
            for k in kids {
                out.push(k.clone());
                collect_children(Some(&k.path), all, rank, out);
            }
        }

        let mut out = Vec::with_capacity(self.folders.len());
        collect_children(None, &self.folders, &rank, &mut out);
        out
    }

    pub(super) fn toggle_folder_collapse(&mut self, path: &str, cx: &mut Context<Self>) {
        self.folder_tree
            .toggle(path, cx.background_executor().now());
        cx.notify();
    }

    fn dismiss_or_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.recording_shortcut.is_some() {
            self.recording_shortcut = None;
            cx.notify();
        } else if self.folder_dropdown.is_some() {
            self.close_folder_dropdown(cx);
        } else if self.context_menu.is_some() {
            if !self.pop_cascade(cx) {
                self.close_context_menu(cx);
            }
        } else if self.overlay != ActiveOverlay::None {
            self.close_overlay(cx);
        } else if self.tab_ui.menu.take().is_some()
            || self.tab_ui.calendar.take().is_some()
            || std::mem::take(&mut self.tab_ui.templates)
            || self.tab_ui.suggestions.take().is_some()
        {
            cx.notify();
        } else if self.tab_ui.knowledge && !self.focus_mode {
            self.toggle_knowledge(cx);
        } else if self.todos.menu.take().is_some() {
            cx.notify();
        } else if self.batch.enabled && self.list_focus.is_focused(window) {
            self.batch = Default::default();
            self.todos.stamp = None;
            cx.notify();
        } else if self.focus_mode {
            self.toggle_focus_mode(false, cx);
        } else {
            self.go_home(window, cx);
        }
    }

    fn cycle_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.split_visible() {
            self.switch_pane_mode(self.side_focused(window, cx), window, cx);
            return;
        }
        let next = match self.mode {
            EditorMode::Edit => EditorMode::Split,
            EditorMode::Split => EditorMode::Preview,
            EditorMode::Preview => EditorMode::Edit,
        };
        self.set_editor_mode(next, window, cx);
    }

    pub(super) fn set_editor_mode(
        &mut self,
        next: EditorMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mode != next {
            self.tab_ui.typing.reset();
            self.capture_position(cx);
            self.pull_editor_draft_into_active(cx);
            self.prev_mode = self.mode;
            self.mode = next;
            self.mode_switch_seq = self.mode_switch_seq.wrapping_add(1);
            if next != EditorMode::Preview {
                self.ensure_body_input_synced(window, cx);
                self.restore_position(cx);
            }
            if next != EditorMode::Edit {
                self.sync_preview_and_stats(true, cx);
            }
            cx.notify();
        }
    }

    fn ensure_body_input_synced(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locked = self.is_active_note_locked();
        let (note_id, body) = match self.active_note.as_ref() {
            Some(n) if !locked => (n.id.as_str(), n.body.as_str()),
            Some(n) => (n.id.as_str(), ""),
            None => ("", ""),
        };
        let h = compute_content_hash(note_id, body);
        if self.body_input_synced_hash == h {
            return;
        }
        let body_owned = body.to_owned();
        self.suppress_editor_events = true;
        self.body_input
            .update(cx, |s, cx| s.set_value(body_owned, window, cx));
        self.suppress_editor_events = false;
        self.body_input_synced_hash = h;
        if let Some(c) = self.caret_for(&self.body_input) {
            c.update(cx, |c, _| c.reset());
        }
    }

    pub(super) fn is_outline_open(&self) -> bool {
        if self.show_knowledge() && self.tab_ui.knowledge {
            return false;
        }
        self.outline_enabled()
    }

    pub(super) fn outline_enabled(&self) -> bool {
        match self.mode {
            EditorMode::Preview => self.outline_open_preview,
            EditorMode::Split => self.outline_open_split,
            EditorMode::Edit => false,
        }
    }

    pub(super) fn toggle_outline(&mut self, cx: &mut Context<Self>) {
        if self.show_knowledge() && self.tab_ui.knowledge {
            self.toggle_knowledge(cx);
            if self.outline_enabled() {
                return;
            }
        }
        let now = cx.background_executor().now();
        self.tab_ui.outline_motion =
            (!cx.reduce_motion()).then(|| (now, self.outline_progress(now)));
        match self.mode {
            EditorMode::Preview => self.outline_open_preview = !self.outline_open_preview,
            EditorMode::Split => self.outline_open_split = !self.outline_open_split,
            EditorMode::Edit => {}
        }
        cx.notify();
    }

    pub(super) fn jump_to_outline_heading(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(heading) = self.cached_outline.get(idx).cloned() else {
            return;
        };
        self.active_outline_idx = Some(idx);
        self.outline_jump_lock_until = Some(std::time::Instant::now() + Duration::from_millis(320));
        self.outline_scroll.scroll_to_item(idx);
        Self::reveal_heading(&self.preview_state, &self.preview_scroll, &heading, cx);
    }

    fn reveal_heading(
        preview: &Entity<TextViewState>,
        scroll: &ScrollHandle,
        heading: &state::OutlineHeading,
        cx: &mut Context<Self>,
    ) {
        // reveal_range can be a no-op when the heading is already partially
        // visible. Align measured headings to the same inset as on_reveal.
        let state = preview.read(cx);
        if let Some(bounds) = state
            .bounds_for_source_offset(
                heading.byte_start,
                gpui_component::text::CaretAffinity::Downstream,
            )
            .or_else(|| {
                state.bounds_for_source_offset(
                    heading.byte_end,
                    gpui_component::text::CaretAffinity::Upstream,
                )
            })
        {
            let mut offset = scroll.offset();
            let top = scroll.bounds().top() + px(28.);
            offset.y = (offset.y + top - bounds.top()).clamp(-scroll.max_offset().y, px(0.));
            scroll.set_offset(offset);
            cx.notify();
            return;
        }
        preview.update(cx, |state, cx| {
            let rendered = state.rendered_text();
            if let Some(range) = rendered.range_for_source(heading.byte_start..heading.byte_end) {
                let _ = state.reveal_range(range.start..range.end, cx);
            }
        });
        cx.notify();
    }

    pub(super) fn schedule_outline_scroll_sync(&mut self, cx: &mut Context<Self>) {
        if self.mode == EditorMode::Edit
            || self.cached_outline.is_empty()
            || !self.is_outline_open()
        {
            return;
        }
        cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.sync_active_outline_from_scroll(cx);
            });
        })
        .detach();
    }

    pub(super) fn sync_active_outline_from_scroll(&mut self, cx: &mut Context<Self>) {
        if self.mode == EditorMode::Edit
            || self.cached_outline.is_empty()
            || !self.is_outline_open()
        {
            return;
        }
        let offset_y = self.preview_scroll.offset().y;
        self.last_preview_scroll_y = offset_y;

        if self
            .outline_jump_lock_until
            .is_some_and(|until| std::time::Instant::now() < until)
        {
            return;
        }
        self.outline_jump_lock_until = None;

        let viewport = self.preview_scroll.bounds();
        let scrolled_down = -offset_y;
        let max_scroll = self.preview_scroll.max_offset().y;

        let next_idx = if scrolled_down <= px(6.) {
            Some(0)
        } else if max_scroll > px(24.) && scrolled_down >= max_scroll - px(8.) {
            Some(self.cached_outline.len() - 1)
        } else {
            let threshold = viewport.top() + px(72.);
            let state = self.preview_state.read(cx);
            let mut active = 0usize;
            let mut any_measured = false;
            for (idx, h) in self.cached_outline.iter().enumerate() {
                let bounds_opt = state
                    .bounds_for_source_offset(
                        h.byte_start,
                        gpui_component::text::CaretAffinity::Downstream,
                    )
                    .or_else(|| {
                        state.bounds_for_source_offset(
                            h.byte_end,
                            gpui_component::text::CaretAffinity::Upstream,
                        )
                    });
                if let Some(b) = bounds_opt {
                    any_measured = true;
                    if b.top() <= threshold {
                        active = idx;
                    } else {
                        break;
                    }
                }
            }
            if any_measured {
                Some(active)
            } else {
                let ratio = if max_scroll > px(1.) {
                    (scrolled_down / max_scroll).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let max_i = self.cached_outline.len().saturating_sub(1);
                Some(((ratio * max_i as f32).round() as usize).min(max_i))
            }
        };

        if next_idx != self.active_outline_idx {
            self.active_outline_idx = next_idx;
            cx.notify();
        }
    }

    // Reveal once per selection, panel opening or viewport resize. A redraw from
    // scrolling the outline itself must not pull the user back to the selection.
    fn follow_outline(&mut self, height: gpui::Pixels) {
        let target = self
            .active_outline_idx
            .filter(|_| self.is_outline_open())
            .map(|idx| (idx, height));
        if target != self.last_outline_target {
            self.last_outline_target = target;
            if let Some((idx, _)) = target {
                self.outline_scroll.scroll_to_item(idx);
            }
        }
    }

    /// Pulls any un-flushed title/body text from GPUI input states into `self.active_note`.
    fn pull_editor_draft_into_active(&mut self, cx: &App) {
        if !self.dirty_title && !self.dirty_body {
            return;
        }
        if let Some(ref mut note) = self.active_note {
            if self.dirty_title {
                note.title = self.title_input.read(cx).value().to_string();
                self.dirty_title = false;
            }
            if self.dirty_body {
                note.body = self.body_input.read(cx).value().to_string();
                self.body_input_synced_hash = compute_content_hash(&note.id, &note.body);
                self.dirty_body = false;
            }
        }
    }

    /// Computes cached word/line counts & Markdown outline, and updates `preview_state`
    /// with an LRU cache of parsed `TextViewState` entities + progressive first-screen loading
    /// for huge uncached notes so switching notes never freezes the UI thread.
    pub(super) fn sync_preview_and_stats(&mut self, force_preview: bool, cx: &mut Context<Self>) {
        let locked = self.is_active_note_locked();
        let (note_id, body) = match self.active_note.as_ref() {
            Some(n) if !locked => (n.id.as_str(), n.body.as_str()),
            _ => ("", ""),
        };

        let h = compute_content_hash(note_id, body);

        if self.tab_ui.wiki.hash != h {
            self.tab_ui.wiki = wiki::Links::new(h, self.active_note.as_ref().filter(|_| !locked));
        }

        if let Some((words, lines, outline)) = self.stats_cache.get(&h) {
            self.cached_words = *words;
            self.cached_lines = *lines;
            self.cached_outline = outline.clone();
        } else {
            let words = body.chars().filter(|c| !c.is_whitespace()).count();
            let lines = if body.is_empty() {
                0
            } else {
                body.lines().count().max(1)
            };
            let outline = parse_markdown_outline(body);
            if self.stats_cache.len() >= 64 {
                self.stats_cache.clear();
            }
            self.stats_cache.insert(h, (words, lines, outline.clone()));
            self.cached_words = words;
            self.cached_lines = lines;
            self.cached_outline = outline;
        }

        if self
            .active_outline_idx
            .is_some_and(|i| i >= self.cached_outline.len())
        {
            self.active_outline_idx = None;
        }
        if self.active_outline_idx.is_none() && !self.cached_outline.is_empty() {
            self.active_outline_idx = Some(0);
        }

        // Drop a protected preview even in edit-only mode.
        if self.mode == EditorMode::Edit && !force_preview && !locked {
            return;
        }
        if h == self.preview_synced_hash && !force_preview {
            return;
        }

        // 1. Reuse the cached TextViewState without parsing Markdown or highlighting again.
        if let Some(pos) = self.preview_cache.iter().position(|(k, _)| *k == h) {
            let (_, cached) = self.preview_cache.remove(pos);
            self.preview_state = cached.clone();
            self.preview_cache.push((h, cached));
            self.preview_synced_hash = h;
            return;
        }

        // Keep one view across the initial draw and the background parse. A fresh
        // large TextViewState starts empty, even when a prefix was already visible.
        let markdown = rich_html::prepare(body);
        let next_state = cx.new(|cx| {
            let first = slice_markdown_preview_prefix(&markdown, 4096).unwrap_or(&markdown);
            let mut state = TextViewState::markdown(first, cx).hit_testable(true);
            if first.len() != markdown.len() {
                state.set_text(&markdown, cx);
            }
            state
        });
        self.preview_state = next_state.clone();
        self.insert_preview_cache(h, next_state);
        self.preview_synced_hash = h;
    }

    fn insert_preview_cache(&mut self, hash: u64, state: Entity<TextViewState>) {
        if let Some(pos) = self.preview_cache.iter().position(|(k, _)| *k == hash) {
            self.preview_cache.remove(pos);
        }
        if self.preview_cache.len() >= 16 {
            self.preview_cache.remove(0);
        }
        self.preview_cache.push((hash, state));
    }

    /// Ultra-lightweight keystroke handler: avoids cloning the entire Rope, re-rendering
    /// the root window, or running synchronous APFS fsync I/O on the UI thread during typing.
    fn on_editor_keystroke(
        &mut self,
        title_changed: bool,
        body_changed: bool,
        cx: &mut Context<Self>,
    ) {
        if self.is_trash_view() || self.is_active_note_locked() || self.active_note.is_none() {
            return;
        }
        self.workspace.promote();
        if body_changed {
            if self.workspace.typewriter {
                self.follow_edit(cx);
            }
            let query = self.link_prefix(cx);
            if query != self.tab_ui.suggestions {
                self.tab_ui.suggestions = query;
                cx.notify();
            }
        }
        self.save_failed = false;
        if title_changed {
            self.dirty_title = true;
        }
        if body_changed {
            self.dirty_body = true;
        }
        self.save_gen = self.save_gen.wrapping_add(1);
        let target_gen = self.save_gen;
        if self.draft_task.is_none() {
            self.draft_task = Some(cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let _ = weak.update(cx, |this, cx| {
                    this.draft_task = None;
                    if !this.saving
                        || this.guard.locked
                        || this.is_active_note_locked()
                        || this.save_inflight.is_some()
                    {
                        return;
                    }
                    this.pull_editor_draft_into_active(cx);
                    let Some(note) = this.active_note.clone() else {
                        return;
                    };
                    let backend = this.backend.clone();
                    let draft = this.draft.clone();
                    let root = this.config.vault_path.clone();
                    cx.background_executor()
                        .spawn(async move {
                            let mut guard = draft.lock().unwrap();
                            let vault = backend.vault.read().unwrap();
                            if vault.root() != root || vault.locked() {
                                return;
                            }
                            let password = backend.unlocked_password(&note.id);
                            if vault.get_note(&note.id).is_ok_and(|disk| {
                                disk.encrypted || disk.title != note.title || disk.body != note.body
                            }) {
                                guard.checkpoint(&vault, &note, password.as_deref());
                            }
                        })
                        .detach();
                });
            }));
        }
        self.guard.local_change(&self.config, false);

        // Only notify the root view ONCE when transitioning from saved -> typing,
        // so rapid typing runs natively inside Textarea with zero root re-renders!
        if !self.saving {
            self.saving = true;
            cx.notify();
        }

        let refresh_links = self.mode == EditorMode::Edit && body_changed && {
            let input = self.body_input.read(cx);
            let end = input.cursor();
            !self.tab_ui.wiki.is_empty()
                || (end >= 2
                    && input.text().is_char_boundary(end - 2)
                    && input.text().slice(end - 2..end).chars().eq([']', ']']))
        };
        if self.mode == EditorMode::Split || refresh_links {
            self.preview_sync_task = Some(cx.spawn(async move |weak, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(420))
                    .await;
                let _ = weak.update(cx, |this, cx| {
                    this.preview_sync_task = None;
                    this.pull_editor_draft_into_active(cx);
                    this.sync_preview_and_stats(false, cx);
                    // Preview state is replaced, so the parent must mount the new entity
                    // even if the heading count stayed the same.
                    cx.notify();
                });
            }));
        } else {
            self.preview_sync_task = None;
        }

        // Debounced (850ms) ASYNC background autosave so macOS APFS F_FULLFSYNC and
        // SecureStore encryption / vault lock contention NEVER freeze the UI thread while typing.
        // The debounce timer is cancellable, while the actual disk-write continuation is detached
        // so typing mid-save can NEVER cancel `active_note.updated` advancement or cause false conflicts.
        self.save_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(850))
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.save_gen == target_gen {
                    this.save_task = None;
                    this.start_async_save(cx);
                }
            });
        }));
    }

    fn start_async_save(&mut self, cx: &mut Context<Self>) {
        if !self.saving || self.is_trash_view() || self.is_active_note_locked() {
            return;
        }
        if self.save_inflight.is_some() {
            self.save_pending_rerun = true;
            return;
        }
        self.pull_editor_draft_into_active(cx);
        let Some(note) = self.active_note.clone() else {
            return;
        };
        let pwd = self.backend.unlocked_password(&note.id);
        if note.encrypted && pwd.is_none() {
            return;
        }
        let base_opt = self.active_note_base.clone();
        let backend = self.backend.clone();
        let target_gen = self.save_gen;
        let note_id = note.id.clone();

        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        let draft = self.draft.clone();
        self.save_inflight = Some(cancelled.clone());
        self.save_pending_rerun = false;

        // Detached so subsequent keystrokes NEVER drop this task before `active_note.updated`
        // and `active_note_base` are updated on completion.
        cx.spawn(async move |weak, cx| {
            let bg_res = cx
                .background_executor()
                .spawn(async move {
                    let mut guard = draft.lock().unwrap();
                    if worker_cancelled.load(Ordering::Acquire) {
                        return (Err(anyhow::anyhow!("保存已由前台接管")), false, false, pwd);
                    }
                    let vault = backend.vault.read().unwrap();
                    if vault.locked() {
                        return (Err(anyhow::anyhow!("笔记库已锁定")), false, false, pwd);
                    }
                    backend.mark_internal_write();
                    let (res, merged_in_place, created_conflict, _) =
                        guard.save(&vault, &note, base_opt.as_ref(), pwd.as_deref());
                    drop(vault);
                    backend.mark_internal_write();
                    (res, merged_in_place, created_conflict, pwd)
                })
                .await;

            let _ = weak.update(cx, |this, cx| {
                if cancelled.load(Ordering::Acquire) {
                    return;
                }
                this.save_inflight = None;
                let (res, merged_in_place, created_conflict, pwd) = bg_res;
                let still_same_note = this.active_note.as_ref().is_some_and(|n| n.id == note_id);
                let still_latest = this.save_gen == target_gen && !this.save_pending_rerun;

                match res {
                    Ok(updated) => {
                        if created_conflict {
                            if let Some(pass) = pwd {
                                this.backend.set_unlocked_password(updated.id.clone(), pass);
                            }
                            if still_same_note && still_latest {
                                this.workspace.open(&updated.id, true);
                                this.pending_editor_sync = true;
                            }
                            this.show_toast("文件已更改，当前编辑已另存为冲突副本", false, cx);
                        } else if merged_in_place {
                            if still_same_note && still_latest {
                                this.pending_editor_sync = true;
                            }
                            this.show_toast("已自动合并远端更改", false, cx);
                        }
                        if still_same_note {
                            if still_latest || (!merged_in_place && !created_conflict) {
                                this.active_note_base = Some(updated.clone());
                            }
                            if still_latest {
                                this.active_note = Some(updated.clone());
                                this.saving = false;
                                this.save_failed = false;
                                this.save_task = None;
                                this.save_done_seq = this.save_done_seq.wrapping_add(1);
                                this.sync_preview_and_stats(false, cx);
                            } else if let Some(ref mut cur) = this.active_note {
                                // User continued typing while background save ran: advance disk metadata
                                // cleanly so the next save starts from this exact revision with zero conflict.
                                cur.updated = updated.updated;
                                cur.rel_path = updated.rel_path.clone();
                                cur.file_path = updated.file_path.clone();
                            }
                        }

                        if still_latest {
                            this.track_change("笔记", Some(&updated.id));
                            this.guard.local_change(&this.config, true);
                        }
                        if !created_conflict {
                            this.follow_saved_tasks(&updated, cx);
                        }
                        if created_conflict {
                            this.refresh_vault_data(cx);
                        } else if let Some(entry) =
                            this.notes.iter_mut().find(|n| n.id == updated.id)
                        {
                            if this.catalog_job.is_some() || this.refresh_job.is_some() {
                                this.catalog_edits.insert(updated.id.clone());
                            }
                            this.search.update(&updated);
                            *entry = NoteSummary::from(&updated);
                            this.notes.sort_by(|a, b| {
                                b.pinned
                                    .cmp(&a.pinned)
                                    .then_with(|| b.updated.cmp(&a.updated))
                            });
                        } else {
                            this.refresh_vault_data(cx);
                        }
                        if updated.encrypted && this.backend.is_note_unlocked(&updated.id) {
                            this.backend.cache_decrypted_body(
                                &updated.id,
                                updated.updated,
                                updated.body.clone(),
                            );
                        }
                        desktop_card::DesktopCardManager::sync_note(&updated.id, cx);

                        cx.notify();
                    }
                    Err(_) => {
                        if still_latest {
                            this.saving = true;
                            this.save_failed = true;
                            this.show_toast("保存失败，请检查笔记库写入权限", false, cx);
                            cx.notify();
                        }
                    }
                }
                if this.save_pending_rerun && this.saving {
                    this.save_pending_rerun = false;
                    this.start_async_save(cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn toggle_focus_mode(&mut self, show_hint: bool, cx: &mut Context<Self>) {
        self.focus_anim_task = None;
        self.focus_anim_seq = self.focus_anim_seq.wrapping_add(1);
        if !self.focus_mode {
            // Enter focus mode: animate panels collapsing smoothly to 0px
            self.focus_mode = true;
            self.focus_collapsing = !cx.reduce_motion();
            if show_hint {
                let sc = mynote_core::format_shortcut_display(&self.config.shortcuts.toggle_focus);
                let hint = if sc.is_empty() {
                    "专注模式，按 Esc 退出".to_string()
                } else {
                    format!("专注模式，按 Esc 或 {sc} 退出")
                };
                self.show_toast(hint, false, cx);
            }
            if !self.focus_collapsing {
                cx.notify();
                return;
            }
            self.focus_anim_task = Some(cx.spawn(async move |weak, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(240))
                    .await;
                let _ = weak.update(cx, |this, cx| {
                    this.focus_collapsing = false;
                    this.focus_anim_task = None;
                    cx.notify();
                });
            }));
        } else {
            // Exit focus mode: mount panels immediately and animate expanding 0 -> 536px
            self.focus_mode = false;
            self.focus_collapsing = false;
        }
        cx.notify();
    }

    pub(super) fn reorder_folder(
        &mut self,
        dragged_path: &str,
        target_path: &str,
        cx: &mut Context<Self>,
    ) {
        if dragged_path == target_path {
            return;
        }
        // Only reorder siblings under the same parent
        let dragged_parent = self
            .folders
            .iter()
            .find(|f| f.path == dragged_path)
            .and_then(|f| f.parent.clone());
        let target_parent = self
            .folders
            .iter()
            .find(|f| f.path == target_path)
            .and_then(|f| f.parent.clone());
        if dragged_parent != target_parent {
            self.show_toast("仅支持同一层级内的文件夹拖动排序", false, cx);
            return;
        }

        let ordered: Vec<String> = self.ordered_folders().into_iter().map(|f| f.path).collect();
        let mut next: Vec<String> = ordered.into_iter().filter(|p| p != dragged_path).collect();
        if let Some(idx) = next.iter().position(|p| p == target_path) {
            next.insert(idx, dragged_path.to_string());
        } else {
            next.push(dragged_path.to_string());
        }

        let before = self.config.folder_order.clone();
        self.save_folder_order(next, cx);
        let expected = self.config.folder_order.clone();
        if expected != before {
            self.offer_undo(
                "已调整文件夹顺序",
                "撤销排序",
                cx,
                move |a, _, c| {
                    if a.config.folder_order != expected {
                        a.undo_changed(c);
                        return;
                    }
                    a.save_folder_order(before, c);
                    if a.config.folder_order != expected {
                        a.show_toast("已恢复文件夹顺序", false, c);
                    }
                },
            );
        }
    }

    fn save_folder_order(&mut self, next: Vec<String>, cx: &mut Context<Self>) {
        if next == self.config.folder_order {
            return;
        }
        match self.backend.set_folder_order(&self.config.vault_path, next) {
            Ok(cfg) => {
                self.config.folder_order = cfg.folder_order;
                self.track_change("文件夹排序", None);
                self.guard.local_change(&self.config, true);
                cx.notify();
            }
            Err(error) => self.show_toast(format!("保存文件夹顺序失败：{error}"), false, cx),
        }
    }

    pub(super) fn is_trash_view(&self) -> bool {
        self.view == "trash"
    }

    pub(super) fn filtered_notes(&self, cx: &App) -> Vec<&NoteSummary> {
        let mut rows = self.matching_notes(cx);
        let sort = self.list_sort();
        if self.view == "archive" && sort == list_sort::ListSort::Default {
            rows.sort_by_key(|n| std::cmp::Reverse(n.archived_at));
        }
        if sort == list_sort::ListSort::Default || rows.len() < 2 {
            return rows;
        }
        self.sort_cache.borrow_mut().ordered(rows, sort)
    }

    fn matching_notes(&self, cx: &App) -> Vec<&NoteSummary> {
        // Sidebar selection runs before the first draw clears the shared task filter.
        let q = if self.todos.active {
            String::new()
        } else {
            self.search_input.read(cx).value().trim().to_lowercase()
        };
        let v = self.view.as_str();
        if v == "recent" {
            return self.recent_notes(&q);
        }
        if v == "trash" {
            return self
                .trash_notes
                .iter()
                .filter(|n| {
                    q.is_empty()
                        || format!(
                            "{}\n{}\n{}",
                            n.title,
                            n.snippet,
                            self.folder_names.label(&n.folder)
                        )
                        .to_lowercase()
                        .contains(&q)
                })
                .collect();
        }
        let folder_filter = v.strip_prefix("f:").map(|f| (f, format!("{f}/")));
        let tag_filter = v.strip_prefix("t:");
        self.notes
            .iter()
            .filter(|n| {
                if n.archived_at.is_some() != (v == "archive") {
                    return false;
                }
                if v == "pinned" && !n.pinned {
                    return false;
                }
                if v == "api" && n.source != "api" && n.source != "mcp" {
                    return false;
                }
                if let Some((f, ref prefix)) = folder_filter
                    && n.folder != f
                    && !n.folder.starts_with(prefix)
                {
                    return false;
                }
                if let Some(tag) = tag_filter
                    && !n.tags.iter().any(|x| x.eq_ignore_ascii_case(tag))
                {
                    return false;
                }
                self.search_note(n, &q)
            })
            .collect()
    }

    pub(super) fn view_title(&self) -> String {
        match self.view.as_str() {
            "all" => "全部笔记".into(),
            "recent" => "最近访问".into(),
            "tasks" => "待办事项".into(),
            "pinned" => "置顶笔记".into(),
            "api" => "来自 AI / API".into(),
            "archive" => "已归档".into(),
            "trash" => "回收站".into(),
            v if v.starts_with("f:") => self.folder_names.label(&v[2..]),
            v if v.starts_with("t:") => format!("#{}", &v[2..]),
            _ => "全部笔记".into(),
        }
    }

    pub(super) fn is_active_note_locked(&self) -> bool {
        self.active_note
            .as_ref()
            .map(|n| n.encrypted && !self.backend.is_note_unlocked(&n.id))
            .unwrap_or(false)
    }

    pub(super) fn toggle_note_desktop_card(&mut self, note_id: String, cx: &mut Context<Self>) {
        if self.active_note.as_ref().map(|n| n.id.as_str()) == Some(note_id.as_str()) {
            self.flush_save_sync(cx);
        }
        if self.saving || !self.flush_desktop_cards(cx) {
            return;
        }
        let opened = desktop_card::DesktopCardManager::toggle_note(
            self.backend.clone(),
            note_id.clone(),
            cx,
        );
        self.offer_undo(
            if opened {
                "笔记已钉到桌面"
            } else {
                "已从桌面移除卡片"
            },
            if opened {
                "撤销钉到桌面"
            } else {
                "撤销移除"
            },
            cx,
            move |a, _, c| {
                if a.backend.is_note_on_desktop(&note_id) != opened
                    || !a.notes.iter().any(|n| n.id == note_id)
                {
                    a.undo_changed(c);
                    return;
                }
                desktop_card::DesktopCardManager::toggle_note(
                    a.backend.clone(),
                    note_id.clone(),
                    c,
                );
                a.show_toast("已撤销桌面卡片操作", false, c);
            },
        );
        cx.notify();
    }

    pub(super) fn open_note_desktop_card(&mut self, note_id: String, cx: &mut Context<Self>) {
        if self.active_note.as_ref().map(|n| n.id.as_str()) == Some(note_id.as_str()) {
            self.flush_save_sync(cx);
        }
        if self.saving {
            return;
        }
        desktop_card::DesktopCardManager::open_note_and_focus(self.backend.clone(), note_id, cx);
    }

    pub(super) fn open_note_from_card(
        &mut self,
        note_id: String,
        force_reload: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        show_current_process_window();
        #[cfg(target_os = "macos")]
        window.activate_window();
        if app_lock::locked(cx)
            || self.guard.locked
            || self.guard.exclusive()
            || self.backup.blocked()
        {
            cx.notify();
            return;
        }
        if self.is_trash_view() {
            self.view = "all".into();
        }
        let has_in_list = self.notes.iter().any(|n| n.id == note_id);
        if force_reload || !has_in_list {
            self.refresh_vault_data(cx);
        }
        let already_active =
            self.active_note.as_ref().map(|n| n.id.as_str()) == Some(note_id.as_str());
        if !already_active || force_reload {
            self.select_note(Some(note_id), window, cx);
        } else {
            cx.notify();
        }
    }

    /// Ensures the given note is visible in the middle note list and scrolled into the
    /// visible viewport (clearing a mismatched search/folder/tag filter when jumping via
    /// wiki link, relation panel, daily note, search palette, or tab switch).
    pub(super) fn ensure_note_visible_in_list(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_trash_view() || !self.notes.iter().any(|n| n.id == id) {
            return;
        }
        let in_list = self.view != "tasks"
            && self.view != "recent"
            && self.filtered_notes(cx).iter().any(|n| n.id == id);
        if !in_list {
            if !self.search_input.read(cx).value().trim().is_empty() {
                self.search_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
            }
            let still_missing = self.view == "tasks"
                || self.view == "recent"
                || !self.filtered_notes(cx).iter().any(|n| n.id == id);
            if still_missing {
                self.view = if self
                    .notes
                    .iter()
                    .any(|n| n.id == id && n.archived_at.is_some())
                {
                    "archive"
                } else {
                    "all"
                }
                .into();
                self.view_switch_seq = self.view_switch_seq.wrapping_add(1);
                self.prev_selected_idx = None;
                self.note_list_follow.reset();
            }
        }
        self.note_list_follow.reveal(id);
    }

    pub(super) fn select_note(
        &mut self,
        id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_save_sync(cx);
        self.folder_dropdown = None;
        let old_id = self.active_note.as_ref().map(|cur| cur.id.clone());
        let (old_idx, new_idx) = {
            let rows = self.filtered_notes(cx);
            let find = |target: &str| rows.iter().position(|note| note.id == target);
            (
                old_id.as_deref().and_then(find),
                id.as_deref().and_then(find),
            )
        };
        self.prev_selected_idx = old_idx;
        self.curr_selected_idx = new_idx;
        self.switch_dir = match (old_idx, new_idx) {
            (Some(o), Some(n)) if n < o => -1.0,
            _ => 1.0,
        };

        let in_trash = self.is_trash_view();
        if self.saving {
            return;
        }
        self.capture_position(cx);
        self.open_request = self.open_request.wrapping_add(1);
        if !in_trash
            && !self.config.secure
            && self.catalog_job.is_some()
            && let Some(key) = id.as_ref()
            && self.search.cached(key).is_none()
            && self.notes.iter().any(|n| n.id == *key && !n.encrypted)
        {
            let request = self.open_request;
            let session = self.session.clone();
            let root = self.config.vault_path.clone();
            let backend = self.backend.clone();
            let key = key.clone();
            let passive = self.tab_ui.passive;
            cx.spawn_in(window, async move |weak, cx| {
                let loaded = cx
                    .background_executor()
                    .spawn(async move {
                        let v = backend.vault.read().ok()?;
                        (v.root() == root && !v.locked())
                            .then(|| v.known_note(&key))
                            .flatten()
                    })
                    .await;
                let _ = Self::update_owner(&weak, cx, |a, w, c| {
                    if !Arc::ptr_eq(&a.session, &session)
                        || a.open_request != request
                        || a.guard.locked
                        || a.saving
                        || a.is_trash_view()
                    {
                        return;
                    }
                    if let Some(n) = loaded {
                        // A slow startup read can predate a later protection change.
                        if !a.catalog_edits.contains(&n.id)
                            && !a
                                .notes
                                .iter()
                                .any(|row| row.id == n.id && row.encrypted && !n.encrypted)
                        {
                            a.update_catalog_note(&n);
                        }
                        if passive {
                            a.passive_select(Some(n.id), w, c)
                        } else {
                            a.select_note(Some(n.id), w, c)
                        }
                    } else {
                        a.show_toast("笔记位置已变化，正在刷新", false, c);
                        a.pending_refresh = true
                    }
                });
            })
            .detach();
            return;
        }
        let requested = id.is_some();
        let loaded = id.and_then(|nid| {
            if !in_trash
                && !self.pending_refresh
                && let Some(note) = self.search.cached(&nid)
                && self.notes.iter().any(|n| {
                    n.id == nid
                        && n.updated == note.updated
                        && n.rel_path == note.rel_path
                        && !n.encrypted
                })
            {
                return Some(note.clone());
            }
            let v = self.backend.vault.read().ok()?;
            let mut raw = if in_trash {
                v.get_trash_note(&nid).ok()?
            } else {
                v.get_note(&nid).ok()?
            };
            if raw.id != nid {
                return None;
            }
            if raw.encrypted {
                if let Some(cached_body) = self.backend.cached_decrypted_body(&raw.id, raw.updated)
                {
                    raw.body = cached_body;
                    return Some(raw);
                }
                if let Some(pwd) = self.backend.unlocked_password(&raw.id) {
                    if let Ok(decrypted) = v.decrypt_note_content(&raw.id, &pwd, in_trash) {
                        self.backend.cache_decrypted_body(
                            &decrypted.id,
                            decrypted.updated,
                            decrypted.body.clone(),
                        );
                        return Some(decrypted);
                    }
                    // Stored password no longer matches (file changed externally) -> drop cached password
                    self.backend.remove_unlocked_password(&raw.id);
                }
            }
            Some(raw)
        });
        if requested && loaded.is_none() {
            self.show_toast("无法打开笔记，已保留当前内容", false, cx);
            return;
        }
        self.display_note(loaded, window, cx);
    }

    fn display_note(&mut self, loaded: Option<Note>, window: &mut Window, cx: &mut Context<Self>) {
        let old_id = self.active_note.as_ref().map(|n| n.id.clone());
        let in_trash = self.is_trash_view();
        if !in_trash {
            self.change_split_active(
                old_id.as_deref(),
                loaded.as_ref().map(|n| n.id.as_str()),
                cx,
            );
        }
        self.tab_ui.suggestions = None;
        self.tab_ui.repair = None;
        self.tab_ui.typing.reset();
        if old_id.as_deref() != loaded.as_ref().map(|note| note.id.as_str()) {
            self.tab_ui.today_selection = None;
            self.tab_ui.knowledge_scroll.set_offset(Default::default());
        }
        self.active_note = loaded;
        if !in_trash && self.active_note.is_none() && self.workspace.id().is_some() {
            self.workspace.home();
        }
        if !in_trash && let Some(note) = &self.active_note {
            let changed = old_id.as_ref() != Some(&note.id);
            self.workspace
                .open(&note.id, self.last_created_id.as_ref() == Some(&note.id));
            if !self.tab_ui.passive && changed {
                self.workspace
                    .record(&note.id, mynote_core::clock::now_ms());
            }
            if let Some(position) = self.workspace.positions.get(&note.id) {
                self.mode = position.mode;
                [self.outline_open_preview, self.outline_open_split] = position.outline;
            }
            self.tab_ui.reveal = true;
            self.note_list_follow.reveal(&note.id);
        } else if in_trash && let Some(note) = &self.active_note {
            self.note_list_follow.reveal(&note.id);
        }
        if self.is_active_note_locked()
            && let Some(note) = self.active_note.as_mut()
        {
            note.body = String::new();
        }
        self.active_note_base = self.active_note.clone();
        self.backend
            .set_active_note_dir(self.active_note.as_ref().and_then(|n| {
                std::path::Path::new(&n.file_path)
                    .parent()
                    .map(|p| p.to_path_buf())
            }));
        self.pending_editor_sync = false;
        self.note_switch_seq = self.note_switch_seq.wrapping_add(1);

        let is_locked = self.is_active_note_locked();
        let (note_id_str, title, body) = match &self.active_note {
            Some(n) if is_locked => (n.id.as_str(), n.title.clone(), ""),
            Some(n) => (n.id.as_str(), n.title.clone(), n.body.as_str()),
            None => ("", String::new(), ""),
        };

        self.suppress_editor_events = true;
        self.title_input
            .update(cx, |s, cx| s.set_value(title, window, cx));
        // Lazy-load Textarea: skip constructing a giant Rope + soft-wrap layout while in Preview-only mode!
        if self.mode != EditorMode::Preview || is_locked {
            let body_hash = compute_content_hash(note_id_str, body);
            self.body_input
                .update(cx, |s, cx| s.set_value(body.to_owned(), window, cx));
            self.body_input_synced_hash = body_hash;
        } else {
            self.body_input_synced_hash = 0;
        }
        self.suppress_editor_events = false;
        self.dirty_title = false;
        self.dirty_body = false;
        self.save_gen = self.save_gen.wrapping_add(1);
        self.preview_sync_task = None;
        self.active_outline_idx = None;
        if let Some(c) = self.caret_for(&self.title_input) {
            c.update(cx, |c, _| c.reset());
        }
        if let Some(c) = self.caret_for(&self.body_input) {
            c.update(cx, |c, _| c.reset());
        }
        self.preview_scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.outline_scroll = ScrollHandle::new();
        self.last_outline_target = None;
        self.last_preview_scroll_y = px(0.);
        self.outline_jump_lock_until = None;
        // Never force Markdown preview parsing in Edit-only mode!
        self.sync_preview_and_stats(false, cx);
        self.restore_position(cx);

        if is_locked {
            self.unlock_input.update(cx, |s, cx| {
                s.set_value("", window, cx);
                s.set_masked(true, window, cx);
                s.focus(window, cx);
            });
        }
        cx.notify();
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.is_trash_view() || self.is_active_note_locked() {
            return;
        }
        self.guard.local_change(&self.config, false);
        self.saving = true;
        cx.notify();
        self.save_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(360))
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.start_async_save(cx);
            });
        }));
    }

    pub(super) fn flush_save_sync(&mut self, cx: &mut Context<Self>) {
        if !self.flush_side(cx) {
            self.saving = true;
            self.save_failed = true;
            return;
        }
        self.draft_task = None;
        if let Some(cancelled) = self.save_inflight.take() {
            cancelled.store(true, Ordering::Release);
        }
        self.save_pending_rerun = false;
        self.save_gen = self.save_gen.wrapping_add(1);
        self.preview_sync_task = None;
        self.pull_editor_draft_into_active(cx);
        if !self.saving {
            return;
        }
        self.save_task = None;
        self.saving = false;
        if self.is_trash_view() || self.is_active_note_locked() {
            self.saving = true;
            self.save_failed = true;
            return;
        }
        if let Some(ref note) = self.active_note {
            let id = note.id.clone();
            let pwd = self.backend.unlocked_password(&id);
            self.backend.mark_internal_write();
            let mut draft_guard = self.draft.lock().unwrap();
            let vault = self.backend.vault.read().unwrap();
            let (res, merged_in_place, created_conflict, same_content) =
                draft_guard.save(&vault, note, self.active_note_base.as_ref(), pwd.as_deref());
            drop(vault);
            drop(draft_guard);
            self.backend.mark_internal_write();
            if let Ok(updated) = res {
                self.save_failed = false;
                if created_conflict {
                    if let Some(pass) = pwd {
                        self.backend.set_unlocked_password(updated.id.clone(), pass);
                    }
                    self.workspace.open(&updated.id, true);
                    self.pending_editor_sync = true;
                    self.show_toast("文件已更改，当前编辑已另存为冲突副本", false, cx);
                } else if merged_in_place {
                    self.pending_editor_sync = true;
                    self.show_toast("已自动合并远端更改", false, cx);
                }
                self.active_note_base = Some(updated.clone());
                self.active_note = Some(updated.clone());
                if !same_content {
                    self.track_change("笔记", Some(&updated.id));
                    self.guard.local_change(&self.config, true);
                }
                self.save_done_seq = self.save_done_seq.wrapping_add(1);
                if !created_conflict {
                    self.follow_saved_tasks(&updated, cx);
                }
                if created_conflict {
                    self.refresh_vault_data(cx);
                } else if let Some(entry) = self.notes.iter_mut().find(|n| n.id == updated.id) {
                    // Fast O(N) in-memory metadata patch — avoids full disk directory walk on every autosave!
                    if self.catalog_job.is_some() || self.refresh_job.is_some() {
                        self.catalog_edits.insert(updated.id.clone());
                    }
                    self.search.update(&updated);
                    *entry = NoteSummary::from(&updated);
                    self.notes.sort_by(|a, b| {
                        b.pinned
                            .cmp(&a.pinned)
                            .then_with(|| b.updated.cmp(&a.updated))
                    });
                } else {
                    self.refresh_vault_data(cx);
                }
                if updated.encrypted && self.backend.is_note_unlocked(&updated.id) {
                    self.backend.cache_decrypted_body(
                        &updated.id,
                        updated.updated,
                        updated.body.clone(),
                    );
                }
                self.sync_preview_and_stats(false, cx);
                desktop_card::DesktopCardManager::sync_note(&updated.id, cx);
            } else {
                self.saving = true;
                self.save_failed = true;
                self.show_toast("保存失败，请检查笔记库写入权限", false, cx);
            }
        }
        cx.notify();
    }

    /// Safely updates `self.active_note` after a metadata-only `vault.update_note` call
    /// (pin, tags, folder move) without clobbering an unlocked encrypted note's plaintext body
    /// with raw ciphertext.
    fn apply_active_meta_update(&mut self, mut updated: Note) {
        if updated.encrypted
            && self.backend.is_note_unlocked(&updated.id)
            && let Some(ref cur) = self.active_note
            && cur.id == updated.id
        {
            updated.body = cur.body.clone();
        }
        self.active_note_base = Some(updated.clone());
        self.active_note = Some(updated);
    }

    pub(super) fn unlock_active_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ref note) = self.active_note else {
            return;
        };
        if !note.encrypted {
            return;
        }
        let note_id = note.id.clone();
        let rate_scope = format!("note:{note_id}");
        if let Err(secs) = self.backend.auth_limiter.check(&rate_scope) {
            self.show_toast(
                AuthRateLimiter::format_lockout_zh("笔记解密", secs),
                false,
                cx,
            );
            return;
        }
        let pwd = self.unlock_input.read(cx).value().to_string();
        if pwd.is_empty() {
            self.show_toast("请输入解锁密码", false, cx);
            return;
        }
        let in_trash = self.is_trash_view();
        let res = self
            .backend
            .vault
            .read()
            .unwrap()
            .decrypt_note_content(&note_id, &pwd, in_trash);
        match res {
            Ok(decrypted) => {
                self.backend.auth_limiter.record_success(&rate_scope);
                self.backend.set_unlocked_password(note_id.clone(), pwd);
                self.backend.cache_decrypted_body(
                    &decrypted.id,
                    decrypted.updated,
                    decrypted.body.clone(),
                );
                self.unlock_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                let body_hash = compute_content_hash(&decrypted.id, &decrypted.body);
                self.suppress_editor_events = true;
                self.title_input
                    .update(cx, |s, cx| s.set_value(decrypted.title.clone(), window, cx));
                if self.mode != EditorMode::Preview {
                    self.body_input
                        .update(cx, |s, cx| s.set_value(decrypted.body.clone(), window, cx));
                    self.body_input_synced_hash = body_hash;
                } else {
                    self.body_input_synced_hash = 0;
                }
                self.suppress_editor_events = false;
                self.active_note_base = Some(decrypted.clone());
                self.active_note = Some(decrypted);
                self.tab_ui.typing.reset();
                self.note_switch_seq = self.note_switch_seq.wrapping_add(1);
                self.sync_preview_and_stats(false, cx);
                desktop_card::DesktopCardManager::sync_note(&note_id, cx);
                self.show_toast("笔记已解锁", false, cx);
                cx.notify();
            }
            Err(_) => {
                let locked_secs = self
                    .backend
                    .auth_limiter
                    .record_decrypt_failure(&rate_scope);
                self.unlock_input.update(cx, |s, cx| {
                    s.set_value("", window, cx);
                    s.focus(window, cx);
                });
                if let Some(secs) = locked_secs {
                    self.show_toast(
                        AuthRateLimiter::format_lockout_zh("笔记解密", secs),
                        false,
                        cx,
                    );
                } else {
                    self.show_toast("密码错误，请重试", false, cx);
                }
            }
        }
    }

    fn clear_protected_preview(&mut self) {
        self.preview_cache.clear();
        self.stats_cache.clear();
        self.preview_synced_hash = 0;
        self.body_input_synced_hash = 0;
    }

    fn discard_protected_views(&mut self, id: &str, cx: &mut Context<Self>) {
        self.clear_protected_side(Some(id));
        self.clear_protected_preview();
        self.hide_note_tasks(id, cx);
        if (self.active_note.as_ref().is_some_and(|n| n.id == id)
            && matches!(self.overlay, ActiveOverlay::History | ActiveOverlay::Table))
            || (self.overlay == ActiveOverlay::Reviews
                && self.review.as_ref().is_some_and(|r| r.references(id)))
        {
            self.close_overlay(cx);
        }
    }

    // The caller has saved the editor and revoked its password. Revoke all
    // visible copies synchronously even when a disk read would fail.
    fn relock_note_views(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.discard_protected_views(id, cx);
        if self
            .active_note
            .as_ref()
            .is_some_and(|n| n.id == id && n.encrypted)
        {
            self.open_request = self.open_request.wrapping_add(1);
            let current = self.active_note.as_mut().map(|n| {
                n.body = String::new();
                n.clone()
            });
            self.display_note(current, window, cx);
        }
        cx.notify();
    }

    fn relock_all_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_protected_side(None);
        self.backend.clear_unlocked_passwords();
        if let Some(id) = self
            .active_note
            .as_ref()
            .filter(|n| n.encrypted)
            .map(|n| n.id.clone())
        {
            self.relock_note_views(&id, window, cx);
        } else {
            self.clear_protected_preview();
        }
    }

    // Publish the committed note before the next paint. This also fences older
    // catalog scans, which could otherwise restore a plaintext summary and index.
    fn apply_note_protection(
        &mut self,
        updated: Note,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.backend.remove_unlocked_password(&updated.id);
        self.update_catalog_note(&updated);
        self.todos.stamp = None;
        if updated.encrypted {
            self.discard_protected_views(&updated.id, cx);
        }
        if self
            .active_note
            .as_ref()
            .is_some_and(|n| n.id == updated.id)
        {
            self.open_request = self.open_request.wrapping_add(1);
            self.capture_position(cx);
            self.display_note(Some(updated), window, cx);
        }
        self.guard.local_change(&self.config, true);
        self.refresh_vault_data(cx);
    }

    pub(super) fn lock_note(&mut self, note_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.side_pending(note_id) && !self.flush_side(cx) {
            return;
        }
        if self.active_note.as_ref().map(|n| n.id.as_str()) == Some(note_id) {
            self.flush_save_sync(cx);
            if self.saving {
                return;
            }
        }
        if !self.flush_desktop_cards(cx) {
            return;
        }
        self.backend.remove_unlocked_password(note_id);
        self.relock_note_views(note_id, window, cx);
        desktop_card::DesktopCardManager::sync_note(note_id, cx);
        self.show_toast("笔记已锁定", false, cx);
    }

    pub(super) fn trigger_encrypt_or_lock_active(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_trash_view() {
            self.show_toast("回收站中的笔记不支持加密操作", false, cx);
            return;
        }
        self.pull_editor_draft_into_active(cx);
        let Some((note_id, title, encrypted)) = self
            .active_note
            .as_ref()
            .map(|n| (n.id.clone(), n.title.clone(), n.encrypted))
        else {
            self.show_toast("请先打开一条笔记", false, cx);
            return;
        };
        if !encrypted {
            self.open_crypto_dialog(CryptoDialogMode::Encrypt { note_id, title }, window, cx);
        } else if self.is_active_note_locked() {
            self.unlock_input.update(cx, |s, cx| s.focus(window, cx));
        } else {
            self.lock_note(&note_id, window, cx);
        }
    }

    pub(super) fn open_crypto_dialog(
        &mut self,
        mode: CryptoDialogMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_save_sync(cx);
        if self.saving || !self.flush_desktop_cards(cx) {
            return;
        }
        self.context_menu = None;
        let (p1, p2, p3) = match &mode {
            CryptoDialogMode::Encrypt { .. } => {
                ("设置加密密码（至少 1 位）", "再次输入以确认密码", "")
            }
            CryptoDialogMode::DecryptRemove { .. } => ("输入当前密码以永久取消加密", "", ""),
            CryptoDialogMode::ChangePassword { .. } => {
                ("输入当前密码", "输入新密码", "再次确认新密码")
            }
        };
        self.crypto_pass_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.set_placeholder(p1, window, cx);
            s.set_masked(true, window, cx);
        });
        self.crypto_confirm_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.set_placeholder(p2, window, cx);
            s.set_masked(true, window, cx);
        });
        self.crypto_confirm2_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.set_placeholder(p3, window, cx);
            s.set_masked(true, window, cx);
        });
        self.open_overlay(ActiveOverlay::CryptoDialog { mode }, cx);
        self.crypto_pass_input
            .update(cx, |s, cx| s.focus(window, cx));
    }

    pub(super) fn confirm_crypto_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = match &self.overlay {
            ActiveOverlay::CryptoDialog { mode } => mode.clone(),
            _ => return,
        };
        if self.batch_busy || self.todos.busy || self.saving || self.save_inflight.is_some() {
            self.show_toast("笔记正在保存，请稍后再试", false, cx);
            return;
        }
        if !self.flush_desktop_cards(cx) {
            return;
        }
        let v1 = self.crypto_pass_input.read(cx).value().to_string();
        let v2 = self.crypto_confirm_input.read(cx).value().to_string();
        let v3 = self.crypto_confirm2_input.read(cx).value().to_string();

        match mode {
            CryptoDialogMode::Encrypt { note_id, .. } => {
                if self.has_task_draft(&note_id) {
                    self.show_toast("请先处理该笔记中未保存的待办输入", false, cx);
                    return;
                }
                if v1.is_empty() {
                    self.show_toast("密码不能为空", false, cx);
                    return;
                }
                if v1 != v2 {
                    self.show_toast("两次输入的密码不一致", false, cx);
                    return;
                }
                self.backend.mark_internal_write();
                let res = self
                    .backend
                    .vault
                    .read()
                    .unwrap()
                    .encrypt_note(&note_id, &v1);
                match res {
                    Ok(updated) => {
                        self.close_overlay(cx);
                        self.apply_note_protection(updated, window, cx);
                        desktop_card::DesktopCardManager::sync_note(&note_id, cx);
                        self.show_toast("笔记已加密并锁定", false, cx);
                    }
                    Err(e) => self.show_toast(format!("加密失败：{}", e), false, cx),
                }
            }
            CryptoDialogMode::DecryptRemove { note_id, .. } => {
                let rate_scope = format!("note:{note_id}");
                if let Err(secs) = self.backend.auth_limiter.check(&rate_scope) {
                    self.show_toast(
                        AuthRateLimiter::format_lockout_zh("笔记解密", secs),
                        false,
                        cx,
                    );
                    return;
                }
                if v1.is_empty() {
                    self.show_toast("请输入当前密码", false, cx);
                    return;
                }
                self.backend.mark_internal_write();
                let res = self
                    .backend
                    .vault
                    .read()
                    .unwrap()
                    .remove_note_encryption(&note_id, &v1);
                match res {
                    Ok(updated) => {
                        self.backend.auth_limiter.record_success(&rate_scope);
                        self.close_overlay(cx);
                        self.apply_note_protection(updated, window, cx);
                        desktop_card::DesktopCardManager::sync_note(&note_id, cx);
                        self.show_toast("已取消该笔记的加密保护", false, cx);
                    }
                    Err(e) => {
                        if let Some(secs) = self
                            .backend
                            .auth_limiter
                            .record_decrypt_failure(&rate_scope)
                        {
                            self.show_toast(
                                AuthRateLimiter::format_lockout_zh("笔记解密", secs),
                                false,
                                cx,
                            );
                        } else {
                            self.show_toast(format!("验证失败：{}", e), false, cx);
                        }
                    }
                }
            }
            CryptoDialogMode::ChangePassword { note_id, .. } => {
                let rate_scope = format!("note:{note_id}");
                if let Err(secs) = self.backend.auth_limiter.check(&rate_scope) {
                    self.show_toast(
                        AuthRateLimiter::format_lockout_zh("密码验证", secs),
                        false,
                        cx,
                    );
                    return;
                }
                if v1.is_empty() || v2.is_empty() {
                    self.show_toast("当前密码和新密码均不能为空", false, cx);
                    return;
                }
                if v2 != v3 {
                    self.show_toast("两次输入的新密码不一致", false, cx);
                    return;
                }
                self.backend.mark_internal_write();
                let res = self
                    .backend
                    .vault
                    .read()
                    .unwrap()
                    .change_note_password(&note_id, &v1, &v2);
                match res {
                    Ok(updated) => {
                        self.backend.auth_limiter.record_success(&rate_scope);
                        self.update_catalog_note(&updated);
                        if self.backend.is_note_unlocked(&note_id) {
                            self.backend.set_unlocked_password(note_id.clone(), v2);
                        }
                        desktop_card::DesktopCardManager::sync_note(&note_id, cx);
                        if self.active_note.as_ref().map(|n| n.id.as_str())
                            == Some(note_id.as_str())
                        {
                            self.apply_active_meta_update(updated);
                        }
                        self.close_overlay(cx);
                        self.guard.local_change(&self.config, true);
                        self.refresh_vault_data(cx);
                        self.show_toast("密码修改成功", false, cx);
                    }
                    Err(e) => {
                        if let Some(secs) = self
                            .backend
                            .auth_limiter
                            .record_decrypt_failure(&rate_scope)
                        {
                            self.show_toast(
                                AuthRateLimiter::format_lockout_zh("密码验证", secs),
                                false,
                                cx,
                            );
                        } else {
                            self.show_toast(format!("修改密码失败：{}", e), false, cx);
                        }
                    }
                }
            }
        }
    }

    pub(super) fn create_new_note(
        &mut self,
        title: Option<String>,
        body: Option<String>,
        folder: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_save_sync(cx);
        if self.saving {
            return;
        }
        self.folder_dropdown = None;
        let target_folder = folder.or_else(|| self.view.strip_prefix("f:").map(str::to_owned));
        self.backend.mark_internal_write();
        let created = self
            .backend
            .vault
            .read()
            .unwrap()
            .create_note(CreateNoteInput {
                title,
                body,
                folder: target_folder,
                ..Default::default()
            });
        if let Ok(note) = created {
            if self.view != "all" && self.view != format!("f:{}", note.folder) {
                self.view = "all".into();
            }
            self.guard.local_change(&self.config, true);
            self.update_catalog_note(&note);
            self.refresh_vault_data(cx);
            if self.mode == EditorMode::Preview {
                self.mode = EditorMode::Edit;
            }
            self.last_created_id = Some(note.id.clone());
            self.select_note(Some(note.id.clone()), window, cx);
            self.workspace.promote();
            self.title_input.update(cx, |s, cx| s.focus(window, cx));
            self.offer_creation(&note, "已新建笔记", cx);
        } else {
            self.show_toast("新建失败，请检查笔记库写入权限", false, cx);
        }
    }

    pub(super) fn request_delete_note(
        &mut self,
        id: String,
        title: String,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        if self
            .notes
            .iter()
            .any(|note| note.id == id && note.encrypted)
        {
            self.show_toast("请先取消笔记加密再删除", false, cx);
            return;
        }
        self.open_overlay(
            ActiveOverlay::ConfirmDelete(DeleteTarget::Note { id, title }),
            cx,
        );
    }

    pub(super) fn request_delete_folder(&mut self, path: String, cx: &mut Context<Self>) {
        self.context_menu = None;
        let prefix = format!("{path}/");
        if self.notes.iter().any(|note| {
            note.encrypted
                && note.archived_at.is_none()
                && (note.folder == path || note.folder.starts_with(&prefix))
        }) {
            self.show_toast("文件夹包含加密笔记，请先取消加密再删除", false, cx);
            return;
        }
        self.open_overlay(ActiveOverlay::ConfirmDelete(DeleteTarget::Folder(path)), cx);
    }

    pub(super) fn request_delete_tag(&mut self, tag: String, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.open_overlay(ActiveOverlay::ConfirmDelete(DeleteTarget::Tag(tag)), cx);
    }

    pub(super) fn request_purge_note(&mut self, id: String, title: String, cx: &mut Context<Self>) {
        self.context_menu = None;
        if self
            .trash_notes
            .iter()
            .any(|note| note.id == id && note.encrypted)
        {
            self.show_toast("请先恢复笔记并取消加密再删除", false, cx);
            return;
        }
        self.open_overlay(
            ActiveOverlay::ConfirmDelete(DeleteTarget::PurgeNote { id, title }),
            cx,
        );
    }

    pub(super) fn request_empty_trash(&mut self, cx: &mut Context<Self>) {
        let count = self.trash_notes.len();
        if count == 0 {
            return;
        }
        self.context_menu = None;
        if self.trash_notes.iter().any(|note| note.encrypted) {
            self.show_toast("请先恢复回收站中的加密笔记并取消加密", false, cx);
            return;
        }
        self.open_overlay(
            ActiveOverlay::ConfirmDelete(DeleteTarget::EmptyTrash(count)),
            cx,
        );
    }

    pub(super) fn restore_trash_note(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_batch(vec![id.to_owned()], batch::Action::Restore, window, cx);
    }

    fn purge_trash_note(
        &mut self,
        id: &str,
        snapshot: &mynote_core::vault::RemovalGuard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.backend.mark_internal_write();
        let res = self
            .backend
            .vault
            .read()
            .unwrap()
            .purge_note_checked(id, Some(snapshot));
        if let Ok(note) = res {
            self.backend.remove_unlocked_password(id);
            desktop_card::DesktopCardManager::sync_note(id, cx);
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
            self.trash_notes.retain(|n| n.id != id);
            let next_trash = self.trash_notes.first().map(|n| n.id.clone());
            self.select_note(next_trash, window, cx);
            self.show_toast(
                format!(
                    "已彻底删除「{}」",
                    if note.title.is_empty() {
                        "无标题"
                    } else {
                        &note.title
                    }
                ),
                false,
                cx,
            );
        } else if let Err(error) = res {
            self.show_toast(format!("彻底删除失败，{error}"), false, cx);
        }
    }

    fn empty_trash(
        &mut self,
        snapshot: &mynote_core::vault::RemovalGuard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trash_ids: Vec<String> = self.trash_notes.iter().map(|n| n.id.clone()).collect();
        self.backend.mark_internal_write();
        let res = self
            .backend
            .vault
            .read()
            .unwrap()
            .empty_trash_checked(Some(snapshot));
        if let Ok(n) = res {
            for tid in trash_ids {
                self.backend.remove_unlocked_password(&tid);
            }
            self.active_note = None;
            self.active_note_base = None;
            self.guard.local_change(&self.config, true);
            self.trash_notes.clear();
            self.refresh_vault_data(cx);
            self.select_note(None, window, cx);
            self.show_toast(format!("已清空回收站（共 {} 篇笔记）", n), false, cx);
        } else if let Err(error) = res {
            self.show_toast(format!("清空回收站失败，{error}"), false, cx);
        }
    }

    pub(super) fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = match &self.overlay {
            ActiveOverlay::ConfirmDelete(t) => t.clone(),
            _ => return,
        };
        self.close_overlay(cx);
        match target {
            DeleteTarget::Note { id, .. } => self.delete_note_by_id(&id, window, cx),
            DeleteTarget::PurgeNote { .. }
            | DeleteTarget::EmptyTrash(_)
            | DeleteTarget::Folder(_) => self.defer_removal(target, window, cx),
            DeleteTarget::Batch(ids) => self.apply_batch(ids, batch::Action::Delete, window, cx),
            DeleteTarget::Tag(tag) => self.delete_tag_global(&tag, window, cx),
        }
        cx.notify();
    }

    fn delete_note_by_id(&mut self, note_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_batch(vec![note_id.to_owned()], batch::Action::Delete, window, cx);
    }

    pub(super) fn delete_active_note(&mut self, cx: &mut Context<Self>) {
        self.pull_editor_draft_into_active(cx);
        let Some(note) = self.active_note.clone() else {
            return;
        };
        if self.is_trash_view() {
            self.request_purge_note(note.id, note.title, cx);
        } else {
            self.request_delete_note(note.id, note.title, cx);
        }
    }

    pub(super) fn toggle_pin(&mut self, cx: &mut Context<Self>) {
        let Some(ref note) = self.active_note else {
            return;
        };
        let id = note.id.clone();
        self.toggle_pin_by_id(&id, cx);
    }

    pub(super) fn toggle_pin_by_id(&mut self, note_id: &str, cx: &mut Context<Self>) {
        if self.active_note.as_ref().map(|n| n.id.as_str()) == Some(note_id) {
            self.flush_save_sync(cx);
            if self.saving {
                return;
            }
        }
        let cur_pinned = self
            .notes
            .iter()
            .find(|n| n.id == note_id)
            .map(|n| n.pinned)
            .unwrap_or(false);
        let next_pin = !cur_pinned;
        self.write_metadata(
            note_id.to_owned(),
            UpdateNoteInput {
                pinned: Some(next_pin),
                ..Default::default()
            },
            if next_pin {
                "已置顶".into()
            } else {
                "已取消置顶".into()
            },
            cx,
        );
    }

    pub(super) fn add_tag_to_active(&mut self, tag: String, cx: &mut Context<Self>) {
        if self.is_trash_view() {
            return;
        }
        self.flush_save_sync(cx);
        if self.saving {
            return;
        }
        let Some(ref note) = self.active_note else {
            return;
        };
        if note.tags.iter().any(|x| x.eq_ignore_ascii_case(&tag)) {
            self.show_toast("该标签已存在", false, cx);
            return;
        }
        let id = note.id.clone();
        let mut tags = note.tags.clone();
        tags.push(tag.clone());
        self.last_added_tag = Some(tag);
        self.write_metadata(
            id,
            UpdateNoteInput {
                tags: Some(tags),
                ..Default::default()
            },
            "已添加标签".into(),
            cx,
        );
    }

    pub(super) fn remove_tag_from_active(&mut self, tag: &str, cx: &mut Context<Self>) {
        if self.is_trash_view() {
            return;
        }
        self.flush_save_sync(cx);
        if self.saving {
            return;
        }
        let Some(ref note) = self.active_note else {
            return;
        };
        let id = note.id.clone();
        let tags: Vec<String> = note
            .tags
            .iter()
            .filter(|t| t.as_str() != tag)
            .cloned()
            .collect();
        self.write_metadata(
            id,
            UpdateNoteInput {
                tags: Some(tags),
                ..Default::default()
            },
            "已移除标签".into(),
            cx,
        );
    }

    pub(super) fn move_active_to_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        if self.is_trash_view() {
            return;
        }
        let Some(ref note) = self.active_note else {
            return;
        };
        if note.folder == folder {
            return;
        }
        let id = note.id.clone();
        self.move_note_to_folder(&id, folder, cx);
    }

    pub(super) fn move_note_to_folder(
        &mut self,
        note_id: &str,
        folder: String,
        cx: &mut Context<Self>,
    ) {
        if self.active_note.as_ref().map(|n| n.id.as_str()) == Some(note_id) {
            self.flush_save_sync(cx);
            if self.saving {
                return;
            }
        }
        self.write_metadata(
            note_id.into(),
            UpdateNoteInput {
                folder: Some(folder.clone()),
                ..Default::default()
            },
            format!("已移动到「{}」", self.folder_names.label(&folder)),
            cx,
        );
    }

    pub(super) fn insert_markdown_snippet(
        &mut self,
        snippet: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_note.is_none() {
            return;
        }
        if self.mode == EditorMode::Preview {
            self.set_editor_mode(EditorMode::Edit, window, cx);
        } else {
            self.ensure_body_input_synced(window, cx);
        }
        self.body_input.update(cx, |s, cx| {
            s.insert(snippet, window, cx);
            s.focus(window, cx);
        });
        self.on_editor_keystroke(false, true, cx);
        cx.notify();
    }

    pub(super) fn open_overlay(&mut self, overlay: ActiveOverlay, cx: &mut Context<Self>) {
        if cfg!(target_os = "macos")
            && let ActiveOverlay::Settings(tab) = overlay
        {
            self.close_overlay(cx);
            self.open_settings_window(tab, cx);
            return;
        }
        self.dismiss_settings_window(cx);
        self.closing_overlay = None;
        self.overlay_close_task = None;
        // Input dialogs focus their own field. Other dialogs start inside the Tab scope.
        self.modal_focus_pending = matches!(
            overlay,
            ActiveOverlay::Settings(_)
                | ActiveOverlay::Reminders
                | ActiveOverlay::SyncCenter
                | ActiveOverlay::History
                | ActiveOverlay::Reviews
                | ActiveOverlay::Table
                | ActiveOverlay::Assets
                | ActiveOverlay::ConfirmDelete(_)
                | ActiveOverlay::ConfirmClose
                | ActiveOverlay::ConfirmBackup
                | ActiveOverlay::BackupExitFailed
        );
        self.overlay = overlay;
        self.overlay_seq = self.overlay_seq.wrapping_add(1);
        cx.notify();
    }

    pub(super) fn close_overlay(&mut self, cx: &mut Context<Self>) {
        if self.overlay == ActiveOverlay::None {
            return;
        }
        self.recording_shortcut = None;
        let prev = std::mem::replace(&mut self.overlay, ActiveOverlay::None);
        self.history = None;
        self.review = None;
        self.table = None;
        self.assets = Default::default();
        self.closing_overlay = (!matches!(
            prev,
            ActiveOverlay::History
                | ActiveOverlay::Reviews
                | ActiveOverlay::Table
                | ActiveOverlay::Assets
        ))
        .then_some(prev);
        self.overlay_seq = self.overlay_seq.wrapping_add(1);
        self.overlay_close_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(motion::EXIT))
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.closing_overlay == Some(ActiveOverlay::Todo)
                    && this.overlay != ActiveOverlay::Todo
                {
                    this.release_todo_form();
                }
                this.closing_overlay = None;
                this.overlay_close_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn close_folder_dropdown(&mut self, cx: &mut Context<Self>) {
        let Some(prev) = self.folder_dropdown.take() else {
            return;
        };
        self.folder_dropdown_seq = self.folder_dropdown_seq.wrapping_add(1);
        self.closing_folder_dropdown = Some(FolderDropdownState {
            position: prev.position,
            seq: self.folder_dropdown_seq,
        });
        self.folder_dropdown_close_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.closing_folder_dropdown = None;
                this.folder_dropdown_close_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn open_context_menu(
        &mut self,
        kind: ContextMenuKind,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.closing_context_menu = None;
        self.context_menu_close_task = None;
        self.cascade = Default::default();
        if matches!(
            kind,
            ContextMenuKind::Note { .. } | ContextMenuKind::Batch | ContextMenuKind::Move
        ) {
            self.cascade.prepare(
                &self.folders,
                &self.config.folder_order,
                self.folder_names.root(),
            );
        }
        self.modal_focus_pending = true;
        self.context_menu_seq = self.context_menu_seq.wrapping_add(1);
        self.context_menu = Some(ContextMenuState {
            kind,
            position,
            seq: self.context_menu_seq,
        });
        cx.notify();
    }

    pub(super) fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        let Some(mut prev) = self.context_menu.take() else {
            return;
        };
        self.context_menu_seq = self.context_menu_seq.wrapping_add(1);
        self.cascade.cancel_hover();
        prev.seq = self.context_menu_seq;
        self.closing_context_menu = Some(prev);
        self.context_menu_close_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(140))
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.closing_context_menu = None;
                this.cascade = Default::default();
                this.context_menu_close_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open_from_shortcut(
        &mut self,
        new_note: bool,
        palette: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !new_note && !palette {
            self.open_quick_capture(window, cx);
        } else if !matches!(self.overlay, ActiveOverlay::None | ActiveOverlay::Palette) {
            self.show_toast("请先完成或关闭当前窗口", false, cx);
        } else if new_note {
            self.close_overlay(cx);
            self.create_new_note(None, None, None, window, cx);
        } else if self.overlay != ActiveOverlay::Palette {
            self.open_palette(window, cx);
        }
    }

    pub(super) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_ui.pick_side = false;
        self.tab_ui.pick_first = None;
        self.palette_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.finder.history = false;
        self.reset_finder(window, cx);
        self.open_overlay(ActiveOverlay::Palette, cx);
        self.palette_input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub(super) fn open_folder_dialog(
        &mut self,
        mode: FolderDialogMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = match &mode {
            FolderDialogMode::Create(_) => String::new(),
            FolderDialogMode::Rename(old) => self.folder_names.label(old),
        };
        self.folder_input
            .update(cx, |s, cx| s.set_value(initial, window, cx));
        self.open_overlay(ActiveOverlay::FolderDialog { mode }, cx);
        self.folder_input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub(super) fn confirm_folder_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let val = self.folder_input.read(cx).value().trim().to_string();
        if val.is_empty() {
            self.show_toast("请输入文件夹名称", false, cx);
            return;
        }
        let mode = match &self.overlay {
            ActiveOverlay::FolderDialog { mode } => mode.clone(),
            _ => return,
        };
        match mode {
            FolderDialogMode::Create(parent) => {
                let resolved = self.folder_names.resolve(&val);
                let full_path =
                    if parent.is_empty() || resolved.starts_with(&format!("{}/", parent)) {
                        resolved
                    } else {
                        format!("{}/{}", parent, val.trim_start_matches(['/', '\\']))
                    };
                self.backend.mark_internal_write();
                let res = self.backend.vault.read().unwrap().create_folder(&full_path);
                match res {
                    Ok(f) => {
                        self.close_overlay(cx);
                        self.view = format!("f:{}", f.path);
                        self.view_switch_seq = self.view_switch_seq.wrapping_add(1);
                        self.guard.local_change(&self.config, true);
                        self.refresh_vault_data(cx);
                        let first = self.filtered_notes(cx).first().map(|n| n.id.clone());
                        self.select_note(first, window, cx);
                        self.offer_undo(
                            format!("已创建文件夹「{}」", self.folder_names.label(&f.path)),
                            "撤销新建",
                            cx,
                            move |a, w, c| {
                                let result =
                                    a.backend.vault.read().unwrap().remove_empty_folder(&f.path);
                                if result.is_err() {
                                    a.show_toast("文件夹已变更或包含内容，未移除", false, c);
                                    return;
                                }
                                a.remap_folder_settings(&f.path, None, c);
                                if a.view == format!("f:{}", f.path) {
                                    a.view = "all".into();
                                }
                                a.guard.local_change(&a.config, true);
                                a.refresh_vault_async(false, w, c);
                                a.show_toast("已撤销新建文件夹", false, c);
                            },
                        );
                    }
                    Err(e) => self.show_toast(format!("创建失败：{}", e), false, cx),
                }
            }
            FolderDialogMode::Rename(old) => {
                self.flush_save_sync(cx);
                if self.saving {
                    return;
                }
                self.backend.mark_internal_write();
                let res = self
                    .backend
                    .vault
                    .read()
                    .unwrap()
                    .rename_folder(&old, &self.folder_names.resolve(&val));
                match res {
                    Ok(new_p) => {
                        self.close_overlay(cx);
                        self.folder_renamed(&old, &new_p, window, cx);
                        self.offer_undo(
                            format!("已重命名为「{}」", self.folder_names.label(&new_p)),
                            "撤销重命名",
                            cx,
                            move |a, w, c| {
                                a.backend.mark_internal_write();
                                let result =
                                    a.backend.vault.read().unwrap().rename_folder(&new_p, &old);
                                if let Ok(restored) = result {
                                    a.folder_renamed(&new_p, &restored, w, c);
                                    a.show_toast("已恢复文件夹名称", false, c);
                                } else {
                                    a.undo_changed(c);
                                }
                            },
                        );
                    }
                    Err(e) => self.show_toast(format!("重命名失败：{}", e), false, cx),
                }
            }
        }
        cx.notify();
    }

    fn folder_renamed(&mut self, old: &str, new: &str, w: &mut Window, c: &mut Context<Self>) {
        self.remap_folder_settings(old, Some(new), c);
        if self.view == format!("f:{old}") {
            self.view = format!("f:{new}");
        } else if let Some(rest) = self.view.strip_prefix(&format!("f:{old}/")) {
            self.view = format!("f:{new}/{rest}");
        }
        self.guard.local_change(&self.config, true);
        self.refresh_vault_data(c);
        let active_id = self.active_note.as_ref().map(|n| n.id.clone());
        self.select_note(active_id, w, c);
    }
    pub(super) fn open_tag_dialog(
        &mut self,
        mode: TagDialogMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = match &mode {
            TagDialogMode::RenameGlobal(old) => old.clone(),
        };
        self.tag_modal_input
            .update(cx, |s, cx| s.set_value(initial, window, cx));
        self.open_overlay(ActiveOverlay::TagDialog { mode }, cx);
        self.tag_modal_input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub(super) fn confirm_tag_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let val = self
            .tag_modal_input
            .read(cx)
            .value()
            .trim()
            .trim_start_matches('#')
            .to_string();
        if val.is_empty() {
            return;
        }
        let mode = match &self.overlay {
            ActiveOverlay::TagDialog { mode } => mode.clone(),
            _ => return,
        };
        match mode {
            TagDialogMode::RenameGlobal(old) => {
                self.flush_save_sync(cx);
                self.backend.mark_internal_write();
                let res = self
                    .backend
                    .vault
                    .read()
                    .unwrap()
                    .rewrite_tag(&old, Some(&val));
                match res {
                    Ok(changes) => {
                        self.close_overlay(cx);
                        if self.view == format!("t:{}", old) {
                            self.view = format!("t:{}", val);
                        }
                        self.guard.local_change(&self.config, true);
                        self.refresh_vault_data(cx);
                        let active_id = self.active_note.as_ref().map(|x| x.id.clone());
                        self.select_note(active_id, window, cx);
                        self.offer_note_undo(
                            format!(
                                "已将 #{} 重命名为 #{}（更新 {} 篇笔记）",
                                old,
                                val,
                                changes.len()
                            ),
                            changes,
                            cx,
                        );
                    }
                    Err(e) => self.show_toast(format!("重命名标签失败：{}", e), false, cx),
                }
            }
        }
        cx.notify();
    }

    fn delete_tag_global(&mut self, tag: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_save_sync(cx);
        self.backend.mark_internal_write();
        let res = self.backend.vault.read().unwrap().rewrite_tag(tag, None);
        if let Ok(changes) = res {
            if self.view == format!("t:{}", tag) {
                self.view = "all".into();
            }
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
            let active_id = self.active_note.as_ref().map(|x| x.id.clone());
            self.select_note(active_id, window, cx);
            self.offer_note_undo(
                format!("已删除标签 #{}（影响 {} 篇笔记）", tag, changes.len()),
                changes,
                cx,
            );
        } else {
            self.show_toast("删除标签失败，请刷新后重试", false, cx);
        }
    }

    fn delete_folder(
        &mut self,
        path: &str,
        snapshot: &mynote_core::vault::RemovalGuard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_save_sync(cx);
        if self.saving || !self.flush_desktop_cards(cx) {
            return;
        }
        self.backend.mark_internal_write();
        let res = self
            .backend
            .vault
            .read()
            .unwrap()
            .delete_folder_checked(path, Some(snapshot));
        if let Err(e) = res {
            self.refresh_vault_async(false, window, cx);
            self.show_toast(format!("删除文件夹失败：{e}"), false, cx);
        } else {
            self.remap_folder_settings(path, None, cx);
            let prefix = format!("{path}/");
            for note in &self.notes {
                if note.archived_at.is_none()
                    && (note.folder == path || note.folder.starts_with(&prefix))
                {
                    self.backend.remove_unlocked_password(&note.id);
                    desktop_card::DesktopCardManager::sync_note(&note.id, cx);
                }
            }
            if self.view == format!("f:{}", path) || self.view.starts_with(&format!("f:{}/", path))
            {
                self.view = "all".into();
            }
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
            let first = self.filtered_notes(cx).first().map(|n| n.id.clone());
            self.select_note(first, window, cx);
            let message = if self.config.secure {
                format!("已删除文件夹「{path}」，未归档笔记已移入应用回收站")
            } else if cfg!(target_os = "macos") {
                format!("已将文件夹「{path}」移入废纸篓")
            } else {
                format!("已将文件夹「{path}」移入系统回收站")
            };
            self.show_toast(message, false, cx);
        }
    }

    pub(super) fn shortcut_value(&self, field: ShortcutField) -> &str {
        let s = &self.config.shortcuts;
        match field {
            ShortcutField::QuickCapture => &s.quick_capture,
            ShortcutField::DesktopCard => &s.desktop_card,
            ShortcutField::ToggleWindow => &s.toggle_window,
            ShortcutField::NewNote => &s.new_note,
            ShortcutField::OpenPalette => &s.open_palette,
            ShortcutField::CycleMode => &s.cycle_mode,
            ShortcutField::ToggleFocus => &s.toggle_focus,
            ShortcutField::OpenSettings => &s.open_settings,
            ShortcutField::SaveNow => &s.save_now,
            ShortcutField::EncryptNote => &s.encrypt_note,
            ShortcutField::LockApp => &s.lock_app,
            ShortcutField::NextNote => &s.next_note,
            ShortcutField::PrevNote => &s.prev_note,
            ShortcutField::Workspace(index) => &s.workspace[index],
        }
    }

    pub(super) fn start_recording_shortcut(
        &mut self,
        field: ShortcutField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.recording_shortcut = Some(field);
        window.focus(&self.overlay_focus, cx);
        cx.notify();
    }

    fn handle_shortcut_keydown(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(field) = self.recording_shortcut else {
            return;
        };
        let ks = &ev.keystroke;
        let k = ks.key.to_lowercase();
        if k == "escape" {
            self.recording_shortcut = None;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        // Ignore bare modifier presses until a main key is pressed
        if matches!(
            k.as_str(),
            "control"
                | "ctrl"
                | "shift"
                | "alt"
                | "option"
                | "meta"
                | "super"
                | "cmd"
                | "command"
                | "platform"
                | "fn"
                | "function"
                | "capslock"
        ) {
            return;
        }
        cx.stop_propagation();

        let mut parts = Vec::new();
        if ks.modifiers.control {
            parts.push("ctrl".to_string());
        }
        if ks.modifiers.alt {
            parts.push("alt".to_string());
        }
        if ks.modifiers.shift {
            parts.push("shift".to_string());
        }
        if ks.modifiers.platform {
            parts.push("cmd".to_string());
        }
        if matches!(k.as_str(), "space" | " ") && parts.is_empty() {
            self.save_shortcut(field, String::new(), cx);
            return;
        }
        parts.push(if k == " " { "space".into() } else { k });
        let raw = parts.join("-");

        let norm = match normalize_shortcut(&raw) {
            Ok(v) => v,
            Err(e) => {
                self.recording_shortcut = None;
                self.show_toast(format!("快捷键格式无效：{}", e), false, cx);
                return;
            }
        };
        if field == ShortcutField::LockApp
            && !(ks.modifiers.control
                || ks.modifiers.alt
                || ks.modifiers.platform
                || norm
                    .strip_prefix('f')
                    .is_some_and(|n| n.parse::<u8>().is_ok_and(|i| (1..=12).contains(&i))))
        {
            self.recording_shortcut = None;
            self.show_toast("锁定应用请使用组合键或 F1–F12，避免输入时误锁", false, cx);
            return;
        }
        if field.is_global() && crate::backend::hotkeys::parse_global_hotkey(&norm).is_none() {
            self.recording_shortcut = None;
            self.show_toast(
                "请使用 Ctrl 或 Alt 搭配字母、数字等按键，或使用 F1–F12",
                false,
                cx,
            );
            return;
        }

        if ShortcutField::all()
            .into_iter()
            .any(|other| field != other && self.shortcut_value(other) == norm)
        {
            self.recording_shortcut = None;
            self.show_toast("快捷键已被其他操作占用", false, cx);
            return;
        }
        self.save_shortcut(field, norm, cx);
    }

    fn save_shortcut(&mut self, field: ShortcutField, norm: String, cx: &mut Context<Self>) {
        let prev = self.config.shortcuts.clone();
        let mut next = prev.clone();
        match field {
            ShortcutField::QuickCapture => next.quick_capture = norm.clone(),
            ShortcutField::DesktopCard => next.desktop_card = norm.clone(),
            ShortcutField::ToggleWindow => next.toggle_window = norm.clone(),
            ShortcutField::NewNote => next.new_note = norm.clone(),
            ShortcutField::OpenPalette => next.open_palette = norm.clone(),
            ShortcutField::CycleMode => next.cycle_mode = norm.clone(),
            ShortcutField::ToggleFocus => next.toggle_focus = norm.clone(),
            ShortcutField::OpenSettings => next.open_settings = norm.clone(),
            ShortcutField::SaveNow => next.save_now = norm.clone(),
            ShortcutField::EncryptNote => next.encrypt_note = norm.clone(),
            ShortcutField::LockApp => next.lock_app = norm.clone(),
            ShortcutField::NextNote => next.next_note = norm.clone(),
            ShortcutField::PrevNote => next.prev_note = norm.clone(),
            ShortcutField::Workspace(index) => next.workspace[index] = norm.clone(),
        }
        self.recording_shortcut = None;
        match self
            .backend
            .update_shortcuts(&self.config.vault_path, next.clone())
        {
            Ok(cfg) => {
                self.config.shortcuts = cfg.shortcuts;
                self.track_change("快捷键设置", None);
                self.guard.local_change(&self.config, true);
                bind_app_shortcuts(Some(&prev), &next, cx);
                let message = if norm.is_empty() {
                    format!("已清除「{}」的快捷键", field.label())
                } else {
                    format!(
                        "「{}」已设为 {}",
                        field.label(),
                        mynote_core::format_shortcut_display(&norm)
                    )
                };
                self.offer_shortcut_undo(message, prev, cx);
            }
            Err(e) => self.show_toast(format!("保存快捷键失败：{}", e), false, cx),
        }
        cx.notify();
    }

    fn offer_shortcut_undo(&mut self, msg: String, prev: ShortcutConfig, cx: &mut Context<Self>) {
        let expected = self.config.shortcuts.clone();
        if expected == prev {
            self.show_toast(msg, false, cx);
            return;
        }
        self.offer_undo(msg, "撤销快捷键修改", cx, move |a, _, c| {
            if a.config.shortcuts != expected {
                return a.undo_changed(c);
            }
            match a.backend.update_shortcuts(&a.config.vault_path, prev) {
                Ok(cfg) => {
                    a.config.shortcuts = cfg.shortcuts;
                    a.track_change("快捷键设置", None);
                    a.guard.local_change(&a.config, true);
                    bind_app_shortcuts(Some(&expected), &a.config.shortcuts, c);
                    a.show_toast("已恢复原快捷键", false, c);
                }
                Err(_) => a.show_toast("恢复快捷键失败", false, c),
            }
        });
        if let Some(undo) = &mut self.undo {
            undo.shortcut_change = true;
        }
    }

    pub(super) fn reset_shortcuts(&mut self, cx: &mut Context<Self>) {
        let prev = self.config.shortcuts.clone();
        let defaults = ShortcutConfig::default();
        if let Ok(cfg) = self
            .backend
            .update_shortcuts(&self.config.vault_path, defaults.clone())
        {
            self.config.shortcuts = cfg.shortcuts;
            self.track_change("快捷键设置", None);
            self.guard.local_change(&self.config, true);
            bind_app_shortcuts(Some(&prev), &defaults, cx);
            self.offer_shortcut_undo("已恢复全部默认快捷键".into(), prev, cx);
            cx.notify();
        }
    }

    pub(super) fn toggle_markdown_task(
        &mut self,
        marker_range: std::ops::Range<usize>,
        checked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_trash_view() || self.is_active_note_locked() {
            return;
        }
        self.pull_editor_draft_into_active(cx);
        let Some(ref mut note) = self.active_note else {
            return;
        };
        // A debounced split preview may still refer to a different line after an edit.
        if self.preview_synced_hash != compute_content_hash(&note.id, &note.body) {
            self.sync_preview_and_stats(true, cx);
            cx.notify();
            return;
        }
        if marker_range.start <= marker_range.end
            && marker_range.end <= note.body.len()
            && note.body.is_char_boundary(marker_range.start)
            && note.body.is_char_boundary(marker_range.end)
            && matches!(
                note.body.get(marker_range.clone()),
                Some("[ ]" | "[x]" | "[X]")
            )
        {
            let replacement = if checked { "[x]" } else { "[ ]" };
            let original = note.body[marker_range.clone()].to_owned();
            if original == replacement {
                return;
            }
            let id = note.id.clone();
            note.body.replace_range(marker_range.clone(), replacement);
            self.body_input_synced_hash = compute_content_hash(&note.id, &note.body);
            let new_body = note.body.clone();
            self.suppress_editor_events = true;
            self.body_input
                .update(cx, |s, cx| s.set_value(new_body, window, cx));
            self.suppress_editor_events = false;
            self.dirty_body = false;
            self.workspace.promote();
            self.sync_preview_and_stats(true, cx);
            self.schedule_save(cx);
            let stamp = self.body_input_synced_hash;
            self.offer_undo(
                if checked {
                    "已完成待办"
                } else {
                    "已重新打开待办"
                },
                "撤销勾选",
                cx,
                move |a, w, c| {
                    if a.is_trash_view() || a.is_active_note_locked() {
                        return a.undo_changed(c);
                    }
                    let Some(note) = a.active_note.as_mut().filter(|n| {
                        n.id == id
                            && compute_content_hash(&n.id, &n.body) == stamp
                            && n.body.get(marker_range.clone()) == Some(replacement)
                    }) else {
                        return a.undo_changed(c);
                    };
                    note.body.replace_range(marker_range, &original);
                    a.body_input_synced_hash = compute_content_hash(&note.id, &note.body);
                    let body = note.body.clone();
                    a.suppress_editor_events = true;
                    a.body_input.update(c, |s, c| s.set_value(body, w, c));
                    a.suppress_editor_events = false;
                    a.dirty_body = false;
                    a.sync_preview_and_stats(true, c);
                    a.schedule_save(c);
                    a.show_toast("已撤销勾选", false, c);
                },
            );
        }
    }

    fn flush_desktop_cards(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.flush_side(cx) {
            return false;
        }
        match desktop_card::DesktopCardManager::flush_pending(cx) {
            Ok(wrote) => {
                if wrote {
                    self.guard.local_change(&self.config, true);
                }
                true
            }
            Err(()) => {
                self.show_toast(
                    "桌面卡片未保存，已取消操作，请检查笔记库写入权限",
                    false,
                    cx,
                );
                false
            }
        }
    }

    pub(super) fn minimize_to_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prepare_tray(window, cx) {
            hide_current_process_window();
        }
    }

    fn prepare_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.flush_save_sync(cx);
        if self.saving || !self.flush_desktop_cards(cx) {
            self.lock_on_tray(window, cx);
            return false;
        }
        self.close_backup(false, cx);
        self.guard.pending = self.config.secure && self.config.local_path.is_none();
        self.relock_all_notes(window, cx);
        desktop_card::DesktopCardManager::sync_from_vault_event(
            &mynote_core::VaultEvent {
                kind: "updated".into(),
                note_id: None,
                title: None,
                source: Some("user".into()),
            },
            cx,
        );
        self.folder_dropdown = None;
        if self.overlay == ActiveOverlay::ConfirmClose {
            self.close_overlay(cx);
        }
        self.lock_on_tray(window, cx);
        cx.notify();
        true
    }

    pub(super) fn quit_app(&mut self, cx: &mut Context<Self>) {
        self.quit_for_update(false, cx);
    }

    fn quit_for_update(&mut self, restart: bool, cx: &mut Context<Self>) {
        if self.todos.busy || self.batch_busy {
            self.show_toast("正在保存，请稍后退出", false, cx);
            return;
        }
        if desktop_card::DesktopCardManager::drafts_pending(&self.backend, cx) {
            self.show_toast(
                "卡片草稿仍在内存中，请解锁原笔记库并检查写入权限后重试",
                true,
                cx,
            );
            return;
        }
        self.flush_save_sync(cx);
        if self.saving || !self.flush_desktop_cards(cx) {
            return;
        }
        self.checkpoint_workspace(true, cx);
        if self.tab_ui.write_failed && !self.guard.locked {
            self.show_toast("工作区保存失败，请检查写入权限后重试退出", false, cx);
            return;
        }
        if self.backend.flush_desktop_cards_config().is_err() {
            self.show_toast("桌面卡片配置保存失败，请检查写入权限后重试退出", false, cx);
            return;
        }
        self.capture.suspend(cx);
        self.close_todo_card(cx);
        desktop_card::DesktopCardManager::close_all(&self.backend, cx);
        self.folder_dropdown = None;
        self.dismiss_settings_window(cx);
        self.backend.updates.lock().unwrap().restart = restart;
        self.start_exit_sync(cx);
    }

    pub(super) fn open_settings(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        self.refresh_vault_data(cx);
        let tab = settings::visible_tab(tab, show_local_storage(&self.config));
        self.open_overlay(ActiveOverlay::Settings(tab), cx);
        if tab == SettingsTab::Backup {
            self.enter_backup(cx);
        }
    }

    pub(super) fn apply_api_port(&mut self, cx: &mut Context<Self>) {
        let raw = self.api_port_input.read(cx).value().trim().to_string();
        let port: u16 = match raw.parse::<u16>() {
            Ok(p) if p >= 1 => p,
            _ => {
                self.show_toast("端口号必须为 1 ~ 65535 的整数", false, cx);
                return;
            }
        };
        match self.backend.set_api_port(port) {
            Ok(_) => {
                self.refresh_vault_data(cx);
                let message = if self.config.api_enabled {
                    format!("API 已切换到 127.0.0.1:{port}")
                } else {
                    format!("端口已保存为 {port}，当前空间的 API 服务仍关闭")
                };
                self.show_toast(message, false, cx);
            }
            Err(e) => self.show_toast(e.to_string(), false, cx),
        }
    }

    pub(super) fn pick_vault_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_save_sync(cx);
        if !self.flush_desktop_cards(cx) {
            return;
        }
        if self.backup.busy() || self.saving || self.todos.busy || self.batch_busy {
            self.show_toast("请等待当前任务完成", false, cx);
            return;
        }
        let current = self.config.vault_path.clone();
        let prev_active_id = self.active_note.as_ref().map(|n| n.id.clone());
        let picked = rfd::FileDialog::new()
            .set_title("选择新的笔记存储文件夹（将自动完整迁移）")
            .set_directory(&current)
            .pick_folder();
        self.guard.tick = std::time::Instant::now();
        self.guard.activity = std::time::Instant::now();
        if let Some(picked) = picked {
            match self.backend.set_vault_path(picked.clone()) {
                Ok((_, report)) => {
                    if report.same_path {
                        self.show_toast("所选目录与当前存储位置相同，无需迁移", false, cx);
                        return;
                    }
                    self.refresh_vault_data(cx);
                    let target_id = prev_active_id
                        .filter(|id| {
                            self.notes.iter().any(|n| &n.id == id)
                                || self.trash_notes.iter().any(|n| &n.id == id)
                        })
                        .or_else(|| {
                            self.notes
                                .iter()
                                .find(|n| n.archived_at.is_none())
                                .map(|n| n.id.clone())
                        });
                    self.select_note(target_id, window, cx);

                    let msg = if report.moved_files > 0 || report.moved_dirs > 0 {
                        let mut s = format!(
                            "已完整迁移 {} 个文件到 {}",
                            report.moved_files,
                            picked.display()
                        );
                        if report.renamed_conflicts > 0 {
                            s.push_str(&format!(
                                "（{} 个同名冲突文件已保留副本）",
                                report.renamed_conflicts
                            ));
                        }
                        if report.cleanup_incomplete {
                            s.push_str("（原目录部分文件被占用，请稍后手动清理）");
                        }
                        s
                    } else {
                        format!("存储位置已切换为 {}", picked.display())
                    };
                    self.show_toast(msg, false, cx);
                }
                Err(e) => self.show_toast(format!("迁移失败：{}", e), false, cx),
            }
        }
    }

    pub(super) fn show_toast(
        &mut self,
        msg: impl Into<String>,
        is_api: bool,
        cx: &mut Context<Self>,
    ) {
        if self.undo.as_ref().is_some_and(|p| p.removal) {
            self.undo = None;
            self.timed_toast(format!("已取消删除 · {}", msg.into()), is_api, 2700, cx);
        } else {
            self.timed_toast(msg, is_api, 2700, cx);
        }
    }

    fn timed_toast(
        &mut self,
        msg: impl Into<String>,
        is_api: bool,
        ms: u64,
        cx: &mut Context<Self>,
    ) {
        // Other notifications must not shorten the current undo window.
        let duration = Duration::from_millis(ms).max(self.undo_remaining());
        self.toast_seq = self.toast_seq.wrapping_add(1);
        self.toast_exiting = false;
        self.toast = Some(ToastState {
            message: msg.into(),
            is_api,
        });
        cx.notify();
        self.toast_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(duration).await;
            let keep = weak.update(cx, |this, cx| {
                if this.toast.is_some() {
                    this.toast_exiting = true;
                    this.toast_seq = this.toast_seq.wrapping_add(1);
                    cx.notify();
                    true
                } else {
                    false
                }
            });
            if matches!(keep, Ok(true)) {
                cx.background_executor()
                    .timer(Duration::from_millis(240))
                    .await;
                let _ = weak.update(cx, |this, cx| {
                    this.undo = None;
                    this.archive.clear_entering();
                    this.toast = None;
                    this.toast_exiting = false;
                    cx.notify();
                });
            }
        }));
    }

    pub(super) fn copy_str(&mut self, text: String, msg: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.show_toast(msg, false, cx);
    }

    fn render_operation_toast(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let toast = self.toast.clone()?;
        // Editor inverses may move focus or edit inputs in the workspace window.
        if self.is_settings_window(window)
            && (!window.is_window_active()
                || self.undo.as_ref().is_some_and(|p| !p.shortcut_change))
        {
            return None;
        }
        let toast_anim_id: SharedString = format!("toast-anim-{}", self.toast_seq).into();
        let exiting = self.toast_exiting;
        let toast_seq = self.toast_seq;
        let operation = self
            .undo
            .as_ref()
            .filter(|p| self.undo_label().is_some() && p.message != toast.message)
            .map(|p| p.message.clone());
        Some(
            deferred(
                div()
                    .absolute()
                    .bottom(px(40.))
                    .px(px(18.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .max_w(px(520.).min(window.viewport_size().width - px(40.)))
                            .px(px(14.))
                            .py(px(8.))
                            .rounded(px(9.))
                            .bg(t::bg4())
                            .border_1()
                            .border_color(if toast.is_api {
                                t::violet()
                            } else {
                                t::line2()
                            })
                            .text_size(px(12.5))
                            .text_color(t::fg())
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .child(
                                v_flex()
                                    .min_w(px(0.))
                                    .child(div().truncate().child(toast.message))
                                    .when_some(operation, |s, msg| {
                                        s.child(div().truncate().child(msg))
                                    }),
                            )
                            .when_some(self.undo_label(), |s, label| {
                                s.child(
                                    div()
                                        .id("undo-operation")
                                        .flex_shrink_0()
                                        .whitespace_nowrap()
                                        .hover(|s| s.underline())
                                        .cursor_pointer()
                                        .text_color(t::amber())
                                        .on_mouse_down(
                                            gpui::MouseButton::Left,
                                            cx.listener(move |a, _, w, c| {
                                                c.stop_propagation();
                                                if a.toast_seq == toast_seq {
                                                    a.undo_last(w, c)
                                                }
                                            }),
                                        )
                                        .child(label),
                                )
                            })
                            .with_animation(
                                toast_anim_id,
                                Animation::new(Duration::from_millis(if exiting {
                                    240
                                } else {
                                    280
                                }))
                                .with_easing(ease_out_cubic),
                                move |el, d| {
                                    if exiting {
                                        let k = 1.0 - d;
                                        el.opacity(k).mb(px(d * -16.0))
                                    } else {
                                        el.opacity(d).mb(px((1.0 - d) * -22.0))
                                    }
                                },
                            ),
                    ),
            )
            .with_priority(30)
            .into_any_element(),
        )
    }

    fn render_transition_screen(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        use crate::backend::sync::Command as SyncCmd;

        let (kind_key, accent, title, fallback_stage, hint) = if self.guard.quitting.is_some() {
            (
                "quit",
                t::teal(),
                "正在提交同步任务",
                "正在确保本地修改安全上传至云端…",
                "同步完成后将自动关闭应用",
            )
        } else {
            match self.guard.running.as_ref().map(|r| &r.0) {
                Some(SyncCmd::Login) => (
                    "login",
                    t::amber(),
                    "正在登录中...",
                    "正在拉取全部云端加密笔记与附件…",
                    "全部同步完成后将自动进入主界面",
                ),
                Some(SyncCmd::Logout) => (
                    "logout",
                    t::teal(),
                    "正在安全退出账号",
                    "正在同步更改并清理云端会话缓存…",
                    "清理完成后将自动返回本地工作区",
                ),
                Some(SyncCmd::Unlock | SyncCmd::Recover) => (
                    "unlock",
                    t::amber(),
                    "正在解锁加密笔记库",
                    "正在验证主密钥并加载笔记索引…",
                    "请稍候片刻",
                ),
                _ => (
                    "switch",
                    t::amber(),
                    "正在切换笔记库",
                    "正在加载笔记索引与工作区配置…",
                    "请稍候片刻",
                ),
            }
        };

        let live_stage = self.backend.transition_stage();
        let stage_text = if live_stage.is_empty() {
            fallback_stage.to_string()
        } else {
            live_stage
        };

        let enter_id: SharedString = format!("transition-card-enter-{kind_key}").into();
        let pulse_id: SharedString = format!("transition-emblem-pulse-{kind_key}").into();
        let bar_id: SharedString = format!("transition-progress-bar-{kind_key}").into();

        v_flex()
            .size_full()
            .bg(t::bg0())
            .text_color(t::fg())
            .child(self.render_minimal_titlebar(window, false, cx))
            .child(
                v_flex()
                    .flex_1()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .px(px(24.))
                    .child(
                        v_flex()
                            .w(px(380.))
                            .px(px(30.))
                            .py(px(30.))
                            .rounded(px(16.))
                            .bg(t::bg1())
                            .border_1()
                            .border_color(t::line())
                            .items_center()
                            .gap(px(14.))
                            .child(
                                div()
                                    .size(px(58.))
                                    .rounded(px(16.))
                                    .bg(accent.opacity(0.10))
                                    .border_1()
                                    .border_color(accent.opacity(0.45))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(gpui::img("mynote-logo.png").size(px(30.)))
                                    .with_animation(
                                        pulse_id,
                                        Animation::new(Duration::from_millis(1500)).repeat(),
                                        move |el, d| {
                                            let wave =
                                                (d * std::f32::consts::TAU).sin() * 0.5 + 0.5;
                                            el.opacity(0.76 + 0.24 * wave)
                                        },
                                    ),
                            )
                            .child(
                                v_flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(15.5))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(t::fg())
                                            .child(title),
                                    )
                                    .child(
                                        h_flex()
                                            .px(px(10.))
                                            .py(px(4.))
                                            .rounded(px(999.))
                                            .bg(t::bg2())
                                            .border_1()
                                            .border_color(t::line())
                                            .items_center()
                                            .gap(px(7.))
                                            .child(div().size(px(6.)).rounded(px(999.)).bg(accent))
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(t::fg2())
                                                    .child(stage_text),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .mt(px(4.))
                                    .w_full()
                                    .h(px(4.))
                                    .rounded(px(999.))
                                    .bg(t::bg3())
                                    .overflow_hidden()
                                    .relative()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(px(120.))
                                            .rounded(px(999.))
                                            .bg(accent)
                                            .with_animation(
                                                bar_id,
                                                Animation::new(Duration::from_millis(1250))
                                                    .repeat(),
                                                |el, d| {
                                                    // Smooth ease-in-out sweep across the 320px track
                                                    let eased = if d < 0.5 {
                                                        2.0 * d * d
                                                    } else {
                                                        1.0 - (-2.0 * d + 2.0).powi(2) / 2.0
                                                    };
                                                    el.ml(px(-120.0 + eased * 440.0))
                                                },
                                            ),
                                    ),
                            )
                            .child(div().text_size(px(11.5)).text_color(t::fg3()).child(hint))
                            .with_animation(
                                enter_id,
                                Animation::new(Duration::from_millis(crate::ui::motion::MODAL))
                                    .with_easing(ease_out_cubic),
                                |el, d| el.opacity(d).mt(px((1.0 - d) * 12.0)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn step_note(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let list = self.filtered_notes(cx);
        if list.is_empty() {
            return;
        }
        let cur_idx = self
            .active_note
            .as_ref()
            .and_then(|n| list.iter().position(|x| x.id == n.id))
            .unwrap_or(0) as isize;
        let next = (cur_idx + delta).clamp(0, (list.len() - 1) as isize) as usize;
        self.select_note(Some(list[next].id.clone()), window, cx);
    }
}

impl Render for MyNoteApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if app_lock::locked(cx) {
            return self.app_lock_screen(window, cx);
        }
        if self.guard.show_lock_page() {
            return self.lock_page(window, cx);
        }
        if self.guard.quitting.is_some() || self.guard.exclusive() {
            self.capture.suspend(cx);
            return self.render_transition_screen(window, cx);
        }
        if self.batch.enabled && self.batch.view != self.view {
            self.batch = Default::default();
        }
        if self.settings_window.is_none() {
            self.prepare_app_lock_form(window, cx);
        }
        self.measure_sidebar(window);
        self.prepare_side(window, cx);
        self.check_asset_source(cx);
        self.prepare_todos(window, cx);
        self.animate_todos(window);
        self.follow_outline(window.viewport_size().height);
        self.schedule_typewriter(window, cx);
        if self.backup.blocked() {
            window.focus(&self.focus_handle, cx);
            return v_flex()
                .size_full()
                .bg(t::bg0())
                .text_color(t::fg())
                .child(self.render_minimal_titlebar(window, false, cx))
                .child(
                    v_flex()
                        .flex_1()
                        .w_full()
                        .items_center()
                        .justify_center()
                        .child(self.backup.progress()),
                )
                .into_any_element();
        }
        if self.pending_editor_sync {
            self.pending_editor_sync = false;
            if let Some(ref note) = self.active_note {
                let is_locked = self.is_active_note_locked();
                let title = note.title.clone();
                let body = if is_locked {
                    String::new()
                } else {
                    note.body.clone()
                };
                self.suppress_editor_events = true;
                self.title_input
                    .update(cx, |s, cx| s.set_value(title, window, cx));
                self.body_input
                    .update(cx, |s, cx| s.set_value(body, window, cx));
                self.body_input_synced_hash =
                    compute_content_hash(&note.id, if is_locked { "" } else { &note.body });
                self.suppress_editor_events = false;
                self.dirty_title = false;
                self.dirty_body = false;
                self.sync_preview_and_stats(true, cx);
            }
        }
        if self.modal_focus_pending {
            self.modal_focus_pending = false;
            if self.overlay == ActiveOverlay::None {
                window.focus(&self.focus_handle, cx);
            } else {
                window.focus(&self.overlay_focus, cx);
            }
        }
        let root = v_flex()
            .child(app_lock::mouse_activity())
            .key_context("MyNote")
            .track_focus(&self.focus_handle)
            .on_mouse_down(
                gpui::MouseButton::Navigate(gpui::NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.navigate(true, window, cx)),
            )
            .on_mouse_down(
                gpui::MouseButton::Navigate(gpui::NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| this.navigate(false, window, cx)),
            )
            .on_mouse_move(
                cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                    this.guard.activity = std::time::Instant::now();
                    if let Some(index) = this.tab_ui.resizing {
                        if event.pressed_button != Some(gpui::MouseButton::Left) {
                            this.tab_ui.resizing = None;
                            return;
                        }
                        if index == 2 {
                            this.resize_split(event.position, window);
                            cx.notify();
                            return;
                        }
                        let mut widths = this.widths();
                        let left = if index == 0 { 0. } else { widths[0] + 4. };
                        let limit =
                            f32::from(window.viewport_size().width) - widths[1 - index] - 350.;
                        widths[index] = (f32::from(event.position.x) - left).min(limit);
                        this.workspace.widths = Some(widths);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, _| this.tab_ui.resizing = None),
            )
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let key = &ev.keystroke;
                if !key.modifiers.control
                    && !key.modifiers.platform
                    && !key.modifiers.alt
                    && !key.modifiers.shift
                    && this.cascade_key(&key.key, window, cx)
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                let k = ev.keystroke.key.to_lowercase();
                let no_mods = !ev.keystroke.modifiers.control
                    && !ev.keystroke.modifiers.alt
                    && !ev.keystroke.modifiers.shift
                    && !ev.keystroke.modifiers.platform;

                if k == "enter" && no_mods {
                    match &this.overlay {
                        ActiveOverlay::ConfirmDelete(_) => {
                            this.confirm_delete(window, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                        ActiveOverlay::ConfirmClose => {
                            this.minimize_to_tray(window, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                        _ => {}
                    }
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                // Fallback Enter confirmation for input modals if user clicked outside the input box
                // (bubble phase ensures child Input/IME handles Enter first when focused).
                let k = ev.keystroke.key.to_lowercase();
                let no_mods = !ev.keystroke.modifiers.control
                    && !ev.keystroke.modifiers.alt
                    && !ev.keystroke.modifiers.shift
                    && !ev.keystroke.modifiers.platform;
                if this.overlay == ActiveOverlay::None && this.list_focus.is_focused(window) {
                    if k == "a"
                        && (ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform)
                    {
                        this.select_all_rows(cx);
                        cx.stop_propagation()
                    }
                    if this.batch.enabled && k == "delete" && no_mods {
                        this.delete_selection(window, cx);
                        cx.stop_propagation()
                    }
                }
                if k == "enter" && no_mods {
                    match &this.overlay {
                        ActiveOverlay::Todo => {
                            this.submit_todo(window, cx);
                            cx.stop_propagation()
                        }
                        ActiveOverlay::FolderDialog { .. } => {
                            this.confirm_folder_dialog(window, cx);
                            cx.stop_propagation();
                        }
                        ActiveOverlay::TagDialog { .. } => {
                            this.confirm_tag_dialog(window, cx);
                            cx.stop_propagation();
                        }
                        ActiveOverlay::CryptoDialog { .. } => {
                            this.confirm_crypto_dialog(window, cx);
                            cx.stop_propagation();
                        }
                        _ => {}
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &NewNote, window, cx| {
                this.open_from_shortcut(true, false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenPalette, window, cx| {
                if matches!(this.overlay, ActiveOverlay::Palette) {
                    this.close_overlay(cx);
                } else {
                    this.open_from_shortcut(false, true, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenQuickCapture, window, cx| {
                this.open_from_shortcut(false, false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenDesktopCard, _, cx| {
                desktop_card::DesktopCardManager::summon_from_hotkey(this.backend.clone(), cx);
            }))
            .on_action(cx.listener(|this, _: &CycleEditorMode, window, cx| {
                this.cycle_mode(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleFocusMode, _, cx| {
                this.toggle_focus_mode(false, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                this.open_settings(SettingsTab::Shortcuts, cx);
            }))
            .on_action(cx.listener(|this, _: &SaveNow, _, cx| {
                if this.active_note.is_none()
                    || this.is_trash_view()
                    || this.is_active_note_locked()
                {
                    return;
                }
                this.saving = true;
                this.flush_save_sync(cx);
                if !this.saving {
                    this.show_toast("已保存", false, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &EncryptNote, window, cx| {
                if this.overlay != ActiveOverlay::None {
                    return;
                }
                this.trigger_encrypt_or_lock_active(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextNote, window, cx| {
                this.step_note(1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PrevNote, window, cx| {
                this.step_note(-1, window, cx);
            }))
            .on_action(cx.listener(|a, _: &TodoFromSelection, w, c| {
                if a.guard.locked
                    || a.is_trash_view()
                    || a.active_note.as_ref().is_none_or(|n| n.encrypted)
                {
                    return;
                }
                let i = a.body_input.read(c);
                let r = i.selected_range();
                if r.is_empty() {
                    return;
                }
                let text = i
                    .text()
                    .slice(r)
                    .to_string()
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                if !text.is_empty() {
                    a.new_todo(text, w, c)
                }
            }))
            .relative()
            .size_full()
            .bg(t::bg0())
            .text_color(t::fg())
            .child(self.render_titlebar(window, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .when(!self.focus_mode || self.focus_collapsing, |s| {
                        let panels = h_flex()
                            .relative()
                            .h_full()
                            .flex_shrink_0()
                            .overflow_hidden()
                            .child(self.render_sidebar(window, cx))
                            .child(self.divider(0, cx))
                            .child(self.render_note_list(window, cx))
                            .child(self.divider(1, cx));
                        let total_w = self.widths().iter().sum::<f32>() + 4.;
                        if self.focus_collapsing {
                            let panels_anim_id: SharedString =
                                format!("focus-out-{}", self.focus_anim_seq).into();
                            s.child(
                                panels.with_animation(
                                    panels_anim_id,
                                    Animation::new(Duration::from_millis(crate::ui::motion::MODAL))
                                        .with_easing(ease_out_cubic),
                                    move |el, d| {
                                        let k = 1.0 - d;
                                        el.w(px(total_w * k)).opacity(k)
                                    },
                                ),
                            )
                        } else if self.focus_anim_seq > 0 && !cx.reduce_motion() {
                            let panels_anim_id: SharedString =
                                format!("focus-in-{}", self.focus_anim_seq).into();
                            s.child(
                                panels.with_animation(
                                    panels_anim_id,
                                    Animation::new(Duration::from_millis(crate::ui::motion::MODAL))
                                        .with_easing(ease_out_cubic),
                                    move |el, d| el.w(px(total_w * d)).opacity(d),
                                ),
                            )
                        } else {
                            s.child(panels.w(px(total_w)))
                        }
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .when(!self.focus_mode, |column| {
                                column.child(self.render_tabs(window, cx))
                            })
                            .child(self.note_surface(window, cx)),
                    ),
            )
            .children(self.tab_popup(window, cx))
            .children(self.render_context_menu(window, cx))
            .children(self.todo_menu(window, cx))
            .children(self.render_folder_dropdown(window, cx))
            .children(self.slash_popup(window, cx))
            .children(self.alarm_banner(window, cx))
            .children(self.render_overlay(window, cx))
            .children(self.render_operation_toast(window, cx));
        if self.workspace_reveal_seq > 0 && !cx.reduce_motion() {
            let reveal_id: SharedString =
                format!("workspace-reveal-{}", self.workspace_reveal_seq).into();
            root.with_animation(
                reveal_id,
                Animation::new(Duration::from_millis(crate::ui::motion::LOCK))
                    .with_easing(ease_out_cubic),
                |el, d| el.opacity(0.65 + 0.35 * d),
            )
            .into_any_element()
        } else {
            root.into_any_element()
        }
    }
}

fn compute_content_hash(note_id: &str, body: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    note_id.hash(&mut hasher);
    body.hash(&mut hasher);
    hasher.finish()
}

/// gpui-base 0.13 synchronously lays out up to 4 KiB. Prefer a complete block
/// in that budget, and never split a fenced example or a display equation.
fn slice_markdown_preview_prefix(body: &str, budget: usize) -> Option<&str> {
    if body.len() <= budget {
        return None;
    }
    let mut offset = 0;
    let mut block_end = 0;
    let mut line_end = 0;
    let mut fence = state::MarkdownFence::default();
    for line in body.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if !fence.contains_line(line) {
            if trimmed.starts_with('#') {
                block_end = offset;
            }
            if offset == 0 && line.len() > budget {
                // One long paragraph has no earlier line boundary.
                return Some(&body[..body.floor_char_boundary(budget)]);
            }
            if offset + line.len() <= budget {
                line_end = offset + line.len();
                if trimmed.is_empty() {
                    block_end = line_end;
                }
            }
        }
        offset += line.len();
        if offset >= budget {
            break;
        }
    }
    let cut = if block_end > 0 { block_end } else { line_end };
    (cut > 0).then(|| &body[..cut])
}

#[cfg(test)]
mod perf_tests {
    use super::slice_markdown_preview_prefix;

    #[test]
    fn preview_prefix_respects_code_and_math_fences() {
        let mut doc = String::new();
        doc.push_str("# Intro\n\n");
        for i in 0..80 {
            doc.push_str(&format!(
                "Paragraph {i} with enough Markdown content to exceed threshold.\n\n"
            ));
        }
        doc.push_str("```rust\n");
        for i in 0..60 {
            doc.push_str(&format!("let x_{i} = {i};\n"));
        }
        doc.push_str("```\n\n# Tail\n\n");
        for i in 0..80 {
            doc.push_str(&format!(
                "Trailing section paragraph {i} with rich content.\n\n"
            ));
        }

        let prefix = slice_markdown_preview_prefix(&doc, 4096).expect("should slice large doc");
        assert!(prefix.len() <= 4096 && prefix.len() > 3800);
        assert!(prefix.len() < doc.len());
        // Must never cut inside an unclosed fenced code block
        assert_eq!(prefix.matches("```").count() % 2, 0);
    }

    #[test]
    fn preview_never_emits_a_partial_fence() {
        for delimiter in ["```", "~~~", "$$"] {
            let doc = format!(
                "标题\n\n{delimiter}\n\n{}\n{delimiter}\n",
                "代码\n".repeat(1000)
            );
            assert_eq!(slice_markdown_preview_prefix(&doc, 4096), Some("标题\n\n"));
        }
    }

    #[test]
    fn preview_does_not_close_a_long_fence_on_a_short_marker() {
        let doc = format!("````md\n```\n\n# example\n````\n\n{}", "正文".repeat(512));
        assert_eq!(
            slice_markdown_preview_prefix(&doc, 48),
            Some("````md\n```\n\n# example\n````\n\n")
        );
    }

    #[test]
    fn preview_prefix_keeps_multibyte_paragraphs_valid() {
        let doc = "长段落".repeat(1000);
        let prefix = slice_markdown_preview_prefix(&doc, 4096).unwrap();
        assert_eq!(prefix.len(), 4095);
        assert!(doc.starts_with(prefix));
    }

    #[test]
    fn preview_prefix_skips_small_notes() {
        assert!(slice_markdown_preview_prefix("Short note\n\nHello world", 4_200).is_none());
    }
}
