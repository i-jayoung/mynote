//! Settings modal including backup and restore.

mod window;
pub(super) use window::SettingsWindow;

use super::MyNoteApp;
use super::folder_names::FolderNames;
use super::helpers::Pressable as _;
use super::helpers::{
    FormInput, action_btn, code_box, ease_out_cubic, fmt_hm, section_h3, section_hint,
};
use super::state::{ActiveOverlay, SettingsTab, ShortcutField};
use crate::backend::{McpClientInfo, open_in_explorer};
use crate::theme as t;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt, AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    SharedString, SpringAnimation, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Sizable as _, h_flex, v_flex};
use std::time::Duration;

type TabItem = (SettingsTab, &'static str, &'static str);
const LOCAL_TABS: &[TabItem] = &[
    (SettingsTab::Shortcuts, "st-keys", "快捷键"),
    (SettingsTab::Storage, "st-storage", "存储位置"),
    (SettingsTab::Api, "st-api", "本地 API"),
    (SettingsTab::Mcp, "st-mcp", "AI 与 MCP"),
    (SettingsTab::Backup, "st-backup", "备份与恢复"),
    (SettingsTab::Account, "st-account", "账号与同步"),
    (SettingsTab::Privacy, "st-privacy", "隐私与安全"),
    (SettingsTab::Updates, "st-updates", "关于与更新"),
];
const CLOUD_TABS: &[TabItem] = &[
    (SettingsTab::Shortcuts, "st-keys", "快捷键"),
    (SettingsTab::Api, "st-api", "API 与投递"),
    (SettingsTab::Mcp, "st-mcp", "AI 与 MCP"),
    (SettingsTab::Backup, "st-backup", "备份与恢复"),
    (SettingsTab::Account, "st-account", "账号与同步"),
    (SettingsTab::Privacy, "st-privacy", "隐私与安全"),
    (SettingsTab::Updates, "st-updates", "关于与更新"),
];

fn visible_tabs(local: bool) -> &'static [TabItem] {
    if local { LOCAL_TABS } else { CLOUD_TABS }
}

pub(super) fn visible_tab(requested: SettingsTab, local: bool) -> SettingsTab {
    if !local && requested == SettingsTab::Storage {
        SettingsTab::Account
    } else {
        requested
    }
}

// Use display names only for UI text. MCP grants must keep their actual vault paths.
fn client_scope_heading(names: FolderNames, scope: Option<&str>) -> String {
    let label = scope.map_or_else(|| "当前笔记库的全部目录".into(), |path| names.label(path));
    format!("新客户端授权范围 · {label}")
}

fn client_caption(names: FolderNames, client: &McpClientInfo) -> String {
    let stamp = mynote_core::clock::local_at(client.created)
        .map(|time| time.strftime("%m-%d %H:%M").to_string())
        .unwrap_or_default();
    let scope = client
        .scope
        .as_deref()
        .map_or_else(|| "全库".into(), |path| names.label(path));
    format!(
        "{} · {} · {scope} · {stamp}",
        client.transport,
        client.id.chars().take(8).collect::<String>()
    )
}

impl MyNoteApp {
    fn client_scope(&self) -> Option<String> {
        self.view.strip_prefix("f:").map(str::to_owned)
    }

    fn copy_client_config(&mut self, stdio: bool, cx: &mut Context<Self>) {
        let transport = if stdio { "Stdio" } else { "HTTP" };
        let scope = self.client_scope();
        let scoped = scope.is_some();
        let result = self
            .backend
            .vault
            .read()
            .unwrap()
            .grant_mcp(transport, scope);
        match result {
            Ok(token) => {
                self.mcp_info = self.backend.get_mcp_info();
                let template = if stdio {
                    if scoped {
                        &self.mcp_info.scoped_stdio_config_json
                    } else {
                        &self.mcp_info.stdio_config_json
                    }
                } else {
                    &self.mcp_info.http_config_json
                };
                let rendered = template
                    .replace("<client-token>", &token)
                    .replace("<cloud-writer-key>", &self.config.cloud_writer);
                let need_api_hint = (!stdio || self.config.secure) && !self.config.local_api();
                let toast = if need_api_hint {
                    "已复制专属配置，请记得在 API 设置中启用本机 HTTP API 服务"
                } else {
                    "已复制新客户端的专属配置，请妥善保管"
                };
                self.copy_str(rendered, toast, cx);
            }
            Err(_) => self.show_toast("无法创建授权，请检查所选目录和本机存储", false, cx),
        }
        cx.notify();
    }

