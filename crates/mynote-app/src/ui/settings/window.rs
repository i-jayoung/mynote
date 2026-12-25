//! macOS Settings uses a real titled window. Its controls belong to AppKit;
//! the data, key recorder and security checks still belong to the main view.
use super::{ActiveOverlay, MyNoteApp, SettingsTab};
use crate::ui::{app_lock, state};
use gpui::{
    AnyElement, AnyWindowHandle, AppContext as _, Bounds, Context, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, Styled, Subscription, WeakEntity, Window, WindowBounds,
    WindowOptions, div, point, px, size,
};
use gpui_component::{FocusTrapElement, Root, TitleBar};
use std::sync::Arc;

pub(in crate::ui) struct SettingsWindow {
    pub(in crate::ui) tab: SettingsTab,
    focus_pending: bool,
    pub(in crate::ui) handle: Option<AnyWindowHandle>,
    token: Arc<()>,
}
struct Panel {
    owner: WeakEntity<MyNoteApp>,
    _observe: Option<Subscription>,
}

impl MyNoteApp {
    pub(in crate::ui) fn request_settings_focus(&mut self) {
        if let Some(state) = &mut self.settings_window {
            state.focus_pending = true;
        } else {
            self.modal_focus_pending = true;
        }
    }

    pub(in crate::ui) fn settings_selected(&self, tab: SettingsTab) -> bool {
        self.settings_window.as_ref().is_some_and(|s| s.tab == tab)
            || self.overlay == ActiveOverlay::Settings(tab)
    }

    pub(in crate::ui) fn is_settings_window(&self, w: &Window) -> bool {
        self.settings_window.as_ref().and_then(|s| s.handle) == Some(w.window_handle())
    }

    // Editor focus and input subscriptions belong to the workspace. End the
    // settings event before borrowing that window and its view again.
    pub(in crate::ui) fn in_workspace(
        &mut self,
        w: &mut Window,
        c: &mut Context<Self>,
        action: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let main = self.workspace_window;
        if w.window_handle() == main {
            action(self, w, c);
            return;
        }
        let owner = c.weak_entity();
        let source = w.window_handle();
        c.defer(move |c| {
            let _ = main.update(c, |_, w, c| {
                let _ = owner.update(c, |a, c| {
                    if a.settings_window.as_ref().and_then(|s| s.handle) == Some(source) {
                        if !cfg!(test) {
                            w.activate_window();
                        }
                        action(a, w, c);
                    }
                });
            });
        });
    }

    pub(in crate::ui) fn settings_key(
        &mut self,
        ev: &KeyDownEvent,
        w: &mut Window,
        c: &mut Context<Self>,
    ) -> bool {
        if !self.is_settings_window(w) {
            return false;
        }
        self.guard.activity = std::time::Instant::now();
        if self.recording_shortcut.is_some() {
            self.handle_shortcut_keydown(ev, c);
        } else if state::shortcut_matches(ev, "escape") || state::shortcut_matches(ev, "cmd-w") {
            self.dismiss_settings_window(c);
        } else {
            return false;
        }
        true
    }

    pub(in crate::ui) fn dismiss_settings_window(&mut self, c: &mut Context<Self>) {
        let Some(state) = self.settings_window.take() else {
            return;
        };
        self.recording_shortcut = None;
        self.app_lock.reset_form();
        if let Some(handle) = state.handle {
            c.defer(move |c| {
                let _ = handle.update(c, |_, w, _| w.remove_window());
            });
        }
        c.notify();
    }

