//! An inline command menu owned by the editor that received the slash.
use super::helpers::Pressable as _;
use super::*;
use gpui::{AnyElement, MouseButton, StatefulInteractiveElement};
use gpui_component::scroll::Scrollbar;
use std::ops::Range;

const ROW: f32 = 34.;
const COMMANDS: [(&str, &str, &str); 15] = [
    ("一级标题", "h1 heading 标题1", "# "),
    ("二级标题", "h2 heading 标题2", "## "),
    ("三级标题", "h3 heading 标题3", "### "),
    ("待办事项", "todo task 复选框", "- [ ] "),
    ("无序列表", "list ul", "- "),
    ("有序列表", "list ol", "1. "),
    ("引用", "quote", "> "),
    ("分隔线", "divider hr", "---\n"),
    ("代码块", "code", "```\n¦\n```"),
    (
        "表格",
        "table",
        "| ¦列一 | 列二 |\n| --- | --- |\n|  |  |\n",
    ),
    ("添加附件", "file image 图片", ""),
    ("关联笔记", "wiki link 链接", ""),
    ("插入模板", "template", ""),
    ("今天日期", "date today", "%Y-%m-%d"),
    ("当前时间", "time", "%H:%M"),
];

#[derive(Default)]
pub(super) struct Slash {
    source: Option<(gpui::EntityId, Range<usize>, String, bool)>,
    page: usize,
    index: usize,
    scroll: ScrollHandle,
}
fn trigger(text: &str, pos: usize) -> Option<(Range<usize>, String)> {
    let before = text.get(..pos)?;
    let line = before.split('\n').next_back()?.trim_start();
    let term = line.strip_prefix('/')?;
    if term.len() > 60
        || term.contains(['/', '\\', ':', ' '])
        || !text.get(pos..)?.split('\n').next()?.trim().is_empty()
    {
        return None;
    }
    let start = pos - line.len();
    let mut fence = None;
    for l in before[..start].lines() {
        let s = l.trim_start();
        if let Some((ch, n)) = fence {
            if s.chars().take_while(|&c| c == ch).count() >= n
                && s.trim_start_matches(ch).trim().is_empty()
            {
                fence = None
            }
        } else if s.starts_with("```") || s.starts_with("~~~") {
            let ch = s.chars().next()?;
            fence = Some((ch, s.chars().take_while(|&c| c == ch).count()));
        }
    }
    fence.is_none().then(|| (start..pos, term.to_lowercase()))
}
impl MyNoteApp {
    pub(super) fn follow_slash(
        &mut self,
        input: &Entity<TextareaState>,
        side: bool,
        c: &mut Context<Self>,
    ) {
        let i = input.read(c);
        let src = trigger(&i.value(), i.cursor()).map(|(r, q)| (input.entity_id(), r, q, side));
        if src.is_some() || self.slash.source.is_some() {
            self.slash = Slash {
                source: src,
                ..Default::default()
            };
            c.notify();
        }
    }
    fn slash_input(&self, w: &Window, c: &App) -> Option<Entity<TextareaState>> {
        let (id, range, _, side) = self.slash.source.as_ref()?;
        if self.overlay != ActiveOverlay::None
            || self.guard.locked
            || self.is_trash_view()
            || self.is_active_note_locked()
            || self.active_note.is_none()
        {
            return None;
        }
        let input = if *side {
            self.asset_side()?.1
        } else {
            &self.body_input
        };
        let i = input.read(c);
        (*id == input.entity_id()
            && i.cursor() == range.end
            && i.selected_range().is_empty()
            && !i.is_composing()
            && i.focus_handle(c).is_focused(w))
        .then(|| input.clone())
    }
    fn slash_rows(&self) -> Vec<(usize, String)> {
        let Some((_, _, q, side)) = &self.slash.source else {
            return vec![];
        };
        if self.slash.page != 0 {
            let source = if *side {
                self.asset_side().map(|(n, _)| n)
            } else {
                self.active_note.as_ref()
            };
            return self
                .notes
                .iter()
                .enumerate()
                .filter(|(_, n)| {
                    if self.slash.page == 12 {
                        n.folder == "模板" && !n.encrypted
                    } else {
                        source.is_some_and(|note| note.id != n.id)
                    }
                })
                .map(|(i, n)| {
                    (
                        i,
                        format!("{}  ·  {}", n.title, self.folder_names.label(&n.folder)),
                    )
                })
                .collect();
        }
        COMMANDS
            .iter()
            .enumerate()
            .filter(|(_, (name, alias, _))| name.contains(q) || alias.contains(q))
            .map(|(i, (name, _, _))| (i, (*name).into()))
            .collect()
    }
    pub(super) fn run_slash(&mut self, idx: usize, w: &mut Window, c: &mut Context<Self>) {
        let Some(input) = self.slash_input(w, c) else {
            return;
        };
        let Some((cmd, _)) = self.slash_rows().get(idx).cloned() else {
            return;
        };
        let (_, range, query, side) = self.slash.source.clone().unwrap();
        if trigger(&input.read(c).value(), range.end) != Some((range.clone(), query)) {
            return;
        }
        let page = self.slash.page;
        if page == 0 && matches!(cmd, 11 | 12) {
            self.slash.page = cmd;
            self.slash.index = 0;
            self.slash.scroll.set_offset(Default::default());
            if self.slash_rows().is_empty() {
                self.slash.page = 0;
                self.show_toast(
                    if cmd == 12 {
                        "请先在「模板」文件夹添加模板"
                    } else {
                        "没有其他笔记可关联"
                    },
                    false,
                    c,
                )
            }
            c.notify();
            return;
        }
        let now = mynote_core::clock::local_now();
        let mut caret = None;
        let insert = if page == 11 {
            knowledge::format_wiki_link(&knowledge::wiki_path(&self.notes[cmd]), None)
        } else if page == 12 {
            let Some(n) = self.search.cached(&self.notes[cmd].id) else {
                self.show_toast("模板暂不可用", false, c);
                return;
            };
            let title = if side {
                &self.asset_side().unwrap().0.title
            } else {
                &self.active_note.as_ref().unwrap().title
            };
            let (s, p) = mynote_core::knowledge::template(&n.body, title, now);
            caret = p;
            s
        } else if cmd >= 13 {
            now.strftime(COMMANDS[cmd].2).to_string()
        } else {
            let pattern = COMMANDS[cmd].2;
            caret = pattern.find('¦');
            pattern.replace('¦', "")
        };
        let attach = page == 0 && cmd == 10;
        if attach
            && if side {
                self.asset_side().unwrap().0.encrypted
            } else {
                self.active_note.as_ref().unwrap().encrypted
            }
        {
            self.show_toast("单篇加密笔记不能添加独立附件", false, c);
            return;
        }
        self.slash = Default::default();
        input.update(c, |i, c| {
            i.set_selected_range(range.clone(), c);
            i.insert(insert, w, c);
            if let Some(pos) = caret {
                let pos = range.start + pos;
                i.set_selected_range(pos..pos, c)
            }
            i.focus(w, c)
        });
        if attach {
            self.attach_files(None, side, w, c)
        }
        c.notify()
    }
    pub(super) fn slash_key(
        &mut self,
        ev: &KeyDownEvent,
        w: &mut Window,
        c: &mut Context<Self>,
    ) -> bool {
        if self.slash_input(w, c).is_none() || ev.keystroke.modifiers != Default::default() {
            return false;
        }
        let n = self.slash_rows().len();
        if n == 0 {
            return false;
        }
        let k = self.slash.index.min(n - 1);
        match ev.keystroke.key.as_str() {
            "escape" => self.slash = Default::default(),
            "enter" | "tab" => self.run_slash(k, w, c),
            "up" | "down" => {
                let next = if ev.keystroke.key == "up" {
                    (k + n - 1) % n
                } else {
                    (k + 1) % n
                };
                self.slash.index = next;
                let y = next as f32 * ROW;
                let top =
                    (-f32::from(self.slash.scroll.offset().y)).clamp((y - 5. * ROW).max(0.), y);
                self.slash.scroll.set_offset(gpui::point(px(0.), px(-top)));
            }
            _ => return false,
        }
        c.notify();
        true
    }
    pub(super) fn slash_popup(&self, w: &Window, c: &mut Context<Self>) -> Option<AnyElement> {
        let input = self.slash_input(w, c)?;
        let i = input.read(c);
        let rows = self.slash_rows();
        if rows.is_empty() {
            return None;
        }
        let pos = i.cursor();
        let b = i.range_to_bounds(&(pos..pos))?;
        let clip = i.prepaint_caret_geometry()?.input_bounds();
        if b.top() > clip.bottom() || b.bottom() < clip.top() {
            return None;
        }
        let height = px(rows.len().min(6) as f32 * ROW);
        let size = w.viewport_size();
        let x = b.left().min(size.width - px(284.)).max(px(8.));
        let y = if b.bottom() + height + px(54.) < size.height {
            b.bottom() + px(6.)
        } else {
            (b.top() - height - px(50.)).max(px(4.))
        };
        let scroll = &self.slash.scroll;
        let first = ((-f32::from(scroll.offset().y) / ROW) as usize)
            .min(rows.len().saturating_sub(6))
            .saturating_sub(2);
        let end = (first + 10).min(rows.len());
        let spacer = |n: usize| div().flex_shrink_0().h(px(n as f32 * ROW));
        let mut list = v_flex()
            .id("slash-list")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .pr(px(8.))
            .child(spacer(first));
        for (j, (_, name)) in rows.iter().enumerate().take(end).skip(first) {
            list = list.child(
                h_flex()
                    .id(("slash-command", j))
                    .items_center()
                    .h(px(ROW))
                    .flex_shrink_0()
                    .px(px(9.))
                    .rounded(px(6.))
                    .pressable()
                    .when(j == self.slash.index, |s| {
                        s.bg(t::amber_bg()).text_color(t::amber())
                    })
                    .hover(|s| s.bg(t::bg4()))
                    .on_mouse_down(
                        MouseButton::Left,
                        c.listener(move |a, _, w, c| {
                            w.prevent_default();
                            c.stop_propagation();
                            a.run_slash(j, w, c)
                        }),
                    )
                    .child(div().flex_1().truncate().child(name.clone()))
                    .when(j == self.slash.index, |s| s.child("↵")),
            );
        }
        let panel = v_flex()
            .id("slash-box")
            .absolute()
            .left(x)
            .top(y)
            .w(px(274.))
            .rounded(px(10.))
            .p(px(6.))
            .occlude()
            .shadow_lg()
            .bg(t::bg2())
            .border_1()
            .border_color(t::line2())
            .text_size(px(13.))
            .text_color(t::fg())
            .on_mouse_down_out(c.listener(|a, _, _, c| {
                a.slash = Default::default();
                c.notify()
            }))
            .child(
                h_flex()
                    .h(px(28.))
                    .items_center()
                    .justify_between()
                    .px(px(8.))
                    .text_size(px(11.))
                    .text_color(t::fg3())
                    .child(match self.slash.page {
                        11 => "关联笔记",
                        12 => "插入模板",
                        _ => "斜杠命令",
                    })
                    .child("↑ ↓ 选择    Esc 取消"),
            )
            .child(
                div()
                    .relative()
                    .h(height)
                    .child(list.child(spacer(rows.len() - end)))
                    .when(rows.len() > 6, |s| s.child(Scrollbar::vertical(scroll))),
            );
        Some(
            deferred(panel.with_animation("slash-open", motion::menu(), |p, t| p.opacity(t)))
                .with_priority(5)
                .into_any_element(),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_independent_slashes_outside_code() {
        for s in ["正文/", "https://a", "/usr/bin", "  ~~~md\n/表格", "```\n/"] {
            assert!(trigger(s, s.len()).is_none())
        }
        let s = "正文\n  /表格";
        assert_eq!(trigger(s, s.len()), Some((9..s.len(), "表格".into())));
        assert!(trigger("/abc", 1).is_none())
    }
}
