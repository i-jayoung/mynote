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
    Backup {
        manual: bool,
    },
    Preview {
        source: Box<Job>,
        pick: Option<(String, String)>,
    },
    Restore(String),
    Import(PathBuf),
    Delete(String),
}

impl Job {
    pub fn restoring(&self) -> bool {
        matches!(
            self,
            Self::Restore(_) | Self::Import(_) | Self::Preview { pick: Some(_), .. }
        )
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::Test => "正在测试连接…",
            Self::List => "正在读取快照…",
            Self::Preview { .. } => "正在校验快照内容…",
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
    pub preview: Option<(Job, String, Vec<mynote_core::NoteSummary>)>,
    pub recovered: Option<String>,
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
        let owner = if cloud {
            None
        } else if config.secure {
            Some(mynote_core::secure_vault::header(&root)?.id)
        } else {
            mynote_sync::engine::plain_header(&root)
                .ok()
                .map(|header| header.id)
        };
        let visible =
            |name: &str| mynote_core::backup::belongs_to_vault(name, &root, owner.as_deref());
        let source = match &job {
            Job::Preview { source, .. } => source.as_ref(),
            other => other,
        };
        if !cloud && let Job::Delete(name) | Job::Restore(name) = source {
            anyhow::ensure!(visible(name)?, "该备份不属于当前库");
        }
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
            Job::List => {
                let mut items = list_remote_backups(&cfg)?;
                items.retain(|item| visible(&item.name).unwrap_or(false));
                out.history = Some(items);
            }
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
            Job::Preview { source, pick } => {
                let bytes = match source.as_ref() {
                    Job::Import(path) => std::fs::read(path)?,
                    Job::Restore(name) => provider()?.download(name)?,
                    _ => anyhow::bail!("快照来源无效"),
                };
                let fingerprint = mynote_sync::protocol::digest(&bytes);
                if let Some((_, expected)) = &pick {
                    anyhow::ensure!(expected == &fingerprint, "快照已变化，请重新预览");
                }
                let mut notes = Vec::new();
                let mut selected = None;
                let vault = self.vault.read().unwrap();
                anyhow::ensure!(vault.root() == root && !vault.locked(), "笔记库已变化");
                let mut visit = |path: &str, raw: &str| -> Result<()> {
                    if mynote_core::todos::marked(raw) {
                        return Ok(());
                    }
                    if let Some((target, _)) = &pick {
                        if target == path {
                            selected = Some((path.to_owned(), raw.to_owned()));
                        }
                    } else {
                        let note = vault.backup_note(path, raw)?;
                        notes.push(mynote_core::NoteSummary::from(&note));
                    }
                    Ok(())
                };
                if bytes.starts_with(b"MyNoteBackup") {
                    let tree = with_keys(&vault, |keys| snapshot::decrypt(&bytes, keys))?;
                    for (path, content) in tree {
                        if mynote_core::backup::is_note_path(&path)
                            && let Some(data) = content
                        {
                            visit(&path, std::str::from_utf8(&data)?)?;
                        }
                    }
                } else {
                    anyhow::ensure!(!vault.secure(), "安全库禁止导入明文 ZIP");
                    mynote_core::backup::verified_notes(&bytes, visit)?;
                }
                if pick.is_some() {
                    let (path, raw) = selected.context("找不到选中的笔记")?;
                    let copy = vault.recover_copy(&path, &raw)?;
                    out.recovered = Some(copy.id);
                    out.message = "已恢复为独立副本，原笔记已保留".into();
                } else {
                    out.message = format!("已校验 {} 篇笔记，可选择一篇恢复为副本", notes.len());
                    out.preview = Some((*source, fingerprint, notes));
                }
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
