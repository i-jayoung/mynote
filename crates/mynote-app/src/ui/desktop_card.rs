//! Floating desktop note cards: independent GPUI borderless popup windows with
//! smooth right-edge vertical docking, right-drag vertical positioning, left-click
//! expand back to remembered coordinates, pin-to-stay-open, and inline per-note
//! encryption / decryption / unlocking — natively supported on Windows and macOS.

use super::editor::SmoothCaretOverlay;
use super::helpers::Pressable as _;
use super::helpers::{FormInput, ease_out_cubic};
use crate::backend::card_window::{
    DesktopRect, NativeCardWindow, active_work_area, is_mouse_button_down,
};
use crate::backend::{AppBackend, AuthRateLimiter, CardToMainAction};
use crate::theme as t;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, FocusHandle,
    Focusable, Global, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity,
    Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point, px,
    size,
};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as LucideIcon;
use mynote_core::{CreateNoteInput, DesktopCardState, Note, VaultEvent};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DEFAULT_CARD_W: f32 = 368.0;
const DEFAULT_CARD_H: f32 = 324.0;
const MIN_CARD_W: f32 = 296.0;
const MIN_CARD_H: f32 = 268.0;
const MAX_CARD_W: f32 = 680.0;
const MAX_CARD_H: f32 = 580.0;
const DOCK_W: f32 = 36.0;
const DOCK_MIN_H: f32 = 88.0;
const DOCK_MAX_H: f32 = 216.0;
const DOCK_GAP: f32 = 10.0;
const DOCK_OUT_MS: f32 = 125.0;
const DOCK_IN_MS: f32 = 165.0;
const EXPAND_OUT_MS: f32 = 75.0;
const EXPAND_IN_MS: f32 = 190.0;
const ANIM_FRAME_MS: u64 = 8;

/// A single missing sample or a transient boundary crossing during a
/// redraw must not clear the highlight under a stationary pointer.
fn confirmed_dock_exit(previous_outside: &mut bool, inside: Option<bool>) -> bool {
    let outside = inside == Some(false);
    let confirmed = *previous_outside && outside;
    *previous_outside = outside;
    confirmed
}

fn ease_in_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardTransition {
    Idle,
    DockingOut,
    DockingIn,
    ExpandingOut,
    ExpandingIn,
}

