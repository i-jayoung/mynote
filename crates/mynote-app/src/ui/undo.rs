//! One short-lived inverse for the latest successful user operation.
//! Never serialized, synced, or shared between workspace sessions.
use super::*;
use std::{path::PathBuf, time::Instant};

const WINDOW_MS: u64 = 5_000;
type Inverse = Box<dyn FnOnce(&mut MyNoteApp, &mut Window, &mut Context<MyNoteApp>)>;

pub(super) struct Pending {
    root: PathBuf,
    session: Arc<()>,
    started: Instant,
    pub message: String,
    pub label: &'static str,
    pub shortcut_change: bool,
    pub task_change: bool,
    pub removal: bool,
    run: Inverse,
}

impl Pending {
    fn remaining(&self, app: &MyNoteApp) -> Duration {
        if self.root != app.config.vault_path
            || !Arc::ptr_eq(&self.session, &app.session)
            || app.guard.locked
        {
            return Duration::ZERO;
        }
        Duration::from_millis(WINDOW_MS).saturating_sub(self.started.elapsed())
    }
}

impl MyNoteApp {
    pub(super) fn offer_undo(
        &mut self,
        message: impl Into<String>,
        label: &'static str,
        c: &mut Context<Self>,
        run: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.guard.locked || app_lock::locked(c) {
            return;
        }
        let message = if self.undo.as_ref().is_some_and(|entry| entry.removal) {
            format!("已取消上次删除 · {}", message.into())
        } else {
            message.into()
        };
        self.undo = Some(Pending {
            root: self.config.vault_path.clone(),
            session: self.session.clone(),
            message: message.clone(),
            started: Instant::now(),
            label,
            run: Box::new(run),
            shortcut_change: false,
            task_change: false,
            removal: false,
        });
        self.timed_toast(message, false, WINDOW_MS, c);
    }

    pub(super) fn undo_remaining(&self) -> Duration {
        self.undo
            .as_ref()
            .map_or(Duration::ZERO, |entry| entry.remaining(self))
    }

    pub(super) fn undo_label(&self) -> Option<&'static str> {
        self.undo
            .as_ref()
            .filter(|entry| !self.toast_exiting && !entry.remaining(self).is_zero())
            .map(|entry| entry.label)
    }

    pub(super) fn undo_last(&mut self, w: &mut Window, c: &mut Context<Self>) {
        if self.undo.as_ref().is_some_and(|entry| entry.removal) {
            self.undo = None;
            self.toast_task = None;
            self.show_toast("已取消删除", false, c);
            return;
        }
        if self.undo_label().is_none() || app_lock::locked(c) {
            return;
        }
        if self.batch_busy || self.todos.busy {
            self.show_toast("正在保存，请稍后再试", false, c);
            return;
        }
        self.flush_save_sync(c);
        if self.saving || self.save_inflight.is_some() || !self.flush_desktop_cards(c) {
            return;
        }
        if let Some(entry) = self.undo.take() {
            self.toast_task = None;
            self.toast = None;
            (entry.run)(self, w, c);
            c.notify();
        }
    }

    pub(super) fn defer_removal(
        &mut self,
        target: DeleteTarget,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        let (folder, message, label) = match &target {
            DeleteTarget::Folder(path) => (
                Some(path.as_str()),
                format!("5 秒后删除文件夹「{path}」"),
                "取消删除",
            ),
            DeleteTarget::EmptyTrash(_) => (None, "5 秒后清空回收站".into(), "取消清空"),
            DeleteTarget::PurgeNote { title, .. } => {
                (None, format!("5 秒后彻底删除「{title}」"), "取消删除")
            }
            _ => return,
        };
        self.flush_save_sync(c);
        if self.saving
            || self.save_inflight.is_some()
            || self.todos.busy
            || self.batch_busy
            || !self.flush_desktop_cards(c)
        {
            self.show_toast("仍有修改正在保存，已取消删除", false, c);
            return;
        }
        let snapshot = self.backend.vault.read().unwrap().prepare_removal(folder);
        let Ok(snapshot) = snapshot else {
            self.show_toast("无法确认目录内容，已取消删除", false, c);
            return;
        };
        self.offer_undo(message, label, c, |_, _, _| {});
        let Some(entry) = self.undo.as_mut() else {
            return;
        };
        entry.removal = true;
        let seq = self.toast_seq;
        let page = self.view.clone();
        // Replacing or dismissing the toast drops this task, never committing
        // a deletion for which the cancellation control is no longer visible.
        self.toast_task = Some(c.spawn_in(w, async move |weak, c| {
            c.background_executor()
                .timer(Duration::from_millis(WINDOW_MS))
                .await;
            let _ = Self::update_owner(&weak, c, |a, w, c| {
                if a.toast_seq != seq
                    || !a.undo.as_ref().is_some_and(|p| {
                        p.removal
                            && Arc::ptr_eq(&p.session, &a.session)
                            && p.root == a.config.vault_path
                    })
                {
                    return;
                }
                a.undo = None;
                a.toast = None;
                if app_lock::locked(c) || a.guard.locked {
                    return;
                }
                if a.view != page
                    || a.overlay != ActiveOverlay::None
                    || a.saving
                    || a.save_inflight.is_some()
                    || a.todos.busy
                    || a.batch_busy
                    || a.dirty_body
                {
                    a.show_toast("当前状态已变化，已取消删除", false, c);
                    return;
                }
                match target {
                    DeleteTarget::PurgeNote { id, .. } => a.purge_trash_note(&id, &snapshot, w, c),
                    DeleteTarget::EmptyTrash(_) => a.empty_trash(&snapshot, w, c),
                    DeleteTarget::Folder(path) => a.delete_folder(&path, &snapshot, w, c),
                    _ => {}
                }
                c.notify();
            });
        }));
    }

    pub(super) fn forget_recent(
        &mut self,
        forget: impl Fn(&str) -> bool,
        message: &str,
        c: &mut Context<Self>,
    ) {
        let recent = self
            .workspace
            .recent
            .iter()
            .filter(|v| forget(&v.id))
            .cloned()
            .collect::<Vec<_>>();
        let counts = self
            .workspace
            .open_counts
            .iter()
            .filter(|(id, _)| forget(id))
            .map(|(k, v)| (k.clone(), *v))
            .collect::<Vec<_>>();
        if recent.is_empty() && counts.is_empty() {
            return;
        }
        self.workspace.forget_visits(forget);
        self.checkpoint_workspace(true, c);
        self.offer_undo(message, "撤销移除", c, move |a, _, c| {
            let ws = &mut a.workspace;
            let valid: HashSet<_> = a.notes.iter().map(|n| n.id.as_str()).collect();
            for visit in recent {
                if valid.contains(visit.id.as_str()) && !ws.recent.iter().any(|v| v.id == visit.id)
                {
                    ws.recent.push(visit);
                }
            }
            ws.recent.sort_by_key(|v| std::cmp::Reverse(v.time));
            ws.recent.truncate(100);
            for (id, count) in counts {
                if valid.contains(id.as_str()) {
                    let value = ws.open_counts.entry(id).or_default();
                    *value = value.saturating_add(count);
                }
            }
            a.finder.invalidate();
            a.checkpoint_workspace(true, c);
            a.show_toast("已恢复访问记录", false, c);
        });
    }
    pub(super) fn undo_changed(&mut self, c: &mut Context<Self>) {
        self.show_toast("内容已更改，已保留最新状态", false, c);
    }
}
