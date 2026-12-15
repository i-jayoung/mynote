use super::helpers::Pressable as _;
use super::helpers::{FormInput, action_btn};
use super::*;
use gpui::{AnyElement, StatefulInteractiveElement};
use gpui_component::Sizable as _;
use gpui_component::scroll::ScrollableElement as _;
use std::ops::Range;

#[derive(Clone, Copy)]
enum Alignment {
    Default,
    Left,
    Center,
    Right,
}

struct Grid {
    rows: Vec<Vec<String>>,
    columns: Vec<(Alignment, usize)>,
}

fn cells(line: &str) -> Option<Vec<String>> {
    let inner = line.trim().strip_prefix('|')?.strip_suffix('|')?;
    let mut result = Vec::new();
    let mut start = 0;
    let mut escaped = false;
    for (index, letter) in inner.char_indices() {
        if letter == '|' && !escaped {
            result.push(inner[start..index].trim().to_owned());
            start = index + 1;
        }
        escaped = letter == '\\' && !escaped;
    }
    result.push(inner[start..].trim().to_owned());
    Some(result)
}

fn escape(value: &str) -> String {
    let mut result = String::new();
    let mut escaped = false;
    for letter in value.chars() {
        if letter == '|' && !escaped {
            result.push('\\');
        }
        escaped = letter == '\\' && !escaped;
        result.push(letter);
    }
    result
}

impl Grid {
    fn parse(source: &str) -> Option<Self> {
        let mut rows = source.lines().map(cells).collect::<Option<Vec<_>>>()?;
        if rows.len() < 2
            || rows.len() > 501
            || rows[0].len() > 48
            || rows.iter().any(|row| row.len() != rows[0].len())
        {
            return None;
        }
        let mut columns = Vec::new();
        for marker in rows.remove(1) {
            let left = marker.starts_with(':');
            let right = marker.ends_with(':');
            let core = marker.strip_prefix(':').unwrap_or(&marker);
            let core = core.strip_suffix(':').unwrap_or(core);
            if core.is_empty() || !core.chars().all(|value| value == '-') {
                return None;
            }
            columns.push((
                match (left, right) {
                    (false, false) => Alignment::Default,
                    (true, false) => Alignment::Left,
                    (false, true) => Alignment::Right,
                    (true, true) => Alignment::Center,
                },
                core.len().clamp(3, 48),
            ));
        }
        Some(Self { rows, columns })
    }

    fn render(&self) -> String {
        let mut lines = self
            .rows
            .iter()
            .map(|row| {
                let values = row
                    .iter()
                    .zip(&self.columns)
                    .map(|(text, (_, width))| format!("{:<width$}", escape(text)))
                    .collect::<Vec<_>>();
                format!("| {} |", values.join(" | "))
            })
            .collect::<Vec<_>>();
        let markers = self
            .columns
            .iter()
            .map(|(align, width)| {
                let rule = "-".repeat(*width);
                match align {
                    Alignment::Left => format!(":{rule}"),
                    Alignment::Right => format!("{rule}:"),
                    Alignment::Center => format!(":{rule}:"),
                    Alignment::Default => rule,
                }
            })
            .collect::<Vec<_>>();
        lines.insert(1, format!("| {} |", markers.join(" | ")));
        lines.join("\n")
    }

    fn paste(&mut self, row: usize, col: usize, text: &str) -> bool {
        let input = text
            .lines()
            .map(|line| line.split('\t').collect::<Vec<_>>())
            .collect::<Vec<_>>();
        let width = col + input.iter().map(Vec::len).max().unwrap_or_default();
        if input.is_empty() || row + input.len() > 500 || width > 48 {
            return false;
        }
        self.columns
            .resize(self.columns.len().max(width), (Alignment::Default, 3));
        self.rows
            .resize_with(self.rows.len().max(row + input.len()), Vec::new);
        for values in &mut self.rows {
            values.resize(self.columns.len(), String::new());
        }
        for (offset, values) in input.into_iter().enumerate() {
            for (index, cell) in values.into_iter().enumerate() {
                self.rows[row + offset][col + index] = escape(cell);
            }
        }
        true
    }
}

