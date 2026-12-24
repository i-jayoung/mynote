use super::*;
use crate::ui::helpers::{fmt_rel_time, kbd_chip, kbd_chip_width};
use gpui_component::IconName;
impl MyNoteApp {
    fn home_templates(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut content = h_flex()
            .flex_wrap()
            .gap(px(8.))
            .w_full()
            .rounded(px(10.))
            .bg(t::bg1())
            .p(px(12.));
        for (index, note) in self
            .notes
            .iter()
            .filter(|note| note.archived_at.is_none() && !note.encrypted && note.folder == "模板")
            .enumerate()
        {
            let id = note.id.clone();
            content =
                content.child(
                    div()
                        .id(("user-template", index))
                        .pressable()
                        .p(px(6.))
                        .text_color(t::amber())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_template(&id, window, cx)
                        }))
                        .child(note.title.clone()),
                );
        }
        for (index, (title, headings)) in [
            ("会议纪要", "参会人员|讨论事项|会议结论|行动项"),
            ("项目规划", "目标|里程碑|风险|下一步"),
            ("读书笔记", "书目信息|摘录|思考"),
            ("技术文档", "背景|设计|验证"),
            ("周报总结", "本周完成|问题|下周计划"),
            ("问题排查", "现象|复现步骤|原因|修复与验证"),
        ]
        .into_iter()
        .enumerate()
        {
            content = content.child(action_btn(("template", index), title, false).on_click(
                cx.listener(move |this, _, window, cx| {
                    let body = headings
                        .split('|')
                        .map(|heading| format!("## {heading}\n\n"))
                        .collect::<String>();
                    this.tab_ui.templates = false;
                    this.create_new_note(Some(title.into()), Some(body), None, window, cx);
                }),
            ));
        }
        content.into_any_element()
    }
}

fn quick_action(
    width: f32,
    id: &'static str,
    title: &'static str,
    icon: Symbol,
    primary: bool,
) -> gpui::Stateful<gpui::Div> {
    h_flex()
        .id(id)
        .h(px(34.))
        .px(px(12.))
        .when(width < 450., |d| {
            let columns = if width >= 256. { 2. } else { 1. };
            d.w(px(((width + 9.) / columns).floor() - 9.)).px(px(4.))
        })
        .gap(px(6.))
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .flex_shrink_0()
        .whitespace_nowrap()
        .text_size(px(13.))
        .pressable()
        .when(primary, |s| {
            s.bg(t::amber())
                .text_color(t::bg0())
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .hover(|s| s.bg(t::amber_hover()))
                .active(|s| s.bg(t::amber_active()))
        })
        .when(!primary, |s| {
            s.bg(t::bg3()).text_color(t::fg()).hover(|s| s.bg(t::bg4()))
        })
        .child(Icon::new(icon).size(px(15.)))
        .child(title)
}

