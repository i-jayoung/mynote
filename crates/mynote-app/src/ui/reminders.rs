//! Persist references, not note text. Delivery state belongs to this device/session.
use super::helpers::{FormInput, Pressable as _, action_btn};
use super::*;
use gpui::{AnyElement, StatefulInteractiveElement};
use gpui_component::scroll::ScrollableElement as _;
use jiff::{Span, civil::DateTime, tz::TimeZone};
use mynote_core::clock::{local_at, local_now, now_ms};
use mynote_core::knowledge::{Document, TaskLine};
use std::time::Instant;
use todos::Pin;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum Target {
    Note(String),
    Task(Pin),
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Reminder {
    pub target: Target,
    due: i64,
    repeat: usize,
    lead: i64,
    snooze: Option<i64>,
}
const CYCLE: [&str; 4] = ["不重复", "每天", "每周", "每月"];
const LEAD: [i64; 4] = [0, 10, 30, 60];
const MIN: i64 = 60_000;
// A single insertion/removal preserves both sides of the edit. Never infer
// identity from a shared line number alone, e.g. deletion followed by a new task.
fn text_extended(a: &str, b: &str) -> bool {
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    if short.is_empty() || short.len() == long.len() {
        return false;
    }
    let prefix: usize = short
        .chars()
        .zip(long.chars())
        .take_while(|(x, y)| x == y)
        .map(|(ch, _)| ch.len_utf8())
        .sum();
    long.ends_with(&short[prefix..])
}

fn moved_task(pin: &Pin, old: &[TaskLine], new: &[TaskLine]) -> Option<Pin> {
    let Pin::Line { id, line, .. } = pin else {
        return None;
    };
    let index = old.binary_search_by_key(line, |t| t.line).ok()?;
    let before = &old[index];
    if Pin::line(id, before) != *pin {
        return None;
    }

    // An in-place edit in the note editor changes the text fingerprint, even
    // when the row never moved. Match the actual task, not its truncated label.
    if let Some(after) = new.get(index)
        && old.len() == new.len()
        && after.line == before.line
        && after.offset == before.offset
        && text_extended(&before.text, &after.text)
        && old
            .iter()
            .zip(new)
            .enumerate()
            .all(|(i, (a, b))| i == index || a.text == b.text)
    {
        return Some(Pin::line(id, after));
    }
    // Follow moves only if the original text identifies exactly one task.
    if old.iter().filter(|t| t.text == before.text).count() != 1 {
        return None;
    }
    let mut matches = new.iter().filter(|t| t.text == before.text);
    let after = matches.next()?;
    (after.line != *line && matches.next().is_none()).then(|| Pin::line(id, after))
}
fn instant(t: DateTime) -> Option<i64> {
    let zoned = TimeZone::system().to_zoned_datetime(t).ok()?;
    (zoned.datetime() == t).then(|| zoned.timestamp().as_millisecond())
}
fn date(ms: i64) -> String {
    local_at(ms)
        .map(|d| d.strftime("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}
impl Reminder {
    fn fire(&self) -> i64 {
        self.snooze
            .unwrap_or_else(|| self.due.saturating_sub(self.lead.clamp(0, 60) * MIN))
    }
    fn advance(&mut self, now: i64) -> Option<()> {
        let mut t = local_at(self.due)?;
        self.snooze = None;
        // Skip missed occurrences after sleep, retaining the local wall clock across DST.
        let mut left = 4000;
        loop {
            t = t
                .checked_add(match self.repeat {
                    1 => Span::new().days(1),
                    2 => Span::new().days(7),
                    3 => Span::new().months(1),
                    _ => return None,
                })
                .ok()?;
            self.due = instant(t).or_else(|| {
                TimeZone::system()
                    .to_zoned_datetime(t)
                    .ok()
                    .map(|v| v.timestamp().as_millisecond())
            })?;
            if self.fire() > now {
                return Some(());
            }
            left -= 1;
            if left == 0 {
                return None;
            }
        }
    }
}
fn remaining(at: i64, now: i64) -> String {
    let ms = at.saturating_sub(now);
    if ms <= 0 {
        return "已到提醒时间".into();
    }
    let seconds = (ms - 1) / 1000 + 1;
    let minutes = seconds / 60;
    let hours = minutes / 60;
    if hours >= 24 {
        format!(
            "还剩 {} 天 {} 小时 {} 分钟",
            hours / 24,
            hours % 24,
            minutes % 60
        )
    } else if hours > 0 {
        format!("还剩 {hours} 小时 {} 分钟", minutes % 60)
    } else if minutes > 0 {
        format!("还剩 {minutes} 分 {} 秒", seconds % 60)
    } else {
        format!("还剩 {seconds} 秒")
    }
}

// The timer only lives while GPUI owns this tooltip. No per-row timers.
struct Countdown {
    at: i64,
    due: i64,
    _timer: Task<()>,
}
impl Countdown {
    fn new(at: i64, due: i64, c: &mut Context<Self>) -> Self {
        let timer = c.spawn(async move |weak, c| {
            while at > now_ms() {
                c.background_executor().timer(Duration::from_secs(1)).await;
                if weak.update(c, |_, c| c.notify()).is_err() {
                    break;
                }
            }
        });
        Self {
            at,
            due,
            _timer: timer,
        }
    }
}
impl Render for Countdown {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .px(px(12.))
            .py(px(9.))
            .gap(px(4.))
            .rounded(px(8.))
            .bg(t::bg3())
            .border_1()
            .border_color(t::line2())
            .shadow_md()
            .text_size(px(12.))
            .text_color(t::fg2())
            .child(
                div()
                    .text_color(t::amber())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(remaining(self.at, now_ms())),
            )
            .child(format!("提醒  {}", date(self.at)))
            .when(self.at != self.due, |s| {
                s.child(format!("到期  {}", date(self.due)))
            })
    }
}
pub(super) struct Alarms {
    pub(super) input: Entity<InputState>,
    target: Option<Target>,
    repeat: usize,
    lead: i64,
    pending: Vec<String>,
    notified: HashMap<String, (i64, String)>,
    last: Option<Instant>,
    error: Option<&'static str>,
    #[cfg(all(test, windows))]
    pub(super) choices: [helpers::ChoiceProbe; 2],
    #[cfg(all(test, windows))]
    pub(super) probes: [ScrollHandle; 2],
}
impl Alarms {
    pub(super) fn editing(&self) -> bool {
        self.target.is_some()
    }
    pub fn new(w: &mut Window, c: &mut Context<MyNoteApp>) -> Self {
        Self {
            input: c.new(|c| InputState::new(w, c).placeholder("YYYY-MM-DD HH:MM")),
            target: None,
            repeat: 0,
            lead: 0,
            pending: vec![],
            notified: Default::default(),
            last: None,
            error: None,
            #[cfg(all(test, windows))]
            choices: Default::default(),
            #[cfg(all(test, windows))]
            probes: Default::default(),
        }
    }
}
pub(super) fn listen(owner: gpui::AnyWindowHandle, c: &mut Context<MyNoteApp>) {
    let weak = c.weak_entity();
    c.on_system_notification_response(move |response, c| {
        let _ = owner.update(c, |_, w, c| {
            let _ = weak.update(c, |a, c| {
                let Some(id) = a
                    .alarms
                    .notified
                    .iter()
                    .find(|(_, (_, tag))| tag.as_str() == response.tag.as_ref())
                    .map(|(k, _)| k.clone())
                else {
                    return;
                };
                if !a.workspace.reminders.contains_key(&id) {
                    return;
                }
                show_current_process_window();
                w.activate_window();
                if app_lock::locked(c)
                    || a.guard.locked
                    || a.guard.exclusive()
                    || a.overlay != ActiveOverlay::None
                {
                    return;
                }
                if response.action_id.as_deref() == Some("later") {
                    a.finish_alarm(&id, true, c)
                } else {
                    a.visit_alarm(&id, w, c)
                }
            });
        });
    });
}
impl MyNoteApp {
    pub(super) fn follow_saved_tasks(&mut self, saved: &Note, c: &mut Context<Self>) {
        if saved.encrypted || saved.ignore_tasks || self.workspace.reminders.is_empty() {
            return;
        }
        let Some(before) = self.search.knowledge.get(&saved.id) else {
            return;
        };
        let mut parsed = None;
        let mut changed = false;
        for reminder in self.workspace.reminders.values_mut() {
            if let Target::Task(pin @ Pin::Line { .. }) = &mut reminder.target
                && matches!(&*pin, Pin::Line {id, ..} if id == &saved.id)
                && let Some(next) = moved_task(
                    pin,
                    &before.tasks,
                    &parsed.get_or_insert_with(|| Document::parse(saved)).tasks,
                )
            {
                *pin = next;
                changed = true;
            }
        }
        if changed {
            self.checkpoint_workspace(true, c);
        }
    }
    pub(super) fn task_alarm_time(&self, pin: &Pin) -> Option<String> {
        self.workspace
            .reminders
            .values()
            .filter(|r| matches!(&r.target,Target::Task(t) if t==pin))
            .min_by_key(|r| r.fire())
            .map(|r| format!("{}  ·  {}", date(r.fire()), CYCLE[r.repeat.min(3)]))
    }
    pub(super) fn task_alarm_icon(&self, pin: &Pin, c: &mut Context<Self>) -> Option<AnyElement> {
        let r = self
            .workspace
            .reminders
            .values()
            .filter(|r| matches!(&r.target, Target::Task(t) if t==pin))
            .min_by_key(|r| r.fire())?;
        let at = r.fire();
        let due = r.due;
        let target = r.target.clone();
        Some(
            h_flex()
                .id("task-alarm")
                .map(|icon| {
                    #[cfg(all(test, windows))]
                    let icon = icon.track_scroll(&self.alarms.probes[0]);
                    icon
                })
                .size(px(22.))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .pressable()
                .hover(|s| s.bg(t::amber_bg()))
                .text_color(if at <= now_ms() { t::red() } else { t::amber() })
                .child(
                    gpui_component::Icon::new(gpui_kit_assets::IconName::AlarmClock).size(px(15.)),
                )
                .tooltip(move |_, c| c.new(|c| Countdown::new(at, due, c)).into())
                .on_mouse_down(gpui::MouseButton::Left, |_, _, c| c.stop_propagation())
                .on_click(c.listener(move |a, _, w, c| {
                    c.stop_propagation();
                    a.open_reminders(Some(target.clone()), w, c)
                }))
                .into_any_element(),
        )
    }
    pub(super) fn jump_task(&mut self, pin: &Pin, w: &mut Window, c: &mut Context<Self>) {
        let Some(row) = self.desktop_rows_for(std::slice::from_ref(pin)).pop() else {
            self.show_toast("待办已变化，请重新选择", false, c);
            return;
        };
        self.open_tasks(w, c);
        if self.saving {
            return;
        }
        self.set_filter(0, c);
        self.search_input.update(c, |i, c| i.set_value("", w, c));
        self.click_todo(&row, false, w, c)
    }
    fn alarm_label(&self, t: &Target) -> Option<String> {
        match t {
            Target::Note(id) => self.notes.iter().find(|n| &n.id == id).map(|n| {
                if n.encrypted {
                    "加密笔记".to_string()
                } else if n.title.is_empty() {
                    "无标题".into()
                } else {
                    n.title.clone()
                }
            }),
            Target::Task(pin) => self
                .desktop_rows_for(std::slice::from_ref(pin))
                .pop()
                .map(|r| r.text),
        }
    }
    pub(super) fn open_reminders(
        &mut self,
        target: Option<Target>,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        self.alarms.target = target;
        self.alarms.error = None;
        if let Some(t) = self.alarms.target.as_ref() {
            let current = self.workspace.reminders.values().find(|r| &r.target == t);
            self.alarms.repeat = current.map_or(0, |r| r.repeat.min(3));
            self.alarms.lead = current.map_or(0, |r| r.lead.clamp(0, 60));
            let due = current
                .map(|r| r.due)
                .or_else(|| {
                    let Target::Task(p) = t else { return None };
                    let day = self.desktop_rows_for(std::slice::from_ref(p)).pop()?.date?;
                    instant(day.at(9, 0, 0, 0)).filter(|ms| *ms > now_ms())
                })
                .unwrap_or_else(|| now_ms() + 10 * MIN);
            self.alarms
                .input
                .update(c, |i, c| i.set_value(date(due), w, c))
        }
        self.open_overlay(ActiveOverlay::Reminders, c)
    }
    pub(super) fn persist_alarms(&mut self, c: &mut Context<Self>) {
        self.checkpoint_workspace(true, c);
        self.refresh_notifications(c);
    }
    fn refresh_notifications(&mut self, c: &mut Context<Self>) {
        self.alarms.pending.retain(|id| {
            self.workspace
                .reminders
                .get(id)
                .is_some_and(|r| r.fire() <= now_ms())
        });
        self.alarms.notified.retain(|id, (at, tag)| {
            let keep = self
                .workspace
                .reminders
                .get(id)
                .is_some_and(|r| r.fire() == *at);
            if !keep {
                c.dismiss_system_notification(tag).detach()
            }
            keep
        });
        c.notify()
    }
    #[cfg(all(test, windows))]
    pub(super) fn check_completed_alarm(&mut self, c: &mut Context<Self>) {
        self.alarms.last = None;
        assert!(!self.poll_reminders(false, c));
        assert!(self.workspace.reminders.is_empty());
    }
    #[cfg(all(test, windows))]
    pub(super) fn probe_alarm_options(&mut self, option: usize, c: &mut Context<Self>) {
        self.alarms.repeat = option;
        self.alarms.lead = LEAD[option];
        c.notify();
    }
    #[cfg(all(test, windows))]
    pub(super) fn check_alarm_delivery(&mut self, w: &mut Window, c: &mut Context<Self>) {
        self.tab_ui.blocked = true;
        self.save_alarm(c);
        assert!(self.alarms.error.is_some() && self.workspace.reminders.is_empty());
        assert!(self.overlay == ActiveOverlay::Reminders);
        self.tab_ui.blocked = false;
        self.save_alarm(c);
        let id = self.workspace.reminders.keys().next().unwrap().clone();
        self.workspace.reminders.get_mut(&id).unwrap().due = now_ms() - MIN;
        self.alarms.last = None;
        assert!(self.poll_reminders(true, c));
        assert_eq!(self.alarms.pending, std::slice::from_ref(&id));
        let tag = self.alarms.notified[&id].clone();
        self.alarms.last = None;
        assert!(!self.poll_reminders(false, c));
        assert_eq!(self.alarms.notified[&id], tag);
        self.finish_alarm(&id, true, c);
        assert!(self.alarms.pending.is_empty());
        assert!(self.workspace.reminders[&id].fire() > now_ms());
        self.alarms.last = None;
        assert!(!self.poll_reminders(false, c));
        self.workspace.reminders.get_mut(&id).unwrap().snooze = Some(now_ms() - 1);
        self.alarms.last = None;
        assert!(self.poll_reminders(false, c));
        self.alarms.last = None;
        assert!(!self.poll_reminders(false, c));
        let previous = self.workspace.reminders[&id].clone();
        self.finish_alarm(&id, false, c);
        assert!(self.workspace.reminders.is_empty());
        self.undo_last(w, c);
        assert!(self.workspace.reminders.get(&id) == Some(&previous));
        self.finish_alarm(&id, false, c);
        assert!(self.workspace.reminders.is_empty());
    }
    pub(super) fn save_alarm(&mut self, c: &mut Context<Self>) {
        let Some(target) = self.alarms.target.clone() else {
            return;
        };
        let raw = self.alarms.input.read(c).value().trim().to_string();
        let parsed = format!("{raw}:00")
            .parse::<DateTime>()
            .ok()
            .and_then(instant);
        let Some(due) = parsed else {
            self.alarms.error = Some("请输入有效的本地时间，例如 2026-12-25 09:30");
            c.notify();
            return;
        };
        if due - self.alarms.lead * MIN <= now_ms() {
            self.alarms.error = Some("提醒时间已经过去，请调整到期时间或提前量");
            c.notify();
            return;
        }
        if self.alarm_label(&target).is_none() {
            self.alarms.error = Some("原笔记或待办已变更");
            c.notify();
            return;
        }
        let key = self
            .workspace
            .reminders
            .iter()
            .find(|(_, r)| r.target == target)
            .map(|(id, _)| id.clone())
            .unwrap_or_else(mynote_core::key_manager::id);
        let previous = self.workspace.reminders.insert(
            key.clone(),
            Reminder {
                target,
                due,
                repeat: self.alarms.repeat,
                lead: self.alarms.lead,
                snooze: None,
            },
        );
        if !self.try_checkpoint_workspace(true, c) {
            if let Some(old) = previous {
                self.workspace.reminders.insert(key, old);
            } else {
                self.workspace.reminders.remove(&key);
            }
            self.alarms.error = Some("工作区暂时无法保存，提醒未更改，请稍后重试");
            c.notify();
            return;
        }
        self.track_change("提醒设置", None);
        self.refresh_notifications(c);
        self.close_overlay(c);
        self.alarm_undo(key, previous, "已设置提醒", c)
    }
    fn alarm_undo(
        &mut self,
        id: String,
        before: Option<Reminder>,
        message: &str,
        c: &mut Context<Self>,
    ) {
        let after = self.workspace.reminders.get(&id).cloned();
        if before == after {
            self.show_toast(message, false, c);
            return;
        }
        self.offer_undo(message, "撤销提醒操作", c, move |a, _, c| {
            let alarms = &mut a.workspace.reminders;
            if alarms.get(&id) != after.as_ref()
                || before.as_ref().is_some_and(|old| {
                    alarms
                        .iter()
                        .any(|(key, r)| key != &id && r.target == old.target)
                })
            {
                a.undo_changed(c);
                return;
            }
            if let Some(old) = before {
                alarms.insert(id.clone(), old);
            } else {
                alarms.remove(&id);
            }
            if !a.try_checkpoint_workspace(true, c) {
                if let Some(saved) = after {
                    a.workspace.reminders.insert(id, saved);
                } else {
                    a.workspace.reminders.remove(&id);
                }
                a.show_toast("工作区保存失败，未更改提醒", false, c);
                return;
            }
            a.track_change("提醒设置", None);
            a.refresh_notifications(c);
            a.alarms.last = None;
            a.show_toast("已撤销提醒操作", false, c);
        });
    }
    fn finish_alarm(&mut self, id: &str, snooze: bool, c: &mut Context<Self>) {
        let previous = self.workspace.reminders.get(id).cloned();
        if let Some(r) = self.workspace.reminders.get_mut(id) {
            if snooze {
                r.snooze = Some(now_ms() + 10 * MIN)
            } else if r.advance(now_ms()).is_none() {
                self.workspace.reminders.remove(id);
            }
        }
        self.persist_alarms(c);
        self.alarm_undo(
            id.into(),
            previous,
            if snooze {
                "已推迟提醒"
            } else {
                "已处理提醒"
            },
            c,
        )
    }
    fn visit_alarm(&mut self, id: &str, w: &mut Window, c: &mut Context<Self>) {
        let Some(r) = self.workspace.reminders.get(id).cloned() else {
            return;
        };
        if self.overlay == ActiveOverlay::Reminders {
            self.close_overlay(c)
        }
        // Viewing a reminder never dismisses it. Only explicit acknowledgement does.
        match r.target {
            Target::Note(note) => {
                if self.is_trash_view() {
                    self.view = "all".into()
                }
                self.open_from_list(note, true, w, c)
            }
            Target::Task(pin) => self.jump_task(&pin, w, c),
        }
    }
    /// Ring once per batch of newly delivered notifications, even after waking from sleep.
    pub(super) fn poll_reminders(&mut self, locked: bool, c: &mut Context<Self>) -> bool {
        if self
            .alarms
            .last
            .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
        {
            return false;
        }
        self.alarms.last = Some(Instant::now());
        if self.workspace.reminders.is_empty() && self.alarms.notified.is_empty() {
            return false;
        }
        let now = now_ms();
        let mut remove = vec![];
        let mut pending = vec![];
        let mut ring = false;
        for (id, r) in &self.workspace.reminders {
            if let Target::Task(pin) = &r.target {
                if self.todos.busy {
                    if self
                        .alarms
                        .notified
                        .get(id)
                        .is_some_and(|(at, _)| *at == r.fire())
                    {
                        pending.push(id.clone());
                    }
                    continue;
                }
                let Some(row) = self.desktop_rows_for(std::slice::from_ref(pin)).pop() else {
                    continue;
                };
                if row.done {
                    // A checkbox is optimistic until the write or a subsequent reload succeeds.
                    if self.task_state_confirmed() {
                        remove.push(id.clone());
                    }
                    continue;
                }
            } else if r.fire() <= now && self.alarm_label(&r.target).is_none() {
                continue;
            }
            if r.fire() > now {
                continue;
            }
            pending.push(id.clone());
            if self
                .alarms
                .notified
                .get(id)
                .is_some_and(|(time, _)| *time == r.fire())
            {
                continue;
            }
            if let Some((_, old)) = self.alarms.notified.remove(id) {
                c.dismiss_system_notification(&old).detach()
            }
            let tag = mynote_core::key_manager::id();
            self.alarms
                .notified
                .insert(id.clone(), (r.fire(), tag.clone()));
            ring = true;
            // OS notification history can outlive the unlocked session.
            if !cfg!(test) {
                c.show_system_notification(gpui::SystemNotification {
                    tag: tag.into(),
                    title: "MyNote · 到期提醒".into(),
                    body: if locked {
                        "解锁应用查看提醒"
                    } else {
                        "有一项提醒待处理，点击查看"
                    }
                    .into(),
                    actions: vec![gpui::SystemNotificationAction {
                        id: "later".into(),
                        label: "10 分钟后提醒".into(),
                    }],
                })
            }
        }
        pending.sort_by_key(|id| self.workspace.reminders[id].fire());
        if !remove.is_empty()
            || pending != self.alarms.pending
            || self.alarms.notified.len() != pending.len()
        {
            for id in remove {
                self.workspace.reminders.remove(&id);
            }
            self.alarms.pending = pending;
            self.alarms.notified.retain(|id, (_, tag)| {
                let keep = self.alarms.pending.contains(id);
                if !keep {
                    c.dismiss_system_notification(tag).detach()
                }
                keep
            });
            self.persist_alarms(c)
        }
        ring
    }
    pub(super) fn alarm_banner(&self, w: &Window, c: &mut Context<Self>) -> Option<AnyElement> {
        if self.overlay != ActiveOverlay::None || app_lock::locked(c) || self.guard.locked {
            return None;
        }
        let id = self.alarms.pending.first()?.clone();
        let r = self.workspace.reminders.get(&id)?;
        if r.fire() > now_ms() {
            return None;
        }
        let name = self.alarm_label(&r.target)?;
        let open = id.clone();
        let later = id.clone();
        Some(
            deferred(
                v_flex()
                    .absolute()
                    .right(px(18.))
                    .bottom(px(36.))
                    .w(px(346.).min(w.viewport_size().width - px(36.)))
                    .occlude()
                    .bg(t::bg2())
                    .border_1()
                    .border_color(t::line2())
                    .shadow_lg()
                    .rounded(px(11.))
                    .p(px(15.))
                    .gap(px(10.))
                    .text_size(px(13.))
                    .text_color(t::fg())
                    .child(
                        div()
                            .text_color(t::amber())
                            .child(format!("到期提醒  ·  {} 项", self.alarms.pending.len())),
                    )
                    .child(div().w_full().min_w(px(0.)).truncate().child(name))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .child(
                                action_btn("go-alarm", "查看", true).on_click(
                                    c.listener(move |a, _, w, c| a.visit_alarm(&open, w, c)),
                                ),
                            )
                            .child(action_btn("later-alarm", "稍后 10 分钟", false).on_click(
                                c.listener(move |a, _, _, c| a.finish_alarm(&later, true, c)),
                            ))
                            .child(action_btn("ack-alarm", "知道了", false).on_click(
                                c.listener(move |a, _, _, c| a.finish_alarm(&id, false, c)),
                            )),
                    )
                    .with_animation("due", motion::menu(), |s, p| s.opacity(p)),
            )
            .with_priority(4)
            .into_any_element(),
        )
    }

    pub(super) fn reminder_modal(&self, w: &Window, c: &mut Context<Self>) -> AnyElement {
        let title = if self.alarms.target.is_some() {
            "设置提醒"
        } else {
            "提醒中心"
        };
        let mut panel = v_flex()
            .w(px(530.).min(w.viewport_size().width - px(32.)))
            .p(px(20.))
            .gap(px(14.))
            .rounded(px(13.))
            .bg(t::bg2())
            .text_color(t::fg())
            .text_size(px(13.))
            .border_1()
            .border_color(t::line2())
            .child(
                super::modals::panel_header()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_size(px(16.))
                            .child(title),
                    )
                    .child(
                        super::modals::panel_close("alarm-close")
                            .map(|button| {
                                #[cfg(all(test, windows))]
                                let button = button.track_scroll(&self.alarms.probes[1]);
                                button
                            })
                            .on_click(c.listener(|a, _, _, c| a.close_overlay(c))),
                    ),
            );
        let hint = |s: &'static str| div().text_size(px(12.)).text_color(t::fg3()).child(s);
        if let Some(target) = self.alarms.target.as_ref() {
            let mut quick = h_flex().gap(px(5.)).flex_wrap();
            for (i, label) in ["10 分钟后", "1 小时后", "今晚 20:00", "明早 9:00", "下周一"]
                .into_iter()
                .enumerate()
            {
                quick = quick.child(action_btn(("alarm-quick", i), label, false).on_click(
                    c.listener(move |a, _, w, c| {
                        let today = local_now().date();
                        let next = match i {
                            0 => Some(now_ms() + 10 * MIN),
                            1 => Some(now_ms() + 60 * MIN),
                            2 => instant(today.at(20, 0, 0, 0)),
                            3 => today
                                .tomorrow()
                                .ok()
                                .and_then(|d| instant(d.at(9, 0, 0, 0))),
                            _ => (1..=7)
                                .filter_map(|days| today.checked_add(Span::new().days(days)).ok())
                                .find(|d| d.weekday() == jiff::civil::Weekday::Monday)
                                .and_then(|d| instant(d.at(9, 0, 0, 0))),
                        };
                        if let Some(at) = next {
                            a.alarms.input.update(c, |i, c| i.set_value(date(at), w, c));
                            a.alarms.lead = 0;
                            a.alarms.error = None;
                            c.notify()
                        }
                    }),
                ));
            }
            let repeat_track = helpers::ChoiceTrack {
                #[cfg(all(test, windows))]
                probe: Some(self.alarms.choices[0].clone()),
                ..Default::default()
            };
            let lead_track = helpers::ChoiceTrack {
                #[cfg(all(test, windows))]
                probe: Some(self.alarms.choices[1].clone()),
                ..Default::default()
            };
            let choice_row =
                |id: &'static str, label: &'static str, track: &helpers::ChoiceTrack| {
                    h_flex()
                        .id(id)
                        .relative()
                        .w_full()
                        .gap(px(6.))
                        .flex_wrap()
                        .items_center()
                        .child(track.clone())
                        .child(hint(label))
                };
            let mut repeat = choice_row("alarm-repeat", "重复  ", &repeat_track);
            let mut lead = choice_row("alarm-lead", "提前  ", &lead_track);
            for (idx, name) in CYCLE.iter().enumerate() {
                repeat = repeat.child(
                    repeat_track
                        .button(name, self.alarms.repeat == idx)
                        .on_click(c.listener(move |a, _, _, c| {
                            a.alarms.repeat = idx;
                            c.notify()
                        })),
                );
                lead = lead.child(
                    lead_track
                        .button(
                            ["到时", "10 分钟", "30 分钟", "1 小时"][idx],
                            self.alarms.lead == LEAD[idx],
                        )
                        .on_click(c.listener(move |a, _, _, c| {
                            a.alarms.lead = LEAD[idx];
                            a.alarms.error = None;
                            c.notify()
                        })),
                );
            }
            panel = panel
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.))
                        .truncate()
                        .text_color(t::amber())
                        .child(
                            self.alarm_label(target)
                                .unwrap_or_else(|| "原文不可用".into()),
                        ),
                )
                .child(quick)
                .child(hint("到期时间 · 本机时区，格式为 YYYY-MM-DD HH:MM"))
                .child(self.smooth_input(&self.alarms.input, FormInput::new(&self.alarms.input)))
                .child(repeat)
                .child(lead)
                .when_some(self.alarms.error, |s, error| {
                    s.child(div().text_color(t::red()).child(error))
                })
                .child(
                    h_flex()
                        .justify_between()
                        .child(
                            action_btn("alarm-list", "全部提醒", false)
                                .on_click(c.listener(|a, _, w, c| a.open_reminders(None, w, c))),
                        )
                        .child(
                            action_btn("alarm-save", "保存提醒", true)
                                .on_click(c.listener(|a, _, _, c| a.save_alarm(c))),
                        ),
                );
        } else {
            let mut list = v_flex().gap(px(6.));
            let mut rows = self.workspace.reminders.iter().collect::<Vec<_>>();
            rows.sort_by_key(|(_, r)| r.fire());
            if rows.is_empty() {
                list = list.child(
                    div()
                        .py(px(24.))
                        .child("暂无提醒。右键笔记或未完成的待办即可设置。"),
                )
            }
            for (idx, (id, r)) in rows.into_iter().enumerate() {
                let name = self.alarm_label(&r.target);
                let target = r.target.clone();
                let id = id.clone();
                let go = id.clone();
                list = list.child(
                    h_flex()
                        .gap(px(5.))
                        .w_full()
                        .min_w(px(0.))
                        .items_center()
                        .rounded(px(7.))
                        .bg(t::bg1())
                        .p(px(10.))
                        .flex_shrink_0()
                        .child(
                            v_flex()
                                .id(("alarm-target", idx))
                                .w(px(0.))
                                .overflow_hidden()
                                .pressable()
                                .flex_1()
                                .min_w(px(0.))
                                .gap(px(4.))
                                .on_click(c.listener(move |a, _, w, c| a.visit_alarm(&go, w, c)))
                                .child(
                                    div()
                                        .truncate()
                                        .child(name.unwrap_or_else(|| "原文已变更或不可用".into())),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(if r.fire() <= now_ms() {
                                            t::amber()
                                        } else {
                                            t::fg3()
                                        })
                                        .child(format!(
                                            "{}  ·  {}",
                                            date(r.fire()),
                                            CYCLE[r.repeat.min(3)]
                                        )),
                                ),
                        )
                        .child(
                            action_btn(("alarm-edit", idx), "编辑", false).on_click(c.listener(
                                move |a, _, w, c| a.open_reminders(Some(target.clone()), w, c),
                            )),
                        )
                        .child(
                            action_btn(("alarm-delete", idx), "取消提醒", false).on_click(
                                c.listener(move |a, _, _, c| {
                                    let previous = a.workspace.reminders.remove(&id);
                                    a.persist_alarms(c);
                                    a.alarm_undo(id.clone(), previous, "已取消提醒", c)
                                }),
                            ),
                        ),
                );
            }
            panel = panel.child(
                div()
                    .id("alarm-list-scroll")
                    .max_h((w.viewport_size().height - px(240.)).clamp(px(86.), px(360.)))
                    .overflow_y_scrollbar()
                    .child(list),
            );
            if let Some(n) = self.active_note.as_ref()
                && !self.is_trash_view()
            {
                let id = n.id.clone();
                panel = panel.child(
                    action_btn("alarm-current", "为当前笔记设置提醒", true).on_click(c.listener(
                        move |a, _, w, c| a.open_reminders(Some(Target::Note(id.clone())), w, c),
                    )),
                )
            }
        }
        panel
            .child(hint(
                "当前空间打开时提醒，最小化到托盘仍有效。退出后下次打开补提醒。",
            ))
            .into_any_element()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alarm_follows_inserted_lines_without_guessing_on_duplicate_text() {
        let task = |line| TaskLine {
            line,
            checked: false,
            text: "确认订单".into(),
            offset: 0,
        };
        let pin = Pin::line("n", &task(3));
        assert_eq!(
            moved_task(&pin, &[task(3)], &[task(5)]),
            Some(Pin::line("n", &task(5)))
        );
        assert!(moved_task(&pin, &[task(3)], &[task(4), task(5)]).is_none());
        assert!(moved_task(&pin, &[task(2), task(3)], &[task(5)]).is_none());
        assert!(moved_task(&pin, &[task(3)], &[]).is_none());
    }

    #[test]
    fn alarm_follows_text_growth_but_not_a_replaced_or_removed_task() {
        let task = |text: &str| TaskLine {
            line: 5,
            offset: 44,
            checked: false,
            text: text.into(),
        };
        let old = task("整理配置");
        let pin = Pin::line("n", &old);
        let long = task(&format!("整理配置{}", "示例123456".repeat(60)));
        assert_eq!(
            moved_task(
                &pin,
                std::slice::from_ref(&old),
                std::slice::from_ref(&long)
            ),
            Some(Pin::line("n", &long))
        );
        assert_eq!(
            moved_task(
                &Pin::line("n", &long),
                std::slice::from_ref(&long),
                std::slice::from_ref(&old)
            ),
            Some(pin.clone())
        );
        assert!(moved_task(&pin, std::slice::from_ref(&old), &[task("别的事项")]).is_none());
        assert!(moved_task(&pin, &[old], &[]).is_none());
    }
    #[test]
    fn countdown_rounds_up_and_distinguishes_overdue() {
        assert_eq!(remaining(1, 1), "已到提醒时间");
        assert_eq!(remaining(2, 1), "还剩 1 秒");
        assert_eq!(remaining(61_000, 0), "还剩 1 分 1 秒");
        assert_eq!(remaining(61 * MIN, 0), "还剩 1 小时 1 分钟");
        assert_eq!(remaining(1501 * MIN, 0), "还剩 1 天 1 小时 1 分钟");
    }
    #[test]
    fn reminders_skip_missed_days_and_keep_schedule() {
        let t = instant("2026-02-01 09:00:00".parse().unwrap()).unwrap();
        let mut r = Reminder {
            target: Target::Note("x".into()),
            due: t,
            lead: 10,
            repeat: 1,
            snooze: Some(t + 12 * MIN),
        };
        assert_eq!(r.fire(), t + 12 * MIN);
        r.advance(t + 3 * 24 * 60 * MIN).unwrap();
        assert_eq!(date(r.fire()), "2026-02-05 08:50");
        assert_eq!(r.snooze, None);
        r.repeat = 0;
        assert!(r.advance(t).is_none());
    }
}
