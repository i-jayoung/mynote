use super::{
    MyNoteApp,
    editor::SmoothCaretOverlay,
    helpers::{FormInput, action_btn, fmt_date, section_h3, section_hint},
    state::{ActiveOverlay, SettingsTab},
};
use crate::{
    backend::{
        backup::{Job, Outcome, due},
        show_current_process_window,
    },
    theme as t,
};
use gpui::{Context, prelude::*, *};
use gpui_component::{
    Sizable as _, h_flex,
    input::{InputEvent, InputState},
    v_flex,
};
use mynote_core::{
    BackupConfig, BackupInterval, BackupProviderKind as Provider, GitHostKind, RemoteBackupItem,
    format_bytes,
};
use std::{collections::HashMap, sync::mpsc};

pub(super) struct Panel {
    draft: BackupConfig,
    inputs: HashMap<&'static str, Entity<InputState>>,
    carets: HashMap<&'static str, Entity<SmoothCaretOverlay>>,
    history: Option<Vec<RemoteBackupItem>>,
    message: String,
    error: bool,
    confirm: Option<Job>,
    preview: Option<(Job, String, Vec<mynote_core::NoteSummary>)>,
    page: usize,
    running: Option<(Job, mpsc::Receiver<anyhow::Result<Outcome>>)>,
    checked: Option<i64>,
    next_tick: i64,
    remask: bool,
    closing: bool,
    quitting: bool,
}

impl Panel {
    pub(super) fn new(
        cfg: &BackupConfig,
        window: &mut Window,
        cx: &mut Context<MyNoteApp>,
        subs: &mut Vec<Subscription>,
    ) -> Self {
        let mut inputs = HashMap::new();
        let mut carets = HashMap::new();
        let keep = cfg.keep_count.to_string();
        for (key, value, hint) in [
            ("local", &cfg.local.target_dir, "选择笔记库以外的文件夹"),
            (
                "dav",
                &cfg.webdav.endpoint,
                "https://dav.jianguoyun.com/dav/",
            ),
            ("user", &cfg.webdav.username, "用户名或邮箱"),
            ("password", &cfg.webdav.password, "应用专用密码"),
            ("davdir", &cfg.webdav.remote_dir, "MyNoteBackups"),
            (
                "endpoint",
                &cfg.s3.endpoint,
                "https://<account>.r2.cloudflarestorage.com",
            ),
            ("bucket", &cfg.s3.bucket, "存储桶名称"),
            ("region", &cfg.s3.region, "auto"),
            ("access", &cfg.s3.access_key_id, "Access Key ID"),
            ("secret", &cfg.s3.secret_access_key, "Secret Access Key"),
            ("prefix", &cfg.s3.prefix, "MyNoteBackups"),
            ("repo", &cfg.git.repo, "用户名/私有仓库名"),
            ("branch", &cfg.git.branch, "main"),
            ("token", &cfg.git.token, "具有仓库内容读写权限的 Token"),
            ("gitdir", &cfg.git.remote_dir, "MyNoteBackups"),
            ("keep", &keep, "10"),
        ] {
            let input = cx.new(|cx| {
                let mut s = InputState::new(window, cx).placeholder(hint);
                s.set_value(value.clone(), window, cx);
                if secret(key) {
                    s.set_masked(true, window, cx);
                }
                s
            });
            subs.push(
                cx.subscribe_in(&input, window, |_, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                }),
            );
            let caret = cx.new(|cx| SmoothCaretOverlay::for_input(&input, t::bg2(), cx));
            inputs.insert(key, input);
            carets.insert(key, caret);
        }
        Self {
            draft: cfg.clone(),
            inputs,
            carets,
            history: None,
            message: String::new(),
            error: false,
            confirm: None,
            preview: None,
            page: 0,
            running: None,
            checked: None,
            next_tick: 0,
            remask: false,
            closing: false,
            quitting: false,
        }
    }

    fn values(&self, saved: &BackupConfig, cx: &App) -> BackupConfig {
        let get = |key: &str| self.inputs[key].read(cx).value().to_string();
        let mut c = self.draft.clone();
        c.last_backup_at = saved.last_backup_at;
        c.last_backup_status = saved.last_backup_status.clone();
        c.last_backup_fingerprint = saved.last_backup_fingerprint.clone();
        c.local.target_dir = get("local");
        c.webdav.endpoint = get("dav");
        c.webdav.username = get("user");
        c.webdav.password = get("password");
        c.webdav.remote_dir = get("davdir");
        c.s3.endpoint = get("endpoint");
        c.s3.bucket = get("bucket");
        c.s3.region = get("region");
        c.s3.access_key_id = get("access");
        c.s3.secret_access_key = get("secret");
        c.s3.prefix = get("prefix");
        c.git.repo = get("repo");
        c.git.token = get("token");
        c.git.branch = get("branch");
        c.git.remote_dir = get("gitdir");
        c.keep_count = get("keep").trim().parse().unwrap_or(0);
        c
    }

    pub(super) fn busy(&self) -> bool {
        self.running.is_some()
    }
    pub(super) fn blocked(&self) -> bool {
        self.quitting
            || self
                .running
                .as_ref()
                .is_some_and(|(job, _)| job.restoring())
    }
    pub(super) fn progress(&self) -> &'static str {
        self.running
            .as_ref()
            .map_or("正在退出…", |(job, _)| job.label())
    }

    pub(super) fn mask(&self, window: &mut Window, cx: &mut Context<MyNoteApp>) {
        for (key, input) in &self.inputs {
            if secret(key) {
                input.update(cx, |s, cx| s.set_masked(true, window, cx));
            }
        }
    }
}

