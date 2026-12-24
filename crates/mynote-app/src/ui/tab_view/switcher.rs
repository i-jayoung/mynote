use super::*;
use gpui_component::scroll::Scrollbar;

const ROW: f32 = 36.;

impl MyNoteApp {
    fn reveal_tab_row(&self, index: usize, w: &Window) {
        let scroll = &self.tab_ui.menu_scroll;
        let top = self.tab_ui.scroll.bounds().bottom() + px(5.);
        let height = f32::from(w.viewport_size().height - top - px(60.)).clamp(ROW, ROW * 9.);
        let y = index as f32 * ROW;
        let max = (self.workspace.tabs.len() as f32 * ROW - height).max(0.);
        let offset = (-f32::from(scroll.offset().y))
            .clamp(y + ROW - height, y)
            .clamp(0., max);
        scroll.set_offset(gpui::point(px(0.), px(-offset)));
    }

    pub(super) fn toggle_tab_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.tab_ui.menu, Some((None, _))) {
            self.tab_ui.menu = None;
        } else {
            self.tab_ui.menu = Some((None, Default::default()));
            self.tab_ui.menu_cursor = None;
            self.reveal_tab_row(self.workspace.active, window);
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    pub(in crate::ui) fn tab_list_key(
        &mut self,
        ev: &KeyDownEvent,
        w: &mut Window,
        c: &mut Context<Self>,
    ) -> bool {
        if !matches!(self.tab_ui.menu, Some((None, _)))
            || self.overlay != ActiveOverlay::None
            || ev.keystroke.modifiers != gpui::Modifiers::default()
        {
            return false;
        }
        let len = self.workspace.tabs.len();
        if len == 0 {
            return false;
        }
        let current = self
            .tab_ui
            .menu_cursor
            .unwrap_or(self.workspace.active)
            .min(len - 1);
        let index = match ev.keystroke.key.as_str() {
            "up" => (current + len - 1) % len,
            "down" => (current + 1) % len,
            "enter" => {
                self.activate_tab(current, false, w, c);
                return true;
            }
            _ => return false,
        };
        self.tab_ui.menu_cursor = Some(index);
        self.reveal_tab_row(index, w);
        c.notify();
        true
    }

    pub(super) fn tab_list(&self, w: &Window, c: &mut Context<Self>) -> AnyElement {
        let count = self.workspace.tabs.len();
        let top = self.tab_ui.scroll.bounds().bottom() + px(5.);
        let height = px(ROW * count.clamp(1, 9) as f32)
            .min((w.viewport_size().height - top - px(60.)).max(px(ROW)));
        let scroll = &self.tab_ui.menu_scroll;
        let overflow = px(ROW * count as f32) > height;
        let first = ((-f32::from(scroll.offset().y) / ROW) as usize)
            .min(count.saturating_sub(9))
            .saturating_sub(2);
        let end = (first + 14).min(count);
        let spacer = |n: usize| div().flex_shrink_0().h(px(n as f32 * ROW));
        let split = self.split_visible();
        let rows = self
            .workspace
            .tabs
            .iter()
            .enumerate()
            .take(end)
            .skip(first)
            .map(|(i, tab)| {
                let note = tab
                    .id
                    .as_ref()
                    .and_then(|id| self.notes.iter().find(|n| &n.id == id));
                let active = i == self.workspace.active && !self.is_trash_view();
                let peer = tab.side.is_some() && split;
                let title = if active
                    && tab.id.is_none()
                    && self.todos.detail.is_some()
                    && self.view == "tasks"
                {
                    "待办详情".to_owned()
                } else {
                    label(note)
                };
                let hint = note
                    .map(|n| {
                        format!(
                            "{}{} · {}",
                            if n.archived_at.is_some() {
                                "已归档 · "
                            } else {
                                ""
                            },
                            title,
                            self.folder_names.label(&n.folder)
                        )
                    })
                    .unwrap_or_else(|| title.clone());
                let icon = if tab.pinned {
                    Symbol::Pin
                } else if note.is_some_and(|n| n.encrypted) {
                    Symbol::Lock
                } else if note.is_some_and(|n| n.archived_at.is_some()) {
                    Symbol::Archive
                } else if active
                    && tab.id.is_none()
                    && self.todos.detail.is_some()
                    && self.view == "tasks"
                {
                    Symbol::SquareCheck
                } else if tab.id.is_none() {
                    Symbol::Plus
                } else {
                    Symbol::FileText
                };
                h_flex()
                    .id(("switch-tab", tab.key.0))
                    .items_center()
                    .h(px(ROW))
                    .flex_shrink_0()
                    .gap(px(8.))
                    .px(px(9.))
                    .rounded(px(6.))
                    .text_color(t::fg())
                    .pressable()
                    .when(active, |d| d.bg(t::amber_bg()).text_color(t::amber()))
                    .when(peer, |d| d.bg(t::teal_bg()).text_color(t::teal()))
                    .when(self.tab_ui.menu_cursor == Some(i), |d| {
                        d.border_1().border_color(t::amber())
                    })
                    .hover(|d| d.bg(t::bg4()))
                    .tooltip(move |_, cx| cx.new(|_| TabBadge(i, hint.clone())).into())
                    .on_click(c.listener(move |a, _, w, c| a.activate_tab(i, false, w, c)))
                    .child(Icon::new(icon).xsmall())
                    .child(div().flex_1().min_w(px(0.)).truncate().child(title))
                    .when(active || peer, |d| {
                        d.child(
                            Icon::new(if peer {
                                Symbol::Columns2
                            } else {
                                Symbol::Check
                            })
                            .xsmall(),
                        )
                    })
                    .when(!tab.pinned, |d| {
                        d.child(
                            div()
                                .id(("close-listed-tab", tab.key.0))
                                .size(px(22.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.))
                                .text_color(t::fg3())
                                .hover(|d| d.bg(t::bg1()).text_color(t::fg()))
                                .on_mouse_down(MouseButton::Left, |_, _, c| c.stop_propagation())
                                .on_click(c.listener(move |a, _, w, c| {
                                    c.stop_propagation();
                                    a.edit_tabs(w, c, "已关闭标签页", |ws| ws.close(i));
                                    if !a.saving && !a.workspace.tabs.is_empty() {
                                        a.tab_ui.menu = Some((None, Default::default()));
                                        a.tab_ui.menu_cursor = None;
                                    }
                                }))
                                .child(Icon::new(Symbol::X).xsmall()),
                        )
                    })
            })
            .collect::<Vec<_>>();
        let menu = v_flex()
            .id("all-tabs-list")
            .absolute()
            .right(px(6.))
            .top(top)
            .w(px(292.).min(w.viewport_size().width - px(12.)))
            .occlude()
            .p(px(6.))
            .border_1()
            .border_color(t::line2())
            .rounded(px(10.))
            .bg(t::bg2())
            .shadow_lg()
            .text_size(px(12.5))
            .text_color(t::fg2())
            .on_any_mouse_down(|_, _, c| c.stop_propagation())
            .child(
                h_flex()
                    .h(px(32.))
                    .px(px(9.))
                    .items_center()
                    .justify_between()
                    .child(format!("已打开的标签页 · {count}"))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(t::fg3())
                            .child("↑ ↓ 选择   ↵ 打开"),
                    ),
            )
            .child(
                div()
                    .relative()
                    .h(height)
                    .w_full()
                    .child(
                        v_flex()
                            .id("all-tabs-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(scroll)
                            .when(overflow, |d| d.pr(px(super::super::SCROLL_GUTTER)))
                            .when(count == 0, |d| {
                                d.child(div().px(px(9.)).py(px(7.)).child("暂无打开的标签页"))
                            })
                            .child(spacer(first))
                            .children(rows)
                            .child(spacer(count - end)),
                    )
                    .when(overflow, |d| d.child(Scrollbar::vertical(scroll))),
            );
        let panel = if c.reduce_motion() {
            menu.into_any_element()
        } else {
            menu.with_animation(
                "open-tab-list",
                Animation::new(Duration::from_millis(crate::ui::motion::MENU))
                    .with_easing(ease_out_cubic),
                |d, p| d.opacity(p).mt(px(-4. * (1. - p))),
            )
            .into_any_element()
        };
        deferred(
            div()
                .id("all-tabs-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_any_mouse_down(c.listener(|a, _, _, c| {
                    a.tab_ui.menu = None;
                    c.stop_propagation();
                    c.notify();
                }))
                .child(panel),
        )
        .into_any_element()
    }
}
