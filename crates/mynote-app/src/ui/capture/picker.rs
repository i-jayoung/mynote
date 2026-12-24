use super::*;
use gpui_component::{input::Input, scroll::Scrollbar};
use std::ops::Range;

const ROW: f32 = 31.;
const VISIBLE: usize = 5;

fn panel_height(filtered: bool, count: usize) -> f32 {
    // Padding, divider, heading, gaps and an optional filter field.
    42. + if filtered { 36. } else { 0. } + count.clamp(1, VISIBLE) as f32 * ROW
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Tag,
    Folder,
    Note,
}
pub(super) struct Picker {
    kind: Kind,
    inline: Option<(Range<usize>, String)>,
    pub index: usize,
}

struct Choice {
    label: String,
    value: String,
    selected: bool,
}

fn token(text: &str, end: usize) -> Option<(Kind, Range<usize>, String)> {
    let prefix = text.get(..end)?;
    let start = prefix.rfind(['#', '@'])?;
    if prefix[..start].chars().next_back().is_some_and(|c| {
        c.is_ascii_alphanumeric() || matches!(c, '#' | '@' | '/' | '\\' | '_' | '.')
    }) {
        return None;
    }
    let query = &prefix[start + 1..];
    if query.chars().any(char::is_whitespace) {
        return None;
    }
    Some((
        if prefix.as_bytes()[start] == b'#' {
            Kind::Tag
        } else {
            Kind::Folder
        },
        start..end,
        query.to_owned(),
    ))
}

impl Capture {
    pub(super) fn resize_picker(&mut self, w: &Window, c: &App) {
        if self.picker.is_none() && self.picker_frames.is_none() {
            return;
        }
        let Some(native) = NativeCardWindow::from_window(w) else {
            return;
        };
        let Some(frame) = native.frame() else { return };
        let area = native.work_area();
        let mut base = frame;
        if let Some((closed, expanded)) = self.picker_frames {
            base = closed;
            // Keep a deliberate drag, but undo any shift caused by the screen edge.
            if (frame.x - expanded.x).abs() > 1. || (frame.y - expanded.y).abs() > 1. {
                base.x = frame.x;
                base.y = frame.y;
            }
        }
        let target = if let Some(p) = &self.picker {
            let extra = panel_height(p.inline.is_none(), self.choices(c).len());
            let next = DesktopRect {
                h: base.h + extra,
                ..base
            }
            .clamp_into(area, 8.);
            self.picker_frames = Some((base, next));
            next
        } else {
            self.picker_frames = None;
            base.clamp_into(area, 8.)
        };
        if (target.h - frame.h).abs() > 0.75 || (target.y - frame.y).abs() > 0.75 {
            native.set_frame(target);
            native.invalidate_shadow();
        }
    }

    pub(super) fn destination_hint(&self, c: &App) -> String {
        let plan = self.plan.borrow();
        match &plan.target {
            Destination::Todo => {
                if !plan.files.is_empty() {
                    return "待办只支持文字，请移除附件或改存笔记".into();
                }
                let count = self
                    .input
                    .read(c)
                    .value()
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .count();
                if count == 0 {
                    "每行一条，加入今日待办".into()
                } else {
                    format!("将添加 {count} 条今日待办")
                }
            }
            Destination::Today => "追加至今日笔记，自动标记时间".into(),
            Destination::Note(id) => {
                let Some(owner) = self.owner.upgrade() else {
                    return String::new();
                };
                let a = owner.read(c);
                let Some(n) = a.notes.iter().find(|n| &n.id == id) else {
                    return "找不到原笔记，请重新选择追加目标".into();
                };
                if n.encrypted && !a.backend.is_note_unlocked(id) {
                    return "目标已锁定，请先在主窗口解锁".into();
                }
                if n.encrypted && !plan.files.is_empty() {
                    return "加密笔记不支持追加附件".into();
                }
                let title = if n.title.trim().is_empty() {
                    "无标题"
                } else {
                    &n.title
                };
                format!("追加至「{title}」 · {}", a.folder_names.label(&n.folder))
            }
            _ if !plan.files.is_empty() && self.input.read(c).value().trim().is_empty() => {
                "将使用首个附件名作为标题".into()
            }
            _ => "新建笔记，首行作为标题".into(),
        }
    }

