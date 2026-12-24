//! One per-workspace floating view. Persist references, never copies of task text.
use super::*;
use crate::backend::card_window::{DesktopRect, NativeCardWindow, active_work_area};
use gpui::{
    AnyWindowHandle, Bounds, WeakEntity, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions, point, size,
};
use gpui_component::{Icon, Sizable as _};
use gpui_kit_assets::IconName as I;

#[derive(Clone, Debug, Hash, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(in crate::ui) enum Pin {
    Item(String),
    Line {
        id: String,
        line: usize,
        fingerprint: u64,
    },
}
impl Pin {
    pub(in crate::ui) fn line(id: &str, t: &TaskLine) -> Self {
        // Completion changes the checkbox byte, never the identity of the pinned line.
        let mut hash = DefaultHasher::new();
        t.text.hash(&mut hash);
        Self::Line {
            id: id.to_owned(),
            line: t.line,
            fingerprint: hash.finish(),
        }
    }
}
impl Row {
    pub(in crate::ui) fn pin(&self) -> Pin {
        match &self.line {
            Some((id, t)) => Pin::line(id, t),
            None => Pin::Item(self.key.clone()),
        }
    }
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Desktop {
    pub(super) pins: Vec<Pin>,
    hidden: bool,
    // Distinguish an explicitly open empty card from a never-used desktop.
    open_empty: bool,
    hide_done: bool,
    collapsed: bool,
    origin: Option<(f32, f32)>,
}
impl Desktop {
    // Only follow a rename/deletion performed through the validated task editor.
    // External edits must match both the original line and its text fingerprint.
    pub(super) fn changed_pins(&self, job: &Job) -> HashMap<Pin, Option<Pin>> {
        let mut changes = HashMap::new();
        if self.pins.is_empty() {
            return changes;
        }
        for (old, new) in &job.items {
            if new.is_none()
                && let Some(old) = old
            {
                changes.insert(Pin::Item(old.id.clone()), None);
            }
        }
        for patch in &job.notes {
            let id = &patch.base.id;
            if !self
                .pins
                .iter()
                .any(|pin| matches!(pin,Pin::Line{id:note,..} if note==id))
            {
                continue;
            }
            let Some(body) = patch.body.as_ref() else {
                continue;
            };
            let old = mynote_core::knowledge::Document::parse(&patch.base).tasks;
            let mut next = patch.base.clone();
            next.body.clone_from(body);
            let new = mynote_core::knowledge::Document::parse(&next).tasks;
            let deleting = new.len() < old.len();
            if new.len() > old.len() {
                continue;
            }
            let mut remaining = new.iter();
            let edited: HashSet<_> = patch.keys.iter().collect();
            for t in old {
                let p = Pin::line(id, &t);
                if deleting && edited.contains(&task_key(id, &t)) {
                    changes.insert(p, None);
                } else if let Some(row) = remaining.next() {
                    let next = Pin::line(id, row);
                    if p != next {
                        changes.insert(p, Some(next));
                    }
                }
            }
        }
        changes
    }
}

#[derive(Default)]
pub(super) struct Handle {
    window: Option<AnyWindowHandle>,
    opening: bool,
    attempted: bool,
    // Only pin identities survive the fade. Re-resolve rows so locked notes stay private.
    exit: Option<(Instant, Vec<Pin>)>,
    pub(super) pin_epoch: u64,
    #[cfg(all(test, windows))]
    frame: std::cell::Cell<(f32, f32, bool, usize, bool)>,
}

fn available(a: &MyNoteApp, c: &App) -> bool {
    !super::super::app_lock::locked(c)
        && !a.guard.locked
        && !a.guard.exclusive()
        && !a.backup.blocked()
        && a.guard.quitting.is_none()
}

impl MyNoteApp {
    pub(in crate::ui) fn merge_startup_card(&self, saved: &mut Position) {
        // A user can open or dismiss the popup while the old session is loading.
        let live = &self.workspace.todo.desktop;
        if live.hidden || live.open_empty {
            let mut current = live.clone();
            if self.todos.card.pin_epoch == 0 {
                for pin in &saved.desktop.pins {
                    if !current.pins.contains(pin) {
                        current.pins.push(pin.clone());
                    }
                }
            }
            saved.desktop = current;
        }
    }

