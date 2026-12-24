//! Compact command palette with grouped, keyboard-navigable search results.
use super::helpers::{FormInput, Pressable as _, kbd_chip};
use super::*;
use gpui::{AnyElement, HighlightStyle, StatefulInteractiveElement, StyledText};
use gpui_component::Icon;
use gpui_component::scroll::Scrollbar;
use gpui_kit_assets::IconName as I;
use jiff::civil::Date;
use mynote_core::todos::{dates, valid_date};
use pinyin::ToPinyin;
use std::{cell::RefCell, cmp::Reverse, rc::Rc};

const RESULT_LIMIT: usize = 10;

// Keep the best matches across the entire vault, creating task labels only
// for candidates that make the cut. Equal ranks preserve source order.
fn offer<K: Ord, T>(best: &mut Vec<(K, T)>, limit: usize, key: K, make: impl FnOnce() -> T) {
    let at = best.partition_point(|(other, _)| *other <= key);
    if at < limit {
        if best.len() == limit {
            best.pop();
        }
        best.insert(at, (key, make()));
    }
}

fn nearest_task_date(today: Date, text: &str, heading: Option<Date>) -> Option<Date> {
    dates(text)
        .chain(heading)
        .min_by_key(|&d| ((d - today).get_days().unsigned_abs(), Reverse(d)))
}

fn task_order(today: Date, date: Option<Date>, done: bool, exact: bool) -> impl Ord {
    let distance = date.map_or(u32::MAX, |d| (d - today).get_days().unsigned_abs());
    (!exact, distance, done, Reverse(date))
}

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

