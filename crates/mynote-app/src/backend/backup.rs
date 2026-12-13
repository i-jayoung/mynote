//! Blocking file and HTTP work runs on a dedicated worker. The GPUI view
//! serializes requests and consumes completions in its existing event loop.
use super::AppBackend;
use anyhow::{Context, Result};
use mynote_core::{
    BackupConfig, BackupRunResult, RemoteBackupItem, delete_remote_backup, format_bytes,
    list_remote_backups, restore_backup_archive, run_backup, test_backup_connection,
};
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
};

#[derive(Clone, Debug)]
pub enum Job {
    Test,
    List,
    Backup { manual: bool },
    Restore(String),
    Import(PathBuf),
    Delete(String),
}

impl Job {
    pub fn restoring(&self) -> bool {
        matches!(self, Self::Restore(_) | Self::Import(_))
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::Test => "正在测试连接…",
            Self::List => "正在读取快照…",
            Self::Backup { .. } => "正在备份…",
            Self::Restore(_) | Self::Import(_) => "正在校验并恢复笔记，请稍候…",
            Self::Delete(_) => "正在删除快照…",
        }
    }
}

#[derive(Default)]
pub struct Outcome {
    pub message: String,
    pub history: Option<Vec<RemoteBackupItem>>,
    pub snapshot: Option<(i64, String)>,
    pub restored: bool,
}

pub fn due(cfg: &BackupConfig, now: i64, checked: Option<i64>) -> bool {
    cfg.is_configured()
        && cfg.interval.interval_ms().is_some_and(|interval| {
            let last = checked.max(cfg.last_backup_at);
            last.is_none_or(|t| now < t || now.saturating_sub(t) >= interval)
        })
}

impl AppBackend {
    pub fn save_backup_config(&self, backup: BackupConfig) -> Result<()> {
        let mut guard = self.config.write().unwrap();
        let mut next = guard.clone();
        next.backup = backup;
        next.save()?;
        *guard = next;
        Ok(())
    }

    pub fn spawn_backup(
        self: &Arc<Self>,
        job: Job,
        cfg: BackupConfig,
    ) -> mpsc::Receiver<Result<Outcome>> {
        let (tx, rx) = mpsc::channel();
        let backend = self.clone();
        let root = self.config.read().unwrap().vault_path.clone();
        std::thread::spawn(move || {
            let result = backend.execute_backup(job, root, cfg);
            let _ = tx.send(result);
        });
        rx
    }

