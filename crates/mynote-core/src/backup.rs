//! Multi-platform vault backup & restore engine.
//!
//! Supports 4 providers via a unified `BackupProvider` trait:
//! - Local directory / USB / cloud-sync folder
//! - WebDAV (Jianguoyun, Synology, Alist, Nextcloud, fnOS, etc.)
//! - S3-compatible object storage (Cloudflare R2, Aliyun OSS, Tencent COS, MinIO, AWS S3)
//! - Git repository REST API (GitHub & Gitee — zero local `git` CLI required)

use crate::config::{
    BackupConfig, BackupProviderKind, GitBackupConfig, GitHostKind, LocalBackupConfig,
    S3BackupConfig, WebDavBackupConfig, config_file_path,
};
use anyhow::{Context, Result, anyhow};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use hmac::{Hmac, Mac};
use reqwest::Method;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

type HmacSha256 = Hmac<Sha256>;

pub const BACKUP_PREFIX: &str = "mynote-backup-";
pub const BACKUP_SUFFIX: &str = ".zip";
const MAX_BYTES: u64 = 32 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 500_000;
const MANIFEST_NAME: &str = "manifest.json";
const ARCHIVE_SKIP_DIRS: &[&str] = &[".git", ".obsidian", ".mynote", "node_modules"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupManifest {
    pub version: u32,
    pub created_at_ms: i64,
    pub file_count: usize,
    pub total_bytes: u64,
    pub note_count: usize,
    pub include_trash: bool,
    pub vault_fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteBackupItem {
    pub name: String,
    pub size_bytes: u64,
    pub modified_ms: Option<i64>,
    #[serde(default)]
    pub remote_id: Option<String>,
}

#[derive(Debug, Clone)]
pub enum BackupRunResult {
    SkippedUnchanged,
    Completed {
        archive_name: String,
        size_bytes: u64,
        file_count: usize,
        note_count: usize,
        pruned: usize,
        prune_warning: Option<String>,
        fingerprint: String,
        timestamp_ms: i64,
    },
}

#[derive(Debug, Clone)]
pub struct RestoreSummary {
    pub restored_files: usize,
    pub safety_backup_path: Option<PathBuf>,
}

// Only manage Markdown, attachments and (when selected) the trash. Other files
// may share the same directory, including a user's own manifest.json.
fn managed_file(path: &Path) -> bool {
    path.starts_with("assets")
        || path.starts_with(".trash")
        || path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("md"))
}

fn validate_archive_rel_path(raw: &str) -> Result<PathBuf> {
    let norm = raw.replace('\\', "/");
    let mut path = PathBuf::new();
    for part in norm.strip_suffix('/').unwrap_or(&norm).split('/') {
        let stem = part
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end()
            .to_ascii_uppercase();
        anyhow::ensure!(
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && !part.contains([':', '\0'])
                && !ARCHIVE_SKIP_DIRS
                    .iter()
                    .any(|d| part.eq_ignore_ascii_case(d))
                && !matches!(
                    stem.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                )
                && !(stem.len() == 4
                    && (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.as_bytes()[3].is_ascii_digit()),
            "备份包包含不安全的路径：{raw}"
        );
        path.push(part);
    }
    Ok(path)
}

pub(crate) fn vault_entries(root: &Path, trash: bool) -> Result<Vec<(String, bool)>> {
    anyhow::ensure!(root.is_dir(), "笔记库不存在，已取消备份");
    if let Ok(config) = config_file_path().canonicalize() {
        anyhow::ensure!(
            !config.starts_with(root.canonicalize()?),
            "笔记库不能包含 MyNote 配置文件"
        );
    }
    let mut paths = Vec::new();
    let walk = WalkDir::new(root)
        .min_depth(1)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            !ARCHIVE_SKIP_DIRS
                .iter()
                .any(|d| name.eq_ignore_ascii_case(d))
                && (trash || e.depth() != 1 || !name.eq_ignore_ascii_case(".trash"))
                && (!name.ends_with(".md.tmp")
                    || e.file_type().is_dir()
                    || e.path()
                        .strip_prefix(root)
                        .is_ok_and(|p| p.starts_with("assets")))
        });
    for entry in walk {
        let e = entry.context("读取笔记库失败")?;
        let rel = e.path().strip_prefix(root)?;
        anyhow::ensure!(
            !e.path_is_symlink(),
            "请先移除笔记库中的链接：{}",
            rel.display()
        );
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if e.metadata()?.file_attributes() & 0x400 != 0 {
                anyhow::ensure!(
                    !is_unsafe_windows_reparse_point(e.path()),
                    "无法安全备份重解析点：{}",
                    rel.display()
                );
            }
        }
        let dir = e.file_type().is_dir();
        if !dir && (!e.file_type().is_file() || !managed_file(rel)) {
            continue;
        }
        let name = rel.to_str().context("文件名不是 UTF-8")?.replace('\\', "/");
        anyhow::ensure!(
            validate_archive_rel_path(&name)? == rel && name != MANIFEST_NAME,
            "无法备份路径：{name}"
        );
        paths.push((name, dir));
    }
    paths.sort();
    Ok(paths)
}

// Hash exactly the bytes fed to the compressor. Frame variable-length paths
// and hash each file separately, so mtime changes don't affect the digest.
fn scan<W: Write + std::io::Seek>(
    root: &Path,
    trash: bool,
    mut writer: Option<&mut ZipWriter<W>>,
) -> Result<BackupManifest> {
    let mut digest = Sha256::new();
    digest.update([trash as u8]);
    let mut file_count = 0;
    let mut note_count = 0;
    let mut total_bytes = 0u64;
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut buf = vec![0; 65536];
    let entries = vault_entries(root, trash)?;
    anyhow::ensure!(entries.len() < MAX_ENTRIES, "备份文件过多");
    for (name, dir) in entries {
        digest.update([dir as u8]);
        digest.update((name.len() as u64).to_le_bytes());
        digest.update(name.as_bytes());
        if dir {
            if let Some(w) = writer.as_mut() {
                w.add_directory(format!("{name}/"), SimpleFileOptions::default())?;
            }
            continue;
        }
        if let Some(w) = writer.as_mut() {
            w.start_file(&name, opts)?;
        }
        let mut file = fs::File::open(root.join(&name))?;
        let mut special = crate::todos::reserved(&name);
        let mut hash = Sha256::new();
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            special |= std::str::from_utf8(&buf[..n]).is_ok_and(crate::todos::marked);
            hash.update(&buf[..n]);
            if let Some(w) = writer.as_mut() {
                w.write_all(&buf[..n])?;
            }
            total_bytes += n as u64;
        }
        digest.update(hash.finalize());
        file_count += 1;
        if !special
            && !name.starts_with(".trash/")
            && !name.starts_with("assets/")
            && name.to_ascii_lowercase().ends_with(".md")
        {
            note_count += 1;
        }
    }
    Ok(BackupManifest {
        version: 2,
        created_at_ms: crate::clock::now_ms(),
        file_count,
        note_count,
        total_bytes,
        include_trash: trash,
        vault_fingerprint: hex_encode(&digest.finalize()),
    })
}

pub fn compute_vault_fingerprint(root: &Path, trash: bool) -> Result<String> {
    Ok(scan::<fs::File>(root, trash, None)?.vault_fingerprint)
}

pub fn create_backup_archive(
    root: &Path,
    trash: bool,
) -> Result<(String, Vec<u8>, BackupManifest)> {
    anyhow::ensure!(
        !crate::secure_vault::is_secure(root),
        "安全库禁止使用明文 ZIP"
    );
    let (name, data, manifest) = write_archive(root, trash, Cursor::new(Vec::new()))?;
    Ok((name, data.into_inner(), manifest))
}