fn heading(id: &'static str, title: &'static str) -> gpui::Stateful<gpui::Div> {
    h_flex()
        .id(id)
        .gap(px(5.))
        .items_center()
        .h(px(30.))
        .pressable()
        .text_color(t::fg())
        .text_size(px(14.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .hover(|s| s.text_color(t::amber()))
        .child(title)
        .child(
            Icon::new(Symbol::ChevronRight)
                .xsmall()
                .text_color(t::fg3()),
        )
}

impl MyNoteApp {
    fn home_header(&self, width: f32, w: &Window, c: &mut Context<Self>) -> AnyElement {
        let day = mynote_core::clock::local_now().date();
        let weekday = ["一", "二", "三", "四", "五", "六", "日"]
            [day.weekday().to_monday_zero_offset() as usize];
        let date = format!("{}月{}日   星期{}", day.month(), day.day(), weekday);
        let shortcut = mynote_core::format_shortcut_display(&self.config.shortcuts.open_palette);
        let show_hint = !shortcut.is_empty() && width > kbd_chip_width(w, &shortcut) + 240.;
        let mut header = v_flex()
            .w_full()
            .gap(px(14.))
            .child(
                h_flex()
                    .w_full()
                    .items_end()
                    .justify_between()
                    .child(
                        v_flex()
                            .min_w(px(0.))
                            .gap(px(7.))
                            .pb(px(4.))
                            .child(
                                h_flex()
                                    .id("calendar")
                                    .items_center()
                                    .gap(px(6.))
                                    .h(px(24.))
                                    .pressable()
                                    .text_size(px(13.))
                                    .text_color(t::amber())
                                    .hover(|s| s.text_color(t::amber_hover()))
                                    .on_click(c.listener(|a, _, _, c| {
                                        a.tab_ui.templates = false;
                                        a.tab_ui.calendar = if a.tab_ui.calendar.is_some() {
                                            None
                                        } else {
                                            Some(mynote_core::clock::local_now().date())
                                        };
                                        c.notify();
                                    }))
                                    .child(Icon::new(Symbol::Calendar).size(px(14.)))
                                    .child(date)
                                    .child(Icon::new(Symbol::ChevronDown).xsmall()),
                            )
                            .child(
                                div()
                                    .text_size(px(if width < 335. { 19. } else { 24. }))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t::fg())
                                    .child("今天想记录些什么？"),
                            ),
                    )
                    .when(width >= 485., |s| {
                        let size = (width - 268.).min(315.);
                        s.child(
                            gpui::img("home-hills.svg")
                                .w(px(size))
                                .h(px(size * 90. / 330.))
                                .flex_shrink_0(),
                        )
                    }),
            )
            .child(
                h_flex()
                    .id("home-find")
                    .w_full()
                    .h(px(46.))
                    .items_center()
                    .gap(px(11.))
                    .px(px(15.))
                    .rounded(px(10.))
                    .bg(t::bg1())
                    .border_1()
                    .border_color(t::line2())
                    .pressable()
                    .hover(|s| s.border_color(t::amber().opacity(0.65)).bg(t::bg0()))
                    .on_click(c.listener(|a, _, w, c| a.open_palette(w, c)))
                    .child(
                        Icon::new(IconName::Search)
                            .size(px(17.))
                            .text_color(t::fg2()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(14.))
                            .text_color(t::fg2())
                            .child(if width < 340. {
                                "搜索笔记、待办或命令"
                            } else {
                                "搜索笔记、待办、文件夹或命令"
                            }),
                    )
                    .when(show_hint, |s| s.child(kbd_chip(&shortcut))),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(9.))
                    .flex_wrap()
                    .child(
                        quick_action(width, "home-new", "新建笔记", Symbol::Plus, true).on_click(
                            c.listener(|a, _, w, c| a.create_new_note(None, None, None, w, c)),
                        ),
                    )
                    .child(
                        quick_action(width, "home-today", "今日笔记", Symbol::CalendarDays, false)
                            .on_click(c.listener(|a, _, w, c| a.today(w, c))),
                    )
                    .child(
                        quick_action(width, "home-capture", "快速记录", Symbol::Pencil, false)
                            .on_click(c.listener(|a, _, w, c| a.open_quick_capture(w, c))),
                    )
                    .child(
                        quick_action(width, "home-templates", "从模板创建", Symbol::Files, false)
                            .when(self.tab_ui.templates, |s| {
                                s.bg(t::amber_bg()).text_color(t::amber())
                            })
                            .on_click(c.listener(|a, _, _, c| {
                                a.tab_ui.calendar = None;
                                a.tab_ui.templates = !a.tab_ui.templates;
                                c.notify();
                            })),
                    ),
            );
        let panel = if let Some(month) = self.tab_ui.calendar {
            Some((format!("calendar-{month}"), self.calendar(month, c)))
        } else if self.tab_ui.templates {
            Some(("home-templates-panel".into(), self.home_templates(c)))
        } else {
            None
        };
        if let Some((id, panel)) = panel {
            let el = div().w_full().child(panel);
            header = header.child(if c.reduce_motion() {
                el.into_any_element()
            } else {
                el.with_animation(
                    SharedString::from(id),
                    Animation::new(Duration::from_millis(crate::ui::motion::TAB))
                        .with_easing(ease_out_cubic),
                    |s, p| s.opacity(0.35 + 0.65 * p),
                )
                .into_any_element()
            });
        }
        header.into_any_element()
    }

    fn open_home_note(&mut self, id: &str, w: &mut Window, c: &mut Context<Self>) {
        self.open_from_list(id.to_owned(), true, w, c);
        if self.active_note.as_ref().is_some_and(|n| n.id == id) {
            self.ensure_note_visible_in_list(id, w, c);
        }
    }

    fn home_pins(&self, width: f32, c: &mut Context<Self>) -> Option<AnyElement> {
        let count = if width < 360. {
            1
        } else if width < 540. {
            2
        } else {
            3
        };
        let mut notes = self
            .notes
            .iter()
            .filter(|n| n.archived_at.is_none() && n.pinned)
            .take(count)
            .peekable();
        notes.peek()?;
        let mut items = h_flex().w_full().gap(px(10.));
        for (i, n) in notes.enumerate() {
            let id = n.id.clone();
            let folder = self.folder_names.label(&n.folder);
            items = items.child(
                v_flex()
                    .id(("home-pin", i))
                    .min_w(px(0.))
                    .flex_1()
                    .h(px(73.))
                    .justify_center()
                    .gap(px(5.))
                    .px(px(13.))
                    .rounded(px(9.))
                    .bg(t::bg3())
                    .border_1()
                    .border_color(t::line2())
                    .pressable()
                    .hover(|s| s.bg(t::bg4()).border_color(t::amber().opacity(0.5)))
                    .on_click(c.listener(move |a, _, w, c| a.open_home_note(&id, w, c)))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(7.))
                            .w_full()
                            .child(
                                Icon::new(IconName::Star)
                                    .size(px(14.))
                                    .text_color(t::amber()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(px(14.))
                                    .text_color(t::fg())
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(label(Some(n))),
                            )
                            .when(n.encrypted, |s| {
                                s.child(Icon::new(Symbol::Lock).xsmall().text_color(t::amber()))
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(t::fg2())
                            .child(if folder.is_empty() {
                                "根目录".into()
                            } else {
                                folder
                            }),
                    ),
            );
        }
        Some(
            v_flex()
                .w_full()
                .gap(px(9.))
                .child(
                    h_flex().child(heading("home-pinned", "置顶笔记").on_click(c.listener(
                        |a, _, w, c| {
                            a.open_recent(w, c);
                            if !a.saving {
                                a.view = "pinned".into();
                                c.notify();
                            }
                        },
                    ))),
                )
                .child(items)
                .into_any_element(),
        )
    }

    fn home_recent(&self, c: &mut Context<Self>) -> AnyElement {
        let mut list = v_flex().w_full().min_w(px(0.)).child(
            h_flex()
                .h(px(30.))
                .mb(px(6.))
                .items_center()
                .justify_between()
                .child(
                    heading("home-recent", "最近访问")
                        .on_click(c.listener(|a, _, w, c| a.open_recent(w, c))),
                )
                .when(self.workspace.paused, |s| {
                    s.child(
                        div()
                            .text_size(px(11.))
                            .text_color(t::fg3())
                            .child("记录已暂停"),
                    )
                }),
        );
        let mut count = 0usize;
        for visit in &self.workspace.recent {
            let Some(note) = self
                .notes
                .iter()
                .find(|n| n.id == visit.id && n.archived_at.is_none())
            else {
                continue;
            };
            let id = note.id.clone();
            list =
                list.child(
                    h_flex()
                        .id(("home-visit", count))
                        .w_full()
                        .h(px(39.))
                        .items_center()
                        .px(px(6.))
                        .gap(px(10.))
                        .rounded(px(7.))
                        .text_color(t::fg())
                        .list_feedback(false)
                        .on_click(c.listener(move |a, _, w, c| a.open_home_note(&id, w, c)))
                        .child(
                            Icon::new(if note.encrypted {
                                Symbol::Lock
                            } else {
                                Symbol::FileText
                            })
                            .size(px(15.))
                            .text_color(if note.encrypted { t::amber() } else { t::fg3() }),
                        )
                        .child(
                            div()
                                .min_w(px(0.))
                                .flex_1()
                                .text_size(px(13.))
                                .truncate()
                                .child(label(Some(note))),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(t::fg2())
                                .text_size(px(11.))
                                .child(fmt_rel_time(visit.time)),
                        ),
                );
            count += 1;
            if count == 8 {
                break;
            }
        }
        if count == 0 {
            list = list.child(
                div()
                    .py(px(14.))
                    .text_size(px(13.))
                    .text_color(t::fg2())
                    .child(if self.workspace.paused {
                        "最近访问记录已暂停"
                    } else {
                        "打开的笔记会出现在这里"
                    }),
            );
        }
        list.into_any_element()
    }

    pub(in crate::ui) fn render_home(&self, w: &Window, c: &mut Context<Self>) -> AnyElement {
        let available = f32::from(w.viewport_size().width)
            - if self.focus_mode {
                0.
            } else {
                self.widths().iter().sum::<f32>() + 4.
            };
        let pad = ((available - 450.) * 0.2).clamp(16., 32.);
        let width = (available - 2. * pad).clamp(0., 740.);
        let wide = width >= 590.;
        let mut page = v_flex()
            .w_full()
            .max_w(px(740. + 2. * pad))
            .px(px(pad))
            .pt(px(if f32::from(w.viewport_size().height) < 720. {
                18.
            } else {
                36.
            }))
            .pb(px(30.))
            .flex_shrink_0()
            .gap(px(if wide { 26. } else { 20. }))
            .child(self.home_header(width, w, c));
        if let Some(pins) = self.home_pins(width, c) {
            page = page.child(pins);
        }
        let recent = self.home_recent(c);
        let tasks = self.home_tasks(c);
        if wide {
            page = page.child(
                h_flex()
                    .items_start()
                    .w_full()
                    .child(div().min_w(px(0.)).flex_1().child(recent))
                    .child(
                        div()
                            .ml(px(24.))
                            .mr(px(24.))
                            .w(px(1.))
                            .bg(t::line2())
                            .self_stretch(),
                    )
                    .child(
                        div()
                            .w(px((width * 0.39).floor()))
                            .flex_shrink_0()
                            .child(tasks),
                    ),
            );
        } else {
            page = page.child(tasks).child(recent);
        }
        let key = self
            .workspace
            .tabs
            .get(self.workspace.active)
            .map_or(0, |tab| tab.key.0);
        let page = if c.reduce_motion() {
            page.into_any_element()
        } else {
            page.relative()
                .with_animation(
                    ("home-entry", key),
                    Animation::new(Duration::from_millis(crate::ui::motion::TAB))
                        .with_easing(ease_out_cubic),
                    |s, p| s.top(px(4. * (1. - p))).opacity(0.65 + 0.35 * p),
                )
                .into_any_element()
        };
        v_flex()
            .id("tab-home")
            .flex_1()
            .w_full()
            .min_h(px(0.))
            .items_center()
            .bg(t::bg2())
            .child(page)
            .overflow_y_scrollbar()
            .into_any_element()
    }
}
