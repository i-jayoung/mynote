use super::helpers::Pressable as _;
use super::{
    MyNoteApp,
    editor::SmoothCaretOverlay,
    helpers::{FormInput, action_btn, fmt_date, section_h3, section_hint},
    state::SettingsTab,
};
use crate::{
    backend::sync::{Command as Cmd, Form, Outcome},
    theme as t,
};
use gpui::{Context, prelude::*, *};
use gpui_component::{Sizable as _, h_flex, input::InputState, v_flex};
use mynote_core::{AppConfig, key_manager::Header};
use mynote_sync::realtime::{RealtimeHandle, RealtimeState, spawn_realtime_listener};
use std::{
    collections::HashMap,
    sync::mpsc,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

// Keep the short label and its dot together, including errors that need user action.
fn sync_badge(status: &str) -> (&'static str, gpui::Hsla) {
    if status.contains("重新登录") || status.contains("请先登录") {
        ("请登录", gpui::rgb(0xd59aeb).into())
    } else if status.contains("批量删除") {
        ("待确认", gpui::rgb(0xf39461).into())
    } else if status.starts_with("同步失败 · 连接异常") {
        ("连接异常", gpui::rgb(0xf1cf70).into())
    } else if status.starts_with("同步失败") {
        ("同步失败", t::red())
    } else if status.contains("冲突副本") {
        ("有冲突", gpui::rgb(0xea85af).into())
    } else if status.starts_with("等待解锁") {
        ("等待解锁", t::violet())
    } else if status.starts_with("同步已暂停") {
        ("已暂停", gpui::rgb(0x99a9c4).into())
    } else if status.starts_with("同步耗时较长") {
        ("同步较慢", t::amber())
    } else if status.starts_with("正在同步") {
        ("同步中", gpui::rgb(0x70b7f5).into())
    } else if status.starts_with("已同步") {
        ("已同步", t::teal())
    } else if status == "本地笔记" {
        ("本地笔记", t::fg3())
    } else {
        ("待同步", t::amber())
    }
}

pub(super) fn sync_indicator(status: &str, reduce_motion: bool) -> (&'static str, AnyElement) {
    let (sync_label, dot_color) = sync_badge(status);
    let sync_dot = div()
        .size(px(7.))
        .flex_shrink_0()
        .rounded_full()
        .bg(dot_color);
    let sync_dot = if sync_label == "同步中" && !reduce_motion {
        sync_dot
            .with_animation(
                "sync-pulse",
                gpui::Animation::new(Duration::from_millis(1400)).repeat(),
                |dot, phase| dot.opacity(0.73 + 0.27 * (phase * std::f32::consts::TAU).cos()),
            )
            .into_any_element()
    } else {
        sync_dot.into_any_element()
    };
    (sync_label, sync_dot)
}

// The result of the last completed sync survives routine background polls.
// Only an active request can produce the blue progress indicator.
struct SyncAttempt {
    started: Instant,
    quiet: bool,
    automatic: bool,
}

impl SyncAttempt {
    const SHOW_AFTER: Duration = Duration::from_millis(800);
    const SLOW: Duration = Duration::from_secs(30);

    fn new(automatic: bool, dirty: bool, status: &str) -> Self {
        Self {
            started: Instant::now(),
            automatic,
            quiet: automatic && !dirty && status != "等待同步" && status != "待同步",
        }
    }

    fn display<'a>(&self, status: &'a str, now: Instant) -> &'a str {
        if self.quiet && status != "已同步" {
            status
        } else if now.saturating_duration_since(self.started) >= Self::SLOW {
            "同步耗时较长，请检查网络连接"
        } else if self.quiet
            || (self.automatic && now.saturating_duration_since(self.started) < Self::SHOW_AFTER)
        {
            status
        } else {
            "正在同步…"
        }
    }
}

pub(super) struct Guard {
    pub locked: bool,
    pub pending: bool,
    pub previous_cards: Option<Vec<mynote_core::config::DesktopCardState>>,
    pub next: Option<Instant>,
    pub activity: Instant,
    pub status: String,
    pub tick: Instant,
    active: bool,
    failures: u32,
    dirty_during_sync: bool,
    exit_resync: bool,
    attempt: Option<SyncAttempt>,
    realtime: Option<RealtimeHandle>,
    inputs: HashMap<&'static str, Entity<InputState>>,
    carets: HashMap<&'static str, Entity<SmoothCaretOverlay>>,
    return_settings: Option<SettingsTab>,
    pub running: Option<(Cmd, mpsc::Receiver<anyhow::Result<Outcome>>)>,
    pub code: Option<Zeroizing<String>>,
    devices: (String, Vec<serde_json::Value>, Vec<Header>),
    message: String,
    pub(super) menu: &'static str,
    pub quitting: Option<Instant>,
    pub last_transition_stage: String,
}
pub(super) fn field(
    hint: &'static str,
    value: &str,
    secret: bool,
    window: &mut Window,
    cx: &mut Context<MyNoteApp>,
) -> Entity<InputState> {
    cx.new(|cx| {
        let mut s = InputState::new(window, cx).placeholder(hint);
        s.set_value(value.to_owned(), window, cx);
        s.set_masked(secret, window, cx);
        s
    })
}
const PRIVATE: [(&str, &str); 4] = [
    ("account", "密码"),
    ("replacement", "新密码（至少 10 个字符）"),
    ("pass", "主密码或恢复密钥"),
    ("new", "新主密码（至少 10 个字符）"),
];
fn fallback_poll(state: RealtimeState, active: bool) -> Option<Duration> {
    match state {
        RealtimeState::Connected => None,
        RealtimeState::Disconnected | RealtimeState::Unsupported => {
            Some(Duration::from_secs(if active { 5 } else { 20 }))
        }
    }
}

