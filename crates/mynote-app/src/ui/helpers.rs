//! Reusable micro-components, easing curves, and date/time formatting helpers.

use crate::theme as t;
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

const KBD_SIZE: f32 = 10.5;
const KBD_PADDING: f32 = 5.;

pub(super) fn kbd_chip_width(window: &Window, text: &str) -> f32 {
    let run = window.text_style().to_run(text.len());
    let line = window
        .text_system()
        .shape_line(text.to_owned().into(), px(KBD_SIZE), &[run], None);
    f32::from(line.width).ceil() + 2. * (KBD_PADDING + 1.)
}

pub fn kbd_chip(text: &str) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .whitespace_nowrap()
        .px(px(KBD_PADDING))
        .py(px(1.))
        .rounded(px(4.))
        .bg(t::bg1())
        .border_1()
        .border_color(t::line2())
        .text_size(px(KBD_SIZE))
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

/// Shared by the mode selector, navigation, and option groups.
pub(super) fn selection_spring() -> gpui::SpringConfig {
    gpui::SpringConfig::new(480., 38., 1.)
}

type Rect = gpui::Bounds<gpui::Pixels>;

/// Selected button reports its real rectangle at prepaint. Painting the
/// indicator behind the labels means the spring never changes layout, focus,
/// or hit targets. Coordinates are relative to the group so scrolling the
/// parent or entering a modal doesn't make the pill lag behind the buttons.
#[derive(Clone, Default, IntoElement)]
pub(super) struct ChoiceTrack {
    pub(super) color: Option<gpui::Hsla>,
    pub(super) target: std::rc::Rc<std::cell::Cell<Option<Rect>>>,
    #[cfg(all(test, windows))]
    pub probe: Option<ChoiceProbe>,
}

#[cfg(all(test, windows))]
pub(super) type ChoiceProbe = std::rc::Rc<std::cell::Cell<Option<(Rect, Rect)>>>;

#[derive(Clone, Copy)]
struct Slide {
    axes: [gpui::SpringState; 4],
    at: std::time::Instant,
    area: gpui::Size<gpui::Pixels>,
}

impl Slide {
    fn frame(
        state: &mut Option<Self>,
        area: gpui::Size<gpui::Pixels>,
        goal: [f32; 4],
        now: std::time::Instant,
        reduce: bool,
    ) -> ([f32; 4], bool) {
        let spring = selection_spring();
        let mut moving = false;
        let Some(s) = state.as_mut().filter(|s| !reduce && s.area == area) else {
            *state = Some(Self {
                axes: goal.map(|position| gpui::SpringState {
                    position,
                    velocity: 0.,
                }),
                at: now,
                area,
            });
            return (goal, false);
        };
        let dt = now.saturating_duration_since(s.at).as_secs_f32().min(0.032);
        s.at = now;
        for (axis, target) in s.axes.iter_mut().zip(goal) {
            *axis = spring.step(*axis, target, dt);
            if spring.is_settled(*axis, target, 0.25) {
                *axis = gpui::SpringState {
                    position: target,
                    velocity: 0.,
                };
            } else {
                moving = true;
            }
        }
        (s.axes.map(|a| a.position), moving)
    }
}

impl RenderOnce for ChoiceTrack {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let slide = window.use_state(cx, |_, _| std::cell::Cell::new(None));
        gpui::canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                let memory = slide.read(cx);
                let Some(button) = self.target.get() else {
                    memory.set(None);
                    return;
                };
                let offset = button.origin - bounds.origin;
                let mut state = memory.get();
                let ([x, y, w, h], moving) = Slide::frame(
                    &mut state,
                    bounds.size,
                    [
                        offset.x.into(),
                        offset.y.into(),
                        button.size.width.into(),
                        button.size.height.into(),
                    ],
                    std::time::Instant::now(),
                    cx.reduce_motion(),
                );
                memory.set(state);
                let rect = gpui::Bounds::new(
                    bounds.origin + gpui::point(px(x), px(y)),
                    gpui::size(px(w), px(h)),
                );
                #[cfg(all(test, windows))]
                if let Some(probe) = &self.probe {
                    probe.set(Some((rect, button)));
                }
                window.paint_quad(
                    gpui::fill(rect, self.color.unwrap_or_else(t::amber))
                        .corner_radii(gpui::Corners::all(px(7.))),
                );
                if moving {
                    window.request_animation_frame();
                }
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    }
}

impl ChoiceTrack {
    /// Match the primary action palette without changing the button's geometry.
    pub(super) fn selected(&self, button: Stateful<gpui::Div>) -> Stateful<gpui::Div> {
        button
            .border_color(gpui::transparent_black())
            .text_color(t::bg0())
            .child(self.mark())
    }

    pub(super) fn mark(&self) -> impl IntoElement + use<> {
        let slot = self.target.clone();
        gpui::canvas(move |bounds, _, _| slot.set(Some(bounds)), |_, (), _, _| ())
            .absolute()
            .inset_0()
            .size_full()
    }

