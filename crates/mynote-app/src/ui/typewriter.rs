//! Follow painted visual rows without changing the document or the outer layout.
use super::*;
use std::time::Instant;

#[derive(Default)]
pub(super) struct Follow {
    pub inset: f32,
    pub(super) pending: bool,
    scheduled: bool,
    pub(super) epoch: usize,
    previous: Option<(Instant, f32, usize)>,
}

impl Follow {
    pub fn reset(&mut self) {
        self.interrupt();
        self.inset = 0.;
    }

    pub fn interrupt(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.scheduled = false;
        self.pending = false;
        self.previous = None;
    }

    pub fn request(&mut self, cx: &mut Context<MyNoteApp>) {
        self.pending = true;
        if !self.scheduled {
            cx.notify();
        }
    }
}

// Only reserve the empty area needed below the last visual row. Keep rows
// below the caret visible when editing the middle of a long document.
fn targets(height: f32, line: f32, content: f32, caret: f32) -> (f32, f32) {
    let scroll = (height * 0.5 - caret).min(0.);
    let inset = (height - content - scroll).clamp(0., ((height - line) * 0.5).max(0.));
    (scroll, if scroll < 0. { inset.ceil() } else { 0. })
}

impl MyNoteApp {
    pub(super) fn sync_typing_scrollbar(&self, cx: &mut Context<Self>) {
        use gpui_component::scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode};
        self.body_input.update(cx, |input, _| {
            if self.workspace.typewriter {
                input.set_scrollbar_renderer(Some(std::rc::Rc::new(|viewport, window, _| {
                    let bounds = viewport.viewport_bounds();
                    let pointer = window.mouse_position();
                    // Hover mode also wakes on programmatic scrolling. Animate only
                    // the painted width, leaving the native hit target intact.
                    let near = bounds.contains(&pointer)
                        && bounds.right() - pointer.x <= Scrollbar::width();
                    Scrollbar::vertical(&viewport)
                        .id("typewriter-scrollbar")
                        .placement(viewport.placement())
                        .mode(ScrollbarMode::Hover)
                        .styles(|styles| {
                            styles
                                .thumb(|s| s.width(px(if near { 4. } else { 0. })))
                                .thumb_hover(|s| s.width(px(6.)))
                                .thumb_active(|s| s.width(px(6.)))
                        })
                        .into_any_element()
                })));
            } else {
                input.set_scrollbar_renderer(None);
            }
        });
    }

    pub(super) fn manual_scroll(&mut self, cx: &mut Context<Self>) {
        self.todos.glide = None;
        self.todos.jump = None;
        let follow = &mut self.tab_ui.typing;
        follow.interrupt();
        if follow.inset > 0. {
            let input = self.body_input.read(cx);
            let Some(geometry) = input.prepaint_caret_geometry() else {
                return;
            };
            let height = f32::from(geometry.input_bounds().size.height) + follow.inset;
            let content =
                input.display_map().wrap_row_count() as f32 * f32::from(geometry.line_height());
            // Only reclaim padding the user has already scrolled past.
            let current = input.scroll_y_f64();
            let required = (height - content - current as f32).max(0.).ceil();
            if required < follow.inset {
                follow.inset = required;
                // Native textarea re-reveals the caret when its viewport grows.
                // Preserve the wheel position through the upcoming layout pass.
                self.body_input
                    .update(cx, |input, cx| input.set_scroll_y_f64(current, cx));
                cx.notify();
            }
        }
    }

    pub(super) fn follow_edit(&mut self, cx: &mut Context<Self>) {
        let follow = &mut self.tab_ui.typing;
        let input = self.body_input.read(cx);
        if input.is_composing() || !input.selected_range().is_empty() {
            return;
        }
        // Let the new visual row appear before the native edge-reveal can jump.
        // Preserve the current scroll while any newly occupied space is released.
        if let Some(geometry) = input.prepaint_caret_geometry() {
            let rows = input.display_map().wrap_row_count();
            let row = input
                .display_map()
                .offset_to_display_row(input.cursor(), false);
            let line = f32::from(geometry.line_height());
            let height = f32::from(geometry.input_bounds().size.height) + follow.inset;
            let current = input.scroll_y_f64();
            let visible = (row as f64 + 0.5) * line as f64 + current;
            if visible >= 0. && visible <= height as f64 && follow.inset > 0. {
                let required = (height - rows as f32 * line - current as f32)
                    .max(0.)
                    .ceil();
                if required < follow.inset {
                    follow.inset = required;
                    cx.notify();
                }
                self.body_input
                    .update(cx, |input, cx| input.set_scroll_y_f64(current, cx));
            }
        }
        follow.request(cx);
    }

    pub(super) fn toggle_typewriter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let enabled = !self.workspace.typewriter;
        self.workspace.typewriter = enabled;
        self.sync_typing_scrollbar(cx);
        self.tab_ui.typing.reset();
        if enabled {
            self.body_input
                .update(cx, |input, cx| input.focus(window, cx));
            self.tab_ui.typing.request(cx);
        }
        self.show_toast(
            if enabled {
                "已开启打字机模式"
            } else {
                "已关闭打字机模式"
            },
            false,
            cx,
        );
    }

    pub(super) fn schedule_typewriter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.tab_ui.typing;
        if state.scheduled || !state.pending {
            return;
        }
        state.scheduled = true;
        let seq = (self.note_switch_seq, self.mode_switch_seq, state.epoch);
        cx.on_next_frame(window, move |app, window, cx| {
            app.typewriter_frame(seq, window, cx);
        });
    }

    pub(super) fn typewriter_frame(
        &mut self,
        seq: (usize, usize, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if seq
            != (
                self.note_switch_seq,
                self.mode_switch_seq,
                self.tab_ui.typing.epoch,
            )
        {
            return;
        }
        self.tab_ui.typing.scheduled = false;
        if !self.tab_ui.typing.pending
            || !self.workspace.typewriter
            || self.guard.locked
            || self.overlay != ActiveOverlay::None
            || self.mode == EditorMode::Preview
            || self.is_trash_view()
            || self.is_active_note_locked()
            || self.active_note.is_none()
        {
            self.tab_ui.typing.interrupt();
            return;
        }
        let input = self.body_input.read(cx);
        let follow = &mut self.tab_ui.typing;
        if !input.focus_handle(cx).is_focused(window)
            || input.is_composing()
            || !input.selected_range().is_empty()
        {
            follow.interrupt();
            return;
        }
        let Some(geom) = input.prepaint_caret_geometry() else {
            follow.interrupt();
            return;
        };
        let now = cx.background_executor().now();
        let cursor = input.cursor();
        let current = input.scroll_y_f64() as f32;
        let height = f32::from(geom.input_bounds().size.height) + follow.inset;
        let line = f32::from(geom.line_height());
        if !line.is_finite()
            || !height.is_finite()
            || !current.is_finite()
            || line <= 0.
            || height < line * 2.
        {
            follow.interrupt();
            return;
        }
        let caret =
            f32::from(geom.cursor_bounds().center().y - geom.input_bounds().top()) - current;
        let content = input.display_map().wrap_row_count() as f32 * line;
        if !caret.is_finite() || !content.is_finite() {
            follow.interrupt();
            return;
        }
        let (target, inset) = targets(height, line, content, caret);
        let dt = if let Some((last, requested, prior_cursor)) = follow.previous {
            // A scroll that did not come from us wins over the animation.
            if cursor == prior_cursor && (current - requested).abs() > 1.5 {
                follow.interrupt();
                return;
            }
            now.duration_since(last).as_secs_f32().clamp(0.001, 0.05)
        } else {
            1. / 60.
        };
        let distance = target - current;
        let done = distance.abs() < 0.5 || cx.reduce_motion();
        let next = if done {
            target
        } else {
            current + distance * (1. - (-dt * 27.).exp())
        };
        // During a forward glide grow the end padding only as fast as the movement,
        // so freshly typed text remains visible on every intermediate frame.
        let inset = if !done && distance < 0. {
            inset.min((height - content - next).max(0.).ceil())
        } else {
            inset
        };
        if (inset - follow.inset).abs() >= 0.5 {
            follow.inset = inset;
            cx.notify();
        }
        if (next - current).abs() > 0.01 {
            self.body_input
                .update(cx, |input, cx| input.set_scroll_y_f64(next as f64, cx));
        }
        if done {
            follow.interrupt();
        } else {
            follow.previous = Some((now, next, cursor));
            self.schedule_typewriter(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::targets;
    #[test]
    fn center_uses_visual_rows_and_only_reserves_space_at_end() {
        assert_eq!(targets(400., 20., 40., 30.), (0., 0.));
        assert_eq!(targets(400., 20., 1200., 590.), (-390., 0.));
        assert_eq!(targets(400., 20., 1200., 1190.), (-990., 190.));
        assert_eq!(targets(400., 20., 260., 250.), (-50., 190.));
    }
}
