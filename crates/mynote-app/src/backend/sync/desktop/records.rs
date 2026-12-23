//! History (including drafts) and review queues are already vault-encrypted.
//! Keep them separate from the small profile so moving a pane never resends history.
use super::*;
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{LazyLock, Mutex},
    time::SystemTime,
};

pub(super) type Records = BTreeMap<String, (String, String)>;
fn record_path(dir: &Path, key: &str) -> Result<PathBuf> {
    if key == "reviews" {
        return Ok(dir.join(key));
    }
    ensure!(
        key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()),
        "历史标识无效"
    );
    Ok(dir.join("history").join(key))
}
fn names(dir: &Path) -> Result<Vec<String>> {
    let history = dir.join("history");
    let mut names = Vec::new();
    if history.try_exists()? {
        ensure!(history.symlink_metadata()?.is_dir(), "历史目录不可用");
        for file in fs::read_dir(history)? {
            let file = file?;
            let name = file.file_name().to_string_lossy().into_owned();
            if name.len() == 64
                && name.bytes().all(|b| b.is_ascii_hexdigit())
                && file.file_type()?.is_file()
            {
                names.push(name);
            }
        }
    }
    if dir.join("reviews").try_exists()? {
        names.push("reviews".into())
    }
    Ok(names)
}
type Cache = BTreeMap<PathBuf, (SystemTime, u64, String, String)>;
static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);

pub(super) fn upload(
    backend: &AppBackend,
    c: &AppConfig,
    remote: &CloudVault,
    prev: Option<&Value>,
) -> Result<Records> {
    let dir = {
        let v = backend.vault.read().unwrap();
        ensure!(v.root() == c.vault_path, "空间已切换");
        v.data_dir()?
    };
    let mut records: Records = prev
        .map(|p| serde_json::from_value(p.clone()))
        .transpose()?
        .unwrap_or_default();
    for name in names(&dir)? {
        let path = record_path(&dir, &name)?;
        let m = path.symlink_metadata()?;
        ensure!(m.is_file(), "历史文件不可用");
        let stamp = m.modified()?;
        let previous = records.get(&name);
        if let Some((time, size, h, object)) = CACHE.lock().unwrap().get(&path)
            && *time == stamp
            && *size == m.len()
        {
            records.insert(name, (h.clone(), object.clone()));
            continue;
        }
        let data = fs::read(&path)?;
        let h = digest(&data);
        if previous.is_none_or(|(old, _)| *old != h) {
            let sealed = {
                let v = backend.vault.read().unwrap();
                ensure!(v.root() == c.vault_path, "空间已切换");
                v.with_keys(|k| k.seal("desktop-record", &name, &data))?
            };
            let object = remote.save_record(&sealed)?;
            records.insert(name.clone(), (h.clone(), object));
        }
        let mut cache = CACHE.lock().unwrap();
        if cache.len() >= 50000 {
            cache.clear()
        }
        cache.insert(path, (stamp, m.len(), h, records[&name].1.clone()));
    }
    Ok(records)
}

/// A currently open vault may have written another draft while the download
/// was running. Never replace a record that differs from our upload snapshot.
pub(super) fn pull(
    backend: &AppBackend,
    c: &AppConfig,
    remote: &CloudVault,
    local: &Records,
    records: &Records,
) -> Result<()> {
    for (name, (hash, object)) in records {
        if local.get(name).is_some_and(|(h, _)| h == hash) {
            continue;
        }
        let data = remote.fetch(object)?;
        // Draft writers also use vault.read(). Exclude them through the
        // entire digest check and atomic replacement.
        #[expect(clippy::readonly_write_lock)]
        let v = backend.vault.write().unwrap();
        ensure!(v.root() == c.vault_path && !v.locked(), "空间已切换");
        let path = record_path(&v.data_dir()?, name)?;
        let parent = path.parent().unwrap();
        fs::create_dir_all(parent)?;
        ensure!(parent.symlink_metadata()?.is_dir(), "历史目录异常");
        if path.try_exists()? {
            ensure!(path.symlink_metadata()?.is_file(), "历史文件异常");
            let current = digest(&fs::read(&path)?);
            if local.get(name).is_none_or(|(old, _)| old != &current) {
                continue;
            }
        }
        write_record(&v, name, hash, object, &data, &path)?;
        CACHE.lock().unwrap().remove(&path);
    }
    Ok(())
}

fn write_record(
    v: &Vault,
    name: &str,
    hash: &str,
    object: &str,
    data: &[u8],
    path: &Path,
) -> Result<()> {
    ensure!(digest(data) == object, "云端记录校验失败");
    let bytes = v.with_keys(|k| k.open("desktop-record", name, data))?;
    ensure!(digest(&bytes) == hash, "历史内容校验失败");
    secure_vault::atomic(path, &bytes)
}

pub(super) fn restore(v: &Vault, remote: &CloudVault, records: &Records) -> Result<()> {
    let dir = v.data_dir()?;
    for (name, (hash, object)) in records {
        let path = record_path(&dir, name)?;
        let parent = path.parent().unwrap();
        fs::create_dir_all(parent)?;
        ensure!(parent.symlink_metadata()?.is_dir(), "历史目录异常");
        if path.try_exists()? {
            ensure!(path.symlink_metadata()?.is_file(), "历史文件异常");
            if digest(&fs::read(&path)?) == *hash {
                continue;
            }
        }
        let data = remote.fetch(object)?;
        write_record(v, name, hash, object, &data, &path)?;
        CACHE.lock().unwrap().remove(&path);
    }
    Ok(())
}

#[test]
fn credentials_and_unrelated_paths_are_never_profile_records() {
    for key in [
        "mcp-clients",
        "../workspace.enc",
        "../../config.json",
        "history/abc",
        "",
    ] {
        assert!(record_path(Path::new("test"), key).is_err());
    }
}
