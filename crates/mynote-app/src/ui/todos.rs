//! Native middle pane. Task identity is independent of the visual row number.
use super::helpers::{FormInput, Pressable as _, action_btn};
use super::*;
use gpui::{AnyElement, MouseButton, MouseDownEvent, StatefulInteractiveElement};
use gpui_component::{Icon, input::Textarea, scroll::ScrollableElement as _};
use gpui_kit_assets::IconName;
use jiff::{Span, civil::Date};
use mynote_core::{
    knowledge::TaskLine,
    todos::{self as core, Delta, LineEdit, TodoItem, TodoStore},
};
use std::{
    collections::{BTreeMap, VecDeque},
    time::Instant,
};

mod card;
mod detail;
mod home;
mod motion;
pub(super) use card::Pin;

const ROW: f32 = 62.;
const EDIT_PAGE: usize = 8;
fn today() -> Date {
    mynote_core::clock::local_now().date()
}
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Position {
    filter: usize,
    date: Option<Date>,
    top: String,
    offset: f32,
    pub(super) selected: String,
    desktop: card::Desktop,
}

fn task_key(id: &str, line: &TaskLine) -> String {
    // An external insertion can put an unrelated task at the same byte offset.
    let mut hash = DefaultHasher::new();
    line.text.hash(&mut hash);
    line.checked.hash(&mut hash);
    line.line.hash(&mut hash);
    format!("note:{id}:{}:{:016x}", line.offset, hash.finish())
}