fn task_query(raw: &str) -> Option<&str> {
    raw.strip_prefix("待办:")
        .or_else(|| raw.strip_prefix("待办："))
        .or_else(|| raw.strip_prefix("todo:"))
        .map(str::trim_start)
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
        let lower = task_query(raw).unwrap_or(raw).to_lowercase();
        for word in lower.split_whitespace() {
            if (word.len() > 1 && word.starts_with(['#', '@']))
                || matches!(
                    word,
                    "is:pinned" | "is:archived" | "is:encrypted" | "has:file" | "has:todo"
                )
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
            "is:archived" => n.archived_at.is_some(),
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
                5 => "待办事项",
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
    index: Option<usize>,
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
    pub(super) fn reset_finder(&mut self, w: &Window, c: &mut Context<Self>) {
        self.finder.index = None;
        self.finder.last_pointer = Some(w.mouse_position());
        self.finder.scroll.set_offset(Default::default());
        self.finder.invalidate();
        c.notify()
    }
    #[cfg(all(test, windows))]
    pub(super) fn check_archive_finder(&mut self, id: &str, w: &mut Window, c: &mut Context<Self>) {
        self.open_palette(w, c);
        assert!(!self.finder_contains(id, c));
        self.fill_query("is:archived".into(), w, c);
        assert!(
            self.hits(c)
                .iter()
                .any(|h| matches!(&h.target,Target::Note{id:note,..} if note==id)
                    && h.meta.contains("已归档"))
        );
        self.fill_query("待办: is:archived 任务".into(), w, c);
        let results = self.hits(c);
        assert_eq!(results.len(), 1);
        assert!(
            matches!(&results[0].target, Target::Task(todos::Pin::Line{id:note,..}) if note==id)
        );
        self.choose_result(false, w, c);
        assert_eq!(self.view, "tasks");
        assert_eq!(self.active_note.as_ref().map(|n| n.id.as_str()), Some(id));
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
        let tasks_only = !pick && task_query(&raw).is_some();
        let matches = |s: &str| {
            text.is_empty()
                || s.to_lowercase().contains(text)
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
        } else if !tasks_only {
            let mut ordered = Vec::new();
            let recent: std::collections::HashMap<_, _> = self
                .workspace
                .recent
                .iter()
                .map(|v| (v.id.as_str(), v.time))
                .collect();
            let limit = if pick { 100 } else { RESULT_LIMIT };
            for n in &self.notes {
                if (raw.is_empty() && n.archived_at.is_some())
                    || (pick && (self.workspace.id() == Some(&n.id) || !self.split_eligible(n)))
                    || !q.accepts(n, self)
                {
                    continue;
                }
                let title = if text.is_empty() {
                    String::new()
                } else {
                    n.title.to_lowercase()
                };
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
                let usage = (!pick).then(|| {
                    (
                        Reverse(
                            self.workspace
                                .open_counts
                                .get(&n.id)
                                .copied()
                                .unwrap_or_default(),
                        ),
                        Reverse(recent.get(n.id.as_str()).copied()),
                        Reverse(n.updated),
                    )
                });
                offer(&mut ordered, limit, (rank, usage), || n);
                if pick && text.is_empty() && ordered.len() == limit {
                    break;
                }
            }
            for (_, n) in ordered {
                out.push(Hit {
                    name: if n.title.is_empty() {
                        "无标题".into()
                    } else {
                        n.title.clone()
                    },
                    meta: if n.archived_at.is_some() {
                        format!("已归档 · {}", self.folder_names.label(&n.folder))
                    } else {
                        self.folder_names.label(&n.folder)
                    },
                    kind: 1,
                    target: Target::Note {
                        id: n.id.clone(),
                        encrypted: n.encrypted,
                    },
                })
            }
        }
        if related && !tasks_only && q.filters.is_empty() {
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
        if !pick && !history {
            let today = mynote_core::clock::local_now().date();
            let exact = |s: &str| !text.is_empty() && s.to_lowercase() == *text;
            let mut tasks = Vec::new();
            let mut files = Vec::new();
            let pending = q.filters.iter().any(|s| s == "has:todo");
            // Search the entire task store, independent of the middle pane's date,
            // status, scroll and text filters. Note-only filters exclude standalone tasks.
            if q.filters.iter().all(|s| s == "has:todo") {
                for item in &self.todos.store.items {
                    if pending && item.done || !matches(&item.text) {
                        continue;
                    }
                    offer(
                        &mut tasks,
                        RESULT_LIMIT,
                        task_order(today, valid_date(&item.date), item.done, exact(&item.text)),
                        || Hit {
                            name: item.text.clone(),
                            meta: format!(
                                "{} · {}",
                                if item.done {
                                    "已完成"
                                } else {
                                    "独立待办"
                                },
                                item.date
                            ),
                            kind: 5,
                            target: Target::Task(todos::Pin::Item(item.id.clone())),
                        },
                    );
                }
            }
            for n in &self.notes {
                if n.encrypted || !q.accepts(n, self) {
                    continue;
                }
                if related && !tasks_only && files.len() < 100 {
                    for (name, path) in self
                        .search
                        .files(&n.id)
                        .iter()
                        .filter(|(name, _)| matches(name))
                        .take(100 - files.len())
                    {
                        files.push(Hit {
                            name: name.clone(),
                            meta: if n.archived_at.is_some() {
                                format!("已归档 · {}", n.title)
                            } else {
                                n.title.clone()
                            },
                            kind: 4,
                            target: Target::File {
                                id: n.id.clone(),
                                path: path.clone(),
                            },
                        });
                    }
                }
                if !n.ignore_tasks
                    && let Some(doc) = self.search.knowledge.get(&n.id)
                    && !doc.tasks.is_empty()
                {
                    let heading = valid_date(&n.title);
                    for task in &doc.tasks {
                        if pending && task.checked || !matches(&task.text) {
                            continue;
                        }
                        let status = if task.checked {
                            "已完成"
                        } else {
                            "笔记待办"
                        };
                        let source = if n.archived_at.is_some() {
                            "已归档 · "
                        } else {
                            ""
                        };
                        let date = nearest_task_date(today, &task.text, heading);
                        offer(
                            &mut tasks,
                            RESULT_LIMIT,
                            task_order(today, date, task.checked, exact(&task.text)),
                            || Hit {
                                name: task.text.clone(),
                                meta: format!(
                                    "{status} · {source}{} · 第 {} 行",
                                    n.title, task.line
                                ),
                                kind: 5,
                                target: Target::Task(todos::Pin::line(&n.id, task)),
                            },
                        );
                    }
                }
            }
            let first = out.iter().take_while(|h| h.kind == 1).count();
            out.splice(first..first, tasks.into_iter().map(|(_, hit)| hit));
            out.extend(files);
        }
        if !pick && !history && !tasks_only && q.filters.is_empty() {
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
        if !pick && !tasks_only && !text.is_empty() && q.filters.is_empty() {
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
        self.reset_finder(w, c)
    }
    pub(super) fn choose_result(&mut self, keep: bool, w: &mut Window, c: &mut Context<Self>) {
        if self.overlay != ActiveOverlay::Palette {
            return;
        }
        let result = self.hits(c);
        let q = self.palette_input.read(c).value().trim().to_owned();
        if self.finder.index.is_none() && q.is_empty() && !self.tab_ui.pick_side {
            return;
        }
        let Some(hit) = result.get(self.finder.index.unwrap_or(0)) else {
            return;
        };
        if let Target::Search(s) = &hit.target {
            self.fill_query(s.clone(), w, c);
            return;
        }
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
        let current = self.finder.index.filter(|&i| i < count);
        let idx = match ev.keystroke.key.as_str() {
            "down" => current.map_or(0, |i| (i + 1) % count),
            "up" => current.map_or(count - 1, |i| (i + count - 1) % count),
            _ => return false,
        };
        self.finder.index = Some(idx);
        let scroll = &self.finder.scroll;
        let (rows, _) = row_layout(&hits);
        let y = rows[idx].top;
        let h = f32::from(scroll.bounds().size.height).max(HEIGHT);
        let top = if idx == 0 {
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
            } else if task_query(&raw).is_some() {
                "没有匹配的待办事项"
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
            let chosen = self.finder.index == Some(i);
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
                .cursor_pointer()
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
                    if e.pressed_button.is_none() && a.finder.index != Some(i) {
                        a.finder.index = Some(i);
                        c.notify()
                    }
                }))
                .on_click(c.listener(move |a, _, w, c| {
                    a.finder.index = Some(i);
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
                            .max_w(if hit.kind == 5 {
                                width * 0.42
                            } else {
                                px(100.)
                            })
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
                        a.reset_finder(w, c);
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
                            let previous = std::mem::take(&mut a.workspace.searches);
                            a.offer_undo(
                                "已清空搜索历史",
                                "撤销清空",
                                c,
                                move |a, w, c| {
                                    for query in previous {
                                        if !a.workspace.searches.contains(&query) {
                                            a.workspace.searches.push(query);
                                        }
                                    }
                                    a.workspace.searches.truncate(12);
                                    a.checkpoint_workspace(true, c);
                                    a.reset_finder(w, c);
                                    a.show_toast("已恢复搜索历史", false, c);
                                },
                            );
                            a.finder.history = !a.workspace.smart_searches.is_empty();
                            a.checkpoint_workspace(true, c);
                            a.reset_finder(w, c);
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
                    .on_click(c.listener(move |a, _, w, c| {
                        let saved = &mut a.workspace.smart_searches;
                        let previous = saved.clone();
                        if saved.contains(&raw) {
                            saved.retain(|s| s != &raw)
                        } else if saved.len() < 12 {
                            saved.insert(0, raw.clone())
                        } else {
                            a.show_toast("最多收藏 12 项搜索", false, c);
                            return;
                        }
                        let expected = saved.clone();
                        let added = expected.len() > previous.len();
                        a.checkpoint_workspace(true, c);
                        a.offer_undo(
                            if added {
                                "已收藏搜索"
                            } else {
                                "已取消收藏"
                            },
                            "撤销收藏操作",
                            c,
                            move |a, w, c| {
                                if a.workspace.smart_searches != expected {
                                    a.undo_changed(c);
                                    return;
                                }
                                a.workspace.smart_searches = previous;
                                a.checkpoint_workspace(true, c);
                                a.reset_finder(w, c);
                                a.show_toast("已恢复收藏状态", false, c);
                            },
                        );
                        a.reset_finder(w, c)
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
    let hits = view.read(c).hits(c);
    let (suggestions, commands) = hits.split_at(hits.partition_point(|hit| hit.kind != 6));
    assert_eq!(commands.len(), ACTIONS.len());
    assert!(suggestions.iter().all(|hit| matches!(hit.kind, 1 | 5)));
    for (i, hit) in commands.iter().enumerate() {
        assert_eq!(hit.name, ACTIONS[i]);
        assert!(matches!(hit.target, Target::Cmd(index) if index == i));
    }
    assert!(
        view.read(c)
            .palette_input
            .read(c)
            .focus_handle(c)
            .is_focused(w)
    );
    assert_eq!(view.read(c).finder.index, None);
    view.update(c, |a, c| {
        a.choose_result(false, w, c);
        assert!(a.overlay == ActiveOverlay::Palette);
    });
    for kind in [1, 5] {
        assert!(suggestions.iter().filter(|h| h.kind == kind).count() <= RESULT_LIMIT);
    }
    let count = hits.len();
    w.dispatch_event(
        gpui::PlatformInput::KeyDown(KeyDownEvent {
            keystroke: gpui::Keystroke::parse("up").unwrap(),
            is_held: false,
            prefer_character_input: false,
        }),
        c,
    );
    w.draw(c).clear(c);
    assert_eq!(view.read(c).finder.index, Some(count - 1));
    w.dispatch_event(
        gpui::PlatformInput::KeyDown(KeyDownEvent {
            keystroke: gpui::Keystroke::parse("down").unwrap(),
            is_held: false,
            prefer_character_input: false,
        }),
        c,
    );
    w.draw(c).clear(c);
    assert_eq!(view.read(c).finder.index, Some(0));
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suggestions_take_the_best_ten_even_late_in_the_list() {
        let mut best = vec![];
        for opens in 0..150 {
            offer(&mut best, RESULT_LIMIT, Reverse(opens), || opens);
        }
        assert_eq!(
            best.into_iter().map(|(_, n)| n).collect::<Vec<_>>(),
            (140..150).rev().collect::<Vec<_>>()
        );
    }
    #[test]
    fn tasks_prefer_nearby_dates_and_exact_matches() {
        let today = valid_date("2026-12-31").unwrap();
        assert_eq!(
            nearest_task_date(today, "2026-12-01 和 2026-12-31", None),
            Some(today)
        );
        assert_eq!(
            nearest_task_date(today, "2027-01-04", Some(today)),
            Some(today)
        );
        let key = |day: &str, done| task_order(today, valid_date(day), done, false);
        assert!(key("2026-12-31", false) < key("2026-12-31", true));
        assert!(key("2027-01-01", false) < key("2026-12-29", false));
        assert!(key("2026-12-29", false) < key("", false));
        assert!(task_order(today, None, false, true) < key("2026-12-31", false));
    }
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
            ["笔记", "其他结果", "待办事项", "命令"]
        );
        assert_eq!(rows[4].top, 6. + 4. * HEADING + 4. * (HEIGHT + GAP));
        assert_eq!(total, rows[4].top + HEIGHT + 6.);
    }
    #[test]
    fn search_terms_and_aliases() {
        let q = Query::new(" @代购 #客户 has:todo after:2026-01-01 报价 USD ");
        assert_eq!(q.text, "报价 usd");
        assert_eq!(q.filters.len(), 4);
        assert_eq!(terms("待办：#客户 项目"), "项目");
        assert_eq!(terms("todo: 采购"), "采购");
        assert_eq!(terms("待办: "), "");
        assert_eq!(terms("is:archived 报价"), "报价");
        assert_eq!(aliases("客户计划"), "kehujihua\nkhjh");
        assert!(fuzzy("客户内容计划", "客计"));
        assert!(!fuzzy("客户", "户客"));
    }
}
