//! The application lock hides the UI. Vault encryption and its key lifetime stay independent.
use super::MyNoteApp;
use super::editor::SmoothCaretOverlay;
use super::helpers::ease_out_cubic;
use super::helpers::{FormInput, Pressable as _, action_btn, section_h3, section_hint};
use super::state::SettingsTab;
use crate::backend::AuthRateLimiter;
use crate::theme as t;
use gpui::prelude::FluentBuilder as _;
use gpui::{Animation, AnimationExt, AppContext as _, SharedString};
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::{Icon, h_flex, input::InputState, v_flex};
use gpui_kit_assets::IconName;
use mynote_core::app_lock::{Options, Profile, scope};
use std::time::Duration;
use std::time::Instant;
use zeroize::Zeroizing;

const PRESETS: [u32; 7] = [1, 3, 5, 10, 15, 30, 0];

#[cfg(all(test, windows))]
pub(super) fn check_native_lock(view: &Entity<MyNoteApp>, w: &mut Window, cx: &mut App) {
    view.update(cx, |a, cx| {
        a.close_overlay(cx);
        a.capture.draft = zeroize::Zeroizing::new(String::from("draft before lock"));
        a.app_lock
            .profile
            .save(
                &a.app_lock.path,
                Options::default(),
                Some("test-only"),
                false,
            )
            .unwrap();
        cx.global_mut::<Activity>().enabled = true;
        cx.global_mut::<Activity>().last = Instant::now() - Duration::from_secs(301);
    });
    w.draw(cx).clear(cx);
    let key = |spec: &'static str, w: &mut Window, cx: &mut App| {
        w.dispatch_event(
            gpui::PlatformInput::KeyDown(KeyDownEvent {
                keystroke: gpui::Keystroke::parse(spec).unwrap(),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
    };
    key("left", w, cx);
    assert!(cx.global::<Activity>().last.elapsed() < Duration::from_secs(5));
    key("ctrl-l", w, cx);
    assert!(locked(cx));
    for (password, expected) in [("incorrect", true), ("test-only", false)] {
        w.draw(cx).clear(cx);
        view.update(cx, |a, cx| {
            a.app_lock
                .unlock
                .as_ref()
                .unwrap()
                .state
                .update(cx, |s, c| s.set_value(password, w, c));
            a.unlock_app(w, cx);
            assert_eq!(locked(cx), expected);
        });
    }
    w.draw(cx).clear(cx);
    view.update(cx, |a, cx| {
        assert_eq!(a.capture.draft.as_str(), "draft before lock");
        cx.global_mut::<Activity>().last = Instant::now() - Duration::from_secs(301);
        a.poll_app_lock(false, w, cx);
        assert!(locked(cx));
    });
    println!("native app lock, idle tracking, wrong password and draft restore passed");
}

// Cards and the main window share a clock. Background sync and repaints never reset it.
struct Activity {
    scope: String,
    shortcut: String,
    last: Instant,
    locked: bool,
    enabled: bool,
    requested: bool,
}
impl gpui::Global for Activity {}

pub(super) fn locked(cx: &App) -> bool {
    cx.try_global::<Activity>().is_some_and(|a| a.locked)
}

pub(super) fn touch(cx: &mut App) {
    if cx.has_global::<Activity>() {
        cx.global_mut::<Activity>().last = Instant::now();
    }
}

pub(super) fn set_shortcut(shortcut: &str, cx: &mut App) {
    if cx.has_global::<Activity>() {
        cx.global_mut::<Activity>().shortcut = shortcut.to_owned();
    }
}

fn lock_key(ev: &KeyDownEvent, cx: &App) -> bool {
    let Some(activity) = cx.try_global::<Activity>() else {
        return false;
    };
    super::state::shortcut_matches(ev, &activity.shortcut)
}

pub(super) fn card_key(ev: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    touch(cx);
    if lock_key(ev, cx) && cx.try_global::<Activity>().is_some_and(|a| a.enabled) {
        cx.global_mut::<Activity>().requested = true;
        window.prevent_default();
        cx.stop_propagation();
    }
}

pub(super) fn mouse_activity() -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        |_, (), window, _| {
            window.on_mouse_event::<gpui::MouseDownEvent>(|_, phase, _, cx| {
                if phase.capture() {
                    touch(cx);
                }
            });
            window.on_mouse_event::<gpui::ScrollEvent>(|_, phase, _, cx| {
                if phase.capture() {
                    touch(cx);
                }
            });
            window.on_mouse_event::<gpui::MouseMoveEvent>(|_, phase, _, cx| {
                if phase.capture() {
                    touch(cx);
                }
            });
        },
    )
    .absolute()
    .size_full()
}