impl Guard {
    pub fn new(c: &AppConfig, window: &mut Window, cx: &mut Context<MyNoteApp>) -> Self {
        let mut inputs = HashMap::new();
        let mut carets = HashMap::new();
        for (key, hint) in PRIVATE {
            let input = field(hint, "", true, window, cx);
            let caret = cx.new(|cx| SmoothCaretOverlay::for_input(&input, t::bg2(), cx));
            inputs.insert(key, input);
            carets.insert(key, caret);
        }
        for (key, hint, value) in [
            ("member", "新账号用户名", ""),
            ("user", "用户名", &c.username),
            ("name", "设备名称", std::env::consts::OS),
        ] {
            let input = field(hint, value, false, window, cx);
            let caret = cx.new(|cx| SmoothCaretOverlay::for_input(&input, t::bg2(), cx));
            inputs.insert(key, input);
            carets.insert(key, caret);
        }
        let now = Instant::now();
        Self {
            inputs,
            carets,
            locked: c.secure,
            pending: false,
            previous_cards: None,
            next: Some(now),
            activity: now,
            tick: now,
            active: false,
            status: if c.paused.contains(&c.vault_path) {
                "同步已暂停"
            } else if c.linked.contains_key(&c.vault_path) {
                "等待同步"
            } else {
                "本地笔记"
            }
            .into(),
            return_settings: None,
            running: None,
            code: None,
            devices: Default::default(),
            message: String::new(),
            menu: "",
            failures: 0,
            dirty_during_sync: false,
            exit_resync: false,
            attempt: None,
            realtime: None,
            quitting: None,
            last_transition_stage: String::new(),
        }
    }
    fn ensure_realtime(&mut self, config: &AppConfig) {
        let target = (!self.locked
            && !config.username.is_empty()
            && !config.paused.contains(&config.vault_path)
            && !config.server.is_empty())
        .then(|| config.linked.get(&config.vault_path).cloned())
        .flatten();
        match (target, &self.realtime) {
            (Some(vault_id), Some(rt)) if rt.vault_id == vault_id && rt.server == config.server => {
            }
            (Some(vault_id), _) => {
                self.realtime = Some(spawn_realtime_listener(config.server.clone(), vault_id));
            }
            (None, Some(_)) => {
                self.realtime = None;
            }
            (None, None) => {}
        }
    }
    pub fn realtime_state(&self) -> RealtimeState {
        self.realtime
            .as_ref()
            .map_or(RealtimeState::Disconnected, RealtimeHandle::state)
    }
    pub fn realtime_connected(&self) -> bool {
        self.realtime_state() == RealtimeState::Connected
    }
    pub fn schedule_sync(&mut self, when: Instant) {
        self.next = Some(match self.next {
            Some(existing) => existing.min(when),
            None => when,
        });
    }
    fn reset_secret_input(
        &mut self,
        key: &'static str,
        hint: &'static str,
        window: &mut Window,
        cx: &mut Context<MyNoteApp>,
    ) {
        let input = field(hint, "", true, window, cx);
        let caret = cx.new(|cx| SmoothCaretOverlay::for_input(&input, t::bg2(), cx));
        self.inputs.insert(key, input);
        self.carets.insert(key, caret);
    }
    pub(super) fn reset_settings_passwords(
        &mut self,
        window: &mut Window,
        cx: &mut Context<MyNoteApp>,
    ) {
        for (key, hint) in PRIVATE {
            self.reset_secret_input(key, hint, window, cx);
        }
    }

    pub fn clear_restore_inputs(&mut self, window: &mut Window, cx: &mut Context<MyNoteApp>) {
        for (key, hint) in [
            ("pass", "主密码或恢复密钥"),
            ("new", "新主密码（至少 10 个字符）"),
        ] {
            self.reset_secret_input(key, hint, window, cx);
        }
    }
    pub(super) fn input(&self, key: &str) -> impl IntoElement + use<> {
        div()
            .relative()
            .w_full()
            .child(
                FormInput::new(&self.inputs[key])
                    .small()
                    .when(PRIVATE.iter().any(|(k, _)| *k == key), |s| s.mask_toggle()),
            )
            .children(self.carets.get(key).cloned())
    }
    fn button(
        &self,
        label: &'static str,
        cmd: Cmd,
        main: bool,
        cx: &mut Context<MyNoteApp>,
    ) -> impl IntoElement + use<> {
        action_btn(label, label, main).on_click(
            cx.listener(move |this, _, window, cx| this.dispatch_security(cmd.clone(), window, cx)),
        )
    }
    pub(super) fn display_status(&self) -> &str {
        self.attempt.as_ref().map_or(&self.status, |attempt| {
            attempt.display(&self.status, self.tick)
        })
    }

    fn begin_sync(&mut self, automatic: bool) {
        self.attempt = Some(SyncAttempt::new(
            automatic,
            self.dirty_during_sync,
            &self.status,
        ));
        self.next = None;
        self.dirty_during_sync = false;
    }

    pub fn local_change(&mut self, config: &AppConfig, immediate: bool) {
        if config.username.is_empty()
            || !config.linked.contains_key(&config.vault_path)
            || config.paused.contains(&config.vault_path)
        {
            return;
        }
        self.dirty_during_sync = true;
        let now = Instant::now();
        self.activity = now;
        let target = now
            + if immediate {
                Duration::from_millis(150)
            } else {
                Duration::from_millis(600)
            };
        if immediate {
            self.schedule_sync(target);
        } else {
            self.next = Some(target);
        }
        if self.failures == 0 && !self.status.contains("冲突副本") && self.status != "待同步"
        {
            self.status = "待同步".into();
        }
    }
    pub(super) fn show_lock_page(&self) -> bool {
        // An expired cloud session keeps the vault locked during sign-in.
        // Show the same exclusive progress screen as a first login, without
        // lifting the lock or exposing the workspace while the command runs.
        self.locked && !matches!(self.running.as_ref(), Some((Cmd::Login, _)))
    }

    pub fn exclusive(&self) -> bool {
        self.running.as_ref().is_some_and(|(cmd, _)| {
            matches!(
                cmd,
                Cmd::Switch
                    | Cmd::Login
                    | Cmd::Logout
                    | Cmd::RestoreCopy(_)
                    | Cmd::Unlock
                    | Cmd::Recover
            )
        })
    }
}

impl MyNoteApp {
    pub(super) fn dispatch_security(
        &mut self,
        cmd: Cmd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.launch_security(cmd, false, window, cx)
    }

