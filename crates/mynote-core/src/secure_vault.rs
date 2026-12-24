//! Virtual file tree. Only authenticated ciphertext and a wrapped header are persisted.
//! A new immutable blob is written before the atomic index swap, so a failed swap
//! leaves the old tree readable. Paths are only ever interpreted inside the tree.
use crate::{
    Vault,
    key_manager::{Header, KeyManager, VaultMode, id, valid_id},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};
use zeroize::Zeroizing;

pub type Tree = BTreeMap<String, Option<Vec<u8>>>;
pub fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    let mut f = tempfile::NamedTempFile::new_in(path.parent().context("路径无效")?)?;
    f.write_all(data)?;
    f.as_file().sync_all()?;
    f.persist(path)?;
    Ok(())
}
pub fn path_ok(s: &str) -> Result<()> {
    ensure!(
        s.len() < 4096
            && !s.contains(['\\', ':', '\0'])
            && s.split('/').all(|p| !p.is_empty()
                && !p.ends_with(['.', ' '])
                && !matches!(
                    p.to_ascii_lowercase().as_str(),
                    ".mynote" | ".git" | "vault.meta" | "index.enc" | "node_modules"
                )),
        "不安全的笔记路径"
    );
    Ok(())
}
pub fn header(root: &Path) -> Result<Header> {
    Ok(serde_json::from_slice(&fs::read(root.join("vault.meta"))?)?)
}
pub fn is_secure(root: &Path) -> bool {
    root.join("vault.meta").exists() || root.join("index.enc").exists()
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    blob: Option<String>,
    tag: String,
}
type Index = BTreeMap<String, Entry>;
pub(crate) struct SecureStore {
    pub keys: KeyManager,
    entries: Index,
    root: PathBuf,
}
fn folder(p: &str) -> &'static str {
    if p.starts_with("assets/") {
        "assets"
    } else if p.starts_with(".trash/") {
        "trash"
    } else {
        "objects"
    }
}
fn blob_path(root: &Path, b: &str) -> Result<PathBuf> {
    let (kind, num) = b.split_once('/').context("无效对象")?;
    ensure!(
        matches!(kind, "assets" | "objects" | "trash") && valid_id(num),
        "对象标识无效"
    );
    Ok(root.join(kind).join(format!("{num}.enc")))
}
impl SecureStore {
    fn load(root: &Path, keys: KeyManager) -> Result<Self> {
        ensure!(
            keys.header.mode == VaultMode::Secure && header(root)? == keys.header,
            "库类型或密钥不匹配"
        );
        let entries: Index = serde_json::from_slice(&keys.open(
            "index",
            "tree",
            &fs::read(root.join("index.enc"))?,
        )?)?;
        for path in entries.keys() {
            path_ok(path)?;
        }
        Ok(Self {
            keys,
            entries,
            root: root.into(),
        })
    }
    fn read(&self, p: &str) -> Result<Vec<u8>> {
        let e = self.entries.get(p).context("文件不存在")?;
        let b = e.blob.as_deref().context("目录不能作为文件打开")?;
        let bytes = self
            .keys
            .open("file", b, &fs::read(blob_path(&self.root, b)?)?)?;
        ensure!(self.keys.fingerprint(&bytes) == e.tag, "文件摘要不符");
        Ok(bytes.to_vec())
    }
    fn persist(&mut self, entries: Index) -> Result<()> {
        let json = Zeroizing::new(serde_json::to_vec(&entries)?);
        atomic(
            &self.root.join("index.enc"),
            &self.keys.seal("index", "tree", &json)?,
        )?;
        let previous = std::mem::replace(&mut self.entries, entries);
        let live = self
            .entries
            .values()
            .filter_map(|e| e.blob.as_deref())
            .collect::<std::collections::HashSet<_>>();
        for b in previous.values().filter_map(|e| e.blob.as_deref()) {
            if !live.contains(b)
                && let Ok(path) = blob_path(&self.root, b)
            {
                let _ = fs::remove_file(path);
            }
        }
        Ok(())
    }
    fn put(&self, entries: &mut Index, p: &str, data: Option<&[u8]>) -> Result<()> {
        path_ok(p)?;
        for (i, _) in p.match_indices('/') {
            ensure!(
                entries
                    .entry(p[..i].into())
                    .or_insert_with(|| Entry {
                        blob: None,
                        tag: String::new()
                    })
                    .blob
                    .is_none(),
                "父路径不是目录"
            );
        }
        ensure!(
            entries
                .get(p)
                .is_none_or(|x| x.blob.is_none() == data.is_none()),
            "文件与目录冲突"
        );
        let entry = if let Some(data) = data {
            let tag = self.keys.fingerprint(data);
            if entries.get(p).is_some_and(|e| e.tag == tag) {
                return Ok(());
            }
            let b = format!("{}/{}", folder(p), id());
            atomic(
                &blob_path(&self.root, &b)?,
                &self.keys.seal("file", &b, data)?,
            )?;
            Entry { blob: Some(b), tag }
        } else {
            Entry {
                blob: None,
                tag: String::new(),
            }
        };
        entries.insert(p.into(), entry);
        Ok(())
    }
    pub(crate) fn markdown(&self, trash: bool) -> Result<Vec<(String, String)>> {
        self.entries
            .iter()
            .filter(|(p, e)| {
                e.blob.is_some()
                    && p.starts_with(".trash/") == trash
                    && !p.starts_with("assets/")
                    && p.to_ascii_lowercase().ends_with(".md")
            })
            .map(|(p, _)| Ok((p.clone(), String::from_utf8(self.read(p)?)?)))
            .collect()
    }
    pub(crate) fn edit_markdown(
        &mut self,
        mut edit: impl FnMut(&str) -> Option<String>,
    ) -> Result<usize> {
        let mut next = self.entries.clone();
        let mut count = 0;
        for (path, raw) in self.markdown(false)? {
            if let Some(new) = edit(&raw) {
                self.put(&mut next, &path, Some(new.as_bytes()))?;
                count += 1;
            }
        }
        if count > 0 {
            self.persist(next)?;
        }
        Ok(count)
    }
    fn export(&self) -> Result<Tree> {
        self.entries
            .iter()
            .map(|(p, e)| {
                Ok((
                    p.clone(),
                    if e.blob.is_some() {
                        Some(self.read(p)?)
                    } else {
                        None
                    },
                ))
            })
            .collect()
    }
    fn replace(&mut self, tree: &Tree) -> Result<()> {
        let mut next = self.entries.clone();
        next.retain(|p, e| {
            tree.get(p)
                .is_some_and(|data| data.is_none() == e.blob.is_none())
        });
        for (p, data) in tree {
            self.put(&mut next, p, data.as_deref())?;
        }
        self.persist(next)
    }
}
impl Vault {
    pub fn secure(&self) -> bool {
        self.secure.is_some()
    }
    pub fn locked(&self) -> bool {
        self.secure
            .as_ref()
            .is_some_and(|m| m.lock().map_or(true, |x| x.is_none()))
    }
    pub fn lock(&self) {
        if let Some(m) = &self.secure {
            let mut store = m.lock().unwrap_or_else(|e| e.into_inner());
            *store = None;
            self.locations.lock().unwrap().clear();
        }
    }
    pub fn open_cache(path: &Path, mut keys: KeyManager) -> Result<Self> {
        if !is_secure(path) {
            return Self::create_secure(path, keys, &Tree::new());
        }
        let cached = header(path)?;
        keys.check_header(&cached)?;
        let latest = keys.header.clone();
        ensure!(
            latest.generation >= cached.generation,
            "云端版本过旧，已保留本机缓存"
        );
        keys.header = cached;
        let next = Self::open(path.to_path_buf())?;
        let update = keys.header != latest;
        *next
            .secure
            .as_ref()
            .context("缓存格式错误")?
            .lock()
            .unwrap() = Some(SecureStore::load(path, keys)?);
        if update {
            next.adopt_header(latest)?;
        }
        Ok(next)
    }
    pub fn unlock(&self, pass: &str) -> Result<()> {
        let keys = header(&self.root)?.unlock(pass)?;
        *self.secure.as_ref().context("不是安全库")?.lock().unwrap() =
            Some(SecureStore::load(&self.root, keys)?);
        Ok(())
    }
    pub(crate) fn with_store<T>(&self, f: impl FnOnce(&mut SecureStore) -> Result<T>) -> Result<T> {
        let mut guard = self
            .secure
            .as_ref()
            .context("不是安全库")?
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        f(guard.as_mut().context("VAULT_LOCKED")?)
    }
    pub fn with_keys<T>(&self, f: impl FnOnce(&KeyManager) -> Result<T>) -> Result<T> {
        self.with_store(|s| f(&s.keys))
    }
    pub fn adopt_header(&self, h: Header) -> Result<()> {
        self.with_store(|store| {
            store.keys.check_header(&h)?;
            ensure!(
                store.keys.header.generation < h.generation,
                "拒绝回退密钥封装"
            );
            atomic(&self.root.join("vault.meta"), &serde_json::to_vec(&h)?)?;
            store.keys.header = h;
            Ok(())
        })
    }
    pub fn rewrap(
        &self,
        old: &str,
        new: &str,
        recover: bool,
        rotate_code: bool,
    ) -> Result<Option<String>> {
        ensure!(!recover || !new.is_empty(), "恢复时必须设置新主密码");
        let mut guard = self.secure.as_ref().context("不是安全库")?.lock().unwrap();
        let h = header(&self.root)?;
        let mut keys = if recover {
            h.recover(old)?
        } else {
            h.unlock(old)?
        };
        let mut store = SecureStore::load(&self.root, keys)?;
        keys = store.keys;
        if !new.is_empty() {
            keys.change_password(new)?;
        }
        let code = if recover || rotate_code {
            Some(keys.new_recovery()?)
        } else {
            None
        };
        atomic(
            &self.root.join("vault.meta"),
            &serde_json::to_vec(&keys.header)?,
        )?;
        store.keys = keys;
        *guard = Some(store);
        Ok(code)
    }
    pub fn create_secure(root: &Path, keys: KeyManager, tree: &Tree) -> Result<Self> {
        ensure!(keys.header.mode == VaultMode::Secure, "库类型不匹配");
        ensure!(
            !root.exists() || fs::read_dir(root)?.next().is_none(),
            "请选择空目录"
        );
        let parent = root.parent().context("目标目录无效")?;
        let temp = tempfile::Builder::new()
            .prefix(".mynote-create-")
            .tempdir_in(parent)?;
        let stage = temp.path();
        for dir in ["objects", "assets", "trash"] {
            fs::create_dir(stage.join(dir))?;
        }
        atomic(
            &stage.join("vault.meta"),
            &serde_json::to_vec(&keys.header)?,
        )?;
        let mut s = SecureStore {
            root: stage.into(),
            keys,
            entries: Index::new(),
        };
        s.replace(tree)?;
        let mut verified = SecureStore::load(stage, s.keys)?;
        for (p, value) in tree {
            if let Some(data) = value {
                ensure!(verified.read(p)? == *data, "迁移验证失败")
            }
        }
        if root.exists() {
            fs::remove_dir(root)?;
        }
        fs::rename(stage, root)?;
        verified.root = root.into();
        Ok(Vault {
            root: root.into(),
            locations: Default::default(),
            last_markdown: Default::default(),
            edit_history_cache: Default::default(),
            session_hmac_key: Vault::new_session_hmac_key(),
            verified_cipher: Default::default(),
            secure: Some(Mutex::new(Some(verified))),
        })
    }
    pub fn export_tree(&self) -> Result<Tree> {
        if self.secure() {
            return self.with_store(|s| s.export());
        }
        let mut tree = Tree::new();
        for (p, dir) in crate::backup::vault_entries(&self.root, true)? {
            path_ok(&p)?;
            let data = if dir {
                None
            } else {
                Some(fs::read(self.root.join(&p))?)
            };
            tree.insert(p, data);
        }
        Ok(tree)
    }
    pub fn encrypted_package(&self, cfg: &crate::BackupConfig) -> Result<crate::snapshot::Package> {
        self.with_store(|s| crate::snapshot::prepare(s.export()?, cfg, &s.keys))
    }
    pub fn replace_secure(&self, tree: &Tree) -> Result<()> {
        self.with_store(|s| s.replace(tree))
    }
    pub(crate) fn vpath(&self, path: &Path) -> Result<String> {
        let p = path
            .strip_prefix(&self.root)?
            .to_str()
            .context("路径无效")?
            .replace('\\', "/");
        path_ok(&p)?;
        Ok(p)
    }
    pub(crate) fn exists(&self, path: &Path) -> Result<bool> {
        if !self.secure() {
            return Ok(path.try_exists()?);
        }
        self.with_store(|s| Ok(path == self.root || s.entries.contains_key(&self.vpath(path)?)))
    }
    // Reject directory links, including Windows junctions, before following a
    // vault-relative path. Ordinary cloud drive placeholders remain supported.
    pub(crate) fn check_local_path(&self, path: &Path) -> Result<()> {
        if self.secure() {
            return Ok(());
        }
        let mut current = self.root.clone();
        for segment in path.strip_prefix(&self.root)?.components() {
            ensure!(
                matches!(segment, std::path::Component::Normal(_)),
                "笔记库路径无效"
            );
            current.push(segment);
            let meta = match fs::symlink_metadata(&current) {
                Ok(meta) => meta,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(error) => return Err(error.into()),
            };
            ensure!(!meta.is_symlink(), "笔记库路径不能包含符号链接");
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    meta.file_attributes() & 0x400 == 0
                        || !crate::backup::is_unsafe_windows_reparse_point(&current),
                    "笔记库路径不能包含目录联接"
                );
            }
        }
        Ok(())
    }
    pub(crate) fn write_file(&self, path: &Path, data: &[u8]) -> Result<()> {
        if !self.secure() {
            return atomic(path, data);
        }
        self.with_store(|s| {
            let mut next = s.entries.clone();
            s.put(&mut next, &self.vpath(path)?, Some(data))?;
            s.persist(next)
        })
    }
    pub(crate) fn mkdir(&self, path: &Path) -> Result<()> {
        if !self.secure() {
            self.check_local_path(path)?;
            return Ok(fs::create_dir_all(path)?);
        }
        if path == self.root {
            return Ok(());
        }
        let p = self.vpath(path)?;
        self.with_store(|s| {
            if let Some(entry) = s.entries.get(&p) {
                ensure!(entry.blob.is_none(), "父路径不是目录");
                return Ok(());
            }
            let mut next = s.entries.clone();
            s.put(&mut next, &p, None)?;
            s.persist(next)
        })
    }
    pub(crate) fn is_folder(&self, path: &Path) -> Result<bool> {
        if !self.secure() {
            self.check_local_path(path)?;
            return Ok(path.is_dir());
        }
        let p = self.vpath(path)?;
        self.with_store(|s| Ok(s.entries.get(&p).is_some_and(|e| e.blob.is_none())))
    }
    // Keep the encrypted blobs and move the whole subtree in one atomic index swap.
    pub(crate) fn trash_secure_folder(&self, path: &Path) -> Result<()> {
        let default = self.default_folder();
        let src = self.vpath(path)?;
        let prefix = format!("{src}/");
        self.with_store(|s| {
            ensure!(
                s.entries.get(&src).is_some_and(|e| e.blob.is_none()),
                "文件夹不存在"
            );
            let mut next = s.entries.clone();
            for (name, entry) in &s.entries {
                if name != &src && !name.starts_with(&prefix) {
                    continue;
                }
                if entry.blob.is_some() && name.to_ascii_lowercase().ends_with(".md") {
                    let raw = String::from_utf8(s.read(name)?)?;
                    let note = self.decode_note(&self.root().join(name), &raw, 0, 0)?;
                    if note.archived_at.is_some() {
                        let file = name.rsplit('/').next().context("归档笔记路径无效")?;
                        let mut dst = format!("{default}/{file}");
                        if next.contains_key(&dst) {
                            dst = format!("{default}/{}-{file}", id());
                        }
                        path_ok(&dst)?;
                        if !next.contains_key(default) {
                            s.put(&mut next, default, None)?;
                        }
                        ensure!(
                            next.get(default).is_some_and(|e| e.blob.is_none()),
                            "默认文件夹不可用"
                        );
                        ensure!(next.insert(dst, entry.clone()).is_none(), "归档路径冲突");
                        next.remove(name);
                        continue;
                    }
                    ensure!(!note.encrypted, "包含加密笔记，请先取消加密再删除");
                }
                next.remove(name);
                let mut dst = format!(".trash/{name}");
                if entry.blob.is_none() {
                    s.put(&mut next, &dst, None)?;
                    continue;
                }
                if next.contains_key(&dst) {
                    let (dir, file) = dst.rsplit_once('/').context("回收站路径无效")?;
                    dst = format!("{dir}/{}-{file}", id());
                }
                path_ok(&dst)?;
                ensure!(next.insert(dst, entry.clone()).is_none(), "回收站路径冲突");
            }
            s.persist(next)
        })
    }
    pub(crate) fn move_or_drop(&self, path: &Path, to: Option<&Path>) -> Result<()> {
        if !self.secure() {
            if let Some(to) = to {
                fs::rename(path, to)?
            } else if path.is_dir() {
                fs::remove_dir_all(path)?
            } else {
                fs::remove_file(path)?
            }
            return Ok(());
        }
        let src = self.vpath(path)?;
        let dst = to.map(|p| self.vpath(p)).transpose()?;
        let prefix = format!("{src}/");
        self.with_store(|s| {
            let mut next = Index::new();
            for (name, e) in &s.entries {
                let key = if name == &src || name.starts_with(&prefix) {
                    let Some(d) = &dst else { continue };
                    let renamed = format!("{d}{}", &name[src.len()..]);
                    path_ok(&renamed)?;
                    renamed
                } else {
                    name.clone()
                };
                ensure!(next.insert(key, e.clone()).is_none(), "路径冲突");
            }
            s.persist(next)
        })
    }
    pub(crate) fn subtree_versions(&self, path: &Path) -> Result<Vec<(String, Option<String>)>> {
        let base = self.vpath(path)?;
        let prefix = format!("{base}/");
        self.with_store(|s| {
            Ok(s.entries
                .iter()
                .filter(|(key, _)| **key == base || key.starts_with(&prefix))
                .map(|(key, item)| (key.clone(), item.blob.clone()))
                .collect())
        })
    }

    pub(crate) fn virtual_paths(&self) -> Result<Vec<(String, bool)>> {
        self.with_store(|s| {
            Ok(s.entries
                .iter()
                .map(|(p, e)| (p.clone(), e.blob.is_none()))
                .collect())
        })
    }
    pub fn bytes(&self, p: &str) -> Result<Vec<u8>> {
        path_ok(p)?;
        if self.secure() {
            self.with_store(|s| s.read(p))
        } else {
            let path = self.root.join(p);
            self.check_local_path(&path)?;
            Ok(fs::read(path)?)
        }
    }
}