    fn handle_card_action(&mut self, action: Action, w: &mut Window, c: &mut Context<Self>) {
        if matches!(action, Action::Check(..) | Action::New) {
            if self.overlay != ActiveOverlay::None || self.batch.enabled {
                if matches!(action, Action::New) {
                    show_current_process_window();
                    w.activate_window();
                }
                self.show_toast("请先结束当前操作", false, c);
                return;
            }
            self.todos.menu = None;
        }
        let d = &mut self.workspace.todo.desktop;
        match action {
            Action::Close | Action::Hide => unreachable!("dismissal is committed on click"),
            Action::Move(x, y) => d.origin = Some((x, y)),
            Action::Fold => d.collapsed = !d.collapsed,
            Action::Filter => d.hide_done = !d.hide_done,
            Action::Remove(pin) => d.pins.retain(|p| *p != pin),
            Action::Clear => {
                d.pins.clear();
                self.todos.card.pin_epoch = self.todos.card.pin_epoch.wrapping_add(1);
                self.todos.form.pin_new = false;
            }
            Action::Check(pin, expected) => {
                if let Some(row) = self
                    .desktop_rows()
                    .into_iter()
                    .find(|r| r.pin() == pin && r.done == expected)
                {
                    self.on_tasks(if expected { "取消完成" } else { "完成" }, vec![row], w, c);
                }
            }
            Action::Expand => d.collapsed = false,
            Action::New => {
                show_current_process_window();
                w.activate_window();
                self.new_todo(String::new(), w, c);
                self.todos.form.pin_new = true
            }
        }
    }

    pub(in crate::ui) fn animate_todos(&self, w: &mut Window) {
        if !self.todos.ticks.is_empty() {
            w.request_animation_frame()
        }
    }

    fn desktop_rows(&self) -> Vec<Row> {
        self.desktop_rows_for(&self.workspace.todo.desktop.pins)
    }

    pub(in crate::ui) fn desktop_rows_for(&self, pins: &[Pin]) -> Vec<Row> {
        if pins.is_empty() {
            return vec![];
        }
        let index = self.todos.item_index.get_or_init(|| {
            self.todos
                .store
                .items
                .iter()
                .enumerate()
                .map(|(i, t)| (t.id.clone(), i))
                .collect()
        });
        pins.iter()
            .filter_map(|pin| match pin {
                Pin::Item(id) => {
                    let t = self.todos.store.items.get(*index.get(id)?)?;
                    if &t.id != id {
                        return None;
                    }
                    Some(Row {
                        key: id.clone(),
                        item: Some(t.clone()),
                        line: None,
                        text: t.text.clone(),
                        meta: format!("独立待办 · {}", t.date),
                        date: core::valid_date(&t.date),
                        done: t.done,
                    })
                }
                Pin::Line { id, line, .. } => {
                    let n = self.search.cached(id)?;
                    if n.encrypted || n.ignore_tasks {
                        return None;
                    }
                    let tasks = &self.search.knowledge.get(id)?.tasks;
                    let t = &tasks[tasks.binary_search_by_key(line, |t| t.line).ok()?];
                    if &Pin::line(id, t) != pin {
                        return None;
                    }
                    Some(Row {
                        key: task_key(id, t),
                        item: None,
                        line: Some((id.clone(), t.clone())),
                        text: t.text.clone(),
                        meta: format!("{} · 第 {} 行", n.title, t.line),
                        date: core::dates(&t.text)
                            .next()
                            .or_else(|| core::valid_date(&n.title)),
                        done: t.checked,
                    })
                }
            })
            .collect()
    }

    pub(super) fn pin_todos(
        &mut self,
        rows: &[Row],
        add: bool,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        self.batch = Default::default();
        self.update_task_pins(rows.iter().map(Row::pin), add, w, c);
    }

    pub(super) fn update_task_pins(
        &mut self,
        tasks: impl Iterator<Item = Pin>,
        add: bool,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        self.todos.menu = None;
        let before = self.workspace.todo.desktop.clone();
        let pins = &mut self.workspace.todo.desktop.pins;
        if add {
            let mut existing: HashSet<_> = pins.iter().cloned().collect();
            pins.extend(tasks.filter(|p| existing.insert(p.clone())));
        } else {
            let remove: HashSet<_> = tasks.collect();
            pins.retain(|p| !remove.contains(p));
        }
        self.todos.stamp = None;
        if add {
            self.show_todo_card(w, c)
        }
        let expected = self.workspace.todo.desktop.pins.clone();
        self.checkpoint_workspace(true, c);
        if before.pins != expected {
            self.offer_undo(
                if add {
                    "已钉到桌面"
                } else {
                    "已从桌面移除，原待办保留"
                },
                if add {
                    "撤销钉到桌面"
                } else {
                    "撤销移除"
                },
                c,
                move |a, w, c| {
                    let current = &mut a.workspace.todo.desktop;
                    if current.pins != expected {
                        a.undo_changed(c);
                        return;
                    }
                    current.pins = before.pins;
                    current.open_empty = before.open_empty;
                    current.hidden = before.hidden;
                    if current.hidden || (current.pins.is_empty() && !current.open_empty) {
                        a.close_todo_card(c)
                    } else {
                        a.sync_todo_card(w, c)
                    }
                    a.todos.stamp = None;
                    a.checkpoint_workspace(true, c);
                    a.show_toast("已撤销桌面待办操作", false, c);
                },
            );
        }
        c.notify()
    }

