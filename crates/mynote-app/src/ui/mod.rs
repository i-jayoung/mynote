//! Root GPUI view (`MyNoteApp`), keyboard actions, and core state/CRUD orchestration.

mod backup;
mod context_menu;
mod editor;
mod helpers;
mod modals;
mod note_list;
mod security;
mod settings;
mod sidebar;
pub mod state;
mod titlebar;

fn show_local_storage(config: &mynote_core::AppConfig) -> bool {
    config.local_path.is_none() && config.username.is_empty()
}

use crate::backend::{
    AppBackend, HotkeySignal, McpInfo, TraySignal, apply_window_branding,
    hide_current_process_window, show_current_process_window, toggle_current_process_window,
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
    ApiLogEntry, AppConfig, CreateNoteInput, FolderInfo, Note, NoteSummary, SearchFilter,
    ShortcutConfig, TagInfo, UpdateNoteInput, normalize_shortcut,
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
use std::time::Duration;

actions!(
    mynote,
    [
        NewNote,
        OpenPalette,
        OpenQuickCapture,
        CycleEditorMode,
        ToggleFocusMode,
        OpenSettings,
        SaveNow,
        EncryptNote,
        NextNote,
        PrevNote,
        DismissOverlay,
    ]
);

/// Binds (or re-binds) all in-app GPUI keybindings from the user's `ShortcutConfig`.
/// Pass `prev` when updating at runtime so old keystrokes are cleanly unbound with `NoAction`
/// without wiping `gpui_component`'s built-in editor keybindings.
pub fn bind_app_shortcuts(prev: Option<&ShortcutConfig>, s: &ShortcutConfig, cx: &mut App) {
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
                .map(|k| KeyBinding::new(intern(k), gpui::NoAction, Some("MyNote"))),
        );
    }
    cx.bind_keys([
        KeyBinding::new(intern(&s.new_note), NewNote, Some("MyNote")),
        KeyBinding::new(intern(&s.open_palette), OpenPalette, Some("MyNote")),
        KeyBinding::new(intern(&s.quick_capture), OpenQuickCapture, Some("MyNote")),
        KeyBinding::new(intern(&s.cycle_mode), CycleEditorMode, Some("MyNote")),
        KeyBinding::new(intern(&s.toggle_focus), ToggleFocusMode, Some("MyNote")),
        KeyBinding::new(intern(&s.open_settings), OpenSettings, Some("MyNote")),
        KeyBinding::new(intern(&s.save_now), SaveNow, Some("MyNote")),
        KeyBinding::new(intern(&s.encrypt_note), EncryptNote, Some("MyNote")),
        KeyBinding::new(intern(&s.next_note), NextNote, Some("MyNote")),
        KeyBinding::new(intern(&s.prev_note), PrevNote, Some("MyNote")),
        KeyBinding::new("escape", DismissOverlay, Some("MyNote")),
    ]);
}

pub struct MyNoteApp {
    pub(super) backend: Arc<AppBackend>,
    focus_handle: FocusHandle,
    backup: backup::Panel,
    guard: security::Guard,

    // Cached vault state
    pub(super) config: AppConfig,
    pub(super) notes: Vec<NoteSummary>,
    pub(super) trash_notes: Vec<NoteSummary>,
    pub(super) folders: Vec<FolderInfo>,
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
    pub(super) collapsed_folders: HashSet<String>,
    pub(super) collapsing_folders: HashSet<String>,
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
    pub(super) folder_anim_seq: usize,
    pub(super) last_expanded_folder: Option<String>,
    pub(super) settings_tab_seq: usize,
    pub(super) focus_anim_seq: usize,
    pub(super) pin_anim_seq: usize,
    pub(super) last_added_tag: Option<String>,
    pub(super) toast_seq: usize,
    pub(super) last_created_id: Option<String>,
    pub(super) modal_focus_pending: bool,
    pub(super) unlocked_passwords: HashMap<String, String>,
    suppress_editor_events: bool,

    // Cached Markdown preview, outline, word counts & unified smooth caret overlays (zero-lag typing)
    pub(super) preview_state: Entity<TextViewState>,
    pub(super) preview_scroll: ScrollHandle,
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
    pub(super) save_inflight: bool,
    save_pending_rerun: bool,
    dirty_title: bool,
    dirty_body: bool,

    // GPUI input entities
    pub(super) search_input: Entity<InputState>,
    pub(super) title_input: Entity<InputState>,
    pub(super) body_input: Entity<TextareaState>,
    pub(super) tag_input: Entity<InputState>,
    pub(super) palette_input: Entity<InputState>,
    pub(super) capture_input: Entity<TextareaState>,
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
    preview_sync_task: Option<Task<()>>,
    toast_task: Option<Task<()>>,
    overlay_close_task: Option<Task<()>>,
    folder_dropdown_close_task: Option<Task<()>>,
    context_menu_close_task: Option<Task<()>>,
    focus_anim_task: Option<Task<()>>,
    folder_collapse_tasks: HashMap<String, Task<()>>,
    _poll_task: Task<()>,
}

