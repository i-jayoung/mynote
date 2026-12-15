//! Trailing-edge debounced filesystem watcher for external edits to the vault folder.

use super::AppBackend;
use mynote_core::VaultEvent;
use notify::{Event as FsEvent, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

fn relevant_event_kind(kind: &EventKind) -> bool {
    !matches!(kind, EventKind::Access(_))
}

fn relevant_path(root: &std::path::Path, path: &std::path::Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else {
        return false;
    };
    if rel.components().any(|c| {
        matches!(
            c.as_os_str().to_str(),
            Some(".mynote" | ".git" | ".obsidian" | "node_modules" | "__pycache__")
        )
    }) {
        return false;
    }
    if let Some(name) = rel.file_name().and_then(|n| n.to_str()) {
        let lower = name.to_ascii_lowercase();
        if lower.starts_with(".tmp")
            || lower.starts_with('~')
            || matches!(
                lower.as_str(),
                "desktop.ini" | "thumbs.db" | ".ds_store" | "cachedir.tag"
            )
            || lower.ends_with(".sqlite-wal")
            || lower.ends_with(".sqlite-shm")
            || lower.ends_with(".sqlite-journal")
            || lower.ends_with(".db-wal")
            || lower.ends_with(".db-shm")
        {
            return false;
        }
    }
    if let Some(ext) = rel.extension().and_then(|e| e.to_str()) {
        let lower = ext.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "tmp"
                | "swp"
                | "swo"
                | "bak"
                | "log"
                | "sqlite"
                | "db"
                | "lock"
                | "part"
                | "crdownload"
        ) {
            return false;
        }
    }
    true
}

pub fn spawn_vault_watcher(state: Arc<AppBackend>) {
    std::thread::spawn(move || {
        loop {
            let current_root = state.vault.read().unwrap().root().to_path_buf();
            // Cloud caches and encrypted stores never contain externally editable Markdown.
            if state.vault.read().unwrap().secure() {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            let (tx, rx) = mpsc::channel::<notify::Result<FsEvent>>();
            let mut watcher: RecommendedWatcher = match notify::recommended_watcher(tx) {
                Ok(w) => w,
                Err(_) => {
                    std::thread::sleep(Duration::from_secs(3));
                    continue;
                }
            };
            if watcher
                .watch(&current_root, RecursiveMode::Recursive)
                .is_err()
            {
                std::thread::sleep(Duration::from_secs(3));
                continue;
            }
            // Trailing-edge debounce: accumulate events and emit once writes settle,
            // ensuring atomic-save renames and multi-file edits are never dropped.
            let mut pending_since: Option<Instant> = None;
            let mut changed = std::collections::HashSet::new();
            let mut rescan = false;
            loop {
                match rx.recv_timeout(Duration::from_millis(120)) {
                    Ok(Ok(ev)) => {
                        if !relevant_event_kind(&ev.kind) {
                            continue;
                        }
                        if ev.need_rescan() {
                            rescan = true;
                            pending_since = Some(Instant::now());
                        }
                        if let Ok(vault) = state.vault.try_read()
                            && (vault.root() != current_root || vault.secure())
                        {
                            break;
                        }
                        for path in ev
                            .paths
                            .into_iter()
                            .filter(|p| relevant_path(&current_root, p))
                        {
                            // Only single-file saves are candidates for self-write suppression.
                            if changed.len() < 2 {
                                changed.insert(path);
                            }
                            pending_since = Some(Instant::now());
                        }
                    }
                    Ok(Err(_)) => {
                        changed.clear();
                        rescan = true;
                        pending_since = Some(Instant::now());
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if let Ok(vault) = state.vault.try_read()
                            && (vault.root() != current_root || vault.secure())
                        {
                            break;
                        }
                        if let Some(last) = pending_since
                            && last.elapsed() >= Duration::from_millis(320)
                        {
                            pending_since = None;
                            let single = !std::mem::take(&mut rescan) && changed.len() == 1;
                            let own_save = single
                                && state.is_recent_internal_write(1500)
                                && state.vault.try_read().ok().is_some_and(|v| {
                                    v.matches_last_write(changed.iter().next().unwrap())
                                });
                            let only_todos = single
                                && changed.iter().all(|p| {
                                    p.strip_prefix(&current_root).is_ok_and(|rel| {
                                        mynote_core::todos::reserved(&rel.to_string_lossy())
                                    })
                                });
                            let note = if single && !only_todos && !own_save {
                                state
                                    .vault
                                    .try_read()
                                    .ok()
                                    .filter(|v| v.root() == current_root)
                                    .and_then(|v| v.changed_note(changed.iter().next()?))
                            } else {
                                None
                            };
                            changed.clear();
                            if only_todos {
                                let _ = state.card_action_tx.send(
                                    super::CardToMainAction::TodosChanged(current_root.clone()),
                                );
                            } else if let Some(note) = note {
                                // Keep SSE and the matching desktop card in sync. The
                                // main window receives the full note on its fast path.
                                state.emit_event(VaultEvent {
                                    kind: "external_change".into(),
                                    note_id: Some(note.id.clone()),
                                    title: None,
                                    source: Some("fs".into()),
                                });
                                let _ = state.card_action_tx.send(
                                    super::CardToMainAction::VaultMutated {
                                        updated: Some(Box::new(note)),
                                        immediate_sync: true,
                                    },
                                );
                            } else if !own_save {
                                state.emit_event(VaultEvent {
                                    kind: "external_change".into(),
                                    note_id: None,
                                    title: None,
                                    source: Some("fs".into()),
                                });
                            }
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        }
    });
}

#[test]
fn watcher_ignores_only_metadata_components() {
    let root = std::path::Path::new("work.mynote");
    for rel in ["notes/learn.git.md", ".trash/old.md", "notes/新文件.md"] {
        assert!(relevant_path(root, &root.join(rel)));
    }
    for rel in [
        ".git/HEAD",
        ".mynote/sync.json",
        ".obsidian/workspace.json",
        "__pycache__/mod.pyc",
        "draft.tmp",
        ".tmp-save",
        "~note.md",
        "desktop.ini",
        "Thumbs.db",
        ".DS_Store",
        "state.sqlite",
        "state.sqlite-wal",
        "app.log",
    ] {
        assert!(
            !relevant_path(root, &root.join(rel)),
            "expected watcher to ignore {rel}"
        );
    }
    assert!(!relevant_event_kind(&EventKind::Access(
        notify::event::AccessKind::Any
    )));
    assert!(relevant_event_kind(&EventKind::Modify(
        notify::event::ModifyKind::Any
    )));
}
