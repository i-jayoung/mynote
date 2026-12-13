//! Trailing-edge debounced filesystem watcher for external edits to the vault folder.

use super::AppBackend;
use mynote_core::VaultEvent;
use notify::{Event as FsEvent, RecommendedWatcher, RecursiveMode, Watcher};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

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
            loop {
                match rx.recv_timeout(Duration::from_millis(120)) {
                    Ok(Ok(ev)) => {
                        let now_root = state.vault.read().unwrap().root().to_path_buf();
                        if now_root != current_root || state.vault.read().unwrap().secure() {
                            break;
                        }
                        let relevant = ev.paths.iter().any(|p| {
                            let s = p.to_string_lossy();
                            !s.contains(".mynote") && !s.contains(".git") && !s.ends_with(".tmp")
                        });
                        if relevant && !state.is_recent_internal_write(700) {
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
                            if !state.is_recent_internal_write(700) {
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