    pub(in crate::ui) fn reset_synced_todo_card(&mut self, c: &mut Context<Self>) {
        self.close_todo_card(c);
        self.todos.card.attempted = false;
    }

    pub(in crate::ui) fn close_todo_card(&mut self, c: &mut Context<Self>) {
        // Window teardown on quit/lock must never change the user's saved pins.
        self.todos.card.opening = false;
        self.todos.card.exit = None;
        if let Some(handle) = self.todos.card.window.take() {
            let _ = handle.update(c, |_, window, _| window.remove_window());
        }
        self.todos.card.attempted = true;
    }

    pub(in crate::ui) fn show_todo_card(&mut self, w: &mut Window, c: &mut Context<Self>) {
        self.todos.card.exit = None;
        self.workspace.todo.desktop.hidden = false;
        self.workspace.todo.desktop.open_empty = true;
        self.workspace.todo.desktop.collapsed = false;
        if let Some(handle) = self.todos.card.window {
            if handle
                .update(c, |_, win, _| {
                    if !cfg!(test)
                        && let Some(n) = NativeCardWindow::from_window(win)
                    {
                        n.show_window(true)
                    }
                    win.refresh();
                })
                .is_ok()
            {
                c.notify();
                return;
            }
            self.todos.card.window = None;
        }
        self.todos.card.attempted = false;
        self.open_todo_card(w, c);
        c.notify()
    }
    pub(super) fn sync_todo_card(&mut self, w: &mut Window, c: &mut Context<Self>) {
        let desktop = &self.workspace.todo.desktop;
        if !desktop.hidden
            && (desktop.open_empty || !desktop.pins.is_empty())
            && !self.todos.card.attempted
            && self.todos.loaded
            && !self.tab_ui.awaiting_workspace
            && available(self, c)
        {
            self.open_todo_card(w, c);
        }
    }
    fn open_todo_card(&mut self, w: &mut Window, c: &mut Context<Self>) {
        if self.todos.card.opening || !available(self, c) {
            return;
        }
        self.todos.card.opening = true;
        self.todos.card.attempted = true;
        let owner = c.weak_entity();
        let main = w.window_handle();
        let session = self.session.clone();
        let work = active_work_area();
        let (x, y) = self
            .workspace
            .todo
            .desktop
            .origin
            .unwrap_or((work.right() - 416., work.y + 88.));
        let rect = DesktopRect::new(x, y, 350., 288.).clamp_into(work, 12.);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(rect.x), px(rect.y)),
                size(px(rect.w), px(rect.h)),
            ))),
            titlebar: None,
            focus: false,
            show: false,
            kind: WindowKind::PopUp,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let id = session.clone();
        let open = c.open_window(opts, move |w, c| {
            let handle = w.window_handle();
            let valid = owner
                .update(c, |a, c| {
                    if !Arc::ptr_eq(&session, &a.session) || !a.todos.card.opening {
                        return false;
                    }
                    a.todos.card.opening = false;
                    if !available(a, c) || a.workspace.todo.desktop.hidden {
                        a.todos.card.attempted = false;
                        return false;
                    }
                    a.todos.card.window = Some(handle);
                    a.workspace.todo.desktop.open_empty = true;
                    true
                })
                .unwrap_or(false);
            let card = c.new(|c| {
                let observe = owner
                    .upgrade()
                    .map(|app| c.observe(&app, |_, _, c| c.notify()));
                Card {
                    owner,
                    session,
                    main,
                    drag_seq: 0,
                    _observe: observe,
                    more: false,
                    selection: None,
                    motion: Default::default(),
                    height: 0.,
                    scroll: Default::default(),
                }
            });
            if !valid {
                w.remove_window();
                return card;
            }
            let weak = card.downgrade();
            w.on_window_should_close(c, move |_, c| {
                let _ = weak.update(c, |v, c| v.send(Action::Close, c));
                false
            });
            card.update(c, |_, c| {
                c.spawn_in(w, async move |weak, c| {
                    let native = weak
                        .update_in(c, |v, w, c| {
                            v.live(c).and_then(|_| NativeCardWindow::from_window(w))
                        })
                        .ok()
                        .flatten();
                    if let Some(n) = native {
                        n.configure_floating();
                        n.set_frame(rect);
                        if !cfg!(test) {
                            n.show_window(false);
                        }
                        n.invalidate_shadow();
                        let _ = weak.update_in(c, |v, w, c| {
                            v.height = 0.;
                            w.refresh();
                            c.notify()
                        });
                    }
                })
                .detach()
            });
            card
        });
        c.spawn(async move |a, c| {
            if open.await.is_err() {
                let _ = a.update(c, |a, c| {
                    if Arc::ptr_eq(&a.session, &id) {
                        a.todos.card.opening = false;
                        a.show_toast("无法打开待办事项卡片，请点击图钉重试", false, c)
                    }
                });
            }
        })
        .detach()
    }
}

