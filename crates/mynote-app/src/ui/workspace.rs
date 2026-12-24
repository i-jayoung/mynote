use super::state::EditorMode;
use mynote_core::Vault;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

// A tab keeps its visual identity when a preview is reused or reordered.
// Session-local keys also distinguish multiple empty home tabs.
#[derive(Clone, PartialEq)]
pub(super) struct TabKey(pub usize);

impl Default for TabKey {
    fn default() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub(super) struct Tab {
    #[serde(skip)]
    pub key: TabKey,
    pub id: Option<String>,
    pub pinned: bool,
    pub temporary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Side>,
    back: Vec<String>,
    forward: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(super) struct Side {
    pub first: bool,
    pub preview: bool,
    pub ratio: f32,
}

impl Default for Side {
    fn default() -> Self {
        Self {
            first: false,
            preview: false,
            ratio: 0.5,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Position {
    pub mode: EditorMode,
    pub selection: std::ops::Range<usize>,
    pub scroll: f32,
    pub preview: f32,
    pub outline: [bool; 2],
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Visit {
    pub id: String,
    pub time: i64,
}

impl Visit {
    pub fn group(&self) -> &'static str {
        let Some(time) = mynote_core::clock::local_at(self.time) else {
            return "更早";
        };
        match (mynote_core::clock::local_now().date() - time.date()).get_days() {
            ..=0 => "今天",
            1 => "昨天",
            2..=6 => "最近 7 天",
            _ => "更早",
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Workspace {
    pub searches: Vec<String>,
    pub smart_searches: Vec<String>,
    pub reminders: std::collections::BTreeMap<String, super::reminders::Reminder>,
    pub capture_destination: super::capture::Destination,
    pub list_sorts: HashMap<String, super::list_sort::ListSort>,
    pub todo: super::todos::Position,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub closed: Vec<Tab>,
    pub recent: Vec<Visit>,
    // Per-workspace statistics, independent of the 100-entry recent list.
    pub open_counts: HashMap<String, u64>,
    pub paused: bool,
    pub typewriter: bool,
    pub positions: HashMap<String, Position>,
    pub collapsed: HashSet<String>,
    pub widths: Option<[f32; 2]>,
}

fn push(stack: &mut Vec<String>, id: String) {
    stack.push(id);
    if stack.len() > 100 {
        stack.remove(0);
    }
}

impl Workspace {
    pub fn side(&self) -> Option<(&str, Side)> {
        self.tabs
            .iter()
            .find_map(|tab| Some((tab.id.as_deref()?, tab.side?)))
    }

    pub fn clear_side(&mut self) {
        for t in &mut self.tabs {
            t.side = None;
        }
    }

    // Both notes remain normal tabs. Opening another preview must not replace
    // either member of the pair, or disturb pinned tab order.
    pub fn pair(&mut self, id: &str, layout: Side) {
        if self.id().is_none_or(|current| current == id) {
            return;
        }
        let main = self.active;
        self.promote();
        self.clear_side();
        self.open(id, true);
        self.tabs[self.active].side = Some(layout);
        self.active = main;
    }

    /// Preserve actions made while the previous session was being read.
    pub fn merge_startup(&mut self, mut live: Self) {
        if !live.tabs.is_empty() {
            let open: HashSet<_> = live.tabs.iter().filter_map(|t| t.id.as_deref()).collect();
            self.tabs
                .retain(|t| !t.id.as_deref().is_some_and(|id| open.contains(id)));
            if live.tabs.iter().any(|tab| tab.temporary) {
                for tab in &mut self.tabs {
                    tab.temporary = false;
                }
            }
            self.active = self.tabs.len() + live.active.min(live.tabs.len() - 1);
            self.tabs.append(&mut live.tabs);
        }
        if !self.paused {
            for (id, count) in live.open_counts {
                let saved = self.open_counts.entry(id).or_default();
                *saved = saved.saturating_add(count);
            }
            for visit in live.recent.into_iter().rev() {
                self.remember_visit(&visit.id, visit.time);
            }
        }
        self.positions.extend(live.positions);
        self.list_sorts.extend(live.list_sorts);
        self.reminders.extend(live.reminders);
        for (saved, incoming) in [
            (&mut self.searches, live.searches),
            (&mut self.smart_searches, live.smart_searches),
        ] {
            for q in incoming.into_iter().rev() {
                saved.retain(|item| item != &q);
                saved.insert(0, q);
            }
            saved.truncate(12);
        }
        // Older sessions could contain many empty tabs. Keep the selected
        // home tab (or the first one) without moving the selected note.
        let mut kept_home = false;
        let mut index = 0;
        let active = self.active;
        let home_active = self.tabs.get(active).is_some_and(|t| t.id.is_none());
        self.tabs.retain(|tab| {
            let keep = tab.id.is_some()
                || if home_active {
                    index == active
                } else {
                    !kept_home
                };
            kept_home |= tab.id.is_none();
            if !keep && index < active {
                self.active -= 1;
            }
            index += 1;
            keep
        });
    }

    pub fn id(&self) -> Option<&str> {
        self.tabs.get(self.active)?.id.as_deref()
    }

    pub fn record(&mut self, id: &str, time: i64) {
        if self.paused {
            return;
        }
        let count = self.open_counts.entry(id.to_owned()).or_default();
        *count = count.saturating_add(1);
        self.remember_visit(id, time);
    }

    pub fn forget_visits(&mut self, forget: impl Fn(&str) -> bool) {
        self.recent.retain(|v| !forget(&v.id));
        self.open_counts.retain(|id, _| !forget(id));
    }

    fn remember_visit(&mut self, id: &str, time: i64) {
        self.recent.retain(|visit| visit.id != id);
        self.recent.insert(
            0,
            Visit {
                id: id.to_owned(),
                time,
            },
        );
        self.recent.truncate(100);
    }

    pub fn retain(&mut self, ids: &HashSet<&str>) {
        self.retain_notes(|id| ids.contains(id));
    }

    pub fn retain_notes(&mut self, keep: impl Fn(&str) -> bool) {
        let valid = |tab: &Tab| tab.id.as_deref().is_none_or(&keep);
        let before = self
            .tabs
            .iter()
            .take(self.active)
            .filter(|tab| valid(tab))
            .count();
        self.tabs.retain(valid);
        self.closed.retain(valid);
        for tab in self.tabs.iter_mut().chain(&mut self.closed) {
            tab.back.retain(|id| keep(id));
            tab.forward.retain(|id| keep(id));
        }
        self.active = before.min(self.tabs.len().saturating_sub(1));
        self.forget_visits(|id| !keep(id));
        self.positions.retain(|id, _| keep(id));
    }

    pub fn home(&mut self) {
        if let Some(i) = self.tabs.iter().position(|tab| tab.id.is_none()) {
            self.active = i;
            return;
        }
        self.append_tab();
    }

    fn append_tab(&mut self) {
        self.active = self.tabs.len();
        self.tabs.push(Tab::default());
    }

    pub fn open(&mut self, id: &str, keep: bool) {
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.id.as_deref() == Some(id))
        {
            self.active = index;
            if keep {
                self.promote();
            }
            return;
        }
        let previous = self.id().map(str::to_owned);
        let preview = self.tabs.iter().position(|tab| tab.temporary);
        let replace_home = self
            .tabs
            .get(self.active)
            .is_some_and(|tab| tab.id.is_none());
        let replace = if !keep && preview.is_some() {
            preview
        } else if replace_home {
            Some(self.active)
        } else {
            None
        };
        if replace.is_none() {
            self.append_tab();
        }
        self.active = replace.unwrap_or(self.active);
        let temporary = !keep;
        let tab = &mut self.tabs[self.active];
        if let Some(old) = tab.id.take().or(previous) {
            push(&mut tab.back, old);
        }
        tab.forward.clear();
        tab.id = Some(id.to_owned());
        tab.temporary = temporary;
    }

    /// An explicit link or search jump has a source even when the destination
    /// is already open or a preview in another tab is being reused.
    pub fn jump(&mut self, id: &str, keep: bool) {
        let origin = self.id().filter(|old| *old != id).map(String::from);
        if origin.is_some() {
            self.tabs[self.active].forward.clear();
        }
        self.open(id, keep);
        if let Some(origin) = origin {
            let destination = &mut self.tabs[self.active];
            if destination.back.last() != Some(&origin) {
                push(&mut destination.back, origin);
            }
            destination.forward.clear();
        }
    }

    pub fn promote(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.temporary = false;
        }
    }

    pub fn can_navigate(&self, back: bool) -> bool {
        self.tabs.get(self.active).is_some_and(|tab| {
            if back {
                !tab.back.is_empty()
            } else {
                !tab.forward.is_empty()
            }
        })
    }

    pub fn navigate(&mut self, back: bool, valid: impl Fn(&str) -> bool) -> bool {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return false;
        };
        let from = if back {
            &mut tab.back
        } else {
            &mut tab.forward
        };
        while let Some(id) = from.pop() {
            if !valid(&id) || Some(&id) == tab.id.as_ref() {
                continue;
            }
            let previous = tab.id.clone();
            let pinned = tab.pinned;
            if let Some(index) = self
                .tabs
                .iter()
                .position(|other| other.id.as_ref() == Some(&id))
            {
                self.active = index;
                let other = &mut self.tabs[index];
                if let Some(previous) = previous {
                    push(
                        if back {
                            &mut other.forward
                        } else {
                            &mut other.back
                        },
                        previous,
                    );
                }
            } else {
                if pinned {
                    let remaining = if back {
                        std::mem::take(&mut self.tabs[self.active].back)
                    } else {
                        std::mem::take(&mut self.tabs[self.active].forward)
                    };
                    self.append_tab();
                    let target = &mut self.tabs[self.active];
                    if back {
                        target.back = remaining;
                    } else {
                        target.forward = remaining;
                    }
                }
                let tab = &mut self.tabs[self.active];
                if let Some(previous) = previous {
                    push(
                        if back {
                            &mut tab.forward
                        } else {
                            &mut tab.back
                        },
                        previous,
                    );
                }
                tab.id = Some(id);
            }
            return true;
        }
        false
    }

    pub fn close(&mut self, index: usize) {
        if self.tabs.get(index).is_none_or(|tab| tab.pinned) {
            return;
        }
        let mut tab = self.tabs.remove(index);
        tab.side = None;
        if tab.id.is_some() {
            self.closed.push(tab);
            if self.closed.len() > 20 {
                self.closed.remove(0);
            }
        }
        if index < self.active || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
    }

    pub fn reopen(&mut self) {
        if let Some(mut tab) = self.closed.pop() {
            if let Some(index) = self.tabs.iter().position(|other| other.id == tab.id) {
                self.active = index;
                self.promote();
            } else {
                tab.temporary = false;
                self.active = self.tabs.len();
                self.tabs.push(tab);
            }
        }
    }

    pub fn pin(&mut self, index: usize) {
        if self.tabs.get(index).is_none_or(|tab| tab.id.is_none()) {
            return;
        }
        let target = self.tabs.iter().filter(|tab| tab.pinned).count();
        let tab = &mut self.tabs[index];
        tab.temporary = false;
        tab.pinned = !tab.pinned;
        let to = if tab.pinned { target } else { target - 1 };
        self.reorder(index, to);
    }

    pub fn move_to(&mut self, from: usize, to: usize) {
        if from == to
            || from >= self.tabs.len()
            || to >= self.tabs.len()
            || self.tabs[from].pinned != self.tabs[to].pinned
        {
            return;
        }
        self.reorder(from, to);
    }

    fn reorder(&mut self, from: usize, to: usize) {
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        if from == self.active {
            self.active = to;
        } else if from < self.active && self.active <= to {
            self.active -= 1;
        } else if to <= self.active && self.active < from {
            self.active += 1;
        }
    }

    pub fn path(vault: &Vault) -> anyhow::Result<PathBuf> {
        Ok(vault.data_dir()?.join(if vault.secure() {
            "workspace.enc"
        } else {
            "workspace.json"
        }))
    }

    pub fn load(vault: &Vault) -> anyhow::Result<Option<Self>> {
        let path = Self::path(vault)?;
        if !path.try_exists()? {
            return Ok(None);
        }
        let data = std::fs::read(path)?;
        let workspace = if vault.secure() {
            vault.with_keys(|keys| {
                let plain = keys.open("desktop-workspace", &keys.header.id, &data)?;
                Ok(serde_json::from_slice(&plain)?)
            })?
        } else {
            serde_json::from_slice(&data)?
        };
        Ok(Some(workspace))
    }

    #[cfg(test)]
    pub fn save(&self, vault: &Vault) -> anyhow::Result<()> {
        let data = zeroize::Zeroizing::new(serde_json::to_vec(self)?);
        Self::save_bytes(vault, &data)
    }

    pub fn save_bytes(vault: &Vault, data: &[u8]) -> anyhow::Result<()> {
        let path = Self::path(vault)?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        if vault.secure() {
            let blob =
                vault.with_keys(|keys| keys.seal("desktop-workspace", &keys.header.id, data))?;
            mynote_core::secure_vault::atomic(&path, &blob)
        } else {
            mynote_core::secure_vault::atomic(&path, data)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_reuses_empty_tab_and_preserves_existing_notes() {
        let mut ws = Workspace::default();
        ws.open("a", true);
        ws.home();
        let key = ws.tabs[1].key.0;
        ws.active = 0;
        ws.open("b", true);
        ws.home();
        ws.home();
        assert_eq!(ws.tabs.len(), 3);
        assert_eq!(ws.tabs[ws.active].key.0, key);
        assert_eq!(ws.tabs[2].id.as_deref(), Some("b"));
        ws.append_tab();
        ws.merge_startup(Workspace::default());
        assert_eq!(ws.tabs.len(), 3);
        assert_eq!(ws.active, 2);
        assert_eq!(ws.id(), None);
    }

    #[test]
    fn startup_preserves_old_tabs_and_selection_before_catalog_completion() {
        let mut saved = Workspace::default();
        saved.open("unloaded", true);
        saved.record("unloaded", 1);
        let mut live = Workspace::default();
        live.open("created", true);
        live.home();
        saved.merge_startup(live);
        assert_eq!(saved.tabs.len(), 3);
        assert_eq!(saved.active, 2);
        saved.retain_notes(|id| id != "created");
        assert_eq!(saved.tabs[0].id.as_deref(), Some("unloaded"));
        assert_eq!(saved.recent[0].id, "unloaded");
        assert_eq!(saved.active, 1);
    }

    #[test]
    fn preview_promotes_without_duplicate_or_replacing_kept_tabs() {
        let mut workspace = Workspace::default();
        for index in 0..100 {
            workspace.open(&index.to_string(), false);
        }
        assert_eq!(workspace.tabs.len(), 1);
        workspace.promote();
        workspace.open("second", false);
        workspace.open("99", true);
        workspace.open("third", false);
        assert_eq!(workspace.tabs.len(), 2);
        assert_eq!(workspace.tabs[0].id.as_deref(), Some("99"));
        assert_eq!(workspace.id(), Some("third"));
        workspace.home();
        workspace.open("fourth", false);
        assert_eq!(workspace.tabs.iter().filter(|tab| tab.temporary).count(), 1);
    }

    #[test]
    fn recency_is_local_deduplicated_bounded_and_optional() {
        let mut workspace = Workspace::default();
        for index in 0..101 {
            workspace.record(&index.to_string(), index);
        }
        assert_eq!(workspace.recent.len(), 100);
        assert_eq!(workspace.recent.last().unwrap().id, "1");
        workspace.record("5", 104);
        workspace.paused = true;
        workspace.record("6", 105);
        assert_eq!(workspace.recent[0].id, "5");
        workspace.open("6", true);
        assert_eq!(workspace.open_counts["5"], 2);
        assert_eq!(workspace.open_counts["6"], 1);
        assert_eq!(workspace.open_counts["0"], 1);
        workspace.forget_visits(|_| true);
        assert!(workspace.recent.is_empty() && workspace.open_counts.is_empty());
        assert_eq!(workspace.id(), Some("6"));
    }

    #[test]
    fn startup_combines_counts_without_recounting_recent_rows() {
        let mut saved: Workspace = serde_json::from_str("{}").unwrap();
        saved.record("a", 1);
        let mut live = Workspace::default();
        live.record("a", 2);
        live.record("a", 3);
        live.record("b", 4);
        saved.merge_startup(live);
        assert_eq!(saved.open_counts["a"], 3);
        assert_eq!(saved.recent.len(), 2);
        saved.forget_visits(|id| id == "b");
        assert!(!saved.open_counts.contains_key("b"));
        saved.retain_notes(|_| false);
        assert!(saved.open_counts.is_empty());
    }

    #[test]
    fn navigation_skips_missing_and_clears_future() {
        let mut workspace = Workspace::default();
        for id in ["a", "b", "c"] {
            workspace.open(id, false);
        }
        assert!(workspace.navigate(true, |id| id != "b"));
        assert_eq!(workspace.id(), Some("a"));
        assert!(workspace.navigate(false, |_| true));
        assert_eq!(workspace.id(), Some("c"));
        workspace.navigate(true, |_| true);
        workspace.open("d", false);
        assert!(!workspace.can_navigate(false));
    }

    #[test]
    fn jumping_to_an_existing_tab_returns_to_the_actual_source() {
        let mut ws = Workspace::default();
        ws.open("target", true);
        ws.open("source", true);
        ws.jump("target", false);
        assert_eq!(ws.tabs.len(), 2);
        assert!(ws.navigate(true, |_| true));
        assert_eq!(ws.id(), Some("source"));
        assert!(ws.can_navigate(false));
        ws.jump("new", false);
        assert!(!ws.can_navigate(false));
        assert!(ws.navigate(true, |_| true));
        assert_eq!(ws.id(), Some("source"));
        assert!(ws.navigate(false, |_| true));
        assert_eq!(ws.id(), Some("new"));
    }

    #[test]
    fn pinned_navigation_preserves_identity_and_forward_path() {
        let mut workspace = Workspace::default();
        for id in ["a", "b", "c"] {
            workspace.open(id, false);
        }
        workspace.pin(0);
        assert!(workspace.navigate(true, |_| true));
        assert_eq!(workspace.id(), Some("b"));
        assert!(workspace.navigate(true, |_| true));
        assert_eq!(workspace.id(), Some("a"));
        assert_eq!(workspace.tabs[0].id.as_deref(), Some("c"));
        assert!(workspace.tabs[0].pinned);
        assert!(workspace.navigate(false, |_| true));
        assert!(workspace.navigate(false, |_| true));
        assert_eq!(workspace.active, 0);
    }

    #[test]
    fn workspace_is_isolated_and_secure_state_is_unreadable_when_locked() -> anyhow::Result<()> {
        use mynote_core::{
            key_manager::{KeyManager, VaultMode},
            secure_vault::Tree,
        };
        let dir = tempfile::tempdir()?;
        let (key, _) = KeyManager::create(VaultMode::Secure, "vault-password")?;
        let vault = Vault::create_secure(&dir.path().join("secure"), key, &Tree::new())?;
        let mut space = Workspace::default();
        space.open("private-note-id", true);
        space.record("private-note-id", 100);
        space.positions.insert(
            "private-note-id".into(),
            Position {
                mode: EditorMode::Split,
                selection: 6..9,
                scroll: -53.,
                preview: -70.,
                outline: [true, false],
            },
        );
        space.save(&vault)?;
        let bytes = std::fs::read(Workspace::path(&vault)?)?;
        assert!(!String::from_utf8_lossy(&bytes).contains("private-note-id"));
        vault.lock();
        assert!(Workspace::load(&vault).is_err());
        vault.unlock("vault-password")?;
        let restored = Workspace::load(&vault)?.unwrap();
        assert_eq!(restored.id(), Some("private-note-id"));
        assert_eq!(restored.positions["private-note-id"].selection, 6..9);
        assert_eq!(restored.positions["private-note-id"].scroll, -53.);
        let other = Vault::open(dir.path().join("other"))?;
        assert!(Workspace::load(&other)?.is_none());
        Ok(())
    }

    #[test]
    fn pins_close_and_restore_keep_selection() {
        let mut workspace = Workspace::default();
        for index in 0..50 {
            workspace.open(&index.to_string(), true);
        }
        workspace.pin(49);
        assert_eq!(workspace.active, 0);
        for index in (0..50).rev() {
            workspace.close(index);
        }
        assert_eq!(workspace.tabs.len(), 1);
        assert_eq!(workspace.closed.len(), 20);
        let mut restored: Workspace =
            serde_json::from_slice(&serde_json::to_vec(&workspace).unwrap()).unwrap();
        restored.reopen();
        assert_eq!(restored.id(), Some("0"));
        restored.retain(&HashSet::from(["49"]));
        assert_eq!(restored.id(), Some("49"));
    }
}