    pub(in crate::ui) fn open_settings_window(&mut self, tab: SettingsTab, c: &mut Context<Self>) {
        if self.guard.locked
            || app_lock::locked(c)
            || self.guard.exclusive()
            || self.guard.quitting.is_some()
        {
            return;
        }
        self.recording_shortcut = None;
        if let Some(state) = &mut self.settings_window {
            state.tab = tab;
            state.focus_pending = true;
            if let Some(handle) = state.handle
                && !cfg!(test)
            {
                c.defer(move |c| {
                    let _ = handle.update(c, |_, w, _| w.activate_window());
                });
            }
            c.notify();
            return;
        }
        let token = Arc::new(());
        self.settings_window = Some(SettingsWindow {
            tab,
            handle: None,
            token: token.clone(),
            focus_pending: true,
        });
        let mut title = TitleBar::title_bar_options();
        title.title = Some("设置".into());
        title.appears_transparent = true;
        title.traffic_light_position = Some(point(px(14.), px(16.)));
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(820.), px(580.)),
                c,
            ))),
            window_min_size: Some(size(px(640.), px(400.))),
            titlebar: Some(title),
            app_owns_titlebar_drag: cfg!(target_os = "macos"),
            show: !cfg!(test),
            focus: !cfg!(test),
            ..Default::default()
        };
        let owner = c.weak_entity();
        let pending = token.clone();
        let open = c.open_window(opts, move |w, c| {
            let handle = w.window_handle();
            let valid = owner
                .update(c, |a, c| {
                    let Some(state) = a
                        .settings_window
                        .as_mut()
                        .filter(|s| Arc::ptr_eq(&s.token, &pending))
                    else {
                        return false;
                    };
                    state.handle = Some(handle);
                    // Inputs created for a previous window must not bring back
                    // its password, undo history or visibility toggle.
                    a.guard.reset_settings_passwords(w, c);
                    a.backup.mask(w, c);
                    c.notify();
                    true
                })
                .unwrap_or(false);
            let close = owner.clone();
            w.on_window_should_close(c, move |_, c| {
                let _ = close.update(c, |a, c| {
                    if a.settings_window.as_ref().and_then(|s| s.handle) == Some(handle) {
                        a.settings_window = None;
                        a.recording_shortcut = None;
                        a.app_lock.reset_form();
                        c.notify();
                    }
                });
                true
            });
            let panel = c.new(|c| {
                let observe = owner
                    .upgrade()
                    .map(|app| c.observe(&app, |_, _, c| c.notify()));
                Panel {
                    owner,
                    _observe: observe,
                }
            });
            let root = c.new(|c| Root::new(panel, w, c));
            if !valid {
                w.remove_window();
            }
            root
        });
        c.spawn(async move |weak, c| {
            if open.await.is_err() {
                let _ = weak.update(c, |a, c| {
                    if a.settings_window
                        .as_ref()
                        .is_some_and(|s| Arc::ptr_eq(&s.token, &token))
                    {
                        let tab = a.settings_window.take().unwrap().tab;
                        a.overlay = ActiveOverlay::Settings(tab);
                        a.modal_focus_pending = true;
                        c.notify();
                    }
                });
            }
        })
        .detach();
        c.notify();
    }
}

impl Render for Panel {
    fn render(&mut self, w: &mut Window, c: &mut Context<Self>) -> impl IntoElement {
        let content = self
            .owner
            .update(c, |a, c| -> Option<AnyElement> {
                if !a.is_settings_window(w)
                    || app_lock::locked(c)
                    || a.guard.locked
                    || a.guard.exclusive()
                    || a.guard.quitting.is_some()
                {
                    return None;
                }
                let state = a.settings_window.as_mut()?;
                let tab = state.tab;
                if std::mem::take(&mut state.focus_pending) {
                    w.focus(&a.overlay_focus, c);
                }
                a.prepare_app_lock_form(w, c);
                Some(
                    div()
                        .relative()
                        .size_full()
                        .bg(crate::theme::bg2())
                        .child(app_lock::mouse_activity())
                        .child(a.render_settings_modal(tab, w, c).into_any_element())
                        .children(a.render_operation_toast(w, c))
                        .tab_group()
                        .focus_trap("settings-scope", &a.overlay_focus)
                        .into_any_element(),
                )
            })
            .ok()
            .flatten();
        content.unwrap_or_else(|| {
            w.remove_window();
            div().into_any_element()
        })
    }
}
