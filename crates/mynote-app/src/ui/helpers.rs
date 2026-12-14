//! Reusable micro-components, easing curves, and date/time formatting helpers.

use crate::theme as t;
use chrono::{Local, TimeZone};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, RenderOnce, Stateful,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::{
    Sizable, Size,
    input::{Input, InputState},
};

pub(super) const FIELD_HEIGHT: f32 = 34.;

/// Shared by the search box and form fields. Keep the border width constant
/// so changing focus never moves the text, the caret, or the password toggle.
pub(super) fn input_focus<S: Styled>(field: S) -> S {
    field
        .bg(t::bg2())
        .rounded(px(10.))
        .border_1()
        .border_color(t::amber().opacity(0.75))
        .shadow(vec![gpui::BoxShadow {
            color: gpui::rgba(0xe3b25f26).into(),
            offset: gpui::point(px(0.), px(0.)),
            blur_radius: px(10.),
            spread_radius: px(1.),
            inset: false,
        }])
}

#[derive(IntoElement)]
pub(super) struct FormInput {
    state: Entity<InputState>,
    input: Input,
}

impl FormInput {
    pub(super) fn new(state: &Entity<InputState>) -> Self {
        Self {
            state: state.clone(),
            input: Input::new(state).focus_bordered(false).rounded(px(10.)),
        }
    }

    pub(super) fn mask_toggle(mut self) -> Self {
        self.input = self.input.mask_toggle();
        self
    }
}

impl Sizable for FormInput {
    fn with_size(mut self, size: impl Into<Size>) -> Self {
        self.input = self.input.with_size(size);
        self
    }
}

impl RenderOnce for FormInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Input::h is multiline-only. Set the single-line frame height through Styled.
        Styled::h(self.input, px(FIELD_HEIGHT))
            .min_h(px(FIELD_HEIGHT))
            .when(self.state.focus_handle(cx).is_focused(window), input_focus)
    }
}

pub fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

pub fn kbd_chip(text: &str) -> impl IntoElement {
    div()
        .px(px(5.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(t::bg1())
        .border_1()
        .border_color(t::line2())
        .text_size(px(10.5))
        .text_color(t::fg3())
        .child(text.to_string())
}

pub fn section_h3(text: &str) -> impl IntoElement {
    div()
        .text_size(px(13.5))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(t::fg())
        .child(text.to_string())
}

pub fn section_hint(text: &str) -> impl IntoElement {
    div()
        .text_size(px(12.))
        .text_color(t::fg3())
        .child(text.to_string())
}

pub fn code_box(text: String) -> impl IntoElement {
    let mono_font = if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(windows) {
        "Consolas"
    } else {
        "monospace"
    };
    div()
        .w_full()
        .min_w(px(0.))
        .p(px(12.))
        .rounded(px(8.))
        .bg(t::bg0())
        .border_1()
        .border_color(t::line())
        .overflow_hidden()
        .font_family(mono_font)
        .text_size(px(11.5))
        .line_height(px(18.))
        .text_color(t::fg2())
        .child(text)
}

/// Paint pointer feedback in a layer that never changes the parent's measurements.
/// The local state lives only as long as this particular control is mounted.
#[derive(IntoElement)]
struct PointerFeedback;

impl RenderOnce for PointerFeedback {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use gpui::{AnimationExt, MouseButton, SpringAnimation, SpringConfig};
        let state = window.use_state(cx, |_, _| 0_u8);
        let target = *state.read(cx);
        let set = move |value: u8, cx: &mut App| {
            if *state.read(cx) != value {
                state.update(cx, |current, cx| {
                    *current = value;
                    cx.notify();
                });
            }
        };
        let hover = set.clone();
        let press = set.clone();
        let cancel = set.clone();
        div()
            .id("pointer-feedback")
            .absolute()
            .inset_0()
            .rounded(px(5.))
            .on_hover(move |over, _, cx| hover(u8::from(*over), cx))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| press(2, cx))
            .on_mouse_up(MouseButton::Left, move |_, _, cx| set(1, cx))
            .when(target == 2, |layer| {
                layer.on_mouse_up_out(MouseButton::Left, move |_, _, cx| cancel(0, cx))
            })
            .with_spring(
                "pointer-light",
                SpringAnimation::new(SpringConfig::new(1350., 72., 1.))
                    .to(px(target as f32))
                    .with_epsilon(0.012),
                |layer, level| layer.bg(t::fg().opacity(f32::from(level).clamp(0., 2.) * 0.05)),
            )
    }
}

pub(super) trait Pressable {
    fn pressable(self) -> Self;
}

impl Pressable for Stateful<gpui::Div> {
    fn pressable(self) -> Self {
        self.cursor_pointer().child(PointerFeedback)
    }
}

pub fn action_btn(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    primary: bool,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .px(px(11.))
        .py(px(5.))
        .rounded(px(7.))
        .text_size(px(12.))
        .whitespace_nowrap()
        .when(primary, |s| {
            s.bg(t::amber())
                .text_color(t::bg0())
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .hover(|h| h.bg(t::amber_hover()))
                .active(|a| a.bg(t::amber_active()))
        })
        .when(!primary, |s| {
            s.bg(t::bg3())
                .border_1()
                .border_color(t::line2())
                .text_color(t::fg())
                .hover(|h| h.bg(t::bg4()).border_color(t::fg3()))
                .active(|a| a.bg(t::bg2()))
        })
        .pressable()
        .child(label)
}

pub fn fmt_hm(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|d| d.format("%H:%M").to_string())
        .unwrap_or_default()
}

pub fn fmt_date(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|d| d.format("%Y年%m月%d日 %H:%M").to_string())
        .unwrap_or_default()
}

pub fn fmt_rel_time(ms: i64) -> String {
    let now = chrono::Utc::now().timestamp_millis();
    let diff = (now - ms).max(0);
    if diff < 60_000 {
        "刚刚".into()
    } else if diff < 3_600_000 {
        format!("{} 分钟前", diff / 60_000)
    } else if diff < 86_400_000 {
        format!("今天 {}", fmt_hm(ms))
    } else {
        Local
            .timestamp_millis_opt(ms)
            .single()
            .map(|d| d.format("%m月%d日").to_string())
            .unwrap_or_default()
    }
}