    pub(super) fn inline_picker(&mut self, c: &mut Context<Self>) {
        let input = self.input.read(c);
        if input.is_composing() {
            return;
        }
        let range = input.selected_range();
        let trigger = if range.is_empty() {
            token(&input.value(), range.end)
        } else {
            None
        };
        self.picker = trigger.map(|(kind, range, q)| Picker {
            kind,
            inline: Some((range, q)),
            index: 0,
        });
        self.scroll.set_offset(Default::default());
    }

    pub(super) fn show_picker(&mut self, kind: Kind, w: &mut Window, c: &mut Context<Self>) {
        if self.picker.as_ref().is_some_and(|p| p.kind == kind) {
            self.close_picker(w, c);
            return;
        }
        self.error = None;
        self.scroll.set_offset(Default::default());
        self.filter.update(c, |i, c| {
            i.set_value("", w, c);
            i.focus(w, c);
        });
        self.picker = Some(Picker {
            kind,
            inline: None,
            index: 0,
        });
        self.resize_picker(w, c);
        c.notify();
    }

    pub(super) fn close_picker(&mut self, w: &mut Window, c: &mut Context<Self>) {
        self.picker = None;
        self.resize_picker(w, c);
        self.input.update(c, |i, c| i.focus(w, c));
        c.notify();
    }

    #[cfg(all(test, windows))]
    pub(super) fn folder_choices(&self, c: &App) -> Vec<String> {
        self.choices(c).into_iter().map(|r| r.value).collect()
    }

    #[cfg(all(test, windows))]
    pub(super) fn has_results(&self, c: &App) -> bool {
        !self.choices(c).is_empty()
    }

    fn choices(&self, c: &App) -> Vec<Choice> {
        let Some(p) = &self.picker else { return vec![] };
        let Some(owner) = self.owner.upgrade() else {
            return vec![];
        };
        let a = owner.read(c);
        let plan = self.plan.borrow();
        let query = p.inline.as_ref().map_or_else(
            || self.filter.read(c).value().trim().to_string(),
            |(_, q)| q.clone(),
        );
        let needle = query.to_lowercase();
        let matches = |name: &str| needle.is_empty() || name.to_lowercase().contains(&needle);
        let mut rows = vec![];
        match p.kind {
            Kind::Tag => {
                let selected = |name: &str| plan.tags.iter().any(|s| s.eq_ignore_ascii_case(name));
                let mut labels = a.tags.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
                for tag in &plan.tags {
                    if !labels.contains(tag) {
                        labels.push(tag.clone());
                    }
                }
                if !query.is_empty() && !labels.iter().any(|s| s.eq_ignore_ascii_case(&query)) {
                    rows.push(Choice {
                        label: format!("新建标签  #{query}"),
                        value: query,
                        selected: false,
                    });
                }
                for name in labels.into_iter().filter(|s| matches(s)) {
                    rows.push(Choice {
                        selected: selected(&name),
                        label: format!("#{name}"),
                        value: name,
                    });
                }
            }
            Kind::Folder => {
                // Share the sidebar's sibling order, but keep collapsed descendants searchable.
                let ordered = a.ordered_folders();
                let root = a.folder_names.root();
                if !ordered.iter().any(|f| f.path == root) && matches("默认文件夹") {
                    rows.push(Choice {
                        label: "默认文件夹".into(),
                        value: String::new(),
                        selected: plan.target == Destination::New,
                    });
                }
                for f in ordered {
                    let label = a.folder_names.label(&f.path);
                    if f.path.is_empty() || (!matches(&label) && !matches(&f.path)) {
                        continue;
                    }
                    let default = f.path == root;
                    rows.push(Choice {
                        selected: (default && plan.target == Destination::New)
                            || matches!(&plan.target,Destination::Folder(s) if s==&f.path),
                        label,
                        value: if default { String::new() } else { f.path },
                    });
                }
            }
            Kind::Note => {
                for n in &a.notes {
                    if !matches(&n.title)
                        && !matches(&n.folder)
                        && !matches(&a.folder_names.label(&n.folder))
                    {
                        continue;
                    }
                    let title = if n.title.is_empty() {
                        "无标题"
                    } else {
                        n.title.as_str()
                    };
                    let lock = if n.encrypted && !a.backend.is_note_unlocked(&n.id) {
                        " · 需解锁"
                    } else {
                        ""
                    };
                    rows.push(Choice {
                        label: format!("{}  ·  {}{}", title, a.folder_names.label(&n.folder), lock),
                        value: n.id.clone(),
                        selected: matches!(&plan.target,Destination::Note(id) if id==&n.id),
                    });
                }
            }
        }
        rows
    }