// Keep the animation and its input together so clearing passwords drops both.
struct LockInput {
    state: Entity<InputState>,
    caret: Entity<SmoothCaretOverlay>,
}

impl LockInput {
    fn new(
        hint: &'static str,
        value: &str,
        secret: bool,
        w: &mut Window,
        cx: &mut Context<MyNoteApp>,
    ) -> Self {
        let state = super::security::field(hint, value, secret, w, cx);
        let caret = cx.new(|cx| SmoothCaretOverlay::for_input(&state, t::bg2(), cx));
        Self { state, caret }
    }

    fn view(&self) -> gpui::Div {
        div()
            .relative()
            .w_full()
            .child(FormInput::new(&self.state))
            .child(self.caret.clone())
    }
}

struct Fields {
    current: LockInput,
    new: LockInput,
    confirm: LockInput,
    minutes: LockInput,
    options: Options,
    custom: bool,
}

pub(super) struct AppLock {
    scope: String,
    path: std::path::PathBuf,
    profile: Profile,
    unavailable: bool,
    fields: Option<Fields>,
    unlock: Option<LockInput>,
    pub(super) lock_seq: usize,
    previous_focus: Option<FocusHandle>,
    message: String,
}

impl AppLock {
    pub(super) fn new(
        config: &mynote_core::AppConfig,
        config_path: std::path::PathBuf,
        backend: &crate::backend::AppBackend,
        cx: &mut App,
    ) -> Self {
        let scope = scope(config);
        let path = config_path.with_file_name(format!("app-lock-{scope}.json"));
        let loaded = Profile::load(&path);
        let unavailable = loaded.is_err();
        let profile = loaded.unwrap_or_default();
        let enabled = profile.enabled();
        // Rebuilding the same space (e.g. secure vault auto-lock) must neither
        // unlock an existing app lock nor count as starting the application.
        let previous = cx.try_global::<Activity>().filter(|a| a.scope == scope);
        let locked =
            unavailable || (enabled && previous.map_or(profile.options.startup, |a| a.locked));
        backend.set_app_locked(locked);
        cx.set_global(Activity {
            scope: scope.clone(),
            shortcut: config.shortcuts.lock_app.clone(),
            last: previous.map_or_else(Instant::now, |a| a.last),
            enabled,
            locked,
            requested: false,
        });
        Self {
            scope,
            path,
            profile,
            unavailable,
            fields: None,
            unlock: None,
            lock_seq: 0,
            previous_focus: None,
            message: String::new(),
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.profile.enabled()
    }

    pub(super) fn reset_form(&mut self) {
        self.fields = None;
        self.message.clear();
    }

    fn authenticate(&self, password: &str, limiter: &AuthRateLimiter) -> Result<(), String> {
        let key = format!("app-lock:{}", self.scope);
        let wait = |s| AuthRateLimiter::format_lockout_zh("应用解锁", s);
        limiter.check(&key).map_err(wait)?;
        if !self.profile.verify(password) {
            return Err(limiter
                .record_decrypt_failure(&key)
                .map(wait)
                .unwrap_or_else(|| "应用锁密码不正确，请重试".into()));
        }
        limiter.record_success(&key);
        Ok(())
    }
}

impl MyNoteApp {
    pub(super) fn poll_app_lock(
        &mut self,
        screen_locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clock = cx.global::<Activity>();
        if !clock.enabled || clock.locked {
            return;
        }
        let o = self.app_lock.profile.options;
        if clock.requested
            || (o.screen && screen_locked)
            || (o.minutes != 0 && clock.last.elapsed().as_secs() >= u64::from(o.minutes) * 60)
        {
            self.lock_app(window, cx);
        }
    }

    pub(super) fn lock_on_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.app_lock.profile.options.tray {
            self.lock_app(window, cx);
        }
    }