    fn launch_security(
        &mut self,
        cmd: Cmd,
        automatic: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.todos.busy || self.batch_busy || self.guard.running.is_some() || self.backup.busy()
        {
            self.guard.message = "后台任务尚未完成，请稍后重试".into();
            cx.notify();
            return;
        }
        if !self.guard.locked {
            self.flush_save_sync(cx);
            if self.saving {
                return;
            }
            if matches!(
                cmd,
                Cmd::Switch | Cmd::RestoreCopy(_) | Cmd::Login | Cmd::Logout
            ) || (!automatic
                && matches!(
                    cmd,
                    Cmd::Sync(_) | Cmd::Verify | Cmd::Acknowledge | Cmd::RotateWriter
                ))
            {
                self.checkpoint_workspace(true, cx);
            }
            if matches!(
                cmd,
                Cmd::Switch | Cmd::RestoreCopy(_) | Cmd::Login | Cmd::Logout
            ) && !self.flush_desktop_cards(cx)
            {
                return;
            }
        } else if self.saving && !matches!(cmd, Cmd::Unlock | Cmd::Recover) {
            return;
        }
        let mut folder = Default::default();
        if matches!(cmd, Cmd::Switch | Cmd::RestoreCopy(_)) {
            let picked = rfd::FileDialog::new()
                .set_title(if matches!(cmd, Cmd::Switch) {
                    "选择已有库"
                } else {
                    "选择独立空目录"
                })
                .pick_folder();
            self.guard.tick = Instant::now();
            self.guard.activity = Instant::now();
            let Some(p) = picked else {
                return;
            };
            folder = p;
        }
        let read = |k: &str| self.guard.inputs[k].read(cx).value().to_string();
        let secret = |k: &str| {
            Zeroizing::new(if matches!(cmd, Cmd::Sync(_) | Cmd::Verify) {
                String::new()
            } else {
                read(k)
            })
        };
        let f = Form {
            user: read("user").trim().into(),
            name: read("name"),
            account: secret(if matches!(cmd, Cmd::AccountPassword | Cmd::AddMember) {
                "replacement"
            } else {
                "account"
            }),
            password: secret(if matches!(cmd, Cmd::AccountPassword) {
                "account"
            } else {
                "pass"
            }),
            member: read("member").trim().into(),
            new: secret("new"),
            folder,
        };
        if !matches!(cmd, Cmd::Sync(_) | Cmd::Verify | Cmd::Devices | Cmd::Pause) {
            self.guard.reset_settings_passwords(window, cx);
        }
        let (tx, rx) = mpsc::channel();
        match &cmd {
            Cmd::Login => self.backend.set_transition_stage("正在验证账号凭据…"),
            Cmd::Logout => self
                .backend
                .set_transition_stage("正在同步未保存的云端更改…"),
            Cmd::Switch => self.backend.set_transition_stage("正在切换笔记目录…"),
            Cmd::RestoreCopy(_) => self.backend.set_transition_stage("正在恢复独立副本…"),
            Cmd::Unlock | Cmd::Recover => self
                .backend
                .set_transition_stage("正在验证主密钥并加载笔记库…"),
            _ => {}
        }
        self.guard.last_transition_stage = self.backend.transition_stage();
        self.guard.running = Some((cmd.clone(), rx));
        if self.guard.exclusive() {
            self.guard.return_settings = self.settings_window.as_ref().map(|s| s.tab);
            self.dismiss_settings_window(cx);
        }
        let backend = self.backend.clone();
        if matches!(
            cmd,
            Cmd::Sync(_) | Cmd::Verify | Cmd::Acknowledge | Cmd::RotateWriter
        ) {
            // Discard in-flight markers from an interrupted transfer. Retain the
            // last queue counts until the engine provides a fresh snapshot.
            {
                let mut meter = self.backend.transfer.lock().unwrap();
                meter.fetching = 0;
                meter.sending = 0;
            }
            self.guard.begin_sync(automatic);
        }
        std::thread::spawn(move || {
            let _ = tx.send(backend.execute(cmd, f));
        });
        cx.notify()
    }
    pub fn start_exit_sync(&mut self, cx: &mut Context<Self>) {
        // An in-flight cloud upload may have taken its profile snapshot before
        // the final workspace checkpoint. Allow one follow-up within the same deadline.
        self.guard.exit_resync = self.config.local_path.is_some()
            && matches!(
                self.guard.running.as_ref(),
                Some((
                    Cmd::Sync(_) | Cmd::Verify | Cmd::RotateWriter | Cmd::Acknowledge,
                    _
                ))
            );
        let has_pending = self.config.local_path.is_some()
            || self.guard.dirty_during_sync
            || self.guard.next.is_some()
            || self.guard.status == "待同步"
            || self.guard.status == "等待同步";
        if has_pending
            && self.guard.running.is_none()
            && !self.config.username.is_empty()
            && self.config.linked.contains_key(&self.config.vault_path)
            && !self.config.paused.contains(&self.config.vault_path)
        {
            let backend = self.backend.clone();
            let (tx, rx) = mpsc::channel();
            // Match normal sync dispatch so only edits made during the final sync keep it dirty.
            self.guard.begin_sync(false);
            self.guard.running = Some((Cmd::Sync(false), rx));
            std::thread::spawn(move || {
                let _ = tx.send(backend.execute(Cmd::Sync(false), Default::default()));
            });
        }
        if self.guard.running.is_some() {
            self.guard.quitting.get_or_insert_with(Instant::now);
            cx.notify();
        } else {
            self.guard.quitting = None;
            self.close_backup(true, cx);
        }
    }
    pub fn lock_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.config.local_path.is_some() {
            return;
        }
        if self.todos.busy || self.batch_busy {
            self.guard.pending = true;
            return;
        }
        self.clear_view(window, cx)
    }
    fn clear_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.capture.suspend(cx);
        // Encrypted note writes still need the cached password at this point.
        self.flush_save_sync(cx);
        if !self.flush_desktop_cards(cx) {
            super::desktop_card::DesktopCardManager::protect_unsaved(&self.backend, cx);
        }
        super::desktop_card::DesktopCardManager::close_all(&self.backend, cx);
        if !self.config.secure {
            if !self.saving {
                self.relock_all_notes(window, cx);
            }
            return;
        }
        self.backend.clear_unlocked_passwords();
        if self.guard.locked {
            return;
        }
        self.checkpoint_workspace(true, cx);
        self.close_todo_card(cx);
        self.dismiss_settings_window(cx);
        self.session = std::sync::Arc::new(());
        self.catalog_job = None;
        self.refresh_job = None;
        self.todos = Default::default();
        self.archive = Default::default();
        self.undo = None;
        self.toast_task = None;
        self.toast = None;
        self.batch = Default::default();
        self.batch_busy = false;
        self.cascade = Default::default();
        self.context_menu = None;
        self.closing_context_menu = None;
        self.context_menu_close_task = None;
        self.batch_input
            .update(cx, |i, c| i.set_value("", window, c));
        self.search = Default::default();
        self.backend.vault.read().unwrap().lock();
        self.backend.vault_signal("vault_locked");
        self.backend.api_log.write().unwrap().clear();
        self.guard.locked = true;
        self.guard.pending = false;
        if self.saving {
            self.guard.message = "保存失败，草稿暂存在内存。请解锁重试。".into();
        } else {
            // Drop editor entities, subscriptions, previews, undo stacks and passwords together.
            let mut fresh = Self::new(self.backend.clone(), window, cx);
            fresh.guard.running = self.guard.running.take();
            fresh.guard.attempt = self.guard.attempt.take();
            fresh.guard.quitting = self.guard.quitting.take();
            if self.backup.busy() {
                std::mem::swap(&mut fresh.backup, &mut self.backup);
            }
            *self = fresh;
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }
    /// Returns `true` if the root `MyNoteApp` state was replaced (vault switch or lock),
    /// signalling callers to skip processing any queued events from the previous vault.
    pub fn poll_security(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
        let gap = now.duration_since(self.guard.tick);
        if let Some(attempt) = &mut self.guard.attempt {
            // A real, sustained inbound transfer can start after a quiet poll.
            if attempt.quiet && now >= attempt.started + SyncAttempt::SHOW_AFTER {
                let transfer = self.backend.transfer.lock().unwrap();
                if transfer.root == self.config.vault_path
                    && (transfer.fetching > 0 || transfer.sending > 0)
                {
                    attempt.quiet = false;
                    cx.notify();
                }
            }
            let crossed = |d| self.guard.tick < attempt.started + d && now >= attempt.started + d;
            if crossed(SyncAttempt::SHOW_AFTER)
                || crossed(SyncAttempt::SLOW)
                || (self.overlay == super::ActiveOverlay::SyncCenter
                    && matches!(
                        sync_badge(attempt.display(&self.guard.status, now)).0,
                        "同步中" | "同步较慢"
                    ))
            {
                cx.notify();
            }
        }
        self.guard.tick = now;
        // Always drain OS session-lock signals so stale macOS notifications cannot lock a
        // vault opened or unlocked later.
        let os_locked = session_locked();
        #[cfg(target_os = "macos")]
        let hidden = crate::backend::mac::take_hidden();
        #[cfg(not(target_os = "macos"))]
        let hidden = false;
        if hidden {
            self.lock_on_tray(window, cx);
        }
        self.poll_app_lock(os_locked, window, cx);
        let active = window.is_window_active();
        // Only trigger a catch-up sync on wake-from-sleep or when focusing in non-WS fallback mode;
        // when WebSocket push is connected, do ZERO redundant HTTP syncs on window focus!
        if self.guard.failures == 0
            && (gap.as_secs() > 15
                || (active && !self.guard.active && !self.guard.realtime_connected()))
        {
            self.guard.schedule_sync(now);
        }
        self.guard.active = active;
        self.guard.ensure_realtime(&self.config);
        // A dropped WebSocket sets an atomic state but sends no RemoteChanged
        // signal. Re-arm polling even if the window never loses focus.
        if self.guard.realtime.is_some()
            && self.guard.next.is_none()
            && self.guard.running.is_none()
            && let Some(delay) = fallback_poll(self.guard.realtime_state(), active)
        {
            self.guard.schedule_sync(now + delay);
        }
        if let Some(rt) = &self.guard.realtime {
            // A push requests a pull, not a local upload. A wake received in flight
            // stays in next, so it will be checked again after this request finishes.
            let wake = rt.rx.try_iter().count() != 0;
            // Reconnects must not bypass a failed HTTP request's retry timer.
            if wake && (self.guard.failures == 0 || self.guard.next.is_none()) {
                self.guard.schedule_sync(now);
            }
        }
        let mut replaced = false;
        // Applying an expired-login response can clear the entire view, including
        // queued writes. Leave the result in the channel until they have drained.
        if let Some((cmd, rx)) = &self.guard.running
            && !self.todos.busy
            && !self.batch_busy
        {
            let res = match rx.try_recv() {
                Ok(r) => Some(r),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!("后台任务中断"))),
                _ => None,
            };
            if let Some(res) = res {
                let sync = matches!(
                    cmd,
                    Cmd::Sync(_) | Cmd::Verify | Cmd::Acknowledge | Cmd::RotateWriter
                );
                let verifying = matches!(cmd, Cmd::Verify);
                let account_switch = matches!(cmd, Cmd::Login | Cmd::Logout);
                let close_menu = matches!(cmd, Cmd::AddMember | Cmd::AccountPassword);
                let logged_in = matches!(cmd, Cmd::Login);
                let logged_out = matches!(cmd, Cmd::Logout);
                let unlocked = matches!(cmd, Cmd::Unlock | Cmd::Recover);
                let rotated = matches!(cmd, Cmd::RotateWriter);
                let restore = matches!(cmd, Cmd::RestoreCopy(_));
                self.guard.running = None;
                let return_settings = self.guard.return_settings.take();
                self.guard.attempt = None;
                self.backend.set_transition_stage("");
                self.guard.last_transition_stage.clear();
                let prev = self.config.shortcuts.clone();
                self.config = self.backend.config.read().unwrap().clone();
                if sync && self.config.shortcuts != prev {
                    super::bind_app_shortcuts(Some(&prev), &self.config.shortcuts, cx);
                    self.backend.reload_hotkeys(&self.config);
                }
                match res {
                    Ok(mut result) => {
                        if close_menu {
                            self.guard.menu = "";
                        }
                        if rotated {
                            self.show_toast("投递密钥已重置，请更新调用端", false, cx);
                        }
                        if result.switched {
                            super::bind_app_shortcuts(Some(&prev), &self.config.shortcuts, cx);
                            self.backend.reload_hotkeys(&self.config);
                            if account_switch
                                && matches!(window.window_bounds(), gpui::WindowBounds::Windowed(_))
                            {
                                let bounds = super::initial_bounds(cx, &self.config)
                                    .unwrap_or_else(|| {
                                        gpui::Bounds::centered(
                                            None,
                                            gpui::size(px(1340.), px(820.)),
                                            cx,
                                        )
                                    });
                                window.resize(bounds.size);
                                if let Some(handle) =
                                    crate::backend::card_window::NativeCardWindow::from_window(
                                        window,
                                    )
                                {
                                    handle.set_position(
                                        bounds.origin.x.into(),
                                        bounds.origin.y.into(),
                                    );
                                }
                            }
                            super::desktop_card::DesktopCardManager::close_all(&self.backend, cx);
                            let quitting = self.guard.quitting.take();
                            self.capture.suspend(cx);
                            self.close_todo_card(cx);
                            *self = Self::new(self.backend.clone(), window, cx);
                            self.guard.quitting = quitting;
                            self.guard.locked = self.backend.vault.read().unwrap().locked();
                            self.workspace_reveal_seq = 1;
                            replaced = true;
                            if (logged_out || logged_in) && !self.guard.locked {
                                self.show_toast(result.message.clone(), false, cx);
                            } else if !account_switch && !self.guard.locked {
                                self.open_settings(
                                    if restore {
                                        SettingsTab::Backup
                                    } else {
                                        SettingsTab::Storage
                                    },
                                    cx,
                                );
                            }
                        } else if logged_out || unlocked {
                            self.workspace_reveal_seq =
                                self.workspace_reveal_seq.wrapping_add(1).max(1);
                            if logged_out && !self.guard.locked {
                                self.show_toast(result.message.clone(), false, cx);
                            }
                        }
                        if !sync && !self.guard.locked {
                            if self.config.paused.contains(&self.config.vault_path) {
                                self.guard.status = "同步已暂停".into();
                            } else if self.config.username.is_empty() {
                                self.guard.status = "本地笔记".into();
                            } else if result.sync_complete {
                                self.guard.status = "已同步".into();
                                self.guard.next = Some(now + Duration::from_secs(15));
                            }
                        }
                        if let Some(code) = result.code.take() {
                            self.guard.code = Some(Zeroizing::new(code));
                            self.open_settings(SettingsTab::Backup, cx);
                        }
                        if let Some(list) = result.devices.take() {
                            self.guard.devices = list;
                        }
                        if sync {
                            self.guard.status = result.message;
                            self.guard.failures = 0;
                        } else {
                            self.guard.message = result.message;
                            if !result.sync_complete {
                                self.guard.schedule_sync(now);
                            }
                            self.guard.activity = now;
                        }
                        if result.refresh {
                            self.guard.locked = self.backend.vault.read().unwrap().locked();
                            if !self.guard.locked {
                                if unlocked || logged_in || logged_out {
                                    super::desktop_card::DesktopCardManager::restore_persisted(
                                        self.backend.clone(),
                                        cx,
                                    );
                                }
                                if sync && !unlocked && !result.switched {
                                    // Run cloud sync vault rescan + search index rebuild off the UI thread
                                    // so syncing never freezes typing or triggers "Not Responding".
                                    self.refresh_vault_async(true, window, cx);
                                } else {
                                    self.refresh_vault_data(cx);
                                    if unlocked && !result.switched && !self.saving {
                                        self.pending_refresh = false;
                                        self.start_catalog(Default::default(), window, cx);
                                        self.load_todos(cx);
                                    } else if !self.saving
                                        && self.save_inflight.is_none()
                                        && self.active_note.is_some()
                                    {
                                        let id = self.active_note.as_ref().map(|n| n.id.clone());
                                        let pool = if self.is_trash_view() {
                                            &self.trash_notes
                                        } else {
                                            &self.notes
                                        };
                                        let target = id
                                            .clone()
                                            .filter(|i| pool.iter().any(|n| &n.id == i))
                                            .or_else(|| pool.first().map(|n| n.id.clone()));
                                        // Only reload the editor if the active note itself changed or disappeared,
                                        // so syncing another note never resets the user's cursor or selection!
                                        let need_reload = match (&target, &self.active_note) {
                                            (Some(tid), Some(cur)) if tid == &cur.id => {
                                                let v = self.backend.vault.read().unwrap();
                                                let fresh = if self.is_trash_view() {
                                                    v.get_trash_note(tid)
                                                } else {
                                                    v.get_note(tid)
                                                };
                                                fresh.map_or(true, |n| {
                                                    n.updated != cur.updated
                                                        || n.rel_path != cur.rel_path
                                                        || n.encrypted != cur.encrypted
                                                })
                                            }
                                            (None, None) => false,
                                            _ => true,
                                        };
                                        if need_reload {
                                            self.passive_select(target, window, cx);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        let text = e.to_string();
                        if self.config.local_path.is_some()
                            && !self.guard.locked
                            && matches!(text.as_str(), "需要重新登录" | "请先登录")
                        {
                            self.flush_save_sync(cx);
                            if !self.saving {
                                self.clear_view(window, cx);
                                if let Some(id) = self.config.linked.get(&self.config.vault_path) {
                                    let _ = mynote_core::credentials::store(
                                        &format!("cache-{id}"),
                                        b"revoked",
                                    );
                                }
                                self.guard.status = "需要重新登录".into();
                                self.guard.message = "登录已失效，请重新输入密码。".into();
                                cx.notify();
                                return true;
                            }
                        }
                        if sync {
                            // Pull may have committed locally before a later upload failed.
                            if !self.guard.locked {
                                self.refresh_vault_async(true, window, cx);
                            }
                            // A disconnected push channel alone does not imply failed HTTP sync.
                            let network = e.chain().any(|cause| {
                                cause
                                    .downcast_ref::<reqwest::Error>()
                                    .is_some_and(|err| err.is_connect() || err.is_timeout())
                            });
                            self.guard.status = if network {
                                format!("同步失败 · 连接异常 · {e}")
                            } else {
                                format!("同步失败 · {e}")
                            };
                            self.guard.failures = (self.guard.failures + 1).min(5);
                        } else {
                            self.guard.message = e.to_string();
                            if let Some(tab) = return_settings {
                                self.open_settings_window(tab, cx);
                            }
                            if restore || !account_switch {
                                self.show_toast(e.to_string(), true, cx);
                            }
                        }
                    }
                }
                if (sync || logged_in) && !self.guard.locked {
                    self.record_sync(verifying);
                }
                if sync
                    && (self.guard.dirty_during_sync || self.guard.next.is_some())
                    && self.guard.failures == 0
                {
                    if self.guard.dirty_during_sync && self.guard.status == "已同步" {
                        self.guard.status = "待同步".into();
                    }
                    // Follow up local edits and remote pushes received during this request.
                    // Replace an expired timer, or the next request starts in this very tick.
                    self.guard.next = Some(now + Duration::from_millis(200));
                } else if sync {
                    if self.guard.failures > 0 {
                        // Exponential backoff ONLY after an error (5s -> 10s -> 20s -> 40s -> 60s).
                        let secs = (5u64 << (self.guard.failures - 1)).min(60);
                        self.guard.next = Some(now + Duration::from_secs(secs));
                    } else {
                        self.guard.next = fallback_poll(self.guard.realtime_state(), active)
                            .map(|delay| now + delay);
                    }
                }
                cx.notify();
            } else if self.guard.exclusive() {
                let stage = self.backend.transition_stage();
                if stage != self.guard.last_transition_stage {
                    self.guard.last_transition_stage = stage;
                    cx.notify();
                }
            }
        }
        if self.config.local_path.is_none() && self.config.secure && !self.guard.locked {
            let idle = self.config.lock_minutes;
            if self.guard.pending
                || gap.as_secs() > 5
                || (idle > 0 && self.guard.activity.elapsed().as_secs() >= idle as u64 * 60)
                || os_locked
                || hidden
            {
                self.lock_vault(window, cx);
                return true;
            }
        }
        if let Some(start) = self.guard.quitting {
            if self.guard.running.is_none()
                && self.guard.exit_resync
                && !self.guard.locked
                && self.guard.failures == 0
                && start.elapsed().as_secs() < 10
            {
                self.start_exit_sync(cx);
            } else if self.guard.running.is_none() || start.elapsed().as_secs() >= 10 {
                self.guard.quitting = None;
                self.close_backup(true, cx);
            }
            return replaced;
        }
        if self.guard.next.is_some_and(|t| now >= t)
            && !self.tab_ui.awaiting_workspace
            && !self.todos.busy
            && !self.batch_busy
            && self.guard.running.is_none()
            && !self.saving
            && self.save_inflight.is_none()
            && !(self.guard.locked && self.config.local_path.is_some())
            && !self.backup.busy()
            && !self.config.username.is_empty()
            && self.config.linked.contains_key(&self.config.vault_path)
            && !self.config.paused.contains(&self.config.vault_path)
        {
            self.launch_security(Cmd::Sync(false), true, window, cx);
        }
        replaced
    }

    pub fn recovery_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let code = self.guard.code.as_ref()?.to_string();
        Some(
            v_flex()
                .gap(px(8.))
                .child(section_h3("新库恢复密钥 · 请离线保存"))
                .child(code.clone())
                .child(
                    h_flex()
                        .gap(px(6.))
                        .child(
                            action_btn("copy-code", "复制恢复密钥", true).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.copy_str(code.clone(), "已复制，请离线保存", cx)
                                },
                            )),
                        )
                        .child(
                            action_btn("forget-code", "已保存", false).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.guard.code = None;
                                    cx.notify()
                                },
                            )),
                        ),
                )
                .into_any_element(),
        )
    }
    pub fn account_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let g = &self.guard;
        let row = || h_flex().gap(px(8.)).flex_wrap().items_center();
        let cloud = self.config.local_path.is_some();
        let paused = self.config.paused.contains(&self.config.vault_path);
        let retry =
            cloud && (g.locked || g.status.contains("重新登录") || g.status.contains("请先登录"));
        let mut p = v_flex().gap(px(14.)).w_full();
        if !cloud || retry {
            p = p.child(
                v_flex()
                    .w_full()
                    .rounded(px(12.))
                    .p(px(18.))
                    .bg(t::bg1())
                    .border_1()
                    .border_color(t::line())
                    .gap(px(14.))
                    .child(
                        v_flex()
                            .gap(px(4.))
                            .child(section_h3(if retry {
                                "请重新登录"
                            } else {
                                "登录 MyNote 云端同步"
                            }))
                            .child(section_hint(if retry {
                                "重新登录后继续同步这台设备上的修改。"
                            } else {
                                "登录后自动同步云端笔记，本地笔记不会被移动或自动上传。"
                            })),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(360.))
                            .gap(px(10.))
                            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                                let no_mods = !ev.keystroke.modifiers.control
                                    && !ev.keystroke.modifiers.alt
                                    && !ev.keystroke.modifiers.shift
                                    && !ev.keystroke.modifiers.platform;
                                if ev.keystroke.key == "enter"
                                    && no_mods
                                    && this.guard.running.is_none()
                                {
                                    cx.stop_propagation();
                                    this.dispatch_security(Cmd::Login, window, cx);
                                }
                            }))
                            .child(
                                v_flex()
                                    .gap(px(5.))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(t::fg2())
                                            .child("用户名"),
                                    )
                                    .child(g.input("user")),
                            )
                            .child(
                                v_flex()
                                    .gap(px(5.))
                                    .child(
                                        div().text_size(px(12.)).text_color(t::fg2()).child("密码"),
                                    )
                                    .child(g.input("account")),
                            ),
                    )
                    .child(
                        row()
                            .pt(px(2.))
                            .child(g.button("登录", Cmd::Login, true, cx))
                            .when(retry || (!self.config.username.is_empty() && !cloud), |r| {
                                r.child(g.button("退出账号", Cmd::Logout, false, cx))
                            }),
                    )
                    .when(!g.message.is_empty(), |card| {
                        card.child(
                            div()
                                .w_full()
                                .px(px(12.))
                                .py(px(8.))
                                .rounded(px(8.))
                                .bg(t::amber_bg())
                                .border_1()
                                .border_color(t::amber().opacity(0.32))
                                .text_size(px(12.))
                                .text_color(t::fg())
                                .child(g.message.clone()),
                        )
                    }),
            );
            return p;
        }

        let active_menu = g.menu;
        let account_tabs = super::helpers::ChoiceTrack::default();
        let seg_tab = |key: &'static str, label: &'static str, cx: &mut Context<Self>| {
            let selected = active_menu == key;
            div()
                .id(SharedString::from(format!("acct-tab-{key}")))
                .flex_1()
                .h(px(30.))
                .px(px(12.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.5))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .relative()
                .text_color(t::fg2())
                .when(selected, |s| account_tabs.selected(s))
                .when(!selected, |s| {
                    s.hover(|h| h.bg(t::fg().opacity(0.05)).text_color(t::fg()))
                })
                .pressable()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.guard.menu = if this.guard.menu == key { "" } else { key };
                    this.request_settings_focus();
                    this.guard.message.clear();
                    this.guard.reset_settings_passwords(window, cx);
                    if this.guard.menu == "devices" {
                        this.dispatch_security(Cmd::Devices, window, cx);
                    }
                    cx.notify();
                }))
                .child(label)
        };

        let status = if paused {
            "同步已暂停"
        } else {
            g.display_status()
        };
        let is_synced = !paused && status == "已同步";
        let (_, sync_dot) = sync_indicator(status, cx.reduce_motion());
        let initial = self
            .config
            .username
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "M".into());
        let server_host = self
            .config
            .server
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_end_matches('/')
            .to_string();

        // 1. Account Overview & Sync Hero Card
        p = p.child(
            v_flex()
                .w_full()
                .rounded(px(12.))
                .bg(t::bg1())
                .border_1()
                .border_color(t::line())
                .overflow_hidden()
                .child(
                    h_flex()
                        .w_full()
                        .p(px(16.))
                        .gap(px(14.))
                        .items_center()
                        .justify_between()
                        .child(
                            h_flex()
                                .flex_1()
                                .gap(px(12.))
                                .items_center()
                                .min_w(px(0.))
                                .child(
                                    div()
                                        .size(px(40.))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(t::amber_bg())
                                        .border_1()
                                        .border_color(t::amber().opacity(0.38))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(15.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(t::amber())
                                        .child(initial),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .gap(px(3.))
                                        .min_w(px(0.))
                                        .child(
                                            h_flex()
                                                .gap(px(8.))
                                                .items_center()
                                                .min_w(px(0.))
                                                .child(
                                                    div()
                                                        .min_w(px(0.))
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_ellipsis()
                                                        .text_size(px(15.))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(t::fg())
                                                        .child(self.config.username.clone()),
                                                )
                                                .when(self.config.account_owner, |r| {
                                                    r.child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .px(px(6.))
                                                            .py(px(1.5))
                                                            .rounded(px(4.))
                                                            .bg(t::violet_bg())
                                                            .text_size(px(10.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t::violet())
                                                            .child("管理员"),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .min_w(px(0.))
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_size(px(12.))
                                                .text_color(t::fg3())
                                                .child(format!(
                                                    "云端笔记 {} 篇 · {}",
                                                    self.notes.len(),
                                                    server_host
                                                )),
                                        ),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .flex_shrink_0()
                                .items_center()
                                .child(if paused {
                                    g.button("恢复同步", Cmd::Pause, true, cx)
                                } else {
                                    g.button("立即同步", Cmd::Sync(false), true, cx)
                                })
                                .child(
                                    div()
                                        .id("acct-logout")
                                        .px(px(12.))
                                        .py(px(6.))
                                        .rounded(px(7.))
                                        .bg(t::bg3())
                                        .border_1()
                                        .border_color(t::line())
                                        .text_size(px(12.5))
                                        .text_color(t::fg2())
                                        .hover(|s| {
                                            s.bg(t::red_bg())
                                                .border_color(t::red().opacity(0.45))
                                                .text_color(t::red())
                                        })
                                        .active(|a| a.bg(t::red_bg_hover()))
                                        .pressable()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch_security(Cmd::Logout, window, cx)
                                        }))
                                        .child("退出账号"),
                                ),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .px(px(16.))
                        .py(px(10.))
                        .bg(t::bg0())
                        .border_t_1()
                        .border_color(t::line())
                        .items_center()
                        .justify_between()
                        .child(
                            h_flex()
                                .gap(px(7.))
                                .items_center()
                                .px(px(9.))
                                .py(px(3.))
                                .rounded_full()
                                .bg(if is_synced {
                                    t::teal_bg()
                                } else {
                                    t::amber_bg()
                                })
                                .child(sync_dot)
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if is_synced { t::teal() } else { t::amber() })
                                        .child(status.to_string()),
                                ),
                        )
                        .when(!paused, |bar| {
                            let ws = g.realtime_connected();
                            bar.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(if ws { t::teal() } else { t::fg3() })
                                    .child(if ws {
                                        "实时推送已连接 · 变更即时同步"
                                    } else {
                                        "按需自动同步"
                                    }),
                            )
                        }),
                ),
        );

        // 2. Segmented Navigation Bar
        p = p.child(
            h_flex()
                .w_full()
                .p(px(4.))
                .gap(px(4.))
                .rounded(px(10.))
                .bg(t::bg1())
                .border_1()
                .border_color(t::line())
                .id("account-choices")
                .relative()
                .child(account_tabs.clone())
                .child(seg_tab("devices", "已登录设备", cx))
                .child(seg_tab("password", "修改密码", cx))
                .when(self.config.account_owner, |r| {
                    r.child(seg_tab("member", "创建账号", cx))
                }),
        );

        // 3. Feedback / Actionable Alerts
        if !g.message.is_empty() {
            p = p.child(
                div()
                    .w_full()
                    .px(px(13.))
                    .py(px(9.))
                    .rounded(px(9.))
                    .bg(t::amber_bg())
                    .border_1()
                    .border_color(t::amber().opacity(0.32))
                    .text_size(px(12.))
                    .text_color(t::fg())
                    .child(g.message.clone()),
            );
        }
        if g.status.contains("批量删除") {
            p = p.child(
                h_flex()
                    .w_full()
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(10.))
                    .bg(t::red_bg())
                    .border_1()
                    .border_color(t::red().opacity(0.35))
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(t::fg())
                            .child("检测到大量删除操作，确认后将同步至云端"),
                    )
                    .child(g.button("确认同步批量删除", Cmd::Sync(true), false, cx)),
            );
        }

        let conflicts: Vec<_> = self
            .notes
            .iter()
            .filter(|n| n.title.contains("（冲突副本）"))
            .collect();
        if g.status.contains("请查看冲突") || !conflicts.is_empty() {
            let mut box_el = v_flex()
                .w_full()
                .rounded(px(10.))
                .bg(t::bg2())
                .border_1()
                .border_color(t::amber().opacity(0.35))
                .overflow_hidden()
                .child(
                    h_flex()
                        .px(px(14.))
                        .py(px(10.))
                        .bg(t::amber_bg())
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t::amber())
                                .child(format!("冲突副本（{} 篇）", conflicts.len())),
                        )
                        .when(g.status.contains("请查看冲突"), |r| {
                            r.child(g.button("保留全部副本", Cmd::Acknowledge, false, cx))
                        }),
                );
            for (i, n) in conflicts.into_iter().enumerate() {
                let id = n.id.clone();
                box_el = box_el.child(
                    h_flex()
                        .px(px(14.))
                        .py(px(9.))
                        .border_t_1()
                        .border_color(t::line())
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(12.5))
                                .text_color(t::fg())
                                .child(n.title.clone()),
                        )
                        .child(
                            action_btn(("conflict-note", i), "查看副本", false).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    let id = id.clone();
                                    this.in_workspace(window, cx, move |a, w, c| {
                                        a.dismiss_settings_window(c);
                                        a.close_overlay(c);
                                        a.view = "all".into();
                                        a.select_note(Some(id), w, c);
                                    });
                                }),
                            ),
                        ),
                );
            }
            p = p.child(box_el);
        }

        // 4. Password / Create Account Form Card
        if g.menu == "member" || g.menu == "password" {
            let member = g.menu == "member";
            p =
                p.child(
                    v_flex()
                        .w_full()
                        .rounded(px(12.))
                        .p(px(16.))
                        .bg(t::bg1())
                        .border_1()
                        .border_color(t::line())
                        .gap(px(12.))
                        .child(
                            v_flex()
                                .gap(px(3.))
                                .child(section_h3(if member {
                                    "创建独立账号"
                                } else {
                                    "修改账号密码"
                                }))
                                .child(section_hint(if member {
                                    "新账号拥有独立的云端加密空间与设备记录。"
                                } else {
                                    "修改密码后，其他已登录设备需要重新登录验证。"
                                })),
                        )
                        .child(
                            v_flex()
                                .w_full()
                                .max_w(px(360.))
                                .gap(px(10.))
                                .when(member, |r| {
                                    r.child(
                                        v_flex()
                                            .gap(px(5.))
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(t::fg2())
                                                    .child("新账号用户名"),
                                            )
                                            .child(g.input("member")),
                                    )
                                })
                                .when(!member, |r| {
                                    r.child(
                                        v_flex()
                                            .gap(px(5.))
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(t::fg2())
                                                    .child("当前密码"),
                                            )
                                            .child(g.input("account")),
                                    )
                                })
                                .child(
                                    v_flex()
                                        .gap(px(5.))
                                        .child(div().text_size(px(12.)).text_color(t::fg2()).child(
                                            if member { "初始密码" } else { "新密码" },
                                        ))
                                        .child(g.input("replacement")),
                                ),
                        )
                        .child(row().pt(px(2.)).child(if member {
                            g.button("确认创建", Cmd::AddMember, true, cx)
                        } else {
                            g.button("保存新密码", Cmd::AccountPassword, true, cx)
                        })),
                );
            return p;
        }

        if g.menu != "devices" {
            return p;
        }

        // 5. Logged-in Devices Card
        let dev_count = g.devices.1.len();
        let has_others = g
            .devices
            .1
            .iter()
            .any(|d| d["device"].as_str().unwrap_or_default() != g.devices.0);

        let mut card = v_flex()
            .w_full()
            .rounded(px(12.))
            .bg(t::bg1())
            .border_1()
            .border_color(t::line())
            .overflow_hidden()
            .child(
                h_flex()
                    .w_full()
                    .px(px(16.))
                    .py(px(11.))
                    .bg(t::bg0())
                    .border_b_1()
                    .border_color(t::line())
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t::fg())
                                    .child("设备列表"),
                            )
                            .when(dev_count > 0, |r| {
                                r.child(
                                    div()
                                        .px(px(7.))
                                        .py(px(1.))
                                        .rounded_full()
                                        .bg(t::bg3())
                                        .text_size(px(11.))
                                        .text_color(t::fg2())
                                        .child(format!("{dev_count} 台")),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .items_center()
                            .child(
                                div()
                                    .id("dev-refresh")
                                    .px(px(10.))
                                    .py(px(4.))
                                    .rounded(px(6.))
                                    .bg(t::bg3())
                                    .border_1()
                                    .border_color(t::line())
                                    .text_size(px(12.))
                                    .text_color(t::fg2())
                                    .hover(|s| s.bg(t::bg4()).text_color(t::fg()))
                                    .pressable()
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.dispatch_security(Cmd::Devices, w, cx)
                                    }))
                                    .child("刷新"),
                            )
                            .when(has_others, |r| {
                                r.child(
                                    div()
                                        .id("dev-revoke-others")
                                        .px(px(10.))
                                        .py(px(4.))
                                        .rounded(px(6.))
                                        .bg(t::red_bg())
                                        .border_1()
                                        .border_color(t::red().opacity(0.32))
                                        .text_size(px(12.))
                                        .text_color(t::red())
                                        .hover(|s| {
                                            s.bg(t::red_bg_hover())
                                                .border_color(t::red().opacity(0.55))
                                        })
                                        .pressable()
                                        .on_click(cx.listener(|this, _, w, cx| {
                                            this.dispatch_security(
                                                Cmd::Revoke("others".into()),
                                                w,
                                                cx,
                                            )
                                        }))
                                        .child("退出其他设备"),
                                )
                            }),
                    ),
            );

        if g.devices.1.is_empty() {
            card = card.child(
                div()
                    .w_full()
                    .px(px(16.))
                    .py(px(22.))
                    .flex()
                    .justify_center()
                    .text_size(px(12.5))
                    .text_color(t::fg3())
                    .child(if g.running.is_some() {
                        "正在获取已登录设备…"
                    } else {
                        "暂无设备记录，点击右上角「刷新」重试"
                    }),
            );
        } else {
            for (i, d) in g.devices.1.iter().enumerate() {
                let id = d["device"].as_str().unwrap_or_default().to_owned();
                let this_device = id == g.devices.0;
                let raw_name = d["name"].as_str().unwrap_or_default();
                let (display_name, os_badge) = match raw_name.to_ascii_lowercase().as_str() {
                    "macos" => ("macOS".to_string(), "MAC"),
                    "windows" => ("Windows".to_string(), "WIN"),
                    "linux" => ("Linux".to_string(), "LIN"),
                    _ => (
                        if raw_name.is_empty() {
                            "未知设备".to_string()
                        } else {
                            raw_name.to_string()
                        },
                        "DEV",
                    ),
                };
                let last_seen =
                    fmt_date(d["last"].as_i64().unwrap_or_default().saturating_mul(1000));

                card = card.child(
                    h_flex()
                        .w_full()
                        .px(px(16.))
                        .py(px(12.))
                        .when(i > 0, |r| r.border_t_1().border_color(t::line()))
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(
                            h_flex()
                                .flex_1()
                                .gap(px(12.))
                                .items_center()
                                .min_w(px(0.))
                                .child(
                                    div()
                                        .w(px(36.))
                                        .h(px(30.))
                                        .flex_shrink_0()
                                        .rounded(px(7.))
                                        .bg(if this_device { t::teal_bg() } else { t::bg3() })
                                        .border_1()
                                        .border_color(if this_device {
                                            t::teal().opacity(0.32)
                                        } else {
                                            t::line()
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(10.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(if this_device { t::teal() } else { t::fg2() })
                                        .child(os_badge),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .gap(px(2.))
                                        .min_w(px(0.))
                                        .child(
                                            h_flex()
                                                .gap(px(7.))
                                                .items_center()
                                                .min_w(px(0.))
                                                .child(
                                                    div()
                                                        .min_w(px(0.))
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_ellipsis()
                                                        .text_size(px(13.))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(t::fg())
                                                        .child(display_name),
                                                )
                                                .when(this_device, |r| {
                                                    r.child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .px(px(6.))
                                                            .py(px(1.))
                                                            .rounded(px(4.))
                                                            .bg(t::teal_bg())
                                                            .text_size(px(10.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t::teal())
                                                            .child("当前设备"),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .min_w(px(0.))
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_size(px(11.5))
                                                .text_color(t::fg3())
                                                .child(format!("最近活跃 · {last_seen}")),
                                        ),
                                ),
                        )
                        .when(!this_device, |r| {
                            r.child(
                                div()
                                    .id(("revoke", i))
                                    .flex_shrink_0()
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded(px(6.))
                                    .bg(t::bg3())
                                    .border_1()
                                    .border_color(t::line())
                                    .text_size(px(12.))
                                    .text_color(t::fg2())
                                    .hover(|s| {
                                        s.bg(t::red_bg())
                                            .border_color(t::red().opacity(0.45))
                                            .text_color(t::red())
                                    })
                                    .active(|a| a.bg(t::red_bg_hover()))
                                    .pressable()
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.dispatch_security(Cmd::Revoke(id.clone()), w, cx)
                                    }))
                                    .child("移除"),
                            )
                        }),
                );
            }
        }
        p.child(card)
    }
    pub fn lock_page(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .size_full()
            .bg(t::bg0())
            .text_color(t::fg())
            .child(self.render_minimal_titlebar(window, true, cx))
            .child(
                v_flex()
                    .flex_1()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .child(if self.config.local_path.is_some() {
                        div()
                            .w(px(420.))
                            .child(self.account_panel(cx))
                            .into_any_element()
                    } else {
                        let g = &self.guard;
                        v_flex()
                            .w(px(392.))
                            .p(px(24.))
                            .bg(t::bg1())
                            .border_1()
                            .border_color(t::line())
                            .rounded(px(15.))
                            .gap(px(12.))
                            .child(section_h3("解锁已有笔记库"))
                            .child(section_hint(&g.message))
                            .child(g.input("pass"))
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .child(g.button("解锁", Cmd::Unlock, true, cx))
                                    .child(g.button("切换笔记库", Cmd::Switch, false, cx)),
                            )
                            .child(g.input("new"))
                            .child(g.button("使用恢复密钥", Cmd::Recover, false, cx))
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }
}
#[cfg(windows)]
fn session_locked() -> bool {
    use windows_sys::Win32::System::StationsAndDesktops::{
        CloseDesktop, DESKTOP_READOBJECTS, OpenInputDesktop,
    };
    unsafe {
        let d = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if d.is_null() {
            return true;
        }
        CloseDesktop(d);
        false
    }
}
#[cfg(target_os = "macos")]
fn session_locked() -> bool {
    crate::backend::mac::take_lock()
}
#[cfg(not(any(windows, target_os = "macos")))]
fn session_locked() -> bool {
    false
}

#[cfg(test)]
mod sync_tests {
    use super::sync_badge;

    #[test]
    fn background_poll_preserves_result_but_sync_and_slow_requests_are_visible() {
        use super::SyncAttempt;
        let poll = SyncAttempt::new(true, false, "已同步");
        assert_eq!(poll.display("已同步", poll.started), "已同步");
        assert_eq!(
            poll.display("已同步", poll.started + SyncAttempt::SHOW_AFTER),
            "已同步"
        );
        assert_eq!(poll.display("待同步", poll.started), "待同步");
        let late = poll.started + SyncAttempt::SLOW;
        assert_eq!(sync_badge(poll.display("已同步", late)).0, "同步较慢");
        for status in ["同步失败 · 连接异常", "请查看冲突副本", "等待解锁"] {
            assert_eq!(
                SyncAttempt::new(true, false, status).display(status, late),
                status
            );
        }
        for (auto, dirty, status) in [
            (true, true, "已同步"),
            (false, false, "已同步"),
            (true, false, "等待同步"),
            (true, false, "待同步"),
        ] {
            let active = SyncAttempt::new(auto, dirty, status);
            if auto {
                assert_eq!(active.display(status, active.started), status);
            } else {
                assert_eq!(
                    sync_badge(active.display(status, active.started)).0,
                    "同步中"
                );
            }
            assert_eq!(
                sync_badge(active.display(status, active.started + SyncAttempt::SHOW_AFTER)).0,
                "同步中"
            );
            assert_eq!(
                sync_badge(active.display(status, active.started + SyncAttempt::SLOW)).0,
                "同步较慢"
            );
        }
    }

    #[test]
    fn lost_push_connection_restores_a_bounded_poll_interval() {
        use super::{RealtimeState::*, fallback_poll};
        assert!(fallback_poll(Connected, true).is_none());
        for state in [Disconnected, Unsupported] {
            assert_eq!(fallback_poll(state, true).unwrap().as_secs(), 5);
            assert_eq!(fallback_poll(state, false).unwrap().as_secs(), 20);
        }
    }

    #[test]
    fn footer_distinguishes_sync_states_and_preserves_error_priority() {
        let mut colors = Vec::new();
        for (full, short) in [
            ("本地笔记", "本地笔记"),
            ("等待同步", "待同步"),
            ("正在同步…", "同步中"),
            ("已同步", "已同步"),
            ("同步已暂停", "已暂停"),
            ("等待解锁 · 待下载 1", "等待解锁"),
            ("请查看冲突副本 · 冲突 2", "有冲突"),
            ("同步失败 · 请确认批量删除", "待确认"),
            ("同步失败 · 需要重新登录", "请登录"),
            ("同步失败 · 连接异常 · timeout", "连接异常"),
            ("同步失败 · 写入错误", "同步失败"),
        ] {
            let (label, color) = sync_badge(full);
            assert_eq!(label, short);
            assert!(!colors.contains(&color), "{short} reused a status color");
            colors.push(color);
        }
        assert_eq!(sync_badge("待同步 · 待上传 1"), sync_badge("等待同步"));
    }
}
