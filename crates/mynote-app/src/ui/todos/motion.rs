//! Reversible paint-only task completion, shared by the list and its floating window.
use super::*;
use gpui::{Bounds, Hsla, PathBuilder, canvas, fill, point, size};

#[derive(Clone, Copy, Debug)]
pub(super) struct Ink {
    check: f32,
    strike: f32,
}

impl Ink {
    pub(super) fn completion(self) -> f32 {
        self.strike
    }

    pub(super) fn settled(done: bool) -> Self {
        let v = u8::from(done) as f32;
        Self {
            check: v,
            strike: v,
        }
    }

    pub(super) fn checkbox(self) -> gpui::Stateful<gpui::Div> {
        let progress = self.check;
        h_flex()
            .id("task-check")
            .size(px(17.))
            .flex_shrink_0()
            .relative()
            .rounded(px(4.))
            .border_1()
            .border_color(t::fg3().blend(t::amber().opacity(progress)))
            .bg(t::amber().opacity(0.15 * progress))
            .hover(|s| s.border_color(t::amber()))
            .cursor_pointer()
            .when(progress > 0., |s| {
                s.child(
                    canvas(
                        |_, _, _| (),
                        move |b, (), w, _| {
                            let center = b.center();
                            let at = |x, y| center + point(px(x), px(y));
                            let mut path = PathBuilder::stroke(px(1.8));
                            path.move_to(at(-5., 0.));
                            let a = (progress / 0.34).min(1.);
                            path.line_to(at(-5. + 3.5 * a, 3.5 * a));
                            if progress > 0.34 {
                                let u = (progress - 0.34) / 0.66;
                                path.line_to(at(-1.5 + 6.5 * u, 3.5 - 7.5 * u));
                            }
                            if let Ok(path) = path.build() {
                                w.paint_path(path, t::amber())
                            }
                        },
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
            })
    }

    pub(super) fn title(self, text: &str, color: Hsla) -> gpui::Div {
        // A bare Markdown checkbox still maps to an editable line in its source note.
        let text = if text.is_empty() {
            "未命名待办"
        } else {
            text
        };
        let color = color.blend(t::fg3().opacity(self.strike));
        div()
            .truncate()
            .relative()
            .text_size(px(13.))
            .text_color(color)
            .child(text.to_owned())
            .when(self.strike > 0., |s| {
                let label: SharedString = text.into();
                s.child(
                    canvas(
                        |_, _, _| (),
                        move |b, (), w, _| {
                            let run = w.text_style().to_run(label.len());
                            let width = w
                                .text_system()
                                .shape_line(label, px(13.), &[run], None)
                                .width
                                .min(b.size.width);
                            let line = Bounds::new(
                                point(b.left(), b.center().y - px(0.65)),
                                size(width * self.strike, px(1.3)),
                            );
                            w.paint_quad(fill(line, color));
                        },
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
            })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Tick {
    start: Instant,
    from: Ink,
    done: bool,
}
impl Tick {
    pub(super) fn new(previous: Option<Self>, done: bool, now: Instant) -> Self {
        let from = previous.map_or_else(|| Ink::settled(!done), |tick| tick.sample(now));
        Self {
            start: now,
            from,
            done,
        }
    }
    pub(super) fn end(self) -> Instant {
        self.start + Duration::from_millis(if self.done { 400 } else { 245 })
    }
    pub(super) fn running(self, now: Instant) -> bool {
        now < self.end()
    }
    fn sample(self, now: Instant) -> Ink {
        let ms = now.saturating_duration_since(self.start).as_secs_f32() * 1000.;
        let target = u8::from(self.done) as f32;
        let tween = |from: f32, delay: f32, time: f32| {
            let p = ((ms - delay) / time).clamp(0., 1.);
            from + (target - from) * (p * p * (3. - 2. * p))
        };
        let delay = if self.done && self.from.strike == 0. {
            70.
        } else {
            0.
        };
        Ink {
            check: tween(self.from.check, 0., 180.),
            strike: tween(self.from.strike, delay, if self.done { 320. } else { 220. }),
        }
    }
}

pub(super) const REFLOW_TIME: Duration = Duration::from_millis(280);

/// Animate by persistent item / source-line identity. The edit key changes when
/// a Markdown checkbox changes, so it cannot link the two painted rows.
pub(super) struct Reflow {
    start: Instant,
    offsets: HashMap<usize, f32>,
    front: Vec<usize>,
}
impl Reflow {
    pub(super) fn between(
        old: &[Row],
        new: &[Row],
        changed: &HashSet<Pin>,
        now: Instant,
    ) -> Option<Self> {
        let slots: HashMap<_, _> = old.iter().enumerate().map(|(i, r)| (r.pin(), i)).collect();
        let mut offsets = HashMap::new();
        let mut front = Vec::new();
        for (i, row) in new.iter().enumerate() {
            let pin = row.pin();
            if let Some(&from) = slots.get(&pin)
                && from != i
            {
                offsets.insert(i, (from as f32 - i as f32) * ROW);
                if changed.contains(&pin) {
                    front.push(i)
                }
            }
        }
        (!offsets.is_empty()).then_some(Self {
            start: now,
            offsets,
            front,
        })
    }
    pub(super) fn progress(&self, now: Instant) -> f32 {
        (now.saturating_duration_since(self.start).as_secs_f32() / REFLOW_TIME.as_secs_f32())
            .min(1.)
    }
    pub(super) fn top(&self, i: usize, p: f32) -> f32 {
        i as f32 * ROW
            + self.offsets.get(&i).copied().unwrap_or_default() * (1. - ease_out_cubic(p))
    }
    pub(super) fn indices(&self, visible: std::ops::Range<usize>, p: f32) -> Vec<(usize, bool)> {
        let mut indices: Vec<_> = visible
            .clone()
            .filter(|i| self.front.binary_search(i).is_err())
            .map(|i| (i, false))
            .collect();
        // Draw the checked row above the displaced siblings, even when its
        // destination is outside the virtualized window.
        indices.extend(
            self.front
                .iter()
                .copied()
                .filter(|i| {
                    let y = self.top(*i, p);
                    y + ROW >= visible.start as f32 * ROW && y < visible.end as f32 * ROW
                })
                .map(|i| (i, true)),
        );
        indices
    }
}

impl TodoUi {
    pub(super) fn ink(&self, row: &Row) -> Ink {
        if !self.ticks.is_empty()
            && let Some(tick) = self.ticks.get(&row.pin())
            && tick.done == row.done
        {
            return tick.sample(Instant::now());
        }
        Ink::settled(row.done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_task_sources_move_bidirectionally_and_keep_duplicate_lines_distinct() {
        for solo in [false, true] {
            let make = |line: usize, done: bool| {
                let task = TaskLine {
                    text: "重复".into(),
                    line,
                    offset: line * 12,
                    checked: done,
                };
                Row {
                    key: if solo {
                        format!("i-{line}")
                    } else {
                        task_key("doc", &task)
                    },
                    item: None,
                    line: (!solo).then_some(("doc".into(), task)),
                    text: "重复".into(),
                    meta: String::new(),
                    date: None,
                    done,
                }
            };
            let start = Instant::now();
            let before = [make(5, false), make(6, false), make(7, false)];
            let after = [make(6, false), make(7, false), make(5, true)];
            let changed = HashSet::from([before[0].pin()]);
            for (a, b, from, to) in [(&before, &after, 0, 2), (&after, &before, 2, 0)] {
                let m = Reflow::between(a, b, &changed, start).unwrap();
                assert_eq!(m.top(to, 0.), from as f32 * ROW);
                assert_eq!(m.top(to, 1.), to as f32 * ROW);
                let mid = m.top(to, m.progress(start + Duration::from_millis(100)));
                assert!(mid > 0. && mid < 2. * ROW);
                assert_eq!(m.indices(0..3, 0.5).last(), Some(&(to, true)));
                assert!(m.indices(from..from + 1, 0.).contains(&(to, true)));
            }
            assert!(Reflow::between(&before, &before, &changed, start).is_none());
            let removed = Reflow::between(&before, &after[..2], &changed, start).unwrap();
            assert_eq!(removed.top(0, 0.), ROW);
            assert_eq!(removed.top(0, 1.), 0.);
        }
    }
    #[test]
    fn completion_reverses_from_both_live_channels() {
        let start = Instant::now();
        let forward = Tick::new(None, true, start);
        let mid = start + Duration::from_millis(150);
        let ink = forward.sample(mid);
        assert!(ink.strike > 0. && ink.strike < ink.check && ink.check < 1.);
        let reverse = Tick::new(Some(forward), false, mid);
        assert_eq!(reverse.sample(mid).check, ink.check);
        assert_eq!(reverse.sample(mid).strike, ink.strike);
        let end = mid + Duration::from_millis(250);
        assert!(!reverse.running(end));
        assert_eq!(reverse.sample(end).strike, 0.);
        assert_eq!(forward.sample(end).strike, 1.);
    }
}

/// Time-based scalar track. Mid-flight reversals start at the painted value.
/// Only the compositor-sized content box changes on each frame.
#[derive(Clone, Copy, Default)]
pub(super) struct Track(Option<Segment>);

#[derive(Clone, Copy)]
struct Segment {
    start: Instant,
    from: f32,
    to: f32,
    seconds: f32,
}

impl Segment {
    fn sample(self, now: Instant) -> f32 {
        let x = (now.saturating_duration_since(self.start).as_secs_f32() / self.seconds).min(1.);
        if x >= 1. {
            self.to
        } else {
            self.from + (self.to - self.from) * ease_out_cubic(x)
        }
    }
}

impl Track {
    pub(super) fn value(
        &mut self,
        target: f32,
        initial: f32,
        ms: f32,
        now: Instant,
        reduced: bool,
    ) -> f32 {
        let segment = self.0.get_or_insert(Segment {
            start: now,
            from: initial,
            to: target,
            seconds: ms / 1000.,
        });
        if reduced {
            segment.to = target;
            segment.from = target;
            return target;
        }
        if segment.to != target {
            segment.from = segment.sample(now);
            segment.start = now;
            segment.to = target;
            segment.seconds = ms / 1000.;
        }
        segment.sample(now)
    }
}

#[cfg(test)]
mod track_tests {
    use super::*;
    #[test]
    fn card_reverses_without_snapping_and_stops() {
        let mut track = Track::default();
        let start = Instant::now();
        assert_eq!(track.value(218., 58., 260., start, false), 58.);
        let now = start + Duration::from_millis(70);
        let y = track.value(218., 58., 260., now, false);
        assert!(y > 58. && y < 218.);
        assert_eq!(track.value(58., 58., 210., now, false), y);
        assert_eq!(
            track.value(58., 58., 210., now + Duration::from_millis(250), false),
            58.
        );
        assert_eq!(track.value(218., 58., 260., now, true), 218.);
    }
}