    pub(super) fn app_lock_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        touch(cx);
        if !lock_key(ev, cx) {
            return false;
        }
        window.prevent_default();
        cx.stop_propagation();
        if self.app_lock.enabled() {
            self.lock_app(window, cx);
        } else if self.config.secure && self.config.local_path.is_none() {
            self.lock_vault(window, cx);
        } else {
            self.open_settings(SettingsTab::Privacy, cx);
            self.show_toast("请先为当前空间设置应用锁密码", false, cx);
        }
        true
    }

    pub(super) fn lock_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.app_lock.enabled() || locked(cx) {
            return;
        }
        let clock = cx.global_mut::<Activity>();
        clock.locked = true;
        self.backend.set_app_locked(true);
        self.backend.vault_signal("vault_locked");
        self.undo = None;
        self.toast = None;
        self.toast_task = None;
        self.app_lock.lock_seq = self.app_lock.lock_seq.wrapping_add(1);
        clock.requested = false;
        self.dismiss_settings_window(cx);
        self.app_lock.previous_focus = window.focused(cx);
        self.capture.suspend(cx);
        self.app_lock.reset_form();
        self.recording_shortcut = None;
        self.tab_ui.resizing = None;
        self.modal_focus_pending = false;
        // Retain the editor and card entities even on a failed write. Never lose a draft
        // or leave a card visible just because its file is currently unavailable.
        self.flush_save_sync(cx);
        self.flush_desktop_cards(cx);
        self.checkpoint_workspace(true, cx);
        window.focus(&self.focus_handle, cx);
        cx.refresh_windows();
        cx.notify();
    }

    fn unlock_app(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !locked(cx) || self.app_lock.unavailable {
            return;
        }
        let Some(input) = self.app_lock.unlock.take() else {
            return;
        };
        let pass = Zeroizing::new(input.state.read(cx).value().to_string());
        if pass.is_empty() {
            self.app_lock.message = "请输入应用锁密码".into();
        } else if let Err(message) = self
            .app_lock
            .authenticate(&pass, &self.backend.auth_limiter)
        {
            self.app_lock.message = message;
        } else {
            self.app_lock.message.clear();
            cx.global_mut::<Activity>().locked = false;
            self.backend.set_app_locked(false);
            self.workspace_reveal_seq = self.workspace_reveal_seq.wrapping_add(1).max(1);
            touch(cx);
            self.guard.activity = Instant::now();
            let focus = self
                .app_lock
                .previous_focus
                .take()
                .unwrap_or_else(|| self.focus_handle.clone());
            w.focus(&focus, cx);
            cx.refresh_windows();
        }
        cx.notify();
    }

    pub(super) fn app_lock_screen(&mut self, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut panel = v_flex()
            .w(px(352.))
            .p(px(28.))
            .gap(px(14.))
            .items_center()
            .rounded(px(16.))
            .border_1()
            .border_color(t::line())
            .bg(t::bg1())
            .child(
                Icon::new(IconName::Lock)
                    .size(px(28.))
                    .text_color(t::amber()),
            )
            .child(
                div()
                    .text_size(px(19.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("MyNote 已锁定"),
            )
            .child(section_hint(if self.config.local_path.is_some() {
                "云端空间 · 应用锁"
            } else {
                "本地空间 · 应用锁"
            }));
        if self.app_lock.unavailable {
            panel = panel.child(section_hint(
                "无法读取应用锁配置。请检查本机配置文件后重新启动。",
            ));
        } else {
            let input = self
                .app_lock
                .unlock
                .get_or_insert_with(|| LockInput::new("请输入应用锁密码", "", true, w, cx));
            if !input.state.read(cx).focus_handle(cx).is_focused(w) {
                input.state.update(cx, |s, cx| s.focus(w, cx));
            }
            panel = panel
                .child(input.view())
                .when(!self.app_lock.message.is_empty(), |p| {
                    p.child(
                        div()
                            .text_size(px(12.))
                            .text_color(t::red())
                            .child(self.app_lock.message.clone()),
                    )
                })
                .child(
                    action_btn("unlock-app", "解锁", true)
                        .w_full()
                        .py(px(9.))
                        .text_center()
                        .on_click(cx.listener(|this, _, w, cx| this.unlock_app(w, cx))),
                );
        }
        // Paint an opaque background on the first locked frame. Only the
        // password panel moves, never the underlying workspace.
        let panel = if cx.reduce_motion() {
            panel.into_any_element()
        } else {
            let id: SharedString = format!("app-lock-panel-{}", self.app_lock.lock_seq).into();
            panel
                .relative()
                .with_animation(
                    id,
                    Animation::new(Duration::from_millis(crate::ui::motion::LOCK))
                        .with_easing(ease_out_cubic),
                    |el, d| el.opacity(0.35 + 0.65 * d).top(px(7. * (1. - d))),
                )
                .into_any_element()
        };
        v_flex()
            .size_full()
            .bg(t::bg0())
            .text_color(t::fg())
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, w, cx| {
                if ev.keystroke.key == "enter" {
                    w.prevent_default();
                    cx.stop_propagation();
                    this.unlock_app(w, cx);
                }
            }))
            .child(self.render_minimal_titlebar(w, true, cx))
            .child(
                v_flex()
                    .flex_1()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .child(panel),
            )
            .into_any_element()
    }

    pub(super) fn prepare_app_lock_form(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_selected(SettingsTab::Privacy) {
            if self.app_lock.fields.is_some() {
                self.app_lock.reset_form();
            }
            return;
        }
        let p = &mut self.app_lock;
        if p.fields.is_some() {
            return;
        }
        let options = p.profile.options;
        let custom = !PRESETS.contains(&options.minutes);
        let value = if custom {
            options.minutes.to_string()
        } else {
            String::new()
        };
        let hint = if p.enabled() {
            "新密码（留空则不修改）"
        } else {
            "设置应用锁密码（至少 6 个字符）"
        };
        p.fields = Some(Fields {
            current: LockInput::new("当前应用锁密码", "", true, w, cx),
            new: LockInput::new(hint, "", true, w, cx),
            confirm: LockInput::new("再次输入新密码", "", true, w, cx),
            minutes: LockInput::new("输入分钟数", &value, false, w, cx),
            options,
            custom,
        });
    }

    fn save_app_lock(&mut self, disable: bool, cx: &mut Context<Self>) -> Result<(), String> {
        let p = &mut self.app_lock;
        let Some(fields) = &p.fields else {
            return Ok(());
        };
        let mut options = fields.options;
        let new = Zeroizing::new(fields.new.state.read(cx).value().to_string());
        if !disable {
            if fields.custom {
                options.minutes = fields
                    .minutes
                    .state
                    .read(cx)
                    .value()
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|m| *m > 0)
                    .ok_or("请输入大于 0 的整数分钟数")?;
            }
            if (!p.enabled() || !new.is_empty()) && new.trim().chars().count() < 6 {
                return Err("应用锁密码至少需要 6 个字符".into());
            }
            if new.as_str() != fields.confirm.state.read(cx).value().as_ref() {
                return Err("两次输入的新密码不一致".into());
            }
        }
        if p.enabled() {
            let current = Zeroizing::new(fields.current.state.read(cx).value().to_string());
            if current.is_empty() {
                return Err("请输入当前应用锁密码".into());
            }
            p.authenticate(&current, &self.backend.auth_limiter)?;
        }
        p.profile
            .save(
                &p.path,
                options,
                (!new.is_empty()).then_some(new.as_str()),
                disable,
            )
            .map_err(|_| "无法写入应用锁设置，请检查本机配置目录".to_string())?;
        p.reset_form();
        cx.global_mut::<Activity>().enabled = p.enabled();
        if disable {
            cx.global_mut::<Activity>().locked = false;
            self.backend.set_app_locked(false);
        }
        touch(cx);
        self.show_toast(
            if disable {
                "已关闭当前空间的应用锁"
            } else {
                "已保存当前空间的应用锁设置"
            },
            false,
            cx,
        );
        Ok(())
    }

    pub(super) fn privacy_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.app_lock;
        let Some(f) = &p.fields else {
            return div().into_any_element();
        };
        let enabled = p.enabled();
        let option = |id: &'static str,
                      title: &'static str,
                      get: fn(&mut Options) -> &mut bool,
                      cx: &mut Context<Self>| {
            let mut options = f.options;
            let on = *get(&mut options);
            h_flex()
                .id(id)
                .h(px(34.))
                .w_full()
                .items_center()
                .justify_between()
                .pressable()
                .child(title)
                .child(
                    h_flex()
                        .w(px(32.))
                        .h(px(18.))
                        .px(px(3.))
                        .items_center()
                        .rounded(px(10.))
                        .bg(if on { t::amber() } else { t::bg4() })
                        .when(on, |s| s.justify_end())
                        .child(div().size(px(12.)).rounded(px(6.)).bg(if on {
                            t::bg0()
                        } else {
                            t::fg2()
                        })),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = &mut this.app_lock.fields {
                        let flag = get(&mut form.options);
                        *flag = !*flag;
                        cx.notify();
                    }
                }))
        };
        let submit = |disable, cx: &mut Context<Self>| {
            let label = if disable {
                "关闭应用锁"
            } else if enabled {
                "保存设置"
            } else {
                "启用应用锁"
            };
            action_btn(
                if disable {
                    "disable-app-lock"
                } else {
                    "save-app-lock"
                },
                label,
                !disable,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Err(message) = this.save_app_lock(disable, cx) {
                    this.app_lock.message = message;
                }
                cx.notify();
            }))
        };
        let mut choices = h_flex().w_full().flex_wrap().gap(px(5.));
        for (i, minutes) in PRESETS.into_iter().map(Some).chain([None]).enumerate() {
            let selected = if f.custom {
                minutes.is_none()
            } else {
                minutes == Some(f.options.minutes)
            };
            let label = match minutes {
                Some(0) => "永不".into(),
                None => "自定义".into(),
                Some(m) => format!("{m}"),
            };
            choices = choices.child(
                div()
                    .id(("idle-minutes", i))
                    .rounded(px(6.))
                    .px(px(10.))
                    .py(px(5.))
                    .text_size(px(12.))
                    .bg(if selected {
                        t::list_selected()
                    } else {
                        t::bg3()
                    })
                    .text_color(if selected {
                        t::list_selected_text()
                    } else {
                        t::fg2()
                    })
                    .hover(|s| s.text_color(t::fg()))
                    .pressable()
                    .child(label)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if let Some(form) = &mut this.app_lock.fields {
                            form.custom = minutes.is_none();
                            if let Some(m) = minutes {
                                form.options.minutes = m;
                            } else {
                                form.minutes.state.update(cx, |s, cx| s.focus(w, cx));
                            }
                            cx.notify();
                        }
                    })),
            );
        }
        v_flex()
            .gap(px(10.))
            .w_full()
            .text_size(px(13.))
            .text_color(t::fg2())
            .child(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .child(
                        Icon::new(IconName::Lock)
                            .size(px(16.))
                            .text_color(t::amber()),
                    )
                    .child(section_h3(if self.config.local_path.is_some() {
                        "云端空间应用锁"
                    } else {
                        "本地空间应用锁"
                    }))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .text_color(if enabled { t::teal() } else { t::fg3() })
                            .child(if enabled { "已启用" } else { "未启用" }),
                    )
                    .when(enabled, |row| {
                        row.child(action_btn("lock-now", "立即锁定", false).on_click(
                            cx.listener(|this, _, w, cx| this.in_workspace(w, cx, Self::lock_app)),
                        ))
                    }),
            )
            .child(section_hint(if self.config.local_path.is_some() {
                "仅对本机当前云端账号生效，与本地空间独立。密码不会上传。"
            } else {
                "仅对本机本地空间生效，与云端账号独立。应用锁不会加密笔记文件。"
            }))
            .child(
                v_flex()
                    .w_full()
                    .gap(px(8.))
                    .mt(px(4.))
                    .when(enabled, |s| s.child(f.current.view()))
                    .child(f.new.view())
                    .child(f.confirm.view()),
            )
            .child(div().mt(px(6.)).child(section_h3("闲置自动锁定（分钟）")))
            .child(choices)
            .when(f.custom, |s| s.child(f.minutes.view()))
            .child(section_hint(
                "仅计算未操作 MyNote 的时间，使用桌面便签和待办也会重新计时。",
            ))
            .child(
                v_flex()
                    .w_full()
                    .border_y_1()
                    .border_color(t::line())
                    .py(px(5.))
                    .child(option(
                        "lock-start",
                        "启动或切换到此空间时需要密码",
                        |o| &mut o.startup,
                        cx,
                    ))
                    .child(option(
                        "lock-tray",
                        "最小化到托盘时锁定",
                        |o| &mut o.tray,
                        cx,
                    ))
                    .child(option(
                        "lock-screen",
                        "电脑锁屏时锁定",
                        |o| &mut o.screen,
                        cx,
                    )),
            )
            .when(!p.message.is_empty(), |s| {
                s.child(
                    div()
                        .text_size(px(12.))
                        .text_color(t::red())
                        .child(p.message.clone()),
                )
            })
            .child(
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .items_center()
                    .child(submit(false, cx))
                    .when(enabled, |s| s.child(submit(true, cx)))
                    .child(div().flex_1())
                    .when(!self.config.shortcuts.lock_app.is_empty(), |row| {
                        row.child(section_hint(&format!(
                            "{} 立即锁定",
                            mynote_core::format_shortcut_display(&self.config.shortcuts.lock_app)
                        )))
                    }),
            )
            .child(section_hint(
                "请牢记密码。应用锁仅遮挡界面，已授权的 API 和同步服务仍可运行。",
            ))
            .into_any_element()
    }
}