    fn execute_backup(&self, job: Job, root: PathBuf, cfg: BackupConfig) -> Result<Outcome> {
        let mut out = Outcome::default();
        use mynote_core::{
            BackupProviderKind,
            backup::{BackupProvider, build_provider},
            snapshot,
        };
        use mynote_sync::{client::CloudVault, engine::with_keys};
        let config = self.config.read().unwrap().clone();
        let cloud = cfg.provider == BackupProviderKind::Cloud;
        let encrypted = config.secure || cloud || config.encrypted_backup;
        let provider = || -> Result<Box<dyn BackupProvider>> {
            if cloud {
                Ok(Box::new(CloudVault::connect(
                    &config.server,
                    config.linked.get(&root).context("请先关联同步库")?,
                )?))
            } else {
                build_provider(&cfg, Some(&root))
            }
        };
        match job {
            Job::Test if cloud => out.message = provider()?.test_connection()?,
            Job::List if cloud => out.history = Some(provider()?.list()?),
            Job::Delete(ref name) if cloud => {
                provider()?.delete(name)?;
                out.message = "快照已删除".into();
            }
            Job::Test => out.message = test_backup_connection(&cfg, &root)?,
            Job::List => out.history = Some(list_remote_backups(&cfg)?),
            Job::Backup { manual } => match if encrypted {
                let pkg = {
                    let v = self.vault.read().unwrap();
                    anyhow::ensure!(v.root() == root, "笔记库已更改");
                    if v.secure() {
                        v.encrypted_package(&cfg)?
                    } else {
                        let tree = v.export_tree()?;
                        with_keys(&v, |k| snapshot::prepare(tree, &cfg, k))?
                    }
                };
                snapshot::upload(provider()?.as_ref(), &cfg, pkg, manual)?
            } else {
                run_backup(&cfg, &root, manual)?
            } {
                BackupRunResult::SkippedUnchanged => {
                    out.message = "笔记库无变化，已跳过备份".into()
                }
                BackupRunResult::Completed {
                    note_count,
                    size_bytes,
                    fingerprint,
                    timestamp_ms,
                    prune_warning,
                    pruned,
                    ..
                } => {
                    out.snapshot = Some((timestamp_ms, fingerprint));
                    out.message =
                        format!("已备份 {note_count} 篇笔记 · {}", format_bytes(size_bytes));
                    if pruned > 0 {
                        out.message.push_str(&format!(" · 已清理 {pruned} 份"));
                    }
                    if let Some(err) = prune_warning {
                        out.message.push_str(&format!(" · 清理失败，{err}"));
                    }
                }
            },
            Job::Delete(name) => {
                delete_remote_backup(&cfg, &name)?;
                out.message = "已删除快照".into();
            }
            Job::Restore(_) | Job::Import(_) => {
                let bytes = match job {
                    Job::Import(path) => std::fs::read(path).context("无法读取本地快照")?,
                    Job::Restore(name) if cloud => provider()?.download(&name)?,
                    Job::Restore(name) => mynote_core::backup::download_backup(&cfg, &root, &name)?,
                    _ => unreachable!(),
                };
                // Exclude HTTP API and embedded MCP writers during the swap.
                #[allow(clippy::readonly_write_lock)] // Vault writes to disk via &self.
                let vault = self.vault.write().unwrap();
                anyhow::ensure!(vault.root() == root, "笔记库已更改，已取消恢复");
                let encrypted_snapshot = bytes.starts_with(b"MyNoteBackup");
                anyhow::ensure!(
                    !vault.secure() || encrypted_snapshot,
                    "请将 ZIP 恢复为独立本地库，不能直接覆盖云端笔记或加密库"
                );
                let pause = || -> Result<()> {
                    if config.linked.contains_key(&root) && !config.paused.contains(&root) {
                        self.update_settings(|cfg| cfg.paused.push(root.clone()))?;
                    }
                    Ok(())
                };
                if encrypted_snapshot {
                    let old = vault.export_tree()?;
                    let new = with_keys(&vault, |k| {
                        let new = snapshot::decrypt_into(&bytes, k, &old)?;
                        snapshot::save_rollback(k, &old)?;
                        Ok(new)
                    })?;
                    let changed = new.iter().filter(|(p, d)| old.get(*p) != Some(d)).count();
                    let removed = old.keys().filter(|p| !new.contains_key(*p)).count();
                    pause()?;
                    vault.apply_tree(&old, &new)?;
                    out.restored = true;
                    out.message = format!(
                        "已恢复，新增或修改 {changed} 项，移除 {removed} 项。请核对后手动恢复同步。"
                    );
                    return Ok(out);
                }
                pause()?;
                let report = restore_backup_archive(&bytes, &root)?;
                out.restored = true;
                out.message = format!(
                    "已恢复 {} 个文件。恢复前快照保存在 {}",
                    report.restored_files,
                    report.safety_backup_path.unwrap_or_default().display()
                );
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mynote_core::BackupInterval;
    #[test]
    fn interval_and_close_are_independent() {
        let mut cfg = BackupConfig {
            backup_on_close: true,
            ..Default::default()
        };
        cfg.local.target_dir = "dest".into();
        assert!(!due(&cfg, 0, None));
        for (interval, hours) in [
            (BackupInterval::Every1Hour, 1),
            (BackupInterval::Every6Hours, 6),
            (BackupInterval::Daily, 24),
        ] {
            cfg.interval = interval;
            cfg.last_backup_at = Some(10);
            let at = 10 + hours * 3600000;
            assert!(!due(&cfg, at - 1, None));
            assert!(due(&cfg, at, None));
            assert!(!due(&cfg, at + 1, Some(at)));
        }
    }
}