fn write_archive<W: Write + std::io::Seek>(
    root: &Path,
    trash: bool,
    writer: W,
) -> Result<(String, W, BackupManifest)> {
    anyhow::ensure!(
        !crate::secure_vault::is_secure(root),
        "安全库禁止使用明文 ZIP"
    );
    let mut zip = ZipWriter::new(writer);
    let manifest = scan(root, trash, Some(&mut zip))?;
    anyhow::ensure!(
        manifest.total_bytes <= MAX_BYTES,
        "笔记库超出可恢复的快照大小限制"
    );
    zip.start_file(
        MANIFEST_NAME,
        SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
    )?;
    zip.write_all(&serde_json::to_vec_pretty(&manifest)?)?;
    let stamp = crate::clock::local_now().strftime("%Y%m%d-%H%M%S-%9f");
    Ok((
        format!("{BACKUP_PREFIX}{stamp}{BACKUP_SUFFIX}"),
        zip.finish()?,
        manifest,
    ))
}

pub fn restore_backup_archive(bytes: &[u8], root: &Path) -> Result<RestoreSummary> {
    let dir = config_file_path()
        .parent()
        .context("配置路径无效")?
        .join("rollback-backups");
    restore_with_rollback(bytes, root, &dir)
}

fn restore_with_rollback(bytes: &[u8], root: &Path, rollback: &Path) -> Result<RestoreSummary> {
    anyhow::ensure!(
        !crate::secure_vault::is_secure(root),
        "安全库禁止恢复明文 ZIP"
    );
    let root = root.canonicalize().context("笔记库不可用")?;
    let parent = root.parent().context("不支持恢复到磁盘根目录")?;
    let work = tempfile::Builder::new()
        .prefix(".mynote_restore_")
        .tempdir_in(parent)?;
    let stage = work.path().join("new");
    let old = work.path().join("old");
    fs::create_dir(&stage)?;
    fs::create_dir(&old)?;
    let m = extract_verified(bytes, &stage)?;

    let before = vault_entries(&root, m.include_trash)?;
    let after = vault_entries(&stage, m.include_trash)?;
    let safety = save_pre_restore_safety_snapshot(&root, rollback)
        .context("恢复前快照保存失败，已取消恢复")?;
    // Keep the original files on the same volume until the entire replacement succeeds.
    let mut moved = Vec::new();
    let mut installed = Vec::new();
    let result: Result<()> = (|| {
        for (name, dir) in &before {
            if *dir {
                continue;
            }
            let dst = old.join(name);
            fs::create_dir_all(dst.parent().unwrap())?;
            fs::rename(root.join(name), dst)?;
            moved.push(name);
        }
        for (name, dir) in before.iter().rev() {
            if *dir {
                let _ = fs::remove_dir(root.join(name));
            } // non-empty directories are shared
        }
        for (name, dir) in &after {
            let dst = root.join(name);
            if *dir {
                fs::create_dir_all(dst)?;
            } else {
                anyhow::ensure!(!dst.try_exists()?, "文件冲突：{name}");
                fs::rename(stage.join(name), dst)?;
                installed.push(name);
            }
        }
        Ok(())
    })();
    if let Err(e) = result {
        let revert: Result<()> = (|| {
            for name in installed {
                fs::remove_file(root.join(name))?;
            }
            for (name, dir) in after.iter().rev() {
                if *dir {
                    let _ = fs::remove_dir(root.join(name));
                }
            }
            for (name, dir) in &before {
                if *dir {
                    fs::create_dir_all(root.join(name))?;
                }
            }
            for name in moved {
                fs::rename(old.join(name), root.join(name))?;
            }
            Ok(())
        })();
        if revert.is_err() {
            let path = work.keep();
            return Err(anyhow!(
                "未能完整回滚，请保留 {}，安全快照位于 {}",
                path.display(),
                safety.display()
            ));
        }
        return Err(e.context("恢复失败，已回滚"));
    }
    Ok(RestoreSummary {
        restored_files: m.file_count,
        safety_backup_path: Some(safety),
    })
}

fn extract_verified(bytes: &[u8], stage: &Path) -> Result<BackupManifest> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).context("无效的备份压缩包")?;
    let mut json = Vec::new();
    archive
        .by_name(MANIFEST_NAME)
        .context("缺少备份清单")?
        .take(65537)
        .read_to_end(&mut json)?;
    anyhow::ensure!(json.len() <= 65536, "备份清单过大");
    let m: BackupManifest = serde_json::from_slice(&json).context("备份清单无效")?;
    anyhow::ensure!(
        m.version == 2 && m.total_bytes <= MAX_BYTES && archive.len() <= MAX_ENTRIES,
        "不支持的备份版本或大小"
    );
    let mut remaining = m.total_bytes;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let name = entry.name().context("备份文件名编码无效")?;
        if name == MANIFEST_NAME {
            continue;
        }
        let rel = validate_archive_rel_path(&name)?;
        anyhow::ensure!(
            !entry.is_symlink() && (m.include_trash || !rel.starts_with(".trash")),
            "备份路径与清单不符"
        );
        let dst = stage.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(dst)?;
            continue;
        }
        anyhow::ensure!(
            managed_file(&rel) && entry.size() <= remaining,
            "文件超出备份清单范围"
        );
        fs::create_dir_all(dst.parent().unwrap())?;
        let mut out = fs::File::create_new(dst)?;
        let size = entry.size();
        let n = std::io::copy(&mut entry.by_ref().take(size + 1), &mut out)?;
        anyhow::ensure!(n == size, "解压长度错误");
        remaining -= n;
    }
    let actual = scan::<fs::File>(stage, m.include_trash, None)?;
    anyhow::ensure!(
        remaining == 0
            && actual.file_count == m.file_count
            && (actual.note_count == m.note_count
                || (actual.note_count < m.note_count
                    && m.note_count
                        == vault_entries(stage, m.include_trash)?
                            .iter()
                            .filter(|(p, dir)| !*dir
                                && !p.starts_with(".trash/")
                                && !p.starts_with("assets/")
                                && p.to_ascii_lowercase().ends_with(".md"))
                            .count()))
            && actual.vault_fingerprint == m.vault_fingerprint,
        "备份完整性校验失败，未改动笔记库"
    );

    Ok(m)
}

pub fn verified_notes(bytes: &[u8], mut visit: impl FnMut(&str, &str) -> Result<()>) -> Result<()> {
    let stage = tempfile::tempdir()?;
    let manifest = extract_verified(bytes, stage.path())?;
    for (path, dir) in vault_entries(stage.path(), manifest.include_trash)? {
        if dir || !is_note_path(&path) {
            continue;
        }
        let raw = fs::read_to_string(stage.path().join(&path))?;
        if !crate::todos::marked(&raw) {
            visit(&path, &raw)?;
        }
    }
    Ok(())
}

pub fn is_note_path(path: &str) -> bool {
    !crate::todos::reserved(path)
        && !path.starts_with("assets/")
        && !path.starts_with(".trash/")
        && path.to_ascii_lowercase().ends_with(".md")
}

fn save_pre_restore_safety_snapshot(root: &Path, dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    anyhow::ensure!(
        !dir.canonicalize()?.starts_with(root),
        "安全快照目录不能在笔记库内"
    );
    let (name, file, _) = write_archive(root, true, tempfile::NamedTempFile::new_in(dir)?)?;
    let dst = dir.join(name.replace(BACKUP_PREFIX, "pre-restore-"));
    file.as_file().sync_all()?;
    file.persist_noclobber(&dst)?;
    Ok(dst)
}