    fn choose(&mut self, value: String, w: &mut Window, c: &mut Context<Self>) {
        let Some(picker) = self.picker.take() else {
            return;
        };
        if let Some((range, q)) = picker.inline {
            let input = self.input.read(c);
            if token(&input.value(), input.selected_range().end)
                != Some((picker.kind, range.clone(), q))
            {
                self.close_picker(w, c);
                return;
            }
            self.input.update(c, |i, c| {
                i.set_selected_range(range, c);
                i.replace("", w, c);
            });
        }
        let mut plan = self.plan.borrow_mut();
        match picker.kind {
            Kind::Tag => {
                if let Some(idx) = plan
                    .tags
                    .iter()
                    .position(|t| t.eq_ignore_ascii_case(&value))
                {
                    plan.tags.remove(idx);
                } else {
                    plan.tags.push(value);
                }
            }
            Kind::Folder => {
                plan.target = if value.is_empty() {
                    Destination::New
                } else {
                    Destination::Folder(value)
                }
            }
            Kind::Note => plan.target = Destination::Note(value),
        }
        drop(plan);
        self.error = None;
        self.close_picker(w, c);
    }

    pub(super) fn picker_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        c: &mut Context<Self>,
    ) -> bool {
        if self.picker.is_none()
            || self.filter.read(c).is_composing()
            || e.keystroke.modifiers != gpui::Modifiers::default()
        {
            return false;
        }
        let key = e.keystroke.key.as_str();
        if key == "escape" {
            self.close_picker(w, c);
            return true;
        }
        if matches!(key, "left" | "right" | "home" | "end")
            && self.picker.as_ref().is_some_and(|p| p.inline.is_some())
        {
            self.close_picker(w, c);
            return false;
        }
        if !matches!(key, "up" | "down" | "enter") {
            return false;
        }
        let rows = self.choices(c);
        if rows.is_empty() {
            return true;
        }
        let p = self.picker.as_mut().unwrap();
        let index = p.index.min(rows.len() - 1);
        if key == "enter" {
            self.choose(rows[index].value.clone(), w, c);
        } else {
            p.index = if key == "up" {
                (index + rows.len() - 1) % rows.len()
            } else {
                (index + 1) % rows.len()
            };
            let top = -f32::from(self.scroll.offset().y);
            let start = p.index as f32 * ROW;
            let min = (start + ROW - VISIBLE as f32 * ROW).max(0.);
            self.scroll
                .set_offset(point(px(0.), px(-top.clamp(min, start))));
            c.notify();
        }
        true
    }

    pub(super) fn picker_panel(&self, c: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let p = self.picker.as_ref()?;
        let title = match p.kind {
            Kind::Folder => "存入文件夹",
            Kind::Tag => "选择或新建标签",
            Kind::Note => "追加到已有笔记",
        };
        let rows = self.choices(c);
        let count = rows.len();
        let height = px(count.clamp(1, VISIBLE) as f32 * ROW);
        let scroll = &self.scroll;
        let start = ((-f32::from(scroll.offset().y) / ROW) as usize)
            .min(count.saturating_sub(VISIBLE))
            .saturating_sub(2);
        let end = (start + VISIBLE + 5).min(count);
        let mut list = v_flex()
            .id("capture-choices")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .when(count > VISIBLE, |d| d.pr(px(10.)));
        if rows.is_empty() {
            list = list.child(
                div()
                    .px(px(9.))
                    .py(px(7.))
                    .text_color(t::fg3())
                    .child("没有匹配项"),
            );
        }
        // Preserve the scroll extent without mounting the whole vault as clickable rows.
        let spacer = |n: usize| div().h(px(n as f32 * ROW)).flex_shrink_0();
        list = list.child(spacer(start));
        for (idx, row) in rows.into_iter().enumerate().take(end).skip(start) {
            list = list.child(
                h_flex()
                    .id(("capture-choice", idx))
                    .h(px(ROW))
                    .px(px(9.))
                    .flex_shrink_0()
                    .items_center()
                    .rounded(px(5.))
                    .pressable()
                    .gap(px(6.))
                    .when(idx == p.index, |d| {
                        d.bg(t::amber_bg()).text_color(t::amber())
                    })
                    .when(idx != p.index, |d| d.hover(|d| d.bg(t::bg4())))
                    .child(div().min_w(px(0.)).flex_1().truncate().child(row.label))
                    .when(row.selected, |d| {
                        d.child(Icon::new(I::Check).small().text_color(t::teal()))
                    })
                    .on_click(c.listener(move |v, _, w, c| v.choose(row.value.clone(), w, c))),
            );
        }
        list = list.child(spacer(count - end));
        let panel = v_flex()
            .id("capture-picker")
            .w_full()
            .h(px(panel_height(p.inline.is_none(), count)))
            .flex_shrink_0()
            .p(px(7.))
            .gap(px(4.))
            .border_t_1()
            .border_color(t::line2())
            .bg(t::bg1())
            .text_size(px(12.5))
            .text_color(t::fg())
            .child(
                h_flex()
                    .px(px(8.))
                    .h(px(23.))
                    .items_center()
                    .justify_between()
                    .text_color(t::fg2())
                    .child(title)
                    .child(
                        div()
                            .text_size(px(11.))
                            .child("↑ ↓ 选择   ↵ 确认   Esc 收起列表"),
                    ),
            )
            .when(p.inline.is_none(), |d| {
                d.child(Input::new(&self.filter).h(px(32.)))
            })
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(height)
                    .child(list)
                    .child(Scrollbar::vertical(scroll)),
            );
        Some(if c.reduce_motion() {
            panel.into_any_element()
        } else {
            panel
                .with_animation(
                    "capture-picker-in",
                    Animation::new(Duration::from_millis(crate::ui::motion::MENU))
                        .with_easing(ease_out_cubic),
                    |s, p| s.relative().top(px(-4. * (1. - p))).opacity(0.5 + 0.5 * p),
                )
                .into_any_element()
        })
    }

    pub(super) fn footer(&self, c: &mut Context<Self>) -> impl IntoElement + use<> {
        let plan = self.plan.borrow();
        let target = &plan.target;
        let disabled = (self.input.read(c).value().trim().is_empty() && plan.files.is_empty())
            || self.importing;
        let (icon, label, action) = match target {
            Destination::New => (I::Folder, "默认文件夹".to_owned(), "保存笔记"),
            Destination::Folder(name) => (
                I::Folder,
                self.owner
                    .upgrade()
                    .map_or_else(|| name.clone(), |a| a.read(c).folder_names.label(name)),
                "保存笔记",
            ),
            Destination::Note(id) => {
                let label = self
                    .owner
                    .upgrade()
                    .and_then(|a| {
                        a.read(c).notes.iter().find(|n| &n.id == id).map(|n| {
                            if n.title.trim().is_empty() {
                                "无标题".to_owned()
                            } else {
                                n.title.clone()
                            }
                        })
                    })
                    .unwrap_or_else(|| "重新选择笔记".to_owned());
                (I::FileText, label, "确认追加")
            }
            Destination::Today => (I::CalendarDays, "今日笔记".into(), "确认追加"),
            Destination::Todo => (I::SquareCheck, "今日待办".into(), "添加待办"),
        };
        let mut chips = h_flex()
            .id("capture-chips")
            .w_full()
            .overflow_x_scroll()
            .gap(px(6.))
            .px(px(14.))
            .pb(px(8.));
        for (index, (label, file)) in plan
            .tags
            .iter()
            .map(|t| (format!("#{t}"), false))
            .chain(plan.files.iter().map(|f| (f.name.clone(), true)))
            .enumerate()
        {
            let ix = if file { index - plan.tags.len() } else { index };
            chips = chips.child(
                h_flex()
                    .id(("capture-chip", index))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .h(px(25.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .pressable()
                    .bg(t::bg3())
                    .text_color(if file { t::fg2() } else { t::teal() })
                    .hover(|d| d.bg(t::bg4()))
                    .when(file, |d| d.child(Icon::new(I::Paperclip).xsmall()))
                    .child(div().max_w(px(150.)).truncate().child(label))
                    .child(Icon::new(I::X).xsmall())
                    .on_click(c.listener(move |v, _, _, c| {
                        let mut plan = v.plan.borrow_mut();
                        if file {
                            plan.files.remove(ix);
                        } else {
                            plan.tags.remove(ix);
                        }
                        v.error = None;
                        c.notify();
                    })),
            );
        }
        let tool = |id: &'static str, icon: I, label: String| {
            h_flex()
                .id(id)
                .h(px(30.))
                .px(px(7.))
                .rounded(px(6.))
                .flex_shrink_0()
                .gap(px(5.))
                .items_center()
                .text_size(px(12.5))
                .text_color(t::fg2())
                .pressable()
                .hover(|d| d.bg(t::bg3()).text_color(t::fg()))
                .child(Icon::new(icon).small())
                .when(!label.is_empty(), |d| {
                    d.child(div().min_w(px(0.)).truncate().child(label))
                })
        };
        v_flex()
            .w_full()
            .flex_shrink_0()
            .when(!plan.tags.is_empty() || !plan.files.is_empty(), |d| {
                d.child(chips)
            })
            .child(
                h_flex()
                    .w_full()
                    .h(px(54.))
                    .px(px(12.))
                    .items_center()
                    .gap(px(3.))
                    .bg(t::bg1())
                    .border_t_1()
                    .border_color(t::line2())
                    .child(
                        tool("capture-folder", icon, label)
                            .flex_1()
                            .min_w(px(0.))
                            .text_color(t::amber())
                            .child(Icon::new(I::ChevronDown).xsmall())
                            .on_click(c.listener(|v, _, w, c| v.show_picker(Kind::Folder, w, c))),
                    )
                    .child(
                        tool("capture-tags", I::Tag, "标签".into())
                            .on_click(c.listener(|v, _, w, c| v.show_picker(Kind::Tag, w, c))),
                    )
                    .child(
                        tool(
                            "capture-attach",
                            I::Paperclip,
                            if self.importing {
                                "读取中".into()
                            } else {
                                "附件".into()
                            },
                        )
                        .on_click(c.listener(|v, _, w, c| v.import(None, w, c))),
                    )
                    .child(div().h(px(16.)).w(px(1.)).mx(px(4.)).bg(t::line2()))
                    .child(
                        tool("capture-note", I::Files, "追加".into())
                            .when(matches!(target, Destination::Note(_)), |d| {
                                d.text_color(t::amber())
                            })
                            .on_click(c.listener(|v, _, w, c| v.show_picker(Kind::Note, w, c))),
                    )
                    .child(
                        tool("capture-task", I::SquareCheck, "待办".into())
                            .when(matches!(target, Destination::Todo), |d| {
                                d.text_color(t::amber()).bg(t::amber_bg())
                            })
                            .on_click(c.listener(|v, _, w, c| {
                                let mut plan = v.plan.borrow_mut();
                                plan.target = if matches!(plan.target, Destination::Todo) {
                                    v.before_todo.take().unwrap_or_default()
                                } else {
                                    v.before_todo = Some(plan.target.clone());
                                    Destination::Todo
                                };
                                drop(plan);
                                v.error = None;
                                v.close_picker(w, c);
                            })),
                    )
                    .when(!matches!(target, Destination::Today), |d| {
                        d.child(
                            tool("capture-today", I::CalendarDays, "今日".into())
                                .on_click(c.listener(|v, _, w, c| v.save(true, w, c))),
                        )
                    })
                    .child(
                        action_btn("capture-save", action, true)
                            .ml(px(5.))
                            .h(px(30.))
                            .py(px(0.))
                            .flex()
                            .items_center()
                            .when(disabled, |d| d.opacity(0.5))
                            .on_click(c.listener(|v, _, w, c| v.save(false, w, c))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inline_tokens_respect_utf8_and_ignore_emails() {
        for (s, kind) in [("采购 #客户", Kind::Tag), ("资料@代购", Kind::Folder)] {
            let (found, r, q) = token(s, s.len()).unwrap();
            assert!(found == kind);
            assert_eq!(&s[r][1..], q);
        }
        for s in [
            "## 标题",
            "me@example.com",
            "https://example.org/#anchor",
            "test#123",
        ] {
            assert!(token(s, s.len()).is_none());
        }
    }
}