    pub(super) fn render_settings_modal(
        &self,
        tab: SettingsTab,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let native = self.is_settings_window(window);
        let local = super::show_local_storage(&self.config);
        let tabs = visible_tabs(local);
        let tab = visible_tab(tab, local);
        let tab_idx = tabs
            .iter()
            .position(|item| item.0 == tab)
            .expect("visible settings tab");
        let tab_title = tabs[tab_idx].2;
        let tab_btn =
            |id: &'static str, label: &'static str, target: SettingsTab, cx: &mut Context<Self>| {
                let active = tab == target;
                h_flex()
                    .id(id)
                    .h(px(32.))
                    .flex_shrink_0()
                    .pl(px(15.))
                    .pr(px(super::SCROLL_GUTTER))
                    .gap(px(8.))
                    .items_center()
                    .rounded(px(7.))
                    .when(active, |s| s.text_color(t::list_selected_text()))
                    .when(!active, |s| s.text_color(t::fg2()))
                    .text_size(px(13.))
                    .list_feedback(active)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.settings_selected(target) {
                            this.recording_shortcut = None;
                            this.settings_tab_seq = this.settings_tab_seq.wrapping_add(1);
                            if let Some(state) = this.settings_window.as_mut() {
                                state.tab = target;
                            } else {
                                this.overlay = ActiveOverlay::Settings(target);
                            }
                            this.request_settings_focus();
                            if target == SettingsTab::Backup {
                                this.enter_backup(cx);
                            }
                            cx.notify();
                        }
                    }))
                    .child(label)
            };

        let body: AnyElement = match tab {
            SettingsTab::Privacy => self.privacy_settings(cx),
            SettingsTab::Updates => self.updates_panel(cx).into_any_element(),
            SettingsTab::Account => self.account_panel(cx).into_any_element(),
            SettingsTab::Backup => self.render_backup(cx).into_any_element(),
            SettingsTab::Storage => {
                let vault_str = self.config.vault_path.to_string_lossy().to_string();
                let vault_open = vault_str.clone();
                let mut tree = vec![vault_str.clone()];
                for f in &self.folders {
                    tree.push(format!(
                        "├─ {}/  ({} 篇)",
                        self.folder_names.label(&f.path),
                        f.note_count
                    ));
                }
                tree.push("└─ assets/  (附件图片)".into());
                v_flex()
                    .w_full()
                    .min_w(px(0.))
                    .gap(px(12.))
                    .child(section_h3("笔记存放位置"))
                    .child(section_hint(if self.config.secure {
                        "当前是旧版加密笔记库。可以打开其他已有笔记库。"
                    } else {
                        "本地笔记只保存在这台设备上。更改文件夹会迁移笔记、附件和回收站。"
                    }))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w(px(0.))
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .px(px(10.))
                                    .py(px(6.))
                                    .rounded(px(7.))
                                    .bg(t::bg0())
                                    .border_1()
                                    .border_color(t::line())
                                    .text_size(px(12.))
                                    .text_color(t::fg())
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(vault_str),
                            )
                            .child(action_btn("btn-pick-vault", "选择文件夹", true).on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.in_workspace(window, cx, Self::pick_vault_folder);
                                }),
                            ))
                            .child(
                                action_btn("btn-open-vault", "打开目录", false)
                                    .on_click(move |_, _, _| open_in_explorer(&vault_open)),
                            ),
                    )
                    .child(h_flex().child(
                        action_btn("switch-existing", "打开已有笔记库", false).on_click(
                            cx.listener(|this, _, w, cx| {
                                this.dispatch_security(crate::backend::sync::Command::Switch, w, cx)
                            }),
                        ),
                    ))
                    .child(section_h3("目录结构"))
                    .child(code_box(tree.join("\n")))
                    .into_any_element()
            }
            SettingsTab::Shortcuts => {
                let failures = self.backend.hotkey_failures.read().unwrap().clone();
                v_flex()
                    .w_full()
                    .min_w(px(0.))
                    .gap(px(10.))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w(px(0.))
                            .gap(px(12.))
                            .justify_between()
                            .items_center()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(2.))
                                    .child(section_h3("快捷键"))
                                    .child(section_hint(
                                        "点击右侧按键后，按新组合键设置，单按空格清除，按 Esc 取消。全局快捷键在后台也有效。",
                                    )),
                            )
                            .child(action_btn("btn-sc-reset", "恢复默认", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.recording_shortcut = None;
                                    this.reset_shortcuts(cx);
                                }),
                            )),
                    )
                    .when(!failures.is_empty(), |s| s.child(div().text_size(px(12.)).text_color(t::amber())
                        .child("部分全局快捷键未注册，可能已被其他应用占用。请更换组合键或退出冲突应用后重启。")))
                    .children(ShortcutField::all().into_iter().enumerate().map(|(i, field)| {
                        let is_rec = self.recording_shortcut == Some(field);
                        let failed = failures.iter().any(|k| k == self.shortcut_value(field));
                        let key_disp =
                            mynote_core::format_shortcut_display(self.shortcut_value(field));
                        h_flex()
                            .w_full()
                            .min_w(px(0.))
                            .py(px(8.))
                            .border_b_1()
                            .border_color(t::line())
                            .justify_between()
                            .items_center()
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(8.))
                                    .items_center()
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(t::fg())
                                            .child(field.label()),
                                    )
                                    .when(field.is_global() && !key_disp.is_empty(), |s| {
                                        s.child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(5.))
                                                .rounded(px(4.))
                                                .bg(if failed { t::amber_bg() } else { t::teal_bg() })
                                                .text_color(if failed { t::amber() } else { t::teal() })
                                                .text_size(px(10.5))
                                                .child(if failed { "全局未注册" } else { "全局" }),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id(("sc-pill", i))
                                    .flex_shrink_0()
                                    .px(px(10.))
                                    .py(px(4.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .when(is_rec, |s| {
                                        s.bg(t::amber_bg())
                                            .border_color(t::amber())
                                            .text_color(t::amber())
                                    })
                                    .when(!is_rec, |s| {
                                        s.bg(t::bg1())
                                            .border_color(t::line2())
                                            .text_color(t::fg2())
                                            .hover(|h| {
                                                h.bg(t::bg3())
                                                    .border_color(t::amber())
                                                    .text_color(t::fg())
                                            })
                                    })
                                    .active(|a| a.bg(t::bg4()))
                                    .text_size(px(11.5))
                                    .pressable()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.start_recording_shortcut(field, window, cx);
                                    }))
                                    .child(if is_rec {
                                        "按组合键 · 空格清除 · Esc 取消".to_string()
                                    } else if key_disp.is_empty() {
                                        "未设置".to_string()
                                    } else {
                                        key_disp
                                    }),
                            )
                    }))
                    .into_any_element()
            }
            SettingsTab::Api => {
                let is_cloud = self.config.local_path.is_some();
                let bind_addr = format!("http://127.0.0.1:{}", self.config.api_port);
                let bind_addr_cp = bind_addr.clone();
                let bind_error = self
                    .backend
                    .api_bind_error
                    .read()
                    .ok()
                    .and_then(|g| g.clone());
                let tok_cp = self.config.api_token.clone();
                let tok_view = if self.show_token {
                    self.config.api_token.clone()
                } else {
                    format!(
                        "{}••••••••••••••••",
                        self.config.api_token.chars().take(6).collect::<String>()
                    )
                };
                let sample_host = "127.0.0.1";
                let curl = format!(
                    "curl -X POST http://{}:{}/v1/notes \\\n  -H \"Authorization: Bearer {}\" \\\n  -H \"Content-Type: application/json\" \\\n  -d '{{\"title\":\"AI 每日摘要\",\"body\":\"## 今日重点\\n- ...\"}}'",
                    sample_host, self.config.api_port, self.config.api_token
                );
                let curl_cp = curl.clone();
                let curl = if self.config.api_token.is_empty() {
                    curl
                } else {
                    curl.replace(&self.config.api_token, &tok_view)
                };

                v_flex()
                    .w_full()
                    .min_w(px(0.))
                    .gap(px(10.))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w(px(0.))
                            .gap(px(12.))
                            .justify_between()
                            .items_center()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(2.))
                                    .child(section_h3(if is_cloud {
                                        "启用当前云端空间的本机 HTTP API"
                                    } else {
                                        "启用 HTTP API 服务"
                                    }))
                                    .child(section_hint(if is_cloud {
                                        "仅监听本机 127.0.0.1，使用当前账号专属令牌，支持完整读写、独立待办、归档与 MCP；锁定应用或退出账号后自动拦截（HTTP 423）。"
                                    } else {
                                        "仅监听本机 127.0.0.1，需携带当前空间专属 Bearer Token 鉴权；启用应用锁或锁库时自动拦截（HTTP 423）。"
                                    })),
                            )
                            .child(
                                action_btn(
                                    "btn-api-toggle",
                                    if self.config.api_enabled {
                                        if bind_error.is_some() {
                                            "启动失败（点击关闭）"
                                        } else {
                                            "运行中（点击关闭）"
                                        }
                                    } else {
                                        "已关闭（点击启用）"
                                    },
                                    self.config.api_enabled,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        let next = !this.config.api_enabled;
                                        if let Err(e) = this.backend.set_api_enabled(next) {
                                            this.show_toast(e.to_string(), true, cx);
                                        } else {
                                            this.refresh_vault_data(cx);
                                            this.show_toast(
                                                if next {
                                                    "API 服务已启用"
                                                } else {
                                                    "API 服务已关闭"
                                                },
                                                false,
                                                cx,
                                            );
                                        }
                                    },
                                )),
                            ),
                    )
                    .when_some(bind_error, |s, err_msg| {
                        s.child(
                            div()
                                .w_full()
                                .px(px(10.))
                                .py(px(7.))
                                .rounded(px(7.))
                                .bg(t::red_bg())
                                .border_1()
                                .border_color(t::red())
                                .text_size(px(12.))
                                .text_color(t::red())
                                .child(err_msg),
                        )
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .min_w(px(0.))
                            .gap(px(10.))
                            .items_center()
                            .child(
                                div()
                                    .w(px(52.))
                                    .flex_shrink_0()
                                    .text_size(px(12.))
                                    .text_color(t::fg3())
                                    .child("监听地址"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(12.))
                                    .text_color(t::fg())
                                    .child(bind_addr),
                            )
                            .child(action_btn("cp-addr", "复制", false).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.copy_str(bind_addr_cp.clone(), "监听地址已复制", cx);
                                },
                            ))),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w(px(0.))
                            .gap(px(10.))
                            .items_center()
                            .child(
                                div()
                                    .w(px(52.))
                                    .flex_shrink_0()
                                    .text_size(px(12.))
                                    .text_color(t::fg3())
                                    .child("端口"),
                            )
                            .child(div().w(px(110.)).flex_shrink_0().child(self.smooth_input(
                                &self.api_port_input,
                                FormInput::new(&self.api_port_input).small(),
                            )))
                            .child(action_btn("btn-apply-port", "应用端口", true).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.apply_api_port(cx);
                                }),
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(11.5))
                                    .text_color(t::fg3())
                                    .child(if self.config.api_enabled {
                                        "修改后立即生效"
                                    } else {
                                        "启用后使用此端口"
                                    }),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w(px(0.))
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div()
                                    .w(px(52.))
                                    .flex_shrink_0()
                                    .text_size(px(12.))
                                    .text_color(t::fg3())
                                    .child("令牌"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(12.))
                                    .text_color(t::fg())
                                    .child(tok_view),
                            )
                            .child(
                                action_btn(
                                    "btn-tok-show",
                                    if self.show_token { "隐藏" } else { "显示" },
                                    false,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.show_token = !this.show_token;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(action_btn("cp-tok", "复制", false).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.copy_str(tok_cp.clone(), "访问令牌已复制", cx);
                                },
                            )))
                            .child(action_btn("btn-tok-reset", "重置", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if this.backend.regenerate_token().is_ok() {
                                        this.refresh_vault_data(cx);
                                        this.show_toast("已重新生成访问令牌", false, cx);
                                    }
                                }),
                            )),
                    )
                    .child(section_h3("调用示例"))
                    .child(code_box(curl))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(
                                action_btn("btn-sim-api", "模拟一次 AI 写入", true).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        match this.backend.simulate_api_write() {
                                            Ok(_) => this.refresh_vault_data(cx),
                                            Err(e) => this.show_toast(e.to_string(), true, cx),
                                        }
                                    }),
                                ),
                            )
                            .child(action_btn("cp-curl", "复制 curl", false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.copy_str(curl_cp.clone(), "curl 命令已复制", cx);
                                }),
                            )),
                    )
                    .child(section_h3("最近请求"))
                    .when(self.api_log.is_empty(), |s| {
                        s.child(section_hint("还没有 API 请求记录。"))
                    })
                    .children(self.api_log.iter().take(6).map(|l| {
                        h_flex()
                            .w_full()
                            .min_w(px(0.))
                            .gap(px(10.))
                            .py(px(4.))
                            .border_b_1()
                            .border_color(t::line())
                            .text_size(px(11.5))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(t::fg3())
                                    .child(fmt_hm(l.time)),
                            )
                            .child(
                                div()
                                    .w(px(48.))
                                    .flex_shrink_0()
                                    .text_color(t::amber())
                                    .child(l.method.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_color(t::fg2())
                                    .child(l.path.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(t::violet())
                                    .child(l.status.to_string()),
                            )
                    }))
                    .when(is_cloud, |s| {
                        s.child(div().w_full().h(px(1.)).my(px(4.)).bg(t::line()))
                            .child(section_h3("云端离线投递 API · 桌面关闭时仍可写入"))
                            .child(section_hint(
                                "仅支持新增笔记。调用端本地加密后投递到云端队列，桌面端关闭或锁定时仍可接收，下次解锁并同步后自动合并。",
                            ))
                            .child(code_box(format!(
                                "POST {}",
                                mynote_core::key_manager::capture::ENDPOINT
                            )))
                            .child(section_hint(
                                "将投递密钥保存在调用端的 MYNOTE_CLOUD_KEY 环境变量中，切勿发送明文或泄露密钥。",
                            ))
                            .when(self.config.cloud_writer.is_empty(), |s| {
                                s.child(section_hint("请先完成一次云端同步以获取投递凭据。"))
                            })
                            .when(!self.config.cloud_writer.is_empty(), |s| {
                                s.child(
                                    h_flex()
                                        .gap(px(8.))
                                        .child(
                                            action_btn("copy-writer", "复制投递密钥", true)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    let key = this.config.cloud_writer.clone();
                                                    this.copy_str(key, "已复制投递密钥，请妥善保管", cx);
                                                })),
                                        )
                                        .child(
                                            action_btn("rotate-writer", "重置投递密钥", false)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.dispatch_security(
                                                        crate::backend::sync::Command::RotateWriter,
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        ),
                                )
                            })
                            .child(section_hint(
                                "命令行投递：echo '{\"title\":\"备忘\",\"body\":\"...\"}' | mynote-mcp --capture",
                            ))
                    })
                    .into_any_element()
            }
            SettingsTab::Mcp => {
                let is_cloud = self.config.local_path.is_some();
                let scoped = self.client_scope().is_some();
                let stdio_json = if scoped {
                    self.mcp_info.scoped_stdio_config_json.clone()
                } else {
                    self.mcp_info.stdio_config_json.clone()
                };
                let http_json = self.mcp_info.http_config_json.clone();
                let cloud_only_json = self.mcp_info.cloud_only_config_json.clone();
                let heading =
                    client_scope_heading(self.folder_names, self.client_scope().as_deref());
                let mut clients = v_flex().gap(px(6.)).child(section_h3(&heading)).child(
                    section_hint(if is_cloud {
                        "当前云端账号拥有独立的本机 MCP 授权列表（与本地库及其他账号完全隔离）。从左侧文件夹进入设置可限制访问范围，应用锁或锁库时自动拦截。"
                    } else {
                        "从左侧文件夹进入设置可限制访问范围。每次授权都会生成独立凭据，普通库离线访问也会检查授权。"
                    }),
                );
                for (index, client) in self.mcp_info.clients.iter().enumerate() {
                    let id = client.id.clone();
                    let caption = client_caption(self.folder_names, client);
                    clients = clients.child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(section_hint(&caption))
                            .child(action_btn(("revoke-mcp", index), "撤销", false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let result = this.backend.vault.read().unwrap().revoke_mcp(&id);
                                    if result.is_ok() {
                                        this.mcp_info = this.backend.get_mcp_info();
                                        this.show_toast("已撤销该客户端授权", false, cx);
                                    } else {
                                        this.show_toast("撤销失败，请重试", false, cx);
                                    }
                                }),
                            )),
                    );
                }
                let stdio_heading = if is_cloud {
                    if scoped {
                        "方式一：Stdio MCP（限定目录，需桌面端解锁并启用 API）"
                    } else if !self.config.cloud_writer.is_empty() {
                        "方式一：Stdio MCP（在线全功能，离线自动降级云端投递）"
                    } else {
                        "方式一：Stdio MCP（需桌面端解锁并启用 API，同步后自动支持离线降级）"
                    }
                } else if self.config.secure {
                    "方式一：Stdio MCP（需要打开桌面端和本地 API）"
                } else {
                    "方式一：Stdio MCP（无需打开桌面端）"
                };
                v_flex()
                    .w_full()
                    .min_w(px(0.))
                    .gap(px(12.))
                    .child(clients)
                    .child(
                        v_flex()
                            .w_full()
                            .min_w(px(0.))
                            .p(px(14.))
                            .gap(px(8.))
                            .rounded(px(10.))
                            .bg(t::violet_bg())
                            .border_1()
                            .border_color(t::violet())
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w(px(0.))
                                    .gap(px(12.))
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .gap(px(2.))
                                            .child(section_h3("MyNote AI Skill"))
                                            .child(section_hint(
                                                "一键安装到本机 Agent Skills 目录，让 Antigravity / Claude Code / Codex 自动读写笔记、待办与归档。",
                                            )),
                                    )
                                    .child(
                                        action_btn(
                                            "btn-install-skill",
                                            if self.mcp_info.skill_installed {
                                                "重新安装 Skill"
                                            } else {
                                                "一键安装 Skill"
                                            },
                                            true,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            match this.backend.install_ai_skill() {
                                                Ok(path) => {
                                                    this.refresh_vault_data(cx);
                                                    this.show_toast(
                                                        format!("AI Skill 已安装到 {}", path),
                                                        true,
                                                        cx,
                                                    );
                                                }
                                                Err(e) => {
                                                    this.show_toast(
                                                        format!("安装失败：{}", e),
                                                        false,
                                                        cx,
                                                    );
                                                }
                                            }
                                        })),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(11.))
                                    .text_color(t::fg2())
                                    .child(self.mcp_info.skill_target_path.clone()),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w(px(0.))
                            .gap(px(10.))
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .child(section_h3(stdio_heading)),
                            )
                            .child(action_btn("cp-mcp-stdio", "授权并复制配置", true).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.copy_client_config(true, cx);
                                }),
                            )),
                    )
                    .child(code_box(stdio_json))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w(px(0.))
                            .gap(px(10.))
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .child(section_h3("方式二：Streamable HTTP MCP（桌面端实时联动）")),
                            )
                            .child(action_btn("cp-mcp-http", "授权并复制配置", false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.copy_client_config(false, cx);
                                }),
                            )),
                    )
                    .child(code_box(http_json))
                    .when(is_cloud, |s| {
                        s.child(div().w_full().h(px(1.)).my(px(2.)).bg(t::line()))
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w(px(0.))
                                    .gap(px(10.))
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .gap(px(2.))
                                            .child(section_h3("方式三：仅离线云端投递 MCP（只写，无需打开桌面端）"))
                                            .child(section_hint(
                                                "仅暴露 create_note，适合远程服务器或无桌面环境。重置投递密钥后需重新复制。",
                                            )),
                                    )
                                    .when(!self.config.cloud_writer.is_empty(), |h| {
                                        h.child(
                                            action_btn("cp-mcp-cloud-only", "复制纯投递配置", false)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let rendered = this
                                                        .mcp_info
                                                        .cloud_only_config_json
                                                        .replace(
                                                            "<cloud-writer-key>",
                                                            &this.config.cloud_writer,
                                                        );
                                                    this.copy_str(
                                                        rendered,
                                                        "已复制纯云端投递 MCP 配置，请妥善保管",
                                                        cx,
                                                    );
                                                })),
                                        )
                                    }),
                            )
                            .when(self.config.cloud_writer.is_empty(), |s| {
                                s.child(section_hint("请先完成一次云端同步以获取投递凭据。"))
                            })
                            .child(code_box(cloud_only_json))
                    })
                    .into_any_element()
            }
        };

        let vp = window.viewport_size();
        let modal_w = (vp.width - px(32.)).min(px(820.)).max(px(320.));
        let modal_h = (vp.height - px(48.)).min(px(580.)).max(px(260.));

        v_flex()
            .when(native, |s| s.size_full())
            .when(!native, |s| {
                s.w(modal_w)
                    .h(modal_h)
                    .rounded(px(12.))
                    .border_1()
                    .border_color(t::line2())
            })
            .bg(t::bg2())
            .overflow_hidden()
            .child(
                h_flex()
                    .when(native, |s| {
                        super::titlebar::titlebar_drag_area(s).justify_end()
                    })
                    .when(!native, |s| s.justify_between())
                    .h(px(46.))
                    .w_full()
                    .flex_shrink_0()
                    .px(px(18.))
                    .items_center()
                    .bg(t::bg1())
                    .border_b_1()
                    .border_color(t::line())
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t::fg())
                                    .child("设置"),
                            )
                            .child(div().text_size(px(12.)).text_color(t::fg3()).child("›"))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(t::fg2())
                                    .child(tab_title),
                            ),
                    )
                    .when(!native, |s| {
                        s.child(
                            div()
                                .id("btn-set-close")
                                .w(px(28.))
                                .h(px(28.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .text_size(px(15.))
                                .text_color(t::fg3())
                                .hover(|s| s.bg(t::bg3()).text_color(t::fg()))
                                .active(|a| a.bg(t::bg4()))
                                .pressable()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_overlay(cx);
                                }))
                                .child("×"),
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .min_w(px(0.))
                    .w_full()
                    .child(
                        v_flex()
                            .relative()
                            .id("settings-nav")
                            .overflow_y_scrollbar()
                            .w(px(172.))
                            .h_full()
                            .flex_shrink_0()
                            .bg(t::bg1())
                            .border_r_1()
                            .border_color(t::line())
                            .p(px(10.))
                            .gap(px(3.))
                            .child(
                                div()
                                    .absolute()
                                    .left(px(10.))
                                    .right(px(10.))
                                    .h(px(32.))
                                    .pl(px(6.))
                                    .rounded(px(7.))
                                    .bg(t::list_selected())
                                    .flex()
                                    .items_center()
                                    .child(
                                        div().w(px(2.5)).h(px(14.)).rounded(px(2.)).bg(t::amber()),
                                    )
                                    .with_spring(
                                        "settings-tab-spring",
                                        SpringAnimation::new(super::helpers::selection_spring())
                                            .to(px(10.0 + tab_idx as f32 * 35.0))
                                            .with_epsilon(0.25),
                                        |el, y| el.top(y),
                                    ),
                            )
                            .children(
                                tabs.iter()
                                    .map(|&(target, id, label)| tab_btn(id, label, target, cx)),
                            ),
                    )
                    .child(
                        div()
                            .id("settings-scroll")
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .overflow_y_scrollbar()
                            .child(
                                v_flex()
                                    .w_full()
                                    .min_w(px(0.))
                                    .pl(px(22.))
                                    .pr(px(26.))
                                    .py(px(20.))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .w_full()
                                            .min_w(px(0.))
                                            .child(body)
                                            .with_animation(
                                                SharedString::from(format!(
                                                    "set-tab-{}",
                                                    self.settings_tab_seq
                                                )),
                                                Animation::new(Duration::from_millis(
                                                    crate::ui::motion::TAB,
                                                ))
                                                .with_easing(ease_out_cubic),
                                                |el, d| el.opacity(d).pt(px((1.0 - d) * 10.0)),
                                            ),
                                    ),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_scope_labels_follow_the_sidebar_without_changing_grants() {
        let names = FolderNames::new("收件箱");
        assert_eq!(
            client_scope_heading(names, Some("收件箱")),
            "新客户端授权范围 · 默认文件夹"
        );
        assert_eq!(
            client_scope_heading(names, None),
            "新客户端授权范围 · 当前笔记库的全部目录"
        );
        let mut client = McpClientInfo {
            id: "12345678abcdef".into(),
            transport: "Stdio".into(),
            scope: Some("收件箱/工作".into()),
            created: 0,
        };
        assert!(
            client_caption(names, &client).starts_with("Stdio · 12345678 · 默认文件夹/工作 · ")
        );
        assert_eq!(client.scope.as_deref(), Some("收件箱/工作"));
        assert!(client_caption(FolderNames::default(), &client).contains(" · 收件箱/工作 · "));
        client.scope = None;
        assert!(client_caption(names, &client).contains(" · 全库 · "));
    }

    #[test]
    fn storage_disappears_from_navigation_and_default_selection_in_cloud_mode() {
        let local = visible_tabs(true);
        let cloud = visible_tabs(false);
        for tabs in [local, cloud] {
            assert_eq!(tabs.last().unwrap().0, SettingsTab::Updates);
        }
        assert_eq!(local[0].0, SettingsTab::Shortcuts);
        assert_eq!(local[1].0, SettingsTab::Storage);
        assert_eq!(cloud.len() + 1, local.len());
        assert!(cloud.iter().all(|item| item.0 != SettingsTab::Storage));
        assert_eq!(
            visible_tab(SettingsTab::Storage, false),
            SettingsTab::Account
        );
        assert_eq!(
            visible_tab(SettingsTab::Storage, true),
            SettingsTab::Storage
        );
        for &(tab, _, _) in cloud {
            assert_eq!(visible_tab(tab, false), tab);
        }
    }
}