fn secret(k: &str) -> bool {
    matches!(k, "password" | "secret" | "token" | "access")
}

fn different_target(a: &BackupConfig, b: &BackupConfig) -> bool {
    a.provider != b.provider
        || match a.provider {
            Provider::Local => a.local != b.local,
            Provider::WebDav => a.webdav != b.webdav,
            Provider::S3 => a.s3 != b.s3,
            Provider::Cloud => false,
            Provider::Git => a.git != b.git,
        }
}

impl MyNoteApp {
    pub(super) fn enter_backup(&mut self, cx: &mut Context<Self>) {
        self.backup.confirm = None;
        if self.config.backup.is_configured()
            && !self.backup.busy()
            && self.backup.history.is_none()
        {
            self.start_backup_job(Job::List, cx);
        }
    }

    fn backup_error(&mut self, msg: String, cx: &mut Context<Self>) {
        self.backup.error = true;
        self.backup.message = msg.clone();
        self.show_toast(msg, false, cx);
    }

    fn save_backup_settings(&mut self, cx: &mut Context<Self>) -> bool {
        if self.backup.busy() {
            return false;
        }
        let mut cfg = self.backup.values(&self.config.backup, cx);
        if cfg.keep_count == 0 {
            self.backup_error("保留份数必须是正整数".into(), cx);
            return false;
        }
        if !cfg.is_configured() && (cfg.interval.interval_ms().is_some() || cfg.backup_on_close) {
            self.backup_error("启用自动备份前，请先填写目标平台信息".into(), cx);
            return false;
        }
        let changed = different_target(&cfg, &self.config.backup);
        if changed {
            cfg.last_backup_at = None;
            cfg.last_backup_status = None;
            cfg.last_backup_fingerprint = None;
        }
        if let Err(e) = self.backend.save_backup_config(cfg.clone()) {
            self.backup_error(format!("设置保存失败，{e}"), cx);
            return false;
        }
        if changed {
            self.backup.history = None;
            self.backup.checked = None;
            self.backup.next_tick = 0;
        }
        self.config.backup = cfg;
        self.backup.message = "设置已保存".into();
        self.backup.error = false;
        cx.notify();
        true
    }

    fn start_backup_job(&mut self, job: Job, cx: &mut Context<Self>) {
        if self.todos.busy || self.batch_busy {
            self.backup_error("正在保存待办或批量处理笔记，请稍后再试".into(), cx);
            return;
        }
        if self.backup.busy() {
            return;
        }
        if job.restoring() && self.guard.running.is_some() {
            self.backup_error("同步任务进行中，请稍后恢复".into(), cx);
            return;
        }
        if job.restoring() || matches!(job, Job::Backup { .. }) {
            self.flush_save_sync(cx);
            if self.saving || !self.flush_desktop_cards(cx) {
                self.backup.quitting = false;
                self.backup.closing = false;
                self.backup_error("编辑内容尚未保存，已取消操作".into(), cx);
                return;
            }
        }
        let cfg = if matches!(job, Job::Test) {
            self.backup.values(&self.config.backup, cx)
        } else {
            self.config.backup.clone()
        };
        self.backup.preview = None;
        self.backup.page = 0;
        let rx = self.backend.spawn_backup(job.clone(), cfg);
        self.backup.running = Some((job, rx));
        cx.notify();
    }

