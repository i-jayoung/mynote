//! Custom 38px titlebar with symmetric 3-column layout and native macOS/Windows adaptation:
//! - Left (`flex_1`): macOS traffic-light clearance (collapsing in fullscreen) + Logo + App Name + optional local path + drag spacer
//! - Center (fixed): Command Palette search trigger, strictly centered in the window
//! - Right: drag spacer + reminders at the trailing edge, followed by window controls off macOS.

use super::MyNoteApp;
use super::helpers::Pressable as _;
use super::helpers::kbd_chip;
use super::state::ActiveOverlay;
use crate::theme as t;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Pixels, StatefulInteractiveElement,
    Styled, Window, WindowControlArea, div, img, px,
};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};

// macOS ignores GPUI's window-control hitboxes. Keep native dragging and
// zoom confined to empty titlebar space, away from the search and bell buttons.
pub(super) fn titlebar_drag_area(area: gpui::Div) -> gpui::Div {
    if cfg!(target_os = "macos") {
        area.on_mouse_down(gpui::MouseButton::Left, |event, window, cx| {
            if window.is_fullscreen() {
                return;
            }
            cx.stop_propagation();
            match event.click_count {
                1 => window.start_window_move(),
                2 => window.zoom_window(),
                _ => {}
            }
        })
    } else {
        area.window_control_area(WindowControlArea::Drag)
    }
}

fn titlebar_left_padding(window: &Window) -> Pixels {
    titlebar_padding(cfg!(target_os = "macos"), window)
}

fn titlebar_padding(mac: bool, window: &Window) -> Pixels {
    if mac {
        if window.is_fullscreen() {
            px(14.)
        } else {
            px(80.)
        }
    } else {
        px(14.)
    }
}

