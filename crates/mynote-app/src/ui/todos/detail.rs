//! A transient view of an independent task. Resolve every action against the current store.
use super::*;

impl MyNoteApp {
    pub(in crate::ui) fn todo_detail(&self, c: &mut Context<Self>) -> Option<AnyElement> {
        if self.view != "tasks" || self.workspace.id().is_some() {
            return None;
        }
        let id = self.todos.detail.as_ref()?;
        let pin = Pin::Item(id.clone());
        let task = self.desktop_rows_for(std::slice::from_ref(&pin)).pop()?;
        let item = task.item.as_ref()?;
        let color = if task.done {
            t::teal()
        } else if task.date.is_some_and(|d| d < today()) {
            t::red()
        } else {
            t::amber()
        };
        let state = if task.done {
            "已完成"
        } else if task.date.is_some_and(|d| d < today()) {
            "已逾期"
        } else {
            "未完成"
        };
        let alarm = self.task_alarm_time(&pin);
        let pinned = self.workspace.todo.desktop.pins.contains(&pin);
        let action = |key: &'static str, label: &'static str, primary: bool| {
            let pin = pin.clone();
            action_btn(key, label, primary).on_click(c.listener(move |a, _, w, c| {
                let Some(row) = a.desktop_rows_for(std::slice::from_ref(&pin)).pop() else {
                    return;
                };
                if key == "detail-done" {
                    a.on_tasks(if row.done { "取消完成" } else { "完成" }, vec![row], w, c)
                } else if key == "detail-pin" {
                    let add = !a.workspace.todo.desktop.pins.contains(&pin);
                    a.update_task_pins(std::iter::once(pin.clone()), add, w, c);
                } else {
                    a.on_tasks(label, vec![row], w, c)
                }
            }))
        };
        let field = |icon: IconName, title: &'static str, value: String| {
            h_flex()
                .w_full()
                .min_w(px(0.))
                .items_center()
                .gap(px(10.))
                .py(px(11.))
                .child(Icon::new(icon).size(px(15.)).text_color(t::fg3()))
                .child(div().w(px(56.)).text_color(t::fg3()).child(title))
                .child(div().flex_1().min_w(px(0.)).truncate().child(value))
        };
        let mut fields = v_flex()
            .w_full()
            .px(px(16.))
            .py(px(4.))
            .rounded(px(12.))
            .border_1()
            .border_color(t::line())
            .bg(t::bg1())
            .child(
                field(IconName::Calendar, "日期", item.date.clone()).child(action(
                    "detail-date",
                    "修改日期",
                    false,
                )),
            );
        if !task.done {
            let alarm_pin = pin.clone();
            let alarm_button = if alarm.is_some() {
                "编辑提醒"
            } else {
                "设置提醒"
            };
            fields = fields.child(
                field(
                    IconName::AlarmClock,
                    "提醒",
                    alarm.unwrap_or_else(|| "未设置".into()),
                )
                .border_t_1()
                .border_color(t::line())
                .child(
                    action_btn("detail-alarm", alarm_button, false).on_click(c.listener(
                        move |a, _, w, c| {
                            a.open_reminders(
                                Some(crate::ui::reminders::Target::Task(alarm_pin.clone())),
                                w,
                                c,
                            )
                        },
                    )),
                ),
            );
        }
        let timestamp = |at| {
            mynote_core::clock::local_at(at)
                .map(|d| d.strftime("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_default()
        };
        let stamp = if let Some(done) = item.completed_at {
            format!("完成于 {}", timestamp(done))
        } else {
            format!("创建于 {}", timestamp(item.created_at))
        };
        let content = v_flex()
            .w_full()
            .max_w(px(700.))
            .min_w(px(0.))
            .gap(px(22.))
            .py(px(38.))
            .child(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .text_size(px(12.))
                    .text_color(t::fg3())
                    .child(Icon::new(IconName::SquareCheck).size(px(16.)))
                    .child("独立待办")
                    .child(div().flex_1())
                    .child(
                        div()
                            .px(px(10.))
                            .py(px(4.))
                            .rounded(px(7.))
                            .bg(color.opacity(0.1))
                            .text_color(color)
                            .child(state),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .text_size(px(22.))
                    .line_height(px(34.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(item.text.clone()),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(action(
                        "detail-done",
                        if task.done {
                            "取消完成"
                        } else {
                            "标记完成"
                        },
                        true,
                    ))
                    .child(action("detail-edit", "编辑", false))
                    .child(action(
                        "detail-pin",
                        if pinned {
                            "从桌面移除"
                        } else {
                            "钉到桌面"
                        },
                        false,
                    )),
            )
            .child(fields)
            .child(div().text_size(px(12.)).text_color(t::fg3()).child(stamp));
        let key = SharedString::from(format!("todo-details-{id}"));
        Some(
            div()
                .id(key.clone())
                .size_full()
                .min_w(px(0.))
                .min_h(px(0.))
                .overflow_y_scrollbar()
                .bg(t::bg2())
                .text_color(t::fg())
                .text_size(px(13.))
                .child(v_flex().items_center().w_full().px(px(24.)).child(content))
                .with_animation(key, crate::ui::motion::menu(), |s, p| {
                    s.opacity(0.5 + 0.5 * p)
                })
                .into_any_element(),
        )
    }
}
