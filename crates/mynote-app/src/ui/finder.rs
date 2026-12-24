//! Compact command palette with grouped, keyboard-navigable search results.
use super::helpers::{FormInput, Pressable as _, kbd_chip};
use super::*;
use gpui::{AnyElement, HighlightStyle, StatefulInteractiveElement, StyledText};
use gpui_component::Icon;
use gpui_component::scroll::Scrollbar;
use gpui_kit_assets::IconName as I;
use pinyin::ToPinyin;
use std::{cell::RefCell, rc::Rc};

const ACTIONS: [&str; 10] = [
    "新建笔记",
    "快速记录",
    "今日笔记",
    "新建文件夹",
    "加密 / 锁定当前笔记",
    "打开 AI 与 MCP 设置",
    "模拟 AI 写入一条笔记",
    "提醒中心",
    "同步管理中心",
    "打开设置",
];
const HEIGHT: f32 = 36.;
const HEADING: f32 = 26.;
const GAP: f32 = 2.;

fn result_icon(hit: &Hit) -> I {
    match hit.kind {
        0 if hit.meta == "智能搜索" => I::Star,
        0 => I::Clock,
        1 if matches!(
            hit.target,
            Target::Note {
                encrypted: true,
                ..
            }
        ) =>
        {
            I::Lock
        }
        1 => I::FileText,
        2 => I::Folder,
        3 => I::Tag,
        4 => I::Paperclip,
        5 => I::SquareCheck,
        _ if matches!(hit.target, Target::New) => I::Plus,
        _ => I::ChevronRight,
    }
}
fn excerpt(body: &str, term: &str) -> Option<String> {
    if term.is_empty() {
        return None;
    }
    let hit = search::locate(body, term)?;
    Some(mynote_core::knowledge::snippet(body, hit).trim().to_owned())
}

pub(super) fn aliases(text: &str) -> String {
    let (mut full, mut first) = (String::new(), String::new());
    for ch in text.chars() {
        if let Some(p) = ch.to_pinyin() {
            full.push_str(p.plain());
            if let Some(c) = p.plain().chars().next() {
                first.push(c)
            }
        } else if ch.is_ascii_alphanumeric() {
            full.push(ch.to_ascii_lowercase());
            first.push(ch.to_ascii_lowercase());
        }
    }
    format!("{full}\n{first}")
}
fn fuzzy(text: &str, q: &str) -> bool {
    if q.chars().count() < 2 || q.len() > 96 {
        return false;
    }
    let mut it = text.chars();
    q.chars().all(|ch| it.any(|next| next == ch))
}

#[derive(Default)]
struct Query {
    text: String,
    filters: Vec<String>,
}
impl Query {
    fn new(raw: &str) -> Self {
        let mut q = Self::default();
        let mut words = vec![];
        let lower = raw.to_lowercase();
        for word in lower.split_whitespace() {
            if (word.len() > 1 && word.starts_with(['#', '@']))
                || matches!(word, "is:pinned" | "is:encrypted" | "has:file" | "has:todo")
                || word.starts_with("after:")
            {
                q.filters.push(word.to_string())
            } else {
                words.push(word)
            }
        }
        q.text = words.join(" ");
        q
    }
    fn accepts(&self, n: &NoteSummary, a: &MyNoteApp) -> bool {
        self.filters.iter().all(|s| match s.as_str() {
            "is:pinned" => n.pinned,
            "is:encrypted" => n.encrypted,
            "has:file" => !n.encrypted && !a.search.files(&n.id).is_empty(),
            "has:todo" => {
                !n.encrypted
                    && !n.ignore_tasks
                    && a.search
                        .knowledge
                        .get(&n.id)
                        .is_some_and(|d| d.tasks.iter().any(|t| !t.checked))
            }
            _ if s.starts_with('#') => n.tags.iter().any(|t| t.to_lowercase() == s[1..]),
            _ if s.starts_with('@') => {
                a.folder_names
                    .label(&n.folder)
                    .to_lowercase()
                    .contains(&s[1..])
                    || n.folder.to_lowercase().contains(&s[1..])
            }
            _ => s[6..]
                .parse::<jiff::civil::Date>()
                .ok()
                .zip(mynote_core::clock::local_at(n.updated))
                .is_some_and(|(day, dt)| dt.date() >= day),
        })
    }
}
pub(super) fn terms(raw: &str) -> String {
    Query::new(raw).text
}