#[derive(Clone)]
pub(super) struct Row {
    pub key: String,
    pub item: Option<TodoItem>,
    pub(super) line: Option<(String, TaskLine)>,
    pub(super) text: String,
    meta: String,
    pub(super) done: bool,
    pub(super) date: Option<Date>,
}
impl Row {
    fn order(&self, day: Date) -> (u8, Option<Date>, bool, std::cmp::Reverse<i64>) {
        if self.done {
            return (
                4,
                None,
                self.item.is_none(),
                std::cmp::Reverse(
                    self.item
                        .as_ref()
                        .and_then(|t| t.completed_at)
                        .unwrap_or_default(),
                ),
            );
        }
        let group = match self.date {
            None => 3,
            Some(d) if d < day => 0,
            Some(d) if d == day => 1,
            _ => 2,
        };
        (
            group,
            self.date,
            self.item.is_none(),
            std::cmp::Reverse(self.item.as_ref().map_or(0, |t| t.created_at)),
        )
    }
}
fn sort_tasks(
    rows: &mut [Row],
    sort: super::list_sort::ListSort,
    notes: &[mynote_core::NoteSummary],
    day: Date,
) {
    use super::list_sort::{self, ListSort};
    use std::cmp::Reverse;
    match sort {
        ListSort::Default => rows.sort_by_key(|r| r.order(day)),
        ListSort::Title => rows.sort_by_cached_key(|r| list_sort::title_key(&r.text)),
        _ => {
            // Note task lines have no timestamp or provenance of their own.
            let by_id: HashMap<_, _> = notes.iter().map(|n| (n.id.as_str(), n)).collect();
            rows.sort_by_cached_key(|r| {
                let note = r
                    .line
                    .as_ref()
                    .and_then(|(id, _)| by_id.get(id.as_str()).copied());
                let item = r.item.as_ref();
                match sort {
                    ListSort::Kind => (note.map_or(0, |n| 1 + list_sort::kind(n)), Reverse(0)),
                    ListSort::Source => (note.map_or(0, |n| 1 + list_sort::source(n)), Reverse(0)),
                    ListSort::Modified => (
                        0,
                        Reverse(
                            item.map_or_else(|| note.map_or(0, |n| n.updated), |t| t.updated_at),
                        ),
                    ),
                    ListSort::Created => (
                        0,
                        Reverse(
                            item.map_or_else(|| note.map_or(0, |n| n.created), |t| t.created_at),
                        ),
                    ),
                    _ => unreachable!(),
                }
            })
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Dialog {
    #[default]
    Edit,
    Filter,
    Date,
    Delete,
    Recovery,
}
#[derive(Default)]
struct Form {
    kind: Dialog,
    rows: Vec<Row>,
    inputs: Vec<Entity<InputState>>,
    draft: Option<Entity<TextareaState>>,
    caret: Option<Entity<editor::SmoothCaretOverlay>>,
    calendar_open: bool,
    values: Vec<String>,
    page: usize,
    _subs: Vec<Subscription>,
    date: Date,
    month: Date,
    shortcut: Option<usize>,
    from_editor: bool,
    pin_new: bool,
}
impl Form {
    fn capture(&mut self, c: &App) {
        if let Some(input) = &self.draft {
            // Markdown todo records have one logical line. Wrap visually and fold pasted lines.
            self.values[0] = input
                .read(c)
                .value()
                .split(['\r', '\n'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            return;
        }
        for (value, field) in self
            .values
            .iter_mut()
            .skip(self.page * EDIT_PAGE)
            .zip(&self.inputs)
        {
            *value = field.read(c).value().trim().to_owned();
        }
    }
    fn show_page(&mut self, page: usize, w: &mut Window, c: &mut Context<MyNoteApp>) {
        self.page = page;
        self._subs.clear();
        self.inputs.clear();
        self.draft = None;
        self.caret = None;
        if self.values.len() == 1 && self.rows.iter().all(|row| row.item.is_some()) {
            let input = c.new(|c| {
                TextareaState::new(w, c)
                    .soft_wrap(true)
                    .placeholder("输入待办内容…")
            });
            input.update(c, |i, c| {
                i.set_value(self.values[0].clone(), w, c);
                // Unlike a single-line input, TextareaState resets to 0 on set_value.
                let end = i.text().len();
                i.set_selected_range(end..end, c);
                i.focus(w, c);
            });
            self._subs.push(c.observe(&input, |_, input, c| {
                let state = input.read(c);
                if state.is_composing() || !state.decorations().is_empty() {
                    input.update(c, editor::sync_ime_runs);
                }
            }));
            self.caret =
                Some(c.new(|c| editor::SmoothCaretOverlay::for_textarea(&input, t::bg2(), c)));
            self.draft = Some(input);
            c.notify();
            return;
        }
        for value in self.values.iter().skip(page * EDIT_PAGE).take(EDIT_PAGE) {
            let field = c.new(|c| InputState::new(w, c).placeholder("输入待办内容"));
            field.update(c, |s, c| s.set_value(value.clone(), w, c));
            self._subs
                .push(c.subscribe_in(&field, w, |a, _, ev: &InputEvent, w, c| {
                    if matches!(ev, InputEvent::PressEnter { .. })
                        && a.overlay == ActiveOverlay::Todo
                    {
                        a.submit_todo(w, c)
                    }
                }));
            self.inputs.push(field);
        }
        if let Some(first) = self.inputs.first() {
            first.update(c, |s, c| s.focus(w, c));
        }
        c.notify();
    }
}
#[derive(Clone)]
struct NoteChange {
    base: Note,
    body: Option<String>,
    ignore: Option<bool>,
    keys: Vec<String>,
}
type Draft = (Vec<Row>, Vec<String>, Date);
#[derive(Clone, Default)]
struct Job {
    pin_new: Option<String>,
    draft: Option<Draft>,
    items: Vec<Delta>,
    notes: Vec<NoteChange>,
    undo: bool,
    undo_label: &'static str,
    completing: Vec<(String, Pin)>,
    restore_links: Option<Box<TaskLinks>>,
    recover: Option<String>,
    keys: Vec<String>,
}
// Task identity can move when a Markdown line is removed. Restore only
// references changed by this write and still matching its result.
#[derive(Clone)]
struct TaskLinks {
    pins: Option<(Vec<Pin>, Vec<Pin>)>,
    reminders: Vec<(
        String,
        super::reminders::Reminder,
        Option<super::reminders::Reminder>,
    )>,
}
impl TaskLinks {
    fn restore(self, app: &mut MyNoteApp, out: &Outcome, c: &mut Context<MyNoteApp>) {
        let saved = |pin: &Pin| match pin {
            Pin::Item(_) => out.store.is_some(),
            Pin::Line { id, .. } => out.notes.iter().any(|n| &n.id == id),
        };
        if self.pins.is_none() && self.reminders.is_empty() {
            return;
        }
        let ws = &mut app.workspace;
        if let Some((before, after)) = self.pins
            && ws.todo.desktop.pins == after
        {
            if out.error.is_none() {
                ws.todo.desktop.pins = before;
            } else {
                // Keep failed sources at their post-edit locations.
                let mut pins = after.into_iter().filter(|p| !saved(p)).collect::<Vec<_>>();
                for (index, pin) in before.into_iter().enumerate().filter(|(_, p)| saved(p)) {
                    pins.insert(index.min(pins.len()), pin);
                }
                ws.todo.desktop.pins = pins;
            }
        }
        for (key, old, after) in self.reminders {
            if matches!(&old.target, super::reminders::Target::Task(pin) if saved(pin))
                && ws.reminders.get(&key) == after.as_ref()
                && !ws
                    .reminders
                    .iter()
                    .any(|(other, r)| other != &key && r.target == old.target)
            {
                ws.reminders.insert(key, old);
            }
        }
        app.persist_alarms(c);
    }
}

#[derive(Default)]
struct Outcome {
    store: Option<TodoStore>,
    notes: Vec<Note>,
    undo: Job,
    failed: Vec<String>,
    error: Option<String>,
}
impl Job {
    fn copy_draft((rows, values, date): Draft) -> Self {
        let mut job = Self {
            undo: true,
            ..Default::default()
        };
        for (i, value) in values.iter().enumerate() {
            let day = if rows.len() > 1 {
                rows.get(i).and_then(|row| row.date).unwrap_or(date)
            } else {
                date
            };
            let item = TodoItem::new(value.clone(), day.to_string());
            job.keys.push(item.id.clone());
            job.items.push((None, Some(item)));
        }
        job.draft = Some((rows, values, date));
        job
    }
    fn write(self, backend: Arc<AppBackend>, root: std::path::PathBuf) -> anyhow::Result<Outcome> {
        let v = backend
            .vault
            .read()
            .map_err(|_| anyhow::anyhow!("无法访问笔记库"))?;
        anyhow::ensure!(v.root() == root && !v.locked(), "笔记库已切换");
        backend.mark_internal_write();
        let mut out = Outcome::default();
        if let Some(name) = self.recover {
            out.store = Some(v.recover_todos(&name)?);
            return Ok(out);
        }
        if !self.items.is_empty() {
            match v.change_todos(&self.items) {
                Ok(store) => {
                    out.store = Some(store);
                    if self.undo {
                        out.undo.items = self.items.into_iter().map(|(a, b)| (b, a)).collect()
                    }
                }
                Err(e) => {
                    out.error = Some(e.to_string());
                    out.failed.extend(
                        self.items
                            .iter()
                            .filter_map(|(a, b)| a.as_ref().or(b.as_ref()).map(|i| i.id.clone())),
                    )
                }
            }
        }
        for patch in self.notes {
            match v.change_task_note(&patch.base, patch.body, patch.ignore) {
                Ok(note) => {
                    if self.undo {
                        out.undo.notes.push(NoteChange {
                            base: note.clone(),
                            body: patch.ignore.is_none().then_some(patch.base.body),
                            ignore: patch.ignore.map(|_| patch.base.ignore_tasks),
                            keys: patch.keys,
                        })
                    }
                    out.notes.push(note);
                }
                Err(e) => {
                    out.error = Some(e.to_string());
                    out.failed.extend(patch.keys)
                }
            }
        }
        Ok(out)
    }
}
#[derive(Default)]
pub(super) struct TodoUi {
    home: Option<home::Today>,
    pub(super) store: TodoStore,
    item_index: std::cell::OnceCell<HashMap<String, usize>>,
    pub rows: Vec<Row>,
    pub pending: usize,
    pub late: usize,
    pub loaded: bool,
    loading: bool,
    reload: bool,
    error: Option<String>,
    conflicts: Vec<String>,
    pub menu: Option<(gpui::Point<gpui::Pixels>, Option<Row>)>,
    form: Form,
    queue: VecDeque<Job>,
    pub busy: bool,
    pub stamp: Option<(u64, Date, usize, Option<Date>, String, bool)>,
    pub(super) active: bool,
    pub(super) detail: Option<String>,
    query: String,
    restore: bool,
    reveal: Option<String>,
    pub glide: Option<(Instant, f64, f64, usize, usize)>,
    pub jump: Option<(String, TaskLine, usize)>,
    pub highlight: Option<(usize, Instant, usize)>,
    write_generation: u64,
    show_ignored: bool,
    ticks: HashMap<Pin, motion::Tick>,
    toggled: HashSet<Pin>,
    sort_at: Option<Instant>,
    reflow: Option<motion::Reflow>,
    card: card::Handle,
    #[cfg(all(test, windows))]
    pub first_text: ScrollHandle,
    #[cfg(all(test, windows))]
    pub row_probe: helpers::ChoiceProbe,
    #[cfg(all(test, windows))]
    pub filter_probe: helpers::ChoiceProbe,
    #[cfg(all(test, windows))]
    pub calendar_probe: helpers::ChoiceProbe,
    #[cfg(all(test, windows))]
    pub quick_probe: helpers::ChoiceProbe,
    #[cfg(all(test, windows))]
    pub toggle_probe: ScrollHandle,
    retry: Option<Draft>,
    flash: Option<(String, Instant)>,
}
impl MyNoteApp {
    pub(super) fn task_state_confirmed(&self) -> bool {
        self.todos.loaded
            && !self.todos.loading
            && !self.todos.busy
            && !self.todos.reload
            && self.todos.queue.is_empty()
            && self.todos.error.is_none()
            && !self.pending_refresh
            && self.refresh_job.is_none()
            && self.catalog_job.is_none()
    }
    pub(super) fn load_todos(&mut self, cx: &mut Context<Self>) {
        if self.guard.locked {
            return;
        }
        if self.todos.loading || self.todos.busy {
            self.todos.reload = true;
            return;
        }
        let session = self.session.clone();
        let generation = self.todos.write_generation;
        self.todos.loading = true;
        self.todos.reload = false;
        let backend = self.backend.clone();
        let root = self.config.vault_path.clone();
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let vault = backend
                        .vault
                        .read()
                        .map_err(|_| anyhow::anyhow!("笔记库不可用"))?;
                    anyhow::ensure!(!vault.locked() && vault.root() == root, "笔记库已切换");
                    Ok::<_, anyhow::Error>((vault.load_todos()?, vault.todo_conflicts()?))
                })
                .await;
            let _ = weak.update(cx, |a, c| {
                if !Arc::ptr_eq(&a.session, &session) || a.guard.locked {
                    return;
                }
                a.todos.loading = false;
                if !a.todos.busy && generation == a.todos.write_generation {
                    match result {
                        Ok((store, conflicts)) => {
                            a.todos.loaded = true;
                            a.todos.item_index.take();
                            a.finder.invalidate();
                            a.todos.store = store;
                            a.todos.conflicts = conflicts;
                            a.todos.stamp = None;
                            a.todos.error = None;
                        }
                        Err(e) => {
                            a.todos.error = Some(e.to_string());
                            a.show_toast(format!("待办加载失败 · {e}"), false, c)
                        }
                    }
                } else {
                    a.todos.reload = true
                }
                if a.todos.reload && !a.todos.busy {
                    a.load_todos(c)
                }
                c.notify();
            });
        })
        .detach()
    }
    pub(super) fn open_tasks(&mut self, w: &mut Window, c: &mut Context<Self>) {
        if self.view == "tasks" {
            return;
        }
        self.open_recent(w, c);
        if self.saving {
            return;
        }
        self.view = "tasks".into();
        self.todos.restore = true;
        let query = self.todos.query.clone();
        self.search_input.update(c, |s, c| s.set_value(query, w, c));
        c.notify()
    }
    pub(super) fn reset_task_order(&mut self) {
        self.workspace.todo.top.clear();
        self.workspace.todo.offset = 0.;
        self.todos.restore = false;
        self.todos.reveal = None;
        self.todos.stamp = None;
        // Explicit reordering replaces the frozen multi-select order, not the selected IDs.
        self.todos.ticks.clear();
        self.todos.toggled.clear();
        self.todos.reflow = None;
        self.todos.rows.clear();
        self.tab_ui.task_scroll.set_offset(Default::default());
    }

    pub(super) fn prepare_todos(&mut self, window: &mut Window, c: &mut Context<Self>) {
        self.sync_todo_card(window, c);
        let active = self.view == "tasks";
        if !active
            || self.workspace.id().is_some()
            || self.active_note.is_some()
            || self.todos.detail.as_ref().is_some_and(|id| {
                self.todos.loaded && !self.todos.store.items.iter().any(|item| &item.id == id)
            })
        {
            self.todos.detail = None;
        }
        if self.todos.active && !active {
            self.todos.menu = None;
            self.todos.jump = None;
        }
        if active {
            self.todos.query = self.search_input.read(c).value().to_string()
        }
        if self.todos.active && !active {
            self.search_input
                .update(c, |input, c| input.set_value("", window, c));
        }
        self.todos.active = active;
        let day = today();
        if self.workspace.todo.filter > 6 {
            self.workspace.todo.filter = 0;
        }
        let p = &self.workspace.todo;
        let q = self.todos.query.trim().to_lowercase();
        let stamp = (
            self.search.revision,
            day,
            p.filter,
            p.date,
            q.clone(),
            active,
        );
        if !active
            || c.reduce_motion()
            || self.batch.enabled
            || self.todos.stamp.as_ref().is_some_and(|old| old.4 != q)
        {
            self.todos.reflow = None;
            self.todos.toggled.clear();
        }
        if let Some(flow) = &self.todos.reflow {
            if flow.progress(Instant::now()) >= 1. {
                self.todos.reflow = None;
            } else {
                window.request_animation_frame();
            }
        }
        if !self.todos.ticks.is_empty()
            && self.todos.sort_at.is_some_and(|end| Instant::now() >= end)
        {
            self.todos.ticks.clear();
            self.todos.stamp = None;
        }
        let on_home = self.active_note.is_none() && !self.is_trash_view();
        if self.todos.stamp.as_ref() == Some(&stamp) && on_home == self.todos.home.is_some() {
            return;
        }
        self.todos.stamp = Some(stamp);
        let mut preview = on_home.then(|| match &self.todos.home {
            Some(previous) if !self.todos.ticks.is_empty() => home::Today::holding(previous),
            _ => home::Today::default(),
        });
        // Keep changing tasks in their original slots until both ink channels settle.
        let holding = active && !self.todos.ticks.is_empty() && !self.batch.enabled;
        let slots: HashMap<_, _> = if holding {
            self.todos
                .rows
                .iter()
                .enumerate()
                .map(|(i, row)| (row.pin(), i))
                .collect()
        } else {
            HashMap::new()
        };
        let mut rows = vec![];
        let mut pending = 0;
        let mut late = 0;
        let target = match p.filter {
            5 => Some(day),
            6 => p.date,
            _ => None,
        };
        let mut accept = |done: bool, date: Option<Date>, solo: bool, date_hit: bool| {
            if !done {
                pending += 1;
                if date.is_some_and(|d| d < day) {
                    late += 1
                }
            }
            active
                && match p.filter {
                    1 => !solo,
                    2 => solo,
                    3 => !done,
                    4 => done,
                    5 | 6 => date_hit,
                    _ => true,
                }
        };
        for t in &self.todos.store.items {
            let date = core::valid_date(&t.date);
            let show = (accept(t.done, date, true, date == target)
                || (holding && slots.contains_key(&Pin::Item(t.id.clone()))))
                && (q.is_empty() || t.text.to_lowercase().contains(&q) || t.date.contains(&q));
            let row = || Row {
                key: t.id.clone(),
                item: Some(t.clone()),
                text: t.text.clone(),
                meta: format!("独立待办 · {}", t.date),
                line: None,
                done: t.done,
                date,
            };
            if show {
                rows.push(row());
            }
            if date == Some(day)
                && let Some(preview) = &mut preview
            {
                preview.include(t.done, row);
            }
        }
        if !active && !on_home {
            self.todos.home = None;
            let (extra, overdue) = self.search.task_counts(day);
            self.todos.pending = pending + extra;
            self.todos.late = late + overdue;
            return;
        }
        for n in &self.notes {
            let Some(doc) = self.search.knowledge.get(&n.id) else {
                continue;
            };
            if doc.tasks.is_empty() || n.encrypted || n.ignore_tasks {
                continue;
            }
            let heading = core::valid_date(&n.title);
            let note_hit = !active
                || q.is_empty()
                || format!(
                    "{} {} {}",
                    n.title,
                    self.folder_names.label(&n.folder),
                    n.tags.join(" ")
                )
                .to_lowercase()
                .contains(&q);
            for t in &doc.tasks {
                let mut dates = core::dates(&t.text);
                let date = dates.next().or(heading);
                let matches_date = |d| {
                    heading == Some(d) || date == Some(d) || core::dates(&t.text).any(|v| v == d)
                };
                let hit = target.is_some_and(matches_date);
                let show = (accept(t.checked, date, false, hit)
                    || (holding && slots.contains_key(&Pin::line(&n.id, t))))
                    && (note_hit || t.text.to_lowercase().contains(&q));
                let row = || Row {
                    key: task_key(&n.id, t),
                    item: None,
                    line: Some((n.id.clone(), t.clone())),
                    text: t.text.clone(),
                    meta: format!("{} · 第 {} 行", n.title, t.line),
                    done: t.checked,
                    date,
                };
                if show {
                    rows.push(row());
                }
                if let Some(preview) = &mut preview
                    && matches_date(day)
                {
                    preview.include(t.checked, row);
                }
            }
        }
        self.todos.home = preview;
        self.todos.pending = pending;
        self.todos.late = late;
        if !active {
            return;
        }
        if holding {
            rows.sort_by_cached_key(|r| slots.get(&r.pin()).copied().unwrap_or(usize::MAX));
        } else if self.batch.enabled && !self.todos.rows.is_empty() {
            let previous: HashMap<_, _> = self
                .todos
                .rows
                .iter()
                .enumerate()
                .map(|(i, r)| (r.key.as_str(), i))
                .collect();
            rows.sort_by_key(|r| previous.get(r.key.as_str()).copied().unwrap_or(usize::MAX))
        } else {
            sort_tasks(&mut rows, self.list_sort(), &self.notes, day);
        }
        if self.batch.enabled {
            let visible: HashSet<_> = rows.iter().map(|r| r.key.as_str()).collect();
            self.batch.ids.retain(|key| visible.contains(key.as_str()));
            if self.batch.ids.is_empty() {
                self.batch = Default::default();
                self.todos.menu = None;
            }
        }
        if !holding && !self.todos.toggled.is_empty() {
            let changed = std::mem::take(&mut self.todos.toggled);
            if active
                && !c.reduce_motion()
                && !self.batch.enabled
                && let Some(start) = self.todos.sort_at.take()
                && start.elapsed() < motion::REFLOW_TIME
            {
                self.todos.reflow =
                    motion::Reflow::between(&self.todos.rows, &rows, &changed, start);
                if self.todos.reflow.is_some() {
                    window.request_animation_frame();
                }
            }
        } else if self.todos.reflow.is_some()
            && (rows.len() != self.todos.rows.len()
                || rows
                    .iter()
                    .zip(&self.todos.rows)
                    .any(|(a, b)| a.pin() != b.pin()))
        {
            self.todos.reflow = None;
        }
        self.todos.rows = rows;
        if self.todos.restore
            && (p.top.is_empty()
                || self.todos.rows.iter().any(|r| r.key == p.top)
                || self.catalog_job.is_none() && self.todos.loaded)
        {
            self.todos.restore = false;
            let idx = self
                .todos
                .rows
                .iter()
                .position(|r| r.key == p.top)
                .unwrap_or_default();
            self.tab_ui.task_scroll.set_offset(gpui::point(
                px(0.),
                px(-(idx as f32 * ROW + p.offset.max(0.))),
            ));
        }
        if let Some(key) = self.todos.reveal.take()
            && let Some(i) = self.todos.rows.iter().position(|r| r.key == key)
        {
            self.tab_ui
                .task_scroll
                .set_offset(gpui::point(px(0.), px(-(i.saturating_sub(2) as f32 * ROW))));
        }
    }
    pub(super) fn offer_captured_todos(&mut self, items: Vec<Delta>, c: &mut Context<Self>) {
        let inverse = Job {
            keys: items
                .iter()
                .filter_map(|(_, item)| item.as_ref().map(|i| i.id.clone()))
                .collect(),
            items: items.into_iter().map(|(old, new)| (new, old)).collect(),
            restore_links: Some(Box::new(TaskLinks {
                pins: None,
                reminders: Vec::new(),
            })),
            ..Default::default()
        };
        self.offer_undo(
            "已加入今日待办",
            "撤销新建",
            c,
            move |a, w, c| a.enqueue_todos(inverse, w, c),
        );
        if let Some(entry) = self.undo.as_mut() {
            entry.task_change = true;
        }
    }

    fn enqueue_todos(&mut self, job: Job, w: &mut Window, c: &mut Context<Self>) {
        self.todos.write_generation = self.todos.write_generation.wrapping_add(1);
        let removed: HashSet<_> = job
            .items
            .iter()
            .filter_map(|(old, _)| old.as_ref().map(|i| &i.id))
            .collect();
        self.todos.item_index.take();
        self.todos.store.items.retain(|i| !removed.contains(&i.id));
        self.todos
            .store
            .items
            .extend(job.items.iter().filter_map(|(_, new)| new.clone()));
        for p in &job.notes {
            let mut n = p.base.clone();
            if let Some(b) = &p.body {
                n.body = b.clone()
            }
            if let Some(v) = p.ignore {
                n.ignore_tasks = v
            }
            self.search.update(&n);
        }
        self.todos.stamp = None;
        self.todos.queue.push_back(job);
        self.next_todo(w, c);
        c.notify()
    }
    fn next_todo(&mut self, w: &mut Window, c: &mut Context<Self>) {
        if self.todos.busy {
            return;
        }
        let Some(mut job) = self.todos.queue.pop_front() else {
            if self.todos.reload {
                self.load_todos(c)
            }
            return;
        };
        self.todos.busy = true;
        let session = self.session.clone();
        let backend = self.backend.clone();
        let root = self.config.vault_path.clone();
        let keys = std::mem::take(&mut job.keys);
        let recover = job.recover.is_some();
        let reversing = job.restore_links.is_some();
        let restore_links = job.restore_links.take();
        let reversible = job.undo;
        let completing = std::mem::take(&mut job.completing);
        let label = if job.undo_label.is_empty() {
            "撤销待办操作"
        } else {
            job.undo_label
        };
        let retry = job.draft.take();
        let pin_new = job.pin_new.take();
        let pin_epoch = self.todos.card.pin_epoch;
        let changes = if self.workspace.reminders.is_empty() {
            self.workspace.todo.desktop.changed_pins(&job)
        } else {
            let mut tracked = self.workspace.todo.desktop.clone();
            tracked
                .pins
                .extend(
                    self.workspace
                        .reminders
                        .values()
                        .filter_map(|r| match &r.target {
                            super::reminders::Target::Task(pin) => Some(pin.clone()),
                            _ => None,
                        }),
                );
            tracked.changed_pins(&job)
        };
        c.spawn_in(w, async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { job.write(backend, root) })
                .await;
            let _ = Self::update_owner(&weak, cx, |a, w, c| {
                if !Arc::ptr_eq(&a.session, &session) {
                    return;
                }
                a.todos.busy = false;
                if a.guard.locked {
                    return;
                }
                let out = result.unwrap_or_else(|e| Outcome {
                    failed: keys.clone(),
                    error: Some(e.to_string()),
                    ..Default::default()
                });
                let before_pins = a.workspace.todo.desktop.pins.clone();
                let before_alarms = a.workspace.reminders.clone();
                if out.store.is_some()
                    && a.todos.card.pin_epoch == pin_epoch
                    && let Some(id) = pin_new
                {
                    let pins = &mut a.workspace.todo.desktop.pins;
                    let pin = Pin::Item(id);
                    if !pins.contains(&pin) {
                        pins.insert(0, pin)
                    }
                }
                if !changes.is_empty() && !reversing {
                    let apply_change = |pin: &mut Pin| {
                        if let Some(next) = changes.get(pin) {
                            let saved = match pin {
                                Pin::Item(_) => out.store.is_some(),
                                Pin::Line { id, .. } => out.notes.iter().any(|n| n.id == *id),
                            };
                            if saved {
                                let Some(next) = next else { return false };
                                *pin = next.clone();
                            }
                        }
                        true
                    };
                    a.workspace.reminders.retain(|_, r| match &mut r.target {
                        super::reminders::Target::Task(pin) => apply_change(pin),
                        _ => true,
                    });
                    a.workspace.todo.desktop.pins.retain_mut(apply_change);
                }
                let ok = out.store.is_some() || !out.notes.is_empty();
                if ok {
                    a.guard.local_change(&a.config, true);
                }
                if ok && let Some(links) = restore_links {
                    links.restore(a, &out, c);
                }
                if let Some(store) = out.store
                    && a.todos.queue.is_empty()
                {
                    a.todos.item_index.take();
                    a.finder.invalidate();
                    a.todos.store = store
                }
                if !out.notes.is_empty() {
                    let updated: HashMap<_, _> = out.notes.iter().map(|n| (n.id.as_str(), n)).collect();
                    for entry in &mut a.notes {
                        if let Some(note) = updated.get(entry.id.as_str()) {
                            *entry = NoteSummary::from(*note);
                        }
                    }
                    a.notes
                        .sort_by_key(|n| std::cmp::Reverse((n.pinned, n.updated)));
                }
                for n in out.notes {
                    if a.catalog_job.is_some() || a.refresh_job.is_some() {
                        a.catalog_edits.insert(n.id.clone());
                    }
                    if !a
                        .todos
                        .queue
                        .iter()
                        .any(|job| job.notes.iter().any(|p| p.base.id == n.id))
                    {
                        a.search.update(&n);
                        if !a.saving
                            && a.save_inflight.is_none()
                            && a.active_note.as_ref().is_some_and(|v| v.id == n.id)
                        {
                            a.passive_select(Some(n.id.clone()), w, c)
                        }
                    }
                    desktop_card::DesktopCardManager::sync_note(&n.id, c);
                }
                let mut inverse = out.undo;
                if reversible && ok {
                    // Retire alarms for completed tasks now, so undo can put
                    // them back even when the next notification poll ran.
                    let completed: HashSet<_> = completing
                        .into_iter()
                        .filter_map(|(key, pin)| (!out.failed.contains(&key)).then_some(pin))
                        .collect();
                    a.workspace.reminders.retain(|_,r|!matches!(&r.target,super::reminders::Target::Task(pin) if completed.contains(pin)));
                    let after = &a.workspace.todo.desktop.pins;
                    let pins = (&before_pins != after).then(|| (before_pins, after.clone()));
                    let reminders = before_alarms
                        .into_iter()
                        .filter_map(|(id, old)| {
                            let current = a.workspace.reminders.get(&id);
                            (current != Some(&old)).then(|| (id, old, current.cloned()))
                        })
                        .collect();
                    let links = TaskLinks { pins, reminders };
                    if links.pins.is_some() || !links.reminders.is_empty() {
                        a.persist_alarms(c);
                    }
                    inverse.restore_links = Some(Box::new(links));
                    inverse.keys = keys
                        .iter()
                        .filter(|key| !out.failed.contains(key))
                        .cloned()
                        .collect();
                }
                if recover {
                    a.todos.reload = true
                }
                let message = if let Some(error) = out.error {
                    if let Some((mut rows, mut values, date)) = retry {
                        // A standalone copy is written atomically under fresh IDs.
                        // If every write failed, keep the entire original draft.
                        if !rows.is_empty() && ok {
                            let failed: HashSet<_> = out.failed.iter().collect();
                            (rows, values) = rows
                                .into_iter()
                                .zip(values)
                                .filter(|(row, _)| failed.contains(&row.key))
                                .unzip();
                        }
                        if !values.is_empty() {
                            a.todos.retry = Some((rows, values, date));
                        }
                    }
                    a.todos.reload = true;
                    a.pending_refresh = true;
                    if a.view == "tasks" && keys.len() > 1 {
                        a.batch.enabled = true;
                        a.batch.view = a.view.clone();
                        a.batch.ids = out.failed.iter().cloned().collect()
                    }
                    format!(
                        "成功 {} 项，失败 {} 项 · {error}",
                        keys.len().saturating_sub(out.failed.len()),
                        out.failed.len().max(1)
                    )
                } else if reversing {
                    "已撤销待办操作".into()
                } else if keys.len() > 1 {
                    format!("已更新 {} 项待办", keys.len())
                } else {
                    "待办已更新".into()
                };
                if !inverse.items.is_empty() || !inverse.notes.is_empty() {
                    a.offer_undo(message, label, c, move |a, w, c| {
                        a.enqueue_todos(inverse, w, c)
                    });
                    if let Some(entry) = a.undo.as_mut() {
                        entry.task_change = true;
                    }
                } else {
                    a.show_toast(message, false, c);
                }
                a.todos.stamp = None;
                a.next_todo(w, c);
                c.notify();
            });
        })
        .detach()
    }

    fn ignore_tasks(&mut self, id: &str, value: bool, w: &mut Window, c: &mut Context<Self>) {
        if self.saving || self.save_inflight.is_some() {
            self.show_toast("笔记正在保存，请稍后重试", false, c);
            return;
        }
        let Some(base) = self.search.cached(id).cloned() else {
            self.show_toast("笔记尚未加载", false, c);
            return;
        };
        let keys = vec![id.to_string()];
        self.enqueue_todos(
            Job {
                notes: vec![NoteChange {
                    base,
                    body: None,
                    ignore: Some(value),
                    keys: keys.clone(),
                }],
                keys,
                undo: true,
                ..Default::default()
            },
            w,
            c,
        )
    }
    pub(super) fn set_filter(&mut self, i: usize, c: &mut Context<Self>) {
        self.batch = Default::default();
        self.todos.show_ignored = false;
        self.todos.ticks.clear();
        self.todos.toggled.clear();
        self.todos.reflow = None;
        self.workspace.todo.filter = i;
        self.workspace.todo.top.clear();
        self.workspace.todo.offset = 0.;
        self.todos.restore = false;
        self.todos.stamp = None;
        self.tab_ui.task_scroll.set_offset(Default::default());
        c.notify()
    }
    pub(super) fn new_todo(&mut self, text: String, w: &mut Window, c: &mut Context<Self>) {
        self.todo_form(Dialog::Edit, vec![], text, w, c)
    }
    pub(super) fn has_task_draft(&self, id: &str) -> bool {
        let refers = |row: &Row| row.line.as_ref().is_some_and(|(key, _)| key == id);
        (self.overlay == ActiveOverlay::Todo && self.todos.form.rows.iter().any(refers))
            || self
                .todos
                .retry
                .as_ref()
                .is_some_and(|(rows, _, _)| rows.iter().any(refers))
    }

    pub(super) fn hide_note_tasks(&mut self, id: &str, c: &mut Context<Self>) {
        let refers = |row: &Row| row.line.as_ref().is_some_and(|(key, _)| key == id);
        let t = &mut self.todos;
        t.stamp = None;
        t.rows.retain(|r| !refers(r));
        if t.menu
            .as_ref()
            .is_some_and(|(_, row)| row.as_ref().is_some_and(refers))
        {
            t.menu = None;
        }
        if t.jump.as_ref().is_some_and(|(key, _, _)| key == id) {
            t.jump = None;
        }
        if self.undo.as_ref().is_some_and(|u| u.task_change) {
            self.undo = None;
        }
        if t.form.rows.iter().any(refers) {
            t.form = Form::default();
            if self.overlay == ActiveOverlay::Todo {
                self.close_overlay(c);
            }
            if self.closing_overlay == Some(ActiveOverlay::Todo) {
                self.closing_overlay = None;
            }
        }
    }

    pub(super) fn release_todo_form(&mut self) {
        self.todos.form = Form::default();
    }
    fn todo_form(
        &mut self,
        kind: Dialog,
        rows: Vec<Row>,
        text: String,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        let date = if kind == Dialog::Filter {
            self.workspace.todo.date
        } else {
            rows.first().and_then(|r| r.date)
        }
        .unwrap_or_else(today);
        let form = Form {
            kind,
            date,
            month: date.first_of_month(),
            from_editor: !text.is_empty(),
            rows,
            ..Default::default()
        };
        self.todos.form = form;
        self.open_overlay(ActiveOverlay::Todo, c);
        if kind == Dialog::Edit {
            let form = &mut self.todos.form;
            form.values = if form.rows.is_empty() {
                vec![text]
            } else {
                form.rows.iter().map(|r| r.text.clone()).collect()
            };
            form.show_page(0, w, c);
        } else {
            self.modal_focus_pending = true
        }
    }
    pub(super) fn todo_action(&mut self, label: &str, w: &mut Window, c: &mut Context<Self>) {
        let rows = self
            .todos
            .rows
            .iter()
            .filter(|r| self.batch.ids.contains(&r.key))
            .cloned()
            .collect();
        self.on_tasks(label, rows, w, c)
    }
    fn on_tasks(&mut self, label: &str, rows: Vec<Row>, w: &mut Window, c: &mut Context<Self>) {
        if rows.is_empty() {
            return;
        }
        match label {
            "钉到桌面" | "从桌面移除" => self.pin_todos(&rows, label == "钉到桌面", w, c),
            "多选" => {
                w.focus(&self.list_focus, c);
                self.select_batch(rows[0].key.clone(), false, c)
            }
            "忽略此笔记的待办" => {
                if let Some((id, _)) = &rows[0].line {
                    self.ignore_tasks(id, true, w, c)
                }
            }
            "编辑" => self.todo_form(Dialog::Edit, rows, String::new(), w, c),
            "改期" | "修改日期" => self.todo_form(Dialog::Date, rows, String::new(), w, c),
            "删除" if rows.len() > 1 || rows[0].line.is_some() || self.batch.enabled => {
                self.todo_form(Dialog::Delete, rows, String::new(), w, c)
            }
            _ => {
                let date = match label {
                    "移至今天" => Some(today()),
                    "移至明天" => today().tomorrow().ok(),
                    _ => None,
                };
                self.commit_tasks(label, rows, vec![], date, w, c)
            }
        }
    }
    pub(super) fn todo_enter(&self, ev: &KeyDownEvent, w: &Window, c: &App) -> bool {
        self.overlay == ActiveOverlay::Todo
            && ev.keystroke.key == "enter"
            && ev.keystroke.modifiers == Default::default()
            && self.todos.form.draft.as_ref().is_some_and(|i| {
                let input = i.read(c);
                input.focus_handle(c).is_focused(w) && !input.is_composing()
            })
    }
    pub(super) fn submit_todo(&mut self, w: &mut Window, c: &mut Context<Self>) {
        let f = &self.todos.form;
        let date = f.date;
        let rows = f.rows.clone();
        match f.kind {
            Dialog::Filter => {
                self.workspace.todo.date = Some(date);
                self.set_filter(6, c);
                self.close_overlay(c)
            }
            Dialog::Recovery => {
                if let Some(name) = self.todos.conflicts.first() {
                    self.enqueue_todos(
                        Job {
                            recover: Some(name.clone()),
                            ..Default::default()
                        },
                        w,
                        c,
                    )
                }
                self.close_overlay(c)
            }
            Dialog::Delete => self.commit_tasks("删除", rows, vec![], None, w, c),
            Dialog::Date => self.commit_tasks("改期", rows, vec![], Some(date), w, c),
            Dialog::Edit => {
                let f = &mut self.todos.form;
                f.capture(c);
                if let Some(i) = f
                    .values
                    .iter()
                    .position(|s| s.is_empty() || s.contains(['\n', '\r']))
                {
                    if f.page != i / EDIT_PAGE {
                        f.show_page(i / EDIT_PAGE, w, c);
                    }
                    self.show_toast("请输入单行待办内容", false, c);
                    return;
                }
                let values = f.values.clone();
                let modify_date = rows.len() <= 1;
                self.commit_tasks("编辑", rows, values, modify_date.then_some(date), w, c)
            }
        }
    }
    fn commit_tasks(
        &mut self,
        label: &str,
        rows: Vec<Row>,
        values: Vec<String>,
        date: Option<Date>,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        if !matches!(
            label,
            "完成" | "取消完成" | "编辑" | "删除" | "改期" | "移至今天" | "移至明天"
        ) {
            return;
        }
        let deleting = label == "删除";
        let editing = label == "编辑";
        let mut job = Job {
            undo: true,
            completing: if label == "完成" {
                rows.iter()
                    .filter(|r| !r.done)
                    .map(|r| (r.key.clone(), r.pin()))
                    .collect()
            } else {
                Vec::new()
            },
            undo_label: match label {
                "删除" => "撤销删除",
                "编辑" if rows.is_empty() => "撤销新建",
                "编辑" => "撤销编辑",
                "完成" => "撤销完成",
                "取消完成" => "撤销取消完成",
                _ => "撤销改期",
            },
            draft: editing.then(|| (rows.clone(), values.clone(), date.unwrap_or_else(today))),
            ..Default::default()
        };
        let mut lines: BTreeMap<String, Vec<(TaskLine, LineEdit)>> = BTreeMap::new();
        let now = mynote_core::clock::now_ms();
        if rows.is_empty() {
            let Some(value) = values.first() else { return };
            let item = TodoItem::new(value.clone(), date.unwrap_or_else(today).to_string());
            if self.view == "tasks" && !self.todos.form.from_editor {
                let pos = &self.workspace.todo;
                if !match pos.filter {
                    0 | 2 | 3 => true,
                    5 => date == Some(today()),
                    6 => date == pos.date,
                    _ => false,
                } {
                    self.set_filter(2, c)
                }
                if !self.todos.query.is_empty() {
                    self.search_input.update(c, |s, c| s.set_value("", w, c))
                }
                self.workspace.todo.selected = item.id.clone();
                self.todos.detail = Some(item.id.clone());
                self.todos.reveal = Some(item.id.clone())
            }
            if self.todos.form.pin_new {
                job.pin_new = Some(item.id.clone())
            }
            job.keys.push(item.id.clone());
            job.items.push((None, Some(item)));
        }
        for (idx, r) in rows.iter().enumerate() {
            if date.is_some() && !editing && r.item.is_none() {
                continue;
            }
            job.keys.push(r.key.clone());
            if let Some(item) = &r.item {
                let mut v = item.clone();
                if editing {
                    v.text = values[idx].clone()
                }
                if let Some(d) = date {
                    v.date = d.to_string()
                } else if !editing && !deleting {
                    let done = label == "完成";
                    if done != v.done {
                        v.done = done;
                        v.completed_at = done.then_some(now)
                    }
                }
                v.updated_at = now;
                job.items
                    .push((Some(item.clone()), (!deleting).then_some(v)));
            } else if let Some((id, line)) = &r.line {
                lines.entry(id.clone()).or_default().push((
                    line.clone(),
                    if deleting {
                        LineEdit::Delete
                    } else if editing {
                        LineEdit::Text(values[idx].clone())
                    } else {
                        LineEdit::Set(label == "完成")
                    },
                ));
            }
        }
        for (id, edits) in lines {
            if (self.saving || self.save_inflight.is_some())
                && self.active_note.as_ref().is_some_and(|n| n.id == id)
            {
                self.show_toast("原笔记有未保存的修改，请稍后重试", false, c);
                return;
            }
            let Some(base) = self.search.cached(&id).cloned() else {
                self.show_toast("请等待原笔记加载", false, c);
                return;
            };
            let Ok(body) = core::edit_lines(&base, &edits) else {
                self.show_toast("任务行已变动，请重新选择", false, c);
                return;
            };
            job.notes.push(NoteChange {
                base,
                body: Some(body),
                ignore: None,
                keys: edits.iter().map(|(t, _)| task_key(&id, t)).collect(),
            });
        }
        if !job.items.is_empty() && (!self.todos.loaded || self.todos.error.is_some()) {
            self.show_toast("待办文件未就绪，已保留输入", false, c);
            return;
        }
        if matches!(label, "完成" | "取消完成") {
            let done = label == "完成";
            let now = Instant::now();
            for row in rows.iter().filter(|row| row.done != done) {
                if row.key == self.workspace.todo.selected
                    && let Some((id, line)) = &row.line
                {
                    let mut next = line.clone();
                    next.checked = done;
                    self.workspace.todo.selected = task_key(id, &next);
                }
                if !c.reduce_motion() {
                    let pin = row.pin();
                    let tick = motion::Tick::new(self.todos.ticks.get(&pin).copied(), done, now);
                    self.todos.toggled.insert(pin.clone());
                    self.todos.ticks.insert(pin, tick);
                }
            }
            // Use the last live ink deadline, including reversals. A hidden main
            // window must not replay stale motion after a desktop card edit.
            self.todos.sort_at = self.todos.ticks.values().map(|t| t.end()).max();
        }
        if editing && rows.len() == 1 {
            self.workspace.todo.selected = rows[0].key.clone()
        }
        if editing && job.keys.len() == 1 {
            self.todos.flash = Some((job.keys[0].clone(), Instant::now()))
        }
        self.batch = Default::default();
        if self.overlay == ActiveOverlay::Todo {
            self.close_overlay(c)
        }
        self.enqueue_todos(job, w, c)
    }
    pub(super) fn click_todo(
        &mut self,
        row: &Row,
        double: bool,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        if row.item.is_none() {
            self.open_line(row, w, c);
            return;
        }
        self.todos.jump = None;
        self.todos.glide = None;
        self.todos.highlight = None;
        self.workspace.todo.selected = row.key.clone();
        // A task has its own surface but never creates a note or a persistent tab.
        self.open_request = self.open_request.wrapping_add(1);
        self.tab_ui.templates = false;
        if self.active_note.is_some()
            || self.workspace.id().is_some()
            || self.workspace.tabs.is_empty()
        {
            self.tab_change(w, c, |space| {
                if let Some(index) = space.tabs.iter().position(|tab| tab.id.is_none()) {
                    space.active = index;
                } else {
                    space.home();
                }
            });
        }
        if self.saving || self.active_note.is_some() || self.workspace.id().is_some() {
            return;
        }
        self.todos.detail = Some(row.key.clone());
        if double {
            self.on_tasks("编辑", vec![row.clone()], w, c)
        } else {
            w.focus(&self.list_focus, c);
            c.notify()
        }
    }

    fn open_line(&mut self, row: &Row, w: &mut Window, c: &mut Context<Self>) {
        let Some((id, line)) = &row.line else { return };
        self.workspace.todo.selected = row.key.clone();
        self.todos.jump = None;
        self.todos.glide = None;
        self.open_from_list(id.clone(), false, w, c);
        if self
            .active_note
            .as_ref()
            .is_some_and(|n| n.id == *id && !n.encrypted)
        {
            self.set_editor_mode(EditorMode::Edit, w, c);
            self.todos.jump = Some((id.clone(), line.clone(), 0));
            self.todos.highlight = None;
            c.notify()
        }
    }
    pub(super) fn todo_tick(&mut self, w: &mut Window, c: &mut Context<Self>) {
        if !self.todos.ticks.is_empty() {
            let now = Instant::now();
            self.todos.ticks.retain(|_, tick| tick.running(now));
            if self.todos.ticks.is_empty() {
                self.todos.stamp = None;
            }
            c.notify();
        }
        if self
            .todos
            .flash
            .as_ref()
            .is_some_and(|(_, t)| t.elapsed().as_millis() >= 260)
        {
            self.todos.flash = None;
            c.notify()
        }
        if self.todos.stamp.as_ref().is_some_and(|s| s.1 != today()) {
            c.notify()
        }
        if let Some((pos, start, seq)) = self.todos.highlight {
            let elapsed = start.elapsed().as_millis();
            if seq != self.note_switch_seq
                || self.view != "tasks"
                || self.body_input.read(c).cursor() != pos
                || elapsed >= 1500
            {
                self.todos.highlight = None;
                c.notify()
            } else if elapsed >= 1140 {
                c.notify()
            }
        }
        let Some((id, line, attempt)) = self.todos.jump.take() else {
            return;
        };
        if self.view != "tasks" || self.mode != EditorMode::Edit {
            return;
        }
        let Some(note) = self
            .active_note
            .as_ref()
            .filter(|n| n.id == id && !n.encrypted)
        else {
            return;
        };
        let input = self.body_input.read(c);
        if attempt == 0 || *input.text() != note.body || input.prepaint_caret_geometry().is_none() {
            if attempt < 15 {
                self.todos.jump = Some((id, line, attempt + 1));
                c.notify()
            }
            return;
        }
        let Ok(line) = core::resolve(note, &line) else {
            self.pending_refresh = true;
            self.show_toast("原文已变化，请刷新后重新选择任务", false, c);
            return;
        };
        let pos = line.offset;
        let geo = input.prepaint_caret_geometry().unwrap();
        let row = input.display_map().offset_to_display_row(pos, false);
        let y = (f32::from(geo.input_bounds().size.height) * 0.5
            - (row as f32 + 0.5) * f32::from(geo.line_height()))
        .min(0.);
        let height = f32::from(geo.input_bounds().size.height);
        let content = input.display_map().wrap_row_count() as f32 * f32::from(geo.line_height());
        let target = y.max((height - content).min(0.)) as f64;
        let from = input.scroll_y_f64();
        self.tab_ui.typing.interrupt();
        self.body_input.update(c, |i, c| {
            i.set_selected_range(pos..pos, c);
            i.focus(w, c);
            i.set_scroll_y_f64(target, c)
        });
        if !c.reduce_motion() && (target - from).abs() > 3. {
            // Keep very long jumps short to avoid scrolling past hundreds of rows.
            let delta = (from - target).clamp(-(height as f64) * 0.35, height as f64 * 0.35);
            self.todos.glide = Some((
                Instant::now(),
                target + delta,
                target,
                pos,
                self.note_switch_seq,
            ));
            self.todo_glide(w, c)
        }
        self.todos.highlight = Some((pos, Instant::now(), self.note_switch_seq));
        c.notify()
    }
    fn todo_glide(&mut self, w: &mut Window, c: &mut Context<Self>) {
        let Some((start, from, to, pos, seq)) = self.todos.glide else {
            return;
        };
        let p = (start.elapsed().as_secs_f32() / 0.18).min(1.);
        if self.note_switch_seq != seq
            || self.mode != EditorMode::Edit
            || self.body_input.read(c).cursor() != pos
            || self.guard.locked
            || self.view != "tasks"
        {
            self.todos.glide = None;
            return;
        }
        self.body_input.update(c, |i, c| {
            i.set_scroll_y_f64(from + (to - from) * f64::from(ease_out_cubic(p)), c)
        });
        if p >= 1. {
            self.todos.glide = None
        } else {
            c.on_next_frame(w, move |a, w, c| {
                if a.todos.glide.is_some_and(|s| s.0 == start) {
                    a.todo_glide(w, c)
                }
            })
        }
    }
    // Read the editor's actual painted row, in window coordinates. The input
    // may have moved since render (scroll, soft wrapping, typewriter inset).
    fn task_line_rect(i: &TextareaState, pos: usize) -> Option<gpui::Bounds<gpui::Pixels>> {
        if i.cursor() != pos || !i.selected_range().is_empty() || i.is_composing() {
            return None;
        }
        let geo = i.prepaint_caret_geometry()?;
        let clip = geo.input_bounds();
        let glyph = i.range_to_bounds(&(pos..pos))?;
        let row = gpui::Bounds::new(
            gpui::point(clip.left(), glyph.top()),
            gpui::size(clip.size.width, glyph.size.height),
        )
        .intersect(&clip);
        (row.size.height > px(0.) && row.size.width > px(0.)).then_some(row)
    }

    pub(super) fn task_highlight(&self, c: &App) -> Option<AnyElement> {
        let (pos, start, seq) = self.todos.highlight?;
        if self.view != "tasks"
            || self.note_switch_seq != seq
            || start.elapsed().as_millis() >= 1500
        {
            return None;
        }
        let input = self.body_input.clone();
        let reduce = c.reduce_motion();
        Some(
            gpui::canvas(
                |_, _, _| (),
                move |bounds, (), window, cx| {
                    let remaining = 1.5 - start.elapsed().as_secs_f32();
                    if remaining <= 0. {
                        return;
                    }
                    let Some(row) = Self::task_line_rect(input.read(cx), pos) else {
                        return;
                    };
                    let rect = row.intersect(&bounds);
                    if rect.size.height <= px(0.) || rect.size.width <= px(0.) {
                        return;
                    }
                    let alpha = if reduce {
                        1.
                    } else {
                        (remaining / 0.36).min(1.)
                    };
                    window.paint_quad(
                        gpui::fill(rect, t::amber_bg().opacity(alpha))
                            .corner_radii(gpui::Corners::all(px(4.))),
                    );
                    if alpha < 1. {
                        window.request_animation_frame()
                    }
                },
            )
            .absolute()
            .inset_0()
            .size_full()
            .into_any_element(),
        )
    }
}