impl CardTransition {
    fn opacity(self, elapsed_ms: f32, from: f32) -> f32 {
        let (duration, incoming) = match self {
            Self::Idle => return 1.,
            Self::DockingOut => (DOCK_OUT_MS, false),
            Self::DockingIn => (DOCK_IN_MS, true),
            Self::ExpandingOut => (EXPAND_OUT_MS, false),
            Self::ExpandingIn => (EXPAND_IN_MS, true),
        };
        let p = (elapsed_ms / duration).clamp(0., 1.);
        if incoming {
            from + (1. - from) * ease_out_cubic(p)
        } else {
            from * (1. - ease_in_cubic(p))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardMode {
    Expanded,
    DockedRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardCryptoPanel {
    None,
    Encrypt,
    UnlockedActions,
    DecryptRemove,
}

#[derive(Debug, Clone, Copy)]
enum DragKind {
    MoveExpanded {
        start_cursor: (f32, f32),
        start_rect: DesktopRect,
    },
    ResizeExpanded {
        start_cursor: (f32, f32),
        start_rect: DesktopRect,
    },
    MoveDockY {
        start_cursor_y: f32,
        start_dock_y: f32,
        dock_h: f32,
    },
}

struct ManagedCard {
    card_id: u64,
    root: std::path::PathBuf,
    note_id: Option<String>,
    window: AnyWindowHandle,
    view: WeakEntity<DesktopCardView>,
    expanded_rect: DesktopRect,
    dock_y: f32,
    dock_h: f32,
    pinned: bool,
    docked: bool,
}

#[derive(Default)]
pub struct DesktopCardManager {
    next_id: u64,
    restore_epoch: u64,
    cards: HashMap<u64, ManagedCard>,
    opening_cards: HashMap<u64, (std::path::PathBuf, Option<String>)>,
    main_window: Option<(AnyWindowHandle, WeakEntity<super::MyNoteApp>)>,
    // When a forced lock coincides with a failed write, keep only ciphertext
    // until this vault is unlocked. Never write an older draft over a live note.
    pending_drafts: Vec<LockedDraft>,
}

struct LockedDraft {
    vault_id: String,
    data: Vec<u8>,
}

impl LockedDraft {
    fn seal(
        vault: &mynote_core::Vault,
        title: &str,
        body: &str,
        password: Option<&str>,
    ) -> anyhow::Result<Self> {
        let protected = password
            .map(|p| mynote_core::encrypt_note_body(body, p))
            .transpose()?;
        let data = zeroize::Zeroizing::new(serde_json::to_vec(&(
            title,
            protected.as_deref().unwrap_or(body),
        ))?);
        vault.with_keys(|k| {
            Ok(Self {
                vault_id: k.header.id.clone(),
                data: k.seal("desktop-card-draft", &k.header.id, &data)?,
            })
        })
    }

    fn restore(&self, vault: &mut mynote_core::Vault) -> anyhow::Result<Note> {
        let data = vault.with_keys(|k| {
            anyhow::ensure!(k.header.id == self.vault_id, "草稿属于另一个笔记库");
            k.open("desktop-card-draft", &self.vault_id, &self.data)
        })?;
        let (title, body): (String, String) = serde_json::from_slice(&data)?;
        vault.create_note(CreateNoteInput {
            title: Some(format!("恢复的卡片草稿 · {title}")),
            body: Some(body),
            ..Default::default()
        })
    }
}

impl Global for DesktopCardManager {}

impl DesktopCardManager {
    pub fn init(cx: &mut App) {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
    }

    pub fn register_main_window(
        window: AnyWindowHandle,
        app: WeakEntity<super::MyNoteApp>,
        cx: &mut App,
    ) {
        Self::init(cx);
        cx.global_mut::<Self>().main_window = Some((window, app));
    }

    pub fn request_quit(cx: &mut App) {
        let main = cx.try_global::<Self>().and_then(|m| m.main_window.clone());
        if let Some((_, app)) = main
            && app.update(cx, |a, c| a.quit_app(c)).is_ok()
        {
            return;
        }
        cx.quit();
    }

    pub fn open_note_in_main(note_id: String, force_reload: bool, cx: &mut App) {
        let target = cx.try_global::<Self>().and_then(|m| m.main_window.clone());
        if let Some((win, weak_app)) = target {
            cx.spawn(async move |cx| {
                cx.update(|cx| {
                    let _ = win.update(cx, |_, window, cx| {
                        let _ = weak_app.update(cx, |app, cx| {
                            app.open_note_from_card(note_id, force_reload, window, cx);
                        });
                    });
                });
            })
            .detach();
        }
    }

    // Card and editor share one UI thread. Publish protection changes directly
    // instead of leaving a readable list entry until the next watcher poll.
    fn main_ready_for_protection(id: &str, cx: &App) -> bool {
        let Some((_, weak)) = cx.try_global::<Self>().and_then(|m| m.main_window.as_ref()) else {
            return true;
        };
        let Some(view) = weak.upgrade() else {
            return true;
        };
        let app = view.read(cx);
        !app.guard.locked
            && !app.guard.exclusive()
            && !app.batch_busy
            && !app.todos.busy
            && !app.has_task_draft(id)
            && !app.side_pending(id)
            && !(app.active_note.as_ref().is_some_and(|n| n.id == id)
                && (app.saving || app.save_inflight.is_some()))
    }

    pub(super) fn publish_protection(backend: &Arc<AppBackend>, updated: Note, cx: &mut App) {
        Self::update_main_protection(backend, true, cx, |app, w, c| {
            app.apply_note_protection(updated, w, c)
        });
    }

    fn update_main_protection(
        backend: &Arc<AppBackend>,
        immediate_sync: bool,
        cx: &mut App,
        apply: impl FnOnce(&mut super::MyNoteApp, &mut Window, &mut Context<super::MyNoteApp>),
    ) {
        let target = cx.try_global::<Self>().and_then(|m| m.main_window.clone());
        if let Some((win, weak)) = target
            && let Ok(Ok(())) = win.update(cx, |_, w, c| {
                weak.update(c, |app, c| {
                    if Arc::ptr_eq(backend, &app.backend) && !app.guard.locked {
                        apply(app, w, c);
                    }
                })
            })
        {
            return;
        }
        let _ = backend.card_action_tx.send(CardToMainAction::VaultMutated {
            updated: None,
            immediate_sync,
        });
    }

    fn notify_main_registry_changed(cx: &mut App, message: Option<&'static str>) {
        let target = cx.try_global::<Self>().and_then(|m| m.main_window.clone());
        if let Some((win, weak_app)) = target {
            cx.spawn(async move |cx| {
                cx.update(|cx| {
                    let _ = win.update(cx, |_, _, cx| {
                        let _ = weak_app.update(cx, |app, cx| {
                            if let Some(message) = message {
                                app.show_toast(message, false, cx);
                            } else {
                                cx.notify();
                            }
                        });
                    });
                });
            })
            .detach();
        }
    }

    pub fn is_note_open(note_id: &str, cx: &App) -> bool {
        cx.try_global::<Self>()
            .map(|m| {
                m.cards
                    .values()
                    .any(|c| c.note_id.as_deref() == Some(note_id))
                    || m.opening_cards
                        .values()
                        .any(|(_, id)| id.as_deref() == Some(note_id))
            })
            .unwrap_or(false)
    }

    /// Toggles a note's desktop card from the main app note list pin button.
    /// Returns `true` if opened/pinned onto desktop, `false` if removed from desktop.
    pub fn toggle_note(backend: Arc<AppBackend>, note_id: String, cx: &mut App) -> bool {
        Self::init(cx);
        let existing = cx
            .global::<Self>()
            .cards
            .values()
            .find(|c| c.note_id.as_deref() == Some(note_id.as_str()))
            .map(|c| (c.card_id, c.window));
        if let Some((card_id, win)) = existing {
            let _ = win.update(cx, |_, window, _| {
                window.remove_window();
            });
            Self::unregister_card(card_id, &backend, cx);
            return false;
        }
        let pending = cx
            .global::<Self>()
            .opening_cards
            .iter()
            .find(|(_, (_, id))| id.as_ref() == Some(&note_id))
            .map(|(key, _)| *key);
        if let Some(key) = pending
            && let Some((root, _)) = cx.global_mut::<Self>().opening_cards.remove(&key)
        {
            backend.save_desktop_card(&root, &note_id, None);
            Self::sync_open_ids(&backend, cx);
            return false;
        }
        Self::open_or_focus_note(backend, Some(note_id), None, true, cx);
        true
    }

    /// Opens an existing note as a desktop card, or expands & focuses it if already open.
    pub fn open_note_and_focus(backend: Arc<AppBackend>, note_id: String, cx: &mut App) {
        Self::init(cx);
        Self::open_or_focus_note(backend, Some(note_id), None, true, cx);
    }

    /// Triggered by the global desktop-card shortcut (default Ctrl+Alt+W / ⌃⌥W).
    /// Reuses an existing untouched draft card if one exists; otherwise opens a fresh card.
    pub fn summon_from_hotkey(backend: Arc<AppBackend>, cx: &mut App) {
        Self::init(cx);
        let mgr = cx.global::<Self>();
        if mgr.opening_cards.values().any(|(_, id)| id.is_none()) {
            return;
        }
        let existing_draft = mgr
            .cards
            .values()
            .find(|c| c.note_id.is_none())
            .map(|c| (c.window, c.view.clone()));
        if let Some((win, view)) = existing_draft {
            let _ = win.update(cx, |_, window, cx| {
                let _ = view.update(cx, |card, cx| {
                    card.expand_and_focus(window, cx);
                });
            });
            return;
        }
        Self::open_or_focus_note(backend, None, None, false, cx);
    }

    pub(super) fn defer_restore(backend: Arc<AppBackend>, cx: &mut App) {
        let epoch = cx.global::<Self>().restore_epoch;
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(Duration::from_millis(140))
                .await;
            cx.update(|cx| {
                if cx.global::<Self>().restore_epoch == epoch {
                    Self::restore_persisted(backend, cx);
                }
            });
        })
        .detach();
    }

    /// Restores persisted desktop cards from `AppConfig` on startup (or after vault unlock).
    /// Validates note IDs off the UI thread so startup and unlock never block rendering.
    pub(super) fn apply_synced_cards(
        backend: Arc<AppBackend>,
        previous: &[DesktopCardState],
        cx: &mut App,
    ) {
        Self::init(cx);
        let (root, current) = {
            let cfg = backend.config.read().unwrap();
            (cfg.vault_path.clone(), cfg.desktop_cards.clone())
        };
        // Reopen only changed cards. Leave new, unsaved and unrelated windows alone.
        let changed = |id: &str| {
            previous
                .iter()
                .any(|old| old.note_id == id && !current.contains(old))
        };
        let mgr = cx.global_mut::<Self>();
        mgr.restore_epoch = mgr.restore_epoch.wrapping_add(1);
        mgr.opening_cards
            .retain(|_, (path, id)| path != &root || !id.as_deref().is_some_and(changed));
        let mut windows = Vec::new();
        mgr.cards.retain(|_, card| {
            if card.root == root && card.note_id.as_deref().is_some_and(changed) {
                windows.push(card.window);
                false
            } else {
                true
            }
        });
        for handle in windows {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        Self::sync_open_ids(&backend, cx);
        Self::restore_persisted(backend, cx);
    }

    pub fn restore_persisted(backend: Arc<AppBackend>, cx: &mut App) {
        Self::init(cx);
        match backend.vault.try_read() {
            Err(std::sync::TryLockError::WouldBlock) => {
                return Self::defer_restore(backend.clone(), cx);
            }
            Ok(v) if !v.locked() => (),
            _ => return,
        }
        Self::retry_drafts(&backend, cx);
        let (root, saved) = {
            let cfg = backend.config.read().unwrap();
            (cfg.vault_path.clone(), cfg.desktop_cards.clone())
        };
        if saved.is_empty() {
            return;
        }
        let epoch = cx.global::<Self>().restore_epoch;
        let check_backend = backend.clone();
        let check_root = root.clone();
        cx.spawn(async move |cx| {
            let valid_ids = cx
                .background_executor()
                .spawn(async move {
                    let mut ids = HashSet::new();
                    let Ok(vault) = check_backend.vault.read() else {
                        return ids;
                    };
                    if vault.root() != check_root || vault.locked() {
                        return ids;
                    }
                    for st in &saved {
                        if vault.get_note(&st.note_id).is_ok() {
                            ids.insert(st.note_id.clone());
                        }
                    }
                    ids
                })
                .await;
            cx.update(|cx| {
                if cx.global::<Self>().restore_epoch != epoch {
                    return;
                }
                match backend.vault.try_read() {
                    Err(std::sync::TryLockError::WouldBlock) => {
                        return Self::defer_restore(backend.clone(), cx);
                    }
                    Ok(v) if v.root() == root && !v.locked() => (),
                    _ => return,
                }
                // A close during validation takes precedence over the startup snapshot.
                let current = {
                    let cfg = backend.config.read().unwrap();
                    if cfg.vault_path != root {
                        return;
                    }
                    cfg.desktop_cards.clone()
                };
                for st in current {
                    if !valid_ids.contains(&st.note_id) {
                        continue;
                    }
                    if Self::is_note_open(&st.note_id, cx) {
                        continue;
                    }
                    Self::open_or_focus_note(
                        backend.clone(),
                        Some(st.note_id.clone()),
                        Some(st),
                        false,
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    fn retry_drafts(backend: &AppBackend, cx: &mut App) {
        let mgr = cx.global_mut::<Self>();
        if mgr.pending_drafts.is_empty() {
            return;
        }
        let mut vault = backend.vault.write().unwrap();
        mgr.pending_drafts.retain(|draft| {
            if draft.restore(&mut vault).is_err() {
                return true;
            }
            let _ = backend.card_action_tx.send(CardToMainAction::VaultMutated {
                updated: None,
                immediate_sync: true,
            });
            false
        });
    }

    pub(super) fn protect_unsaved(backend: &AppBackend, cx: &mut App) {
        let Some(mgr) = cx.try_global::<Self>() else {
            return;
        };
        let cards: Vec<_> = mgr.cards.values().map(|c| c.view.clone()).collect();
        for view in cards {
            let draft = view.update(cx, |card, cx| {
                if !card.dirty {
                    return None;
                }
                let password = if card.encrypted {
                    Some(backend.unlocked_password(card.note_id.as_deref()?)?)
                } else {
                    None
                };
                LockedDraft::seal(
                    &backend.vault.read().unwrap(),
                    &card.title_input.read(cx).value(),
                    &card.body_input.read(cx).value(),
                    password.as_deref(),
                )
                .ok()
            });
            if let Ok(Some(draft)) = draft {
                cx.global_mut::<Self>().pending_drafts.push(draft);
            }
        }
    }

    pub(super) fn drafts_pending(backend: &AppBackend, cx: &mut App) -> bool {
        Self::retry_drafts(backend, cx);
        !cx.global::<Self>().pending_drafts.is_empty()
    }

    /// Commit pending edits before a backup, lock, vault switch or shutdown. Updating
    /// a card can mutate the registry, so never hold a registry borrow across it.
    pub(super) fn flush_pending(cx: &mut App) -> Result<bool, ()> {
        let Some(mgr) = cx.try_global::<Self>() else {
            return Ok(false);
        };
        let cards: Vec<_> = mgr.cards.values().map(|c| c.view.clone()).collect();
        let mut wrote = false;
        for view in cards {
            if let Ok((saved, dirty)) =
                view.update(cx, |card, cx| (card.flush_save(cx), card.dirty))
            {
                if dirty {
                    return Err(());
                }
                wrote |= saved;
            }
        }
        Ok(wrote)
    }

    /// Closes all floating desktop cards (e.g. when locking secure vault or switching vaults).
    pub fn close_all(backend: &Arc<AppBackend>, cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        let handles: Vec<AnyWindowHandle> = {
            let mgr = cx.global_mut::<Self>();
            mgr.restore_epoch = mgr.restore_epoch.wrapping_add(1);
            mgr.opening_cards.clear();
            mgr.cards.drain().map(|(_, c)| c.window).collect()
        };
        for win in handles {
            let _ = win.update(cx, |_, window, _| {
                window.remove_window();
            });
        }
        if let Ok(mut g) = backend.open_card_note_ids.write() {
            g.clear();
        }
        let _ = backend
            .card_action_tx
            .send(CardToMainAction::CardRegistryChanged);
        Self::notify_main_registry_changed(cx, None);
    }

    /// Propagates vault changes (edits, encryption, deletions) from the main window or sync
    /// into any matching open desktop cards.
    pub fn sync_from_vault_event(ev: &VaultEvent, cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        let targets: Vec<(AnyWindowHandle, WeakEntity<DesktopCardView>)> = cx
            .global::<Self>()
            .cards
            .values()
            .filter(|c| match (&ev.note_id, &c.note_id) {
                (Some(ev_id), Some(cid)) => ev_id == cid,
                (None, Some(_)) => true,
                _ => false,
            })
            .map(|c| (c.window, c.view.clone()))
            .collect();

        for (win, view) in targets {
            let _ = win.update(cx, |_, window, cx| {
                let _ = view.update(cx, |card, cx| {
                    card.reload_from_vault(window, cx);
                });
            });
        }
    }

    /// Refreshes a specific note's desktop card (for example right after main window unlock/lock).
    pub fn sync_note(note_id: &str, cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        let target = cx
            .global::<Self>()
            .cards
            .values()
            .find(|c| c.note_id.as_deref() == Some(note_id))
            .map(|c| (c.window, c.view.clone()));
        if let Some((win, view)) = target {
            let _ = win.update(cx, |_, window, cx| {
                let _ = view.update(cx, |card, cx| {
                    card.reload_from_vault(window, cx);
                });
            });
        }
    }

    fn open_or_focus_note(
        backend: Arc<AppBackend>,
        note_id: Option<String>,
        restored: Option<DesktopCardState>,
        focus_on_open: bool,
        cx: &mut App,
    ) {
        if let Some(ref nid) = note_id {
            let mgr = cx.global::<Self>();
            if mgr
                .opening_cards
                .values()
                .any(|(_, id)| id.as_deref() == Some(nid.as_str()))
            {
                return;
            }
            let existing = mgr
                .cards
                .values()
                .find(|c| c.note_id.as_deref() == Some(nid.as_str()))
                .map(|c| (c.window, c.view.clone()));
            if let Some((win, view)) = existing {
                let focused = win
                    .update(cx, |_, window, cx| {
                        view.update(cx, |card, cx| card.expand_and_focus(window, cx))
                    })
                    .is_ok_and(|result| result.is_ok());
                if focus_on_open {
                    Self::notify_main_registry_changed(
                        cx,
                        Some(if focused {
                            "已聚焦桌面卡片"
                        } else {
                            "无法聚焦桌面卡片"
                        }),
                    );
                }
                return;
            }
        }

        let work = active_work_area();
        let root = backend.config.read().unwrap().vault_path.clone();
        let (card_id, card_count, occupied_slots) = {
            let mgr = cx.global_mut::<Self>();
            mgr.next_id += 1;
            let cid = mgr.next_id;
            mgr.opening_cards
                .insert(cid, (root.clone(), note_id.clone()));
            let slots: Vec<(f32, f32)> = mgr.cards.values().map(|c| (c.dock_y, c.dock_h)).collect();
            (
                cid,
                mgr.cards.len() + mgr.opening_cards.len().saturating_sub(1),
                slots,
            )
        };

        let initial_note: Option<Note> = note_id.as_deref().and_then(|nid| {
            let vault = backend.vault.read().unwrap();
            if vault.root() != root || vault.locked() {
                return None;
            }
            let mut raw = vault.get_note(nid).ok()?;
            if raw.encrypted {
                if let Some(cached) = backend.cached_decrypted_body(nid, raw.updated) {
                    raw.body = cached;
                    return Some(raw);
                }
                if let Some(pwd) = backend.unlocked_password(nid) {
                    if let Ok(dec) = vault.decrypt_note_content(nid, &pwd, false) {
                        backend.cache_decrypted_body(nid, dec.updated, dec.body.clone());
                        return Some(dec);
                    }
                    backend.remove_unlocked_password(nid);
                }
            }
            Some(raw)
        });

        if note_id.is_some() && initial_note.is_none() {
            cx.global_mut::<Self>().opening_cards.remove(&card_id);
            if focus_on_open {
                Self::notify_main_registry_changed(cx, Some("无法读取笔记，未钉到桌面"));
            }
            return;
        }

        let preview_title = initial_note
            .as_ref()
            .map(|n| derive_display_title(&n.title, &n.body, n.encrypted))
            .unwrap_or_else(|| "新便签".to_string());
        let dock_h = compute_dock_height(&preview_title);

        let (expanded_rect, dock_y, pinned, start_docked) = if let Some(st) = restored {
            let rect = DesktopRect::new(
                st.x,
                st.y,
                st.width.clamp(MIN_CARD_W, MAX_CARD_W),
                st.height.clamp(MIN_CARD_H, MAX_CARD_H),
            )
            .clamp_into(work, 12.0);
            let dy = fit_dock_y(work, st.dock_y, dock_h, &occupied_slots);
            (rect, dy, st.pinned, st.docked)
        } else {
            let cascade = ((card_count % 5) as f32) * 26.0;
            let raw_x = work.right() - DEFAULT_CARD_W - 64.0 - cascade;
            let raw_y = work.y + 84.0 + cascade;
            let rect = DesktopRect::new(raw_x, raw_y, DEFAULT_CARD_W, DEFAULT_CARD_H)
                .clamp_into(work, 14.0);
            let dy = compute_non_overlapping_dock_y(work, dock_h, &occupied_slots);
            (rect, dy, false, false)
        };

        if focus_on_open && let Some(id) = &note_id {
            backend.save_desktop_card(
                &root,
                id,
                Some(DesktopCardState {
                    note_id: id.clone(),
                    x: expanded_rect.x,
                    y: expanded_rect.y,
                    width: expanded_rect.w,
                    height: expanded_rect.h,
                    dock_y,
                    pinned,
                    docked: start_docked,
                }),
            );
        }
        let init_frame = if start_docked {
            DesktopRect::new(work.right() - DOCK_W, dock_y, DOCK_W, dock_h)
        } else {
            expanded_rect
        };

        let bounds = Bounds {
            origin: point(px(init_frame.x), px(init_frame.y)),
            size: size(px(init_frame.w), px(init_frame.h)),
        };

        let should_focus = !start_docked && (focus_on_open || note_id.is_none());
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            focus: false,
            show: false,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };

        let backend_for_open = backend.clone();
        let note_id_for_reg = note_id.clone();
        let open_task = cx.open_window(opts, move |window, cx| {
            let cancelled = cx
                .global_mut::<DesktopCardManager>()
                .opening_cards
                .remove(&card_id)
                .is_none()
                || backend_for_open.config.read().unwrap().vault_path != root;
            let occupied = DesktopCardManager::other_dock_slots(card_id, cx);
            let dock_y = fit_dock_y(work, dock_y, dock_h, &occupied);
            let view = cx.new(|cx| {
                DesktopCardView::new(
                    card_id,
                    backend_for_open.clone(),
                    if cancelled { None } else { initial_note },
                    expanded_rect,
                    dock_y,
                    pinned,
                    start_docked,
                    should_focus,
                    cancelled,
                    window,
                    cx,
                )
            });
            // A vault switch can cancel an opening card before the OS creates its window.
            if cancelled {
                window.remove_window();
                return view;
            }
            let weak_view = view.downgrade();
            let win_handle = window.window_handle();
            {
                let mgr = cx.global_mut::<DesktopCardManager>();
                mgr.cards.insert(
                    card_id,
                    ManagedCard {
                        card_id,
                        root,
                        note_id: note_id_for_reg,
                        window: win_handle,
                        view: weak_view,
                        expanded_rect,
                        dock_y,
                        dock_h,
                        pinned,
                        docked: start_docked,
                    },
                );
            }
            DesktopCardManager::persist_card(card_id, &backend_for_open, cx);
            if focus_on_open {
                Self::notify_main_registry_changed(cx, Some("已钉到桌面"));
            }
            // Return DesktopCardView directly (without gpui_component::Root) so the window
            // surface stays 100% alpha-transparent outside our rounded corners on Windows & macOS.
            view
        });

        cx.spawn(async move |cx| {
            if let Err(err) = open_task.await {
                eprintln!("[MyNote] Failed to open desktop card window: {err:?}");
                cx.update(|cx| {
                    if cx.has_global::<DesktopCardManager>()
                        && let Some((root, id)) = cx
                            .global_mut::<DesktopCardManager>()
                            .opening_cards
                            .remove(&card_id)
                        && focus_on_open
                    {
                        if let Some(id) = id {
                            backend.save_desktop_card(&root, &id, None);
                        }
                        Self::notify_main_registry_changed(cx, Some("打开桌面卡片失败"));
                    }
                });
            }
        })
        .detach();
    }

    fn unregister_card(card_id: u64, backend: &Arc<AppBackend>, cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        let Some(card) = cx.global_mut::<Self>().cards.remove(&card_id) else {
            return;
        };
        if let Some(id) = card.note_id {
            backend.save_desktop_card(&card.root, &id, None);
        }
        Self::sync_open_ids(backend, cx);
    }

    fn sync_open_ids(backend: &Arc<AppBackend>, cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        let ids: HashSet<String> = cx
            .global::<Self>()
            .cards
            .values()
            .filter_map(|c| c.note_id.clone())
            .collect();
        if let Ok(mut g) = backend.open_card_note_ids.write() {
            *g = ids;
        }
        let _ = backend
            .card_action_tx
            .send(CardToMainAction::CardRegistryChanged);
        Self::notify_main_registry_changed(cx, None);
    }

    fn persist_card(card_id: u64, backend: &Arc<AppBackend>, cx: &mut App) {
        let Some(c) = cx.global::<Self>().cards.get(&card_id) else {
            return;
        };
        if let Some(nid) = &c.note_id {
            backend.save_desktop_card(
                &c.root,
                nid,
                Some(DesktopCardState {
                    note_id: nid.clone(),
                    x: c.expanded_rect.x,
                    y: c.expanded_rect.y,
                    width: c.expanded_rect.w,
                    height: c.expanded_rect.h,
                    dock_y: c.dock_y,
                    pinned: c.pinned,
                    docked: c.docked,
                }),
            );
        }
        Self::sync_open_ids(backend, cx);
    }

    fn other_dock_slots(exclude_card_id: u64, cx: &App) -> Vec<(f32, f32)> {
        cx.try_global::<Self>()
            .map(|m| {
                m.cards
                    .values()
                    .filter(|c| c.card_id != exclude_card_id)
                    .map(|c| (c.dock_y, c.dock_h))
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn fit_dock_y(area: DesktopRect, preferred: f32, height: f32, occupied: &[(f32, f32)]) -> f32 {
    let top = area.y + 10.0;
    let y = preferred.clamp(top, (area.bottom() - height - 10.0).max(top));
    if occupied
        .iter()
        .any(|&(oy, oh)| y < oy + oh + DOCK_GAP && y + height + DOCK_GAP > oy)
    {
        compute_non_overlapping_dock_y(area, height, occupied)
    } else {
        y
    }
}

fn compute_non_overlapping_dock_y(area: DesktopRect, tab_h: f32, occupied: &[(f32, f32)]) -> f32 {
    let min_y = area.y + 72.0;
    let max_y = (area.bottom() - tab_h - 14.0).max(min_y);
    let mut candidate = min_y;
    for _ in 0..32 {
        let overlaps = occupied
            .iter()
            .any(|&(oy, oh)| candidate < oy + oh + DOCK_GAP && candidate + tab_h + DOCK_GAP > oy);
        if !overlaps {
            return candidate.clamp(min_y, max_y);
        }
        // Jump just below the conflicting slot
        if let Some(&(_, _)) = occupied
            .iter()
            .find(|&&(oy, oh)| candidate < oy + oh + DOCK_GAP && candidate + tab_h + DOCK_GAP > oy)
        {
            let next_y = occupied
                .iter()
                .filter(|&&(oy, oh)| {
                    candidate < oy + oh + DOCK_GAP && candidate + tab_h + DOCK_GAP > oy
                })
                .map(|&(oy, oh)| oy + oh + DOCK_GAP)
                .fold(candidate + 24.0, f32::max);
            if next_y > max_y {
                break;
            }
            candidate = next_y;
        } else {
            break;
        }
    }
    // Fallback: stagger neatly if screen is packed
    let fallback = min_y + ((occupied.len() as f32 * 36.0) % (max_y - min_y).max(1.0));
    fallback.clamp(min_y, max_y)
}

fn derive_display_title(title: &str, body: &str, encrypted: bool) -> String {
    let t = title.trim();
    if !t.is_empty() {
        return t.to_string();
    }
    if !encrypted
        && let Some(line) = body
            .lines()
            .map(|l| l.trim_start_matches('#').trim())
            .find(|l| !l.is_empty())
    {
        return line.chars().take(18).collect();
    }
    "新便签".to_string()
}

fn compute_dock_height(title: &str) -> f32 {
    let chars = title.chars().count().clamp(2, 9) as f32;
    (chars * 16.5 + 46.0).clamp(DOCK_MIN_H, DOCK_MAX_H)
}

fn vertical_title_chars(title: &str) -> Vec<String> {
    let chars: Vec<char> = title.chars().collect();
    if chars.len() <= 9 {
        chars.into_iter().map(|c| c.to_string()).collect()
    } else {
        let mut out: Vec<String> = chars.into_iter().take(8).map(|c| c.to_string()).collect();
        out.push("…".to_string());
        out
    }
}

pub struct DesktopCardView {
    card_id: u64,
    backend: Arc<AppBackend>,
    native: Option<NativeCardWindow>,
    focus_handle: FocusHandle,

    note_id: Option<String>,
    folder: String,
    folder_names: super::folder_names::FolderNames,
    encrypted: bool,
    note_title_cache: String,
    edit_base: Option<Note>,
    draft: Arc<Mutex<super::editing::Draft>>,

    title_input: Entity<InputState>,
    title_caret: Entity<SmoothCaretOverlay>,
    body_input: Entity<TextareaState>,
    body_caret: Entity<SmoothCaretOverlay>,

    // Inline crypto inputs
    crypto_panel: CardCryptoPanel,
    pwd_input: Entity<InputState>,
    pwd_caret: Entity<SmoothCaretOverlay>,
    pwd_confirm_input: Entity<InputState>,
    pwd_confirm_caret: Entity<SmoothCaretOverlay>,
    crypto_error: Option<String>,

    mode: CardMode,
    pinned: bool,
    opened_at: std::time::Instant,
    expanded_rect: DesktopRect,
    dock_y: f32,
    drag_mode: Option<DragKind>,
    drag_gen: u64,
    anim_gen: u64,
    blur_gen: u64,
    save_gen: u64,
    save_task: Option<Task<()>>,
    save_inflight: Option<Arc<AtomicBool>>,
    save_pending_rerun: bool,
    dirty: bool,
    is_saving: bool,
    transition: CardTransition,
    dock_hovered: bool,
    hover_watch_gen: u64,
    status_text: String,
    suppress_input_events: bool,

    transition_start: Instant,
    transition_from: f32,
    panel_start: Option<Instant>,

    _subs: Vec<Subscription>,
}

impl Focusable for DesktopCardView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl DesktopCardView {
    #[allow(clippy::too_many_arguments)]
    fn new(
        card_id: u64,
        backend: Arc<AppBackend>,
        initial_note: Option<Note>,
        expanded_rect: DesktopRect,
        dock_y: f32,
        pinned: bool,
        start_docked: bool,
        focus_immediately: bool,
        cancelled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        window.set_rem_size(cx.theme().font_size);
        let native = if cancelled {
            None
        } else {
            NativeCardWindow::from_window(window)
        };
        let init_target = if let Some(n) = native {
            if start_docked {
                let work = n.work_area();
                let title_str = initial_note
                    .as_ref()
                    .map(|nt| derive_display_title(&nt.title, &nt.body, nt.encrypted))
                    .unwrap_or_else(|| "新便签".into());
                let dh = compute_dock_height(&title_str);
                Some(DesktopRect::new(work.right() - DOCK_W, dock_y, DOCK_W, dh))
            } else {
                Some(expanded_rect)
            }
        } else {
            None
        };

        let note_id = initial_note.as_ref().map(|n| n.id.clone());
        let default_folder = backend.vault.read().unwrap().default_folder();
        let folder = initial_note
            .as_ref()
            .map(|n| n.folder.clone())
            .unwrap_or_else(|| default_folder.to_string());
        let encrypted = initial_note.as_ref().map(|n| n.encrypted).unwrap_or(false);
        let init_title = initial_note
            .as_ref()
            .map(|n| n.title.clone())
            .unwrap_or_default();
        let is_unlocked = note_id
            .as_deref()
            .map(|id| backend.is_note_unlocked(id))
            .unwrap_or(false);
        let init_body = initial_note
            .as_ref()
            .map(|n| {
                if n.encrypted && !is_unlocked {
                    String::new()
                } else {
                    n.body.clone()
                }
            })
            .unwrap_or_default();

        let title_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("标题…");
            s.set_value(init_title.clone(), window, cx);
            s
        });
        let title_caret = cx.new(|cx| SmoothCaretOverlay::for_input(&title_input, t::bg1(), cx));

        let body_input = cx.new(|cx| {
            let mut s =
                TextareaState::new(window, cx).placeholder("直接输入内容，自动保存至默认文件夹…");
            let end = init_body.len();
            s.set_value(init_body, window, cx);
            s.set_selected_range(end..end, cx);
            s
        });
        let body_caret = cx.new(|cx| SmoothCaretOverlay::for_textarea(&body_input, t::bg2(), cx));

        let pwd_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("输入密码…");
            s.set_masked(true, window, cx);
            s
        });
        let pwd_caret = cx.new(|cx| SmoothCaretOverlay::for_input(&pwd_input, t::bg2(), cx));

        let pwd_confirm_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("再次确认密码…");
            s.set_masked(true, window, cx);
            s
        });
        let pwd_confirm_caret =
            cx.new(|cx| SmoothCaretOverlay::for_input(&pwd_confirm_input, t::bg2(), cx));

        let mut subs = Vec::new();
        subs.push(cx.observe(&body_input, |_, entity, cx| {
            let input = entity.read(cx);
            if input.is_composing() || !input.decorations().is_empty() {
                entity.update(cx, super::editor::sync_ime_runs);
            }
        }));
        subs.push(cx.subscribe_in(
            &title_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if this.suppress_input_events {
                    return;
                }
                match ev {
                    InputEvent::Change => {
                        let was_saving = this.is_saving;
                        this.dirty = true;
                        this.note_title_cache = this.title_input.read(cx).value().to_string();
                        this.schedule_save(cx);
                        if !was_saving {
                            cx.notify();
                        }
                    }
                    InputEvent::PressEnter { .. } if !this.is_locked() => {
                        this.body_input.update(cx, |s, cx| s.focus(window, cx));
                    }
                    _ => {}
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &body_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if this.suppress_input_events {
                    return;
                }
                match ev {
                    InputEvent::Change => {
                        let was_saving = this.is_saving;
                        this.dirty = true;
                        this.schedule_save(cx);
                        if !was_saving {
                            cx.notify();
                        }
                    }
                    InputEvent::PressEnter {
                        secondary: true, ..
                    } => {
                        this.flush_save(cx);
                        if !this.pinned {
                            this.dock_to_right(window, cx);
                        }
                    }
                    _ => {}
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &pwd_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::Change) && this.crypto_error.is_some() {
                    this.crypto_error = None;
                    cx.notify();
                } else if matches!(ev, InputEvent::PressEnter { .. }) {
                    match this.crypto_panel {
                        CardCryptoPanel::Encrypt => {
                            this.pwd_confirm_input
                                .update(cx, |s, cx| s.focus(window, cx));
                        }
                        CardCryptoPanel::DecryptRemove => {
                            this.submit_remove_encryption(window, cx);
                        }
                        CardCryptoPanel::None if this.is_locked() => {
                            this.submit_unlock(window, cx);
                        }
                        _ => {}
                    }
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &pwd_confirm_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::Change) && this.crypto_error.is_some() {
                    this.crypto_error = None;
                    cx.notify();
                } else if matches!(ev, InputEvent::PressEnter { .. })
                    && this.crypto_panel == CardCryptoPanel::Encrypt
                {
                    this.submit_encrypt(window, cx);
                }
            },
        ));

        // Observe window activation for smooth auto-dock on blur when unpinned
        subs.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                #[cfg(target_os = "macos")]
                if let Some(native) = this.native {
                    native.restore_input_responder();
                }
                this.blur_gen = this.blur_gen.wrapping_add(1);
                cx.notify();
            } else {
                this.on_window_blurred(window, cx);
            }
        }));

        // Ensure unregistering cleanly if OS closes window directly
        let backend_close = backend.clone();
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            if weak
                .update(cx, |card, cx| {
                    card.flush_save(cx);
                    card.dirty
                })
                .unwrap_or(false)
            {
                return false;
            }
            DesktopCardManager::unregister_card(card_id, &backend_close, cx);
            true
        });

        let focus_handle = cx.focus_handle();
        let view = Self {
            card_id,
            backend,
            native,
            focus_handle,
            note_id,
            folder,
            folder_names: super::folder_names::FolderNames::new(default_folder),
            encrypted,
            note_title_cache: init_title,
            edit_base: initial_note.filter(|note| !note.encrypted || is_unlocked),
            draft: Arc::new(Mutex::new(Default::default())),
            title_input,
            title_caret,
            body_input,
            body_caret,
            crypto_panel: CardCryptoPanel::None,
            pwd_input,
            pwd_caret,
            pwd_confirm_input,
            pwd_confirm_caret,
            crypto_error: None,
            mode: if start_docked {
                CardMode::DockedRight
            } else {
                CardMode::Expanded
            },
            pinned,
            opened_at: std::time::Instant::now(),
            expanded_rect,
            dock_y,
            drag_mode: None,
            drag_gen: 0,
            anim_gen: 0,
            blur_gen: 0,
            save_gen: 0,
            save_task: None,
            save_inflight: None,
            save_pending_rerun: false,
            dirty: false,
            is_saving: false,
            transition: CardTransition::Idle,
            dock_hovered: false,
            hover_watch_gen: 0,
            status_text: if encrypted {
                if is_unlocked {
                    "已解锁 · 加密保存".into()
                } else {
                    "已加密".into()
                }
            } else {
                "已同步".into()
            },
            suppress_input_events: false,
            transition_start: Instant::now(),
            transition_from: 1.,
            panel_start: None,
            _subs: subs,
        };

        // Configure native borderless floating window & initial frame BEFORE revealing it
        // (all OUTSIDE `cx.update` so Win32 WM_SIZE / macOS setFrameSize deliver cleanly to GPUI
        // and the window never flashes as a black WS_OVERLAPPED box or gets clamped to 144px).
        if let Some(n) = native {
            let target = init_target;
            cx.spawn_in(window, async move |this, cx| {
                if !this
                    .read_with(cx, |card, c| {
                        c.global::<DesktopCardManager>()
                            .cards
                            .contains_key(&card.card_id)
                    })
                    .unwrap_or(false)
                {
                    return;
                }
                n.configure_floating();
                if let Some(rect) = target {
                    n.set_frame(rect);
                }
                if !cfg!(test) {
                    n.show_window(focus_immediately && !start_docked);
                }
                n.invalidate_shadow();
                let _ = this.update_in(cx, |card, window, cx| {
                    window.refresh();
                    if focus_immediately && !start_docked && card.mode == CardMode::Expanded {
                        #[cfg(target_os = "macos")]
                        window.activate_window();
                        if card.is_locked() || card.crypto_panel != CardCryptoPanel::None {
                            card.restore_panel_focus(window, cx);
                        } else {
                            card.focus_body_at_end(window, cx);
                        }
                    }
                    cx.notify();
                });

                if !cfg!(test) && focus_immediately && !start_docked {
                    cx.background_executor()
                        .timer(Duration::from_millis(35))
                        .await;
                    let still_expanded = this
                        .read_with(cx, |card, _| card.mode == CardMode::Expanded)
                        .unwrap_or(false);
                    if still_expanded {
                        n.bring_to_front_and_focus();
                        let _ = this.update_in(cx, |card, window, cx| {
                            if card.mode != CardMode::Expanded {
                                return;
                            }
                            #[cfg(target_os = "macos")]
                            window.activate_window();
                            if card.is_locked() || card.crypto_panel != CardCryptoPanel::None {
                                card.restore_panel_focus(window, cx);
                            } else {
                                card.focus_body_at_end(window, cx);
                            }
                        });
                    }
                }
            })
            .detach();
        }

        view
    }

    fn focus_body_at_end(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.body_input.update(cx, |s, cx| {
            let end = s.text().len();
            s.set_selected_range(end..end, cx);
            s.focus(window, cx);
        });
    }

    fn set_dock_hovered(&mut self, hovered: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.dock_hovered == hovered {
            return;
        }
        self.dock_hovered = hovered;
        self.hover_watch_gen = self.hover_watch_gen.wrapping_add(1);
        cx.notify();

        if hovered && let Some(native) = self.native {
            let seq = self.hover_watch_gen;
            // macOS uses this watcher as its only exit signal. On Windows it
            // covers a missed mouse leave while dragging across applications.
            cx.spawn_in(window, async move |this, cx| {
                let mut outside = false;
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(55))
                        .await;
                    let still_watching = this
                        .read_with(cx, |card, _| {
                            card.hover_watch_gen == seq
                                && card.dock_hovered
                                && card.mode == CardMode::DockedRight
                        })
                        .unwrap_or(false);
                    if !still_watching {
                        break;
                    }
                    if confirmed_dock_exit(&mut outside, native.pointer_inside(2.0)) {
                        let _ = this.update(cx, |card, cx| {
                            if card.hover_watch_gen == seq && card.dock_hovered {
                                card.dock_hovered = false;
                                cx.notify();
                            }
                        });
                        break;
                    }
                }
            })
            .detach();
        }
    }

    fn is_unlocked(&self) -> bool {
        self.note_id
            .as_deref()
            .map(|id| self.backend.is_note_unlocked(id))
            .unwrap_or(false)
    }

    fn is_locked(&self) -> bool {
        self.encrypted && !self.is_unlocked()
    }

    fn display_title(&self, cx: &App) -> String {
        let title = self.title_input.read(cx).value().to_string();
        let body = if !title.trim().is_empty() || self.encrypted {
            String::new()
        } else {
            self.body_input.read(cx).value().to_string()
        };
        derive_display_title(&title, &body, self.encrypted)
    }

    fn current_dock_height(&self, cx: &App) -> f32 {
        compute_dock_height(&self.display_title(cx))
    }

    fn sync_manager_meta(&self, cx: &mut Context<Self>) {
        let dock_h = self.current_dock_height(cx);
        if !cx.has_global::<DesktopCardManager>() {
            return;
        }
        if let Some(entry) = cx
            .global_mut::<DesktopCardManager>()
            .cards
            .get_mut(&self.card_id)
        {
            if entry.note_id != self.note_id
                && let Some(old) = &entry.note_id
            {
                self.backend.save_desktop_card(&entry.root, old, None);
            }
            entry.note_id.clone_from(&self.note_id);
            entry.expanded_rect = self.expanded_rect;
            entry.dock_y = self.dock_y;
            entry.dock_h = dock_h;
            entry.pinned = self.pinned;
            entry.docked = self.mode == CardMode::DockedRight;
        }
        DesktopCardManager::persist_card(self.card_id, &self.backend, cx);
    }

    fn on_window_blurred(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_locked() {
            self.flush_save(cx);
        }
        if self.opened_at.elapsed() < Duration::from_millis(400) {
            return;
        }
        if self.pinned
            || self.mode != CardMode::Expanded
            || self.transition != CardTransition::Idle
            || self.drag_mode.is_some()
        {
            return;
        }
        self.blur_gen = self.blur_gen.wrapping_add(1);
        let seq = self.blur_gen;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let _ = this.update_in(cx, |card, window, cx| {
                if card.blur_gen != seq
                    || window.is_window_active()
                    || card.pinned
                    || card.mode != CardMode::Expanded
                    || card.drag_mode.is_some()
                {
                    return;
                }
                card.dock_to_right(window, cx);
            });
        })
        .detach();
    }

    fn clear_crypto_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for input in [&self.pwd_input, &self.pwd_confirm_input] {
            input.update(cx, |s, cx| {
                s.set_value("", window, cx);
                s.set_masked(true, window, cx);
            });
        }
        self.crypto_error = None;
    }

    fn restore_panel_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.crypto_panel == CardCryptoPanel::UnlockedActions {
            if !self.focus_handle.is_focused(window) {
                window.focus(&self.focus_handle, cx);
            }
        } else if !self.pwd_input.read(cx).focus_handle(cx).is_focused(window)
            && (self.crypto_panel != CardCryptoPanel::Encrypt
                || !self
                    .pwd_confirm_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window))
        {
            self.pwd_input.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    fn focus_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.blur_gen = self.blur_gen.wrapping_add(1);
        #[cfg(target_os = "macos")]
        window.activate_window();
        self.pwd_input.update(cx, |s, cx| s.focus(window, cx));
        // The editor is replaced by the password panel on the next frame.
        // Restore the input handler only if this panel is still on screen.
        let panel = self.crypto_panel;
        cx.on_next_frame(window, move |card, window, cx| {
            if card.mode != CardMode::Expanded
                || card.crypto_panel != panel
                || !(card.is_locked()
                    || matches!(
                        panel,
                        CardCryptoPanel::Encrypt | CardCryptoPanel::DecryptRemove
                    ))
            {
                return;
            }
            #[cfg(target_os = "macos")]
            if let Some(native) = card.native {
                native.restore_input_responder();
            }
            card.restore_panel_focus(window, cx);
        });
    }

    fn current_opacity(&self) -> f32 {
        self.transition.opacity(
            self.transition_start.elapsed().as_secs_f32() * 1000.,
            self.transition_from,
        )
    }

    fn begin_transition(&mut self, next: CardTransition) {
        self.transition_from = match (self.transition, next) {
            (CardTransition::DockingOut, CardTransition::ExpandingIn) => self.current_opacity(),
            (_, CardTransition::DockingIn | CardTransition::ExpandingIn) => 0.,
            _ => self.current_opacity(),
        };
        self.transition_start = Instant::now();
        self.transition = next;
        self.panel_start = None;
    }

    fn animate_dock_transition(
        &mut self,
        from_rect: DesktopRect,
        dock_target: DesktopRect,
        work: DesktopRect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(native) = self.native else {
            self.mode = CardMode::DockedRight;
            self.crypto_panel = CardCryptoPanel::None;
            self.clear_crypto_inputs(window, cx);
            self.transition = CardTransition::Idle;
            self.sync_manager_meta(cx);
            cx.notify();
            return;
        };
        self.anim_gen = self.anim_gen.wrapping_add(1);
        let seq = self.anim_gen;
        let reduced = cx.reduce_motion();
        if !reduced {
            self.begin_transition(CardTransition::DockingOut);
        }
        cx.notify();

        let glide_end_x = (from_rect.x + 110.0).min(work.right() - from_rect.w * 0.45);
        let dock_start_x = (work.right() - DOCK_W + 30.0).max(dock_target.x + 14.0);

        cx.spawn_in(window, async move |this, cx| {
            // Phase 1: Silky X-axis glide toward right edge while fading opacity 1 -> 0 (0 ResizeBuffers!)
            if !reduced {
                let out_start = std::time::Instant::now();
                loop {
                    let p =
                        (out_start.elapsed().as_secs_f32() * 1000.0 / DOCK_OUT_MS).clamp(0.0, 1.0);
                    let still_valid = this
                        .read_with(cx, |card, _| card.anim_gen == seq)
                        .unwrap_or(false);
                    if !still_valid {
                        return;
                    }
                    let x = from_rect.x + (glide_end_x - from_rect.x) * ease_in_cubic(p);
                    native.set_position(x, from_rect.y);
                    if p >= 1.0 {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(ANIM_FRAME_MS))
                        .await;
                }
            }
            // Change window size only between the two fade phases.
            let switched = this
                .update_in(cx, |card, window, cx| {
                    if card.anim_gen != seq {
                        return false;
                    }
                    card.mode = CardMode::DockedRight;
                    card.begin_transition(if reduced {
                        CardTransition::Idle
                    } else {
                        CardTransition::DockingIn
                    });
                    card.crypto_panel = CardCryptoPanel::None;
                    card.clear_crypto_inputs(window, cx);
                    card.sync_manager_meta(cx);
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !switched {
                return;
            }
            if reduced {
                native.set_frame(dock_target);
                native.invalidate_shadow();
                return;
            }
            native.set_frame(DesktopRect::new(
                dock_start_x,
                dock_target.y,
                dock_target.w,
                dock_target.h,
            ));

            // Phase 3: Smooth slide-in from right screen edge with synchronized opacity 0 -> 1 (0 ResizeBuffers!)
            let in_start = std::time::Instant::now();
            loop {
                let p = (in_start.elapsed().as_secs_f32() * 1000.0 / DOCK_IN_MS).clamp(0.0, 1.0);
                let still_valid = this
                    .read_with(cx, |card, _| card.anim_gen == seq)
                    .unwrap_or(false);
                if !still_valid {
                    return;
                }
                let x = dock_start_x + (dock_target.x - dock_start_x) * ease_out_cubic(p);
                native.set_position(x, dock_target.y);
                if p >= 1.0 {
                    native.invalidate_shadow();
                    let _ = this.update_in(cx, |card, window, cx| {
                        if card.anim_gen == seq {
                            card.transition = CardTransition::Idle;
                            window.refresh();
                            cx.notify();
                        }
                    });
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(ANIM_FRAME_MS))
                    .await;
            }
        })
        .detach();
    }

    fn animate_expand_transition(
        &mut self,
        target: DesktopRect,
        work: DesktopRect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(native) = self.native else {
            self.mode = CardMode::Expanded;
            self.transition = CardTransition::Idle;
            self.sync_manager_meta(cx);
            cx.notify();
            return;
        };
        self.anim_gen = self.anim_gen.wrapping_add(1);
        let seq = self.anim_gen;
        let from_dock_rect = native.frame().unwrap_or_else(|| {
            let dh = self.current_dock_height(cx);
            DesktopRect::new(work.right() - DOCK_W, self.dock_y, DOCK_W, dh)
        });
        let reduced = cx.reduce_motion();
        let was_docked = self.mode == CardMode::DockedRight && !reduced;
        if was_docked {
            self.begin_transition(CardTransition::ExpandingOut);
            cx.notify();
        }

        let start_x = if was_docked {
            (target.x + 84.0).min(work.right() - target.w + 32.0)
        } else {
            from_dock_rect.x
        };
        let dock_tuck_x = from_dock_rect.x + 26.0;

        cx.spawn_in(window, async move |this, cx| {
            // Phase 1: Brief silky tuck-out of docked pill (opacity 1 -> 0) before resize
            if was_docked {
                let out_start = std::time::Instant::now();
                loop {
                    let p = (out_start.elapsed().as_secs_f32() * 1000.0 / EXPAND_OUT_MS)
                        .clamp(0.0, 1.0);
                    let still_valid = this
                        .read_with(cx, |card, _| card.anim_gen == seq)
                        .unwrap_or(false);
                    if !still_valid {
                        return;
                    }
                    let x = from_dock_rect.x + (dock_tuck_x - from_dock_rect.x) * ease_in_cubic(p);
                    native.set_position(x, from_dock_rect.y);
                    if p >= 1.0 {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(ANIM_FRAME_MS))
                        .await;
                }
            }

            // Phase 2: Single resize to expanded dimensions at opacity 0 (zero flicker!)
            let switched = this
                .update(cx, |card, cx| {
                    if card.anim_gen != seq {
                        return false;
                    }
                    card.mode = CardMode::Expanded;
                    card.begin_transition(if reduced {
                        CardTransition::Idle
                    } else {
                        CardTransition::ExpandingIn
                    });
                    card.dock_hovered = false;
                    card.hover_watch_gen = card.hover_watch_gen.wrapping_add(1);
                    card.sync_manager_meta(cx);
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !switched {
                return;
            }

            native.set_frame(if reduced {
                target
            } else {
                DesktopRect::new(start_x, target.y, target.w, target.h)
            });
            if !cfg!(test) {
                native.bring_to_front_and_focus();
            }
            let _ = this.update_in(cx, |card, window, cx| {
                if card.anim_gen != seq || card.mode != CardMode::Expanded {
                    return;
                }
                window.refresh();
                #[cfg(target_os = "macos")]
                window.activate_window();
                if card.is_locked() || card.crypto_panel != CardCryptoPanel::None {
                    card.restore_panel_focus(window, cx);
                } else {
                    card.body_input.update(cx, |s, cx| s.focus(window, cx));
                }
                cx.notify();
            });

            if reduced {
                native.invalidate_shadow();
                return;
            }
            // Phase 3: Silky X-axis glide into remembered position with synchronized opacity 0 -> 1
            let in_start = std::time::Instant::now();
            loop {
                let p = (in_start.elapsed().as_secs_f32() * 1000.0 / EXPAND_IN_MS).clamp(0.0, 1.0);
                let still_valid = this
                    .read_with(cx, |card, _| card.anim_gen == seq)
                    .unwrap_or(false);
                if !still_valid {
                    return;
                }
                let x = start_x + (target.x - start_x) * ease_out_cubic(p);
                native.set_position(x, target.y);
                if p >= 1.0 {
                    native.invalidate_shadow();
                    let _ = this.update_in(cx, |card, window, cx| {
                        if card.anim_gen == seq {
                            card.transition = CardTransition::Idle;
                            window.refresh();
                            cx.notify();
                        }
                    });
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(ANIM_FRAME_MS))
                    .await;
            }
        })
        .detach();
    }

    pub fn dock_to_right(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pinned
            || self.mode == CardMode::DockedRight
            || self.transition == CardTransition::DockingOut
            || self.transition == CardTransition::DockingIn
        {
            return;
        }
        if !self.is_locked() {
            self.flush_save(cx);
            if self.dirty {
                return;
            }
        }
        let work = self
            .native
            .map(|n| n.work_area())
            .unwrap_or_else(active_work_area);
        let from_rect = self
            .native
            .and_then(|n| n.frame())
            .unwrap_or(self.expanded_rect);
        // Remember latest expanded bounds before docking
        if from_rect.w >= MIN_CARD_W * 0.85 {
            self.expanded_rect = from_rect.clamp_into(work, 8.0);
        }

        let dock_h = self.current_dock_height(cx);
        let occupied = DesktopCardManager::other_dock_slots(self.card_id, cx);
        let target_y = fit_dock_y(work, self.dock_y, dock_h, &occupied);
        self.dock_y = target_y;

        let to_rect = DesktopRect::new(work.right() - DOCK_W, self.dock_y, DOCK_W, dock_h);
        self.animate_dock_transition(from_rect, to_rect, work, window, cx);
    }

    pub fn expand_and_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.blur_gen = self.blur_gen.wrapping_add(1);
        if matches!(
            self.transition,
            CardTransition::ExpandingOut | CardTransition::ExpandingIn
        ) {
            return;
        }
        let work = self
            .native
            .map(|n| n.work_area())
            .unwrap_or_else(active_work_area);
        self.expanded_rect = self.expanded_rect.clamp_into(work, 10.0);

        if self.mode == CardMode::DockedRight
            || self.transition == CardTransition::DockingOut
            || self.transition == CardTransition::DockingIn
        {
            self.animate_expand_transition(self.expanded_rect, work, window, cx);
            return;
        }

        if let Some(native) = self.native {
            cx.spawn_in(window, async move |this, cx| {
                native.bring_to_front_and_focus();
                let _ = this.update_in(cx, |card, window, cx| {
                    #[cfg(target_os = "macos")]
                    window.activate_window();
                    if card.is_locked() || card.crypto_panel != CardCryptoPanel::None {
                        card.restore_panel_focus(window, cx);
                    } else {
                        card.body_input.update(cx, |s, cx| s.focus(window, cx));
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn toggle_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pinned = !self.pinned;
        self.blur_gen = self.blur_gen.wrapping_add(1);
        if self.pinned && self.transition == CardTransition::DockingOut {
            self.expand_and_focus(window, cx);
        }
        self.sync_manager_meta(cx);
        cx.notify();
    }

    fn close_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_save(cx);
        if self.dirty {
            return;
        }
        DesktopCardManager::unregister_card(self.card_id, &self.backend, cx);
        window.remove_window();
    }

    fn open_in_main_window(&mut self, cx: &mut Context<Self>) {
        let wrote = if !self.is_locked() {
            self.flush_save_with_notify(false, cx)
        } else {
            false
        };
        if let Some(nid) = self.note_id.clone() {
            DesktopCardManager::open_note_in_main(nid, wrote, cx);
        }
    }

    fn start_drag(
        &mut self,
        kind: DragKind,
        right_button: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(native) = self.native else {
            return;
        };
        // Cancel any active glide animation immediately
        self.anim_gen = self.anim_gen.wrapping_add(1);
        self.blur_gen = self.blur_gen.wrapping_add(1);
        self.transition = CardTransition::Idle;
        self.drag_mode = Some(kind);
        self.drag_gen = self.drag_gen.wrapping_add(1);
        let seq = self.drag_gen;
        cx.notify();

        #[derive(Clone, Copy)]
        enum DragStep {
            Move(f32, f32),
            Resize(DesktopRect),
        }

        cx.spawn_in(window, async move |this, cx| {
            let mut last_pos: Option<(f32, f32)> = None;
            let mut last_size: Option<(f32, f32)> = None;
            let mut last_resize_at = std::time::Instant::now() - Duration::from_millis(60);

            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;

                let still_pressed = is_mouse_button_down(right_button);
                let cursor = native.cursor_pos();

                let step_result = this
                    .update(cx, |card, cx| {
                        if card.drag_gen != seq {
                            return None;
                        }
                        let kind = card.drag_mode?;
                        if !still_pressed {
                            card.drag_mode = None;
                            card.sync_manager_meta(cx);
                            cx.notify();
                            return Some(None);
                        }
                        let step = cursor.map(|(cx_pos, cy_pos)| {
                            let work = native.work_area();
                            match kind {
                                DragKind::MoveExpanded {
                                    start_cursor,
                                    start_rect,
                                } => {
                                    let nx = start_rect.x + (cx_pos - start_cursor.0);
                                    let ny = start_rect.y + (cy_pos - start_cursor.1);
                                    let next = DesktopRect::new(nx, ny, start_rect.w, start_rect.h)
                                        .clamp_into(work, 4.0);
                                    card.expanded_rect = next;
                                    DragStep::Move(next.x, next.y)
                                }
                                DragKind::ResizeExpanded {
                                    start_cursor,
                                    start_rect,
                                } => {
                                    let nw = (start_rect.w + (cx_pos - start_cursor.0))
                                        .clamp(MIN_CARD_W, MAX_CARD_W);
                                    let nh = (start_rect.h + (cy_pos - start_cursor.1))
                                        .clamp(MIN_CARD_H, MAX_CARD_H);
                                    let next = DesktopRect::new(start_rect.x, start_rect.y, nw, nh)
                                        .clamp_into(work, 4.0);
                                    card.expanded_rect = next;
                                    DragStep::Resize(next)
                                }
                                DragKind::MoveDockY {
                                    start_cursor_y,
                                    start_dock_y,
                                    dock_h,
                                } => {
                                    let min_y = work.y + 8.0;
                                    let max_y = (work.bottom() - dock_h - 8.0).max(min_y);
                                    let ny = (start_dock_y + (cy_pos - start_cursor_y))
                                        .clamp(min_y, max_y);
                                    card.dock_y = ny;
                                    DragStep::Move(work.right() - DOCK_W, ny)
                                }
                            }
                        });
                        Some(Some(step))
                    })
                    .ok()
                    .flatten();

                match step_result {
                    None => break,
                    Some(None) => {
                        native.invalidate_shadow();
                        break;
                    }
                    Some(Some(Some(DragStep::Move(x, y)))) => {
                        let changed = last_pos
                            .map(|(lx, ly)| (lx - x).abs() >= 0.5 || (ly - y).abs() >= 0.5)
                            .unwrap_or(true);
                        if changed {
                            last_pos = Some((x, y));
                            // Pure compositor move (SWP_NOSIZE / setFrameOrigin): zero ResizeBuffers!
                            native.set_position(x, y);
                        }
                    }
                    Some(Some(Some(DragStep::Resize(rect)))) => {
                        let changed = last_size
                            .map(|(lw, lh)| {
                                (lw - rect.w).abs() >= 1.0 || (lh - rect.h).abs() >= 1.0
                            })
                            .unwrap_or(true);
                        if changed && last_resize_at.elapsed() >= Duration::from_millis(24) {
                            last_size = Some((rect.w, rect.h));
                            last_resize_at = std::time::Instant::now();
                            // Apply native frame OUTSIDE cx.update to avoid WM_SIZE / setFrameSize reentrancy!
                            native.set_frame(rect);
                        }
                    }
                    Some(Some(None)) => {}
                }
            }
        })
        .detach();
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.is_locked() {
            return;
        }
        self.save_gen = self.save_gen.wrapping_add(1);
        let seq = self.save_gen;
        self.is_saving = true;
        self.status_text = "编辑中…".into();
        // Debounced (750ms) ASYNC background autosave so PBKDF2 encryption,
        // history writes, and disk fsync NEVER stall typing in desktop cards.
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(750))
                .await;
            let _ = this.update(cx, |card, cx| {
                if card.save_gen == seq {
                    card.save_task = None;
                    card.start_async_save(cx);
                }
            });
        }));
    }

    fn start_async_save(&mut self, cx: &mut Context<Self>) {
        if self.is_locked() || !self.dirty {
            self.is_saving = false;
            return;
        }
        if self.save_inflight.is_some() {
            self.save_pending_rerun = true;
            return;
        }
        let raw_title = self.title_input.read(cx).value().trim().to_string();
        let body = self.body_input.read(cx).value().to_string();
        if self.note_id.is_none() && raw_title.is_empty() && body.trim().is_empty() {
            self.dirty = false;
            self.is_saving = false;
            self.status_text = "待输入".into();
            cx.notify();
            return;
        }

        let creating = self.note_id.is_none();
        let folder = self.folder.clone();
        let backend = self.backend.clone();
        let draft_lock = self.draft.clone();
        let target_gen = self.save_gen;
        let encrypted = self.encrypted;
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        self.save_inflight = Some(cancelled.clone());
        self.save_pending_rerun = false;

        if creating {
            let title = if raw_title.is_empty() {
                derive_display_title("", &body, false)
            } else {
                raw_title
            };
            cx.spawn(async move |this, cx| {
                let bg = cx
                    .background_executor()
                    .spawn(async move {
                        let mut guard = draft_lock.lock().unwrap();
                        if worker_cancelled.load(Ordering::Acquire) {
                            return None;
                        }
                        let vault = backend.vault.read().unwrap();
                        if vault.locked() {
                            return Some(Err(anyhow::anyhow!("笔记库已锁定")));
                        }
                        backend.mark_internal_write();
                        let res = vault.create_note(CreateNoteInput {
                            title: Some(title),
                            body: Some(body),
                            folder: Some(folder),
                            ..Default::default()
                        });
                        drop(vault);
                        backend.mark_internal_write();
                        if let Ok(ref created) = res {
                            guard.record_adopted_created(created.clone());
                        }
                        Some(res)
                    })
                    .await;
                let _ = this.update(cx, |card, cx| {
                    if cancelled.load(Ordering::Acquire) {
                        return;
                    }
                    card.save_inflight = None;
                    let still_latest = card.save_gen == target_gen && !card.save_pending_rerun;
                    match bg {
                        Some(Ok(created)) => {
                            let _ = card.draft.lock().unwrap().take_adopted_created();
                            card.note_id = Some(created.id.clone());
                            card.note_title_cache = created.title.clone();
                            card.edit_base = Some(created.clone());
                            card.folder = created.folder.clone();
                            if still_latest {
                                card.dirty = false;
                                card.is_saving = false;
                                card.save_task = None;
                                card.status_text = "已保存".into();
                            }
                            card.sync_manager_meta(cx);
                            card.backend.emit_event(VaultEvent {
                                kind: "created".into(),
                                note_id: Some(created.id.clone()),
                                title: Some(created.title.clone()),
                                source: Some("user".into()),
                            });
                            let _ =
                                card.backend
                                    .card_action_tx
                                    .send(CardToMainAction::VaultMutated {
                                        updated: Some(Box::new(created)),
                                        immediate_sync: true,
                                    });
                            cx.notify();
                        }
                        Some(Err(_)) if still_latest => {
                            card.save_failed(cx);
                        }
                        Some(Err(_)) | None => {}
                    }
                    if card.save_pending_rerun && card.dirty {
                        card.save_pending_rerun = false;
                        card.start_async_save(cx);
                    }
                });
            })
            .detach();
            return;
        }

        let Some(note_id) = self.note_id.clone() else {
            self.save_inflight = None;
            return;
        };
        let Some(mut draft) = self.edit_base.clone().filter(|base| base.id == note_id) else {
            self.save_inflight = None;
            self.save_failed(cx);
            return;
        };
        let title_changed = draft.title
            != (if raw_title.is_empty() {
                "无标题"
            } else {
                raw_title.as_str()
            });
        draft.title = if raw_title.is_empty() {
            "无标题".to_string()
        } else {
            raw_title
        };
        draft.body = body;
        let base_opt = self.edit_base.clone();
        let password = self.backend.unlocked_password(&note_id);
        if encrypted && password.is_none() {
            self.save_inflight = None;
            return;
        }

        cx.spawn(async move |this, cx| {
            let bg = cx
                .background_executor()
                .spawn(async move {
                    let mut guard = draft_lock.lock().unwrap();
                    if worker_cancelled.load(Ordering::Acquire) {
                        return None;
                    }
                    let vault = backend.vault.read().unwrap();
                    if vault.locked() {
                        return Some((
                            Err(anyhow::anyhow!("笔记库已锁定")),
                            false,
                            false,
                            false,
                            draft,
                            password,
                        ));
                    }
                    backend.mark_internal_write();
                    let (res, merged, conflict, same_content) =
                        guard.save(&vault, &draft, base_opt.as_ref(), password.as_deref());
                    drop(vault);
                    backend.mark_internal_write();
                    Some((res, merged, conflict, same_content, draft, password))
                })
                .await;

            let _ = this.update(cx, |card, cx| {
                if cancelled.load(Ordering::Acquire) {
                    return;
                }
                card.save_inflight = None;
                let still_latest = card.save_gen == target_gen && !card.save_pending_rerun;
                let Some((res, merged, conflict, same_content, draft, password)) = bg else {
                    return;
                };
                if let Ok(updated) = res {
                    if conflict {
                        card.note_id = Some(updated.id.clone());
                        if let Some(password) = password {
                            card.backend.set_unlocked_password(&updated.id, password);
                        }
                    }
                    let note_id = updated.id.clone();
                    card.folder.clone_from(&updated.folder);
                    if card.encrypted && card.backend.is_note_unlocked(&note_id) {
                        card.backend.cache_decrypted_body(
                            &note_id,
                            updated.updated,
                            updated.body.clone(),
                        );
                    }
                    card.note_title_cache = updated.title.clone();
                    if still_latest || (!merged && !conflict) {
                        card.edit_base = if merged || conflict {
                            Some(draft)
                        } else {
                            Some(updated.clone())
                        };
                        if let Some(base) = &mut card.edit_base {
                            base.id.clone_from(&updated.id);
                            base.updated = updated.updated;
                        }
                    }
                    if still_latest {
                        card.dirty = false;
                        card.is_saving = false;
                        card.save_task = None;
                        card.status_text = if conflict {
                            "已另存为冲突副本".into()
                        } else if merged {
                            "已合并外部修改".into()
                        } else if card.encrypted {
                            "已加密保存".into()
                        } else {
                            "已保存".into()
                        };
                    }
                    if !same_content {
                        card.backend.emit_event(VaultEvent {
                            kind: "updated".into(),
                            note_id: Some(note_id.clone()),
                            title: Some(updated.title.clone()),
                            source: Some("user".into()),
                        });
                        let _ = card
                            .backend
                            .card_action_tx
                            .send(CardToMainAction::VaultMutated {
                                updated: Some(Box::new(updated)),
                                immediate_sync: false,
                            });
                    }
                    if title_changed || conflict {
                        card.sync_manager_meta(cx);
                    }
                    cx.notify();
                } else if still_latest {
                    card.save_failed(cx);
                }
                if card.save_pending_rerun && card.dirty {
                    card.save_pending_rerun = false;
                    card.start_async_save(cx);
                }
            });
        })
        .detach();
    }

    fn ensure_note_created(&mut self, cx: &mut Context<Self>) -> Option<String> {
        if let Some(ref id) = self.note_id {
            return Some(id.clone());
        }
        if let Some(created) = self.draft.lock().unwrap().take_adopted_created() {
            self.note_id = Some(created.id.clone());
            self.note_title_cache = created.title.clone();
            self.edit_base = Some(created.clone());
            self.folder = created.folder.clone();
            self.sync_manager_meta(cx);
            return Some(created.id);
        }
        let raw_title = self.title_input.read(cx).value().trim().to_string();
        let body = self.body_input.read(cx).value().to_string();
        let title = if raw_title.is_empty() {
            derive_display_title("", &body, false)
        } else {
            raw_title
        };
        self.backend.mark_internal_write();
        let created = self
            .backend
            .vault
            .read()
            .unwrap()
            .create_note(CreateNoteInput {
                title: Some(title.clone()),
                body: Some(body),
                folder: Some(self.folder.clone()),
                ..Default::default()
            })
            .ok()?;

        self.note_id = Some(created.id.clone());
        self.note_title_cache = created.title.clone();
        self.edit_base = Some(created.clone());
        self.folder = created.folder.clone();
        self.sync_manager_meta(cx);
        self.backend.emit_event(VaultEvent {
            kind: "created".into(),
            note_id: Some(created.id.clone()),
            title: Some(created.title.clone()),
            source: Some("user".into()),
        });
        let _ = self
            .backend
            .card_action_tx
            .send(CardToMainAction::VaultMutated {
                updated: Some(Box::new(created.clone())),
                immediate_sync: true,
            });
        Some(created.id)
    }

    fn flush_save(&mut self, cx: &mut Context<Self>) -> bool {
        self.flush_save_with_notify(true, cx)
    }

    fn flush_save_with_notify(&mut self, notify_main_async: bool, cx: &mut Context<Self>) -> bool {
        self.save_task = None;
        if let Some(cancelled) = self.save_inflight.take() {
            cancelled.store(true, Ordering::Release);
        }
        self.save_pending_rerun = false;
        self.save_gen = self.save_gen.wrapping_add(1);
        if self.is_locked() || !self.dirty {
            self.is_saving = false;
            return false;
        }
        let raw_title = self.title_input.read(cx).value().trim().to_string();
        let body = self.body_input.read(cx).value().to_string();

        // Don't create empty junk notes if user opened a brand-new card via shortcut and typed nothing
        if self.note_id.is_none()
            && let Some(created) = self.draft.lock().unwrap().take_adopted_created()
        {
            self.note_id = Some(created.id.clone());
            self.note_title_cache = created.title.clone();
            self.edit_base = Some(created.clone());
            self.folder = created.folder.clone();
            self.sync_manager_meta(cx);
        }
        if self.note_id.is_none() && raw_title.is_empty() && body.trim().is_empty() {
            self.dirty = false;
            self.is_saving = false;
            self.status_text = "待输入".into();
            return false;
        }

        let creating = self.note_id.is_none();
        let Some(note_id) = self.ensure_note_created(cx) else {
            self.save_failed(cx);
            return false;
        };
        // Creation already wrote the full body and generated a title. A second write
        // here used to replace that title with “无标题” and emit a duplicate event.
        if creating {
            self.dirty = false;
            self.is_saving = false;
            self.status_text = "已保存".into();
            cx.notify();
            return true;
        }

        let title = if raw_title.is_empty() {
            "无标题".to_string()
        } else {
            raw_title
        };

        self.backend.mark_internal_write();
        let Some(mut draft) = self.edit_base.clone().filter(|base| base.id == note_id) else {
            self.save_failed(cx);
            return false;
        };
        let title_changed = draft.title != title;
        draft.title = title;
        draft.body = body;
        let password = self.backend.unlocked_password(&note_id);
        let (result, merged, conflict, same_content) = {
            let mut draft_guard = self.draft.lock().unwrap();
            let vault = self.backend.vault.read().unwrap();
            draft_guard.save(&vault, &draft, self.edit_base.as_ref(), password.as_deref())
        };
        if let Ok(updated) = result {
            if conflict {
                self.note_id = Some(updated.id.clone());
                if let Some(password) = password {
                    self.backend.set_unlocked_password(&updated.id, password);
                }
            }
            let note_id = updated.id.clone();
            self.folder.clone_from(&updated.folder);
            if self.encrypted && self.backend.is_note_unlocked(&note_id) {
                self.backend
                    .cache_decrypted_body(&note_id, updated.updated, updated.body.clone());
            }
            self.note_title_cache = updated.title.clone();
            self.edit_base = if merged || conflict {
                Some(draft)
            } else {
                Some(updated.clone())
            };
            if let Some(base) = &mut self.edit_base {
                base.id.clone_from(&updated.id);
                base.updated = updated.updated;
            }
            self.dirty = false;
            self.is_saving = false;
            self.status_text = if conflict {
                "已另存为冲突副本".into()
            } else if merged {
                "已合并外部修改".into()
            } else if self.encrypted {
                "已加密保存".into()
            } else {
                "已保存".into()
            };
            if !same_content {
                self.backend.emit_event(VaultEvent {
                    kind: "updated".into(),
                    note_id: Some(note_id.clone()),
                    title: Some(updated.title.clone()),
                    source: Some("user".into()),
                });
                if notify_main_async {
                    let _ = self
                        .backend
                        .card_action_tx
                        .send(CardToMainAction::VaultMutated {
                            updated: Some(Box::new(updated)),
                            immediate_sync: false,
                        });
                }
            }
            if title_changed || conflict {
                self.sync_manager_meta(cx);
            }
            cx.notify();
            return true;
        }
        self.save_failed(cx);
        false
    }

    fn save_failed(&mut self, cx: &mut Context<Self>) {
        self.is_saving = false;
        self.status_text = "保存失败，草稿已保留".into();
        cx.notify();
    }

    pub fn reload_from_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dirty {
            return;
        }
        let Some(ref nid) = self.note_id.clone() else {
            return;
        };
        let vault = self.backend.vault.read().unwrap();
        let Ok(mut raw) = vault.get_note(nid) else {
            // Note was deleted or moved to trash -> close its desktop card cleanly
            drop(vault);
            DesktopCardManager::unregister_card(self.card_id, &self.backend, cx);
            window.remove_window();
            return;
        };
        let resolved = if raw.encrypted {
            if let Some(cached) = self.backend.cached_decrypted_body(nid, raw.updated) {
                raw.body = cached;
                raw
            } else if let Some(pwd) = self.backend.unlocked_password(nid) {
                match vault.decrypt_note_content(nid, &pwd, false) {
                    Ok(dec) => {
                        self.backend
                            .cache_decrypted_body(nid, dec.updated, dec.body.clone());
                        dec
                    }
                    Err(_) => {
                        self.backend.remove_unlocked_password(nid);
                        raw
                    }
                }
            } else {
                raw
            }
        } else {
            raw
        };
        drop(vault);

        let now_unlocked = self.backend.is_note_unlocked(nid);
        self.encrypted = resolved.encrypted;
        self.folder = resolved.folder.clone();
        self.note_title_cache = resolved.title.clone();
        self.edit_base = (!resolved.encrypted || now_unlocked).then(|| resolved.clone());
        let desired_body = if resolved.encrypted && !now_unlocked {
            String::new()
        } else {
            resolved.body.clone()
        };

        let cur_title = self.title_input.read(cx).value().to_string();
        let cur_body = self.body_input.read(cx).value().to_string();

        // Avoid clobbering active typing unless content actually diverged
        if cur_title != resolved.title || cur_body != desired_body {
            self.suppress_input_events = true;
            if cur_title != resolved.title {
                self.title_input
                    .update(cx, |s, cx| s.set_value(resolved.title.clone(), window, cx));
            }
            if cur_body != desired_body {
                self.body_input
                    .update(cx, |s, cx| s.set_value(desired_body, window, cx));
            }
            self.suppress_input_events = false;
        }
        self.dirty = false;
        self.is_saving = false;

        if resolved.encrypted && !now_unlocked {
            self.crypto_panel = CardCryptoPanel::None;
            self.status_text = "已加密".into();
        } else if resolved.encrypted {
            self.status_text = "已解锁 · 加密保存".into();
        } else {
            self.crypto_panel = CardCryptoPanel::None;
            self.status_text = "已同步".into();
        }

        // A delayed vault event must not move an expanding window back to the dock.
        if self.mode == CardMode::DockedRight
            && self.transition == CardTransition::Idle
            && self.drag_mode.is_none()
            && let Some(native) = self.native
        {
            let work = native.work_area();
            let dh = self.current_dock_height(cx);
            let occupied = DesktopCardManager::other_dock_slots(self.card_id, cx);
            self.dock_y = fit_dock_y(work, self.dock_y, dh, &occupied);
            let next_rect = DesktopRect::new(work.right() - DOCK_W, self.dock_y, DOCK_W, dh);
            self.sync_manager_meta(cx);
            let generation = self.anim_gen;
            cx.spawn_in(window, async move |this, cx| {
                let valid = this
                    .read_with(cx, |card, _| {
                        card.anim_gen == generation
                            && card.mode == CardMode::DockedRight
                            && card.transition == CardTransition::Idle
                            && card.drag_mode.is_none()
                            && card.dock_y == next_rect.y
                    })
                    .unwrap_or(false);
                if !valid || native.frame() == Some(next_rect) {
                    return;
                }
                native.set_frame(next_rect);
                native.invalidate_shadow();
                let _ = this.update_in(cx, |_, window, cx| {
                    window.refresh();
                    cx.notify();
                });
            })
            .detach();
        }

        window.refresh();
        cx.notify();
    }

    // ==================== In-Card Encryption / Decryption ====================

    fn close_crypto_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.crypto_panel = CardCryptoPanel::None;
        self.clear_crypto_inputs(window, cx);
        self.body_input.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn on_click_crypto_btn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_locked() {
            self.focus_password(window, cx);
            return;
        }
        if self.crypto_panel != CardCryptoPanel::None {
            self.close_crypto_panel(window, cx);
            return;
        }
        self.panel_start = (self.transition == CardTransition::Idle).then(Instant::now);
        self.clear_crypto_inputs(window, cx);
        if self.encrypted {
            self.crypto_panel = CardCryptoPanel::UnlockedActions;
            window.focus(&self.focus_handle, cx);
        } else {
            self.crypto_panel = CardCryptoPanel::Encrypt;
            self.focus_password(window, cx);
        }
        cx.notify();
    }

    fn submit_encrypt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let p1 = self.pwd_input.read(cx).value().to_string();
        let p2 = self.pwd_confirm_input.read(cx).value().to_string();
        if p1.trim().is_empty() {
            self.crypto_error = Some("请输入加密密码".into());
            cx.notify();
            return;
        }
        if p1 != p2 {
            self.crypto_error = Some("两次输入的密码不一致".into());
            cx.notify();
            return;
        }

        // Flush/create note first so current edits are included in ciphertext
        self.flush_save(cx);
        if self.dirty {
            self.crypto_error = Some("保存失败，未加密".into());
            cx.notify();
            return;
        }
        let Some(nid) = self.ensure_note_created(cx) else {
            self.crypto_error = Some("创建笔记失败".into());
            cx.notify();
            return;
        };

        if !DesktopCardManager::main_ready_for_protection(&nid, cx) {
            self.crypto_error = Some("请先完成主窗口的编辑与保存".into());
            cx.notify();
            return;
        }
        self.backend.mark_internal_write();
        let res = self.backend.vault.read().unwrap().encrypt_note(&nid, &p1);
        match res {
            Ok(updated) => {
                self.backend.remove_unlocked_password(&nid);
                self.edit_base = None;
                self.encrypted = true;
                self.dirty = false;
                self.is_saving = false;
                self.crypto_panel = CardCryptoPanel::None;
                self.clear_crypto_inputs(window, cx);
                self.suppress_input_events = true;
                self.body_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.suppress_input_events = false;
                self.status_text = "已加密锁定".into();
                self.focus_password(window, cx);
                self.backend.emit_event(VaultEvent {
                    kind: "updated".into(),
                    note_id: Some(nid.clone()),
                    title: Some(updated.title.clone()),
                    source: Some("user".into()),
                });
                DesktopCardManager::publish_protection(&self.backend, updated, cx);
                cx.notify();
            }
            Err(e) => {
                self.crypto_error = Some(format!("加密失败：{}", e));
                cx.notify();
            }
        }
    }

    fn submit_unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(nid) = self.note_id.clone() else {
            return;
        };
        let rate_scope = format!("note:{nid}");
        if let Err(secs) = self.backend.auth_limiter.check(&rate_scope) {
            self.crypto_error = Some(AuthRateLimiter::format_lockout_zh("笔记解密", secs));
            cx.notify();
            return;
        }
        let pwd = self.pwd_input.read(cx).value().to_string();
        if pwd.is_empty() {
            self.crypto_error = Some("请输入解锁密码".into());
            cx.notify();
            return;
        }
        let res = self
            .backend
            .vault
            .read()
            .unwrap()
            .decrypt_note_content(&nid, &pwd, false);
        match res {
            Ok(decrypted) => {
                self.edit_base = Some(decrypted.clone());
                self.backend.auth_limiter.record_success(&rate_scope);
                self.backend.set_unlocked_password(&nid, pwd);
                self.backend
                    .cache_decrypted_body(&nid, decrypted.updated, decrypted.body.clone());
                self.dirty = false;
                self.is_saving = false;
                self.clear_crypto_inputs(window, cx);
                self.crypto_panel = CardCryptoPanel::None;
                self.suppress_input_events = true;
                self.title_input
                    .update(cx, |s, cx| s.set_value(decrypted.title.clone(), window, cx));
                self.body_input.update(cx, |s, cx| {
                    let end = decrypted.body.len();
                    s.set_value(decrypted.body.clone(), window, cx);
                    s.set_selected_range(end..end, cx);
                });
                self.suppress_input_events = false;
                self.status_text = "已解锁 · 加密保存".into();
                // The shared password makes the editor editable immediately.
                // Replace its locked placeholder in this same event.
                DesktopCardManager::update_main_protection(
                    &self.backend,
                    false,
                    cx,
                    |app, w, c| {
                        if app
                            .active_note
                            .as_ref()
                            .is_some_and(|n| n.id == nid && n.encrypted)
                            && !app.saving
                            && app.save_inflight.is_none()
                        {
                            app.display_note(Some(decrypted), w, c);
                        }
                        c.notify();
                    },
                );
                self.focus_body_at_end(window, cx);
                cx.notify();
            }
            Err(_) => {
                let locked = self
                    .backend
                    .auth_limiter
                    .record_decrypt_failure(&rate_scope);
                self.crypto_error = Some(if let Some(secs) = locked {
                    AuthRateLimiter::format_lockout_zh("笔记解密", secs)
                } else {
                    "密码错误，请重试".into()
                });
                self.pwd_input.update(cx, |s, cx| s.focus(window, cx));
                cx.notify();
            }
        }
    }

    fn lock_immediately(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(nid) = self.note_id.clone() else {
            return;
        };
        self.flush_save(cx);
        if self.dirty {
            return;
        }
        if !DesktopCardManager::main_ready_for_protection(&nid, cx) {
            self.crypto_error = Some("请先完成主窗口的编辑与保存".into());
            cx.notify();
            return;
        }
        self.backend.remove_unlocked_password(&nid);
        self.edit_base = None;
        self.crypto_panel = CardCryptoPanel::None;
        self.clear_crypto_inputs(window, cx);
        self.suppress_input_events = true;
        self.body_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.suppress_input_events = false;
        self.status_text = "已锁定".into();
        self.focus_password(window, cx);
        DesktopCardManager::update_main_protection(&self.backend, false, cx, |app, w, c| {
            app.relock_note_views(&nid, w, c)
        });
        cx.notify();
    }

    fn submit_remove_encryption(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(nid) = self.note_id.clone() else {
            return;
        };
        let rate_scope = format!("note:{nid}");
        if let Err(secs) = self.backend.auth_limiter.check(&rate_scope) {
            self.crypto_error = Some(AuthRateLimiter::format_lockout_zh("笔记解密", secs));
            cx.notify();
            return;
        }
        let typed = self.pwd_input.read(cx).value().to_string();
        let pwd = if typed.is_empty() {
            self.backend.unlocked_password(&nid).unwrap_or_default()
        } else {
            typed
        };
        if pwd.is_empty() {
            self.crypto_error = Some("请输入当前加密密码".into());
            self.pwd_input.update(cx, |s, cx| s.focus(window, cx));
            cx.notify();
            return;
        }
        if !self.is_locked() {
            self.flush_save(cx);
            if self.dirty {
                self.crypto_error = Some("保存失败，未取消加密".into());
                return;
            }
        }
        if !DesktopCardManager::main_ready_for_protection(&nid, cx) {
            self.crypto_error = Some("请先完成主窗口的编辑与保存".into());
            cx.notify();
            return;
        }
        self.backend.mark_internal_write();
        let res = self
            .backend
            .vault
            .read()
            .unwrap()
            .remove_note_encryption(&nid, &pwd);
        match res {
            Ok(plain) => {
                self.backend.auth_limiter.record_success(&rate_scope);
                self.backend.remove_unlocked_password(&nid);
                self.encrypted = false;
                self.edit_base = Some(plain.clone());
                self.dirty = false;
                self.is_saving = false;
                self.crypto_panel = CardCryptoPanel::None;
                self.clear_crypto_inputs(window, cx);
                self.suppress_input_events = true;
                self.title_input
                    .update(cx, |s, cx| s.set_value(plain.title.clone(), window, cx));
                self.body_input.update(cx, |s, cx| {
                    let end = plain.body.len();
                    s.set_value(plain.body.clone(), window, cx);
                    s.set_selected_range(end..end, cx);
                });
                self.suppress_input_events = false;
                self.status_text = "已永久解密".into();
                self.backend.emit_event(VaultEvent {
                    kind: "updated".into(),
                    note_id: Some(nid.clone()),
                    title: Some(plain.title.clone()),
                    source: Some("user".into()),
                });
                DesktopCardManager::publish_protection(&self.backend, plain, cx);
                self.focus_body_at_end(window, cx);
                cx.notify();
            }
            Err(_) => {
                let locked = self
                    .backend
                    .auth_limiter
                    .record_decrypt_failure(&rate_scope);
                self.crypto_error = Some(if let Some(secs) = locked {
                    AuthRateLimiter::format_lockout_zh("笔记解密", secs)
                } else {
                    "密码错误，无法取消加密".into()
                });
                self.pwd_input.update(cx, |s, cx| s.focus(window, cx));
                cx.notify();
            }
        }
    }

    // ==================== Rendering ====================

    fn render_docked_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let title = self.display_title(cx);
        let chars = vertical_title_chars(&title);
        let is_dragging = matches!(self.drag_mode, Some(DragKind::MoveDockY { .. }));
        let locked = self.is_locked();
        let unlocked_enc = self.encrypted && !locked;

        let accent = if unlocked_enc {
            t::unlocked()
        } else {
            t::amber()
        };

        let native_hover = cfg!(target_os = "macos") && self.native.is_some();
        let tab =
            div()
                .id(("desktop-dock-tab", self.card_id as usize))
                .child(super::app_lock::mouse_activity())
                .font_family(cx.theme().font_family.clone())
                .text_color(t::fg())
                .size_full()
                .relative()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .py(px(10.))
                .pl(px(4.))
                .pr(px(2.))
                .rounded_tl(px(11.))
                .rounded_bl(px(11.))
                .rounded_tr(px(0.))
                .rounded_br(px(0.))
                .overflow_hidden()
                .bg(if is_dragging || self.dock_hovered {
                    t::bg3()
                } else {
                    t::bg2()
                })
                .border_t_1()
                .border_b_1()
                .border_l_1()
                .border_color(t::line2())
                .pressable()
                .when(native_hover, |tab| {
                    // Do not feed GPUI's hover invalidations back into the hover
                    // state of an inactive AppKit panel.
                    tab.on_mouse_move(cx.listener(|this, _, window, cx| {
                        if !this.dock_hovered
                            && this.native.and_then(|n| n.pointer_inside(0.0)) == Some(true)
                        {
                            this.set_dock_hovered(true, window, cx);
                        }
                    }))
                })
                .when(!native_hover, |tab| {
                    tab.on_hover(cx.listener(|this, &hovered, window, cx| {
                        this.set_dock_hovered(hovered, window, cx);
                    }))
                })
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _ev: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        let Some(native) = this.native else {
                            return;
                        };
                        if let Some((_, cy)) = native.cursor_pos() {
                            let dh = this.current_dock_height(cx);
                            this.start_drag(
                                DragKind::MoveDockY {
                                    start_cursor_y: cy,
                                    start_dock_y: this.dock_y,
                                    dock_h: dh,
                                },
                                true,
                                window,
                                cx,
                            );
                        }
                    }),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        if cfg!(target_os = "macos") && ev.modifiers.control {
                            if let Some(native) = this.native
                                && let Some((_, cy)) = native.cursor_pos()
                            {
                                let dh = this.current_dock_height(cx);
                                this.start_drag(
                                    DragKind::MoveDockY {
                                        start_cursor_y: cy,
                                        start_dock_y: this.dock_y,
                                        dock_h: dh,
                                    },
                                    false,
                                    window,
                                    cx,
                                );
                            }
                            return;
                        }
                        this.expand_and_focus(window, cx);
                    }),
                )
                // Left glowing accent rail
                .child(
                    div()
                        .absolute()
                        .left(px(1.))
                        .top(px(12.))
                        .bottom(px(12.))
                        .w(px(3.))
                        .rounded_r(px(2.))
                        .bg(accent),
                )
                // Top indicator (lock icon for encrypted notes, warm dot for plain notes)
                .child(if locked {
                    Icon::new(LucideIcon::Lock)
                        .size(px(12.))
                        .text_color(t::amber())
                        .into_any_element()
                } else if unlocked_enc {
                    Icon::new(LucideIcon::LockOpen)
                        .size(px(12.))
                        .text_color(t::unlocked())
                        .into_any_element()
                } else {
                    div()
                        .w(px(6.))
                        .h(px(6.))
                        .rounded_full()
                        .bg(t::amber())
                        .into_any_element()
                })
                // Vertical title stack
                .child(v_flex().items_center().gap(px(1.)).mt(px(3.)).children(
                    chars.into_iter().map(|ch| {
                        div()
                            .text_size(px(12.))
                            .line_height(px(15.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t::fg())
                            .child(ch)
                    }),
                ));

        tab.opacity(self.current_opacity()).into_any_element()
    }

    /// Unified full-card centered security overlay for Encrypt, Unlock (Locked),
    /// UnlockedActions (Lock Now / Permanent Decrypt), and DecryptRemove states.
    fn render_full_crypto_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let locked = self.is_locked();

        let badge = |icon: LucideIcon, fg: gpui::Hsla, bg: gpui::Hsla| {
            div()
                .w(px(34.))
                .h(px(34.))
                .rounded(px(9.))
                .bg(bg)
                .border_1()
                .border_color(fg.opacity(0.28))
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(icon).size(px(16.)).text_color(fg))
        };

        let body = if locked {
            v_flex()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .items_center()
                .justify_center()
                .px(px(22.))
                .py(px(14.))
                .gap(px(9.))
                .bg(t::bg2())
                .child(badge(LucideIcon::Lock, t::amber(), t::amber_bg()))
                .child(
                    v_flex()
                        .items_center()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(t::fg())
                                .child("此笔记已加密锁定"),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(t::fg3())
                                .child("输入密码解锁并在卡片中编辑"),
                        ),
                )
                .child(
                    div()
                        .relative()
                        .w_full()
                        .max_w(px(264.))
                        .mt(px(2.))
                        .child(FormInput::new(&self.pwd_input).small().mask_toggle())
                        .child(self.pwd_caret.clone()),
                )
                .when_some(self.crypto_error.clone(), |s, err| {
                    s.child(div().text_size(px(11.5)).text_color(t::red()).child(err))
                })
                .child(
                    h_flex()
                        .w_full()
                        .max_w(px(264.))
                        .mt(px(2.))
                        .gap(px(8.))
                        .justify_center()
                        .items_center()
                        .child(
                            div()
                                .id("card-unlock-submit")
                                .flex_1()
                                .h(px(30.))
                                .rounded(px(7.))
                                .bg(t::amber())
                                .text_color(t::bg0())
                                .text_size(px(12.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|h| h.bg(t::amber_hover()))
                                .active(|a| a.bg(t::amber_active()))
                                .pressable()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_unlock(window, cx);
                                }))
                                .child("解锁查看"),
                        )
                        .child(
                            div()
                                .id("card-unlock-decrypt")
                                .px(px(12.))
                                .h(px(30.))
                                .rounded(px(7.))
                                .bg(t::bg3())
                                .border_1()
                                .border_color(t::line())
                                .text_color(t::fg2())
                                .text_size(px(12.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|h| h.bg(t::bg4()).text_color(t::fg()))
                                .pressable()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_remove_encryption(window, cx);
                                }))
                                .child("永久解密"),
                        ),
                )
                .into_any_element()
        } else {
            match self.crypto_panel {
                CardCryptoPanel::Encrypt => v_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .items_center()
                    .justify_center()
                    .px(px(22.))
                    .py(px(12.))
                    .gap(px(8.))
                    .bg(t::bg2())
                    .child(badge(LucideIcon::Lock, t::amber(), t::amber_bg()))
                    .child(
                        v_flex()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t::fg())
                                    .child("为此笔记设置密码加密"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(t::fg3())
                                    .child("加密后内容将以密文存储，需密码解锁"),
                            ),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(264.))
                            .gap(px(6.))
                            .mt(px(2.))
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .child(FormInput::new(&self.pwd_input).small().mask_toggle())
                                    .child(self.pwd_caret.clone()),
                            )
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .child(
                                        FormInput::new(&self.pwd_confirm_input)
                                            .small()
                                            .mask_toggle(),
                                    )
                                    .child(self.pwd_confirm_caret.clone()),
                            ),
                    )
                    .when_some(self.crypto_error.clone(), |s, err| {
                        s.child(div().text_size(px(11.5)).text_color(t::red()).child(err))
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .max_w(px(264.))
                            .mt(px(2.))
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div()
                                    .id("card-enc-cancel")
                                    .px(px(14.))
                                    .h(px(30.))
                                    .rounded(px(7.))
                                    .bg(t::bg3())
                                    .border_1()
                                    .border_color(t::line())
                                    .text_color(t::fg2())
                                    .text_size(px(12.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|h| h.bg(t::bg4()).text_color(t::fg()))
                                    .pressable()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_crypto_panel(window, cx);
                                    }))
                                    .child("取消"),
                            )
                            .child(
                                div()
                                    .id("card-enc-submit")
                                    .flex_1()
                                    .h(px(30.))
                                    .rounded(px(7.))
                                    .bg(t::amber())
                                    .text_color(t::bg0())
                                    .text_size(px(12.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|h| h.bg(t::amber_hover()))
                                    .active(|a| a.bg(t::amber_active()))
                                    .pressable()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit_encrypt(window, cx);
                                    }))
                                    .child("确认加密"),
                            ),
                    )
                    .into_any_element(),

                CardCryptoPanel::UnlockedActions => v_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .items_center()
                    .justify_center()
                    .px(px(22.))
                    .py(px(14.))
                    .gap(px(10.))
                    .bg(t::bg2())
                    .child(badge(LucideIcon::LockOpen, t::unlocked(), t::unlocked_bg()))
                    .child(
                        v_flex()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t::fg())
                                    .child("当前已临时解锁"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(t::fg3())
                                    .child("编辑内容将自动加密保存"),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .max_w(px(264.))
                            .mt(px(4.))
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div()
                                    .id("card-lock-now")
                                    .flex_1()
                                    .h(px(30.))
                                    .rounded(px(7.))
                                    .bg(t::amber())
                                    .text_color(t::bg0())
                                    .text_size(px(12.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|h| h.bg(t::amber_hover()))
                                    .active(|a| a.bg(t::amber_active()))
                                    .pressable()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.lock_immediately(window, cx);
                                    }))
                                    .child("立即锁定"),
                            )
                            .child(
                                div()
                                    .id("card-decrypt-open")
                                    .flex_1()
                                    .h(px(30.))
                                    .rounded(px(7.))
                                    .bg(t::bg3())
                                    .border_1()
                                    .border_color(t::line())
                                    .text_color(t::fg())
                                    .text_size(px(12.))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|h| h.bg(t::bg4()))
                                    .pressable()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.crypto_panel = CardCryptoPanel::DecryptRemove;
                                        this.panel_start = (this.transition
                                            == CardTransition::Idle)
                                            .then(Instant::now);
                                        this.clear_crypto_inputs(window, cx);
                                        this.focus_password(window, cx);
                                        cx.notify();
                                    }))
                                    .child("永久解密"),
                            ),
                    )
                    .child(
                        div()
                            .id("card-unlocked-back")
                            .px(px(12.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .text_size(px(11.5))
                            .text_color(t::fg3())
                            .hover(|h| h.text_color(t::fg()).bg(t::bg3()))
                            .pressable()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_crypto_panel(window, cx);
                            }))
                            .child("返回继续编辑"),
                    )
                    .into_any_element(),

                CardCryptoPanel::DecryptRemove => v_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .items_center()
                    .justify_center()
                    .px(px(22.))
                    .py(px(14.))
                    .gap(px(9.))
                    .bg(t::bg2())
                    .child(badge(LucideIcon::LockOpen, t::teal(), t::teal_bg()))
                    .child(
                        v_flex()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t::fg())
                                    .child("验证密码以永久取消加密"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(t::fg3())
                                    .child("确认后此笔记将恢复为明文保存"),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .max_w(px(264.))
                            .mt(px(2.))
                            .child(FormInput::new(&self.pwd_input).small().mask_toggle())
                            .child(self.pwd_caret.clone()),
                    )
                    .when_some(self.crypto_error.clone(), |s, err| {
                        s.child(div().text_size(px(11.5)).text_color(t::red()).child(err))
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .max_w(px(264.))
                            .mt(px(2.))
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div()
                                    .id("card-dec-cancel")
                                    .px(px(14.))
                                    .h(px(30.))
                                    .rounded(px(7.))
                                    .bg(t::bg3())
                                    .border_1()
                                    .border_color(t::line())
                                    .text_color(t::fg2())
                                    .text_size(px(12.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|h| h.bg(t::bg4()).text_color(t::fg()))
                                    .pressable()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_crypto_panel(window, cx);
                                    }))
                                    .child("取消"),
                            )
                            .child(
                                div()
                                    .id("card-dec-submit")
                                    .flex_1()
                                    .h(px(30.))
                                    .rounded(px(7.))
                                    .bg(t::teal())
                                    .text_color(t::bg0())
                                    .text_size(px(12.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .pressable()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit_remove_encryption(window, cx);
                                    }))
                                    .child("确认解密"),
                            ),
                    )
                    .into_any_element(),

                CardCryptoPanel::None => div().flex_1().into_any_element(),
            }
        };

        div()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .flex()
            .child(body)
            .opacity(self.panel_start.map_or(1., |start| {
                0.25 + 0.75 * ease_out_cubic((start.elapsed().as_secs_f32() / 0.165).min(1.))
            }))
            .into_any_element()
    }

    fn render_expanded_card(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let locked = self.is_locked();
        let unlocked_enc = self.encrypted && !locked;
        let show_crypto_overlay = locked || self.crypto_panel != CardCryptoPanel::None;
        let active = window.is_window_active();
        let border_col = if self.pinned {
            t::amber()
        } else if active {
            t::line2()
        } else {
            t::line()
        };

        let card =
            v_flex()
                .id(("desktop-card-root", self.card_id as usize))
                .child(super::app_lock::mouse_activity())
                .capture_key_down(super::app_lock::card_key)
                .font_family(cx.theme().font_family.clone())
                .text_color(t::fg())
                .track_focus(&self.focus_handle)
                .tab_group()
                .size_full()
                .rounded(px(12.))
                .bg(t::bg2())
                .border_1()
                .border_color(border_col)
                .overflow_hidden()
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                    let key = ev.keystroke.key.as_str();
                    let mods = ev.keystroke.modifiers;
                    // Transparent card windows have no component Root to advance focus.
                    // The multiline editor consumes indentation before this bubble handler.
                    if key == "tab" && !mods.control && !mods.alt && !mods.platform {
                        window.prevent_default();
                        cx.stop_propagation();
                        if mods.shift {
                            window.focus_prev(cx);
                        } else {
                            window.focus_next(cx);
                        }
                    } else if key == "escape" {
                        cx.stop_propagation();
                        if this.crypto_panel != CardCryptoPanel::None {
                            this.close_crypto_panel(window, cx);
                        } else if !this.pinned {
                            this.dock_to_right(window, cx);
                        }
                    } else if this.backend.config.try_read().is_ok_and(|cfg| {
                        super::state::shortcut_matches(ev, &cfg.shortcuts.save_now)
                    }) {
                        cx.stop_propagation();
                        this.flush_save(cx);
                    }
                }))
                // ===== Header Bar (Left-drag to move card) =====
                .child(
                    h_flex()
                        .id("card-header-drag")
                        .flex_shrink_0()
                        .h(px(38.))
                        .px(px(8.))
                        .gap(px(4.))
                        .items_center()
                        .rounded_t(px(11.))
                        .bg(t::bg1())
                        .border_b_1()
                        .border_color(t::line())
                        .cursor_grab()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _ev: &MouseDownEvent, window, cx| {
                                let Some(native) = this.native else {
                                    return;
                                };
                                if let Some(cursor) = native.cursor_pos() {
                                    let start_rect = native.frame().unwrap_or(this.expanded_rect);
                                    this.start_drag(
                                        DragKind::MoveExpanded {
                                            start_cursor: cursor,
                                            start_rect,
                                        },
                                        false,
                                        window,
                                        cx,
                                    );
                                }
                            }),
                        )
                        // Drag grip icon
                        .child(
                            Icon::new(LucideIcon::GripVertical)
                                .size(px(13.))
                                .text_color(t::fg3()),
                        )
                        // Compact bold title area (keeps plenty of empty header space for dragging)
                        .child(if show_crypto_overlay {
                            div()
                                .max_w(px(142.))
                                .px(px(4.))
                                .text_size(px(13.))
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(t::fg())
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(self.display_title(cx))
                                .into_any_element()
                        } else {
                            div()
                                .relative()
                                .w(px(136.))
                                .h(px(26.))
                                .rounded(px(5.))
                                .hover(|h| h.bg(t::hover_subtle()))
                                .flex()
                                .items_center()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    Input::new(&self.title_input)
                                        .appearance(false)
                                        .bordered(false)
                                        .xsmall()
                                        .text_size(px(13.))
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(t::fg()),
                                )
                                .child(self.title_caret.clone())
                                .into_any_element()
                        })
                        // Flexible empty drag spacer in the middle of the header
                        .child(div().flex_1().h_full())
                        // Right action buttons
                        .child(
                            h_flex()
                                .gap(px(2.))
                                .items_center()
                                .flex_shrink_0()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                // Encrypt / Unlock / Lock button
                                .child(
                                    div()
                                        .id("card-btn-crypto")
                                        .w(px(26.))
                                        .h(px(26.))
                                        .rounded(px(6.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .pressable()
                                        .bg(if unlocked_enc {
                                            t::unlocked_bg()
                                        } else if locked
                                            || self.crypto_panel == CardCryptoPanel::Encrypt
                                        {
                                            t::amber_bg()
                                        } else {
                                            gpui::transparent_black()
                                        })
                                        .hover(|h| {
                                            h.bg(if unlocked_enc {
                                                t::unlocked_bg_hover()
                                            } else if locked {
                                                t::amber_bg_hover()
                                            } else {
                                                t::bg3()
                                            })
                                        })
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.on_click_crypto_btn(window, cx);
                                        }))
                                        .child(
                                            Icon::new(if unlocked_enc {
                                                LucideIcon::LockOpen
                                            } else {
                                                LucideIcon::Lock
                                            })
                                            .size(px(13.5))
                                            .text_color(if unlocked_enc {
                                                t::unlocked()
                                            } else if locked
                                                || self.crypto_panel == CardCryptoPanel::Encrypt
                                            {
                                                t::amber()
                                            } else {
                                                t::fg2()
                                            }),
                                        ),
                                )
                                // Pin to desktop button (stays expanded on blur & disables Dock button)
                                .child(
                                    div()
                                        .id("card-btn-pin")
                                        .w(px(26.))
                                        .h(px(26.))
                                        .rounded(px(6.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .pressable()
                                        .bg(if self.pinned {
                                            t::amber_bg()
                                        } else {
                                            gpui::transparent_black()
                                        })
                                        .hover(|h| {
                                            h.bg(if self.pinned {
                                                t::amber_bg_hover()
                                            } else {
                                                t::bg3()
                                            })
                                        })
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_pin(window, cx);
                                        }))
                                        .child(
                                            Icon::new(if self.pinned {
                                                LucideIcon::Pin
                                            } else {
                                                LucideIcon::PinOff
                                            })
                                            .size(px(13.5))
                                            .text_color(if self.pinned {
                                                t::amber()
                                            } else {
                                                t::fg2()
                                            }),
                                        ),
                                )
                                // Dock to right edge immediately (grayed out & non-clickable when pinned)
                                .child(
                                    div()
                                        .id("card-btn-dock")
                                        .w(px(26.))
                                        .h(px(26.))
                                        .rounded(px(6.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(self.pinned, |s| s.cursor_default())
                                        .when(!self.pinned, |s| {
                                            s.pressable().hover(|h| h.bg(t::bg3())).on_click(
                                                cx.listener(|this, _, window, cx| {
                                                    this.dock_to_right(window, cx);
                                                }),
                                            )
                                        })
                                        .child(
                                            Icon::new(LucideIcon::ArrowRightToLine)
                                                .size(px(13.5))
                                                .text_color(if self.pinned {
                                                    t::fg3().opacity(0.32)
                                                } else {
                                                    t::fg2()
                                                }),
                                        ),
                                )
                                // Open in main MyNote window
                                .when(self.note_id.is_some(), |s| {
                                    s.child(
                                        div()
                                            .id("card-btn-open-main")
                                            .w(px(26.))
                                            .h(px(26.))
                                            .rounded(px(6.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .pressable()
                                            .hover(|h| h.bg(t::bg3()))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.open_in_main_window(cx);
                                            }))
                                            .child(
                                                Icon::new(LucideIcon::ExternalLink)
                                                    .size(px(13.))
                                                    .text_color(t::fg2()),
                                            ),
                                    )
                                })
                                // Close card
                                .child(
                                    div()
                                        .id("card-btn-close")
                                        .w(px(26.))
                                        .h(px(26.))
                                        .rounded(px(6.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .pressable()
                                        .hover(|h| h.bg(t::red_bg()))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.close_card(window, cx);
                                        }))
                                        .child(
                                            Icon::new(IconName::Close)
                                                .size(px(13.))
                                                .text_color(t::fg2()),
                                        ),
                                ),
                        ),
                )
                // ===== Main Content OR Full-Card Security Overlay =====
                .child(if show_crypto_overlay {
                    self.render_full_crypto_view(cx)
                } else {
                    div()
                        .relative()
                        .flex_1()
                        .min_h(px(0.))
                        .w_full()
                        .child(
                            Textarea::new(&self.body_input)
                                .appearance(false)
                                .bordered(false)
                                .px(px(12.))
                                .py(px(10.))
                                .h_full(),
                        )
                        .child(self.body_caret.clone())
                        .into_any_element()
                })
                // ===== Footer Bar + Sleek Inset Resize Grip =====
                .child(
                    h_flex()
                        .relative()
                        .flex_shrink_0()
                        .h(px(30.))
                        .px(px(10.))
                        .pr(px(20.))
                        .items_center()
                        .justify_between()
                        .rounded_b(px(11.))
                        .bg(t::bg1())
                        .border_t_1()
                        .border_color(t::line())
                        .text_size(px(11.))
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .items_center()
                                .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(
                                    if self.is_saving || locked {
                                        t::amber()
                                    } else {
                                        t::teal()
                                    },
                                ))
                                .child(
                                    div()
                                        .px(px(5.))
                                        .py(px(1.))
                                        .rounded(px(4.))
                                        .bg(t::bg3())
                                        .text_color(t::fg2())
                                        .text_size(px(10.5))
                                        .child(self.folder_names.label(&self.folder)),
                                )
                                .child(div().text_color(t::fg3()).child(self.status_text.clone())),
                        )
                        .child(
                            div()
                                .text_color(if self.pinned { t::amber() } else { t::fg3() })
                                .child(if self.pinned {
                                    "已固定置顶"
                                } else {
                                    "失焦自动收回"
                                }),
                        )
                        // Bottom-right curved-friendly resize handle (inset dots never clash with 12px corner arc)
                        .child(
                            div()
                                .id("card-resize-grip")
                                .absolute()
                                .right(px(0.))
                                .bottom(px(0.))
                                .w(px(18.))
                                .h(px(18.))
                                .rounded_br(px(11.))
                                .cursor_nwse_resize()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _ev: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        let Some(native) = this.native else {
                                            return;
                                        };
                                        if let Some(cursor) = native.cursor_pos() {
                                            let start_rect =
                                                native.frame().unwrap_or(this.expanded_rect);
                                            this.start_drag(
                                                DragKind::ResizeExpanded {
                                                    start_cursor: cursor,
                                                    start_rect,
                                                },
                                                false,
                                                window,
                                                cx,
                                            );
                                        }
                                    }),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .right(px(5.))
                                        .bottom(px(5.))
                                        .w(px(2.5))
                                        .h(px(2.5))
                                        .rounded_full()
                                        .bg(t::fg3().opacity(0.6)),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .right(px(9.5))
                                        .bottom(px(5.))
                                        .w(px(2.5))
                                        .h(px(2.5))
                                        .rounded_full()
                                        .bg(t::fg3().opacity(0.45)),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .right(px(5.))
                                        .bottom(px(9.5))
                                        .w(px(2.5))
                                        .h(px(2.5))
                                        .rounded_full()
                                        .bg(t::fg3().opacity(0.45)),
                                ),
                        ),
                );

        card.opacity(self.current_opacity()).into_any_element()
    }
}

