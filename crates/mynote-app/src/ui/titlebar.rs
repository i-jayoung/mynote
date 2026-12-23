//! Custom 38px titlebar with symmetric 3-column layout and native macOS/Windows adaptation:
//! - Left (`flex_1`): macOS traffic-light clearance (collapsing in fullscreen) + Logo + App Name + optional local path + drag spacer
//! - Center (fixed): Command Palette search trigger, strictly centered in the window
//! - Right (`flex_1`): drag spacer + native Windows Min / Max / Close controls (omitted on macOS)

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

fn titlebar_left_padding(window: &Window) -> Pixels {
    if cfg!(target_os = "macos") {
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
                            .window_control_area(WindowControlArea::Drag),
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
        let left_pad = titlebar_left_padding(window);
        let has_popup = self.overlay != ActiveOverlay::None
            || self.context_menu.is_some()
            || self.folder_dropdown.is_some();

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
                            .when(!has_popup, |s| {
                                s.window_control_area(WindowControlArea::Drag)
                            }),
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
                    .child(div().flex_1().child("搜索笔记、文件夹或命令"))
                    .when(!self.config.shortcuts.open_palette.is_empty(), |bar| {
                        bar.child(kbd_chip(&mynote_core::format_shortcut_display(
                            &self.config.shortcuts.open_palette,
                        )))
                    }),
            )
            // Right half (`flex_1`): drag spacer + native Windows Min / Max / Close controls (omitted on macOS)
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(12.))
                            .h_full()
                            .when(!has_popup, |s| {
                                s.window_control_area(WindowControlArea::Drag)
                            }),
                    )
                    .when(!cfg!(target_os = "macos"), |row| {
                        row.child(self.render_windows_controls(is_max, has_popup, true, false, cx))
                    }),
            )
    }
}