const HEADER: f32 = 58.;
const CARD_ROW: f32 = 55.;
const EXIT_MS: u64 = 145;

#[derive(Default)]
struct CardMotion {
    height: motion::Track,
    progress: motion::Track,
    menu: motion::Track,
    entrance: motion::Track,
    arrow: motion::Track,
}

struct Card {
    owner: WeakEntity<MyNoteApp>,
    session: Arc<()>,
    main: AnyWindowHandle,
    drag_seq: usize,
    _observe: Option<Subscription>,
    more: bool,
    selection: Option<Pin>,
    motion: CardMotion,
    height: f32,
    scroll: ScrollHandle,
}

enum Action {
    Check(Pin, bool),
    Remove(Pin),
    Expand,
    Clear,
    Close,
    New,
    Hide,
    Fold,
    Filter,
    Move(f32, f32),
}
impl Card {
    fn live<'a>(&self, c: &'a App) -> Option<&'a MyNoteApp> {
        let a = self.owner.upgrade()?.read(c);
        (Arc::ptr_eq(&self.session, &a.session) && !a.guard.locked).then_some(a)
    }
    fn send(&mut self, action: Action, c: &mut Context<Self>) {
        let Some(app) = self.live(c) else { return };
        if app.todos.card.exit.is_some() || !available(app, c) {
            return;
        }
        let owner = self.owner.clone();
        let session = self.session.clone();
        if matches!(action, Action::Hide | Action::Close) {
            let at = Instant::now();
            let fade = !c.reduce_motion();
            self.motion
                .entrance
                .value(0., 1., EXIT_MS as f32, at, !fade);
            self.more = false;
            self.drag_seq = self.drag_seq.wrapping_add(1);
            // Quit may run before the next frame. Only native teardown can wait.
            let _ = owner.update(c, |a, c| {
                let d = &mut a.workspace.todo.desktop;
                d.hidden = true;
                d.open_empty = false;
                let outgoing = if matches!(action, Action::Close) {
                    a.todos.form.pin_new = false;
                    a.todos.card.pin_epoch = a.todos.card.pin_epoch.wrapping_add(1);
                    std::mem::take(&mut d.pins)
                } else {
                    d.pins.clone()
                };
                a.todos.card.exit = Some((at, outgoing));
                a.todos.stamp = None;
                a.checkpoint_card_change(c);
                c.notify();
            });
            c.spawn(async move |_, c| {
                if fade {
                    c.background_executor()
                        .timer(Duration::from_millis(EXIT_MS))
                        .await;
                }
                let _ = owner.update(c, |a, c| {
                    if Arc::ptr_eq(&a.session, &session)
                        && a.todos.card.exit.as_ref().is_some_and(|e| e.0 == at)
                    {
                        a.close_todo_card(c);
                        c.notify();
                    }
                });
            })
            .detach();
            c.notify();
            return;
        }
        if !matches!(action, Action::Move(..) | Action::Expand) {
            self.more = false;
        }
        let main = self.main;
        c.spawn(async move |_, c| {
            c.update(|c| {
                let _ = main.update(c, |_, w, c| {
                    let _ = owner.update(c, |a, c| {
                        if !Arc::ptr_eq(&a.session, &session)
                            || !available(a, c)
                            || a.todos.card.exit.is_some()
                        {
                            return;
                        }
                        a.handle_card_action(action, w, c);
                        c.notify()
                    });
                });
            });
        })
        .detach();
        c.notify()
    }
}