fn table_range(text: &str, cursor: usize) -> Option<Range<usize>> {
    let start = text.get(..cursor)?.rfind('\n').map_or(0, |index| index + 1);
    let mut first = start;
    while first > 0 {
        let previous = text[..first - 1].rfind('\n').map_or(0, |index| index + 1);
        if cells(&text[previous..first - 1]).is_none() {
            break;
        }
        first = previous;
    }
    let mut end = start;
    for line in text[start..].split_inclusive('\n') {
        if cells(line).is_none() {
            break;
        }
        end += line.len();
    }
    if end == start {
        return None;
    }
    Some(first..first + text[first..end].trim_end_matches(['\n', '\r']).len())
}

pub(super) struct Table {
    selection: Range<usize>,
    source: String,
    generation: usize,
    grid: Grid,
    row: usize,
    col: usize,
    input: Entity<InputState>,
}

impl Table {
    fn commit(&mut self, cx: &App) {
        self.grid.rows[self.row][self.col] = escape(&self.input.read(cx).value());
    }
    fn select(&mut self, row: usize, col: usize, window: &mut Window, cx: &mut Context<MyNoteApp>) {
        self.row = row;
        self.col = col;
        let text = self.grid.rows[row][col].clone();
        self.input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }
}

impl MyNoteApp {
    pub(super) fn open_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            self.flush_save_sync(cx);
        }
        if self.saving
            || self.is_trash_view()
            || self.is_active_note_locked()
            || self.active_note.is_none()
        {
            return;
        }
        let input = self.body_input.read(cx);
        let body = input.value();
        let Some((selection, grid)) = table_range(&body, input.cursor())
            .and_then(|range| Grid::parse(&body[range.clone()]).map(|grid| (range, grid)))
        else {
            self.show_toast("请把光标放入带首尾竖线的 Markdown 表格", false, cx);
            return;
        };
        let source = body[selection.clone()].to_owned();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("单元格内容"));
        let mut state = Table {
            selection,
            source,
            generation: self.note_switch_seq,
            grid,
            row: 0,
            col: 0,
            input,
        };
        state.select(0, 0, window, cx);
        self.table = Some(state);
        self.open_overlay(ActiveOverlay::Table, cx);
    }

    fn modify_table(&mut self, action: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = &mut self.table else { return };
        table.commit(cx);
        let grid = &mut table.grid;
        let (mut row, mut col) = (table.row, table.col);
        match action {
            0 if grid.rows.len() < 500 => {
                row += 1;
                grid.rows
                    .insert(row, vec![String::new(); grid.columns.len()]);
            }
            1 if row > 0 => {
                grid.rows.remove(row);
                row -= 1;
            }
            2 if grid.columns.len() < 48 => {
                col += 1;
                grid.columns.insert(col, (Alignment::Default, 3));
                for values in &mut grid.rows {
                    values.insert(col, String::new());
                }
            }
            3 if grid.columns.len() > 1 => {
                for values in &mut grid.rows {
                    values.remove(col);
                }
                grid.columns.remove(col);
                col = col.saturating_sub(1);
            }
            4 => grid.columns[col].0 = Alignment::Left,
            5 => grid.columns[col].0 = Alignment::Center,
            6 => grid.columns[col].0 = Alignment::Right,
            7 => grid.columns[col].1 = grid.columns[col].1.saturating_sub(3).max(3),
            8 => grid.columns[col].1 = (grid.columns[col].1 + 3).min(48),
            9 => {
                if !cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .is_some_and(|text| grid.paste(row, col, &text))
                {
                    self.show_toast("请复制文本，表格最多 500 行、48 列", false, cx);
                    return;
                }
            }
            _ => return,
        }
        table.select(row, col, window, cx);
    }

    fn apply_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = &mut self.table else { return };
        table.commit(cx);
        let selection = table.selection.clone();
        if table.generation != self.note_switch_seq
            || self.body_input.read(cx).value().get(selection.clone())
                != Some(table.source.as_str())
            || self.is_active_note_locked()
            || self.is_trash_view()
        {
            self.show_toast("原文已变化，请重新打开表格", false, cx);
            return;
        }
        let Some(table) = &self.table else { return };
        let text = table.grid.render();
        self.close_overlay(cx);
        self.body_input.update(cx, |input, cx| {
            input.set_selected_range(selection, cx);
            input.replace(text, window, cx);
            input.focus(window, cx);
        });
        self.on_editor_keystroke(false, true, cx);
        self.show_toast("已应用表格修改", false, cx);
    }

    pub(super) fn table_modal(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(table) = &self.table else {
            return div().into_any_element();
        };
        let size = window.viewport_size();
        let mut grid = v_flex()
            .id("table-grid")
            .flex_1()
            .min_h(px(0.))
            .pr(px(super::SCROLL_GUTTER))
            .pb(px(super::SCROLL_GUTTER))
            .overflow_scrollbar()
            .gap(px(3.));
        let grid_width = table
            .grid
            .columns
            .iter()
            .map(|(_, width)| 93. + *width as f32 * 6.)
            .sum::<f32>();
        for (row, values) in table.grid.rows.iter().enumerate() {
            let mut line = h_flex().w(px(grid_width)).gap(px(3.)).flex_shrink_0();
            for (col, text) in values.iter().enumerate() {
                let (align, width) = table.grid.columns[col];
                line = line.child(
                    div()
                        .id(("table-cell", row * 48 + col))
                        .flex_shrink_0()
                        .pressable()
                        .w(px(90. + width as f32 * 6.))
                        .h(px(30.))
                        .p(px(6.))
                        .rounded(px(4.))
                        .bg(t::bg3())
                        .when(row == 0, |cell| cell.text_color(t::amber()))
                        .when(matches!(align, Alignment::Center), |cell| {
                            cell.text_center()
                        })
                        .when(matches!(align, Alignment::Right), |cell| cell.text_right())
                        .when(row == table.row && col == table.col, |cell| {
                            cell.bg(t::amber_bg()).border_1().border_color(t::amber())
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(table) = &mut this.table {
                                table.commit(cx);
                                table.select(row, col, window, cx);
                            }
                        }))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(text.clone()),
                );
            }
            grid = grid.child(line);
        }
        v_flex()
            .w(px(850.).min(size.width - px(50.)))
            .h(px(510.).min(size.height - px(80.)))
            .rounded(px(10.))
            .p(px(16.))
            .gap(px(12.))
            .bg(t::bg2())
            .text_color(t::fg())
            .text_size(px(13.))
            .child(format!(
                "表格编辑   ·   第 {} 行，第 {} 列",
                table.row + 1,
                table.col + 1
            ))
            .child(
                h_flex().flex_wrap().gap(px(5.)).children(
                    [
                        "加行",
                        "删行",
                        "加列",
                        "删列",
                        "左对齐",
                        "居中",
                        "右对齐",
                        "收窄",
                        "加宽",
                        "粘贴区域",
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(index, label)| {
                        action_btn(("table-tool", index), label, false).on_click(cx.listener(
                            move |this, _, window, cx| this.modify_table(index, window, cx),
                        ))
                    }),
                ),
            )
            .child(FormInput::new(&table.input).small())
            .child(grid)
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        action_btn("cancel-table", "取消", false)
                            .on_click(cx.listener(|this, _, _, cx| this.close_overlay(cx))),
                    )
                    .child(
                        action_btn("apply-table", "应用到正文", true).on_click(
                            cx.listener(|this, _, window, cx| this.apply_table(window, cx)),
                        ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_paste_alignment_and_escaped_pipes_roundtrip() {
        let body = "前言\n| 名称 | 进度 |\n| :--- | ---: |\n| a\\|b | 10% |\n尾声";
        let range = table_range(body, body.find("进度").unwrap()).unwrap();
        let mut grid = Grid::parse(&body[range]).unwrap();
        assert_eq!(grid.rows[1][0], "a\\|b");
        assert!(grid.paste(1, 1, "80%\t项目|1\n100%\t完成"));
        let rendered = grid.render();
        let restored = Grid::parse(&rendered).unwrap();
        assert_eq!(restored.rows, grid.rows);
        assert!(matches!(restored.columns[1].0, Alignment::Right));
        assert!(Grid::parse("|a|b|\n|--|\n").is_none());
    }
}