    pub(super) fn close_backup(&mut self, quit: bool, cx: &mut Context<Self>) {
        let enabled = self.config.backup.backup_on_close && !self.guard.locked;
        if !enabled && !self.backup.busy() {
            if quit {
                self.finish_quit(cx);
            }
            return;
        }
        self.backup.quitting |= quit;
        self.backup.closing |= enabled;
        self.continue_close(cx);
        cx.notify();
    }

    fn continue_close(&mut self, cx: &mut Context<Self>) {
        if self.backup.busy() {
            return;
        }
        if self.backup.closing {
            self.backup.closing = false;
            self.start_backup_job(Job::Backup { manual: false }, cx);
        } else if self.backup.quitting {
            self.backup.quitting = false;
            self.finish_quit(cx);
        }
    }

    pub(super) fn poll_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay == ActiveOverlay::Settings(SettingsTab::Backup) {
            self.backup.remask = true;
        } else if self.backup.remask {
            self.backup.mask(window, cx);
            self.backup.remask = false;
        }
        let now = chrono::Utc::now().timestamp_millis();
        let Some((_, rx)) = &self.backup.running else {
            if now >= self.backup.next_tick
                && self.overlay != ActiveOverlay::ConfirmBackup
                && self.overlay != ActiveOverlay::BackupExitFailed
            {
                self.backup.next_tick = now + 15000;
                if self.guard.running.is_none()
                    && !self.guard.locked
                    && !self.saving
                    && due(&self.config.backup, now, self.backup.checked)
                {
                    self.start_backup_job(Job::Backup { manual: false }, cx);
                }
            }
            return;
        };
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(anyhow::anyhow!("备份线程意外停止")),
        };
        let (job, _) = self.backup.running.take().unwrap();
        if job.restoring() {
            self.config = self.backend.config.read().unwrap().clone();
            if self.config.paused.contains(&self.config.vault_path) {
                self.guard.status = "同步已暂停".into();
            }
        }
        let mut cfg = self.config.backup.clone();
        let is_run = matches!(job, Job::Backup { .. });
        let mut failed = result.is_err();
        let mut refresh = false;
        if is_run {
            self.backup.checked = Some(now);
        }
        let mut message = match result {
            Err(e) => format!("操作失败，{e}"),
            Ok(out) => {
                if !self.guard.locked
                    && self.overlay == ActiveOverlay::Settings(SettingsTab::Backup)
                {
                    self.backup.preview = out.preview;
                }
                if let Some(id) = out.recovered {
                    self.guard.local_change(&self.config, true);
                    self.refresh_vault_data(cx);
                    self.show_toast("已恢复为独立副本，原笔记已保留", false, cx);
                    if !self.guard.locked {
                        self.open_from_list(id, true, window, cx);
                    }
                }
                if let Some(items) = out.history {
                    self.backup.history = Some(items);
                }
                if let Some((ts, fp)) = out.snapshot {
                    cfg.last_backup_at = Some(ts);
                    cfg.last_backup_fingerprint = Some(fp);
                    refresh = true;
                }
                if out.restored || matches!(job, Job::Delete(_)) {
                    cfg.last_backup_fingerprint = None;
                    refresh = !out.restored;
                }
                if out.restored {
                    self.backend.clear_unlocked_passwords();
                    super::desktop_card::DesktopCardManager::close_all(&self.backend, false, cx);
                    self.active_note = None;
                    self.view = "all".into();
                    self.search_input
                        .update(cx, |s, cx| s.set_value("", window, cx));
                    self.refresh_vault_data(cx);
                    self.select_note(self.notes.first().map(|n| n.id.clone()), window, cx);
                }
                out.message
            }
        };
        if is_run {
            cfg.last_backup_status = Some(message.clone());
        }
        if cfg != self.config.backup {
            if let Err(e) = self.backend.save_backup_config(cfg.clone()) {
                failed = true;
                message.push_str(&format!(" · 状态保存失败，{e}"));
            } else {
                self.config.backup = cfg;
            }
        }
        if !message.is_empty() {
            self.backup.message = message.clone();
            self.backup.error = failed;
            if failed
                || matches!(
                    job,
                    Job::Backup { manual: true } | Job::Delete(_) | Job::Test
                )
            {
                self.show_toast(message, false, cx);
            }
        }
        if refresh {
            self.backup.history = None;
        }
        if failed && self.backup.quitting && !self.backup.closing && is_run {
            self.backup.quitting = false;
            show_current_process_window();
            window.activate_window();
            self.open_overlay(ActiveOverlay::BackupExitFailed, cx);
        } else if self.backup.quitting || self.backup.closing {
            self.continue_close(cx);
        } else if refresh && self.overlay == ActiveOverlay::Settings(SettingsTab::Backup) {
            self.start_backup_job(Job::List, cx);
        }
        cx.notify();
    }
    fn confirm_backup(&mut self, job: Job, cx: &mut Context<Self>) {
        if self.backup.busy() {
            return;
        }
        self.backup.confirm = Some(job);
        self.open_overlay(ActiveOverlay::ConfirmBackup, cx);
    }

    pub(super) fn render_backup_confirmation(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let exit = self.overlay == ActiveOverlay::BackupExitFailed;
        let (title, desc, action) = if exit {
            ("退出前备份失败", self.backup.message.clone(), "仍然退出")
        } else {
            match &self.backup.confirm {
                Some(Job::Delete(name)) => (
                    "删除此快照？",
                    format!("{name}\n删除后将从备份列表中移除。"),
                    "删除",
                ),
                job => {
                    let name = match job {
                        Some(Job::Restore(n)) => n.clone(),
                        Some(Job::Import(p)) => p.display().to_string(),
                        _ => String::new(),
                    };
                    (
                        "选择恢复位置",
                        format!(
                            "{name}\n建议恢复到独立空目录。覆盖当前库会先创建安全快照，并暂停已关联的同步。仅恢复可信文件。"
                        ),
                        "覆盖当前库",
                    )
                }
            }
        };
        v_flex()
            .w(px(450.))
            .p(px(22.))
            .gap(px(16.))
            .rounded(px(12.))
            .bg(t::bg2())
            .child(section_h3(title))
            .child(section_hint(&desc))
            .when(
                !exit && matches!(self.backup.confirm, Some(Job::Restore(_) | Job::Import(_))),
                |p| {
                    let encrypted = match &self.backup.confirm {
                        Some(Job::Restore(n)) => n.ends_with(".mnbak"),
                        Some(Job::Import(p)) => p.extension().is_some_and(|s| s == "mnbak"),
                        _ => false,
                    };
                    p.child(
                        action_btn("preview-backup", "预览并选择单篇恢复", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(source) = this.backup.confirm.take() {
                                    this.open_overlay(
                                        ActiveOverlay::Settings(SettingsTab::Backup),
                                        cx,
                                    );
                                    this.start_backup_job(
                                        Job::Preview {
                                            source: Box::new(source),
                                            pick: None,
                                        },
                                        cx,
                                    );
                                }
                            }),
                        ),
                    )
                    .when(encrypted, |p| {
                        p.child(section_hint(
                            "恢复为新库时，填写原库密码或恢复密钥（本库可留空），再设置新主密码。",
                        ))
                        .child(self.guard.input("pass"))
                        .child(self.guard.input("new"))
                    })
                    .child(
                        action_btn("copy-restore", "恢复为新库（不连接云端）", true).on_click(
                            cx.listener(|this, _, window, cx| {
                                if let Some(job) = this.backup.confirm.clone() {
                                    this.open_overlay(
                                        ActiveOverlay::Settings(SettingsTab::Backup),
                                        cx,
                                    );
                                    this.dispatch_security(
                                        crate::backend::sync::Command::RestoreCopy(job),
                                        window,
                                        cx,
                                    );
                                }
                            }),
                        ),
                    )
                },
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        action_btn("cancel-backup", "返回设置", false).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.backup.confirm = None;
                                this.guard.clear_restore_inputs(window, cx);
                                this.open_overlay(ActiveOverlay::Settings(SettingsTab::Backup), cx);
                            },
                        )),
                    )
                    .child(
                        action_btn("accept-backup", action, exit).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if exit {
                                    cx.quit();
                                    return;
                                }
                                if let Some(job) = this.backup.confirm.take() {
                                    this.open_overlay(
                                        ActiveOverlay::Settings(SettingsTab::Backup),
                                        cx,
                                    );
                                    this.start_backup_job(job, cx);
                                }
                            },
                        )),
                    ),
            )
    }

    pub(super) fn render_backup(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &self.backup;
        let saved = &self.config.backup;
        let c = p.values(saved, cx);
        let dirty = c != *saved;
        let busy = p.busy();
        let field = |key: &'static str, label: &'static str| {
            h_flex()
                .w_full()
                .gap(px(8.))
                .items_center()
                .child(div().w(px(90.)).flex_shrink_0().child(section_hint(label)))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w(px(0.))
                        .child(
                            FormInput::new(&p.inputs[key])
                                .small()
                                .when(secret(key), |s| s.mask_toggle()),
                        )
                        .children(p.carets.get(key).cloned()),
                )
        };
        let row = || h_flex().gap(px(7.)).items_center();
        let providers = super::helpers::ChoiceTrack::default();
        let hosts = super::helpers::ChoiceTrack::default();
        let intervals = super::helpers::ChoiceTrack::default();
        let last = saved
            .last_backup_at
            .map(fmt_date)
            .unwrap_or_else(|| "尚无成功记录".into());
        let status = if busy {
            p.progress()
        } else if dirty {
            "有未保存的设置，保存后生效"
        } else {
            &p.message
        };
        let mut panel = v_flex()
            .w_full()
            .when_some(self.recovery_notice(cx), |p, n| p.child(n))
            .gap(px(10.))
            .child(
                row()
                    .justify_between()
                    .child(section_h3(&format!("上次成功 · {last}")))
                    .child(
                        row()
                            .child(action_btn("save-backup", "保存设置", dirty).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if this.save_backup_settings(cx)
                                        && this.config.backup.is_configured()
                                    {
                                        this.start_backup_job(Job::List, cx);
                                    }
                                }),
                            ))
                            .child(action_btn("test-backup", "测试连接", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.start_backup_job(Job::Test, cx);
                                }),
                            ))
                            .child(action_btn("run-backup", "立即备份", true).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if this.save_backup_settings(cx) {
                                        this.start_backup_job(Job::Backup { manual: true }, cx);
                                    }
                                }),
                            )),
                    ),
            )
            .when_some(
                saved.last_backup_status.as_deref().filter(|s| *s != status),
                |el, s| el.child(section_hint(s)),
            )
            .when(!status.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(px(12.))
                        .text_color(if p.error && !busy && !dirty {
                            t::red()
                        } else {
                            t::teal()
                        })
                        .child(status.to_string()),
                )
            })
            .child(
                row()
                    .id("backup-providers")
                    .relative()
                    .child(providers.clone())
                    .children(
                        [
                            Provider::Local,
                            Provider::WebDav,
                            Provider::S3,
                            Provider::Git,
                            Provider::Cloud,
                        ]
                        .into_iter()
                        .map(|kind| {
                            providers.button(kind.label(), kind == c.provider).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.backup.mask(window, cx);
                                    this.backup.draft.provider = kind;
                                    this.modal_focus_pending = true;
                                    cx.notify();
                                }),
                            )
                        }),
                    ),
            );
        panel = match c.provider {
            Provider::Local => {
                panel.child(
                    row()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .child(field("local", "备份目录")),
                        )
                        .child(action_btn("backup-pick", "选择文件夹", false).on_click(
                            cx.listener(|this, _, window, cx| {
                                let picked = rfd::FileDialog::new()
                                    .set_title("选择备份目录")
                                    .pick_folder();
                                this.guard.tick = std::time::Instant::now();
                                this.guard.activity = std::time::Instant::now();
                                if let Some(path) = picked {
                                    this.backup.inputs["local"].update(cx, |s, cx| {
                                        s.set_value(path.display().to_string(), window, cx)
                                    });
                                }
                            }),
                        )),
                )
            }
            Provider::WebDav => panel
                .child(
                    row().child(section_hint("地址预设")).children(
                        [
                            ("坚果云", "https://dav.jianguoyun.com/dav/"),
                            ("群晖", "https://nas.example.com:5006/"),
                            ("Alist", "https://alist.example.com/dav/"),
                        ]
                        .into_iter()
                        .map(|(label, url)| {
                            action_btn(label, label, false).on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.backup.inputs["dav"]
                                        .update(cx, |s, cx| s.set_value(url, window, cx));
                                },
                            ))
                        }),
                    ),
                )
                .child(field("dav", "服务器地址"))
                .child(field("user", "账号"))
                .child(field("password", "应用密码"))
                .child(field("davdir", "远端目录")),
            Provider::S3 => panel
                .child(field("endpoint", "Endpoint"))
                .child(field("bucket", "Bucket"))
                .child(field("region", "Region"))
                .child(field("access", "Access Key"))
                .child(field("secret", "Secret Key"))
                .child(field("prefix", "目录前缀"))
                .child(
                    row().child(
                        action_btn(
                            "s3-path",
                            if c.s3.path_style {
                                "路径式寻址 ✓"
                            } else {
                                "虚拟主机式寻址"
                            },
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let s = &mut this.backup.draft.s3;
                            s.path_style = !s.path_style;
                            cx.notify();
                        })),
                    ),
                ),
            Provider::Cloud => {
                panel.child(section_hint("使用当前已连接的私有云库，强制加密备份。"))
            }
            Provider::Git => panel
                .child(
                    row()
                        .id("backup-hosts")
                        .relative()
                        .child(hosts.clone())
                        .children([GitHostKind::GitHub, GitHostKind::Gitee].into_iter().map(
                            |host| {
                                hosts.button(host.label(), host == c.git.host).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        if this.backup.draft.git.host != host {
                                            this.backup.draft.git.host = host;
                                            this.backup.inputs["token"]
                                                .update(cx, |s, cx| s.set_value("", window, cx));
                                        }
                                        cx.notify();
                                    }),
                                )
                            },
                        )),
                )
                .child(field("repo", "私有仓库"))
                .child(field("branch", "已有分支"))
                .child(field("token", "Token"))
                .child(field("gitdir", "仓库目录"))
                .child(section_hint(
                    "通过 API 提交 ZIP。删除旧快照不会抹去 Git 提交历史。",
                )),
        };
        panel = panel
            .child(section_hint(
                "测试连接不会保存设置。立即备份会同时保存设置。请使用独立的备份目录。",
            ))
            .child(div().h(px(1.)).bg(t::line()))
            .child(
                row()
                    .id("backup-intervals")
                    .relative()
                    .child(intervals.clone())
                    .child(section_h3("定时备份"))
                    .children(
                        [
                            BackupInterval::Manual,
                            BackupInterval::Every1Hour,
                            BackupInterval::Every6Hours,
                            BackupInterval::Daily,
                        ]
                        .into_iter()
                        .map(|interval| {
                            intervals
                                .button(interval.label(), interval == c.interval)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.backup.draft.interval = interval;
                                    cx.notify();
                                }))
                        }),
                    ),
            )
            .child(
                row()
                    .child(div().w(px(170.)).child(field("keep", "保留份数")))
                    .child(
                        action_btn(
                            "backup-close",
                            if c.backup_on_close {
                                "关闭或退出时备份 ✓"
                            } else {
                                "关闭或退出时备份"
                            },
                            c.backup_on_close,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let c = &mut this.backup.draft;
                            c.backup_on_close = !c.backup_on_close;
                            cx.notify();
                        })),
                    )
                    .child(
                        action_btn(
                            "backup-trash",
                            if c.include_trash {
                                "包含回收站 ✓"
                            } else {
                                "包含回收站"
                            },
                            c.include_trash,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let c = &mut this.backup.draft;
                            c.include_trash = !c.include_trash;
                            cx.notify();
                        })),
                    ),
            )
            .child(section_hint(
                "自动备份会跳过未变化的内容。成功上传后，超出保留份数的旧快照将自动删除。",
            ))
            .child(div().h(px(1.)).bg(t::line()))
            .child(
                row().justify_between().child(section_h3("历史快照")).child(
                    row()
                        .child(action_btn("backup-import", "恢复本地 ZIP", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                let picked = rfd::FileDialog::new()
                                    .add_filter("MyNote", &["zip", "mnbak"])
                                    .pick_file();
                                this.guard.tick = std::time::Instant::now();
                                this.guard.activity = std::time::Instant::now();
                                if let Some(path) = picked {
                                    this.confirm_backup(Job::Import(path), cx);
                                }
                            }),
                        ))
                        .child(action_btn("backup-refresh", "刷新列表", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                if this.backup.values(&this.config.backup, cx) == this.config.backup
                                {
                                    this.start_backup_job(Job::List, cx);
                                } else {
                                    this.show_toast("请先保存设置", false, cx);
                                }
                            }),
                        )),
                ),
            );
        if dirty {
            panel = panel.child(section_hint("保存设置后可查看所选目标的快照。"));
        } else if let Some((source, fingerprint, notes)) = &p.preview {
            let pages = notes.len().div_ceil(15).max(1);
            panel =
                panel.child(
                    row()
                        .justify_between()
                        .child(section_hint(&format!(
                            "恢复预览 · {} 篇 · 第 {} / {} 页",
                            notes.len(),
                            p.page + 1,
                            pages
                        )))
                        .child(action_btn("hide-preview", "关闭预览", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.backup.preview = None;
                                cx.notify();
                            }),
                        )),
                );
            for (index, note) in notes.iter().enumerate().skip(p.page * 15).take(15) {
                let source = source.clone();
                let fingerprint = fingerprint.clone();
                let path = note.rel_path.clone();
                panel = panel.child(
                    row()
                        .justify_between()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(0.))
                                .gap(px(4.))
                                .child(section_h3(&path))
                                .child(section_hint(&note.snippet)),
                        )
                        .child(
                            action_btn(("recover-note", index), "恢复副本", false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.start_backup_job(
                                        Job::Preview {
                                            source: Box::new(source.clone()),
                                            pick: Some((path.clone(), fingerprint.clone())),
                                        },
                                        cx,
                                    );
                                }),
                            ),
                        ),
                );
            }
            panel = panel.child(
                row()
                    .when(p.page > 0, |buttons| {
                        buttons.child(action_btn("preview-prev", "上一页", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.backup.page = this.backup.page.saturating_sub(1);
                                cx.notify();
                            }),
                        ))
                    })
                    .when(p.page + 1 < pages, |buttons| {
                        buttons.child(action_btn("preview-next", "下一页", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.backup.page += 1;
                                cx.notify();
                            }),
                        ))
                    }),
            );
        } else if let Some(items) = &p.history {
            if items.is_empty() {
                panel = panel.child(section_hint("此目录还没有备份。"));
            }
            for (i, item) in items.iter().enumerate() {
                let restore = item.name.clone();
                let delete = item.name.clone();
                let time = item
                    .modified_ms
                    .and_then(chrono::DateTime::from_timestamp_millis)
                    .map(|d| {
                        d.with_timezone(&chrono::Local)
                            .format("%Y-%m-%d  %H:%M:%S")
                            .to_string()
                    })
                    .unwrap_or_else(|| item.name.clone());
                panel = panel.child(
                    row()
                        .justify_between()
                        .child(section_hint(&format!(
                            "{time}     {}",
                            format_bytes(item.size_bytes)
                        )))
                        .child(
                            row()
                                .child(action_btn(("restore", i), "恢复到此版本", false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.confirm_backup(Job::Restore(restore.clone()), cx);
                                    }),
                                ))
                                .child(action_btn(("delete", i), "删除", false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.confirm_backup(Job::Delete(delete.clone()), cx);
                                    }),
                                )),
                        ),
                );
            }
        } else if !busy {
            panel = panel.child(section_hint(
                "选择并保存目标后刷新列表，或直接恢复本地 ZIP。",
            ));
        }
        panel
    }
}