fn write_snapshot(dst: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(dst.parent().context("目录无效")?)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(dst)?;
    Ok(())
}

fn is_backup_filename(name: &str) -> bool {
    parse_backup_time_from_name(name).is_some()
}

fn backup_owner(name: &str) -> Option<&str> {
    let (owner, _) = name.strip_prefix(BACKUP_PREFIX)?.split_once('-')?;
    (owner.len() == 24 && owner.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(owner)
}

pub fn belongs_to_vault(name: &str, root: &Path, snapshot_id: Option<&str>) -> Result<bool> {
    if !is_backup_filename(name) {
        return Ok(false);
    }
    let Some(owner) = backup_owner(name) else {
        return Ok(true);
    };
    if name.ends_with(".mnbak") {
        return Ok(snapshot_id.and_then(|id| id.get(..24)) == Some(owner));
    }
    Ok(crate::vault::local_vault_id(root)?.get(..24) == Some(owner))
}

pub(crate) fn scoped_name(name: &str, vault_id: &str) -> Result<String> {
    anyhow::ensure!(crate::key_manager::valid_id(vault_id), "无效的备份归属");
    Ok(name.replacen(
        BACKUP_PREFIX,
        &format!("{BACKUP_PREFIX}{}-", &vault_id[..24]),
        1,
    ))
}

fn parse_backup_time_from_name(name: &str) -> Option<i64> {
    let owner = backup_owner(name);
    let name = name.strip_prefix(BACKUP_PREFIX)?;
    let name = if owner.is_some() {
        name.get(25..)?
    } else {
        name
    };
    let stem = name
        .strip_suffix(BACKUP_SUFFIX)
        .or_else(|| name.strip_suffix(".mnbak"))?;
    let fmt = match stem.len() {
        15 => "%Y%m%d-%H%M%S",
        25 => "%Y%m%d-%H%M%S-%9f",
        _ => return None,
    };
    let naive = jiff::civil::DateTime::strptime(fmt, stem).ok()?;
    if naive.strftime(fmt).to_string() != stem {
        return None;
    }
    crate::clock::resolve_local(&jiff::tz::TimeZone::system(), naive)
        .or_else(|| jiff::tz::TimeZone::UTC.to_timestamp(naive).ok())
        .map(|ts| ts.as_millisecond())
}

#[cfg(windows)]
pub(crate) fn is_unsafe_windows_reparse_point(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{FindClose, FindFirstFileW, WIN32_FIND_DATAW};
    // Only reject symlinks and directory junctions/mount points; permit cloud placeholders (OneDrive/Dropbox/iCloud).
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
    let handle = unsafe { FindFirstFileW(wide.as_ptr(), &mut data) };
    if handle == INVALID_HANDLE_VALUE {
        return true;
    }
    unsafe {
        FindClose(handle);
    }
    matches!(
        data.dwReserved0,
        IO_REPARSE_TAG_MOUNT_POINT | IO_REPARSE_TAG_SYMLINK
    )
}

fn sort_backups_newest_first(items: &mut [RemoteBackupItem]) {
    items.sort_by(|a, b| {
        b.modified_ms
            .cmp(&a.modified_ms)
            .then_with(|| b.name.cmp(&a.name))
    });
}

fn validate_endpoint(raw: &str) -> Result<()> {
    let url = reqwest::Url::parse(raw.trim()).context("服务器地址无效")?;
    anyhow::ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "请使用不含凭据和查询参数的 HTTP 或 HTTPS 地址"
    );
    Ok(())
}

fn make_http_client(timeout_secs: u64) -> Result<Client> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent("MyNote-Backup/0.2")
        .build()
        .context("初始化 HTTP 客户端失败")
}

// ============================================================================
// Provider trait & dispatch
// ============================================================================

pub trait BackupProvider {
    fn test_connection(&self) -> Result<String>;
    fn upload(&self, archive_name: &str, data: &[u8]) -> Result<()>;
    fn list(&self) -> Result<Vec<RemoteBackupItem>>;
    fn download(&self, archive_name: &str) -> Result<Vec<u8>>;
    fn delete(&self, archive_name: &str) -> Result<()>;

    fn prune(&self, keep_count: usize, newest: &str) -> Result<usize> {
        if keep_count == 0 {
            return Ok(0);
        }
        let ext = Path::new(newest).extension().and_then(|s| s.to_str());
        let mut items = self.list()?;
        let owner = backup_owner(newest);
        items.retain(|item| backup_owner(&item.name) == owner && is_backup_filename(&item.name));
        if let Some(ext) = ext {
            items.retain(|item| {
                Path::new(&item.name)
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case(ext))
            });
        }
        sort_backups_newest_first(&mut items);
        // Never prune the just-uploaded archive, even if a clock was reset.
        anyhow::ensure!(
            items.iter().any(|item| item.name == newest),
            "列表尚未显示本次快照，未清理历史"
        );
        items.retain(|item| item.name != newest);
        items.dedup_by(|a, b| a.name == b.name);
        let mut removed = 0;
        for item in items.iter().skip(keep_count - 1) {
            self.delete(&item.name)?;
            removed += 1;
        }
        Ok(removed)
    }
}

fn check_write(provider: &dyn BackupProvider, label: &str) -> Result<String> {
    let name = format!(".mynote-probe-{}.tmp", rand::random::<u64>());
    provider.upload(&name, b"MyNote")?;
    provider
        .delete(&name)
        .context("可以写入，但无法清理测试文件，请检查删除权限")?;
    Ok(format!("{label} 连接成功，已验证写入与删除权限"))
}

pub fn build_provider(
    cfg: &BackupConfig,
    vault_root: Option<&Path>,
) -> Result<Box<dyn BackupProvider>> {
    match cfg.provider {
        BackupProviderKind::Local => Ok(Box::new(LocalProvider {
            cfg: cfg.local.clone(),
            vault_root: vault_root.map(|p| p.to_path_buf()),
        })),
        BackupProviderKind::WebDav => Ok(Box::new(WebDavProvider::new(cfg.webdav.clone())?)),
        BackupProviderKind::S3 => Ok(Box::new(S3Provider::new(cfg.s3.clone())?)),
        BackupProviderKind::Cloud => anyhow::bail!("请先登录同步服务"),
        BackupProviderKind::Git => Ok(Box::new(GitProvider::new(cfg.git.clone())?)),
    }
}

pub fn test_backup_connection(cfg: &BackupConfig, vault_root: &Path) -> Result<String> {
    let provider = build_provider(cfg, Some(vault_root))?;
    provider.test_connection()
}

pub fn run_backup(cfg: &BackupConfig, vault_root: &Path, force: bool) -> Result<BackupRunResult> {
    let provider = build_provider(cfg, Some(vault_root))?;
    if !force {
        let fp = compute_vault_fingerprint(vault_root, cfg.include_trash)?;
        if cfg.last_backup_fingerprint.as_deref() == Some(fp.as_str()) {
            return Ok(BackupRunResult::SkippedUnchanged);
        }
    }
    let owner = crate::vault::local_vault_id(vault_root)?;
    let (archive_name, size_bytes, manifest) = if cfg.provider == BackupProviderKind::Local {
        let dir = LocalProvider {
            cfg: cfg.local.clone(),
            vault_root: Some(vault_root.to_owned()),
        }
        .target_path()?;
        fs::create_dir_all(&dir)?;
        let (name, file, manifest) = write_archive(
            vault_root,
            cfg.include_trash,
            tempfile::NamedTempFile::new_in(&dir)?,
        )?;
        let name = scoped_name(&name, &owner)?;
        let size = file.as_file().metadata()?.len();
        file.as_file().sync_all()?;
        file.persist_noclobber(dir.join(&name))?;
        (name, size, manifest)
    } else {
        let (name, bytes, manifest) = create_backup_archive(vault_root, cfg.include_trash)?;
        let name = scoped_name(&name, &owner)?;
        provider.upload(&name, &bytes)?;
        (name, bytes.len() as u64, manifest)
    };
    let (pruned, prune_warning) = match provider.prune(cfg.keep_count, &archive_name) {
        Ok(n) => (n, None),
        Err(e) => (0, Some(e.to_string())),
    };
    Ok(BackupRunResult::Completed {
        archive_name,
        size_bytes,
        file_count: manifest.file_count,
        note_count: manifest.note_count,
        pruned,
        prune_warning,
        fingerprint: manifest.vault_fingerprint,
        timestamp_ms: manifest.created_at_ms,
    })
}