impl Vault {
    /// Network paths are never trusted, even after authenticated decryption.
    pub fn apply_tree(&self, old: &Tree, new: &Tree) -> Result<()> {
        if old == new {
            return Ok(());
        }
        for (p, d) in new {
            path_ok(p)?;
            ensure!(
                d.is_none()
                    || p.starts_with("assets/")
                    || p.starts_with(".trash/")
                    || p.to_ascii_lowercase().ends_with(".md"),
                "同步路径不属于笔记库"
            );
        }
        if self.secure() {
            return self.with_store(|s| {
                ensure!(&s.export()? == old, "本地文件已变化，等待重试");
                s.replace(new)
            });
        }
        ensure!(&self.export_tree()? == old, "本地文件已变化，等待重试");
        let apply = |from: &Tree, to: &Tree| -> Result<()> {
            for (p, d) in to {
                if from.get(p) == Some(d) {
                    continue;
                }
                let path = self.root.join(p);
                if let Some(data) = d {
                    fs::create_dir_all(path.parent().unwrap())?;
                    ensure!(
                        path.parent()
                            .unwrap()
                            .canonicalize()?
                            .starts_with(self.root.canonicalize()?),
                        "目录不安全"
                    );
                    if !from.contains_key(p) {
                        ensure!(!path.try_exists()?, "存在同名文件");
                    }
                    atomic(&path, data)?;
                } else {
                    fs::create_dir_all(path)?;
                }
            }
            for (p, d) in from.iter().rev() {
                if to.contains_key(p) {
                    continue;
                }
                let path = self.root.join(p);
                if let Some(prev) = d {
                    if path.exists() {
                        ensure!(fs::read(&path)? == *prev, "文件已更改");
                        fs::remove_file(path)?;
                    }
                } else {
                    let _ = fs::remove_dir(path);
                }
            }
            Ok(())
        };
        apply(old, new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CreateNoteInput, UpdateNoteInput, snapshot};
    #[test]
    fn secure_default_folder_follows_existing_tree() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let (key, _) = KeyManager::create(VaultMode::Secure, "password-1")?;
        let v = Vault::create_secure(&temp.path().join("library"), key, &Tree::new())?;
        assert_eq!(v.default_folder(), crate::vault::DEFAULT_FOLDER);
        v.create_folder(crate::vault::LEGACY_DEFAULT_FOLDER)?;
        assert_eq!(
            v.create_note(Default::default())?.folder,
            crate::vault::LEGACY_DEFAULT_FOLDER
        );
        v.create_folder(crate::vault::DEFAULT_FOLDER)?;
        assert_eq!(
            v.create_note(Default::default())?.folder,
            crate::vault::DEFAULT_FOLDER
        );
        Ok(())
    }