#[derive(Clone)]
enum Target {
    Note { id: String, encrypted: bool },
    File { id: String, path: String },
    View(String),
    Task(todos::Pin),
    Cmd(usize),
    Search(String),
    New,
}
#[derive(Clone)]
struct Hit {
    name: String,
    meta: String,
    kind: usize,
    target: Target,
}
struct RowLayout {
    heading: Option<&'static str>,
    top: f32,
}

// Headers aren't selectable. Keyboard scrolling and virtual spacers share the same geometry.
fn row_layout(hits: &[Hit]) -> (Vec<RowLayout>, f32) {
    let mut y = 6.;
    let mut previous = None;
    let rows = hits
        .iter()
        .map(|hit| {
            let group = match hit.kind {
                0 if hit.meta == "智能搜索" => "收藏搜索",
                0 => "最近搜索",
                1 => "笔记",
                6 => "命令",
                _ => "其他结果",
            };
            let heading = (previous != Some(group)).then_some(group);
            previous = Some(group);
            if heading.is_some() {
                y += HEADING;
            }
            let top = y;
            y += HEIGHT + GAP;
            RowLayout { heading, top }
        })
        .collect();
    (rows, y + 4.)
}

#[derive(PartialEq)]
struct Key(String, bool, bool, u64, usize, usize, u64);
#[derive(Default)]
pub(super) struct Finder {
    pub(super) history: bool,
    last_pointer: Option<gpui::Point<gpui::Pixels>>,
    index: usize,
    scroll: ScrollHandle,
    cache: RefCell<Option<(Key, Rc<Vec<Hit>>)>>,
}
impl Finder {
    pub(super) fn invalidate(&mut self) {
        self.cache.get_mut().take();
    }
}
fn mark(text: String, q: &str) -> StyledText {
    let range = (!q.is_empty()).then(|| search::locate(&text, q)).flatten();
    StyledText::new(text).with_highlights(range.map(|r| {
        (
            r,
            HighlightStyle {
                color: Some(t::amber()),
                font_weight: Some(gpui::FontWeight::SEMIBOLD),
                ..Default::default()
            },
        )
    }))
}
impl MyNoteApp {
    pub(super) fn reset_finder(&mut self, c: &mut Context<Self>) {
        self.finder.index = 0;
        self.finder.scroll.set_offset(Default::default());
        self.finder.invalidate();
        c.notify()
    }
    #[cfg(all(test, windows))]
    pub(super) fn finder_contains(&self, id: &str, c: &App) -> bool {
        self.hits(c)
            .iter()
            .any(|h| matches!(&h.target,Target::Note{id: note, ..} if note == id))
    }
    fn hits(&self, c: &App) -> Rc<Vec<Hit>> {
        let raw = self.palette_input.read(c).value().trim().to_owned();
        let pick = self.tab_ui.pick_side;
        let history = !pick && raw.is_empty() && self.finder.history;
        let key = Key(
            raw.clone(),
            history,
            pick,
            self.search.revision,
            self.notes.len(),
            self.todos.store.items.len(),
            self.overlay_seq as u64,
        );
        if let Some((old, hits)) = &*self.finder.cache.borrow()
            && *old == key
        {
            return hits.clone();
        }
        let q = Query::new(&raw);
        let text = &q.text;
        let related = !pick && !raw.is_empty();
        let matches = |s: &str| {
            s.to_lowercase().contains(text)
                || (!text.is_empty() && aliases(s).contains(text))
                || fuzzy(&s.to_lowercase(), text)
        };
        let mut out = vec![];
        if history {
            for (label, items) in [
                ("智能搜索", &self.workspace.smart_searches),
                ("最近搜索", &self.workspace.searches),
            ] {
                for s in items.iter().take(12) {
                    out.push(Hit {
                        name: s.clone(),
                        meta: label.into(),
                        kind: 0,
                        target: Target::Search(s.clone()),
                    });
                }
            }
        } else {
            let mut ordered = Vec::new();
            for n in &self.notes {
                if (pick && (self.workspace.id() == Some(&n.id) || !self.split_eligible(n)))
                    || !q.accepts(n, self)
                {
                    continue;
                }
                let title = n.title.to_lowercase();
                let rank = if text.is_empty() || title == *text {
                    0
                } else if title.contains(text) {
                    1
                } else if self.search.aliases(&n.id).contains(text) {
                    2
                } else if self.search_note(n, text) {
                    3
                } else if fuzzy(&title, text) {
                    4
                } else {
                    continue;
                };
                ordered.push((rank, n));
                if text.is_empty() && ordered.len() == 100 {
                    break;
                }
            }
            ordered.sort_by_key(|p| p.0);
            for (_, n) in ordered.into_iter().take(100) {
                out.push(Hit {
                    name: if n.title.is_empty() {
                        "无标题".into()
                    } else {
                        n.title.clone()
                    },
                    meta: self.folder_names.label(&n.folder),
                    kind: 1,
                    target: Target::Note {
                        id: n.id.clone(),
                        encrypted: n.encrypted,
                    },
                })
            }
        }
        if related && q.filters.is_empty() {
            for f in self.ordered_folders() {
                let name = self.folder_names.label(&f.path);
                if matches(&name) {
                    out.push(Hit {
                        name,
                        meta: "查看此目录".into(),
                        kind: 2,
                        target: Target::View(format!("f:{}", f.path)),
                    })
                }
            }

            for tag in &self.tags {
                if matches(&tag.name) {
                    out.push(Hit {
                        name: format!("#{}", tag.name),
                        meta: format!("{} 篇笔记", tag.count),
                        kind: 3,
                        target: Target::View(format!("t:{}", tag.name)),
                    })
                }
            }
        }
        if related {
            if q.filters.is_empty() {
                for item in self
                    .todos
                    .store
                    .items
                    .iter()
                    .filter(|i| matches(&i.text))
                    .take(100)
                {
                    out.push(Hit {
                        name: item.text.clone(),
                        meta: format!(
                            "{} · {}",
                            if item.done { "已完成" } else { "待办" },
                            item.date
                        ),
                        kind: 5,
                        target: Target::Task(todos::Pin::Item(item.id.clone())),
                    })
                }
            }
            for n in &self.notes {
                if n.encrypted || !q.accepts(n, self) {
                    continue;
                }
                for (name, path) in self
                    .search
                    .files(&n.id)
                    .iter()
                    .filter(|(name, _)| matches(name))
                    .take(100)
                {
                    out.push(Hit {
                        name: name.clone(),
                        meta: n.title.clone(),
                        kind: 4,
                        target: Target::File {
                            id: n.id.clone(),
                            path: path.clone(),
                        },
                    })
                }
                if !n.ignore_tasks
                    && let Some(d) = self.search.knowledge.get(&n.id)
                {
                    for task in d.tasks.iter().filter(|t| matches(&t.text)).take(100) {
                        out.push(Hit {
                            name: task.text.clone(),
                            meta: format!(
                                "{} · {}",
                                if task.checked { "已完成" } else { "待办" },
                                n.title
                            ),
                            kind: 5,
                            target: Target::Task(todos::Pin::line(&n.id, task)),
                        })
                    }
                }
                if out.len() > 450 {
                    break;
                }
            }
        }
        if !pick && !history && q.filters.is_empty() {
            for (i, name) in ACTIONS.iter().enumerate() {
                // A partial search followed by Enter must never write an API sample.
                if matches(name) && (i != 6 || text.is_empty() || text == &name.to_lowercase()) {
                    out.push(Hit {
                        name: name.to_string(),
                        meta: "执行命令".into(),
                        kind: 6,
                        target: Target::Cmd(i),
                    })
                }
            }
        }
        if !pick && !text.is_empty() && q.filters.is_empty() {
            out.push(Hit {
                name: format!("新建「{raw}」"),
                meta: "创建笔记".into(),
                kind: 6,
                target: Target::New,
            })
        }
        let out = Rc::new(out);
        *self.finder.cache.borrow_mut() = Some((key, out.clone()));
        out
    }