impl MyNoteApp {
    pub(super) fn task_panel(&mut self, c: &mut Context<Self>) -> impl IntoElement + use<> {
        let sort = self.list_sort();
        let reduce = c.reduce_motion();
        let scroll = &self.tab_ui.task_scroll;
        let height = f32::from(scroll.bounds().size.height);
        let top = -f32::from(scroll.offset().y);
        self.tab_ui.task_viewport = (top, height);
        let p = &mut self.workspace.todo;
        let count = self.todos.rows.len();
        let first = (top / ROW) as usize;
        if !self.todos.restore
            && height > 0.
            && let Some(r) = self.todos.rows.get(first)
        {
            p.top = r.key.clone();
            p.offset = top % ROW;
        }
        let start = first.saturating_sub(4).min(count);
        let end = (first + (height / ROW).ceil() as usize + 8).min(count);
        let filter = p.filter;
        let custom = p
            .date
            .map(|d| d.strftime("%m-%d").to_string())
            .unwrap_or_else(|| "其他日期".into());
        let narrow = self.widths()[1] < 280.;
        // Filter IDs are persisted per vault. Visual order is independent.
        let filters = helpers::ChoiceTrack::default();
        #[cfg(all(test, windows))]
        let filters = {
            let mut filters = filters;
            filters.probe = Some(self.todos.filter_probe.clone());
            filters
        };
        let buttons = |labels: Vec<(usize, &str)>, c: &mut Context<Self>| {
            h_flex()
                .w_full()
                .gap(px(6.))
                .children(labels.into_iter().map(|(idx, label)| {
                    let on = idx == filter;
                    h_flex()
                        .id(("todo-filter", idx))
                        .h(px(30.))
                        .flex_1()
                        .when(idx == 6, |e| e.min_w(px(if narrow { 60. } else { 72. })))
                        .justify_center()
                        .items_center()
                        .rounded(px(7.))
                        .border_1()
                        .relative()
                        .border_color(t::line2())
                        .text_color(t::fg())
                        .when(on, |b| filters.selected(b))
                        .text_size(px(if narrow { 11. } else { 12. }))
                        .whitespace_nowrap()
                        .when(!on, |e| e.hover(|e| e.bg(t::fg().opacity(0.05))))
                        .pressable()
                        .child(label.to_string())
                        .on_click(c.listener(move |a, _, w, c| {
                            if idx == 6 {
                                a.todo_form(Dialog::Filter, vec![], String::new(), w, c)
                            } else {
                                a.set_filter(idx, c)
                            }
                        }))
                }))
        };
        let message = if let Some(err) = &self.todos.error {
            format!("待办读取失败 · {err}")
        } else if !self.todos.loaded || self.catalog_job.is_some() {
            if self.catalog_started.elapsed().as_millis() < 300 {
                String::new()
            } else {
                "正在加载待办…".into()
            }
        } else {
            "没有匹配的待办".into()
        };
        let track = helpers::ChoiceTrack {
            color: Some(t::list_selected()),
            #[cfg(all(test, windows))]
            probe: Some(self.todos.row_probe.clone()),
            ..Default::default()
        };
        let moving = self.todos.reflow.is_some();
        let rows = if let Some(flow) = &self.todos.reflow {
            let p = flow.progress(Instant::now());
            flow.indices(start..end, p)
                .into_iter()
                .map(|(i, front)| {
                    let selected = self.todos.rows[i].key == self.workspace.todo.selected;
                    self.todo_row(i, &track, c)
                        .absolute()
                        .left(px(0.))
                        .top(px(flow.top(i, p)))
                        .when(front, |row| {
                            row.occlude()
                                .bg(if selected {
                                    t::list_selected()
                                } else {
                                    t::bg1()
                                })
                                .shadow_sm()
                        })
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        } else {
            (start..end)
                .map(|idx| self.todo_row(idx, &track, c).into_any_element())
                .collect()
        };
        v_flex()
            .flex_1()
            .min_h(px(0.))
            .child(
                v_flex()
                    .px(px(14.))
                    .gap(px(6.))
                    .pb(px(6.))
                    .child(
                        v_flex()
                            .relative()
                            .id("task-filters")
                            .gap(px(6.))
                            .child(filters.clone())
                            .child(buttons(
                                vec![(0, "全部"), (2, "独立待办"), (1, "来自笔记")],
                                c,
                            ))
                            .child(buttons(
                                vec![(3, "未完成"), (4, "已完成"), (5, "今天"), (6, &custom)],
                                c,
                            )),
                    )
                    .when(
                        filter == 1 && self.notes.iter().any(|n| n.ignore_tasks && !n.encrypted),
                        |col| col.child(self.ignored_notes(c)),
                    )
                    .when(!self.todos.conflicts.is_empty(), |col| {
                        col.child(action_btn("todo-recovery", "核对同步冲突", false).on_click(
                            c.listener(|a, _, w, c| {
                                a.todo_form(Dialog::Recovery, vec![], String::new(), w, c)
                            }),
                        ))
                    })
                    .when(self.todos.retry.is_some(), |col| {
                        col.child(
                            action_btn("task-retry", "找回未保存的输入", false).on_click(
                                c.listener(|a, _, w, c| {
                                    if let Some((rows, values, date)) = a.todos.retry.take() {
                                        a.todo_form(Dialog::Edit, rows, String::new(), w, c);
                                        a.choose_day(date, w, c);
                                        a.todos.form.values = values;
                                        a.todos.form.show_page(0, w, c);
                                    }
                                }),
                            ),
                        )
                        .child(
                            action_btn("task-copy-draft", "将未保存的输入另存为独立待办", false)
                                .on_click(c.listener(|a, _, w, c| {
                                    if !a.todos.loaded || a.todos.error.is_some() || a.todos.busy {
                                        a.show_toast("请等待待办文件就绪", false, c);
                                        return;
                                    }
                                    if let Some(draft) = a.todos.retry.take() {
                                        a.enqueue_todos(Job::copy_draft(draft), w, c);
                                    }
                                })),
                        )
                    })
                    .when(self.todos.error.is_some() && count > 0, |col| {
                        col.child(
                            div()
                                .text_size(px(12.))
                                .text_color(t::red())
                                .child(message.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .child(
                        v_flex()
                            .id("tasks-scroll")
                            .size_full()
                            .pl(px(10.))
                            .pr(px(SCROLL_GUTTER))
                            .track_scroll(scroll)
                            .overflow_y_scroll()
                            .child(
                                v_flex()
                                    .relative()
                                    .id(("task-highlight", filter))
                                    .w_full()
                                    .flex_shrink_0()
                                    .child(track)
                                    .when(moving, |s| s.h(px(count as f32 * ROW)))
                                    .when(!moving, |s| {
                                        s.child(div().h(px(start as f32 * ROW)).flex_shrink_0())
                                    })
                                    .children(rows)
                                    .when(!moving, |s| {
                                        s.child(
                                            div().h(px((count - end) as f32 * ROW)).flex_shrink_0(),
                                        )
                                    }),
                            )
                            .when(count == 0, |e| {
                                e.child(
                                    div()
                                        .p(px(14.))
                                        .text_size(px(12.))
                                        .text_color(t::fg3())
                                        .child(message),
                                )
                            })
                            .on_scroll(c.listener(|a, _, _, c| {
                                a.todos.restore = false;
                                c.notify()
                            }))
                            .with_animation(
                                ("tasks-filter", filter * 8 + sort as usize),
                                Animation::new(Duration::from_millis(crate::ui::motion::MENU)),
                                move |e, p| e.opacity(if reduce { 1. } else { 0.55 + 0.45 * p }),
                            ),
                    )
                    .vertical_scrollbar(scroll),
            )
    }
    fn ignored_notes(&self, c: &mut Context<Self>) -> impl IntoElement + use<> {
        let expanded = self.todos.show_ignored;
        let notes = self.notes.iter().filter(|n| n.ignore_tasks && !n.encrypted);
        v_flex()
            .gap(px(4.))
            .text_size(px(12.))
            .text_color(t::fg2())
            .child(
                div()
                    .id("ignored-tasks")
                    .cursor_pointer()
                    .hover(|s| s.text_color(t::amber()))
                    .child(format!(
                        "{} 已忽略的笔记 ({})",
                        if expanded { "▾" } else { "▸" },
                        notes.clone().count()
                    ))
                    .on_click(c.listener(|a, _, _, c| {
                        a.todos.show_ignored = !a.todos.show_ignored;
                        c.notify()
                    })),
            )
            .when(expanded, |col| {
                col.child(
                    v_flex()
                        .id("ignored-notes")
                        .max_h(px(132.))
                        .pr(px(SCROLL_GUTTER))
                        .overflow_y_scroll()
                        .children(notes.map(|n| {
                            let id = n.id.clone();
                            h_flex()
                                .h(px(30.))
                                .flex_shrink_0()
                                .gap(px(6.))
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .truncate()
                                        .child(n.title.clone()),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("resume-{id}")))
                                        .text_color(t::amber())
                                        .cursor_pointer()
                                        .child("恢复")
                                        .on_click(c.listener(move |a, _, w, c| {
                                            a.ignore_tasks(&id, false, w, c)
                                        })),
                                )
                        })),
                )
            })
    }
    fn todo_row(
        &self,
        idx: usize,
        track: &helpers::ChoiceTrack,
        c: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let row = &self.todos.rows[idx];
        let picked = self.batch.ids.contains(&row.key);
        let multi = self.batch.enabled;
        let selected = if multi {
            picked
        } else {
            row.key == self.workspace.todo.selected
        };
        let late = !row.done && row.date.is_some_and(|d| d < today());
        let right = row.clone();
        let click = row.clone();
        let check = row.clone();
        let key: SharedString = format!("todo-{}", row.key).into();
        let done = row.done;
        let ink = self.todos.ink(row);
        let leaving = matches!((self.workspace.todo.filter, done), (3, true) | (4, false));
        let opacity = if leaving && !c.reduce_motion() {
            self.todos.ticks.get(&row.pin()).map_or(1., |t| {
                (t.end()
                    .saturating_duration_since(Instant::now())
                    .as_secs_f32()
                    / 0.12)
                    .min(1.)
            })
        } else {
            1.
        };
        let pin = row.pin();
        let pinned = self.workspace.todo.desktop.pins.contains(&pin);
        let alarm = if done || multi {
            None
        } else {
            self.task_alarm_icon(&pin, c)
        };
        let actions_width = if alarm.is_some() { 48. } else { 22. };
        h_flex()
            .opacity(opacity)
            .relative()
            .id(key)
            .w_full()
            .min_w(px(0.))
            .max_w_full()
            .h(px(ROW))
            .pl(px(9.))
            // Keep the actions out of text layout, with a gap on both sides.
            .pr(px(actions_width + 18.))
            .gap(px(9.))
            .rounded(px(7.))
            .items_center()
            .flex_shrink_0()
            .when(selected && multi, |s| s.bg(t::list_selected()))
            .when(selected && !multi, |s| s.child(track.mark()))
            .when(
                self.todos
                    .flash
                    .as_ref()
                    .is_some_and(|(k, _)| k == &row.key),
                |s| s.bg(t::amber_bg_hover()),
            )
            .list_feedback(selected)
            .on_mouse_down(
                MouseButton::Right,
                c.listener(move |a, e: &MouseDownEvent, w, c| {
                    c.stop_propagation();
                    w.focus(&a.list_focus, c);
                    if a.batch.enabled && !a.batch.ids.contains(&right.key) {
                        a.batch.ids.clear();
                        a.select_batch(right.key.clone(), false, c)
                    }
                    a.todos.menu = Some((e.position, Some(right.clone())));
                    c.notify()
                }),
            )
            .on_click(c.listener(move |a, e: &gpui::ClickEvent, w, c| {
                let m = e.modifiers();
                if a.batch.enabled || m.control || m.platform || m.shift {
                    w.focus(&a.list_focus, c);
                    a.select_batch(click.key.clone(), m.shift, c);
                    return;
                }
                a.click_todo(&click, e.click_count() == 2, w, c)
            }))
            .when(multi, |s| s.child(self.pick_box(picked, idx)))
            .when(!multi, |s| {
                s.child(ink.checkbox().on_click(c.listener(move |a, _, w, c| {
                    c.stop_propagation();
                    a.on_tasks(
                        if done { "取消完成" } else { "完成" },
                        vec![check.clone()],
                        w,
                        c,
                    )
                })))
            })
            .child(
                v_flex()
                    .min_w(px(0.))
                    .w(px(0.))
                    .flex_1()
                    .overflow_hidden()
                    .gap(px(5.))
                    .child(ink.title(
                        &row.text,
                        if selected {
                            t::list_selected_text()
                        } else {
                            t::fg()
                        },
                    ))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(if late {
                                t::red()
                            } else if selected {
                                t::list_selected_meta()
                            } else {
                                t::fg3()
                            })
                            .child(row.meta.clone()),
                    )
                    .map(|text| {
                        #[cfg(all(test, windows))]
                        if idx == 0 {
                            return text
                                .id("todo-first-text")
                                .track_scroll(&self.todos.first_text)
                                .into_any_element();
                        }
                        text.into_any_element()
                    }),
            )
            .child(
                h_flex()
                    .absolute()
                    .right(px(9.))
                    .top(px(0.))
                    .h_full()
                    .w(px(actions_width))
                    .gap(px(4.))
                    .items_center()
                    .flex_shrink_0()
                    .children(alarm)
                    .child(helpers::desktop_pin_button(
                        ("todo-desktop-pin", idx),
                        &row.key,
                        pinned,
                        c.listener(move |a, _, w, c| {
                            a.update_task_pins(std::iter::once(pin.clone()), !pinned, w, c);
                        }),
                    )),
            )
    }
    pub(super) fn todo_menu(&self, w: &Window, c: &mut Context<Self>) -> Option<AnyElement> {
        let (pos, Some(row)) = self.todos.menu.as_ref()? else {
            return None;
        };
        let toggle = if row.done { "取消完成" } else { "完成" };
        let mut labels = if self.batch.enabled {
            vec!["完成", "取消完成", "改期", "编辑", "删除"]
        } else if row.item.is_some() {
            vec![
                "编辑",
                toggle,
                "移至今天",
                "移至明天",
                "修改日期",
                "多选",
                "删除",
            ]
        } else {
            vec!["编辑", toggle, "忽略此笔记的待办", "多选", "删除"]
        };
        let pins = &self.workspace.todo.desktop.pins;
        let mut actions = Vec::new();
        if self.batch.enabled {
            let pinned: HashSet<_> = pins.iter().collect();
            let mut any = false;
            let mut all = true;
            for r in self
                .todos
                .rows
                .iter()
                .filter(|r| self.batch.ids.contains(&r.key))
            {
                let on = pinned.contains(&r.pin());
                any |= on;
                all &= on;
            }
            if !all {
                actions.push("钉到桌面")
            }
            if any {
                actions.push("从桌面移除")
            }
        } else {
            actions.push(if pins.contains(&row.pin()) {
                "从桌面移除"
            } else {
                "钉到桌面"
            });
        }
        if !row.done && !self.batch.enabled {
            actions.push("设置提醒")
        }
        labels.splice(2..2, actions);
        let width = px(labels
            .iter()
            .map(|t| {
                super::context_menu::label_width(w, if *t == "完成" { "标记完成" } else { t }) + 61.
            })
            .fold(126., f32::max));
        let x = pos
            .x
            .min(w.viewport_size().width - width - px(8.))
            .max(px(8.));
        let y = pos
            .y
            .min(w.viewport_size().height - px(24. + labels.len() as f32 * 31.))
            .max(px(4.));
        Some(
            div()
                .id("task-menu-layer")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    c.listener(|a, _, _, c| {
                        a.todos.menu = None;
                        c.notify()
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    c.listener(|a, _, _, c| {
                        a.todos.menu = None;
                        c.notify()
                    }),
                )
                .child(
                    v_flex()
                        .id("task-menu")
                        .absolute()
                        .left(x)
                        .top(y)
                        .w(width)
                        .max_h(w.viewport_size().height - px(50.))
                        .overflow_y_scroll()
                        .p(px(6.))
                        .rounded(px(9.))
                        .border_1()
                        .border_color(t::line2())
                        .bg(t::bg2())
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, c| c.stop_propagation())
                        .children(labels.into_iter().enumerate().map(|(idx, label)| {
                            let item = row.clone();
                            let disabled =
                                label == "改期"
                                    && !self.todos.rows.iter().any(|r| {
                                        r.item.is_some() && self.batch.ids.contains(&r.key)
                                    });
                            h_flex()
                                .id(("task-menu-item", idx))
                                .flex_shrink_0()
                                .gap(px(9.))
                                .when(
                                    label == "删除" || label == "移至今天" || label == "多选",
                                    |s| s.mt(px(3.)).border_t_1().border_color(t::line()),
                                )
                                .items_center()
                                .h(px(31.))
                                .px(px(10.))
                                .text_size(px(12.5))
                                .rounded(px(5.))
                                .text_color(if label == "删除" { t::red() } else { t::fg() })
                                .when(disabled, |s| s.opacity(0.35))
                                .when(!disabled, |s| {
                                    s.hover(|s| s.bg(t::bg4())).on_click(c.listener(
                                        move |a, _, w, c| {
                                            a.todos.menu = None;
                                            if a.batch.enabled {
                                                a.todo_action(label, w, c)
                                            } else {
                                                if label == "设置提醒" {
                                                    a.open_reminders(
                                                        Some(super::reminders::Target::Task(
                                                            item.pin(),
                                                        )),
                                                        w,
                                                        c,
                                                    )
                                                } else {
                                                    a.on_tasks(label, vec![item.clone()], w, c)
                                                }
                                            }
                                        },
                                    ))
                                })
                                .child({
                                    use gpui_kit_assets::IconName as I;
                                    super::context_menu::menu_icon(
                                        match label {
                                            "编辑" => I::Pencil,
                                            "设置提醒" => I::Bell,
                                            "完成" => I::SquareCheck,
                                            "取消完成" => I::Circle,
                                            "移至今天" => I::Calendar,
                                            "移至明天" => I::ArrowRight,
                                            "钉到桌面" => I::Pin,
                                            "从桌面移除" => I::PinOff,
                                            "多选" => I::SquareCheck,
                                            "忽略此笔记的待办" => I::EyeOff,
                                            "删除" => I::X,
                                            _ => I::CalendarDays,
                                        },
                                        label == "删除",
                                    )
                                })
                                .child(if label == "完成" {
                                    "标记完成"
                                } else {
                                    label
                                })
                        }))
                        .with_animation(
                            "task-menu-in",
                            Animation::new(Duration::from_millis(crate::ui::motion::MENU)),
                            |e, p| e.opacity(p),
                        ),
                )
                .into_any_element(),
        )
    }
    fn todo_calendar(&self, c: &mut Context<Self>) -> impl IntoElement + use<> {
        fn day_key(date: Date) -> usize {
            (date.year() + 9999) as usize * 366 + date.day_of_year() as usize
        }
        let f = &self.todos.form;
        let month = f.month;
        let day = today();
        let start = month.saturating_sub(Span::new().days(month.weekday().to_monday_zero_offset()));
        let calendar = helpers::ChoiceTrack {
            #[cfg(all(test, windows))]
            probe: Some(self.todos.calendar_probe.clone()),
            ..Default::default()
        };
        let days = (0..42)
            .filter_map(|i| start.checked_add(Span::new().days(i)).ok())
            .collect::<Vec<_>>();
        v_flex()
            .id("todo-calendar")
            .relative()
            .child(calendar.clone())
            .gap(px(5.))
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(action_btn("month-back", "‹", false).on_click(c.listener(
                        |a, _, _, c| {
                            let f = &mut a.todos.form;
                            if let Ok(m) = f.month.checked_sub(Span::new().months(1)) {
                                f.month = m
                            }
                            c.notify()
                        },
                    )))
                    .child(month.strftime("%Y 年 %m 月").to_string())
                    .child(action_btn("month-next", "›", false).on_click(c.listener(
                        |a, _, _, c| {
                            let f = &mut a.todos.form;
                            if let Ok(m) = f.month.checked_add(Span::new().months(1)) {
                                f.month = m
                            }
                            c.notify()
                        },
                    ))),
            )
            .child(
                h_flex().justify_between().children(
                    ["一", "二", "三", "四", "五", "六", "日"]
                        .map(|s| div().w(px(40.)).text_center().text_color(t::fg3()).child(s)),
                ),
            )
            .children(days.chunks(7).map(|week| {
                h_flex()
                    .justify_between()
                    .children(week.iter().copied().map(|d| {
                        let on = d == f.date;
                        let current = d == day;
                        h_flex()
                            .id(("calendar-day", day_key(d)))
                            .w(px(40.))
                            .h(px(28.))
                            .rounded(px(7.))
                            .items_center()
                            .justify_center()
                            .relative()
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .when(current, |s| s.border_color(t::amber()))
                            .when(on, |s| calendar.selected(s))
                            .when(!on, |s| {
                                s.text_color(if d.month() == month.month() {
                                    t::fg()
                                } else {
                                    t::fg3()
                                })
                                .hover(|s| s.bg(t::fg().opacity(0.05)))
                            })
                            .child(d.day().to_string())
                            .on_click(c.listener(move |a, _, w, c| a.choose_day(d, w, c)))
                    }))
            }))
            .with_animation(
                ("calendar-in", day_key(month)),
                Animation::new(Duration::from_millis(crate::ui::motion::MENU)),
                |e, d| e.opacity(0.35 + 0.65 * d),
            )
    }
    fn choose_day(&mut self, date: Date, w: &mut Window, c: &mut Context<Self>) {
        let f = &mut self.todos.form;
        f.date = date;
        f.shortcut = None;
        f.month = date.first_of_month();
        if f.kind == Dialog::Filter {
            self.submit_todo(w, c)
        } else {
            c.notify()
        }
    }
    fn todo_date_picker(&self, w: &Window, c: &mut Context<Self>) -> AnyElement {
        use gpui_component::Sizable as _;
        let f = &self.todos.form;
        let expanded = f.calendar_open;
        let calendar = self.todo_calendar(c);
        let day = f.date.strftime("%Y-%m-%d").to_string();
        let arrow = if expanded {
            IconName::ChevronUp
        } else {
            IconName::ChevronDown
        };
        let height = (w.viewport_size().height - px(364.)).clamp(px(100.), px(278.));
        let toggle = h_flex()
            .id("todo-calendar-toggle")
            .items_center()
            .w_full()
            .h(px(34.))
            .px(px(10.))
            .gap(px(7.))
            .rounded(px(7.))
            .pressable()
            .bg(if expanded { t::amber_bg() } else { t::bg1() })
            .text_color(if expanded { t::amber() } else { t::fg2() })
            .hover(|s| s.text_color(t::amber()))
            .child(Icon::new(IconName::Calendar).small())
            .child(day)
            .child(div().flex_1())
            .child(div().text_size(px(12.)).child(if expanded {
                "收起日历"
            } else {
                "展开日历"
            }))
            .child(Icon::new(arrow).xsmall())
            .on_click(c.listener(|a, _, _, c| {
                let f = &mut a.todos.form;
                f.calendar_open = !f.calendar_open;
                if f.calendar_open {
                    f.month = f.date.first_of_month();
                }
                c.notify()
            }));
        #[cfg(all(test, windows))]
        let toggle = toggle.track_scroll(&self.todos.toggle_probe);
        let target = if expanded { px(1.) } else { px(0.) };
        let reveal = div()
            .w_full()
            .overflow_hidden()
            .flex_shrink_0()
            .with_spring(
                ("todo-date-expand", self.overlay_seq),
                gpui::SpringAnimation::new(gpui::SpringConfig::new(820., 57., 1.))
                    .to(target)
                    .with_epsilon(0.002),
                move |wrap, level| {
                    let p = f32::from(level).clamp(0., 1.);
                    wrap.h(height * p).opacity(p).when(p > 0., |wrap| {
                        wrap.child(
                            div()
                                .id("todo-date-body")
                                .w_full()
                                .h(height)
                                .pt(px(10.))
                                .flex_shrink_0()
                                .when(height < px(278.), |s| s.overflow_y_scroll())
                                .child(calendar),
                        )
                    })
                },
            );
        v_flex()
            .w_full()
            .child(toggle)
            .child(reveal)
            .into_any_element()
    }
    pub(super) fn todo_modal(&self, w: &Window, c: &mut Context<Self>) -> impl IntoElement + use<> {
        let f = &self.todos.form;
        let new = f.rows.is_empty();
        let n = f.rows.len();
        let notes = f.rows.iter().filter(|r| r.line.is_some()).count();
        let title = match f.kind {
            Dialog::Edit if new => "新增待办",
            Dialog::Edit => "编辑待办",
            Dialog::Date => "修改日期",
            Dialog::Filter => "其他日期",
            Dialog::Delete => "删除待办",
            Dialog::Recovery => "恢复待办冲突副本",
        };
        let has_date = matches!(f.kind, Dialog::Filter | Dialog::Date)
            || f.kind == Dialog::Edit && notes == 0 && n <= 1;
        let d = today();
        let quick = helpers::ChoiceTrack {
            #[cfg(all(test, windows))]
            probe: Some(self.todos.quick_probe.clone()),
            ..Default::default()
        };
        let shortcuts = [
            ("今天", d),
            ("明天", d.tomorrow().unwrap()),
            ("下周一", core::next_monday(d)),
        ];
        // On Sundays both "tomorrow" and "next Monday" represent the same date.
        let active_shortcut = f
            .shortcut
            .filter(|&i| shortcuts[i].1 == f.date)
            .or_else(|| shortcuts.iter().position(|(_, date)| *date == f.date));
        v_flex()
            .w(px(if f.draft.is_some() { 465. } else { 372. })
                .min(w.viewport_size().width - px(36.)))
            .p(px(20.))
            .gap(px(12.))
            .bg(t::bg2())
            .rounded(px(12.))
            .text_color(t::fg())
            .text_size(px(13.))
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_size(px(16.))
                    .child(title),
            )
            .when(f.kind == Dialog::Delete, |s| {
                s.child(if notes == 0 {
                    format!("确定删除 {n} 项待办？")
                } else {
                    format!("将删除 {n} 项待办，其中 {notes} 行将从原笔记正文中删除。确认继续？")
                })
            })
            .when(f.kind == Dialog::Recovery, |s| {
                s.child("将有差异的任务作为独立副本导入，保留当前待办。请核对后删除不需要的条目。")
            })
            .when(f.kind == Dialog::Date && notes > 0, |s| {
                s.child(format!(
                    "仅修改 {} 项独立待办，跳过 {notes} 项笔记任务",
                    n - notes
                ))
            })
            .when_some(f.draft.as_ref(), |s, input| {
                let focus = input.read(c).focus_handle(c).is_focused(w);
                let h = (w.viewport_size().height - px(475.)).clamp(px(76.), px(112.));
                s.child(
                    div()
                        .relative()
                        .w_full()
                        .h(h)
                        .p(px(10.))
                        .overflow_hidden()
                        .rounded(px(10.))
                        .text_size(px(15.))
                        .line_height(px(23.))
                        .bg(t::bg2())
                        .border_1()
                        .border_color(t::line2())
                        .when(focus, helpers::input_focus)
                        .child(
                            Textarea::new(input)
                                .appearance(false)
                                .bordered(false)
                                .h_full()
                                .w_full(),
                        )
                        .children(f.caret.clone()),
                )
            })
            .when(f.kind == Dialog::Edit && f.draft.is_none(), |s| {
                s.child(div().text_color(t::fg2()).child(if notes > 0 {
                    "内容 · 修改将写回原笔记"
                } else {
                    "内容"
                }))
                .child(
                    v_flex()
                        .id(("task-fields", f.page))
                        .max_h(px(260.))
                        .overflow_y_scroll()
                        .gap(px(6.))
                        .children(
                            f.inputs
                                .iter()
                                .map(|i| div().flex_shrink_0().child(FormInput::new(i))),
                        ),
                )
                .when(n > EDIT_PAGE, |s| {
                    let page = f.page;
                    let pages = n.div_ceil(EDIT_PAGE);
                    s.child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                action_btn("todo-prev", "上一页", false)
                                    .when(page > 0, |b| {
                                        b.on_click(c.listener(move |a, _, w, c| {
                                            a.todos.form.capture(c);
                                            a.todos.form.show_page(page - 1, w, c);
                                        }))
                                    })
                                    .when(page == 0, |b| b.opacity(0.4)),
                            )
                            .child(format!("第 {} / {} 页 · 共 {} 项", page + 1, pages, n))
                            .child(
                                action_btn("todo-next", "下一页", false)
                                    .when(page + 1 < pages, |b| {
                                        b.on_click(c.listener(move |a, _, w, c| {
                                            a.todos.form.capture(c);
                                            a.todos.form.show_page(page + 1, w, c);
                                        }))
                                    })
                                    .when(page + 1 == pages, |b| b.opacity(0.4)),
                            ),
                    )
                })
            })
            .when(has_date, |s| {
                s.child(
                    h_flex()
                        .id("todo-shortcuts")
                        .w_full()
                        .relative()
                        .gap(px(7.))
                        .child(quick.clone())
                        .children(shortcuts.into_iter().enumerate().map(
                            |(index, (name, date))| {
                                quick
                                    .button(name, active_shortcut == Some(index))
                                    .flex_1()
                                    .on_click(c.listener(move |a, _, w, c| {
                                        a.choose_day(date, w, c);
                                        a.todos.form.shortcut = Some(index);
                                    }))
                            },
                        )),
                )
                .when(f.draft.is_some(), |s| s.child(self.todo_date_picker(w, c)))
                .when(f.draft.is_none(), |s| s.child(self.todo_calendar(c)))
            })
            .child(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .when(f.draft.is_some(), |s| {
                        s.child(
                            div()
                                .text_color(t::fg3())
                                .text_size(px(11.))
                                .child("Enter 保存 · Esc 取消"),
                        )
                    })
                    .when(has_date && new && f.draft.is_none(), |s| {
                        s.child(
                            div()
                                .text_size(px(12.))
                                .text_color(t::fg2())
                                .child(f.date.to_string()),
                        )
                    })
                    .when(f.kind == Dialog::Edit && n == 1, |s| {
                        s.child(
                            action_btn("task-remove", "删除", false)
                                .text_color(t::red())
                                .on_click(c.listener(|a, _, w, c| {
                                    let rows = a.todos.form.rows.clone();
                                    a.on_tasks("删除", rows, w, c)
                                })),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        action_btn("task-cancel", "取消", false)
                            .on_click(c.listener(|a, _, _, c| a.close_overlay(c))),
                    )
                    .child(
                        action_btn(
                            "task-confirm",
                            match f.kind {
                                Dialog::Delete => "确认删除",
                                Dialog::Filter => "确定",
                                Dialog::Recovery => "恢复副本",
                                _ => "保存",
                            },
                            true,
                        )
                        .on_click(c.listener(|a, _, w, c| a.submit_todo(w, c))),
                    ),
            )
    }
}

