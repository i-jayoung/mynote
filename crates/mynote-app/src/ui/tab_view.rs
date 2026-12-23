use super::helpers::Pressable as _;
use super::helpers::{action_btn, fmt_rel_time};
use super::*;
use gpui::{AnyElement, MouseButton, SpringAnimation, SpringConfig, StatefulInteractiveElement};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, Sizable as _};
use gpui_kit_assets::IconName as Symbol;
use std::time::Instant;

#[derive(Clone)]
pub(super) struct TabBadge(pub usize, pub String);

impl Render for TabBadge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(6.))
            .bg(t::bg3())
            .text_color(t::fg())
            .text_size(px(12.))
            .max_w(px(340.))
            .child(self.1.clone())
    }
}

#[derive(Default)]
pub(super) struct Rail {
    pub width: f32,
    slots: usize,
    target: f32,
    from: f32,
    started: Option<Instant>,
    visible: HashMap<usize, (usize, String)>,
    exiting: Vec<(usize, String, Instant)>,
}

impl Rail {
    pub(super) fn contains(&self, index: usize) -> bool {
        let first = (self.target / self.width.max(1.)).floor() as usize;
        index >= first && index < first + self.slots
    }

    fn wheel(&mut self, delta: f32, now: Instant, count: usize) {
        if self.slots == 0 {
            return;
        }
        self.from = self.sample(now);
        let max = (count.saturating_sub(self.slots) as f32 * self.width).round();
        self.target = (self.target - delta).clamp(0., max);
        self.started = Some(now);
    }

    fn sample(&mut self, now: Instant) -> f32 {
        let Some(start) = self.started else {
            return self.target;
        };
        let p = (now.duration_since(start).as_secs_f32() / 0.125).min(1.);
        if p >= 1. {
            self.started = None;
        }
        self.from + (self.target - self.from) * ease_out_cubic(p)
    }

    // Distribute rounding at slot boundaries, so the last tab cannot leave
    // a sliver of the preceding tab on the left after automatic scrolling.
    fn layout(
        &mut self,
        viewport: f32,
        count: usize,
        active: usize,
        reveal: bool,
        now: Instant,
        reduce: bool,
    ) -> f32 {
        let slots = ((viewport / 155.).round() as usize).max(1);
        let width = viewport / slots as f32;
        let resized = self.slots != slots || (self.width - width).abs() > 0.01;
        let first = (self.target / self.width.max(1.)).round() as usize;
        self.slots = slots;
        self.width = width;
        let last = count.saturating_sub(slots);
        if reveal || resized {
            let first = first
                .min(active)
                .max((active + 1).saturating_sub(slots))
                .min(last);
            self.target = (first as f32 * width).round();
            self.started = None;
        }
        let max = (last as f32 * width).round();
        self.target = self.target.min(max);
        if reduce {
            self.started = None;
        }
        self.sample(now).clamp(0., max).round()
    }
}

fn label(note: Option<&NoteSummary>) -> String {
    match note {
        Some(note) if note.title.is_empty() => "无标题".into(),
        Some(note) => note.title.clone(),
        None => "新标签页".into(),
    }
}