    fn fill_query(&mut self, s: String, w: &mut Window, c: &mut Context<Self>) {
        self.finder.history = false;
        self.palette_input.update(c, |i, c| {
            i.set_value(s, w, c);
            i.focus(w, c)
        });
        self.reset_finder(c)
    }
    pub(super) fn choose_result(&mut self, keep: bool, w: &mut Window, c: &mut Context<Self>) {
        if self.overlay != ActiveOverlay::Palette {
            return;
        }
        let result = self.hits(c);
        let Some(hit) = result.get(self.finder.index.min(result.len().saturating_sub(1))) else {
            return;
        };
        if let Target::Search(s) = &hit.target {
            self.fill_query(s.clone(), w, c);
            return;
        }
        let q = self.palette_input.read(c).value().trim().to_owned();
        if !self.tab_ui.pick_side && !q.is_empty() && q.len() <= 256 && !self.workspace.paused {
            let list = &mut self.workspace.searches;
            list.retain(|s| s != &q);
            list.insert(0, q.clone());
            list.truncate(12);
            self.checkpoint_workspace(true, c)
        }
        self.close_overlay(c);
        match hit.target.clone() {
            Target::Search(_) => {}
            Target::Note { id, .. } => {
                self.open_search_result(id, keep, w, c);
            }
            Target::File { id, path } => {
                self.open_search_result(id.clone(), keep, w, c);
                if self
                    .active_note
                    .as_ref()
                    .is_some_and(|n| n.id == id && !n.encrypted)
                {
                    self.open_asset_at(false, Some(&path), c)
                }
            }
            Target::View(v) => {
                self.search_input.update(c, |i, c| i.set_value("", w, c));
                self.tab_ui.today_selection = None;
                self.view = v;
                self.prev_selected_idx = None;
                self.view_switch_seq = self.view_switch_seq.wrapping_add(1);
                let id = self.filtered_notes(c).first().map(|n| n.id.clone());
                self.select_note(id, w, c);
            }
            Target::Task(pin) => self.jump_task(&pin, w, c),
            Target::New => self.create_new_note(Some(q), None, None, w, c),
            Target::Cmd(cmd) => match cmd {
                0 => self.create_new_note(None, None, None, w, c),
                1 => self.open_quick_capture(w, c),
                2 => self.today(w, c),
                3 => self.open_folder_dialog(FolderDialogMode::Create(String::new()), w, c),
                4 => self.trigger_encrypt_or_lock_active(w, c),
                5 => self.open_settings(SettingsTab::Mcp, c),
                6 => {
                    if let Err(e) = self.backend.simulate_api_write() {
                        self.show_toast(e.to_string(), true, c)
                    } else {
                        self.refresh_vault_data(c)
                    }
                }
                7 => self.open_reminders(None, w, c),
                8 => self.open_sync_center(c),
                _ => self.open_settings(SettingsTab::Account, c),
            },
        }
    }
    pub(super) fn finder_key(&mut self, ev: &KeyDownEvent, c: &mut Context<Self>) -> bool {
        if self.overlay != ActiveOverlay::Palette
            || ev.keystroke.modifiers != Default::default()
            || !matches!(ev.keystroke.key.as_str(), "up" | "down")
            || self.palette_input.read(c).is_composing()
        {
            return false;
        }
        let hits = self.hits(c);
        let count = hits.len();
        if count == 0 {
            return false;
        }
        let idx = self.finder.index.min(count - 1);
        self.finder.index = match ev.keystroke.key.as_str() {
            "down" => (idx + 1) % count,
            "up" => (idx + count - 1) % count,
            _ => return false,
        };
        let scroll = &self.finder.scroll;
        let (rows, _) = row_layout(&hits);
        let y = rows[self.finder.index].top;
        let h = f32::from(scroll.bounds().size.height).max(HEIGHT);
        let top = if self.finder.index == 0 {
            0.
        } else {
            (-f32::from(scroll.offset().y)).clamp((y + HEIGHT - h).max(0.), y)
        };
        scroll.set_offset(gpui::point(px(0.), px(-top)));
        c.notify();
        true
    }

