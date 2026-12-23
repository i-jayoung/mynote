use crate::{
    BackupConfig, Vault,
    backup::BackupRunResult,
    key_manager::{Header, KeyManager, VaultMode},
    secure_vault::{Tree, atomic, path_ok},
};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;
const MAGIC: &[u8] = b"MyNoteBackup\x01";
pub fn encode(keys: &KeyManager, tree: &Tree) -> Result<Vec<u8>> {
    let bytes = Zeroizing::new(serde_json::to_vec(&(true, tree))?);
    encode_bytes(keys, &bytes)
}
fn encode_bytes(keys: &KeyManager, bytes: &[u8]) -> Result<Vec<u8>> {
    let header = serde_json::to_vec(&keys.header)?;
    let mut out = MAGIC.to_vec();
    out.extend((header.len() as u32).to_le_bytes());
    out.extend(header);
    out.extend(keys.seal("backup", "tree", bytes)?);
    Ok(out)
}
pub fn split(data: &[u8]) -> Result<(Header, &[u8])> {
    let d = data.strip_prefix(MAGIC).context("无法识别加密快照")?;
    ensure!(d.len() > 4, "备份不完整");
    let n = u32::from_le_bytes(d[..4].try_into()?) as usize;
    ensure!(n < 8192 && d.len() > 4 + n, "快照头无效");
    Ok((serde_json::from_slice(&d[4..4 + n])?, &d[4 + n..]))
}
pub fn decrypt(data: &[u8], keys: &KeyManager) -> Result<Tree> {
    decrypt_into(data, keys, &Tree::new())
}
pub fn decrypt_into(data: &[u8], keys: &KeyManager, existing: &Tree) -> Result<Tree> {
    let (h, body) = split(data)?;
    ensure!(
        h.id == keys.header.id && h.mode == keys.header.mode && h.version == keys.header.version,
        "请用原库密码恢复到新库"
    );
    ensure!(h.generation > 0, "快照头版本无效");
    keys.check_header(&h)?;
    let raw = keys.open("backup", "tree", body)?;
    let (include_trash, mut tree): (bool, Tree) = if raw.first() == Some(&b'[') {
        serde_json::from_slice(&raw)?
    } else {
        (true, serde_json::from_slice(&raw)?)
    };
    if !include_trash {
        for (p, d) in existing {
            if p == ".trash" || p.starts_with(".trash/") {
                tree.insert(p.clone(), d.clone());
            }
        }
    }
    for p in tree.keys() {
        path_ok(p)?;
    }
    Ok(tree)
}
pub fn save_rollback(keys: &KeyManager, tree: &Tree) -> Result<PathBuf> {
    let dir = crate::config_file_path()
        .parent()
        .unwrap()
        .join("rollback-backups");
    fs::create_dir_all(&dir)?;
    let p = dir.join(format!(
        "pre-restore-{}.mnbak",
        crate::clock::local_now().strftime("%Y%m%d-%H%M%S-%9f")
    ));
    atomic(&p, &encode(keys, tree)?)?;
    Ok(p)
}
pub fn migrate(v: &Vault, dest: &Path, password: &str) -> Result<(Vault, String)> {
    ensure!(
        !dest
            .parent()
            .context("路径无效")?
            .canonicalize()?
            .starts_with(v.root().canonicalize()?),
        "不能嵌套笔记库"
    );
    let tree = v.export_tree()?;
    let (keys, code) = KeyManager::create(VaultMode::Secure, password)?;
    save_rollback(&keys, &tree)?;
    let next = Vault::create_secure(dest, keys, &tree)?;
    Ok((next, code))
}
pub fn export_plain(tree: &Tree, dest: &Path) -> Result<()> {
    ensure!(
        !dest.exists() || fs::read_dir(dest)?.next().is_none(),
        "导出目标必须为空"
    );
    let temp = tempfile::tempdir_in(dest.parent().context("目标无效")?)?;
    for (p, value) in tree {
        path_ok(p)?;
        let path = temp.path().join(p);
        if let Some(data) = value {
            fs::create_dir_all(path.parent().unwrap())?;
            let mut f = fs::File::create_new(&path)?;
            std::io::Write::write_all(&mut f, data)?;
            f.sync_all()?;
            ensure!(fs::read(path)? == *data, "导出验证失败");
        } else {
            fs::create_dir_all(path)?;
        }
    }
    if dest.exists() {
        fs::remove_dir(dest)?;
    }
    fs::rename(temp.path(), dest)?;
    Ok(())
}
pub struct Package {
    pub data: Vec<u8>,
    pub fingerprint: String,
    pub note_count: usize,
    pub file_count: usize,
}
pub fn prepare(mut tree: Tree, cfg: &BackupConfig, keys: &KeyManager) -> Result<Package> {
    if !cfg.include_trash {
        tree.retain(|p, _| p != ".trash" && !p.starts_with(".trash/"));
    }
    let note_count = tree
        .iter()
        .filter(|(p, data)| {
            data.is_some()
                && !p.starts_with(".trash/")
                && !p.starts_with("assets/")
                && p.to_ascii_lowercase().ends_with(".md")
                && !crate::todos::reserved(p)
                && !data
                    .as_deref()
                    .and_then(|d| std::str::from_utf8(d).ok())
                    .is_some_and(crate::todos::marked)
        })
        .count();
    let file_count = tree.values().filter(|v| v.is_some()).count();
    // Rewrapping the master key and changing the trash policy both require a
    // fresh snapshot even when the note contents themselves are unchanged.
    let bytes = Zeroizing::new(serde_json::to_vec(&(cfg.include_trash, &tree))?);
    let fingerprint = keys.fingerprint(&serde_json::to_vec(&(
        &keys.header.signature,
        keys.fingerprint(&bytes),
    ))?);
    Ok(Package {
        data: encode_bytes(keys, &bytes)?,
        fingerprint,
        note_count,
        file_count,
    })
}
pub fn upload(
    provider: &dyn crate::backup::BackupProvider,
    cfg: &BackupConfig,
    package: Package,
    manual: bool,
) -> Result<BackupRunResult> {
    let Package {
        data,
        fingerprint,
        note_count,
        file_count,
    } = package;
    if !manual && cfg.last_backup_fingerprint.as_ref() == Some(&fingerprint) {
        return Ok(BackupRunResult::SkippedUnchanged);
    }
    let now = jiff::ZonedDateTime::now();
    let name = format!("mynote-backup-{}.mnbak", now.strftime("%Y%m%d-%H%M%S-%9f"));
    let name = if cfg.provider == crate::BackupProviderKind::Cloud {
        name
    } else {
        crate::backup::scoped_name(&name, &split(&data)?.0.id)?
    };
    provider.upload(&name, &data)?;
    let prune = provider.prune(cfg.keep_count, &name);
    Ok(BackupRunResult::Completed {
        archive_name: name,
        size_bytes: data.len() as u64,
        file_count,
        note_count,
        pruned: prune.as_ref().copied().unwrap_or_default(),
        prune_warning: prune.err().map(|e| e.to_string()),
        fingerprint,
        timestamp_ms: now.timestamp().as_millisecond(),
    })
}