fn button(id: &'static str, icon: I) -> gpui::Stateful<gpui::Div> {
    h_flex()
        .id(id)
        .size(px(26.))
        .rounded(px(6.))
        .justify_center()
        .relative()
        .pressable()
        .text_color(t::fg2())
        .hover(|s| s.bg(t::bg4()).text_color(t::fg()))
        .child(Icon::new(icon).small())
}
fn progress(fraction: f32) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, (), w, _| {
            for (amount, color) in [(1., t::bg4()), (fraction, t::amber())] {
                if amount <= 0. {
                    continue;
                }
                let mut arc = gpui::PathBuilder::stroke(px(2.2));
                for i in 0..=64 {
                    let angle = std::f32::consts::TAU * amount * i as f32 / 64.;
                    let p = bounds.center() + point(px(10. * angle.sin()), px(-10. * angle.cos()));
                    if i == 0 {
                        arc.move_to(p)
                    } else {
                        arc.line_to(p)
                    }
                }
                if let Ok(path) = arc.build() {
                    w.paint_path(path, color)
                }
            }
        },
    )
    .size(px(24.))
}
impl Card {
    // The borderless Windows popup has no system caption to drag. Use the same
    // logical screen coordinates and button state as floating note cards.
    fn drag(&mut self, w: &mut Window, c: &mut Context<Self>) {
        let Some(native) = NativeCardWindow::from_window(w) else {
            return;
        };
        let (Some(frame), Some((x, y))) = (native.frame(), native.cursor_pos()) else {
            return;
        };
        self.drag_seq = self.drag_seq.wrapping_add(1);
        let seq = self.drag_seq;
        c.spawn_in(w, async move |weak, c| {
            let mut last = (frame.x, frame.y);
            loop {
                c.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let down = crate::backend::card_window::is_mouse_button_down(false);
                let keep = weak
                    .update(c, |card, c| {
                        if card.drag_seq != seq || !card.live(c).is_some_and(|a| available(a, c)) {
                            return false;
                        }
                        if !down {
                            card.send(Action::Move(last.0, last.1), c);
                        }
                        down
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
                if let Some((mx, my)) = native.cursor_pos() {
                    let dest =
                        DesktopRect::new(frame.x + mx - x, frame.y + my - y, frame.w, frame.h)
                            .clamp_into(native.work_area(), 8.);
                    if last != (dest.x, dest.y) {
                        native.set_position(dest.x, dest.y);
                        last = (dest.x, dest.y)
                    }
                }
            }
        })
        .detach()
    }
    fn resize(&mut self, h: f32, w: &mut Window, c: &mut Context<Self>) {
        if h == self.height {
            return;
        }
        self.height = h;
        c.spawn_in(w, async move |weak, c| {
            let native = weak
                .update_in(c, |card, w, c| {
                    if card.height != h || card.live(c).is_none() {
                        return None;
                    }
                    NativeCardWindow::from_window(w)
                })
                .ok()
                .flatten();
            if let Some(n) = native
                && let Some(mut frame) = n.frame()
            {
                frame.h = h;
                n.set_frame(frame.clamp_into(n.work_area(), 8.));
                n.invalidate_shadow()
            }
        })
        .detach()
    }
    fn row(
        &self,
        row: &Row,
        ink: motion::Ink,
        track: &helpers::ChoiceTrack,
        c: &mut Context<Self>,
    ) -> AnyElement {
        let pin = row.pin();
        let select = pin.clone();
        let selected = self.selection.as_ref() == Some(&pin);
        let remove = pin.clone();
        let done = row.done;
        let key: SharedString = format!("pinned-{}", row.key).into();
        h_flex()
            .id(key)
            .h(px(CARD_ROW))
            .flex_shrink_0()
            .w_full()
            .px(px(9.))
            .gap(px(10.))
            .rounded(px(8.))
            .group("pinned-row")
            .relative()
            .when(selected, |r| r.child(track.mark()))
            .list_feedback(selected)
            .on_click(c.listener(move |v, _, _, c| {
                if v.live(c).is_some_and(|a| a.todos.card.exit.is_none()) {
                    v.selection = Some(select.clone());
                    c.notify()
                }
            }))
            .child(ink.checkbox().on_click(c.listener(move |v, _, _, c| {
                c.stop_propagation();
                v.send(Action::Check(pin.clone(), done), c)
            })))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(3.))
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
                            .text_size(px(11.5))
                            .text_color(t::fg3())
                            .truncate()
                            .child(row.meta.clone()),
                    ),
            )
            .child(
                button("unpin-todo", I::X)
                    .invisible()
                    .group_hover("pinned-row", |s| s.visible())
                    .on_click(c.listener(move |v, _, _, c| {
                        c.stop_propagation();
                        v.send(Action::Remove(remove.clone()), c)
                    })),
            )
            .into_any_element()
    }
}
impl Render for Card {
    fn render(&mut self, w: &mut Window, c: &mut Context<Self>) -> impl IntoElement {
        let Some(a) = self.live(c) else {
            w.remove_window();
            return div().into_any_element();
        };
        if !available(a, c) {
            w.blur(c);
            return div().size_full().bg(t::bg1()).into_any_element();
        }
        let d = &a.workspace.todo.desktop;
        let exit = a.todos.card.exit.as_ref();
        let pins = exit.map_or(&d.pins, |e| &e.1);
        let rows = a.desktop_rows_for(pins);
        let total = rows.len();
        let done = rows.iter().filter(|r| r.done).count();
        let folded = d.collapsed && !self.more;
        let hide_done = d.hide_done;
        let count = pins.len();
        if self.selection.as_ref().is_some_and(|p| !pins.contains(p)) {
            self.selection = None;
        }
        let visible: Vec<_> = rows
            .iter()
            .filter(|row| !hide_done || !row.done || a.todos.ticks.contains_key(&row.pin()))
            .collect();
        let n = visible.len();
        let now = Instant::now();
        let reduced = c.reduce_motion();
        let motion = &mut self.motion;
        let goal = done as f32 / total.max(1) as f32;
        let fraction = motion.progress.value(goal, 0., 320., now, reduced);
        let menu_target = u8::from(self.more) as f32;
        let menu_alpha = motion.menu.value(menu_target, 0., 140., now, reduced);
        let open = u8::from(!folded) as f32;
        let arrow = motion.arrow.value(open, open, 220., now, reduced);
        let opacity_target = u8::from(exit.is_none()) as f32;
        let alpha = motion
            .entrance
            .value(opacity_target, 0., 180., now, reduced);
        // A folded popover must restore the actual list, not just allocate blank space.
        let expanded = 108. + CARD_ROW * n.clamp(1, 7) as f32;
        // The menu fits the minimum expanded card, including its bottom margin.
        let target = if folded { HEADER } else { expanded };
        let height = motion.height.value(
            target,
            target,
            if folded { 220. } else { 270. },
            now,
            reduced,
        );
        let body = ((height - HEADER) / (expanded - HEADER)).clamp(0., 1.);
        if height != target
            || fraction != goal
            || arrow != open
            || menu_alpha != menu_target
            || alpha != opacity_target
        {
            w.request_animation_frame();
        }
        let max_top = (n as f32 * CARD_ROW - (expanded - 102.)).max(0.);
        let offset = -f32::from(self.scroll.offset().y);
        if offset > max_top {
            self.scroll.set_offset(point(px(0.), px(-max_top)))
        }
        let top = (offset.clamp(0., max_top) / CARD_ROW) as usize;
        let start = top.saturating_sub(2).min(n);
        let end = (top + 11).min(n);
        let shown = visible[start..end]
            .iter()
            .map(|r| (*r, a.todos.ink(r)))
            .collect::<Vec<_>>();
        let message = if count > total {
            "部分待办已变动或不可用"
        } else if n == 0 && total > 0 {
            "全部完成"
        } else {
            "点击待办右侧图钉，或在下方添加"
        };
        a.animate_todos(w);
        #[cfg(all(test, windows))]
        a.todos.card.frame.set((
            height,
            fraction,
            self.more,
            if height > HEADER { n } else { 0 },
            self.selection.is_some(),
        ));
        // Allocate at most once before growing and once after shrinking. Keep
        // the transparent native surface fixed throughout the painted motion.
        if target > self.height || height == target {
            self.resize(target, w, c)
        }
        let menu = self.more;
        let track = helpers::ChoiceTrack {
            color: Some(t::list_selected()),
            ..Default::default()
        };
        let list = shown
            .into_iter()
            .map(|(row, ink)| self.row(row, ink, &track, c))
            .collect::<Vec<_>>();
        v_flex()
            .relative()
            .w_full()
            .h(px(height))
            .opacity(alpha)
            .overflow_hidden()
            .rounded(px(14.))
            .border_1()
            .border_color(t::line2())
            .bg(t::bg2())
            .text_color(t::fg())
            .text_size(px(13.))
            .id("desktop-tasks")
            .child(super::super::app_lock::mouse_activity())
            .capture_key_down(super::super::app_lock::card_key)
            .on_mouse_down(
                MouseButton::Left,
                c.listener(|v, _, _, c| {
                    if v.more {
                        v.more = false;
                        c.notify()
                    }
                }),
            )
            .child(
                h_flex()
                    .h(px(56.))
                    .flex_shrink_0()
                    .px(px(14.))
                    .gap(px(6.))
                    .child(
                        h_flex()
                            .id("move-card")
                            .gap(px(9.))
                            .flex_1()
                            .h_full()
                            .pl(px(4.))
                            .on_mouse_down(MouseButton::Left, c.listener(|v, _, w, c| v.drag(w, c)))
                            .child(progress(fraction))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child("待办事项"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(t::fg2())
                                    .child(format!("{done} / {total}")),
                            ),
                    )
                    .child(
                        h_flex()
                            .id("fold")
                            .size(px(26.))
                            .rounded(px(6.))
                            .justify_center()
                            .relative()
                            .pressable()
                            .hover(|s| s.bg(t::bg4()))
                            .child(
                                gpui::canvas(
                                    |_, _, _| (),
                                    move |b, (), w, _| {
                                        let mut path = gpui::PathBuilder::stroke(px(1.6));
                                        let dy = px(2.2 * (1. - 2. * arrow));
                                        path.move_to(b.center() + point(px(-4.5), -dy));
                                        path.line_to(b.center() + point(px(0.), dy));
                                        path.line_to(b.center() + point(px(4.5), -dy));
                                        if let Ok(path) = path.build() {
                                            w.paint_path(path, t::fg2())
                                        }
                                    },
                                )
                                .size(px(16.)),
                            )
                            .on_click(c.listener(|v, _, _, c| v.send(Action::Fold, c))),
                    )
                    .child(
                        button("more", I::Ellipsis)
                            .when(menu, |s| s.bg(t::bg4()))
                            .on_mouse_down(MouseButton::Left, |_, _, c| c.stop_propagation())
                            .on_click(c.listener(move |v, _, _, c| {
                                v.more = !v.more;
                                if v.more && folded {
                                    v.send(Action::Expand, c)
                                }
                                c.notify()
                            })),
                    )
                    .child(
                        button("close-task-card", I::X)
                            .on_click(c.listener(|v, _, _, c| v.send(Action::Close, c))),
                    ),
            )
            .when(height > HEADER, |s| {
                s.child(
                    v_flex()
                        .h(px((height - HEADER).max(0.)))
                        .w_full()
                        .overflow_hidden()
                        .opacity(body)
                        .child(
                            v_flex()
                                .h(px(expanded.max(height) - HEADER))
                                .w_full()
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .relative()
                                        .flex_1()
                                        .min_h(px(0.))
                                        .child(
                                            v_flex()
                                                .id("pinned-tasks")
                                                .size_full()
                                                .px(px(10.))
                                                .overflow_y_scroll()
                                                .track_scroll(&self.scroll)
                                                .on_scroll(c.listener(|_, _, _, c| c.notify()))
                                                .child(
                                                    v_flex()
                                                        .relative()
                                                        .w_full()
                                                        .flex_shrink_0()
                                                        .id("pinned-row-track")
                                                        .child(track)
                                                        .child(
                                                            div()
                                                                .h(px(start as f32 * CARD_ROW))
                                                                .flex_shrink_0(),
                                                        )
                                                        .children(list)
                                                        .child(
                                                            div()
                                                                .h(px((n - end) as f32 * CARD_ROW))
                                                                .flex_shrink_0(),
                                                        ),
                                                )
                                                .when(n == 0, |s| {
                                                    s.child(
                                                        div()
                                                            .p(px(14.))
                                                            .text_size(px(12.))
                                                            .text_color(t::fg2())
                                                            .child(message),
                                                    )
                                                }),
                                        )
                                        .vertical_scrollbar(&self.scroll),
                                )
                                .child(
                                    h_flex()
                                        .mx(px(17.))
                                        .h(px(44.))
                                        .border_t_1()
                                        .border_color(t::line())
                                        .justify_between()
                                        .text_size(px(12.))
                                        .text_color(t::fg2())
                                        .child(if count > total {
                                            format!("{} 项不可用", count - total)
                                        } else if total == 0 {
                                            "暂无待办".into()
                                        } else if done == total {
                                            "全部完成".into()
                                        } else {
                                            format!("还剩 {} 项", total - done)
                                        })
                                        .child(
                                            div()
                                                .id("add")
                                                .relative()
                                                .pressable()
                                                .py(px(6.))
                                                .hover(|s| s.text_color(t::amber()))
                                                .child("＋ 添加待办")
                                                .on_click(
                                                    c.listener(|v, _, _, c| v.send(Action::New, c)),
                                                ),
                                        ),
                                ),
                        ),
                )
            })
            .when(menu, |s| {
                s.child(
                    div()
                        .id("dismiss-card-menu")
                        .absolute()
                        .top(px(55.))
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .occlude()
                        .on_click(c.listener(|v, _, _, c| {
                            v.more = false;
                            c.notify()
                        })),
                )
            })
            .when(menu_alpha > 0., |s| {
                s.child(
                    v_flex()
                        .opacity(menu_alpha)
                        .absolute()
                        .id("card-menu")
                        .occlude()
                        .right(px(12.))
                        .top(px(45. - 4. * (1. - menu_alpha)))
                        .w(px(148.))
                        .p(px(5.))
                        .rounded(px(9.))
                        .border_1()
                        .border_color(t::line2())
                        .bg(t::bg3())
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, c| c.stop_propagation())
                        .children(
                            [
                                if hide_done {
                                    "显示已完成"
                                } else {
                                    "隐藏已完成"
                                },
                                "隐藏卡片",
                                "全部从桌面移除",
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(i, label)| {
                                div()
                                    .id(("card-option", i))
                                    .px(px(10.))
                                    .h(px(32.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(6.))
                                    .relative()
                                    .pressable()
                                    .hover(|s| s.bg(t::bg4()))
                                    .child(label)
                                    .on_click(c.listener(move |v, _, _, c| {
                                        if !v.more {
                                            return;
                                        }
                                        v.send(
                                            match i {
                                                0 => Action::Filter,
                                                1 => Action::Hide,
                                                _ => Action::Clear,
                                            },
                                            c,
                                        )
                                    }))
                            }),
                        ),
                )
            })
            .into_any_element()
    }
}