#[cfg(all(test, target_os = "windows"))]
impl MyNoteApp {
    pub(super) fn probe_note_motion(
        &mut self,
        action: usize,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        match action {
            1 | 4 => {
                let query = if action == 1 { "动画校验" } else { "" };
                self.search_input
                    .update(c, |input, c| input.set_value(query, w, c));
                self.todos.stamp = None;
                c.notify();
            }
            2 | 3 => {
                assert_eq!(self.todos.rows.len(), 3);
                let row = self.todos.rows[if action == 2 { 0 } else { 2 }].clone();
                assert_eq!(row.done, action == 3);
                self.on_tasks(
                    if action == 2 {
                        "完成"
                    } else {
                        "取消完成"
                    },
                    vec![row],
                    w,
                    c,
                );
            }
            _ => unreachable!(),
        }
    }
    pub(super) fn note_task_motion_state(&self) -> (bool, bool) {
        (
            self.todos.rows.iter().any(|r| r.done),
            !self.todos.ticks.is_empty() || self.todos.reflow.is_some(),
        )
    }
    pub(super) fn probe_checked(&self) -> bool {
        assert_eq!(self.todos.rows.len(), 1);
        self.todos.rows[0].done
    }
    pub(super) fn probe_todos(&mut self, step: usize, w: &mut Window, c: &mut Context<Self>) {
        const LONG_TASK: &str = "测试创建 🦀 待办长文字必须保留闹钟 ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        match step {
            0 => {
                assert!(self.todos.loaded);
                self.view = "tasks".into();
                self.set_filter(0, c);
            }
            1 => {
                assert!(self.todos.rows.len() >= 50);
                self.new_todo(String::new(), w, c);
                assert_eq!(self.todos.form.date, today());
                self.todos.calendar_probe.set(None);
                assert!(!self.todos.form.calendar_open);
                self.todos
                    .form
                    .draft
                    .as_ref()
                    .unwrap()
                    .update(c, |i, c| i.set_value("保留输入", w, c));
            }
            2 => {
                assert!(!self.todos.form.calendar_open);
                assert_eq!(
                    self.todos.form.draft.as_ref().unwrap().read(c).value(),
                    "保留输入"
                );
                self.todos
                    .form
                    .draft
                    .as_ref()
                    .unwrap()
                    .update(c, |s, c| s.set_value(LONG_TASK, w, c));
                self.submit_todo(w, c);
            }
            3 => {
                let r = self
                    .todos
                    .rows
                    .iter()
                    .find(|t| t.text == LONG_TASK)
                    .unwrap()
                    .clone();
                self.workspace.todo.selected.clear();
                let saved_note = self.workspace.id().map(str::to_owned);
                self.open_palette(w, c);
                self.palette_input
                    .update(c, |i, c| i.set_value(LONG_TASK, w, c));
                self.reset_finder(w, c);
                self.choose_result(false, w, c);
                assert!(self.active_note.is_none() && self.workspace.id().is_none());
                assert_eq!(self.view, "tasks");
                if let Some(id) = saved_note {
                    assert!(
                        self.workspace
                            .tabs
                            .iter()
                            .any(|tab| tab.id.as_ref() == Some(&id))
                    );
                }
                let tabs = self.workspace.tabs.len();
                self.click_todo(&r, false, w, c);
                assert_eq!(self.workspace.tabs.len(), tabs);
                assert_eq!(self.workspace.todo.selected, r.key);
                assert_eq!(self.todos.detail.as_deref(), Some(r.key.as_str()));
                assert!(self.todo_detail(c).is_some());
                assert!(self.overlay != ActiveOverlay::Todo);
                self.click_todo(&r, true, w, c);
                assert!(self.overlay == ActiveOverlay::Todo);
                let input = self.todos.form.draft.as_ref().unwrap().read(c);
                assert_eq!(input.value(), r.text);
                assert_eq!(input.selected_range(), r.text.len()..r.text.len());
                self.close_overlay(c);
                assert!(self.task_alarm_icon(&r.pin(), c).is_none());
                self.open_reminders(Some(super::reminders::Target::Task(r.pin())), w, c);
                self.save_alarm(c);
                assert!(self.task_alarm_icon(&r.pin(), c).is_some());
                self.todos.menu = Some((gpui::point(px(500.), px(280.)), Some(r)))
            }
            4 => {
                let r = self.todos.menu.take().unwrap().1.unwrap();
                self.on_tasks("完成", vec![r], w, c)
            }
            5 => {
                self.check_completed_alarm(c);
                self.set_filter(5, c);
            }
            6 => {
                assert!(
                    self.todos
                        .rows
                        .iter()
                        .any(|t| t.text == LONG_TASK && t.done)
                );
                self.select_all_rows(c);
                self.todo_action("改期", w, c)
            }
            7 => {
                self.choose_day(core::next_monday(today()), w, c);
                self.submit_todo(w, c)
            }
            8 => self.set_filter(2, c),
            9 => {
                let row = self.todos.rows[0].clone();
                assert!(row.done);
                assert_eq!(row.date, Some(core::next_monday(today())));
                self.on_tasks("删除", vec![row], w, c)
            }
            10 => {
                assert!(self.todos.rows.is_empty());
                assert!(self.undo_label().is_some());
                self.undo_last(w, c)
            }
            11 => {
                assert_eq!(self.todos.rows.len(), 1);
                assert!(self.todos.rows[0].done);
                self.set_filter(1, c)
            }
            12 => {
                let r = self
                    .todos
                    .rows
                    .iter()
                    .find(|r| r.text == "深处的任务 🐾")
                    .unwrap()
                    .clone();
                self.open_line(&r, w, c)
            }
            13 => self.todo_tick(w, c),
            14 => {
                self.todo_tick(w, c);
                assert_eq!(self.view, "tasks");
                assert!(self.todos.highlight.is_some());
                assert!(self.body_input.read(c).cursor() > 2000);
                let items = (0..1000)
                    .map(|i| {
                        (
                            None,
                            Some(TodoItem::new(format!("滚动测试 {i}"), today().to_string())),
                        )
                    })
                    .collect();
                self.enqueue_todos(
                    Job {
                        items,
                        ..Default::default()
                    },
                    w,
                    c,
                );
                self.set_filter(2, c)
            }
            15 => {
                let input = self.body_input.read(c);
                let pos = input.cursor();
                // set_scroll_y_f64 takes effect at the next editor layout.
                assert!(input.scroll_y_f64() < -100.);
                let rect = Self::task_line_rect(input, pos).expect("task line visible");
                let line = input
                    .prepaint_caret_geometry()
                    .expect("task caret visible")
                    .cursor_bounds();
                let error = f32::from(line.center().y - rect.center().y).abs();
                eprintln!("task line highlight error {error} px");
                assert!(error < 2.0, "incorrect task highlight position");
                assert_eq!(self.todos.rows.len(), 1001);
                self.tab_ui
                    .task_scroll
                    .set_offset(gpui::point(px(0.), px(-ROW * 700.)));
            }
            16 => {
                assert!(-f32::from(self.tab_ui.task_scroll.offset().y) > ROW * 650.);
                self.select_batch(self.todos.rows[0].key.clone(), false, c);
                self.select_batch(self.todos.rows[499].key.clone(), true, c);
                assert_eq!(self.batch.ids.len(), 500);
                self.todo_action("编辑", w, c);
                let f = &mut self.todos.form;
                assert_eq!(f.inputs.len(), EDIT_PAGE);
                f.inputs[0].update(c, |s, c| s.set_value("跨页保留", w, c));
                f.capture(c);
                f.show_page(62, w, c);
                assert_eq!(f.inputs.len(), 4);
                f.show_page(0, w, c);
                assert_eq!(f.inputs[0].read(c).value(), "跨页保留");
                for field in &f.inputs {
                    let state = field.read(c);
                    assert_eq!(state.cursor(), state.value().len());
                }
                self.close_overlay(c);
            }
            17 => self.todo_action("完成", w, c),
            18 => {
                assert_eq!(self.todos.rows.iter().filter(|r| r.done).count(), 501);
                self.view = "all".into();
                self.set_filter(0, c)
            }
            19 => {
                let before = self.workspace.recent.len();
                self.select_all_rows(c);
                assert_eq!(self.batch.ids.len(), self.notes.len());
                assert_eq!(self.workspace.recent.len(), before);
            }
            20 => {
                self.batch = Default::default();
                self.open_tasks(w, c);
                self.set_filter(1, c)
            }
            21 => {
                let id = self.todos.rows[0].line.as_ref().unwrap().0.clone();
                self.ignore_tasks(&id, true, w, c)
            }
            22 => {
                assert!(self.notes.iter().any(|n| n.ignore_tasks));
                assert!(self.undo_label().is_some());
                self.undo_last(w, c)
            }
            23 => {
                assert!(self.notes.iter().all(|n| !n.ignore_tasks));
                // Close only the start page from the standalone task scenario.
                // The next test exercises a workspace with one preview tab.
                if let Some(home) = self.workspace.tabs.iter().position(|tab| tab.id.is_none()) {
                    assert_ne!(home, self.workspace.active);
                    self.tab_change(w, c, |space| space.close(home));
                }
                assert!(self.undo.is_none());
                self.view = "all".into();
                self.set_filter(0, c)
            }
            _ => unreachable!(),
        }
        c.notify()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copy_draft_only_inserts_new_items() {
        let day = today();
        let job = Job::copy_draft((vec![], vec!["未提交".into()], day));
        let (before, after) = &job.items[0];
        assert!(before.is_none() && job.notes.is_empty());
        let copied = after.as_ref().unwrap();
        assert_eq!(copied.text, "未提交");
        assert_eq!(copied.date, day.to_string());
        assert_eq!(job.keys[0], copied.id);
    }
    #[test]
    fn selection_does_not_follow_replacement_at_same_offset() {
        let mut line = TaskLine {
            text: "A".into(),
            checked: false,
            line: 2,
            offset: 11,
        };
        let selected = task_key("doc", &line);
        line.text = "B".into();
        assert_ne!(task_key("doc", &line), selected);
    }
    #[test]
    fn chronological_groups_then_completion() {
        let today = Date::new(2026, 12, 31).unwrap();
        let row = |d: Option<Date>, done: bool, created: i64, solo: bool| {
            let mut t = TodoItem::new("test".into(), today.to_string());
            t.created_at = created;
            t.completed_at = done.then_some(created);
            Row {
                key: created.to_string(),
                item: solo.then_some(t),
                line: None,
                text: String::new(),
                meta: String::new(),
                done,
                date: d,
            }
        };
        let mut rows = [
            row(None, false, 1, false),
            row(Some(today), false, 2, true),
            row(Some(today), false, 3, true),
            row(Some(today), false, 4, false),
            row(today.yesterday().ok(), false, 5, false),
            row(today.tomorrow().ok(), false, 6, true),
            row(None, true, 7, false),
            row(Some(today), true, 8, true),
            row(Some(today), true, 9, true),
        ];
        rows.sort_by_key(|r| r.order(today));
        assert_eq!(
            rows.map(|v| v.key),
            ["5", "3", "2", "4", "6", "1", "9", "8", "7"]
        )
    }
}
