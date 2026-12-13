//! Trailing-edge debounced filesystem watcher for external edits to the vault folder.

use super::AppBackend;
use mynote_core::VaultEvent;
use notify::{Event as FsEvent, RecommendedWatcher, RecursiveMode, Watcher};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

fn relevant_path(root: &std::path::Path, path: &std::path::Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else {
        return false;
    };
    !rel.components().any(|c| {
        matches!(
            c.as_os_str().to_str(),
            Some(".mynote" | ".git" | "node_modules")
        )
    }) && !rel
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("tmp"))
        && !rel
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(".tmp"))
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
            loop {
                match rx.recv_timeout(Duration::from_millis(120)) {
                    Ok(Ok(ev)) => {
                        let now_root = state.vault.read().unwrap().root().to_path_buf();
                        if now_root != current_root || state.vault.read().unwrap().secure() {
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
                    Ok(Err(_)) => {}
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let now_root = state.vault.read().unwrap().root().to_path_buf();
                        if now_root != current_root || state.vault.read().unwrap().secure() {
                            break;
                        }
                        if let Some(last) = pending_since
                            && last.elapsed() >= Duration::from_millis(320)
                        {
                            pending_since = None;
                            let own_save = changed.len() == 1
                                && state.is_recent_internal_write(1500)
                                && state
                                    .vault
                                    .read()
                                    .unwrap()
                                    .matches_last_write(changed.iter().next().unwrap());
                            changed.clear();
                            if !own_save {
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
    for rel in [".git/HEAD", ".mynote/sync.json", "draft.tmp"] {
        assert!(!relevant_path(root, &root.join(rel)));
    }
}