impl Focusable for MyNoteApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl MyNoteApp {
    pub fn new(backend: Arc<AppBackend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_reduce_motion(false);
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
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索笔记，或输入命令..."));
        let capture_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("第一行将作为标题，支持 Markdown...")
                .soft_wrap(true)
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

        let preview_state = cx.new(|cx| TextViewState::markdown("", cx));
        let preview_scroll = ScrollHandle::new();
        let mut carets = HashMap::new();
        for (entity, bg) in [
            (&search_input, editor::CaretBg::Custom(t::bg2())),
            (&title_input, editor::CaretBg::Custom(t::bg2())),
            (&tag_input, editor::CaretBg::Custom(t::bg1())),
            (&palette_input, editor::CaretBg::Custom(t::bg2())),
            (&folder_input, editor::CaretBg::ThemeInputOn(t::bg2())),
            (&tag_modal_input, editor::CaretBg::ThemeInputOn(t::bg2())),
            (&unlock_input, editor::CaretBg::ThemeInputOn(t::bg1())),
            (&crypto_pass_input, editor::CaretBg::ThemeInputOn(t::bg2())),
            (&crypto_confirm_input, editor::CaretBg::ThemeInputOn(t::bg2())),
            (&crypto_confirm2_input, editor::CaretBg::ThemeInputOn(t::bg2())),
            (&api_port_input, editor::CaretBg::ThemeInputOn(t::bg1())),
        ] {
            carets.insert(
                entity.entity_id(),
                cx.new(|cx| editor::SmoothCaretOverlay::for_input(entity, bg, cx)),
            );
        }
        for (entity, bg) in [
            (&body_input, editor::CaretBg::Custom(t::bg2())),
            (&capture_input, editor::CaretBg::Custom(t::bg2())),
        ] {
            carets.insert(
                entity.entity_id(),
                cx.new(|cx| editor::SmoothCaretOverlay::for_textarea(entity, bg, cx)),
            );
        }

        let mut subs = Vec::new();

        subs.push(cx.subscribe_in(
            &search_input,
            window,
            |this, _, ev: &InputEvent, _window, cx| match ev {
                InputEvent::Change => {
                    this.prev_selected_idx = None;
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

        subs.push(cx.subscribe_in(
            &palette_input,
            window,
            |this, entity, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => {
                    let q = entity.read(cx).value().trim().to_string();
                    let matches = this.palette_matching_notes(&q);
                    this.close_overlay(cx);
                    if let Some(first) = matches.first() {
                        let id = first.id.clone();
                        this.select_note(Some(id), window, cx);
                    } else if !q.is_empty() {
                        this.create_new_note(Some(q), None, None, window, cx);
                    }
                    cx.notify();
                }
                _ => {}
            },
        ));

        subs.push(cx.subscribe_in(
            &capture_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(
                    ev,
                    InputEvent::PressEnter {
                        secondary: true,
                        ..
                    }
                ) {
                    this.save_quick_capture(window, cx);
                }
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
                if this.guard.locked {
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
                let mut got_toggle = false;
                let mut got_show = false;
                let mut got_quit = false;
                if let Ok(guard) = backend_poll.hotkey_rx.lock() {
                    if let Some(ref rx) = *guard {
                        while let Ok(sig) = rx.try_recv() {
                            match sig {
                                HotkeySignal::QuickCapture => got_capture = true,
                                HotkeySignal::ToggleWindow => got_toggle = true,
                            }
                        }
                    }
                }
                if let Ok(guard) = backend_poll.tray_rx.lock() {
                    if let Some(ref rx) = *guard {
                        while let Ok(sig) = rx.try_recv() {
                            match sig {
                                TraySignal::ShowWindow => got_show = true,
                                TraySignal::QuickCapture => got_capture = true,
                                TraySignal::Quit => got_quit = true,
                            }
                        }
                    }
                }

                let mut ext_events = Vec::new();
                while let Ok(ev) = vault_rx.try_recv() {
                    ext_events.push(ev);
                }

                {
                    let ok = weak.update_in(cx, |this, window, cx| {
                        this.poll_backup(window, cx);
                        if this.poll_security(window, cx) {
                            return;
                        }
                        if this.guard.quitting.is_some() {
                            return;
                        }
                        if this.guard.locked || this.guard.exclusive() {
                            if got_show || got_capture || got_toggle {
                                show_current_process_window();
                                window.activate_window();
                            }
                            if got_quit && !this.guard.exclusive() {
                                this.quit_app(cx);
                            }
                            return;
                        }
                        if this.backup.blocked() {
                            if got_quit {
                                this.close_backup(true, cx);
                            }
                            return;
                        }
                        if !got_capture
                            && !got_toggle
                            && !got_show
                            && !got_quit
                            && ext_events.is_empty()
                        {
                            return;
                        }
                        if got_quit {
                            this.quit_app(cx);
                            return;
                        }
                        if got_capture {
                            show_current_process_window();
                            window.activate_window();
                            this.open_quick_capture(window, cx);
                        } else if got_toggle {
                            if toggle_current_process_window() {
                                window.activate_window();
                            } else {
                                this.lock_vault(window, cx);
                            }
                        } else if got_show {
                            show_current_process_window();
                            window.activate_window();
                        }
                        for ev in ext_events {
                            let src = ev.source.as_deref().unwrap_or("");
                            if src == "api" || src == "mcp" || src == "fs" {
                                this.guard.local_change(&this.config, true);
                                this.refresh_vault_data(cx);
                                // Reload active note if modified externally and user is not mid-edit
                                if !this.saving {
                                    if let Some(active_id) =
                                        this.active_note.as_ref().map(|n| n.id.clone())
                                    {
                                        let in_trash = this.is_trash_view();
                                        let fetched = {
                                            let v = this.backend.vault.read().unwrap();
                                            if in_trash {
                                                v.get_trash_note(&active_id)
                                            } else {
                                                v.get_note(&active_id)
                                            }
                                        };
                                        match fetched {
                                            Ok(fresh) => {
                                                let fresh = if fresh.encrypted {
                                                    if let Some(pwd) = this
                                                        .unlocked_passwords
                                                        .get(&active_id)
                                                        .cloned()
                                                    {
                                                        match this
                                                            .backend
                                                            .vault
                                                            .read()
                                                            .unwrap()
                                                            .decrypt_note_content(
                                                                &active_id,
                                                                &pwd,
                                                                in_trash,
                                                            ) {
                                                            Ok(dec) => dec,
                                                            Err(_) => {
                                                                this.unlocked_passwords
                                                                    .remove(&active_id);
                                                                fresh
                                                            }
                                                        }
                                                    } else {
                                                        fresh
                                                    }
                                                } else {
                                                    fresh
                                                };
                                                let changed = this
                                                    .active_note
                                                    .as_ref()
                                                    .map(|cur| {
                                                        cur.body != fresh.body
                                                            || cur.title != fresh.title
                                                            || cur.tags != fresh.tags
                                                            || cur.folder != fresh.folder
                                                            || cur.encrypted != fresh.encrypted
                                                    })
                                                    .unwrap_or(true);
                                                if changed {
                                                    let body_for_ui = if fresh.encrypted
                                                        && !this
                                                            .unlocked_passwords
                                                            .contains_key(&active_id)
                                                    {
                                                        String::new()
                                                    } else {
                                                        fresh.body.clone()
                                                    };
                                                    this.suppress_editor_events = true;
                                                    this.title_input.update(cx, |s, cx| {
                                                        s.set_value(fresh.title.clone(), window, cx)
                                                    });
                                                    this.body_input.update(cx, |s, cx| {
                                                        s.set_value(body_for_ui, window, cx)
                                                    });
                                                    this.suppress_editor_events = false;
                                                    this.active_note_base = Some(fresh.clone());
                                                    this.active_note = Some(fresh);
                                                    this.sync_preview_and_stats(true, cx);
                                                }
                                            }
                                            Err(_) => {
                                                // Active note was deleted externally; reselect cleanly.
                                                this.unlocked_passwords.remove(&active_id);
                                                let next = this
                                                    .filtered_notes(cx)
                                                    .first()
                                                    .map(|n| n.id.clone());
                                                this.select_note(next, window, cx);
                                            }
                                        }
                                    }
                                }
                                if (src == "api" || src == "mcp") && ev.kind == "created" {
                                    if let Some(title) = ev.title {
                                        this.show_toast(
                                            format!(
                                                "{} 写入了「{}」",
                                                if src == "mcp" { "MCP" } else { "API" },
                                                title
                                            ),
                                            true,
                                            cx,
                                        );
                                    }
                                }
                            }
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

        let mut app = Self {
            backend,
            focus_handle,
            guard: security::Guard::new(&config, window, cx),
            backup: backup::Panel::new(&config.backup, window, cx, &mut subs),
            config,
            notes: Vec::new(),
            trash_notes: Vec::new(),
            folders: Vec::new(),
            tags: Vec::new(),
            api_log,
            mcp_info,
            active_note: None,
            active_note_base: None,
            pending_editor_sync: false,
            view: "all".into(),
            mode: EditorMode::Edit,
            prev_mode: EditorMode::Edit,
            focus_mode: false,
            focus_collapsing: false,
            overlay: ActiveOverlay::None,
            closing_overlay: None,
            recording_shortcut: None,
            collapsed_folders: HashSet::new(),
            collapsing_folders: HashSet::new(),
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
            folder_anim_seq: 0,
            last_expanded_folder: None,
            settings_tab_seq: 0,
            focus_anim_seq: 0,
            pin_anim_seq: 0,
            last_added_tag: None,
            toast_seq: 0,
            last_created_id: None,
            modal_focus_pending: false,
            unlocked_passwords: HashMap::new(),
            suppress_editor_events: false,
            preview_state,
            preview_scroll,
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
            save_inflight: false,
            save_pending_rerun: false,
            dirty_title: false,
            dirty_body: false,
            search_input,
            title_input,
            body_input,
            tag_input,
            palette_input,
            capture_input,
            folder_input,
            tag_modal_input,
            unlock_input,
            crypto_pass_input,
            crypto_confirm_input,
            crypto_confirm2_input,
            api_port_input,
            _subs: subs,
            save_task: None,
            preview_sync_task: None,
            toast_task: None,
            overlay_close_task: None,
            folder_dropdown_close_task: None,
            context_menu_close_task: None,
            focus_anim_task: None,
            folder_collapse_tasks: HashMap::new(),
            _poll_task: poll_task,
        };

        app.guard.locked=app.backend.vault.read().unwrap().locked();
        app.refresh_vault_data(cx);
        let first_id = app.notes.first().map(|n| n.id.clone());
        app.select_note(first_id, window, cx);
        app
    }

    fn caret_for<T: 'static>(
        &self,
        entity: &Entity<T>,
    ) -> Option<Entity<editor::SmoothCaretOverlay>> {
        self.carets.get(&entity.entity_id()).cloned()
    }

    fn smooth_input<T: 'static>(
        &self,
        entity: &Entity<T>,
        el: impl IntoElement,
    ) -> gpui::Div {
        div()
            .relative()
            .w_full()
            .child(el)
            .children(self.caret_for(entity))
    }

    pub(super) fn refresh_vault_data(&mut self, _cx: &mut Context<Self>) {
        if let Ok(vault) = self.backend.vault.read() {
            self.notes = vault
                .list_notes(&SearchFilter::default())
                .unwrap_or_default();
            self.trash_notes = vault.list_trash().unwrap_or_default();
            self.folders = vault.list_folders().unwrap_or_default();
            self.tags = vault.list_tags().unwrap_or_default();
        }
        self.config = self.backend.config.read().unwrap().clone();
        self.api_log = self.backend.api_log.read().unwrap().clone();
        self.mcp_info = self.backend.get_mcp_info();
    }

    /// Returns folders in hierarchical tree order, sorted by `config.folder_order` among siblings.
    pub(super) fn ordered_folders(&self) -> Vec<FolderInfo> {
        let order = &self.config.folder_order;
        let rank = |path: &str| -> (usize, bool, String) {
            if let Some(pos) = order.iter().position(|p| p == path) {
                (pos, false, path.to_string())
            } else {
                let not_inbox = !(path == "收件箱" || path.starts_with("收件箱/"));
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
        let was_collapsed = self.collapsed_folders.remove(path);
        let was_collapsing = self.collapsing_folders.remove(path);
        self.folder_collapse_tasks.remove(path);

        if was_collapsed || was_collapsing {
            // Expand smoothly (0 -> 32px)
            self.last_expanded_folder = Some(path.to_string());
            self.folder_anim_seq = self.folder_anim_seq.wrapping_add(1);
            cx.notify();
        } else {
            // Collapse smoothly (32px -> 0), then commit to `collapsed_folders`
            self.collapsing_folders.insert(path.to_string());
            if self.last_expanded_folder.as_deref() == Some(path) {
                self.last_expanded_folder = None;
            }
            self.folder_anim_seq = self.folder_anim_seq.wrapping_add(1);
            let p_owned = path.to_string();
            let task = cx.spawn(async move |weak, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(220))
                    .await;
                let _ = weak.update(cx, |this, cx| {
                    if this.collapsing_folders.remove(&p_owned) {
                        this.collapsed_folders.insert(p_owned.clone());
                        this.folder_collapse_tasks.remove(&p_owned);
                        cx.notify();
                    }
                });
            });
            self.folder_collapse_tasks.insert(path.to_string(), task);
            cx.notify();
        }
    }

    pub(super) fn set_editor_mode(&mut self, next: EditorMode, cx: &mut Context<Self>) {
        if self.mode != next {
            self.pull_editor_draft_into_active(cx);
            self.prev_mode = self.mode;
            self.mode = next;
            self.mode_switch_seq = self.mode_switch_seq.wrapping_add(1);
            if next != EditorMode::Edit {
                self.sync_preview_and_stats(true, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn is_outline_open(&self) -> bool {
        match self.mode {
            EditorMode::Preview => self.outline_open_preview,
            EditorMode::Split => self.outline_open_split,
            EditorMode::Edit => false,
        }
    }

    pub(super) fn toggle_outline(&mut self, cx: &mut Context<Self>) {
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
        self.preview_state.update(cx, |state, cx| {
            let rendered = state.rendered_text();
            if let Some(range) = rendered.range_for_source(heading.byte_start..heading.byte_end) {
                let _ = state.reveal_range(range.start..range.end, cx);
            }
        });
        cx.notify();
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
                self.dirty_body = false;
            }
        }
    }

    /// Computes cached word/line counts & Markdown outline, and updates `preview_state`
    /// only when content changed (and preview is visible or forced).
    pub(super) fn sync_preview_and_stats(&mut self, force_preview: bool, cx: &mut Context<Self>) {
        let locked = self.is_active_note_locked();
        let (note_id, body) = match self.active_note.as_ref() {
            Some(n) if !locked => (n.id.as_str(), n.body.as_str()),
            _ => ("", ""),
        };
        self.cached_words = body.chars().filter(|c| !c.is_whitespace()).count();
        self.cached_lines = if body.is_empty() {
            0
        } else {
            body.lines().count().max(1)
        };

        let mut hasher = DefaultHasher::new();
        note_id.hash(&mut hasher);
        body.hash(&mut hasher);
        let h = hasher.finish();

        if force_preview || (self.mode != EditorMode::Edit && h != self.preview_synced_hash) {
            if h != self.preview_synced_hash || force_preview {
                self.cached_outline = parse_markdown_outline(body);
                if self
                    .active_outline_idx
                    .is_some_and(|i| i >= self.cached_outline.len())
                {
                    self.active_outline_idx = None;
                }
                let body_owned = body.to_owned();
                self.preview_state.update(cx, |state, cx| {
                    state.set_text(&body_owned, cx);
                });
                self.preview_synced_hash = h;
            }
        }
    }

    /// Ultra-lightweight keystroke handler: avoids cloning the entire Rope, re-rendering
    /// the root window, or running synchronous APFS fsync I/O on the UI thread during typing.
    fn on_editor_keystroke(&mut self, title_changed: bool, body_changed: bool, cx: &mut Context<Self>) {
        if self.is_trash_view() || self.is_active_note_locked() || self.active_note.is_none() {
            return;
        }
        if title_changed {
            self.dirty_title = true;
        }
        if body_changed {
            self.dirty_body = true;
        }
        self.save_gen = self.save_gen.wrapping_add(1);
        let target_gen = self.save_gen;
        self.guard.local_change(&self.config, false);

        // Only notify the root view ONCE when transitioning from saved -> typing,
        // so rapid typing runs natively inside Textarea with zero root re-renders!
        if !self.saving {
            self.saving = true;
            cx.notify();
        }

        // Only run live preview sync in Split mode (320ms debounce); in Edit-only mode,
        // do ZERO full-document Rope cloning or root re-renders between keystrokes!
        if self.mode == EditorMode::Split {
            self.preview_sync_task = Some(cx.spawn(async move |weak, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(320))
                    .await;
                let _ = weak.update(cx, |this, cx| {
                    this.preview_sync_task = None;
                    this.pull_editor_draft_into_active(cx);
                    let old_outline_len = this.cached_outline.len();
                    this.sync_preview_and_stats(false, cx);
                    // TextViewState notifies itself; only notify root if outline count changed.
                    if this.cached_outline.len() != old_outline_len {
                        cx.notify();
                    }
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
        if self.save_inflight {
            self.save_pending_rerun = true;
            return;
        }
        self.pull_editor_draft_into_active(cx);
        let Some(note) = self.active_note.clone() else {
            return;
        };
        let pwd = self.unlocked_passwords.get(&note.id).cloned();
        if note.encrypted && pwd.is_none() {
            return;
        }
        let linked = self.config.linked.contains_key(&self.config.vault_path);
        let base_opt = self.active_note_base.clone();
        let backend = self.backend.clone();
        let target_gen = self.save_gen;
        let old_rel_path = note.rel_path.clone();
        let old_title = base_opt
            .as_ref()
            .map(|b| b.title.clone())
            .unwrap_or_else(|| note.title.clone());
        let note_id = note.id.clone();

        self.save_inflight = true;
        self.save_pending_rerun = false;

        // Detached so subsequent keystrokes NEVER drop this task before `active_note.updated`
        // and `active_note_base` are updated on completion.
        cx.spawn(async move |weak, cx| {
            let bg_res = cx
                .background_executor()
                .spawn(async move {
                    let input = UpdateNoteInput {
                        title: Some(note.title.clone()),
                        body: Some(note.body.clone()),
                        ..Default::default()
                    };
                    let vault = backend.vault.write().unwrap();
                    let disk_note = vault.get_note(&note.id).ok();
                    // If disk already has the exact same title & body (e.g. from an earlier save
                    // or no-op sync normalization), skip writing and never fabricate a conflict.
                    if !note.encrypted
                        && let Some(ref disk) = disk_note
                        && !disk.encrypted
                        && disk.title == note.title
                        && disk.body.replace("\r\n", "\n") == note.body.replace("\r\n", "\n")
                    {
                        return (Ok(disk.clone()), false, false, pwd);
                    }
                    let diverged = linked
                        && disk_note.as_ref().map_or(true, |disk| {
                            disk.updated != note.updated
                                || disk.rel_path != note.rel_path
                                || disk.encrypted != note.encrypted
                        });
                    let mut merged_in_place = false;
                    let mut created_conflict = false;
                    backend.mark_internal_write();
                    let res = if diverged {
                        let merged_input = if !note.encrypted
                            && let Some(ref disk) = disk_note
                            && !disk.encrypted
                            && let Some(ref base) = base_opt
                            && base.id == note.id
                        {
                            let merged_title = if note.title == disk.title {
                                Some(note.title.clone())
                            } else if note.title == base.title {
                                Some(disk.title.clone())
                            } else if disk.title == base.title {
                                Some(note.title.clone())
                            } else {
                                None
                            };
                            let merged_body = mynote_sync::merge::three_way_merge_text(
                                &base.body,
                                &note.body,
                                &disk.body,
                            );
                            match (merged_title, merged_body) {
                                (Some(t), Some(b)) => Some(UpdateNoteInput {
                                    title: Some(t),
                                    body: Some(b),
                                    ..Default::default()
                                }),
                                _ => None,
                            }
                        } else {
                            None
                        };
                        if let Some(mi) = merged_input {
                            merged_in_place = true;
                            vault.update_note(&note.id, mi)
                        } else {
                            created_conflict = true;
                            vault.create_with_password(
                                CreateNoteInput {
                                    title: Some(format!("{}（冲突副本）", note.title)),
                                    body: Some(note.body.clone()),
                                    tags: Some(note.tags.clone()),
                                    folder: Some(note.folder.clone()),
                                    ..Default::default()
                                },
                                pwd.as_deref(),
                            )
                        }
                    } else if note.encrypted {
                        vault.update_encrypted_note(&note.id, input, pwd.as_deref().unwrap())
                    } else {
                        vault.update_note(&note.id, input)
                    };
                    drop(vault);
                    backend.mark_internal_write();
                    (res, merged_in_place, created_conflict, pwd)
                })
                .await;

            let _ = weak.update(cx, |this, cx| {
                this.save_inflight = false;
                let (res, merged_in_place, created_conflict, pwd) = bg_res;
                let still_same_note = this
                    .active_note
                    .as_ref()
                    .is_some_and(|n| n.id == note_id);
                let still_latest = this.save_gen == target_gen && !this.save_pending_rerun;

                match res {
                    Ok(updated) => {
                        if created_conflict {
                            if let Some(pass) = pwd {
                                this.unlocked_passwords.insert(updated.id.clone(), pass);
                            }
                            if still_same_note {
                                this.pending_editor_sync = true;
                            }
                            this.show_toast("文件已更改，当前编辑已另存为冲突副本", false, cx);
                        } else if merged_in_place {
                            if still_same_note {
                                this.pending_editor_sync = true;
                            }
                            this.show_toast("已自动合并远端更改", false, cx);
                        }
                        let structure_changed = created_conflict
                            || merged_in_place
                            || updated.rel_path != old_rel_path
                            || updated.title != old_title;

                        if still_same_note {
                            this.active_note_base = Some(updated.clone());
                            if still_latest {
                                this.active_note = Some(updated.clone());
                                this.saving = false;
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
                            this.guard.local_change(&this.config, true);
                        }
                        if structure_changed {
                            this.refresh_vault_data(cx);
                        } else if let Some(entry) =
                            this.notes.iter_mut().find(|n| n.id == updated.id)
                        {
                            entry.title = updated.title.clone();
                            entry.updated = updated.updated;
                            entry.snippet = if updated.encrypted {
                                String::new()
                            } else {
                                updated
                                    .body
                                    .lines()
                                    .map(str::trim)
                                    .filter(|l| !l.is_empty())
                                    .collect::<Vec<_>>()
                                    .join(" ")
                                    .chars()
                                    .take(120)
                                    .collect()
                            };
                            entry.tags = updated.tags.clone();
                            entry.pinned = updated.pinned;
                            entry.folder = updated.folder.clone();
                            entry.rel_path = updated.rel_path.clone();
                            entry.file_path = updated.file_path.clone();
                            this.notes.sort_by(|a, b| {
                                b.pinned
                                    .cmp(&a.pinned)
                                    .then_with(|| b.updated.cmp(&a.updated))
                            });
                        } else {
                            this.refresh_vault_data(cx);
                        }

                        if this.save_pending_rerun && still_same_note && this.saving {
                            this.save_pending_rerun = false;
                            this.start_async_save(cx);
                        }
                        cx.notify();
                    }
                    Err(_) => {
                        if still_latest {
                            this.saving = true;
                            this.show_toast("保存失败，请检查笔记库写入权限", false, cx);
                            cx.notify();
                        }
                    }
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
            self.focus_collapsing = true;
            if show_hint {
                let sc = mynote_core::format_shortcut_display(&self.config.shortcuts.toggle_focus);
                self.show_toast(format!("专注模式，按 Esc 或 {} 退出", sc), false, cx);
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

        if let Ok(cfg) = self.backend.set_folder_order(next) {
            self.config = cfg;
            cx.notify();
        }
    }

    pub(super) fn is_trash_view(&self) -> bool {
        self.view == "trash"
    }

    pub(super) fn filtered_notes(&self, cx: &App) -> Vec<NoteSummary> {
        let q = self.search_input.read(cx).value().trim().to_lowercase();
        let v = self.view.as_str();
        if v == "trash" {
            return self
                .trash_notes
                .iter()
                .filter(|n| {
                    q.is_empty()
                        || format!("{}\n{}\n{}", n.title, n.snippet, n.folder)
                            .to_lowercase()
                            .contains(&q)
                })
                .cloned()
                .collect();
        }
        self.notes
            .iter()
            .filter(|n| {
                if v == "pinned" && !n.pinned {
                    return false;
                }
                if v == "api" && n.source != "api" && n.source != "mcp" {
                    return false;
                }
                if let Some(f) = v.strip_prefix("f:") {
                    if n.folder != f && !n.folder.starts_with(&format!("{}/", f)) {
                        return false;
                    }
                }
                if let Some(tag) = v.strip_prefix("t:") {
                    if !n.tags.iter().any(|x| x.eq_ignore_ascii_case(tag)) {
                        return false;
                    }
                }
                if !q.is_empty() {
                    let hay = format!(
                        "{}\n{}\n{}\n{}",
                        n.title,
                        n.snippet,
                        n.folder,
                        n.tags.join(" ")
                    )
                    .to_lowercase();
                    if !hay.contains(&q) {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect()
    }

    pub(super) fn palette_matching_notes(&self, q: &str) -> Vec<NoteSummary> {
        let ql = q.to_lowercase();
        self.notes
            .iter()
            .filter(|n| {
                ql.is_empty()
                    || format!("{}\n{}\n{}", n.title, n.snippet, n.folder)
                        .to_lowercase()
                        .contains(&ql)
            })
            .take(8)
            .cloned()
            .collect()
    }

    pub(super) fn view_title(&self) -> String {
        match self.view.as_str() {
            "all" => "全部笔记".into(),
            "pinned" => "置顶".into(),
            "api" => "来自 AI / API".into(),
            "trash" => "回收站".into(),
            v if v.starts_with("f:") => v[2..].to_string(),
            v if v.starts_with("t:") => format!("#{}", &v[2..]),
            _ => "全部笔记".into(),
        }
    }

    pub(super) fn is_active_note_locked(&self) -> bool {
        self.active_note
            .as_ref()
            .map(|n| n.encrypted && !self.unlocked_passwords.contains_key(&n.id))
            .unwrap_or(false)
    }

    pub(super) fn select_note(
        &mut self,
        id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_save_sync(cx);
        self.folder_dropdown = None;
        let list = self.filtered_notes(cx);
        let old_idx = self
            .active_note
            .as_ref()
            .and_then(|cur| list.iter().position(|n| n.id == cur.id));
        let new_idx = id
            .as_deref()
            .and_then(|nid| list.iter().position(|n| n.id == nid));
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
        self.active_note = id.and_then(|nid| {
            let v = self.backend.vault.read().ok()?;
            let raw = if in_trash {
                v.get_trash_note(&nid).ok()?
            } else {
                v.get_note(&nid).ok()?
            };
            if raw.encrypted {
                if let Some(pwd) = self.unlocked_passwords.get(&raw.id).cloned() {
                    if let Ok(decrypted) = v.decrypt_note_content(&raw.id, &pwd, in_trash) {
                        return Some(decrypted);
                    }
                    // Stored password no longer matches (file changed externally) -> drop cached password
                    self.unlocked_passwords.remove(&raw.id);
                }
            }
            Some(raw)
        });
        self.active_note_base = self.active_note.clone();
        self.pending_editor_sync = false;
        self.note_switch_seq = self.note_switch_seq.wrapping_add(1);

        let is_locked = self.is_active_note_locked();
        let (title, body) = match &self.active_note {
            Some(n) if is_locked => (n.title.clone(), String::new()),
            Some(n) => (n.title.clone(), n.body.clone()),
            None => (String::new(), String::new()),
        };

        self.suppress_editor_events = true;
        self.title_input
            .update(cx, |s, cx| s.set_value(title, window, cx));
        self.body_input
            .update(cx, |s, cx| s.set_value(body, window, cx));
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
        self.sync_preview_and_stats(true, cx);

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
                this.flush_save_sync(cx);
            });
        }));
    }

    pub(super) fn flush_save_sync(&mut self, cx: &mut Context<Self>) {
        self.save_gen = self.save_gen.wrapping_add(1);
        self.preview_sync_task = None;
        self.pull_editor_draft_into_active(cx);
        if !self.saving {
            return;
        }
        self.save_task = None;
        self.saving = false;
        if self.is_trash_view() || self.is_active_note_locked() {
            return;
        }
        if let Some(ref note) = self.active_note {
            let old_rel_path = note.rel_path.clone();
            let old_title = note.title.clone();
            let id = note.id.clone();
            let input = UpdateNoteInput {
                title: Some(note.title.clone()),
                body: Some(note.body.clone()),
                ..Default::default()
            };
            let vault = self.backend.vault.write().unwrap();
            let pwd = self.unlocked_passwords.get(&id).cloned();
            if note.encrypted && pwd.is_none() {
                return;
            }
            let disk_note = vault.get_note(&id).ok();
            // Skip write if disk already holds identical content (avoids false divergence).
            let same_content = !note.encrypted
                && disk_note.as_ref().is_some_and(|disk| {
                    !disk.encrypted
                        && disk.title == note.title
                        && disk.body.replace("\r\n", "\n") == note.body.replace("\r\n", "\n")
                });
            // A remote edit or deletion during typing needs either clean 3-way merge or a conflict copy.
            let diverged = !same_content
                && self.config.linked.contains_key(&self.config.vault_path)
                && disk_note.as_ref().map_or(true, |disk| {
                    disk.updated != note.updated
                        || disk.rel_path != note.rel_path
                        || disk.encrypted != note.encrypted
                });
            let mut merged_in_place = false;
            let mut created_conflict = false;
            self.backend.mark_internal_write();
            let res = if same_content {
                Ok(disk_note.unwrap())
            } else if diverged {
                // Attempt lossless 3-way merge against the note's base snapshot when disk still exists.
                let merged_input = if !note.encrypted
                    && let Some(ref disk) = disk_note
                    && !disk.encrypted
                    && let Some(ref base) = self.active_note_base
                    && base.id == note.id
                {
                    let merged_title = if note.title == disk.title {
                        Some(note.title.clone())
                    } else if note.title == base.title {
                        Some(disk.title.clone())
                    } else if disk.title == base.title {
                        Some(note.title.clone())
                    } else {
                        None
                    };
                    let merged_body = mynote_sync::merge::three_way_merge_text(
                        &base.body,
                        &note.body,
                        &disk.body,
                    );
                    match (merged_title, merged_body) {
                        (Some(t), Some(b)) => Some(UpdateNoteInput {
                            title: Some(t),
                            body: Some(b),
                            ..Default::default()
                        }),
                        _ => None,
                    }
                } else {
                    None
                };
                if let Some(mi) = merged_input {
                    merged_in_place = true;
                    vault.update_note(&id, mi)
                } else {
                    created_conflict = true;
                    vault.create_with_password(
                        mynote_core::CreateNoteInput {
                            title: Some(format!("{}（冲突副本）", note.title)),
                            body: Some(note.body.clone()),
                            tags: Some(note.tags.clone()),
                            folder: Some(note.folder.clone()),
                            ..Default::default()
                        },
                        pwd.as_deref(),
                    )
                }
            } else if note.encrypted {
                vault.update_encrypted_note(&id, input, pwd.as_deref().unwrap())
            } else {
                vault.update_note(&id, input)
            };
            drop(vault);
            self.backend.mark_internal_write();
            if let Ok(updated) = res {
                if created_conflict {
                    if let Some(pass) = pwd {
                        self.unlocked_passwords.insert(updated.id.clone(), pass);
                    }
                    self.pending_editor_sync = true;
                    self.show_toast("文件已更改，当前编辑已另存为冲突副本", false, cx);
                } else if merged_in_place {
                    self.pending_editor_sync = true;
                    self.show_toast("已自动合并远端更改", false, cx);
                }
                let structure_changed = created_conflict
                    || merged_in_place
                    || updated.rel_path != old_rel_path
                    || updated.title != old_title;
                self.active_note_base = Some(updated.clone());
                self.active_note = Some(updated.clone());
                if !same_content {
                    self.guard.local_change(&self.config, true);
                }
                self.save_done_seq = self.save_done_seq.wrapping_add(1);
                if structure_changed {
                    self.refresh_vault_data(cx);
                } else if let Some(entry) = self.notes.iter_mut().find(|n| n.id == updated.id) {
                    // Fast O(N) in-memory metadata patch — avoids full disk directory walk on every autosave!
                    entry.title = updated.title.clone();
                    entry.updated = updated.updated;
                    entry.snippet = if updated.encrypted {
                        String::new()
                    } else {
                        updated
                            .body
                            .lines()
                            .map(str::trim)
                            .filter(|l| !l.is_empty())
                            .collect::<Vec<_>>()
                            .join(" ")
                            .chars()
                            .take(120)
                            .collect()
                    };
                    entry.tags = updated.tags.clone();
                    entry.pinned = updated.pinned;
                    entry.folder = updated.folder.clone();
                    entry.rel_path = updated.rel_path.clone();
                    entry.file_path = updated.file_path.clone();
                    self.notes.sort_by(|a, b| {
                        b.pinned
                            .cmp(&a.pinned)
                            .then_with(|| b.updated.cmp(&a.updated))
                    });
                } else {
                    self.refresh_vault_data(cx);
                }
                self.sync_preview_and_stats(false, cx);
            } else {
                self.saving = true;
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
            && self.unlocked_passwords.contains_key(&updated.id)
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
                self.unlocked_passwords.insert(note_id, pwd);
                self.unlock_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.suppress_editor_events = true;
                self.title_input
                    .update(cx, |s, cx| s.set_value(decrypted.title.clone(), window, cx));
                self.body_input
                    .update(cx, |s, cx| s.set_value(decrypted.body.clone(), window, cx));
                self.suppress_editor_events = false;
                self.active_note_base = Some(decrypted.clone());
                self.active_note = Some(decrypted);
                self.note_switch_seq = self.note_switch_seq.wrapping_add(1);
                self.sync_preview_and_stats(true, cx);
                self.show_toast("笔记已解锁", false, cx);
                cx.notify();
            }
            Err(_) => {
                self.unlock_input.update(cx, |s, cx| {
                    s.set_value("", window, cx);
                    s.focus(window, cx);
                });
                self.show_toast("密码错误，请重试", false, cx);
            }
        }
    }

    pub(super) fn lock_note(&mut self, note_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_note.as_ref().map(|n| n.id.as_str()) == Some(note_id) {
            self.flush_save_sync(cx);
        }
        self.unlocked_passwords.remove(note_id);
        if self.active_note.as_ref().map(|n| n.id.as_str()) == Some(note_id) {
            let id_owned = note_id.to_string();
            self.select_note(Some(id_owned), window, cx);
        } else {
            cx.notify();
        }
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
        let v1 = self.crypto_pass_input.read(cx).value().to_string();
        let v2 = self.crypto_confirm_input.read(cx).value().to_string();
        let v3 = self.crypto_confirm2_input.read(cx).value().to_string();

        match mode {
            CryptoDialogMode::Encrypt { note_id, .. } => {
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
                    Ok(_) => {
                        self.unlocked_passwords.remove(&note_id);
                        self.close_overlay(cx);
                        self.guard.local_change(&self.config, true);
                        self.refresh_vault_data(cx);
                        if self.active_note.as_ref().map(|n| n.id.as_str())
                            == Some(note_id.as_str())
                        {
                            self.select_note(Some(note_id), window, cx);
                        }
                        self.show_toast("笔记已加密并锁定", false, cx);
                    }
                    Err(e) => self.show_toast(format!("加密失败：{}", e), false, cx),
                }
            }
            CryptoDialogMode::DecryptRemove { note_id, .. } => {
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
                    Ok(_) => {
                        self.unlocked_passwords.remove(&note_id);
                        self.close_overlay(cx);
                        self.guard.local_change(&self.config, true);
                        self.refresh_vault_data(cx);
                        if self.active_note.as_ref().map(|n| n.id.as_str())
                            == Some(note_id.as_str())
                        {
                            self.select_note(Some(note_id), window, cx);
                        }
                        self.show_toast("已取消该笔记的加密保护", false, cx);
                    }
                    Err(e) => self.show_toast(format!("验证失败：{}", e), false, cx),
                }
            }
            CryptoDialogMode::ChangePassword { note_id, .. } => {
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
                        if self.unlocked_passwords.contains_key(&note_id) {
                            self.unlocked_passwords.insert(note_id.clone(), v2);
                        }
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
                    Err(e) => self.show_toast(format!("修改密码失败：{}", e), false, cx),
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
        self.folder_dropdown = None;
        let target_folder = folder.unwrap_or_else(|| {
            if let Some(f) = self.view.strip_prefix("f:") {
                f.to_string()
            } else {
                "收件箱".into()
            }
        });
        self.backend.mark_internal_write();
        let created = self
            .backend
            .vault
            .read()
            .unwrap()
            .create_note(CreateNoteInput {
                title,
                body,
                folder: Some(target_folder.clone()),
                ..Default::default()
            });
        if let Ok(note) = created {
            if self.view != "all" && self.view != format!("f:{}", target_folder) {
                self.view = "all".into();
            }
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
            if self.mode == EditorMode::Preview {
                self.mode = EditorMode::Edit;
            }
            self.last_created_id = Some(note.id.clone());
            self.select_note(Some(note.id), window, cx);
            self.title_input.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    pub(super) fn request_delete_note(
        &mut self,
        id: String,
        title: String,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        self.open_overlay(
            ActiveOverlay::ConfirmDelete(DeleteTarget::Note { id, title }),
            cx,
        );
    }

    pub(super) fn request_delete_folder(&mut self, path: String, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.open_overlay(ActiveOverlay::ConfirmDelete(DeleteTarget::Folder(path)), cx);
    }

    pub(super) fn request_delete_tag(&mut self, tag: String, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.open_overlay(ActiveOverlay::ConfirmDelete(DeleteTarget::Tag(tag)), cx);
    }

    pub(super) fn request_purge_note(&mut self, id: String, title: String, cx: &mut Context<Self>) {
        self.context_menu = None;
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
        self.backend.mark_internal_write();
        let res = self.backend.vault.read().unwrap().restore_note(id);
        if let Ok(note) = res {
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
            let next_trash = self.trash_notes.first().map(|n| n.id.clone());
            self.select_note(next_trash, window, cx);
            self.show_toast(
                format!(
                    "已恢复「{}」到「{}」",
                    if note.title.is_empty() {
                        "无标题"
                    } else {
                        &note.title
                    },
                    if note.folder.is_empty() {
                        "根目录"
                    } else {
                        &note.folder
                    }
                ),
                false,
                cx,
            );
        }
    }

    fn purge_trash_note(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.backend.mark_internal_write();
        let res = self.backend.vault.read().unwrap().purge_note(id);
        if let Ok(note) = res {
            self.unlocked_passwords.remove(id);
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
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
        }
    }

    fn empty_trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let trash_ids: Vec<String> = self.trash_notes.iter().map(|n| n.id.clone()).collect();
        self.backend.mark_internal_write();
        let res = self.backend.vault.read().unwrap().empty_trash();
        if let Ok(n) = res {
            for tid in trash_ids {
                self.unlocked_passwords.remove(&tid);
            }
            self.active_note = None;
            self.active_note_base = None;
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
            self.select_note(None, window, cx);
            self.show_toast(format!("已清空回收站（共 {} 篇笔记）", n), false, cx);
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
            DeleteTarget::PurgeNote { id, .. } => self.purge_trash_note(&id, window, cx),
            DeleteTarget::EmptyTrash(_) => self.empty_trash(window, cx),
            DeleteTarget::Folder(path) => self.delete_folder(&path, window, cx),
            DeleteTarget::Tag(tag) => self.delete_tag_global(&tag, window, cx),
        }
        cx.notify();
    }

    fn delete_note_by_id(&mut self, note_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let list = self.filtered_notes(cx);
        let pos = list.iter().position(|n| n.id == note_id).unwrap_or(0);
        let next_id = list
            .get(pos + 1)
            .or_else(|| pos.checked_sub(1).and_then(|p| list.get(p)))
            .map(|n| n.id.clone());
        let is_active = self.active_note.as_ref().map(|n| n.id.as_str()) == Some(note_id);
        if is_active {
            self.flush_save_sync(cx);
            if self.saving {
                return;
            }
        }

        self.backend.mark_internal_write();
        let res = self.backend.vault.read().unwrap().delete_note(note_id);
        if let Ok(note) = res {
            self.unlocked_passwords.remove(note_id);
            if is_active {
                self.active_note = None;
                self.active_note_base = None;
                self.saving = false;
            }
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
            if is_active {
                self.select_note(next_id, window, cx);
            }
            self.show_toast(
                format!(
                    "已将「{}」移入回收站",
                    if note.title.is_empty() {
                        "无标题"
                    } else {
                        &note.title
                    }
                ),
                false,
                cx,
            );
        }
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
        }
        let cur_pinned = self
            .notes
            .iter()
            .find(|n| n.id == note_id)
            .map(|n| n.pinned)
            .unwrap_or(false);
        let next_pin = !cur_pinned;
        self.backend.mark_internal_write();
        let res = self.backend.vault.read().unwrap().update_note(
            note_id,
            UpdateNoteInput {
                pinned: Some(next_pin),
                ..Default::default()
            },
        );
        if let Ok(updated) = res {
            if self.active_note.as_ref().map(|n| n.id.as_str()) == Some(note_id) {
                self.apply_active_meta_update(updated);
                self.pin_anim_seq = self.pin_anim_seq.wrapping_add(1);
            }
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
            self.show_toast(
                if next_pin {
                    "已置顶"
                } else {
                    "已取消置顶"
                },
                false,
                cx,
            );
        }
    }

    pub(super) fn add_tag_to_active(&mut self, tag: String, cx: &mut Context<Self>) {
        if self.is_trash_view() {
            return;
        }
        self.flush_save_sync(cx);
        let Some(ref note) = self.active_note else {
            return;
        };
        if note.tags.iter().any(|x| x.eq_ignore_ascii_case(&tag)) {
            return;
        }
        let id = note.id.clone();
        let mut tags = note.tags.clone();
        tags.push(tag.clone());
        self.backend.mark_internal_write();
        let res = self.backend.vault.read().unwrap().update_note(
            &id,
            UpdateNoteInput {
                tags: Some(tags),
                ..Default::default()
            },
        );
        if let Ok(updated) = res {
            self.last_added_tag = Some(tag);
            self.apply_active_meta_update(updated);
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
            cx.notify();
        }
    }

    pub(super) fn remove_tag_from_active(&mut self, tag: &str, cx: &mut Context<Self>) {
        if self.is_trash_view() {
            return;
        }
        self.flush_save_sync(cx);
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
        self.backend.mark_internal_write();
        let res = self.backend.vault.read().unwrap().update_note(
            &id,
            UpdateNoteInput {
                tags: Some(tags),
                ..Default::default()
            },
        );
        if let Ok(updated) = res {
            self.apply_active_meta_update(updated);
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
            cx.notify();
        }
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
        }
        self.backend.mark_internal_write();
        let res = self.backend.vault.read().unwrap().update_note(
            note_id,
            UpdateNoteInput {
                folder: Some(folder.clone()),
                ..Default::default()
            },
        );
        if let Ok(updated) = res {
            if self.active_note.as_ref().map(|n| n.id.as_str()) == Some(note_id) {
                self.apply_active_meta_update(updated);
                self.pin_anim_seq = self.pin_anim_seq.wrapping_add(1);
            }
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
            self.show_toast(format!("已移动到「{}」", folder), false, cx);
        }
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
            self.mode = EditorMode::Edit;
        }
        self.body_input.update(cx, |s, cx| {
            s.insert(snippet, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn open_overlay(&mut self, overlay: ActiveOverlay, cx: &mut Context<Self>) {
        self.closing_overlay = None;
        self.overlay_close_task = None;
        // Take keyboard focus away from background editor when opening non-input modals
        if matches!(
            overlay,
            ActiveOverlay::Settings(_)
                | ActiveOverlay::ConfirmDelete(_)
                | ActiveOverlay::ConfirmClose
                | ActiveOverlay::ConfirmBackup
                | ActiveOverlay::BackupExitFailed
        ) {
            self.modal_focus_pending = true;
        }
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
        self.closing_overlay = Some(prev);
        self.overlay_seq = self.overlay_seq.wrapping_add(1);
        self.overlay_close_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let _ = weak.update(cx, |this, cx| {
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
        prev.seq = self.context_menu_seq;
        self.closing_context_menu = Some(prev);
        self.context_menu_close_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(140))
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.closing_context_menu = None;
                this.context_menu_close_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.open_overlay(ActiveOverlay::Palette, cx);
        self.palette_input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub(super) fn open_quick_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.capture_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.open_overlay(ActiveOverlay::QuickCapture, cx);
        self.capture_input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub(super) fn save_quick_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.capture_input.read(cx).value().trim().to_string();
        self.close_overlay(cx);
        if raw.is_empty() {
            cx.notify();
            return;
        }
        let mut lines = raw.lines();
        let title_raw = lines
            .next()
            .unwrap_or("快速记录")
            .trim_start_matches('#')
            .trim()
            .chars()
            .take(60)
            .collect::<String>();
        let title = if title_raw.is_empty() {
            "快速记录".to_string()
        } else {
            title_raw
        };
        let body = lines.collect::<Vec<_>>().join("\n").trim().to_string();
        self.backend.mark_internal_write();
        let created = self
            .backend
            .vault
            .read()
            .unwrap()
            .create_note(CreateNoteInput {
                title: Some(title.clone()),
                body: Some(body),
                folder: Some("收件箱".into()),
                ..Default::default()
            });
        if let Ok(note) = created {
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
            self.select_note(Some(note.id), window, cx);
            self.show_toast(format!("已存入收件箱：「{}」", title), false, cx);
        }
        cx.notify();
    }

    pub(super) fn open_folder_dialog(
        &mut self,
        mode: FolderDialogMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = match &mode {
            FolderDialogMode::Create(_) => String::new(),
            FolderDialogMode::Rename(old) => old.clone(),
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
                let full_path = if parent.is_empty() || val.starts_with(&format!("{}/", parent)) {
                    val.clone()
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
                        self.show_toast(format!("已创建文件夹「{}」", f.path), false, cx);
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
                let res = self.backend.vault.read().unwrap().rename_folder(&old, &val);
                match res {
                    Ok(new_p) => {
                        self.close_overlay(cx);
                        let old_prefix = format!("f:{}/", old);
                        if self.view == format!("f:{}", old) {
                            self.view = format!("f:{}", new_p);
                        } else if let Some(rest) = self.view.strip_prefix(&old_prefix) {
                            self.view = format!("f:{}/{}", new_p, rest);
                        }
                        self.guard.local_change(&self.config, true);
                        self.refresh_vault_data(cx);
                        let active_id = self.active_note.as_ref().map(|n| n.id.clone());
                        self.select_note(active_id, window, cx);
                        self.show_toast(format!("已重命名为「{}」", new_p), false, cx);
                    }
                    Err(e) => self.show_toast(format!("重命名失败：{}", e), false, cx),
                }
            }
        }
        cx.notify();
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
                let res = self.backend.vault.read().unwrap().rename_tag(&old, &val);
                match res {
                    Ok(n) => {
                        self.close_overlay(cx);
                        if self.view == format!("t:{}", old) {
                            self.view = format!("t:{}", val);
                        }
                        self.guard.local_change(&self.config, true);
                        self.refresh_vault_data(cx);
                        let active_id = self.active_note.as_ref().map(|x| x.id.clone());
                        self.select_note(active_id, window, cx);
                        self.show_toast(
                            format!("已将 #{} 重命名为 #{}（更新 {} 篇笔记）", old, val, n),
                            false,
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
        let res = self.backend.vault.read().unwrap().delete_tag(tag);
        if let Ok(n) = res {
            if self.view == format!("t:{}", tag) {
                self.view = "all".into();
            }
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
            let active_id = self.active_note.as_ref().map(|x| x.id.clone());
            self.select_note(active_id, window, cx);
            self.show_toast(
                format!("已删除标签 #{}（影响 {} 篇笔记）", tag, n),
                false,
                cx,
            );
        }
    }

    fn delete_folder(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_save_sync(cx);
        self.backend.mark_internal_write();
        let res = self.backend.vault.read().unwrap().delete_folder(path);
        if res.is_ok() {
            if self.view == format!("f:{}", path)
                || self.view.starts_with(&format!("f:{}/", path))
            {
                self.view = "all".into();
            }
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
            let first = self.filtered_notes(cx).first().map(|n| n.id.clone());
            self.select_note(first, window, cx);
            self.show_toast(format!("已将文件夹「{}」移入回收站", path), false, cx);
        }
    }

    pub(super) fn shortcut_value(&self, field: ShortcutField) -> &str {
        let s = &self.config.shortcuts;
        match field {
            ShortcutField::QuickCapture => &s.quick_capture,
            ShortcutField::ToggleWindow => &s.toggle_window,
            ShortcutField::NewNote => &s.new_note,
            ShortcutField::OpenPalette => &s.open_palette,
            ShortcutField::CycleMode => &s.cycle_mode,
            ShortcutField::ToggleFocus => &s.toggle_focus,
            ShortcutField::OpenSettings => &s.open_settings,
            ShortcutField::SaveNow => &s.save_now,
            ShortcutField::EncryptNote => &s.encrypt_note,
            ShortcutField::NextNote => &s.next_note,
            ShortcutField::PrevNote => &s.prev_note,
        }
    }

    pub(super) fn start_recording_shortcut(
        &mut self,
        field: ShortcutField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.recording_shortcut = Some(field);
        window.focus(&self.focus_handle, cx);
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
        parts.push(k);
        let raw = parts.join("-");

        let norm = match normalize_shortcut(&raw) {
            Ok(v) => v,
            Err(e) => {
                self.recording_shortcut = None;
                self.show_toast(format!("快捷键格式无效：{}", e), false, cx);
                return;
            }
        };
        if field.is_global() && crate::backend::hotkeys::parse_global_hotkey(&norm).is_none() {
            self.recording_shortcut = None;
            self.show_toast(
                "该按键不支持作为系统全局快捷键，请换用字母/数字/Space/F1-F12",
                false,
                cx,
            );
            return;
        }

        let prev = self.config.shortcuts.clone();
        let mut next = prev.clone();
        match field {
            ShortcutField::QuickCapture => next.quick_capture = norm.clone(),
            ShortcutField::ToggleWindow => next.toggle_window = norm.clone(),
            ShortcutField::NewNote => next.new_note = norm.clone(),
            ShortcutField::OpenPalette => next.open_palette = norm.clone(),
            ShortcutField::CycleMode => next.cycle_mode = norm.clone(),
            ShortcutField::ToggleFocus => next.toggle_focus = norm.clone(),
            ShortcutField::OpenSettings => next.open_settings = norm.clone(),
            ShortcutField::SaveNow => next.save_now = norm.clone(),
            ShortcutField::EncryptNote => next.encrypt_note = norm.clone(),
            ShortcutField::NextNote => next.next_note = norm.clone(),
            ShortcutField::PrevNote => next.prev_note = norm.clone(),
        }
        self.recording_shortcut = None;
        match self.backend.update_shortcuts(next.clone()) {
            Ok(cfg) => {
                self.config = cfg;
                bind_app_shortcuts(Some(&prev), &next, cx);
                self.show_toast(
                    format!(
                        "「{}」已设为 {}",
                        field.label(),
                        mynote_core::format_shortcut_display(&norm)
                    ),
                    false,
                    cx,
                );
            }
            Err(e) => self.show_toast(format!("保存快捷键失败：{}", e), false, cx),
        }
        cx.notify();
    }

    pub(super) fn reset_shortcuts(&mut self, cx: &mut Context<Self>) {
        let prev = self.config.shortcuts.clone();
        let defaults = ShortcutConfig::default();
        if let Ok(cfg) = self.backend.update_shortcuts(defaults.clone()) {
            self.config = cfg;
            bind_app_shortcuts(Some(&prev), &defaults, cx);
            self.show_toast("已恢复全部默认快捷键", false, cx);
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
        self.pull_editor_draft_into_active(cx);
        let Some(ref mut note) = self.active_note else {
            return;
        };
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
            note.body.replace_range(marker_range, replacement);
            let new_body = note.body.clone();
            self.suppress_editor_events = true;
            self.body_input
                .update(cx, |s, cx| s.set_value(new_body, window, cx));
            self.suppress_editor_events = false;
            self.dirty_body = false;
            self.sync_preview_and_stats(true, cx);
            self.schedule_save(cx);
        }
    }

    pub(super) fn minimize_to_tray(&mut self, cx: &mut Context<Self>) {
        self.flush_save_sync(cx);
        if self.saving {
            return;
        }
        self.close_backup(false, cx);
        self.guard.pending = self.config.secure && self.config.local_path.is_none();
        self.unlocked_passwords.clear();
        self.folder_dropdown = None;
        self.overlay = ActiveOverlay::None;
        cx.notify();
        hide_current_process_window();
    }

    pub(super) fn quit_app(&mut self, cx: &mut Context<Self>) {
        self.flush_save_sync(cx);
        if self.saving {
            return;
        }
        self.folder_dropdown = None;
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
                let message=if self.config.api_enabled {format!("API 已切换到 127.0.0.1:{port}")}else{format!("端口已保存为 {port}，本地 API 仍关闭")};
                self.show_toast(message, false, cx);
            }
            Err(e) => self.show_toast(e.to_string(), false, cx),
        }
    }

    pub(super) fn pick_vault_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_save_sync(cx);
        if self.backup.busy() || self.saving {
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
                        .or_else(|| self.notes.first().map(|n| n.id.clone()));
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
        self.toast_seq = self.toast_seq.wrapping_add(1);
        self.toast_exiting = false;
        self.toast = Some(ToastState {
            message: msg.into(),
            is_api,
        });
        cx.notify();
        self.toast_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2700))
                .await;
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
        if self.guard.locked {
            return self.lock_page(window, cx);
        }
        if self.guard.quitting.is_some() || self.guard.exclusive() {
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
                        .child(if self.guard.quitting.is_some() {
                            "正在提交同步任务…"
                        } else {
                            match self.guard.running.as_ref().map(|r| &r.0) {
                                Some(crate::backend::sync::Command::Login) => "正在登录…",
                                Some(crate::backend::sync::Command::Logout) => "正在保存并退出…",
                                _ => "正在切换笔记…",
                            }
                        }),
                )
                .into_any_element();
        }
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
                self.suppress_editor_events = false;
                self.dirty_title = false;
                self.dirty_body = false;
                self.sync_preview_and_stats(true, cx);
            }
        }
        if self.modal_focus_pending {
            self.modal_focus_pending = false;
            window.focus(&self.focus_handle, cx);
        }
        v_flex()
            .key_context("MyNote")
            .track_focus(&self.focus_handle)
            .on_mouse_move(
                cx.listener(|this, _, _, _| this.guard.activity = std::time::Instant::now()),
            )
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.guard.activity = std::time::Instant::now();
                if this.recording_shortcut.is_some() {
                    this.handle_shortcut_keydown(ev, cx);
                    return;
                }
                if ev.keystroke.key.eq_ignore_ascii_case("l")
                    && (ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform)
                    && !ev.keystroke.modifiers.alt
                    && !ev.keystroke.modifiers.shift
                    && this.config.secure
                    && this.config.local_path.is_none()
                {
                    cx.stop_propagation();
                    this.lock_vault(window, cx);
                    return;
                }
                let k = ev.keystroke.key.to_lowercase();
                let no_mods = !ev.keystroke.modifiers.control
                    && !ev.keystroke.modifiers.alt
                    && !ev.keystroke.modifiers.shift
                    && !ev.keystroke.modifiers.platform;

                // Esc closes any active dropdown, context menu, modal overlay, or focus mode
                // even when keyboard focus is inside a child Input/Textarea.
                if k == "escape" && no_mods {
                    if this.folder_dropdown.is_some() {
                        this.close_folder_dropdown(cx);
                        window.prevent_default();
                        cx.stop_propagation();
                        return;
                    }
                    if this.context_menu.is_some() {
                        this.close_context_menu(cx);
                        window.prevent_default();
                        cx.stop_propagation();
                        return;
                    }
                    if this.overlay != ActiveOverlay::None {
                        this.close_overlay(cx);
                        window.prevent_default();
                        cx.stop_propagation();
                        return;
                    }
                    if this.focus_mode {
                        this.toggle_focus_mode(false, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                        return;
                    }
                }

                // Enter confirms non-input confirmation dialogs immediately.
                if k == "enter" && no_mods {
                    match &this.overlay {
                        ActiveOverlay::ConfirmDelete(_) => {
                            this.confirm_delete(window, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                        ActiveOverlay::ConfirmClose => {
                            this.minimize_to_tray(cx);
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
                if k == "enter" && no_mods {
                    match &this.overlay {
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
                this.create_new_note(None, None, None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenPalette, window, cx| {
                if matches!(this.overlay, ActiveOverlay::Palette) {
                    this.close_overlay(cx);
                } else {
                    this.open_palette(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenQuickCapture, window, cx| {
                this.open_quick_capture(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CycleEditorMode, _, cx| {
                let next = match this.mode {
                    EditorMode::Edit => EditorMode::Split,
                    EditorMode::Split => EditorMode::Preview,
                    EditorMode::Preview => EditorMode::Edit,
                };
                this.set_editor_mode(next, cx);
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
            .on_action(cx.listener(|this, _: &DismissOverlay, _, cx| {
                if this.recording_shortcut.is_some() {
                    this.recording_shortcut = None;
                    cx.notify();
                } else if this.folder_dropdown.is_some() {
                    this.close_folder_dropdown(cx);
                } else if this.context_menu.is_some() {
                    this.close_context_menu(cx);
                } else if this.overlay != ActiveOverlay::None {
                    this.close_overlay(cx);
                } else if this.focus_mode {
                    this.toggle_focus_mode(false, cx);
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
                            .h_full()
                            .flex_shrink_0()
                            .overflow_hidden()
                            .child(self.render_sidebar(cx))
                            .child(self.render_note_list(cx));
                        let total_w = 536.0_f32; // 232px sidebar + 304px note list
                        if self.focus_collapsing {
                            let panels_anim_id: SharedString =
                                format!("focus-out-{}", self.focus_anim_seq).into();
                            s.child(
                                panels.with_animation(
                                    panels_anim_id,
                                    Animation::new(Duration::from_millis(240))
                                        .with_easing(ease_out_cubic),
                                    move |el, d| {
                                        let k = 1.0 - d;
                                        el.w(px(total_w * k)).opacity(k)
                                    },
                                ),
                            )
                        } else if self.focus_anim_seq > 0 {
                            let panels_anim_id: SharedString =
                                format!("focus-in-{}", self.focus_anim_seq).into();
                            s.child(
                                panels.with_animation(
                                    panels_anim_id,
                                    Animation::new(Duration::from_millis(240))
                                        .with_easing(ease_out_cubic),
                                    move |el, d| el.w(px(total_w * d)).opacity(d),
                                ),
                            )
                        } else {
                            s.child(panels.w(px(total_w)))
                        }
                    })
                    .child(self.render_editor(cx)),
            )
            .children(self.render_context_menu(window, cx))
            .children(self.render_folder_dropdown(window, cx))
            .children(self.render_overlay(window, cx))
            .when_some(self.toast.clone(), |s, toast| {
                let toast_anim_id: SharedString = format!("toast-anim-{}", self.toast_seq).into();
                let exiting = self.toast_exiting;
                s.child(
                    deferred(
                        div()
                            .absolute()
                            .bottom(px(40.))
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .px(px(14.))
                                    .py(px(8.))
                                    .rounded(px(9.))
                                    .bg(t::bg4())
                                    .border_1()
                                    .border_color(if toast.is_api { t::teal() } else { t::line2() })
                                    .text_size(px(12.5))
                                    .text_color(t::fg())
                                    .child(toast.message)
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
                    .with_priority(30),
                )
            })
            .into_any_element()
    }
}
