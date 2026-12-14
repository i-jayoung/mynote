//! About panel and hand-off to the existing save → sync → backup → quit path.
use super::helpers::Pressable as _;
use super::{
    MyNoteApp,
    helpers::{action_btn, section_h3, section_hint},
};
use crate::{backend::updates::Preferences, theme as t};
use gpui::{
    AnimationExt, Context, InteractiveElement, IntoElement, ParentElement, SpringAnimation,
    SpringConfig, StatefulInteractiveElement, Styled, div, img, prelude::FluentBuilder as _, px,
};
use gpui_component::{h_flex, v_flex};

fn sync_allows_install(config: &mynote_core::AppConfig, status: &str) -> bool {
    // local_path holds the original vault while the user is working in a cloud cache.
    if config.local_path.is_none() && config.username.is_empty() {
        return true;
    }
    config.linked.contains_key(&config.vault_path)
        && !config.paused.contains(&config.vault_path)
        && status == "已同步"
}

impl MyNoteApp {
    pub(super) fn poll_updates(&mut self, cx: &mut Context<Self>) {
        if self.backend.updates.lock().unwrap().poll() {
            cx.notify();
        }
    }

    pub(super) fn finish_quit(&mut self, cx: &mut Context<Self>) {
        let safe = !self.saving
            && self.save_inflight.is_none()
            && !self.backup.busy()
            && self.guard.running.is_none()
            && sync_allows_install(&self.config, &self.guard.status);
        let result = self.backend.updates.lock().unwrap().launch_on_exit(safe);
        match result {
            Ok(()) => cx.quit(),
            Err(e) => self.show_toast(e.to_string(), true, cx),
        }
    }