pub fn list_remote_backups(cfg: &BackupConfig) -> Result<Vec<RemoteBackupItem>> {
    let provider = build_provider(cfg, None)?;
    let mut items = provider.list()?;
    sort_backups_newest_first(&mut items);
    Ok(items)
}

pub fn restore_remote_backup(
    cfg: &BackupConfig,
    vault_root: &Path,
    archive_name: &str,
) -> Result<RestoreSummary> {
    restore_backup_archive(&download_backup(cfg, vault_root, archive_name)?, vault_root)
}

pub fn download_backup(cfg: &BackupConfig, root: &Path, name: &str) -> Result<Vec<u8>> {
    anyhow::ensure!(is_backup_filename(name), "非法备份名");
    build_provider(cfg, Some(root))?.download(name)
}

pub fn delete_remote_backup(cfg: &BackupConfig, archive_name: &str) -> Result<()> {
    let provider = build_provider(cfg, None)?;
    anyhow::ensure!(is_backup_filename(archive_name), "非法备份名");
    provider.delete(archive_name)
}

// ============================================================================
// 1. Local Directory Provider
// ============================================================================

struct LocalProvider {
    cfg: LocalBackupConfig,
    vault_root: Option<PathBuf>,
}

impl LocalProvider {
    fn target_path(&self) -> Result<PathBuf> {
        let raw = self.cfg.target_dir.trim();
        if raw.is_empty() {
            return Err(anyhow!("请先选择本地备份目标目录"));
        }
        let target = PathBuf::from(raw);
        if let Some(ref vr) = self.vault_root {
            let vault = vr.canonicalize()?;
            let abs = std::path::absolute(&target)?;
            let ancestor = abs
                .ancestors()
                .find(|p| p.exists())
                .context("找不到备份目录所在磁盘")?;
            anyhow::ensure!(
                !ancestor.canonicalize()?.starts_with(&vault),
                "本地备份目录不能设置在当前笔记库内部"
            );
            if abs.exists() {
                anyhow::ensure!(
                    !abs.canonicalize()?.starts_with(&vault),
                    "本地备份目录不能设置在当前笔记库内部"
                );
            }
        }
        Ok(target)
    }
}

impl BackupProvider for LocalProvider {
    fn test_connection(&self) -> Result<String> {
        let dir = self.target_path()?;
        fs::create_dir_all(&dir).with_context(|| format!("无法创建备份目录：{}", dir.display()))?;
        let mut probe = tempfile::NamedTempFile::new_in(&dir)?;
        probe
            .write_all(b"ok")
            .with_context(|| format!("备份目录不可写：{}", dir.display()))?;
        probe.close()?;
        Ok(format!("本地备份目录可写：{}", dir.display()))
    }

    fn upload(&self, archive_name: &str, data: &[u8]) -> Result<()> {
        let dir = self.target_path()?;
        fs::create_dir_all(&dir)?;
        let dst = dir.join(archive_name);
        write_snapshot(&dst, data)
    }

    fn list(&self) -> Result<Vec<RemoteBackupItem>> {
        let dir = self.target_path()?;
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut items = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            if !is_backup_filename(&name) {
                continue;
            }
            if !entry.file_type()?.is_file() {
                continue;
            }
            let meta = entry.metadata()?;
            if !meta.is_file() {
                continue;
            }
            let mtime = parse_backup_time_from_name(&name).or_else(|| {
                meta.modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
            });
            items.push(RemoteBackupItem {
                name,
                size_bytes: meta.len(),
                modified_ms: mtime,
                remote_id: None,
            });
        }
        sort_backups_newest_first(&mut items);
        Ok(items)
    }

    fn download(&self, archive_name: &str) -> Result<Vec<u8>> {
        if !is_backup_filename(archive_name) || archive_name.contains(['/', '\\']) {
            return Err(anyhow!("非法的备份文件名"));
        }
        let p = self.target_path()?.join(archive_name);
        fs::read(&p).with_context(|| format!("读取备份文件失败：{}", p.display()))
    }

    fn delete(&self, archive_name: &str) -> Result<()> {
        if !is_backup_filename(archive_name) || archive_name.contains(['/', '\\']) {
            return Err(anyhow!("非法的备份文件名"));
        }
        let p = self.target_path()?.join(archive_name);
        if p.exists() {
            fs::remove_file(&p)?;
        }
        Ok(())
    }
}

// ============================================================================
// 2. WebDAV Provider (Jianguoyun, Synology, Alist, Nextcloud, fnOS, etc.)
// ============================================================================

struct WebDavProvider {
    cfg: WebDavBackupConfig,
    client: Client,
}

impl WebDavProvider {
    fn new(cfg: WebDavBackupConfig) -> Result<Self> {
        if cfg.endpoint.trim().is_empty() {
            return Err(anyhow!("请填写 WebDAV 服务器地址"));
        }
        validate_endpoint(&cfg.endpoint)?;
        Ok(Self {
            cfg,
            client: make_http_client(90)?,
        })
    }

    fn base_endpoint(&self) -> String {
        self.cfg.endpoint.trim().trim_end_matches('/').to_string()
    }

    fn remote_segments(&self) -> Vec<String> {
        self.cfg
            .remote_dir
            .replace('\\', "/")
            .split('/')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && *s != "." && *s != "..")
            .map(|s| s.to_string())
            .collect()
    }

    fn dir_url(&self) -> String {
        let base = self.base_endpoint();
        let segs = self.remote_segments();
        if segs.is_empty() {
            format!("{}/", base)
        } else {
            let encoded: Vec<String> = segs.iter().map(|s| url_encode_segment(s)).collect();
            format!("{}/{}/", base, encoded.join("/"))
        }
    }

    fn file_url(&self, name: &str) -> String {
        format!("{}{}", self.dir_url(), url_encode_segment(name))
    }

    fn apply_auth(
        &self,
        req: reqwest::blocking::RequestBuilder,
    ) -> reqwest::blocking::RequestBuilder {
        if !self.cfg.username.trim().is_empty() {
            req.basic_auth(self.cfg.username.trim(), Some(self.cfg.password.as_str()))
        } else {
            req
        }
    }

    fn ensure_remote_dir(&self) -> Result<()> {
        let mkcol = Method::from_bytes(b"MKCOL")?;
        let mut url = self.base_endpoint();
        for seg in self.remote_segments() {
            url.push('/');
            url.push_str(&url_encode_segment(&seg));
            let resp = self
                .apply_auth(self.client.request(mkcol.clone(), &url))
                .send()
                .with_context(|| format!("WebDAV 创建目录请求失败：{}", url))?;
            let status = resp.status().as_u16();
            // 201 Created, 200/204 OK, 301/405 already exists
            if !(status == 201 || status == 200 || status == 204 || status == 301 || status == 405)
            {
                return Err(anyhow!(
                    "WebDAV 创建目录失败（HTTP {}），请检查地址、账号与应用密码",
                    status
                ));
            }
        }
        Ok(())
    }
}

