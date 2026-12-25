//! A session-local activity log. Never put account operations or note text in the log.
use super::helpers::{action_btn, fmt_rel_time};
use super::*;
use crate::backend::sync::Command as Cmd;
use gpui::{AnyElement, StatefulInteractiveElement};
use gpui_component::scroll::ScrollableElement as _;
use mynote_core::clock::{local_at, now_ms};

#[derive(Default)]
pub(super) struct Center {
    last: Option<i64>,
    events: Vec<(i64, String)>,
    changes: Vec<(i64, &'static str, Option<String>)>,
}
fn bytes(n: usize) -> String {
    if n >= 1024 * 1024 {
        format!("{:.1} MiB", n as f64 / 1048576.)
    } else {
        format!("{:.1} KiB", n as f64 / 1024.)
    }
}
impl MyNoteApp {
    pub(super) fn track_change(&mut self, kind: &'static str, id: Option<&str>) {
        if !self.config.linked.contains_key(&self.config.vault_path) {
            return;
        }
        let events = &mut self.sync_center.changes;
        events.retain(|(_, k, n)| *k != kind || n.as_deref() != id);
        events.insert(0, (now_ms(), kind, id.map(str::to_owned)));
        events.truncate(12);
    }
    pub(super) fn open_sync_center(&mut self, c: &mut Context<Self>) {
        if !self.config.linked.contains_key(&self.config.vault_path) {
            self.open_settings(SettingsTab::Account, c);
            return;
        }
        self.open_overlay(ActiveOverlay::SyncCenter, c)
    }
    pub(super) fn record_sync(&mut self, verify: bool) {
        let data = self.backend.transfer.lock().unwrap().clone();
        if data.root != self.config.vault_path || !self.config.linked.contains_key(&data.root) {
            return;
        }
        let now = now_ms();
        let ok = self.guard.status == "已同步";
        if ok {
            self.sync_center.last = Some(now)
        }
        let Some(r) = data.report else { return };
        if ok && !verify && r.sent == 0 && data.received == 0 && !self.sync_center.events.is_empty()
        {
            return;
        }
        let op = if verify { "检查与同步" } else { "同步" };
        let label = if ok {
            "完成"
        } else if self.guard.status.contains("冲突") {
            "有冲突"
        } else {
            "未完成"
        };
        let entry = format!(
            "{op}{label}    上传 {}  ·  接收 {}  ·  {}",
            r.sent,
            data.received,
            bytes(data.bytes)
        );
        self.sync_center.events.insert(0, (now, entry));
        self.sync_center.events.truncate(20);
    }
    pub(super) fn sync_modal(&self, w: &Window, c: &mut Context<Self>) -> AnyElement {
        let meter = self.backend.transfer.lock().unwrap().clone();
        let report = meter
            .report
            .as_ref()
            .filter(|_| meter.root == self.config.vault_path);
        let paused = self.config.paused.contains(&self.config.vault_path);
        let busy = self.guard.running.is_some();
        let status = self.guard.display_status();
        let (label, dot) = super::security::sync_indicator(status, c.reduce_motion());
        let row = |s: String| div().text_size(px(12.)).text_color(t::fg2()).child(s);
        let mut panel = v_flex()
            .w(px(562.).min(w.viewport_size().width - px(34.)))
            .rounded(px(14.))
            .p(px(20.))
            .gap(px(14.))
            .bg(t::bg2())
            .border_1()
            .border_color(t::line2())
            .text_color(t::fg())
            .text_size(px(13.))
            .child(
                super::modals::panel_header()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(17.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .when(cfg!(target_os = "macos"), |s| s.text_right())
                            .child("同步管理中心"),
                    )
                    .child(h_flex().items_center().gap(px(8.)).child(dot).child(label))
                    .child(
                        super::modals::panel_close("sync-close")
                            .on_click(c.listener(|a, _, _, c| a.close_overlay(c))),
                    ),
            )
            .child(row(format!(
                "{}   ·   {}   ·   {}",
                self.config.username,
                if self.guard.realtime_connected() {
                    "实时连接"
                } else if paused {
                    "暂停中"
                } else {
                    "等待实时连接"
                },
                self.sync_center.last.map_or_else(
                    || "本次会话尚无成功记录".into(),
                    |at| format!("上次同步 {}", fmt_rel_time(at))
                )
            )));
        let mut counters = h_flex().gap(px(9.)).w_full();
        for (k, v) in [
            ("待上传", report.map(|r| r.pending)),
            ("已下载待应用", report.map(|r| r.incoming)),
            ("同步冲突", report.map(|r| r.conflicts)),
        ] {
            counters = counters.child(
                v_flex()
                    .flex_1()
                    .rounded(px(9.))
                    .p(px(12.))
                    .gap(px(4.))
                    .bg(t::bg1())
                    .child(row(k.into()))
                    .child(
                        div()
                            .text_size(px(21.))
                            .text_color(if v.unwrap_or(0) > 0 {
                                t::amber()
                            } else {
                                t::fg()
                            })
                            .child(v.map_or_else(|| "—".into(), |n| n.to_string())),
                    ),
            )
        }
        panel = panel.child(counters);
        let show_progress = busy && matches!(label, "同步中" | "同步较慢");
        if show_progress && report.is_some() {
            let state = if meter.sending > 0 {
                format!("正在上传加密对象 · {}", bytes(meter.sending))
            } else if meter.fetching > 0 {
                format!("正在下载 {} 个对象", meter.fetching)
            } else {
                "正在比对笔记库".into()
            };
            panel = panel.child(row(format!(
                "{state}    已传输 {} · 已校验接收 {} 项",
                bytes(meter.bytes),
                meter.received
            )))
        } else if status.starts_with("同步失败")
            || status.contains("确认")
            || status.contains("登录")
        {
            panel = panel.child(
                div()
                    .text_size(px(12.))
                    .text_color(t::amber())
                    .child(status.chars().take(160).collect::<String>()),
            );
        } else {
            panel = panel.child(row(
                "队列按加密对象计数，尚未扫描的编辑会在下次同步时计入。".into(),
            ))
        }
        let mut list = v_flex().gap(px(9.));
        if !self.sync_center.changes.is_empty() {
            list = list.child(
                div()
                    .text_color(t::fg3())
                    .text_size(px(11.))
                    .child("本机最近变更 · 同步结果见下方"),
            );
            for (at, kind, id) in &self.sync_center.changes {
                let title = id
                    .as_ref()
                    .and_then(|id| self.notes.iter().find(|n| &n.id == id))
                    .map(|n| {
                        if n.encrypted {
                            "加密笔记"
                        } else {
                            n.title.as_str()
                        }
                    })
                    .unwrap_or("");
                list = list.child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .truncate()
                                .text_size(px(12.))
                                .child(format!("{kind}   {title}")),
                        )
                        .child(row(fmt_rel_time(*at))),
                );
            }
        }
        for (idx, (copy, source)) in meter.note_conflicts.iter().enumerate() {
            if report.is_none() {
                break;
            }
            let Some(n) = self.notes.iter().find(|n| n.id == *copy) else {
                continue;
            };
            let id = n.id.clone();
            let first = source.clone().filter(|src| {
                *src != id
                    && self.split_eligible(n)
                    && self
                        .notes
                        .iter()
                        .any(|other| other.id == *src && self.split_eligible(other))
            });
            list = list.child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_color(t::amber())
                            .child(n.title.clone()),
                    )
                    .child(
                        action_btn(
                            ("compare", idx),
                            if first.is_some() {
                                "分屏核对"
                            } else {
                                "查看副本"
                            },
                            false,
                        )
                        .on_click(c.listener(move |a, _, w, c| {
                            a.close_overlay(c);
                            a.view = "all".into();
                            if let Some(orig) = &first {
                                a.open_from_list(orig.clone(), true, w, c);
                                if !a.saving && a.workspace.id() == Some(orig.as_str()) {
                                    a.split_with(&id, Some(false), w, c)
                                }
                            } else {
                                a.open_from_list(id.clone(), true, w, c)
                            }
                        })),
                    ),
            );
        }
        list = list.child(
            div()
                .text_color(t::fg3())
                .text_size(px(11.))
                .child("本次会话 · 最近同步"),
        );
        if self.sync_center.events.is_empty() {
            list = list.child(row("暂无同步记录".into()))
        }
        for (at, text) in &self.sync_center.events {
            list = list.child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(row(text.clone()))
                    .child(
                        div().text_size(px(11.)).text_color(t::fg3()).child(
                            local_at(*at)
                                .map(|t| t.strftime("%H:%M:%S").to_string())
                                .unwrap_or_default(),
                        ),
                    ),
            )
        }
        panel = panel.child(
            div()
                .id("sync-history")
                .max_h((w.viewport_size().height - px(372.)).clamp(px(72.), px(225.)))
                .overflow_y_scrollbar()
                .child(list),
        );
        let actions = h_flex()
            .flex_wrap()
            .gap(px(7.))
            .child(
                action_btn("sync-account", "账号与同步", false)
                    .on_click(c.listener(|a, _, _, c| a.open_settings(SettingsTab::Account, c))),
            )
            .child({
                let mut controls = h_flex()
                    .gap(px(7.))
                    .flex_wrap()
                    .when(show_progress, |s| s.opacity(0.55));
                for (id, label, command, primary) in [
                    ("sync-device", "登录设备", Cmd::Devices, false),
                    (
                        "sync-hold",
                        if paused { "恢复同步" } else { "暂停" },
                        Cmd::Pause,
                        false,
                    ),
                    ("verify-sync", "检查并同步", Cmd::Verify, false),
                    (
                        "sync-now",
                        if self.guard.status.starts_with("同步失败") {
                            "重试"
                        } else {
                            "立即同步"
                        },
                        Cmd::Sync(false),
                        true,
                    ),
                ] {
                    if paused && matches!(command, Cmd::Verify | Cmd::Sync(_)) {
                        continue;
                    }
                    controls = controls.child(action_btn(id, label, primary).on_click(c.listener(
                        move |a, _, w, c| {
                            if a.guard.running.is_some() {
                                a.show_toast("正在同步，请稍后再试", false, c);
                                return;
                            }
                            if matches!(command, Cmd::Devices) {
                                a.open_settings(SettingsTab::Account, c);
                                a.guard.menu = "devices";
                            }
                            a.dispatch_security(command.clone(), w, c)
                        },
                    )));
                }
                controls
            });
        panel.child(actions).into_any_element()
    }
}
