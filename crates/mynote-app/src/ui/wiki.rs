use super::*;
use gpui::{
    AnyElement, Bounds, Corners, CursorStyle, HitboxBehavior, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, canvas, fill, point, size,
};
use gpui_component::text::CaretAffinity::{self, Downstream, Upstream};
use mynote_core::knowledge::{Document, LinkMap, WikiLink};
use std::{cell::Cell, rc::Rc};

type Rect = Bounds<Pixels>;
type Press = (usize, MouseButton, Point<Pixels>);

#[derive(Default)]
struct Gesture {
    pressed: Cell<Option<Press>>,
    hover: Cell<Option<usize>>,
    entered: Cell<Option<std::time::Instant>>,
}

#[derive(Default)]
pub(super) struct Links {
    pub hash: u64,
    spans: Rc<Vec<WikiLink>>,
    gestures: [Rc<Gesture>; 2],
}

impl Links {
    pub fn new(hash: u64, note: Option<&Note>) -> Self {
        Self {
            hash,
            spans: Rc::new(note.map(Document::wiki_links).unwrap_or_default()),
            ..Default::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }
}

fn link_rects(
    link: &WikiLink,
    clip: Rect,
    caret: impl Fn(usize, CaretAffinity) -> Option<Rect>,
    mut emit: impl FnMut(Rect),
) {
    let Some(mut left) = caret(link.range.start, Downstream) else {
        return;
    };
    let Some(right) = caret(link.range.end, Upstream) else {
        return;
    };
    let mut draw_row = |origin: Rect, end: Pixels| {
        if end <= origin.left() {
            return;
        }
        let rect =
            Bounds::from_corners(origin.origin, point(end, origin.bottom())).intersect(&clip);
        if !rect.is_empty() {
            emit(rect);
        }
    };
    if left.bottom() <= right.top() {
        let mut last = left;
        for offset in link.range.start + 1..=link.range.end {
            let Some(edge) = caret(offset, Downstream) else {
                continue;
            };
            if edge.top() >= left.bottom() {
                let row_end = caret(offset, Upstream)
                    .filter(|end| end.top() < left.bottom())
                    .map_or(last.left() + left.size.height * 0.42, |end| end.left());
                draw_row(left, row_end);
                if edge.top() >= clip.bottom() {
                    return;
                }
                left = edge;
            }
            last = edge;
        }
    }
    if right.top() >= left.top() {
        draw_row(left, right.left());
    }
}

impl MyNoteApp {
    pub(super) fn wiki_layer(&self, preview: bool, cx: &Context<Self>) -> Option<AnyElement> {
        let links = &self.tab_ui.wiki;
        if links.is_empty()
            || self.is_trash_view()
            || self.guard.locked
            || self.is_active_note_locked()
        {
            return None;
        }
        let app = cx.weak_entity();
        let seq = self.note_switch_seq;
        let hash = links.hash;
        let spans = links.spans.clone();
        let gesture = links.gestures[usize::from(preview)].clone();
        Some(
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |bounds, hitbox, window, cx| {
                    let Some(view) = app.upgrade() else { return };
                    let state = view.read(cx);
                    if state.note_switch_seq != seq
                        || state.tab_ui.wiki.hash != hash
                        || (!preview && state.body_input_synced_hash != hash)
                    {
                        gesture.pressed.set(None);
                        return;
                    }
                    let mut regions = Vec::new();
                    if preview {
                        let text = state.preview_state.read(cx);
                        let rendered = text.rendered_text();
                        let clip = bounds.intersect(&text.bounds());
                        if clip.is_empty() {
                            return;
                        }
                        let first = if spans.len() > 64 {
                            text.source_offset_for_point(clip.origin)
                                .map_or(0, |hit| hit.offset())
                        } else {
                            0
                        };
                        let start = spans.partition_point(|link| link.range.end < first);
                        for (index, link) in spans.iter().enumerate().skip(start) {
                            if link.range.end > rendered.source().len() {
                                break;
                            }
                            if text
                                .bounds_for_source_offset(link.range.start, Downstream)
                                .is_some_and(|rect| rect.top() > clip.bottom())
                            {
                                break;
                            }
                            link_rects(
                                link,
                                clip,
                                |offset, affinity| text.bounds_for_source_offset(offset, affinity),
                                |rect| regions.push((index, rect)),
                            );
                        }
                    } else {
                        let editor = state.body_input.read(cx);
                        let Some(rows) = editor.visible_row_range() else {
                            return;
                        };
                        let clip = bounds.intersect(&editor.input_bounds());
                        let start = spans.partition_point(|link| link.row < rows.start);
                        for (index, link) in spans
                            .iter()
                            .enumerate()
                            .skip(start)
                            .take_while(|(_, link)| link.row < rows.end)
                        {
                            if state.dirty_body {
                                let rope = editor.text();
                                if link.range.end > rope.len()
                                    || !rope.is_char_boundary(link.range.start)
                                    || !rope.is_char_boundary(link.range.end)
                                    || !state
                                        .active_note
                                        .as_ref()
                                        .and_then(|note| note.body.get(link.range.clone()))
                                        .is_some_and(|raw| {
                                            rope.slice(link.range.clone()).chars().eq(raw.chars())
                                        })
                                {
                                    continue;
                                }
                            }
                            link_rects(
                                link,
                                clip,
                                |offset, _| {
                                    if offset > editor.text().len()
                                        || !editor.text().is_char_boundary(offset)
                                    {
                                        return None;
                                    }
                                    editor.range_to_bounds(&(offset..offset))
                                },
                                |rect| regions.push((index, rect)),
                            );
                        }
                    }
                    if regions.is_empty() {
                        gesture.pressed.set(None);
                        return;
                    }
                    let regions = Rc::new(regions);
                    let clicks = regions.clone();
                    let hit = move |position| {
                        clicks
                            .iter()
                            .find(|(_, rect)| rect.contains(&position))
                            .map(|(index, _)| *index)
                    };
                    let hovered = hitbox
                        .is_hovered(window)
                        .then(|| hit(window.mouse_position()))
                        .flatten();
                    let now = cx.background_executor().now();
                    if gesture.hover.replace(hovered) != hovered {
                        gesture.entered.set(Some(now));
                    }
                    let mut intensity = 0.;
                    if hovered.is_some() && !window.modifiers().alt {
                        window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                        let elapsed = now
                            .saturating_duration_since(gesture.entered.get().unwrap_or(now))
                            .as_secs_f32();
                        let progress = if cx.reduce_motion() {
                            1.
                        } else {
                            (elapsed / 0.12).min(1.)
                        };
                        intensity = ease_out_cubic(progress);
                        if progress < 1. {
                            window.request_animation_frame();
                        }
                    }
                    for &(index, rect) in regions.iter() {
                        let glow = if Some(index) == hovered {
                            intensity
                        } else {
                            0.
                        };
                        let fill_box = rect.inset(px(1.));
                        if fill_box.is_empty() {
                            continue;
                        }
                        window.paint_quad(
                            fill(fill_box, t::amber().opacity(0.10 + 0.13 * glow))
                                .corner_radii(Corners::all(px(4.))),
                        );
                        let line = Bounds::new(
                            point(fill_box.left(), fill_box.bottom() - px(1.5)),
                            size(fill_box.size.width, px(1. + glow * 0.5)),
                        );
                        window.paint_quad(fill(line, t::amber().opacity(0.74 + 0.26 * glow)));
                    }
                    let entity = view.entity_id();
                    let lookup = hit.clone();
                    let area = hitbox.clone();
                    let motion = gesture.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if !phase.capture() {
                            return;
                        }
                        if motion.pressed.get().is_some_and(|(_, button, origin)| {
                            event.pressed_button != Some(button)
                                || (event.position - origin).magnitude() > 4.
                        }) {
                            motion.pressed.set(None);
                        }
                        if area
                            .is_hovered(window)
                            .then(|| lookup(event.position))
                            .flatten()
                            != hovered
                        {
                            cx.notify(entity);
                        }
                    });
                    let press = gesture.clone();
                    let down = hit.clone();
                    let area = hitbox.clone();
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                        if !phase.capture() {
                            return;
                        }
                        press.pressed.set(None);
                        if matches!(event.button, MouseButton::Left | MouseButton::Middle)
                            && !event.modifiers.alt
                            && !event.modifiers.shift
                            && event.click_count <= 1
                            && area.is_hovered(window)
                            && let Some(index) = down(event.position)
                        {
                            press
                                .pressed
                                .set(Some((index, event.button, event.position)));
                            if event.button == MouseButton::Middle {
                                cx.stop_propagation();
                            }
                        }
                    });
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        if !phase.capture() {
                            return;
                        }
                        let Some((index, button, origin)) = gesture.pressed.take() else {
                            return;
                        };
                        if event.button != button
                            || event.modifiers.alt
                            || event.modifiers.shift
                            || !hitbox.is_hovered(window)
                            || (event.position - origin).magnitude() > 4.
                            || hit(event.position) != Some(index)
                        {
                            return;
                        }
                        let keep = button == MouseButton::Middle
                            || if cfg!(target_os = "macos") {
                                event.modifiers.platform
                            } else {
                                event.modifiers.control
                            };
                        let _ = app.update(cx, |this, cx| {
                            if this.note_switch_seq != seq
                                || this.tab_ui.wiki.hash != hash
                                || this.guard.locked
                                || this.is_active_note_locked()
                            {
                                return;
                            }
                            if this.dirty_body
                                || (this.mode != EditorMode::Preview
                                    && this.body_input_synced_hash != hash)
                            {
                                this.pull_editor_draft_into_active(cx);
                                this.sync_preview_and_stats(false, cx);
                                cx.notify();
                            }
                            if this
                                .tab_ui
                                .wiki
                                .spans
                                .iter()
                                .any(|link| link == &spans[index])
                            {
                                this.follow_wiki_link(&spans[index].key, keep, window, cx);
                            }
                        });
                    });
                },
            )
            .absolute()
            .inset_0()
            .into_any_element(),
        )
    }

    fn follow_wiki_link(
        &mut self,
        key: &str,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_trash_view()
            || self.overlay != ActiveOverlay::None
            || self.tab_ui.menu.is_some()
            || self.tab_ui.suggestions.is_some()
        {
            return;
        }
        let map = LinkMap::new(&self.notes);
        if let Some(id) = map.resolve(key).map(str::to_owned) {
            if self.workspace.id() == Some(&id) {
                self.ensure_note_visible_in_list(&id, window, cx);
                self.show_toast("链接指向当前笔记", false, cx);
            } else {
                self.tab_change(window, cx, |space| space.jump(&id, keep));
                if self.active_note.as_ref().map(|n| n.id.as_str()) == Some(id.as_str()) {
                    self.ensure_note_visible_in_list(&id, window, cx);
                }
            }
            return;
        }
        let message = if map.ambiguous(key) {
            "存在同名笔记，请指定路径"
        } else {
            "未找到链接指向的笔记"
        };
        if self.show_knowledge() {
            self.flush_save_sync(cx);
            if self.saving {
                return;
            }
            if !self.tab_ui.knowledge {
                self.toggle_knowledge(cx);
            }
            self.tab_ui.collapsed_relations.remove("待修复链接");
            self.tab_ui.repair = Some(key.to_owned());
            self.tab_ui.knowledge_scroll.set_offset(Default::default());
        }
        self.show_toast(message, false, cx);
    }
}