    pub(super) fn button(&self, label: &'static str, selected: bool) -> Stateful<gpui::Div> {
        div()
            .id(label)
            .relative()
            .flex_shrink_0()
            .px(px(11.))
            .h(px(30.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .border_1()
            .border_color(t::line2())
            .text_size(px(12.))
            .whitespace_nowrap()
            .text_color(t::fg())
            .when(selected, |b| self.selected(b))
            .when(!selected, |b| b.hover(|s| s.bg(t::fg().opacity(0.05))))
            .pressable()
            .child(label)
    }
}

/// Paint pointer feedback in a layer that never changes the parent's measurements.
/// The local state lives only as long as this particular control is mounted.
#[derive(IntoElement)]
enum PointerFeedback {
    Button,
    List,
}

impl RenderOnce for PointerFeedback {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use gpui::{AnimationExt, MouseButton, SpringAnimation};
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
            .rounded(px(match self {
                Self::Button => 5.,
                Self::List => 7.,
            }))
            .on_hover(move |over, _, cx| hover(u8::from(*over), cx))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| press(2, cx))
            .on_mouse_up(MouseButton::Left, move |_, _, cx| set(1, cx))
            .when(target == 2, |layer| {
                layer.on_mouse_up_out(MouseButton::Left, move |_, _, cx| cancel(0, cx))
            })
            .with_spring(
                "pointer-light",
                SpringAnimation::new(super::motion::pointer(target == 2))
                    .to(px(target as f32))
                    .with_epsilon(0.012),
                move |layer, level| {
                    let level = f32::from(level).clamp(0., 2.);
                    layer.bg(match self {
                        Self::Button => t::fg().opacity(level * 0.05),
                        Self::List => t::list_hover().opacity(level.min(1.)),
                    })
                },
            )
    }
}

pub(super) trait Pressable {
    fn pressable(self) -> Self;
    fn list_feedback(self, selected: bool) -> Self;
}

impl Pressable for Stateful<gpui::Div> {
    fn pressable(self) -> Self {
        self.cursor_pointer().child(PointerFeedback::Button)
    }

    fn list_feedback(self, selected: bool) -> Self {
        // Animate the hover surface itself. A button highlight on top would
        // brighten the row and compete with the selection indicator.
        if selected {
            self.cursor_pointer()
        } else {
            self.cursor_pointer()
                .hover(|h| h.text_color(t::fg()))
                .child(PointerFeedback::List)
        }
    }
}

const DESKTOP_PIN_SIZE: f32 = 22.;

pub(super) fn desktop_pin_button(
    id: (&'static str, usize),
    key: &str,
    pinned: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::AnyElement {
    use gpui::{Animation, AnimationExt, MouseButton, SharedString};
    use gpui_component::Icon;
    use gpui_kit_assets::IconName;
    let animation = SharedString::from(format!("{}-{key}-{pinned}", id.0));
    div()
        .id(id)
        .size(px(DESKTOP_PIN_SIZE))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .pressable()
        .bg(if pinned {
            t::amber_bg()
        } else {
            gpui::transparent_black()
        })
        .hover(|h| {
            h.bg(if pinned {
                t::amber_bg_hover()
            } else {
                t::bg4()
            })
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            on_click(event, window, cx);
        })
        .child(
            Icon::new(IconName::Pin)
                .size(px(12.5))
                .text_color(if pinned { t::amber() } else { t::fg2() }),
        )
        .with_animation(
            animation,
            Animation::new(std::time::Duration::from_millis(super::motion::MENU))
                .with_easing(ease_out_cubic),
            |el, d| el.opacity(0.25 + 0.75 * d),
        )
        .into_any_element()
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
    mynote_core::clock::local_at(ms)
        .map(|d| d.strftime("%H:%M").to_string())
        .unwrap_or_default()
}

pub fn fmt_date(ms: i64) -> String {
    mynote_core::clock::local_at(ms)
        .map(|d| d.strftime("%Y年%m月%d日 %H:%M").to_string())
        .unwrap_or_default()
}

pub fn fmt_rel_time(ms: i64) -> String {
    let now = mynote_core::clock::now_ms();
    let diff = now.saturating_sub(ms).max(0);
    if diff < 60_000 {
        "刚刚".into()
    } else if diff < 3_600_000 {
        format!("{} 分钟前", diff / 60_000)
    } else if diff < 86_400_000 {
        format!("今天 {}", fmt_hm(ms))
    } else {
        mynote_core::clock::local_at(ms)
            .map(|d| d.strftime("%m月%d日").to_string())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod motion_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn pill_tracks_changes_in_position_and_size_and_settles() {
        let mut slide = None;
        let mut now = Instant::now();
        let size = gpui::size(px(280.), px(66.));
        let a = [0., 0., 90., 30.];
        let b = [205., 36., 75., 30.];
        let frame =
            |state: &mut Option<Slide>, goal, now| Slide::frame(state, size, goal, now, false);
        assert_eq!(frame(&mut slide, a, now), (a, false));
        now += Duration::from_secs(30);
        let (mid, moving) = frame(&mut slide, b, now);
        assert!(moving && mid[0] > 0. && mid[0] < b[0] && mid[1] > 0. && mid[2] < a[2]);
        assert_eq!(frame(&mut slide, a, now).0, mid);
        for _ in 0..60 {
            now += Duration::from_millis(16);
            frame(&mut slide, a, now);
        }
        assert_eq!(frame(&mut slide, a, now), (a, false));
        assert_eq!(Slide::frame(&mut slide, size, b, now, true), (b, false));
        assert_eq!(
            Slide::frame(&mut slide, gpui::size(px(208.), px(66.)), a, now, false),
            (a, false)
        );
    }
}