#[cfg(test)]
#[test]
fn encrypted_fingerprint_tracks_recovery_key_and_trash_scope() -> Result<()> {
    let (mut keys, _) = KeyManager::create(VaultMode::Secure, "example-vault-key")?;
    let mut cfg = BackupConfig::default();
    let initial = prepare(Tree::new(), &cfg, &keys)?.fingerprint;
    assert_eq!(initial, prepare(Tree::new(), &cfg, &keys)?.fingerprint);
    cfg.include_trash = !cfg.include_trash;
    let next = prepare(Tree::new(), &cfg, &keys)?.fingerprint;
    assert_ne!(initial, next);
    keys.new_recovery()?;
    assert_ne!(next, prepare(Tree::new(), &cfg, &keys)?.fingerprint);
    Ok(())
}

#[cfg(test)]
#[test]
fn excluded_trash_and_header_integrity() -> Result<()> {
    let (keys, _) = KeyManager::create(VaultMode::Secure, "example-vault-key")?;
    let tree = Tree::from([
        ("a.md".into(), Some(b"body".to_vec())),
        (".trash/old.md".into(), Some(b"private".to_vec())),
    ]);
    let cfg = BackupConfig {
        include_trash: false,
        ..Default::default()
    };
    let mut bytes = prepare(tree.clone(), &cfg, &keys)?.data;
    assert_eq!(decrypt(&bytes, &keys)?.len(), 1);
    assert_eq!(decrypt_into(&bytes, &keys, &tree)?, tree);
    let (mut h, body) = split(&bytes)?;
    h.recovery[0] ^= 1;
    let json = serde_json::to_vec(&h)?;
    let mut tampered = MAGIC.to_vec();
    tampered.extend((json.len() as u32).to_le_bytes());
    tampered.extend(json);
    tampered.extend(body);
    assert!(decrypt(&tampered, &keys).is_err());
    bytes.truncate(15);
    assert!(decrypt(&bytes, &keys).is_err());
    Ok(())
}