    pub(super) fn updates_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let updates = self.backend.updates.lock().unwrap();
        let prefs = updates.prefs;
        let checked = prefs
            .checked
            .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
            .map(|dt| {
                format!(
                    "上次检查  {}",
                    dt.with_timezone(&chrono::Local).format("%m-%d %H:%M")
                )
            });
        let toggle = |id: &'static str,
                      title: &'static str,
                      enabled: bool,
                      flip: fn(&mut Preferences),
                      cx: &mut Context<Self>| {
            h_flex()
                .id(id)
                .w_full()
                .h(px(44.))
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(t::line())
                .pressable()
                .hover(|s| s.bg(t::hover_subtle()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let result = {
                        let mut u = this.backend.updates.lock().unwrap();
                        let mut next = u.prefs;
                        flip(&mut next);
                        let result = u.save(next);
                        if result.is_ok() && id == "update-download" && next.download {
                            u.download()
                        }
                        result
                    };
                    if result.is_err() {
                        this.show_toast("无法保存更新设置", true, cx)
                    }
                    cx.notify();
                }))
                .child(div().text_size(px(13.)).text_color(t::fg()).child(title))
                .child(
                    h_flex()
                        .w(px(32.))
                        .h(px(18.))
                        .rounded(px(10.))
                        .flex_shrink_0()
                        .items_center()
                        // The row ID scopes each spring. Reversing a toggle keeps its velocity.
                        .with_spring(
                            "switch-motion",
                            SpringAnimation::new(SpringConfig::new(520., 43., 1.))
                                .to(px(if enabled { 14. } else { 0. }))
                                .with_epsilon(0.04),
                            |track, offset| {
                                let x = f32::from(offset).clamp(0., 14.);
                                let fraction = x / 14.;
                                track
                                    .bg(t::bg4().blend(t::amber().opacity(fraction)))
                                    .pl(px(3. + x))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .size(px(12.))
                                            .rounded(px(6.))
                                            .bg(t::fg2().blend(t::bg0().opacity(fraction))),
                                    )
                            },
                        ),
                )
        };
        let portable = crate::backend::updates::portable();
        let platform = if cfg!(all(windows, target_arch = "aarch64")) {
            "Windows · ARM64"
        } else if cfg!(windows) {
            "Windows · x64"
        } else if cfg!(target_arch = "aarch64") {
            "macOS · Apple Silicon"
        } else {
            "macOS · Intel"
        };
        v_flex()
            .w_full()
            .gap(px(16.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(12.))
                    .child(img("mynote-logo.png").size(px(44.)).flex_shrink_0())
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t::fg())
                                    .child("MyNote"),
                            )
                            .child(section_hint(&format!(
                                "V{}  ·  {platform}",
                                env!("CARGO_PKG_VERSION")
                            ))),
                    )
                    .when(!updates.busy(), |s| {
                        s.child(
                            action_btn("check-updates", "检查更新", updates.available.is_none())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.backend.updates.lock().unwrap().check();
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                v_flex()
                    .w_full()
                    .min_w(px(0.))
                    .p(px(14.))
                    .gap(px(8.))
                    .rounded(px(9.))
                    .bg(t::bg1())
                    .border_1()
                    .border_color(t::line())
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(if updates.ready { t::teal() } else { t::fg() })
                            .child(updates.status.clone()),
                    )
                    .when_some(checked, |s, time| s.child(section_hint(&time)))
                    .when_some(updates.available.as_ref(), |s, item| {
                        s.child(section_h3(&format!(
                            "V{}   ·   {:.1} MB",
                            item.version,
                            item.mb()
                        )))
                        .when(!item.notes.is_empty(), |s| {
                            s.child(section_hint(&item.notes))
                        })
                        .when_some(updates.progress, |s, percent| {
                            s.child(
                                h_flex()
                                    .gap(px(10.))
                                    .items_center()
                                    .child(
                                        div()
                                            .flex_1()
                                            .h(px(4.))
                                            .rounded(px(3.))
                                            .bg(t::bg4())
                                            .child(
                                                div()
                                                    .w(gpui::relative(percent as f32 / 100.))
                                                    .h_full()
                                                    .rounded(px(3.))
                                                    .bg(t::amber()),
                                            ),
                                    )
                                    .child(section_hint(&format!("{percent}%"))),
                            )
                        })
                        .when(!updates.busy(), |s| {
                            let label = if !updates.ready {
                                "下载更新"
                            } else if portable {
                                "打开便携包所在目录"
                            } else if cfg!(windows) {
                                "更新并重启"
                            } else {
                                "退出并打开安装器"
                            };
                            s.child(h_flex().child(
                                action_btn("apply-update", label, true).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if this.backend.updates.lock().unwrap().ready {
                                            if portable {
                                                let mut updates =
                                                    this.backend.updates.lock().unwrap();
                                                if !updates.available.as_ref().is_some_and(
                                                    |update| update.reveal_portable().is_ok(),
                                                ) {
                                                    updates.ready = false;
                                                    updates.status =
                                                        "打开失败，请重新下载便携包".into();
                                                    cx.notify();
                                                }
                                                return;
                                            }
                                            if this.backup.busy() || this.guard.running.is_some() {
                                                this.show_toast(
                                                    "正在同步或备份，请完成后再更新",
                                                    true,
                                                    cx,
                                                );
                                                return;
                                            }
                                            this.quit_for_update(true, cx);
                                        } else {
                                            this.backend.updates.lock().unwrap().download();
                                            cx.notify();
                                        }
                                    },
                                )),
                            ))
                        })
                    }),
            )
            .child(
                v_flex()
                    .w_full()
                    .child(section_h3("自动更新"))
                    .child(toggle(
                        "update-check",
                        "启动后及每 6 小时检查更新",
                        prefs.check,
                        |p| p.check = !p.check,
                        cx,
                    ))
                    .child(toggle(
                        "update-download",
                        "自动下载新版本",
                        prefs.download,
                        |p| p.download = !p.download,
                        cx,
                    ))
                    .when(cfg!(windows) && !portable, |s| {
                        s.child(toggle(
                            "update-exit",
                            "退出应用时自动安装",
                            prefs.on_exit,
                            |p| p.on_exit = !p.on_exit,
                            cx,
                        ))
                    }),
            )
            .child(section_hint(if portable {
                "便携版：下载后请退出应用和 MCP，将新版完整解压到新目录。不会自动安装。"
            } else if cfg!(windows) {
                "更新前会保存笔记并等待同步和备份。新版启动后自动清理已安装的更新包。"
            } else {
                "下载后请在系统安装器中确认安装。新版启动后自动清理已安装的更新包。"
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_cache_must_finish_sync_before_install() {
        let mut config = mynote_core::AppConfig::default();
        assert!(sync_allows_install(&config, "本地笔记"));
        config.local_path = Some("local".into());
        config.username = "user".into();
        config
            .linked
            .insert(config.vault_path.clone(), "vault".into());
        for state in [
            "同步失败",
            "正在同步…",
            "待同步",
            "请查看冲突副本",
            "已暂停",
        ] {
            assert!(!sync_allows_install(&config, state));
        }
        assert!(sync_allows_install(&config, "已同步"));
        config.paused.push(config.vault_path.clone());
        assert!(!sync_allows_install(&config, "已同步"));
    }
}