impl Render for DesktopCardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if super::app_lock::locked(cx) {
            window.blur(cx);
            return div()
                .size_full()
                .bg(t::bg1())
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(gpui_kit_assets::IconName::Lock)
                        .xsmall()
                        .text_color(t::fg3()),
                )
                .into_any_element();
        }
        if cx.reduce_motion()
            || self
                .panel_start
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(165))
        {
            self.panel_start = None;
        }
        if self.transition != CardTransition::Idle || self.panel_start.is_some() {
            window.request_animation_frame();
        }
        match self.mode {
            CardMode::DockedRight => self.render_docked_tab(cx),
            CardMode::Expanded => self.render_expanded_card(window, cx),
        }
    }
}

#[cfg(all(test, windows))]
pub(super) async fn check_restore(
    backend: Arc<AppBackend>,
    ids: &[String],
    cx: &mut gpui::AsyncApp,
) {
    use DesktopCardManager as Manager;
    let background = cx.background_executor().clone();
    let wait = |ms| background.timer(Duration::from_millis(ms));
    let saved = || {
        backend.flush_desktop_cards_config().unwrap();
        let data = std::fs::read(backend.card_config_dir.path().join("config.json")).unwrap();
        let cfg: mynote_core::AppConfig = serde_json::from_slice(&data).unwrap();
        assert_eq!(
            cfg.desktop_cards,
            backend.config.read().unwrap().desktop_cards
        );
        cfg.desktop_cards
            .iter()
            .map(|s| s.note_id.clone())
            .collect::<HashSet<_>>()
    };
    let with_card =
        |cx: &mut gpui::AsyncApp,
         id: &str,
         f: fn(&mut DesktopCardView, &mut Window, &mut Context<DesktopCardView>)| {
            cx.update(|c| {
                let entry = c
                    .global::<Manager>()
                    .cards
                    .values()
                    .find(|card| card.note_id.as_deref() == Some(id))
                    .expect("live note card");
                let (win, view) = (entry.window, entry.view.clone());
                win.update(c, |_, w, c| {
                    w.draw(c).clear(c);
                    view.update(c, |card, c| f(card, w, c)).unwrap();
                })
                .unwrap();
            });
        };
    cx.update(|c| {
        assert!(Manager::toggle_note(backend.clone(), ids[0].clone(), c));
        assert!(!Manager::toggle_note(backend.clone(), ids[0].clone(), c));
        assert!(
            saved().is_empty(),
            "cancelling a pending window must unpin it"
        );
        for id in ids {
            assert!(Manager::toggle_note(backend.clone(), id.clone(), c));
        }
        assert_eq!(saved(), ids.iter().cloned().collect());
        Manager::close_all(&backend, c);
        let _busy = backend.vault.write().unwrap();
        Manager::restore_persisted(backend.clone(), c);
    });
    for _ in 0..100 {
        wait(20).await;
        if cx.update(|c| c.global::<Manager>().cards.len() == 2) {
            break;
        }
    }
    assert_eq!(saved(), ids.iter().cloned().collect());
    with_card(cx, &ids[1], DesktopCardView::dock_to_right);
    wait(520).await;
    with_card(cx, &ids[1], |card, w, c| {
        assert_eq!(card.transition, CardTransition::Idle);
        assert_eq!(card.mode, CardMode::DockedRight);
        card.expand_and_focus(w, c);
    });
    wait(500).await;
    with_card(cx, &ids[1], |card, _, _| {
        assert_eq!(card.transition, CardTransition::Idle);
        assert_eq!(card.mode, CardMode::Expanded);
    });
    cx.update(|c| Manager::restore_persisted(backend.clone(), c));
    with_card(cx, &ids[0], DesktopCardView::close_card);
    assert_eq!(saved(), HashSet::from([ids[1].clone()]));
    cx.update(|c| {
        Manager::close_all(&backend, c);
        Manager::restore_persisted(backend.clone(), c);
    });
    wait(420).await;
    assert!(!cx.update(|c| Manager::is_note_open(&ids[0], c)));
    with_card(cx, &ids[1], DesktopCardView::close_card);
    assert!(saved().is_empty());
    assert!(
        ids.iter()
            .all(|id| backend.vault.read().unwrap().get_note(id).is_ok())
    );
    eprintln!("desktop note restore, dock, expand, individual close and restart passed");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_fades_do_not_restart_at_resize_or_settle() {
        use CardTransition::*;
        for (out, enter) in [(DockingOut, DockingIn), (ExpandingOut, ExpandingIn)] {
            let mut alpha = 1.;
            for ms in 0..=200 {
                let next = out.opacity(ms as f32, 1.);
                assert!(next <= alpha);
                alpha = next;
            }
            assert_eq!(alpha, 0.);
            for ms in 0..=200 {
                let next = enter.opacity(ms as f32, 0.);
                assert!(next >= alpha);
                alpha = next;
            }
            assert_eq!(alpha, Idle.opacity(0., 0.));
        }
        let interrupted = DockingOut.opacity(80., 1.);
        assert_eq!(ExpandingIn.opacity(0., interrupted), interrupted);
    }

    #[test]
    fn dock_hover_survives_jitter_and_missing_samples() {
        let mut outside = false;
        for sample in [
            Some(true),
            Some(false),
            None,
            Some(false),
            Some(true),
            Some(false),
        ] {
            assert!(!confirmed_dock_exit(&mut outside, sample));
        }
        assert!(confirmed_dock_exit(&mut outside, Some(false)));
        assert!(!confirmed_dock_exit(&mut outside, Some(true)));
    }

    #[test]
    fn failed_card_write_survives_lock_with_note_password() -> anyhow::Result<()> {
        use mynote_core::{
            Vault,
            key_manager::{KeyManager, VaultMode},
        };
        let temp = tempfile::tempdir()?;
        let (key, _) = KeyManager::create(VaultMode::Secure, "master-pass")?;
        let mut vault = Vault::create_secure(temp.path(), key, &Default::default())?;
        let draft = LockedDraft::seal(&vault, "作业", "未落盘的正文", Some("note-password"))?;
        vault.lock();
        assert!(draft.restore(&mut vault).is_err());
        vault.unlock("master-pass")?;
        let note = draft.restore(&mut vault)?;
        assert!(vault.get_note(&note.id)?.encrypted);
        assert_eq!(
            vault
                .decrypt_note_content(&note.id, "note-password", false)?
                .body,
            "未落盘的正文"
        );
        Ok(())
    }

    #[test]
    fn growing_dock_title_moves_only_if_needed() {
        let work = DesktopRect::new(0.0, 0.0, 1920.0, 1040.0);
        let occupied = [(200.0, 120.0)];
        assert_eq!(fit_dock_y(work, 72.0, 90.0, &occupied), 72.0);
        assert!(fit_dock_y(work, 72.0, 180.0, &occupied) >= 320.0 + DOCK_GAP);
    }

    #[test]
    fn multi_card_dock_slots_do_not_overlap() {
        let area = DesktopRect::new(0.0, 0.0, 1920.0, 1040.0);
        let h1 = compute_dock_height("今日待办");
        let y1 = compute_non_overlapping_dock_y(area, h1, &[]);
        let h2 = compute_dock_height("会议记录整理");
        let y2 = compute_non_overlapping_dock_y(area, h2, &[(y1, h1)]);
        assert!(y2 >= y1 + h1 + DOCK_GAP - 0.1, "y1={y1}, h1={h1}, y2={y2}");

        let h3 = compute_dock_height("灵感速记");
        let y3 = compute_non_overlapping_dock_y(area, h3, &[(y1, h1), (y2, h2)]);
        assert!(y3 >= y2 + h2 + DOCK_GAP - 0.1, "y2={y2}, h2={h2}, y3={y3}");
    }

    #[test]
    fn vertical_title_truncates_gracefully() {
        let short = vertical_title_chars("测试标题");
        assert_eq!(short, vec!["测", "试", "标", "题"]);
        let long = vertical_title_chars("这是一个非常非常长的桌面卡片标题");
        assert_eq!(long.len(), 9);
        assert_eq!(long.last().map(String::as_str), Some("…"));
    }

    #[test]
    fn rect_clamp_and_lerp_work_in_work_area() {
        let work = DesktopRect::new(0.0, 28.0, 1440.0, 840.0);
        let offscreen = DesktopRect::new(1600.0, -50.0, 368.0, 316.0).clamp_into(work, 10.0);
        assert!(offscreen.x >= 10.0 && offscreen.right() <= 1430.0);
        assert!(offscreen.y >= 38.0 && offscreen.bottom() <= 858.0);

        let mid = DesktopRect::new(0.0, 0.0, 100.0, 100.0)
            .lerp(DesktopRect::new(100.0, 200.0, 200.0, 300.0), 0.5);
        assert_eq!(mid, DesktopRect::new(50.0, 100.0, 150.0, 200.0));
    }

    #[test]
    fn desktop_card_config_roundtrip() {
        let mut cfg = mynote_core::AppConfig::default();
        cfg.desktop_cards.push(DesktopCardState {
            note_id: "note-1".into(),
            x: 800.0,
            y: 120.0,
            width: 368.0,
            height: 316.0,
            dock_y: 180.0,
            pinned: true,
            docked: false,
        });
        let json = serde_json::to_string(&cfg).unwrap();
        let parsed: mynote_core::AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.desktop_cards.len(), 1);
        assert_eq!(parsed.desktop_cards[0].note_id, "note-1");
        assert!(parsed.desktop_cards[0].pinned);
    }
}