impl MyNoteApp {
    /// Minimal 38px draggable titlebar used on lock, switching, and restore screens so
    /// macOS traffic lights sit cleanly inside a header and the window remains draggable.
    pub(super) fn render_minimal_titlebar(
        &self,
        window: &Window,
        allow_close: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_max = window.is_maximized();
        let left_pad = titlebar_left_padding(window);

        h_flex()
            .h(px(38.))
            .w_full()
            .flex_shrink_0()
            .bg(t::bg0())
            .border_b_1()
            .border_color(t::line())
            .items_center()
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .pl(left_pad)
                    .items_center()
                    .gap(px(8.))
                    .when(!cfg!(target_os = "macos"), |row| {
                        row.child(img("mynote-logo.png").size(px(20.)).flex_shrink_0())
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(13.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t::fg())
                                    .child("MyNote"),
                            )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(12.))
                            .h_full()
                            .map(titlebar_drag_area),
                    ),
            )
            .when(!cfg!(target_os = "macos"), |row| {
                row.child(self.render_windows_controls(is_max, false, allow_close, true, cx))
            })
    }

    fn render_windows_controls(
        &self,
        is_max: bool,
        has_popup: bool,
        allow_close: bool,
        direct_quit: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .h_full()
            .flex_shrink_0()
            .items_center()
            .child(
                div()
                    .id("win-min")
                    .w(px(44.))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(t::fg3())
                    .hover(|s| s.bg(t::bg3()).text_color(t::fg()))
                    .when(!has_popup, |s| {
                        s.window_control_area(WindowControlArea::Min)
                    })
                    .child(Icon::new(IconName::WindowMinimize).xsmall()),
            )
            .child(
                div()
                    .id("win-max")
                    .w(px(44.))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(t::fg3())
                    .hover(|s| s.bg(t::bg3()).text_color(t::fg()))
                    .when(!has_popup, |s| {
                        s.window_control_area(WindowControlArea::Max)
                    })
                    .child(
                        Icon::new(if is_max {
                            IconName::WindowRestore
                        } else {
                            IconName::WindowMaximize
                        })
                        .xsmall(),
                    ),
            )
            .when(allow_close, |controls| {
                controls.child(
                    div()
                        .id("win-close")
                        .w(px(46.))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(t::fg3())
                        .hover(|s| s.bg(t::red()).text_color(t::fg()))
                        .active(|a| a.bg(t::red_active()).text_color(t::fg()))
                        .pressable()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if direct_quit {
                                this.quit_app(cx);
                            } else {
                                this.open_overlay(ActiveOverlay::ConfirmClose, cx);
                            }
                        }))
                        .child(Icon::new(IconName::WindowClose).xsmall()),
                )
            })
    }

    pub(super) fn render_titlebar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_max = window.is_maximized();
        let mac = cfg!(target_os = "macos");
        #[cfg(all(test, windows))]
        let mac = mac || self.tab_ui.test_mac_titlebar;
        let left_pad = titlebar_padding(mac, window);
        let has_popup = self.overlay != ActiveOverlay::None
            || self.context_menu.is_some()
            || self.folder_dropdown.is_some();

        let bell = h_flex().id("reminders-button");
        #[cfg(all(test, windows))]
        let bell = bell.track_scroll(&self.tab_ui.reminder_button);
        h_flex()
            .h(px(38.))
            .w_full()
            .flex_shrink_0()
            .bg(t::bg0())
            .border_b_1()
            .border_color(t::line())
            .items_center()
            // Left half (`flex_1`): traffic light clearance (macOS) + Windows/Linux brand + drag spacer
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .pl(left_pad)
                    .items_center()
                    .gap(px(8.))
                    .when(!mac, |row| {
                        row.child(img("mynote-logo.png").size(px(20.)).flex_shrink_0())
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(13.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t::fg())
                                    .child("MyNote"),
                            )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(12.))
                            .h_full()
                            .when(!has_popup, titlebar_drag_area),
                    ),
            )
            // Center: strictly centered clickable Command Palette Search Bar
            .child(
                h_flex()
                    .id("tb-search")
                    .w(px(320.))
                    .h(px(26.))
                    .px(px(10.))
                    .gap(px(8.))
                    .flex_shrink_0()
                    .items_center()
                    .rounded(px(7.))
                    .bg(t::bg2())
                    .border_1()
                    .border_color(t::line())
                    .text_size(px(12.))
                    .text_color(t::fg3())
                    .hover(|s| s.bg(t::bg3()).border_color(t::line2()).text_color(t::fg2()))
                    .active(|a| a.bg(t::bg4()))
                    .pressable()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_palette(window, cx);
                    }))
                    .child(Icon::new(IconName::Search).xsmall())
                    .child(div().flex_1().child("搜索笔记、待办、文件夹或命令"))
                    .when(!self.config.shortcuts.open_palette.is_empty(), |bar| {
                        bar.child(kbd_chip(&mynote_core::format_shortcut_display(
                            &self.config.shortcuts.open_palette,
                        )))
                    }),
            )
            // macOS has no trailing window controls. Keep the bell outside the drag area.
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .when(mac, |row| row.justify_end().min_w(px(72.)).pr(px(6.)))
                    .h_full()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(if mac { 0. } else { 12. }))
                            .h_full()
                            .when(!has_popup, titlebar_drag_area),
                    )
                    .child(
                        bell.flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .h(px(26.))
                            .px(px(8.))
                            .when(!mac, |s| s.mr(px(6.)))
                            .rounded(px(6.))
                            .pressable()
                            .text_color(if self.workspace.reminders.is_empty() {
                                t::fg3()
                            } else {
                                t::amber()
                            })
                            .hover(|s| s.bg(t::bg3()).text_color(t::amber()))
                            .child(Icon::new(gpui_kit_assets::IconName::Bell).small())
                            .when(!self.workspace.reminders.is_empty(), |s| {
                                s.child(
                                    div()
                                        .ml(px(4.))
                                        .text_size(px(11.))
                                        .child(self.workspace.reminders.len().to_string()),
                                )
                            })
                            .on_click(cx.listener(|a, _, w, c| a.open_reminders(None, w, c))),
                    )
                    .when(!mac, |row| {
                        row.child(self.render_windows_controls(is_max, has_popup, true, false, cx))
                    }),
            )
    }
}