    #[test]
    fn archived_notes_escape_folder_deletion_without_overwriting_the_default_folder() -> Result<()>
    {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("library");
        let (key, _) = KeyManager::create(VaultMode::Secure, "password-1")?;
        let v = Vault::create_secure(&root, key, &Tree::new())?;
        let mut input = CreateNoteInput {
            title: Some("同名".into()),
            body: Some("归档".into()),
            ..Default::default()
        };
        let original = v.create_note(input.clone())?;
        input.folder = Some("工作/资料".into());
        let keep = v.create_with_password(input, Some("note password"))?;
        v.set_archived_at(&keep.id, None, Some(789))?;
        v.delete_folder("工作")?;
        assert_eq!(v.get_note(&original.id)?.body, original.body);
        let moved = v.get_note(&keep.id)?;
        assert_eq!(moved.archived_at, Some(789));
        assert_eq!(moved.folder, v.default_folder());
        assert!(moved.encrypted && v.list_trash()?.is_empty());
        Ok(())
    }

    #[test]
    fn deleted_secure_folder_notes_survive_collisions_and_reopen() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("library");
        let (key, code) = KeyManager::create(VaultMode::Secure, "password-1")?;
        let v = Vault::create_secure(&root, key, &Tree::new())?;
        assert!(v.rewrap(&code, "", true, true).is_err());
        let input = CreateNoteInput {
            title: Some("同名".into()),
            folder: Some("工作/子目录".into()),
            body: Some("保留正文".into()),
            tags: Some(vec!["A".into()]),
            ..Default::default()
        };
        let first = v.create_note(input.clone())?;
        v.delete_note(&first.id)?;
        let second = v.create_with_password(input, Some("note password"))?;
        assert!(v.delete_folder(&second.rel_path).is_err());
        assert!(v.rename_folder(&second.rel_path, "other").is_err());
        assert_eq!(v.rename_tag("A", "B")?, 1);
        assert!(v.delete_note(&second.id).is_err());
        assert!(v.delete_folder("工作").is_err());
        assert!(v.get_note(&second.id)?.encrypted);
        assert_eq!(v.list_trash()?.len(), 1);
        v.remove_note_encryption(&second.id, "note password")?;
        v.delete_folder("工作")?;
        assert!(v.get_note(&second.id).is_err());
        v.lock();
        let v = Vault::open(root)?;
        v.unlock("password-1")?;
        assert_eq!(v.list_trash()?.len(), 2);
        assert_eq!(v.get_trash_note(&first.id)?.tags, ["A"]);
        assert_eq!(v.get_trash_note(&second.id)?.tags, ["B"]);
        v.restore_note(&first.id)?;
        v.restore_note(&second.id)?;
        let restored = v.get_note(&second.id)?;
        assert!(!restored.encrypted);
        assert_eq!(restored.folder, "工作/子目录");
        assert_eq!(restored.body, "保留正文");
        Ok(())
    }
    #[test]
    fn roundtrip_lock_backup_and_recovery() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("library");
        let (key, code) = KeyManager::create(VaultMode::Secure, "password-1")?;
        let v = Vault::create_secure(&root, key, &Tree::new())?;
        let n = v.create_note(CreateNoteInput {
            folder: Some("private-folder".into()),
            title: Some("private-title".into()),
            body: Some("private-body".into()),
            ..Default::default()
        })?;
        v.update_note(
            &n.id,
            UpdateNoteInput {
                body: Some("private-edited".into()),
                ..Default::default()
            },
        )?;
        let path = v.save_asset("a.png", b"private-bytes")?;
        v.rename_folder("private-folder", "private-new")?;
        assert_eq!(v.get_note(&n.id)?.folder, "private-new");
        v.delete_note(&n.id)?;
        assert_eq!(v.list_trash()?.len(), 1);
        v.restore_note(&n.id)?;
        let tree = v.export_tree()?;
        let mut archive = v.with_keys(|k| snapshot::encode(k, &tree))?;
        assert_eq!(v.with_keys(|k| snapshot::decrypt(&archive, k))?, tree);
        *archive.last_mut().unwrap() ^= 1;
        assert!(v.with_keys(|k| snapshot::decrypt(&archive, k)).is_err());
        v.lock();
        assert!(v.get_note(&n.id).is_err());
        assert!(v.save_asset("a", b"bad").is_err());
        for f in walkdir::WalkDir::new(&root) {
            let f = f?;
            if f.file_type().is_file() {
                assert!(!String::from_utf8_lossy(&fs::read(f.path())?).contains("private-"));
            }
        }
        let v = Vault::open(root)?;
        assert!(v.locked());
        assert!(v.unlock("incorrect").is_err());
        v.rewrap(&code, "password-2", true, true)?;
        v.lock();
        assert!(v.unlock("password-1").is_err());
        v.unlock("password-2")?;
        assert_eq!(v.bytes(&path)?, b"private-bytes");
        assert_eq!(v.get_note(&n.id)?.body, "private-edited");
        Ok(())
    }
}