#[cfg(all(test, windows))]
impl MyNoteApp {
    pub(in crate::ui) fn probe_pin_todos(&mut self, w: &mut Window, c: &mut Context<Self>) {
        let solo = self
            .todos
            .rows
            .iter()
            .find(|r| r.item.is_some())
            .unwrap()
            .clone();
        let note = self
            .todos
            .rows
            .iter()
            .find(|r| r.line.is_some())
            .unwrap()
            .clone();
        self.select_batch(solo.key.clone(), false, c);
        self.select_batch(note.key.clone(), false, c);
        self.todo_action("钉到桌面", w, c);
        assert!(!self.batch.enabled);
        let rows = self.desktop_rows();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().any(|row| row.pin() == solo.pin()));
        assert!(rows.iter().any(|row| row.pin() == note.pin()));
    }
    pub(in crate::ui) fn probe_card(&self, index: usize) -> Option<(AnyWindowHandle, bool)> {
        let row = self.desktop_rows().into_iter().nth(index)?;
        Some((self.todos.card.window?, row.done))
    }
    pub(in crate::ui) fn probe_card_window(&self) -> Option<AnyWindowHandle> {
        self.todos.card.window
    }
    pub(in crate::ui) fn probe_card_frame(&self) -> (f32, f32, bool, usize, bool) {
        self.todos.card.frame.get()
    }
    pub(in crate::ui) fn probe_card_status(&self) -> (usize, bool, bool) {
        let d = &self.workspace.todo.desktop;
        (d.pins.len(), d.hidden, self.todos.card.window.is_some())
    }
    pub(in crate::ui) fn probe_restore_card(&mut self, w: &mut Window, c: &mut Context<Self>) {
        self.close_todo_card(c);
        self.todos.card = Default::default();
        self.workspace.todo.desktop =
            crate::ui::workspace::Workspace::load(&self.backend.vault.read().unwrap())
                .unwrap()
                .unwrap()
                .todo
                .desktop;
        self.sync_todo_card(w, c);
        c.notify();
    }
    pub(in crate::ui) fn probe_saved_card(&mut self, c: &mut Context<Self>) -> (usize, bool) {
        self.checkpoint_workspace(true, c);
        let saved = crate::ui::workspace::Workspace::load(&self.backend.vault.read().unwrap())
            .unwrap()
            .expect("saved workspace")
            .todo
            .desktop;
        (saved.pins.len(), saved.hidden)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pins_keep_identity_on_toggle_and_reject_replacements() {
        let mut task = TaskLine {
            line: 2,
            checked: false,
            offset: 5,
            text: "private test".into(),
        };
        let pin = Pin::line("abc", &task);
        task.checked = true;
        assert_eq!(pin, Pin::line("abc", &task));
        task.text = "replacement".into();
        assert_ne!(pin, Pin::line("abc", &task));
        let encoded = serde_json::to_string(&pin).unwrap();
        assert!(!encoded.contains("private test"));
        assert_eq!(serde_json::from_str::<Pin>(&encoded).unwrap(), pin);
    }
}
