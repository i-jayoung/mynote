//! Today's preview uses the task pane's dates, source keys and edit operations.
use super::*;
use gpui_component::{Icon, Sizable as _};
use gpui_kit_assets::IconName as I;

#[derive(Default)]
pub(super) struct Today {
    total: usize,
    done: usize,
    rows: Vec<Row>,
    slots: Vec<Pin>,
}

impl Today {
    pub(super) fn holding(previous: &Self) -> Self {
        Self {
            slots: previous.rows.iter().map(Row::pin).collect(),
            ..Self::default()
        }
    }

    // Count everything, but only retain the few entries that can be displayed.
    pub(super) fn include(&mut self, done: bool, row: impl FnOnce() -> Row) {
        const LIMIT: usize = 5;
        self.total += 1;
        self.done += usize::from(done);
        if !self.slots.is_empty() {
            let row = row();
            let pin = row.pin();
            if self.slots.contains(&pin) {
                self.rows.push(row);
                self.rows
                    .sort_by_key(|r| self.slots.iter().position(|p| *p == r.pin()));
            }
            return;
        }
        let i = if done {
            self.rows.len()
        } else {
            self.rows.partition_point(|r| !r.done)
        };
        if i < LIMIT {
            self.rows.insert(i, row());
            self.rows.truncate(LIMIT);
        }
    }
}

impl MyNoteApp {
    fn show_today_tasks(&mut self, w: &mut Window, c: &mut Context<Self>) {
        self.open_tasks(w, c);
        if self.view != "tasks" {
            return;
        }
        self.search_input.update(c, |s, c| s.set_value("", w, c));
        self.set_filter(5, c);
    }

    pub(in crate::ui) fn home_tasks(&self, c: &mut Context<Self>) -> AnyElement {
        let Some(day) = &self.todos.home else {
            return div().into_any_element();
        };
        let mut panel = v_flex().min_w(px(0.)).w_full().child(
            h_flex()
                .h(px(30.))
                .items_center()
                .justify_between()
                .child(
                    h_flex()
                        .id("home-tasks")
                        .pressable()
                        .gap(px(6.))
                        .items_center()
                        .text_size(px(14.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t::fg())
                        .hover(|s| s.text_color(t::amber()))
                        .on_click(c.listener(|a, _, w, c| a.show_today_tasks(w, c)))
                        .child("今日待办")
                        .when(day.total > 0, |s| {
                            s.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(t::teal())
                                    .child(format!("{}/{}", day.done, day.total)),
                            )
                        })
                        .child(Icon::new(I::ChevronRight).xsmall().text_color(t::fg3())),
                )
                .child(
                    h_flex()
                        .id("home-add-todo")
                        .size(px(26.))
                        .justify_center()
                        .items_center()
                        .rounded(px(6.))
                        .text_color(t::fg2())
                        .hover(|s| s.bg(t::bg4()).text_color(t::amber()))
                        .pressable()
                        .on_click(c.listener(|a, _, w, c| a.new_todo(String::new(), w, c)))
                        .child(Icon::new(I::Plus).size(px(16.))),
                ),
        );
        if day.total == 0 {
            let message = if self.todos.error.is_some() {
                "查看待办加载问题"
            } else if !self.todos.loaded || self.catalog_job.is_some() {
                "正在读取待办…"
            } else {
                "今天还没有待办"
            };
            return panel
                .child(
                    v_flex()
                        .mt(px(9.))
                        .gap(px(10.))
                        .p(px(16.))
                        .rounded(px(9.))
                        .bg(t::bg1())
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .items_center()
                                .text_color(t::fg2())
                                .text_size(px(13.))
                                .child(
                                    Icon::new(I::SquareCheck)
                                        .size(px(16.))
                                        .text_color(t::teal()),
                                )
                                .child(message),
                        )
                        .child(
                            div()
                                .id("home-first-todo")
                                .pressable()
                                .text_size(px(12.))
                                .text_color(t::amber())
                                .hover(|s| s.text_color(t::amber_hover()))
                                .on_click(c.listener(|a, _, w, c| a.new_todo(String::new(), w, c)))
                                .child("添加待办"),
                        ),
                )
                .into_any_element();
        }
        // The progress bar follows the same reversible ink as the checkboxes.
        let adjustment: f32 = day
            .rows
            .iter()
            .map(|r| self.todos.ink(r).completion() - u8::from(r.done) as f32)
            .sum();
        let ratio = ((day.done as f32 + adjustment) / day.total as f32).clamp(0., 1.);
        panel = panel.child(
            div()
                .mt(px(8.))
                .mb(px(9.))
                .h(px(3.))
                .w_full()
                .rounded(px(2.))
                .bg(t::bg4())
                .child(
                    div()
                        .h_full()
                        .w(gpui::relative(ratio))
                        .rounded(px(2.))
                        .bg(t::teal()),
                ),
        );
        for row in &day.rows {
            let ink = self.todos.ink(row);
            let check = row.clone();
            let click = row.clone();
            let key: SharedString = format!("home-task-{}", row.key).into();
            panel = panel.child(
                h_flex()
                    .id(key)
                    .w_full()
                    .h(px(39.))
                    .gap(px(9.))
                    .px(px(5.))
                    .items_center()
                    .rounded(px(7.))
                    .list_feedback(false)
                    .on_click(c.listener(move |a, _, w, c| {
                        if click.item.is_some() {
                            a.jump_task(&click.pin(), w, c)
                        } else {
                            a.click_todo(&click, false, w, c)
                        }
                    }))
                    .child(ink.checkbox().on_click(c.listener(move |a, _, w, c| {
                        c.stop_propagation();
                        a.on_tasks(
                            if check.done { "取消完成" } else { "完成" },
                            vec![check.clone()],
                            w,
                            c,
                        )
                    })))
                    .child(
                        ink.title(&row.text, t::fg())
                            .w(px(0.))
                            .min_w(px(0.))
                            .flex_1(),
                    )
                    .when(!row.done, |s| {
                        s.children(self.task_alarm_icon(&row.pin(), c))
                    }),
            );
        }
        if day.total > day.rows.len() {
            panel = panel.child(
                div()
                    .id("home-all-todos")
                    .pressable()
                    .mt(px(6.))
                    .text_size(px(12.))
                    .text_color(t::fg2())
                    .hover(|s| s.text_color(t::amber()))
                    .on_click(c.listener(|a, _, w, c| a.show_today_tasks(w, c)))
                    .child(format!("查看全部 {} 项", day.total)),
            );
        }
        panel.into_any_element()
    }
}