impl BackupProvider for WebDavProvider {
    fn test_connection(&self) -> Result<String> {
        self.ensure_remote_dir()?;
        self.list()?;
        check_write(self, "WebDAV")
    }

    fn upload(&self, archive_name: &str, data: &[u8]) -> Result<()> {
        self.ensure_remote_dir()?;
        let url = self.file_url(archive_name);
        let resp = self
            .apply_auth(
                self.client
                    .put(&url)
                    .header("Content-Type", "application/zip")
                    .body(data.to_vec()),
            )
            .send()
            .with_context(|| format!("WebDAV 上传失败：{}", url))?;
        if !resp.status().is_success() {
            return Err(anyhow!(
                "WebDAV 上传返回错误（HTTP {}）",
                resp.status().as_u16()
            ));
        }
        Ok(())
    }

    fn list(&self) -> Result<Vec<RemoteBackupItem>> {
        let propfind = Method::from_bytes(b"PROPFIND")?;
        let url = self.dir_url();
        let resp = self
            .apply_auth(
                self.client
                    .request(propfind, &url)
                    .header("Depth", "1")
                    .header("Content-Type", "application/xml; charset=utf-8")
                    .body(
                        r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:getcontentlength/><d:getlastmodified/></d:prop></d:propfind>"#,
                    ),
            )
            .send()
            .with_context(|| "获取 WebDAV 备份列表失败")?;
        let status = resp.status().as_u16();
        if status == 404 {
            return Ok(Vec::new());
        }
        if !(resp.status().is_success() || status == 207) {
            return Err(anyhow!("获取 WebDAV 备份列表失败（HTTP {}）", status));
        }
        let xml = resp.text()?;
        let mut items = parse_webdav_propfind_xml(&xml)?;
        sort_backups_newest_first(&mut items);
        Ok(items)
    }

    fn download(&self, archive_name: &str) -> Result<Vec<u8>> {
        let url = self.file_url(archive_name);
        let resp = self
            .apply_auth(self.client.get(&url))
            .send()
            .with_context(|| "WebDAV 下载备份失败")?;
        if !resp.status().is_success() {
            return Err(anyhow!(
                "WebDAV 下载返回错误（HTTP {}）",
                resp.status().as_u16()
            ));
        }
        Ok(resp.bytes()?.to_vec())
    }

    fn delete(&self, archive_name: &str) -> Result<()> {
        let url = self.file_url(archive_name);
        let resp = self
            .apply_auth(self.client.delete(&url))
            .send()
            .with_context(|| "WebDAV 删除备份失败")?;
        let st = resp.status().as_u16();
        if !(resp.status().is_success() || st == 404) {
            return Err(anyhow!("WebDAV 删除失败（HTTP {}）", st));
        }
        Ok(())
    }
}

fn parse_webdav_propfind_xml(xml: &str) -> Result<Vec<RemoteBackupItem>> {
    let mut items = Vec::new();
    let doc = roxmltree::Document::parse(xml).context("无法解析备份列表")?;
    anyhow::ensure!(
        doc.root_element().has_tag_name("multistatus"),
        "服务器未返回有效的备份列表"
    );
    for block in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("response"))
    {
        let Some(href) = xml_text(block, "href") else {
            continue;
        };
        if href.ends_with('/') {
            continue;
        }
        let raw_seg = href
            .trim()
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("");
        let name = url_decode_segment(raw_seg);
        if !is_backup_filename(&name) {
            continue;
        }
        let size_bytes = xml_text(block, "getcontentlength")
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);
        let modified_ms = parse_backup_time_from_name(&name).or_else(|| {
            xml_text(block, "getlastmodified")
                .and_then(|s| jiff::fmt::rfc2822::parse(s.trim()).ok())
                .map(|dt| dt.timestamp().as_millisecond())
        });
        items.push(RemoteBackupItem {
            name,
            size_bytes,
            modified_ms,
            remote_id: None,
        });
    }
    Ok(items)
}

// ============================================================================
// 3. S3-Compatible Provider (Cloudflare R2, Aliyun OSS, Tencent COS, MinIO, AWS S3)
// ============================================================================

struct S3Provider {
    cfg: S3BackupConfig,
    client: Client,
}

impl S3Provider {
    fn new(mut cfg: S3BackupConfig) -> Result<Self> {
        if cfg.endpoint.trim().is_empty()
            || cfg.bucket.trim().is_empty()
            || cfg.access_key_id.trim().is_empty()
            || cfg.secret_access_key.trim().is_empty()
        {
            return Err(anyhow!(
                "请完整填写 S3 Endpoint、Bucket、Access Key 与 Secret Key"
            ));
        }
        if !cfg.endpoint.contains("://") {
            cfg.endpoint = format!("https://{}", cfg.endpoint.trim());
        }
        anyhow::ensure!(
            cfg.bucket
                .trim()
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
                && !matches!(cfg.bucket.trim(), "." | ".."),
            "存储桶名称无效"
        );
        anyhow::ensure!(
            !cfg.prefix
                .split(['/', '\\'])
                .any(|s| matches!(s, "." | "..")),
            "S3 目录前缀无效"
        );
        validate_endpoint(&cfg.endpoint)?;
        Ok(Self {
            cfg,
            client: make_http_client(90)?,
        })
    }

    fn normalized_prefix(&self) -> String {
        let p = self
            .cfg
            .prefix
            .replace('\\', "/")
            .trim()
            .trim_matches('/')
            .to_string();
        if p.is_empty() {
            String::new()
        } else {
            format!("{}/", p)
        }
    }

    fn object_key(&self, archive_name: &str) -> String {
        format!("{}{}", self.normalized_prefix(), archive_name)
    }

    /// Computes `(full_url, host_header, canonical_uri)` for either path-style or virtual-hosted-style S3.
    fn resolve_target(&self, key: Option<&str>) -> Result<(String, String, String)> {
        let raw = self.cfg.endpoint.trim();
        let with_scheme = if raw.contains("://") {
            raw.to_string()
        } else {
            format!("https://{raw}")
        };
        let parsed = reqwest::Url::parse(&with_scheme).context("无效的 S3 Endpoint 地址")?;
        let scheme = parsed.scheme().to_ascii_lowercase();
        let host_str = parsed.host_str().context("无效的 S3 Endpoint 地址")?;
        let host_port = match parsed.port() {
            Some(p) => format!("{}:{}", host_str, p),
            None => host_str.to_string(),
        };
        let base_path = parsed.path().trim_end_matches('/');

        let bucket = self.cfg.bucket.trim();
        let encoded_key = key.map(|k| {
            k.split('/')
                .filter(|s| !s.is_empty())
                .map(aws_uri_encode)
                .collect::<Vec<_>>()
                .join("/")
        });

        let (host, canonical_uri) = if self.cfg.path_style {
            let mut uri = format!("{}/{}", base_path, aws_uri_encode(bucket));
            if let Some(ek) = encoded_key {
                if !ek.is_empty() {
                    uri.push('/');
                    uri.push_str(&ek);
                }
            } else {
                uri.push('/');
            }
            (host_port, uri)
        } else {
            let vhost = format!("{}.{}", bucket, host_port);
            let uri = match encoded_key {
                Some(ek) if !ek.is_empty() => format!("{}/{}", base_path, ek),
                _ => {
                    if base_path.is_empty() {
                        "/".to_string()
                    } else {
                        format!("{}/", base_path)
                    }
                }
            };
            (vhost, uri)
        };

        let full_url = format!("{}://{}{}", scheme, host, canonical_uri);
        Ok((full_url, host, canonical_uri))
    }

