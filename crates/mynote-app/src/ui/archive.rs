//! Archive state lives in each note. Animation and undo are local to this window.
use super::*;
use std::{path::PathBuf, time::Instant};

const EXIT_MS: u64 = 185;
const UNDO_MS: u64 = 5_000;
pub(super) struct ArchiveDrag(pub Vec<String>);

#[derive(Clone)]
struct Change {
    id: String,
    from: Option<i64>,
    to: Option<i64>,
}

#[derive(Default)]
pub(super) struct Transition {
    leaving: HashSet<String>,
    entering: HashSet<String>,
    started: Option<Instant>,
    undo: Option<(PathBuf, Vec<Change>, Instant)>,
}
impl Transition {
    pub(super) fn in_motion(&self) -> bool {
        self.started.is_some()
    }
    pub(super) fn entering(&self, id: &str) -> bool {
        self.entering.contains(id)
    }
    pub(super) fn progress(&self, id: &str) -> Option<f32> {
        let start = self.started?;
        self.leaving.contains(id).then(|| {
            ease_out_cubic((start.elapsed().as_secs_f32() * 1000. / EXIT_MS as f32).min(1.))
        })
    }
    pub(super) fn can_undo(&self, config: &AppConfig) -> bool {
        !self.undo_remaining(config).is_zero()
    }
    pub(super) fn undo_remaining(&self, config: &AppConfig) -> Duration {
        self.undo
            .as_ref()
            .filter(|(root, _, _)| root == &config.vault_path)
            .map(|(_, _, started)| Duration::from_millis(UNDO_MS).saturating_sub(started.elapsed()))
            .unwrap_or_default()
    }
    pub(super) fn clear_undo(&mut self) {
        self.undo = None;
        self.entering.clear();
    }
}

impl MyNoteApp {
    pub(super) fn archive_notes(
        &mut self,
        ids: Vec<String>,
        archive: bool,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        self.context_menu = None;
        self.cascade.cancel_hover();
        let ids: HashSet<_> = ids.into_iter().collect();
        let at = archive.then(mynote_core::clock::now_ms);
        let changes = self
            .notes
            .iter()
            .filter(|n| ids.contains(&n.id) && n.archived_at.is_none() == archive)
            .map(|n| Change {
                id: n.id.clone(),
                from: n.archived_at,
                to: at,
            })
            .collect();
        self.apply_archive(changes, false, w, c);
    }
    pub(super) fn undo_archive(&mut self, w: &mut Window, c: &mut Context<Self>) {
        if self.archive.can_undo(&self.config)
            && !self.batch_busy
            && !self.toast_exiting
            && let Some((_, changes, _)) = self.archive.undo.as_ref()
        {
            self.apply_archive(changes.clone(), true, w, c);
        }
    }
    fn apply_archive(
        &mut self,
        changes: Vec<Change>,
        undo: bool,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        if self.guard.locked || self.batch_busy || changes.is_empty() || app_lock::locked(c) {
            c.notify();
            return;
        }
        self.flush_save_sync(c);
        if self.saving || !self.flush_desktop_cards(c) {
            return;
        }
        let count = changes.len();
        let archiving = changes[0].to.is_some();
        let page = self.view.clone();
        let root = self.config.vault_path.clone();
        let backend = self.backend.clone();
        let owner = backend.clone();
        let path = root.clone();
        self.batch_busy = true;
        self.archive.clear_undo();
        self.batch = Default::default();
        let motion =
            !c.reduce_motion() && archiving != (page == "archive") && !self.is_trash_view();
        let start = Instant::now();
        if motion {
            self.archive.started = Some(start);
            self.archive.leaving = changes.iter().map(|change| change.id.clone()).collect();
        }
        backend.mark_internal_write();
        c.notify();
        c.spawn_in(w, async move |weak, c| {
            let saved = c
                .background_executor()
                .spawn(async move {
                    let mut saved = Vec::new();
                    let Ok(vault) = backend.vault.read() else {
                        return saved;
                    };
                    if vault.locked() || vault.root() != path {
                        return saved;
                    }
                    for change in changes {
                        if vault
                            .set_archived_at(&change.id, change.from, change.to)
                            .is_ok()
                        {
                            saved.push(change);
                        }
                    }
                    saved
                })
                .await;
            if motion {
                c.background_executor()
                    .timer(Duration::from_millis(EXIT_MS).saturating_sub(start.elapsed()))
                    .await;
            }
            let _ = Self::update_owner(&weak, c, |a, w, c| {
                a.batch_busy = false;
                a.archive = Default::default();
                if !Arc::ptr_eq(&owner, &a.backend) || a.config.vault_path != root || a.guard.locked
                {
                    return;
                }
                if saved.is_empty() {
                    a.show_toast("归档状态已变化或保存失败，正在刷新", false, c);
                    a.refresh_vault_async(false, w, c);
                    return;
                }
                // Only patch the archive field, never replace a live editor draft.
                let by_id: HashMap<_, _> = saved.iter().map(|s| (s.id.as_str(), s.to)).collect();
                for n in &mut a.notes {
                    if let Some(at) = by_id.get(n.id.as_str()) {
                        n.archived_at = *at;
                    }
                }
                for n in [&mut a.active_note, &mut a.active_note_base]
                    .into_iter()
                    .flatten()
                {
                    if let Some(at) = by_id.get(n.id.as_str()) {
                        n.archived_at = *at;
                    }
                }
                for change in &saved {
                    a.search.set_archived(&change.id, change.to);
                    if a.catalog_job.is_some() || a.refresh_job.is_some() {
                        a.catalog_edits.insert(change.id.clone());
                    }
                    a.track_change("笔记", Some(&change.id));
                }
                a.finder.invalidate();
                a.guard.local_change(&a.config, true);
                a.refresh_vault_async(false, w, c);
                let action = if undo {
                    "已撤销"
                } else if archiving {
                    "已归档"
                } else {
                    "已取消归档"
                };
                let mut msg = format!("{action} {} 篇笔记", saved.len());
                if saved.len() < count {
                    msg.push_str(&format!("，{} 篇未更改", count - saved.len()));
                }
                a.timed_toast(msg, false, if undo { 2700 } else { UNDO_MS }, c);
                if !c.reduce_motion() && page == a.view && archiving == (page == "archive") {
                    a.archive.entering = saved.iter().map(|s| s.id.clone()).collect();
                }
                if !undo {
                    let inverse = saved
                        .into_iter()
                        .map(|s| Change {
                            id: s.id,
                            from: s.to,
                            to: s.from,
                        })
                        .collect();
                    a.archive.undo = Some((root, inverse, Instant::now()));
                }
                c.notify();
            });
        })
        .detach();
    }
}