impl MyNoteApp {
    pub(super) fn render_tabs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = self.workspace.tabs.len();
        let now = cx.background_executor().now();
        let panels = self.widths().iter().sum::<f32>() + 4.;
        let viewport = (f32::from(window.viewport_size().width) - panels - 64.)
            .max(1.)
            .floor();
        let reveal = std::mem::take(&mut self.tab_ui.reveal);
        let rail = &mut self.tab_ui.rail;
        let offset = rail.layout(
            viewport,
            count,
            self.workspace.active,
            reveal,
            now,
            cx.reduce_motion(),
        );
        self.tab_ui
            .scroll
            .set_offset(gpui::point(px(-offset), px(0.)));
        let width = rail.width;
        let first = ((offset / width).floor() as usize)
            .saturating_sub(2)
            .min(count);
        let end = (first + rail.slots + 5).min(count);
        let edge = |index: usize| (index as f32 * width).round();
        let before = edge(first);
        let after = edge(count) - edge(end);
        for (key, (slot, title)) in std::mem::take(&mut rail.visible) {
            if !self.workspace.tabs.iter().any(|tab| tab.key.0 == key) {
                rail.exiting.push((slot, title, now));
            }
        }
        rail.exiting.retain(|(_, _, start)| {
            !cx.reduce_motion() && now.duration_since(*start).as_millis() < 112
        });
        if rail.started.is_some() || !rail.exiting.is_empty() {
            window.request_animation_frame();
        }
        let mut visible = HashMap::new();
        let spacer = |size: f32| div().flex_shrink_0().w(px(size));
        let tabs = self
            .workspace
            .tabs
            .iter()
            .enumerate()
            .take(end)
            .skip(first)
            .map(|(index, tab)| {
                let note = tab
                    .id
                    .as_ref()
                    .and_then(|id| self.notes.iter().find(|note| &note.id == id));
                let active = index == self.workspace.active && !self.is_trash_view();
                let key = tab.key.0;
                let cell_width = edge(index + 1) - edge(index);
                let title = label(note);
                visible.insert(key, (index, title.clone()));
                let hint = note
                    .map(|note| {
                        format!(
                            "{} · {}{}",
                            title,
                            if note.folder.is_empty() {
                                "根目录"
                            } else {
                                &note.folder
                            },
                            if tab.temporary {
                                " · 临时预览"
                            } else {
                                ""
                            }
                        )
                    })
                    .unwrap_or_else(|| title.clone());
                let row = h_flex()
                    .id(("workspace-tab", key))
                    .h_full()
                    .w(px(cell_width))
                    .flex_shrink_0()
                    .px(px(9.))
                    .gap(px(6.))
                    .items_center()
                    .pressable()
                    .border_b_2()
                    .hover(|hover| hover.bg(t::fg().opacity(0.05)))
                    .tooltip(move |_, cx| cx.new(|_| TabBadge(index, hint.clone())).into())
                    .tooltip_show_delay(Duration::from_secs(3))
                    .on_drag(TabBadge(key, title.clone()), |data, _, _, cx| {
                        cx.new(|_| data.clone())
                    })
                    .drag_over::<TabBadge>(|style, _, _, _| style.border_color(t::teal()))
                    .on_drop(cx.listener(move |this, data: &TabBadge, _, cx| {
                        if let Some(from) = this
                            .workspace
                            .tabs
                            .iter()
                            .position(|tab| tab.key.0 == data.0)
                        {
                            this.workspace.move_to(from, index);
                        }
                        this.tab_ui.reveal = true;
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.tab_change(window, cx, |space| space.close(index));
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                            this.tab_ui.menu = Some((Some(index), event.position));
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .on_click(
                        cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                            if cfg!(target_os = "macos") && event.modifiers().control {
                                this.tab_ui.menu = Some((Some(index), event.position()));
                                cx.notify();
                            } else {
                                this.activate_tab(index, event.click_count() >= 2, window, cx);
                            }
                        }),
                    )
                    .when(tab.pinned, |row| {
                        row.child(Icon::new(Symbol::Pin).xsmall().text_color(t::amber()))
                    })
                    .when(note.is_some_and(|note| note.encrypted), |row| {
                        row.child(Icon::new(Symbol::Lock).xsmall())
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.5))
                            .child(title)
                            .with_animation(
                                SharedString::from(format!(
                                    "tab-title-{key}-{:?}-{}",
                                    tab.id, tab.temporary
                                )),
                                Animation::new(Duration::from_millis(125))
                                    .with_easing(ease_out_cubic),
                                |text, p| text.opacity(0.65 + p * 0.35),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .size(px(18.))
                            .flex_shrink_0()
                            .when(!tab.pinned, |slot| {
                                slot.child(
                                    div()
                                        .id(("close-tab", key))
                                        .size_full()
                                        .rounded(px(4.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .pressable()
                                        .hover(|hover| hover.bg(t::bg4()).text_color(t::fg()))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.tab_change(window, cx, |space| space.close(index));
                                        }))
                                        .child(Icon::new(Symbol::X).size(px(13.))),
                                )
                            })
                            .when(active && self.saving, |slot| {
                                slot.child(
                                    div()
                                        .absolute()
                                        .right(px(-2.))
                                        .top(px(-2.))
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(if self.save_failed {
                                            t::red()
                                        } else {
                                            t::amber()
                                        })
                                        .with_animation(
                                            "save-dot",
                                            Animation::new(Duration::from_millis(100)),
                                            |dot, p| dot.opacity(p),
                                        ),
                                )
                            }),
                    )
                    .text_color(if active { t::fg() } else { t::fg2() })
                    .border_color(gpui::transparent_black());
                // Move only the painted contents, never the layout slot.
                div()
                    .flex_shrink_0()
                    .w(px(cell_width))
                    .h_full()
                    .child(
                        div().relative().size_full().child(row).with_spring(
                            ("tab-slot", key),
                            SpringAnimation::new(SpringConfig::new(960., 60., 1.))
                                .to(px(index as f32))
                                .with_epsilon(0.002),
                            move |item, position| {
                                item.left(
                                    px(((f32::from(position) - index as f32) * width).round()),
                                )
                            },
                        ),
                    )
                    .with_animation(
                        ("tab-arrival", key),
                        Animation::new(Duration::from_millis(135)).with_easing(ease_out_cubic),
                        |slot, p| slot.opacity(0.55 + p * 0.45),
                    )
            })
            .collect::<Vec<_>>();
        self.tab_ui.rail.visible = visible;
        let leaving = self
            .tab_ui
            .rail
            .exiting
            .iter()
            .map(|(index, title, start)| {
                let p = ease_out_cubic((now.duration_since(*start).as_secs_f32() / 0.112).min(1.));
                div()
                    .absolute()
                    .left(px(edge(*index)))
                    .top(px(-4. * p))
                    .h_full()
                    .w(px(width))
                    .bg(t::bg3())
                    .flex()
                    .items_center()
                    .px(px(9.))
                    .text_size(px(12.5))
                    .text_color(t::fg2())
                    .opacity(1. - p)
                    .child(
                        div()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(title.clone()),
                    )
            })
            .collect::<Vec<_>>();
        h_flex()
            .w_full()
            .h(px(36.))
            .flex_shrink_0()
            .bg(t::bg1())
            .border_b_1()
            .border_color(t::line())
            .items_center()
            .child(
                h_flex()
                    .id("workspace-tabs")
                    .min_w(px(0.))
                    .flex_1()
                    .h_full()
                    .relative()
                    .overflow_hidden()
                    .track_scroll(&self.tab_ui.scroll)
                    .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
                        let rail = &mut this.tab_ui.rail;
                        let delta = event.delta.pixel_delta(px(rail.width / 3.));
                        let dx = f32::from(delta.x);
                        let dy = f32::from(delta.y);
                        let mut amount = if dx.abs() > dy.abs() { dx } else { dy };
                        if !event.delta.precise() && amount != 0. {
                            amount = amount.signum() * rail.width;
                        }
                        if amount != 0. {
                            rail.wheel(
                                amount,
                                cx.background_executor().now(),
                                this.workspace.tabs.len(),
                            );
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .when(
                        !self.is_trash_view() && self.workspace.active < count,
                        |strip| {
                            let active = self.workspace.active;
                            let last = edge(count - 1);
                            strip.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .h_full()
                                    .w(px(edge(active + 1) - edge(active)))
                                    .bg(t::bg3())
                                    .border_b_2()
                                    .border_color(t::amber())
                                    .with_spring(
                                        "tab-selection",
                                        SpringAnimation::new(super::helpers::selection_spring())
                                            .to(px(edge(active)))
                                            .with_epsilon(0.25),
                                        move |el, x| el.left(px(f32::from(x).clamp(0., last))),
                                    ),
                            )
                        },
                    )
                    .when(before > 0., |strip| strip.child(spacer(before)))
                    .children(tabs)
                    .when(after > 0., |strip| strip.child(spacer(after)))
                    .children(leaving),
            )
            .children([false, true].into_iter().map(|list| {
                div()
                    .id(if list { "all-tabs" } else { "new-tab" })
                    .flex_shrink_0()
                    .size(px(28.))
                    .mx(px(2.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(t::fg2())
                    .pressable()
                    .hover(|hover| hover.bg(t::bg3()))
                    .on_click(
                        cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                            if list {
                                this.tab_ui.menu = Some((None, event.position()));
                                cx.notify();
                            } else {
                                this.go_home(window, cx);
                            }
                        }),
                    )
                    .child(
                        Icon::new(if list {
                            Symbol::ChevronDown
                        } else {
                            Symbol::Plus
                        })
                        .xsmall(),
                    )
            }))
    }

    pub(super) fn tab_popup(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (target, point) = self.tab_ui.menu?;
        let mut rows = Vec::new();
        let mut width = 112_f32;
        let mut entry = |index: usize, text: String| {
            width = width.max(super::context_menu::label_width(window, &text) + 34.);
            div()
                .id(("tab-menu-item", index))
                .h(px(30.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .px(px(9.))
                .rounded(px(4.))
                .pressable()
                .hover(|hover| hover.bg(t::bg4()))
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(text),
                )
        };
        if let Some(index) = target {
            let tab = self.workspace.tabs.get(index)?;
            let key = tab.key.0;
            let pinned = tab.pinned;
            for (action, text) in [
                if tab.pinned {
                    "取消固定标签"
                } else {
                    "固定标签"
                },
                "保留标签页",
                "复制笔记标题",
                "复制笔记路径",
                "在文件夹中定位",
                "关闭当前标签页",
                "关闭其他标签页",
                "关闭右侧标签页",
                "关闭所有未固定标签页",
                "重新打开关闭的标签页",
            ]
            .into_iter()
            .enumerate()
            {
                if (action < 5 && tab.id.is_none())
                    || (action == 3 && !show_local_storage(&self.config))
                    || (action == 1 && !tab.temporary)
                    || (action == 5 && tab.pinned)
                    || (action == 9 && self.workspace.closed.is_empty())
                {
                    continue;
                }
                rows.push(entry(action, text.into()).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.tab_ui.menu = None;
                        let Some(index) =
                            this.workspace.tabs.iter().position(|tab| tab.key.0 == key)
                        else {
                            cx.notify();
                            return;
                        };
                        if (2..=4).contains(&action) {
                            if let Some(note) = this
                                .workspace
                                .tabs
                                .get(index)
                                .and_then(|tab| tab.id.as_ref())
                                .and_then(|id| this.notes.iter().find(|note| &note.id == id))
                            {
                                if action == 4 {
                                    let folder = note.folder.clone();
                                    this.activate_tab(index, false, window, cx);
                                    if !this.saving {
                                        this.tab_ui.today_selection = None;
                                        this.view = if folder.is_empty() {
                                            "all".into()
                                        } else {
                                            format!("f:{folder}")
                                        };
                                        this.search_input.update(cx, |input, cx| {
                                            input.set_value("", window, cx)
                                        });
                                    }
                                } else if action == 2 {
                                    this.copy_str(note.title.clone(), "已复制笔记标题", cx);
                                } else if show_local_storage(&this.config) {
                                    this.copy_str(note.file_path.clone(), "已复制笔记路径", cx);
                                }
                            }
                            cx.notify();
                            return;
                        }
                        if action == 0 && this.workspace.active == index {
                            this.tab_ui.reveal = true;
                        }
                        let before = this.workspace.tabs.len();
                        this.tab_change(window, cx, |space| match action {
                            0 => space.pin(index),
                            1 => {
                                if let Some(tab) = space.tabs.get_mut(index) {
                                    tab.temporary = false;
                                }
                            }
                            5 => space.close(index),
                            6..=8 => {
                                for other in (0..space.tabs.len()).rev() {
                                    if action == 8
                                        || (action == 6 && other != index)
                                        || (action == 7 && other > index)
                                    {
                                        space.close(other);
                                    }
                                }
                            }
                            9 => space.reopen(),
                            _ => (),
                        });
                        if this.saving {
                            return;
                        }
                        match action {
                            0 => this.show_toast(
                                if pinned {
                                    "已取消固定标签页"
                                } else {
                                    "已固定标签页"
                                },
                                false,
                                cx,
                            ),
                            1 => this.show_toast("已保留标签页", false, cx),
                            6..=8 => {
                                let n = before.saturating_sub(this.workspace.tabs.len());
                                if n > 0 {
                                    this.show_toast(format!("已关闭 {n} 个标签页"), false, cx);
                                }
                            }
                            9 if this.workspace.tabs.len() > before => {
                                this.show_toast("已重新打开标签页", false, cx)
                            }
                            _ => (),
                        }
                    },
                )));
            }
        } else {
            for (index, tab) in self.workspace.tabs.iter().enumerate() {
                let title = label(
                    tab.id
                        .as_ref()
                        .and_then(|id| self.notes.iter().find(|note| &note.id == id)),
                );
                rows.push(
                    entry(index, title)
                        .when(self.workspace.active == index, |row| {
                            row.text_color(t::amber())
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.activate_tab(index, false, window, cx)
                        })),
                );
            }
            rows.push(
                entry(self.workspace.tabs.len(), "新标签页".into())
                    .on_click(cx.listener(|this, _, window, cx| this.go_home(window, cx))),
            );
        }
        let bounds = window.viewport_size();
        let natural = px(rows.len() as f32 * 30. + 12.);
        let height = natural.min(bounds.height - px(60.));
        let gutter = if height < natural {
            super::SCROLL_GUTTER
        } else {
            0.
        };
        let width = px(width.min(302.) + gutter).min(bounds.width - px(16.));
        Some(
            deferred(
                div()
                    .id("tab-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                        this.tab_ui.menu = None;
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(
                        v_flex()
                            .id("tabs-menu")
                            .absolute()
                            .w(width)
                            .shadow_lg()
                            .h(height)
                            .left(point.x.min(bounds.width - width - px(8.)).max(px(0.)))
                            .top(point.y.min(bounds.height - height - px(6.)))
                            .occlude()
                            .p(px(5.))
                            .bg(t::bg2())
                            .rounded(px(8.))
                            .border_1()
                            .border_color(t::line2())
                            .text_size(px(12.5))
                            .text_color(t::fg())
                            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                            .child(
                                v_flex()
                                    .id("tabs-menu-scroll")
                                    .size_full()
                                    .pr(px(gutter))
                                    .children(rows)
                                    .overflow_y_scrollbar(),
                            )
                            .with_animation(
                                "tabs-menu-entry",
                                Animation::new(Duration::from_millis(135))
                                    .with_easing(ease_out_cubic),
                                |menu, p| menu.opacity(p).mt(px(4. * (1. - p))),
                            ),
                    ),
            )
            .into_any_element(),
        )
    }

    pub(super) fn today(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_day(mynote_core::clock::local_now().date(), None, window, cx);
    }

    pub(super) fn append_today(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.capture_input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let now = mynote_core::clock::local_now();
        let entry = format!("{} · {}", now.strftime("%H:%M"), text);
        self.open_day(now.date(), Some(&entry), window, cx);
    }

    fn open_day(
        &mut self,
        day: jiff::civil::Date,
        append: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_save_sync(cx);
        if self.saving || !self.flush_desktop_cards(cx) {
            return;
        }
        let result = self.backend.vault.write().unwrap().daily_note(day, append);
        let Ok((note, written, cursor)) = result else {
            self.show_toast(
                "无法打开或追加每日笔记，请检查加密状态和写入权限",
                false,
                cx,
            );
            return;
        };
        if append.is_some() {
            self.close_overlay(cx);
        }
        self.tab_ui.calendar = None;
        if self.is_trash_view() {
            self.view = "all".into();
        }
        if written {
            self.guard.local_change(&self.config, true);
            self.refresh_vault_data(cx);
            desktop_card::DesktopCardManager::sync_note(&note.id, cx);
        }
        // Make a newly created day visible immediately, even during the startup scan.
        if written || (self.catalog_job.is_some() && self.search.cached(&note.id).is_none()) {
            self.update_catalog_note(&note);
        }
        let daily_id = note.id.clone();
        self.select_note(Some(note.id), window, cx);
        self.workspace.promote();
        if self.active_note.as_ref().map(|n| n.id.as_str()) == Some(daily_id.as_str()) {
            self.ensure_note_visible_in_list(&daily_id, window, cx);
            if day == mynote_core::clock::local_now().date() {
                self.tab_ui.today_selection = Some((day, daily_id));
                cx.notify();
            }
        }
        if let Some(offset) = cursor.filter(|offset| note.body.is_char_boundary(*offset)) {
            if self.mode == EditorMode::Preview {
                self.set_editor_mode(EditorMode::Edit, window, cx);
            }
            self.body_input.update(cx, |input, cx| {
                input.set_selected_range(offset..offset, cx);
                input.focus(window, cx);
            });
        }
        if append.is_some() {
            self.show_toast("已追加到今日笔记", false, cx);
        }
    }

    fn calendar(&self, month: jiff::civil::Date, cx: &mut Context<Self>) -> AnyElement {
        let first = month.first_of_month();
        let start = first.weekday().to_monday_zero_offset();
        let today = mynote_core::clock::local_now().date();
        let folder = first.strftime("每日笔记/%Y/%m").to_string();
        let dates = self
            .notes
            .iter()
            .filter(|note| note.folder == folder)
            .map(|note| note.title.as_str())
            .collect::<std::collections::HashSet<_>>();
        let mut panel = v_flex()
            .gap(px(4.))
            .p(px(10.))
            .rounded(px(8.))
            .bg(t::bg1())
            .text_size(px(12.))
            .text_color(t::fg2())
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        action_btn("previous-month", "上月", false).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.tab_ui.calendar =
                                    first.checked_sub(jiff::Span::new().months(1)).ok();
                                cx.notify();
                            },
                        )),
                    )
                    .child(first.strftime("%Y 年 %m 月").to_string())
                    .child(
                        action_btn("next-month", "下月", false).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.tab_ui.calendar =
                                    first.checked_add(jiff::Span::new().months(1)).ok();
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                h_flex().children(
                    ["一", "二", "三", "四", "五", "六", "日"]
                        .into_iter()
                        .map(|name| div().flex_1().text_center().child(name)),
                ),
            );
        for week in 0..6 {
            let mut row = h_flex().gap(px(4.));
            for column in 0..7 {
                let index = week * 7 + column;
                let cell = div().flex_1().py(px(4.)).rounded(px(5.)).text_center();
                if let Ok(day) = first.with().day(index + 1 - start).build() {
                    row = row.child(
                        cell.id(("day", index as usize))
                            .pressable()
                            .when(day == today, |item| item.bg(t::amber_bg()))
                            .when(dates.contains(day.to_string().as_str()), |item| {
                                item.text_color(t::amber())
                            })
                            .hover(|item| item.bg(t::bg3()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_day(day, None, window, cx)
                            }))
                            .child(day.day().to_string()),
                    );
                } else {
                    row = row.child(cell);
                }
            }
            panel = panel.child(row);
        }
        panel.into_any_element()
    }

    pub(super) fn render_home(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut content = v_flex()
            .w_full()
            .max_w(px(540.))
            .gap(px(14.))
            .px(px(20.))
            .py(px(44.))
            .child(
                div()
                    .text_size(px(23.))
                    .text_color(t::fg())
                    .child("今天想记录些什么？"),
            )
            .child(
                action_btn("home-find", "搜索或打开笔记", false)
                    .on_click(cx.listener(|this, _, window, cx| this.open_palette(window, cx))),
            )
            .child(
                h_flex()
                    .gap(px(7.))
                    .flex_wrap()
                    .child(
                        action_btn("home-new", "新建笔记", true).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.create_new_note(None, None, None, window, cx)
                            },
                        )),
                    )
                    .child(
                        action_btn("home-today", "今日笔记", false)
                            .on_click(cx.listener(|this, _, window, cx| this.today(window, cx))),
                    )
                    .child(
                        action_btn("home-templates", "从模板创建", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.tab_ui.templates = !this.tab_ui.templates;
                                cx.notify();
                            },
                        )),
                    )
                    .child(action_btn("calendar", "日历", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.tab_ui.calendar = if this.tab_ui.calendar.is_some() {
                                None
                            } else {
                                Some(mynote_core::clock::local_now().date())
                            };
                            cx.notify();
                        },
                    )))
                    .child(action_btn("home-capture", "快速记录", false).on_click(
                        cx.listener(|this, _, window, cx| this.open_quick_capture(window, cx)),
                    )),
            );
        if let Some(month) = self.tab_ui.calendar {
            content = content.child(div().child(self.calendar(month, cx)).with_animation(
                SharedString::from(format!("calendar-{month}")),
                Animation::new(Duration::from_millis(145)).with_easing(ease_out_cubic),
                |item, p| item.opacity(0.35 + p * 0.65),
            ));
        }
        if self.tab_ui.templates {
            for (index, note) in self
                .notes
                .iter()
                .filter(|note| !note.encrypted && note.folder == "模板")
                .enumerate()
            {
                let id = note.id.clone();
                content = content.child(
                    div()
                        .id(("user-template", index))
                        .pressable()
                        .p(px(6.))
                        .text_color(t::amber())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_template(&id, window, cx)
                        }))
                        .child(note.title.clone()),
                );
            }
            for (index, (title, headings)) in [
                ("会议纪要", "参会人员|讨论事项|会议结论|行动项"),
                ("项目规划", "目标|里程碑|风险|下一步"),
                ("读书笔记", "书目信息|摘录|思考"),
                ("技术文档", "背景|设计|验证"),
                ("周报总结", "本周完成|问题|下周计划"),
                ("问题排查", "现象|复现步骤|原因|修复与验证"),
            ]
            .into_iter()
            .enumerate()
            {
                content = content.child(action_btn(("template", index), title, false).on_click(
                    cx.listener(move |this, _, window, cx| {
                        let body = headings
                            .split('|')
                            .map(|heading| format!("## {heading}\n\n"))
                            .collect::<String>();
                        this.tab_ui.templates = false;
                        this.create_new_note(Some(title.into()), Some(body), None, window, cx);
                    }),
                ));
            }
        }
        content = content.child(
            div()
                .mt(px(10.))
                .text_size(px(12.))
                .text_color(t::fg3())
                .child("最近访问"),
        );
        for (index, visit) in self.workspace.recent.iter().take(8).enumerate() {
            let Some(note) = self.notes.iter().find(|note| note.id == visit.id) else {
                continue;
            };
            let id = note.id.clone();
            content = content.child(
                h_flex()
                    .id(("home-visit", index))
                    .items_center()
                    .justify_between()
                    .rounded(px(6.))
                    .px(px(8.))
                    .py(px(6.))
                    .gap(px(8.))
                    .text_size(px(13.))
                    .text_color(t::fg2())
                    .pressable()
                    .hover(|hover| hover.bg(t::bg3()).text_color(t::fg()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_from_list(id.clone(), true, window, cx);
                        if this.active_note.as_ref().map(|n| n.id.as_str()) == Some(id.as_str()) {
                            this.ensure_note_visible_in_list(&id, window, cx);
                        }
                    }))
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(label(Some(note))),
                    )
                    .child(
                        div()
                            .text_color(t::fg3())
                            .text_size(px(11.))
                            .child(fmt_rel_time(visit.time)),
                    ),
            );
        }
        content = content.child(
            action_btn("home-recent", "查看全部最近访问", false)
                .on_click(cx.listener(|this, _, window, cx| this.open_recent(window, cx))),
        );
        v_flex()
            .id("tab-home")
            .flex_1()
            .items_center()
            .bg(t::bg2())
            .min_h(px(0.))
            .child(content.flex_shrink_0())
            .overflow_y_scrollbar()
            .with_animation(
                (
                    "home-entry",
                    self.workspace
                        .tabs
                        .get(self.workspace.active)
                        .map_or(0, |tab| tab.key.0),
                ),
                Animation::new(Duration::from_millis(150)).with_easing(ease_out_cubic),
                |item, p| item.opacity(0.4 + 0.6 * p),
            )
    }
}