    fn signed_send(
        &self,
        method: Method,
        key: Option<&str>,
        query: &[(&str, &str)],
        body: Vec<u8>,
        content_type: Option<&str>,
    ) -> Result<reqwest::blocking::Response> {
        let (base_url, host, canonical_uri) = self.resolve_target(key)?;

        let mut sorted_q: Vec<(String, String)> = query
            .iter()
            .map(|(k, v)| (aws_uri_encode(k), aws_uri_encode(v)))
            .collect();
        sorted_q.sort();
        let canonical_qs = sorted_q
            .iter()
            .map(|(k, v)| format!("{}={}", k, v))
            .collect::<Vec<_>>()
            .join("&");

        let full_url = if canonical_qs.is_empty() {
            base_url
        } else {
            format!("{}?{}", base_url, canonical_qs)
        };

        let now = jiff::Timestamp::now();
        let amz_date = now.strftime("%Y%m%dT%H%M%SZ").to_string();
        let date_stamp = now.strftime("%Y%m%d").to_string();
        let payload_hash = hex_encode(&Sha256::digest(&body));
        let region = if self.cfg.region.trim().is_empty() {
            "auto"
        } else {
            self.cfg.region.trim()
        };

        let canonical_headers = format!(
            "host:{}\nx-amz-content-sha256:{}\nx-amz-date:{}\n",
            host, payload_hash, amz_date
        );
        let signed_headers = "host;x-amz-content-sha256;x-amz-date";
        let canonical_request = format!(
            "{}\n{}\n{}\n{}\n{}\n{}",
            method.as_str(),
            canonical_uri,
            canonical_qs,
            canonical_headers,
            signed_headers,
            payload_hash
        );
        let canonical_req_hash = hex_encode(&Sha256::digest(canonical_request.as_bytes()));
        let scope = format!("{}/{}/s3/aws4_request", date_stamp, region);
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{}\n{}\n{}",
            amz_date, scope, canonical_req_hash
        );

        let k_date = hmac_sha256(
            format!("AWS4{}", self.cfg.secret_access_key.trim()).as_bytes(),
            date_stamp.as_bytes(),
        )?;
        let k_region = hmac_sha256(&k_date, region.as_bytes())?;
        let k_service = hmac_sha256(&k_region, b"s3")?;
        let k_signing = hmac_sha256(&k_service, b"aws4_request")?;
        let signature = hex_encode(&hmac_sha256(&k_signing, string_to_sign.as_bytes())?);

        let auth_header = format!(
            "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}",
            self.cfg.access_key_id.trim(),
            scope,
            signed_headers,
            signature
        );

        let mut req = self
            .client
            .request(method, &full_url)
            .header("Host", &host)
            .header("x-amz-content-sha256", &payload_hash)
            .header("x-amz-date", &amz_date)
            .header("Authorization", auth_header);
        if let Some(ct) = content_type {
            req = req.header("Content-Type", ct);
        }
        if !body.is_empty() {
            req = req.body(body);
        }
        req.send()
            .with_context(|| format!("S3 请求失败：{}", full_url))
    }
}

impl BackupProvider for S3Provider {
    fn test_connection(&self) -> Result<String> {
        let prefix = self.normalized_prefix();
        let resp = self.signed_send(
            Method::GET,
            None,
            &[("list-type", "2"), ("max-keys", "1"), ("prefix", &prefix)],
            Vec::new(),
            None,
        )?;
        if resp.status().is_success() {
            check_write(self, "S3")
        } else {
            let st = resp.status().as_u16();
            let body = resp.text().unwrap_or_default();
            let code = extract_xml_tag_text(&body, "Code").unwrap_or_default();
            Err(anyhow!(
                "S3 连接失败（HTTP {}{}），请检查 Endpoint、Region、访问方式与密钥",
                st,
                if code.is_empty() {
                    String::new()
                } else {
                    format!(": {}", code)
                }
            ))
        }
    }

    fn upload(&self, archive_name: &str, data: &[u8]) -> Result<()> {
        let key = self.object_key(archive_name);
        let resp = self.signed_send(
            Method::PUT,
            Some(&key),
            &[],
            data.to_vec(),
            Some("application/zip"),
        )?;
        if !resp.status().is_success() {
            let st = resp.status().as_u16();
            let body = resp.text().unwrap_or_default();
            let code = extract_xml_tag_text(&body, "Code").unwrap_or_default();
            return Err(anyhow!("S3 上传失败（HTTP {} {}）", st, code));
        }
        Ok(())
    }

    fn list(&self) -> Result<Vec<RemoteBackupItem>> {
        let prefix = self.normalized_prefix();
        let mut items = Vec::new();
        let mut token = String::new();
        for _ in 0..1000 {
            let mut query = vec![("list-type", "2"), ("prefix", prefix.as_str())];
            if !token.is_empty() {
                query.push(("continuation-token", &token));
            }
            let resp = self.signed_send(Method::GET, None, &query, Vec::new(), None)?;
            anyhow::ensure!(
                resp.status().is_success(),
                "获取 S3 备份列表失败（HTTP {}）",
                resp.status()
            );
            let xml = resp.text()?;
            items.extend(parse_s3_list_xml(&xml, &prefix)?);
            if extract_xml_tag_text(&xml, "IsTruncated").as_deref() != Some("true") {
                break;
            }
            let next = extract_xml_tag_text(&xml, "NextContinuationToken")
                .context("S3 分页响应缺少令牌")?;
            anyhow::ensure!(!next.is_empty() && next != token, "S3 分页响应无效");
            token = next;
        }
        sort_backups_newest_first(&mut items);
        Ok(items)
    }

    fn download(&self, archive_name: &str) -> Result<Vec<u8>> {
        let key = self.object_key(archive_name);
        let resp = self.signed_send(Method::GET, Some(&key), &[], Vec::new(), None)?;
        if !resp.status().is_success() {
            return Err(anyhow!(
                "S3 下载备份失败（HTTP {}）",
                resp.status().as_u16()
            ));
        }
        Ok(resp.bytes()?.to_vec())
    }

    fn delete(&self, archive_name: &str) -> Result<()> {
        let key = self.object_key(archive_name);
        let resp = self.signed_send(Method::DELETE, Some(&key), &[], Vec::new(), None)?;
        let st = resp.status().as_u16();
        if !(resp.status().is_success() || st == 404) {
            return Err(anyhow!("S3 删除备份失败（HTTP {}）", st));
        }
        Ok(())
    }
}

fn parse_s3_list_xml(xml: &str, prefix: &str) -> Result<Vec<RemoteBackupItem>> {
    let mut items = Vec::new();
    let doc = roxmltree::Document::parse(xml).context("无法解析备份列表")?;
    anyhow::ensure!(
        doc.root_element().has_tag_name("ListBucketResult"),
        "服务器未返回有效的备份列表"
    );
    for block in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("Contents"))
    {
        let Some(key) = xml_text(block, "Key") else {
            continue;
        };
        let Some(rel) = key.strip_prefix(prefix) else {
            continue;
        };
        if rel.contains('/') || !is_backup_filename(rel) {
            continue;
        }
        let size_bytes = xml_text(block, "Size")
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);
        let modified_ms = parse_backup_time_from_name(rel).or_else(|| {
            xml_text(block, "LastModified")
                .and_then(|s| s.trim().parse::<jiff::Timestamp>().ok())
                .map(|dt| dt.as_millisecond())
        });
        items.push(RemoteBackupItem {
            name: rel.to_string(),
            size_bytes,
            modified_ms,
            remote_id: Some(key.trim().to_string()),
        });
    }
    Ok(items)
}

// ============================================================================
// 4. Git REST API Provider (GitHub & Gitee — Zero local `git` CLI needed)
// ============================================================================