    pub(super) fn finder_modal(&self, w: &Window, c: &mut Context<Self>) -> AnyElement {
        let pick = self.tab_ui.pick_side;
        let raw = self.palette_input.read(c).value().trim().to_owned();
        let term = terms(&raw);
        let vp = w.viewport_size();
        let width = (vp.width - px(32.)).min(px(580.));
        let max_height = (vp.height - px(if pick { 210. } else { 180. })).clamp(px(108.), px(380.));
        let hits = self.hits(c);
        let idx = self.finder.index.min(hits.len().saturating_sub(1));
        let scroll = &self.finder.scroll;
        let (rows, total) = row_layout(&hits);
        let height = if hits.is_empty() {
            px(56.)
        } else {
            px(total).min(max_height)
        };
        let offset = (-f32::from(scroll.offset().y)).clamp(0., (total - f32::from(height)).max(0.));
        let start = rows.partition_point(|r| r.top < offset).saturating_sub(2);
        let end = rows.partition_point(|r| r.top < offset + f32::from(height) + HEIGHT * 2.);
        let spacer = |h: f32| div().h(px(h)).flex_shrink_0();
        let mut list = v_flex()
            .id("search-list")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .pl(px(6.))
            .pr(px(super::SCROLL_GUTTER));
        if hits.is_empty() {
            list = list.child(div().p(px(16.)).text_color(t::fg3()).child(if pick {
                "没有匹配的其他笔记"
            } else {
                "没有匹配项"
            }));
        }
        let mut cursor = 0.;
        for (i, hit) in hits.iter().enumerate().take(end).skip(start) {
            let row_layout = &rows[i];
            let header = row_layout.heading;
            let before = row_layout.top - if header.is_some() { HEADING } else { 0. };
            list = list.child(spacer(before - cursor));
            if let Some(label) = header {
                list = list.child(
                    h_flex()
                        .h(px(HEADING))
                        .flex_shrink_0()
                        .items_center()
                        .px(px(10.))
                        .text_size(px(11.5))
                        .text_color(t::fg3())
                        .child(label),
                );
            }
            cursor = row_layout.top + HEIGHT;
            let chosen = i == idx;
            let snippet = match &hit.target {
                Target::Note {
                    id,
                    encrypted: false,
                } if hit.kind == 1 && width >= px(460.) && !term.is_empty() => self
                    .search
                    .cached(id)
                    .and_then(|note| excerpt(&note.body, &term)),
                _ => None,
            };
            let shortcuts = &self.config.shortcuts;
            let shortcut = match hit.target {
                Target::Cmd(0) => shortcuts.new_note.as_str(),
                Target::Cmd(1) => shortcuts.quick_capture.as_str(),
                Target::Cmd(4) => shortcuts.encrypt_note.as_str(),
                Target::Cmd(9) => shortcuts.open_settings.as_str(),
                _ => "",
            };
            let mut row = h_flex()
                .id(("finder-item", i))
                .w_full()
                .h(px(HEIGHT))
                .flex_shrink_0()
                .px(px(12.))
                .items_center()
                .gap(px(10.))
                .rounded(px(7.))
                .list_feedback(chosen)
                .when(chosen, |s| s.bg(t::amber_bg()))
                .child(
                    Icon::new(result_icon(hit))
                        .size(px(14.))
                        .flex_shrink_0()
                        .text_color(if hit.kind == 6 && !chosen {
                            t::fg3()
                        } else {
                            t::amber()
                        }),
                )
                .on_mouse_move(c.listener(move |a, e: &gpui::MouseMoveEvent, _, c| {
                    if a.finder.last_pointer.replace(e.position) == Some(e.position) {
                        return;
                    }
                    if e.pressed_button.is_none() && a.finder.index != i {
                        a.finder.index = i;
                        c.notify()
                    }
                }))
                .on_click(c.listener(move |a, _, w, c| {
                    a.finder.index = i;
                    a.choose_result(false, w, c)
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_color(if chosen {
                            t::amber()
                        } else if hit.kind == 6 {
                            t::fg2()
                        } else {
                            t::fg()
                        })
                        .child(mark(hit.name.replace(['\r', '\n'], " "), &term)),
                )
                .when_some(snippet, |row, text| {
                    row.child(
                        div()
                            .max_w(width * 0.38)
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(t::fg2())
                            .child(mark(text, &term)),
                    )
                })
                .when((1..=5).contains(&hit.kind), |row| {
                    row.child(
                        div()
                            .max_w(px(100.))
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(t::fg3())
                            .child(hit.meta.clone()),
                    )
                })
                .when(!shortcut.is_empty(), |row| {
                    row.child(kbd_chip(&mynote_core::format_shortcut_display(shortcut)))
                });
            if let Target::Note { id, .. } | Target::File { id, .. } = &hit.target
                && self.workspace.id() != Some(id.as_str())
                && self.active_note.is_some()
                && self
                    .notes
                    .iter()
                    .any(|n| n.id == *id && self.split_eligible(n))
            {
                let owner = c.weak_entity();
                let title = hit.name.clone();
                row = row.on_drag(split::ListDrag(id.clone()), move |_, offset, w, c| {
                    let owner = owner.clone();
                    w.defer(c, move |_, c| {
                        let _ = owner.update(c, |a, c| {
                            if a.overlay == ActiveOverlay::Palette {
                                a.close_overlay(c);
                                a.closing_overlay = None;
                                a.tab_ui.pick_side = false
                            }
                        });
                    });
                    c.new(|_| split::DragLabel(offset, title.clone()))
                });
            }
            list = list.child(row);
        }
        if !hits.is_empty() {
            list = list.child(spacer(total - cursor));
        }
        let saved = self.workspace.smart_searches.contains(&raw);
        let has_history =
            !self.workspace.searches.is_empty() || !self.workspace.smart_searches.is_empty();
        let mut top = h_flex()
            .w_full()
            .items_center()
            .gap(px(8.))
            .p(px(12.))
            .border_b_1()
            .border_color(t::line())
            .child(div().flex_1().min_w(px(0.)).child(
                self.smooth_input(&self.palette_input, FormInput::new(&self.palette_input)),
            ));
        if !pick && raw.is_empty() && has_history {
            top = top.child(
                div()
                    .id("finder-history")
                    .pressable()
                    .text_size(px(12.))
                    .text_color(t::fg3())
                    .hover(|s| s.text_color(t::amber()))
                    .child(if self.finder.history {
                        "返回"
                    } else {
                        "历史"
                    })
                    .on_click(c.listener(|a, _, w, c| {
                        a.finder.history = !a.finder.history;
                        a.reset_finder(c);
                        a.palette_input.update(c, |i, c| i.focus(w, c));
                    })),
            );
            if self.finder.history && !self.workspace.searches.is_empty() {
                top = top.child(
                    div()
                        .id("clear-finder")
                        .pressable()
                        .text_size(px(12.))
                        .text_color(t::fg3())
                        .hover(|s| s.text_color(t::amber()))
                        .child("清空历史")
                        .on_click(c.listener(|a, _, w, c| {
                            a.workspace.searches.clear();
                            a.finder.history = !a.workspace.smart_searches.is_empty();
                            a.checkpoint_workspace(true, c);
                            a.reset_finder(c);
                            a.palette_input.update(c, |i, c| i.focus(w, c));
                        })),
                );
            }
        } else if !pick && !raw.is_empty() && raw.len() <= 256 {
            top = top.child(
                div()
                    .id("save-filter")
                    .pressable()
                    .text_size(px(12.))
                    .text_color(if saved { t::amber() } else { t::fg3() })
                    .hover(|s| s.text_color(t::amber()))
                    .child(if saved { "取消收藏" } else { "收藏" })
                    .on_click(c.listener(move |a, _, _, c| {
                        let saved = &mut a.workspace.smart_searches;
                        if saved.contains(&raw) {
                            saved.retain(|s| s != &raw)
                        } else if saved.len() < 12 {
                            saved.insert(0, raw.clone())
                        } else {
                            a.show_toast("最多收藏 12 项搜索", false, c);
                            return;
                        }
                        a.checkpoint_workspace(true, c);
                        a.reset_finder(c)
                    })),
            )
        }
        v_flex()
            .w(width)
            .rounded(px(12.))
            .border_1()
            .border_color(t::line2())
            .bg(t::bg2())
            .overflow_hidden()
            .text_size(px(13.))
            .text_color(t::fg())
            .when(pick, |s| {
                s.child(
                    div()
                        .px(px(12.))
                        .pt(px(12.))
                        .text_size(px(14.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("选择分屏笔记"),
                )
            })
            .child(top)
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(height)
                    .flex_shrink_0()
                    .child(list)
                    .when(px(total) > height, |s| s.child(Scrollbar::vertical(scroll))),
            )
            .into_any_element()
    }
}

#[cfg(all(test, windows))]
pub(super) fn check_navigation(view: &Entity<MyNoteApp>, w: &mut Window, c: &mut App) {
    let bounds = view.read(c).tab_ui.modal_bounds.bounds();
    assert!(
        bounds.size.width > px(260.) && bounds.size.width <= px(581.),
        "{bounds:?}"
    );
    assert!(
        view.read(c)
            .hits(c)
            .iter()
            .all(|hit| matches!(hit.kind, 1 | 6))
    );
    let count = view.read(c).hits(c).len();
    assert!(count > 1);
    w.dispatch_event(
        gpui::PlatformInput::KeyDown(KeyDownEvent {
            keystroke: gpui::Keystroke::parse("up").unwrap(),
            is_held: false,
            prefer_character_input: false,
        }),
        c,
    );
    w.draw(c).clear(c);
    assert_eq!(view.read(c).finder.index, count - 1);
    w.dispatch_event(
        gpui::PlatformInput::KeyDown(KeyDownEvent {
            keystroke: gpui::Keystroke::parse("down").unwrap(),
            is_held: false,
            prefer_character_input: false,
        }),
        c,
    );
    w.draw(c).clear(c);
    assert_eq!(view.read(c).finder.index, 0);
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_snippet_requires_a_match_and_stays_on_one_line() {
        let body = format!("{}\n测试查找\r\n更多", "前文".repeat(400));
        let text = excerpt(&body, "测试查找").unwrap();
        assert!(text.contains("测试查找") && text.contains("更多"));
        assert!(!text.contains(['\r', '\n']));
        assert!(excerpt(&body, "").is_none());
        assert!(excerpt(&body, "无匹配").is_none());
    }
    #[test]
    fn keyboard_offsets_include_each_section_header_once() {
        let hits = [1, 1, 2, 5, 6].map(|kind| Hit {
            name: String::new(),
            meta: String::new(),
            kind,
            target: Target::New,
        });
        let (rows, total) = row_layout(&hits);
        assert_eq!(
            rows.iter().filter_map(|r| r.heading).collect::<Vec<_>>(),
            ["笔记", "其他结果", "命令"]
        );
        assert_eq!(rows[4].top, 6. + 3. * HEADING + 4. * (HEIGHT + GAP));
        assert_eq!(total, rows[4].top + HEIGHT + 6.);
    }
    #[test]
    fn search_terms_and_aliases() {
        let q = Query::new(" @代购 #客户 has:todo after:2026-01-01 报价 USD ");
        assert_eq!(q.text, "报价 usd");
        assert_eq!(q.filters.len(), 4);
        assert_eq!(aliases("客户计划"), "kehujihua\nkhjh");
        assert!(fuzzy("客户内容计划", "客计"));
        assert!(!fuzzy("客户", "户客"));
    }
}