struct GitProvider {
    cfg: GitBackupConfig,
    client: Client,
    base: String,
}

#[derive(Deserialize)]
struct GitContentEntry {
    name: String,
    #[serde(default)]
    size: u64,
    sha: String,
    #[serde(rename = "type", default)]
    kind: String,
}

impl GitProvider {
    fn new(cfg: GitBackupConfig) -> Result<Self> {
        let repo = cfg.repo.trim().trim_matches('/');
        anyhow::ensure!(
            repo.split('/').count() == 2
                && repo.split('/').all(|s| !matches!(s, "" | "." | "..")
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))),
            "仓库名应为 用户名/仓库名"
        );
        anyhow::ensure!(!cfg.token.trim().is_empty(), "请填写 Token");
        anyhow::ensure!(
            !cfg.remote_dir
                .replace('\\', "/")
                .split('/')
                .any(|s| matches!(s, "." | "..")),
            "仓库目录无效"
        );
        let api = match cfg.host {
            GitHostKind::GitHub => "https://api.github.com",
            GitHostKind::Gitee => "https://gitee.com/api/v5",
        };
        Ok(Self {
            base: format!("{api}/repos/{repo}"),
            cfg,
            client: make_http_client(120)?,
        })
    }

    fn branch(&self) -> &str {
        match self.cfg.branch.trim() {
            "" => "main",
            v => v,
        }
    }

    fn contents(&self, name: &str) -> String {
        let mut url = format!("{}/contents", self.base);
        for part in self
            .cfg
            .remote_dir
            .trim()
            .split(['/', '\\'])
            .chain([name])
            .filter(|s| !s.is_empty())
        {
            url.push('/');
            url.push_str(&url_encode_segment(part));
        }
        if self.cfg.host == GitHostKind::Gitee
            && self.cfg.remote_dir.trim_matches('/').is_empty()
            && name.is_empty()
        {
            url.push('/');
        }
        url
    }

    fn send(
        &self,
        method: Method,
        url: &str,
        mut payload: Option<serde_json::Value>,
        raw: bool,
    ) -> Result<reqwest::blocking::Response> {
        let mut req = self.client.request(method, url);
        let token = self.cfg.token.trim();
        match self.cfg.host {
            GitHostKind::GitHub => {
                req = req.bearer_auth(token).header(
                    "Accept",
                    if raw {
                        "application/vnd.github.raw+json"
                    } else {
                        "application/vnd.github+json"
                    },
                );
            }
            GitHostKind::Gitee => {
                if let Some(data) = payload.as_mut() {
                    data["access_token"] = token.into();
                } else {
                    req = req.query(&[("access_token", token)]);
                }
            }
        }
        if let Some(data) = payload {
            req = req.json(&data);
        }
        req.send()
            .map_err(|e| e.without_url())
            .with_context(|| format!("{} 请求失败", self.cfg.host.label()))
    }

    fn read_contents(&self, name: &str, raw: bool) -> Result<reqwest::blocking::Response> {
        let url = format!(
            "{}?ref={}",
            self.contents(name),
            url_encode_segment(self.branch())
        );
        self.send(Method::GET, &url, None, raw)
    }

    fn file_sha(&self, name: &str) -> Result<String> {
        let response = self.read_contents(name, false)?;
        if response.status().is_success() {
            let entry: GitContentEntry = response.json().context("无法解析文件信息")?;
            anyhow::ensure!(
                entry.name == name
                    && !entry.sha.is_empty()
                    && entry.sha.bytes().all(|b| b.is_ascii_hexdigit()),
                "快照信息无效"
            );
            return Ok(entry.sha);
        }
        // GitHub Contents API returns 403 too_large for files > 1 MB; fall back to directory listing.
        let status = response.status();
        if let Ok(items) = self.list()
            && let Some(sha) = items
                .into_iter()
                .find(|it| it.name == name)
                .and_then(|it| it.remote_id)
            && !sha.is_empty()
            && sha.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Ok(sha);
        }
        Err(anyhow!("查询快照失败（HTTP {}）", status))
    }
}

impl BackupProvider for GitProvider {
    fn test_connection(&self) -> Result<String> {
        let resp = self.send(Method::GET, &self.base, None, false)?;
        anyhow::ensure!(
            resp.status().is_success(),
            "仓库访问失败（HTTP {}），请检查仓库名与 Token",
            resp.status()
        );
        let info: serde_json::Value = resp.json().context("无法解析仓库信息")?;
        anyhow::ensure!(info["private"] == true, "为保护笔记，请使用私有仓库");
        let push = info["permissions"]["push"].as_bool();
        anyhow::ensure!(
            push != Some(false) && info["archived"] != true,
            "没有仓库写入权限或仓库已归档"
        );
        Ok(format!(
            "{} 私有仓库可访问，{}",
            self.cfg.host.label(),
            if push == Some(true) {
                "仓库报告可写"
            } else {
                "实际写入权限将在首次备份时验证"
            }
        ))
    }

    fn upload(&self, name: &str, data: &[u8]) -> Result<()> {
        self.test_connection()?;
        let method = if self.cfg.host == GitHostKind::GitHub {
            Method::PUT
        } else {
            Method::POST
        };
        let payload = serde_json::json!({"message":format!("MyNote backup {name}"),"content":B64.encode(data),"branch":self.branch()});
        let resp = self.send(method, &self.contents(name), Some(payload), false)?;
        anyhow::ensure!(
            resp.status().is_success(),
            "{} 上传失败（HTTP {}），请检查写入权限、分支和文件大小",
            self.cfg.host.label(),
            resp.status()
        );
        Ok(())
    }

    fn list(&self) -> Result<Vec<RemoteBackupItem>> {
        let resp = self.read_contents("", false)?;
        if resp.status().as_u16() == 404 {
            return Ok(vec![]);
        }
        anyhow::ensure!(
            resp.status().is_success(),
            "查询仓库失败（HTTP {}）",
            resp.status()
        );
        let value: serde_json::Value = resp.json().context("无法解析仓库目录")?;
        if value.is_object() && value.as_object().is_some_and(|m| m.is_empty()) {
            return Ok(vec![]);
        }
        let entries: Vec<GitContentEntry> =
            serde_json::from_value(value).context("无法解析仓库目录")?;
        Ok(entries
            .into_iter()
            .filter(|e| (e.kind.is_empty() || e.kind == "file") && is_backup_filename(&e.name))
            .map(|e| RemoteBackupItem {
                modified_ms: parse_backup_time_from_name(&e.name),
                name: e.name,
                size_bytes: e.size,
                remote_id: Some(e.sha),
            })
            .collect())
    }

    fn download(&self, name: &str) -> Result<Vec<u8>> {
        let github = self.cfg.host == GitHostKind::GitHub;
        let resp = if github {
            self.read_contents(name, true)?
        } else {
            self.send(
                Method::GET,
                &format!("{}/git/blobs/{}", self.base, self.file_sha(name)?),
                None,
                false,
            )?
        };
        anyhow::ensure!(
            resp.status().is_success(),
            "下载快照失败（HTTP {}）",
            resp.status()
        );
        if github {
            return Ok(resp.bytes()?.to_vec());
        }
        let data: serde_json::Value = resp.json().context("无法解析 Gitee 文件")?;
        let content = data["content"].as_str().context("Gitee 文件内容为空")?;
        B64.decode(content.split_whitespace().collect::<String>())
            .context("解码 Gitee 文件失败")
    }

    fn delete(&self, name: &str) -> Result<()> {
        let sha = self.file_sha(name)?;
        let msg = format!("Prune MyNote backup {name}");
        let resp = if self.cfg.host == GitHostKind::Gitee {
            let url = format!(
                "{}?sha={}&message={}&branch={}",
                self.contents(name),
                url_encode_segment(&sha),
                url_encode_segment(&msg),
                url_encode_segment(self.branch())
            );
            self.send(Method::DELETE, &url, None, false)?
        } else {
            let payload = serde_json::json!({"message":msg,"sha":sha,"branch":self.branch()});
            self.send(Method::DELETE, &self.contents(name), Some(payload), false)?
        };
        anyhow::ensure!(
            resp.status().is_success(),
            "删除快照失败（HTTP {}）",
            resp.status()
        );
        Ok(())
    }
}

// ============================================================================
// Crypto / Encoding / Lightweight XML helpers
// ============================================================================

fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key)
        .map_err(|_| anyhow!("HMAC initialization failed"))?;
    mac.update(data);
    Ok(mac.finalize().into_bytes().to_vec())
}

fn hex_encode(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0f) as usize] as char);
    }
    out
}

fn url_encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", b));
            }
        }
    }
    out
}

fn aws_uri_encode(s: &str) -> String {
    url_encode_segment(s)
}

fn url_decode_segment(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex_str, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn xml_text(node: roxmltree::Node<'_, '_>, tag: &str) -> Option<String> {
    node.descendants()
        .find(|n| n.has_tag_name(tag))?
        .text()
        .map(str::to_owned)
}
fn extract_xml_tag_text(xml: &str, tag: &str) -> Option<String> {
    xml_text(roxmltree::Document::parse(xml).ok()?.root_element(), tag)
}

/// Formats byte counts cleanly for UI display (e.g., `"42.5 KB"`, `"1.8 MB"`).
pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{} B", bytes)
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod integration_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CreateNoteInput, Vault};

    #[test]
    fn legacy_and_nanosecond_backup_names_keep_local_time() {
        let old = parse_backup_time_from_name("mynote-backup-20240229-123456.zip").unwrap();
        let precise =
            parse_backup_time_from_name("mynote-backup-20240229-123456-012345678.mnbak").unwrap();
        assert_eq!(precise, old + 12);
        let local = crate::clock::local_at(precise).unwrap();
        assert_eq!(
            local.strftime("%Y%m%d-%H%M%S-%9f").to_string(),
            "20240229-123456-012000000"
        );
        assert!(parse_backup_time_from_name("mynote-backup-20230229-123456.zip").is_none());
        assert_eq!(
            jiff::Timestamp::UNIX_EPOCH
                .strftime("%Y%m%dT%H%M%SZ")
                .to_string(),
            "19700101T000000Z"
        );
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "mynote_backup_test_{}_{}",
            tag,
            jiff::Timestamp::now().as_nanosecond()
        ));
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn test_local_backup_create_list_prune_and_restore_roundtrip() {
        let vault_dir = tmp_dir("vault");
        let backup_dir = tmp_dir("dest");

        let vault = Vault::open(vault_dir.clone()).unwrap();
        let n1 = vault
            .create_note(CreateNoteInput {
                title: Some("重要笔记".into()),
                body: Some("# 内容\n- 备份测试".into()),
                folder: Some("工作".into()),
                ..Default::default()
            })
            .unwrap();
        let asset_rel = vault.save_asset("img.png", b"PNGDATA123").unwrap();

        let mut cfg = BackupConfig {
            local: LocalBackupConfig {
                target_dir: backup_dir.to_string_lossy().to_string(),
            },
            keep_count: 2,
            ..Default::default()
        };

        // Test connection
        assert!(test_backup_connection(&cfg, &vault_dir).is_ok());

        // First backup runs
        let res1 = run_backup(&cfg, &vault_dir, true).unwrap();
        let (archive_name, fp) = match res1 {
            BackupRunResult::Completed {
                archive_name,
                fingerprint,
                note_count,
                ..
            } => {
                assert!(note_count >= 1);
                (archive_name, fingerprint)
            }
            BackupRunResult::SkippedUnchanged => panic!("expected completed backup"),
        };

        // Unchanged auto-backup skips
        cfg.last_backup_fingerprint = Some(fp);
        let skipped = run_backup(&cfg, &vault_dir, false).unwrap();
        assert!(matches!(skipped, BackupRunResult::SkippedUnchanged));

        // List shows the backup
        let items = list_remote_backups(&cfg).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, archive_name);

        // Corrupt / delete note from vault, then restore from backup!
        vault.delete_note(&n1.id).unwrap();
        assert!(vault.get_note(&n1.id).is_err());

        let summary = restore_with_rollback(
            &fs::read(backup_dir.join(&archive_name)).unwrap(),
            &vault_dir,
            &backup_dir.join("rollback"),
        )
        .unwrap();
        assert!(summary.restored_files >= 2);
        let restored = vault.get_note(&n1.id).unwrap();
        assert_eq!(restored.title, "重要笔记");
        assert_eq!(restored.body, "# 内容\n- 备份测试");
        assert_eq!(fs::read(vault_dir.join(&asset_rel)).unwrap(), b"PNGDATA123");

        // Reject backup dir inside vault
        cfg.local.target_dir = vault_dir.join("nested").to_string_lossy().to_string();
        fs::create_dir_all(vault_dir.join("nested")).unwrap();
        assert!(test_backup_connection(&cfg, &vault_dir).is_err());

        let _ = fs::remove_dir_all(&vault_dir);
        let _ = fs::remove_dir_all(&backup_dir);
    }

    #[test]
    fn test_xml_parsers_for_webdav_and_s3() {
        let dav_xml = r#"<?xml version="1.0" encoding="utf-8"?>
        <D:multistatus xmlns:D="DAV:">
          <D:response>
            <D:href>/dav/MyNoteBackups/mynote-backup-20261213-080000.zip</D:href>
            <D:propstat><D:prop>
              <D:getcontentlength>4096</D:getcontentlength>
              <D:getlastmodified>Sun, 13 Dec 2026 00:00:00 GMT</D:getlastmodified>
            </D:prop></D:propstat>
          </D:response>
          <D:response>
            <D:href>/dav/MyNoteBackups/other.txt</D:href>
          </D:response>
        </D:multistatus>"#;
        let dav_items = parse_webdav_propfind_xml(dav_xml).unwrap();
        assert_eq!(dav_items.len(), 1);
        assert_eq!(dav_items[0].name, "mynote-backup-20261213-080000.zip");
        assert_eq!(dav_items[0].size_bytes, 4096);

        let s3_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
          <Contents>
            <Key>MyNoteBackups/mynote-backup-20261213-081500.zip</Key>
            <LastModified>2026-12-13T00:15:00.000Z</LastModified>
            <Size>8192</Size>
          </Contents>
          <Contents>
            <Key>MyNoteBackups/sub/mynote-backup-20261213-081500.zip</Key>
            <Size>100</Size>
          </Contents>
        </ListBucketResult>"#;
        let s3_items = parse_s3_list_xml(s3_xml, "MyNoteBackups/").unwrap();
        assert_eq!(s3_items.len(), 1);
        assert_eq!(s3_items[0].name, "mynote-backup-20261213-081500.zip");
        assert_eq!(s3_items[0].size_bytes, 8192);
    }

    #[test]
    fn test_zip_slip_rejection() {
        assert!(validate_archive_rel_path("../evil.md").is_err());
        assert!(validate_archive_rel_path("/etc/passwd").is_err());
        assert!(validate_archive_rel_path("a/b/../../c.md").is_err());
        assert_eq!(
            validate_archive_rel_path("收件箱/hello.md").unwrap(),
            PathBuf::from("收件箱/hello.md")
        );
    }
}
