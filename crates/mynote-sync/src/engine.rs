//! SQLite stores only opaque IDs, keyed hashes, cursors and authenticated ciphertext.
//! No network I/O under the application vault lock.
use crate::{Remote, protocol::*};
use anyhow::{Context, Result, ensure};
use mynote_core::{
    Vault,
    key_manager::{Header, KeyManager, id, valid_id},
    secure_vault::{Tree, atomic, path_ok},
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::Path,
    sync::RwLock,
    time::{SystemTime, UNIX_EPOCH},
};

pub fn plain_header(root: &Path) -> Result<Header> {
    Ok(serde_json::from_slice(&fs::read(
        root.join(".mynote/sync.json"),
    )?)?)
}
pub fn remember(root: &Path, k: &KeyManager) -> Result<()> {
    k.remember_plain()?;
    fs::create_dir_all(root.join(".mynote"))?;
    atomic(
        &root.join(".mynote/sync.json"),
        &serde_json::to_vec(&k.header)?,
    )
}
pub fn with_keys<T>(v: &Vault, f: impl FnOnce(&KeyManager) -> Result<T>) -> Result<T> {
    if v.secure() {
        v.with_keys(f)
    } else {
        f(&KeyManager::load_plain(plain_header(v.root())?)?)
    }
}

#[derive(Clone, PartialEq)]
struct Entry {
    path: String,
    data: Option<Vec<u8>>,
}
impl Entry {
    fn pack(&self) -> Vec<u8> {
        let mut data = vec![self.data.is_some() as u8];
        data.extend(self.path.as_bytes());
        data.push(0);
        if let Some(bytes) = &self.data {
            data.extend(bytes)
        }
        data
    }
    fn unpack(data: &[u8]) -> Result<Self> {
        ensure!(matches!(data.first(), Some(0 | 1)), "无效对象");
        let n = data[1..]
            .iter()
            .position(|&b| b == 0)
            .context("对象不完整")?
            + 1;
        let path = std::str::from_utf8(&data[1..n])?.to_owned();
        path_ok(&path)?;
        Ok(Self {
            path,
            data: (data[0] == 1).then(|| data[n + 1..].to_vec()),
        })
    }
    fn tag(&self, k: &KeyManager) -> String {
        k.fingerprint(&self.pack())
    }
    fn note(&self) -> bool {
        self.data.is_some()
            && self.path.to_ascii_lowercase().ends_with(".md")
            && !self.path.starts_with("assets/")
    }
    fn oid(&mut self, k: &KeyManager, force: bool) -> Result<String> {
        if self.note() {
            let raw = std::str::from_utf8(self.data.as_ref().unwrap())?;
            let (uid, md) = mynote_core::frontmatter::normalized(raw, &self.path, force)?;
            self.data = Some(md.into_bytes());
            Ok(digest(k.fingerprint(format!("note/{uid}").as_bytes()).as_bytes())[..32].into())
        } else {
            Ok(digest(
                k.fingerprint(format!("path/{}", self.path).as_bytes())
                    .as_bytes(),
            )[..32]
                .into())
        }
    }
    fn try_merge(&self, base: &Self, remote: &Self) -> Option<Self> {
        if !self.note()
            || !remote.note()
            || !base.note()
            || self.path.starts_with(".trash/")
            || remote.path.starts_with(".trash/")
            || base.path.starts_with(".trash/")
        {
            return None;
        }
        let merged_path = if self.path == remote.path {
            self.path.clone()
        } else if self.path == base.path {
            remote.path.clone()
        } else if remote.path == base.path {
            self.path.clone()
        } else {
            return None;
        };
        let base_str = std::str::from_utf8(base.data.as_ref()?).ok()?;
        let local_str = std::str::from_utf8(self.data.as_ref()?).ok()?;
        let remote_str = std::str::from_utf8(remote.data.as_ref()?).ok()?;
        let merged_md = crate::merge::three_way_merge_markdown(base_str, local_str, remote_str)?;
        Some(Self {
            path: merged_path,
            data: Some(merged_md.into_bytes()),
        })
    }
    fn try_merge_without_base(&self, remote: &Self) -> Option<Self> {
        if !self.note()
            || !remote.note()
            || self.path.starts_with(".trash/")
            || remote.path.starts_with(".trash/")
            || self.path != remote.path
        {
            return None;
        }
        let local_str = std::str::from_utf8(self.data.as_ref()?).ok()?;
        let remote_str = std::str::from_utf8(remote.data.as_ref()?).ok()?;
        let merged_md = crate::merge::merge_markdown_without_base(local_str, remote_str)?;
        Some(Self {
            path: self.path.clone(),
            data: Some(merged_md.into_bytes()),
        })
    }
    fn conflict(&mut self, k: &KeyManager) -> Result<String> {
        let pos = self
            .path
            .rfind('.')
            .filter(|i| !self.path[*i..].contains('/'))
            .unwrap_or(self.path.len());
        self.path
            .insert_str(pos, &format!("（冲突副本-{}）", &id()[..8]));
        let oid = self.oid(k, true)?;
        if self.note() {
            use mynote_core::frontmatter::{merge_fields, parse_markdown, serialize_markdown};
            let raw = std::str::from_utf8(self.data.as_ref().unwrap())?;
            if let (Some(mut fm), body) = parse_markdown(raw) {
                fm.title.push_str("（冲突副本）");
                self.data = Some(merge_fields(raw, &serialize_markdown(&fm, &body)).into_bytes());
            }
        }
        Ok(oid)
    }
}
fn content_tag(tree: &Tree, path: &str, k: &KeyManager) -> String {
    if let Some(Some(bytes)) = tree.get(path) {
        return k.fingerprint(bytes);
    }
    let prefix = format!("{path}/");
    let mut summary = String::from("dir/");
    for (name, data) in tree
        .range(prefix.clone()..)
        .take_while(|(p, _)| p.starts_with(&prefix))
    {
        summary.push_str(&name[prefix.len()..]);
        summary.push('\0');
        if let Some(d) = data {
            summary.push_str(&k.fingerprint(d));
        }
    }
    k.fingerprint(summary.as_bytes())
}
/// Commit through the ordinary encrypted change log. Duplicate imports share one op ID.
pub fn capture_operation(
    k: &KeyManager,
    env: &mynote_core::key_manager::capture::Envelope,
) -> Result<(SyncOperation, Vec<u8>)> {
    let (path, md) = env.markdown(k)?;
    let mut entry = Entry {
        path,
        data: Some(md.into_bytes()),
    };
    let mut op = SyncOperation {
        object: entry.oid(k, false)?,
        op: env.id.clone(),
        base: 0,
        deleted: false,
        digest: String::new(),
        key_version: k.header.version,
        device: String::new(),
        seq: 0,
    };
    let data = k.seal("sync", &aad(&op), &entry.pack())?;
    op.digest = digest(&data);
    Ok((op, data))
}

fn aad(o: &SyncOperation) -> String {
    format!("{}/{}/{}/{}", o.object, o.op, o.base, o.deleted)
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
#[derive(Clone, Copy, Debug)]
pub enum Transfer {
    Upload(usize),
    Download(usize),
    Committed,
    Verified(usize, usize),
    Queue(usize, usize, usize),
}
#[derive(Clone, Default, Debug)]
pub struct Report {
    pub changed: bool,
    pub conflicts: usize,
    pub pending: usize,
    pub incoming: usize,
    pub sent: usize,
}
pub struct SyncEngine {
    observer: Option<Box<dyn Fn(Transfer) + Send + Sync>>,
    db: Connection,
    vault: String,
}
impl SyncEngine {
    pub fn open(path: &Path, vault: &str) -> Result<Self> {
        ensure!(valid_id(vault), "库标识无效");
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
    CREATE TABLE IF NOT EXISTS sync_state(vault TEXT PRIMARY KEY,cursor INTEGER,last INTEGER);
    CREATE TABLE IF NOT EXISTS objects(id TEXT PRIMARY KEY,rev INTEGER,tag TEXT);
    CREATE TABLE IF NOT EXISTS bases(id TEXT PRIMARY KEY,data BLOB);
    CREATE TABLE IF NOT EXISTS inbox(seq INTEGER PRIMARY KEY,op TEXT,data BLOB);
    CREATE TABLE IF NOT EXISTS outbox(id TEXT PRIMARY KEY,op TEXT,tag TEXT,data BLOB,base_data BLOB);
    CREATE TABLE IF NOT EXISTS attempts(id TEXT PRIMARY KEY,op TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS scanned(slot INTEGER PRIMARY KEY,signature TEXT);
    CREATE TABLE IF NOT EXISTS identities(id TEXT PRIMARY KEY,path_tag TEXT,content_tag TEXT);
    CREATE TABLE IF NOT EXISTS conflict_sources(copy TEXT PRIMARY KEY,source TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS conflicts(id TEXT PRIMARY KEY,ts INTEGER);",
        )?;
        // Upgrade older databases created before `outbox.base_data` existed.
        let _ = db.execute("ALTER TABLE outbox ADD COLUMN base_data BLOB", []);
        db.execute(
            "INSERT INTO sync_state SELECT ?,0,0 WHERE NOT EXISTS (SELECT * FROM sync_state)",
            [vault],
        )?;
        ensure!(
            db.query_row("SELECT vault FROM sync_state", [], |r| r
                .get::<_, String>(0))?
                == vault,
            "同步库不匹配"
        );
        Ok(Self {
            db,
            observer: None,
            vault: vault.into(),
        })
    }
    pub fn watch(&mut self, observer: impl Fn(Transfer) + Send + Sync + 'static) {
        self.observer = Some(Box::new(observer))
    }
    fn emit(&self, event: Transfer) {
        if let Some(f) = &self.observer {
            f(event)
        }
    }
    /// Force a fresh tree comparison without advancing cursors or dropping pending operations.
    pub fn verify_queue(&self) -> Result<()> {
        ensure!(
            self.db
                .query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0))?
                == "ok",
            "同步队列检查未通过"
        );
        let mut query = self.db.prepare("SELECT op,data FROM outbox")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let op: SyncOperation = serde_json::from_str(&row.get::<_, String>(0)?)?;
            ensure!(
                digest(&row.get::<_, Vec<u8>>(1)?) == op.digest,
                "本地队列损坏"
            );
        }
        self.db.execute("DELETE FROM scanned WHERE slot=1", [])?;
        Ok(())
    }
    pub fn conflicts(&self) -> Result<Vec<String>> {
        Ok(self
            .db
            .prepare("SELECT id FROM conflicts ORDER BY ts DESC")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
    /// Resolve only unacknowledged note conflicts from authenticated snapshots.
    /// Legacy copies have no source mapping, so their title must never be used to guess one.
    pub fn note_conflicts(&self, v: &Vault) -> Result<Vec<(String, Option<String>)>> {
        with_keys(v, |k| {
            ensure!(k.header.id == self.vault, "库标识不匹配");
            let resolve = |oid: &str| -> Option<String> {
                let blob: Vec<u8> = self
                    .db
                    .query_row("SELECT data FROM bases WHERE id=?", [oid], |r| r.get(0))
                    .ok()?;
                let entry = Entry::unpack(&k.open("sync-base", oid, &blob).ok()?).ok()?;
                if !entry.note() || entry.path.starts_with(".trash/") {
                    return None;
                }
                let raw = std::str::from_utf8(entry.data.as_deref()?).ok()?;
                let fm = mynote_core::frontmatter::parse_markdown(raw).0?;
                Some(fm.id)
            };
            let mut query = self.db.prepare("SELECT id, source FROM conflicts LEFT JOIN conflict_sources ON copy=id ORDER BY ts DESC")?;
            let mut rows = query.query([])?;
            let mut notes = vec![];
            while let Some(row) = rows.next()? {
                if let Some(copy) = resolve(&row.get::<_, String>(0)?) {
                    let original = row
                        .get::<_, Option<String>>(1)?
                        .as_deref()
                        .and_then(resolve);
                    notes.push((copy, original));
                }
            }
            Ok(notes)
        })
    }
    pub fn acknowledge(&self) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        tx.execute("DELETE FROM conflicts", [])?;
        tx.execute("DELETE FROM conflict_sources", [])?;
        tx.commit()?;
        Ok(())
    }
    pub fn pull(&mut self, r: &dyn Remote) -> Result<()> {
        self.pull_reporting(r, &mut |_| {})
    }
    fn pull_reporting(&mut self, r: &dyn Remote, progress: &mut dyn FnMut(usize)) -> Result<()> {
        let mut received = 0;
        let (mut cursor, last) =
            self.db
                .query_row("SELECT cursor,last FROM sync_state", [], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
                })?;
        let full = now() - last > 90 * 86400;
        let mut can_skip = self.counts()?.incoming == 0;
        loop {
            let page = r.changes(cursor, full)?;
            let done = page.len() < 200;
            let mut acknowledged = None;
            let mut pending = Vec::new();
            for o in page {
                ensure!(
                    valid_id(&o.object)
                        && valid_id(&o.op)
                        && o.seq > cursor
                        && o.base >= 0
                        && o.base < i64::MAX,
                    "变更序列无效"
                );
                cursor = o.seq;
                let rev = self
                    .db
                    .query_row("SELECT rev FROM objects WHERE id=?", [&o.object], |r| {
                        r.get::<_, i64>(0)
                    })
                    .optional()?
                    .unwrap_or(0);
                // Already applied revisions (usually our own commits) don't need
                // to invalidate the secure index and decrypt every local file.
                // Only advance past a contiguous prefix before any pending item.
                if can_skip && o.base < rev {
                    acknowledged = Some(o.seq);
                    continue;
                }
                can_skip = false;
                if self
                    .db
                    .query_row("SELECT 1 FROM inbox WHERE seq=?", [o.seq], |_| Ok(()))
                    .optional()?
                    .is_some()
                {
                    continue;
                }
                pending.push((o, rev));
            }
            // No SQLite transaction or vault lock spans a network request. A failed
            // batch leaves a verified prefix in the inbox, never a hole in the cursor.
            for group in pending.chunks(crate::client::FETCH_WIDTH) {
                let hashes = group
                    .iter()
                    .filter(|(op, rev)| op.base >= *rev)
                    .map(|(op, _)| op.digest.as_str())
                    .collect::<Vec<_>>();
                self.emit(Transfer::Download(hashes.len()));
                let blobs = r.fetch_batch(&hashes)?;
                let bytes_total = blobs.iter().map(Vec::len).sum();
                ensure!(blobs.len() == hashes.len(), "同步批次数量不符");
                for (bytes, hash) in blobs.iter().zip(&hashes) {
                    ensure!(digest(bytes) == *hash, "密文摘要不匹配");
                }
                let mut blobs = blobs.into_iter();
                let tx = self.db.transaction()?;
                for (o, rev) in group {
                    let data = if o.base < *rev {
                        Vec::new()
                    } else {
                        blobs.next().context("缺少密文")?
                    };
                    tx.execute(
                        "INSERT INTO inbox VALUES(?,?,?)",
                        params![o.seq, serde_json::to_string(o)?, data],
                    )?;
                }
                tx.commit()?;
                self.emit(Transfer::Verified(hashes.len(), bytes_total));
                received += hashes.len();
                if !hashes.is_empty() {
                    progress(received);
                }
            }
            if let Some(seq) = acknowledged {
                self.db
                    .execute("UPDATE sync_state SET cursor=?,last=?", params![seq, now()])?;
            }
            if done {
                break;
            }
        }
        Ok(())
    }
    pub fn push(&mut self, r: &dyn Remote) -> Result<usize> {
        let mut sent = 0;
        self.push_counted(r, &mut sent)?;
        Ok(sent)
    }
    fn push_counted(&mut self, r: &dyn Remote, sent: &mut usize) -> Result<()> {
        while let Some((s, tag, data, base_data)) = self
            .db
            .query_row(
                "SELECT op,tag,data,base_data FROM outbox LIMIT 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                        row.get::<_, Option<Vec<u8>>>(3)?,
                    ))
                },
            )
            .optional()?
        {
            let o: SyncOperation = serde_json::from_str(&s)?;
            ensure!(digest(&data) == o.digest, "本地队列损坏");
            // The server can commit even if the response is lost. Keep its operation ID
            // independent of the outbox, which later offline edits can replace or cancel.
            self.db.execute(
                "INSERT OR REPLACE INTO attempts(id,op) VALUES(?,?)",
                params![o.object, o.op],
            )?;
            self.emit(Transfer::Upload(data.len()));
            r.commit(&o, &data)?;
            let tx = self.db.transaction()?;
            tx.execute(
                "INSERT OR REPLACE INTO objects VALUES(?,?,?)",
                params![o.object, o.base + 1, tag],
            )?;
            if o.deleted {
                tx.execute("DELETE FROM bases WHERE id=?", [&o.object])?;
            } else if let Some(base_blob) = base_data
                && !base_blob.is_empty()
            {
                tx.execute(
                    "INSERT OR REPLACE INTO bases VALUES(?,?)",
                    params![o.object, base_blob],
                )?;
            }
            tx.execute("DELETE FROM attempts WHERE id=?", [&o.object])?;
            tx.execute("DELETE FROM outbox WHERE id=?", [o.object])?;
            tx.commit()?;
            self.emit(Transfer::Committed);
            *sent += 1;
        }
        Ok(())
    }

    pub fn stage(&mut self, v: &mut Vault, allow_delete: bool) -> Result<Report> {
        if v.secure() && self.counts()?.incoming == 0 {
            let index = digest(&fs::read(v.root().join("index.enc"))?);
            let previous = self
                .db
                .query_row("SELECT signature FROM scanned WHERE slot=1", [], |r| {
                    r.get::<_, String>(0)
                })
                .optional()?;
            if previous.as_ref() == Some(&index) {
                return self.counts();
            }
        }
        let old = v.export_tree()?;
        let tx = self.db.transaction()?;
        let (tree, report) = with_keys(v, |k| {
            ensure!(self.vault == k.header.id, "库标识不匹配");
            let mut local = BTreeMap::new();
            // Recover an external move only when the old path disappeared and its
            // fingerprint identifies a unique file or directory.
            let mut known = HashMap::new();
            let mut moved = HashMap::<String, Option<String>>::new();
            let paths = old
                .keys()
                .map(|p| k.fingerprint(p.as_bytes()))
                .collect::<HashSet<_>>();
            for row in tx
                .prepare("SELECT id,path_tag,content_tag FROM identities")?
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
            {
                let (oid, path, tag) = row?;
                if paths.contains(&path) {
                    known.insert(path, oid);
                } else {
                    moved
                        .entry(tag)
                        .and_modify(|id| *id = None)
                        .or_insert(Some(oid));
                }
            }
            for (path, data) in &old {
                let mut entry = Entry {
                    path: path.clone(),
                    data: data.clone(),
                };
                let mut oid = if entry.note() {
                    entry.oid(k, false)?
                } else {
                    known
                        .remove(&k.fingerprint(path.as_bytes()))
                        .or_else(|| moved.remove(&content_tag(&old, path, k)).flatten())
                        .unwrap_or_else(id)
                };
                if local.contains_key(&oid) {
                    oid = entry.oid(k, true)?;
                }
                local.insert(oid, entry);
            }
            let mut base = tx
                .prepare("SELECT id,rev,tag FROM objects")?
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        (r.get::<_, i64>(1)?, r.get::<_, String>(2)?),
                    ))
                })?
                .collect::<rusqlite::Result<HashMap<_, _>>>()?;
            let mut stmt = tx.prepare("SELECT op,data FROM inbox ORDER BY seq")?;
            let mut rows = stmt.query([])?;
            let mut cursor = 0;
            while let Some(row) = rows.next()? {
                let o: SyncOperation = serde_json::from_str(&row.get::<_, String>(0)?)?;
                cursor = o.seq;
                let (rev, tag) = base.get(&o.object).cloned().unwrap_or_default();
                if o.base < rev {
                    continue;
                }
                ensure!(o.key_version == k.header.version, "需更新密钥");
                let data = row.get::<_, Vec<u8>>(1)?;
                ensure!(digest(&data) == o.digest, "本地收件箱摘要不匹配");
                let raw = k.open("sync", &aad(&o), &data)?;
                let remote = if o.deleted {
                    ensure!(raw.is_empty(), "删除标记无效");
                    None
                } else {
                    let mut e = Entry::unpack(&raw)?;
                    ensure!(!e.note() || e.oid(k, false)? == o.object, "对象 ID 不匹配");
                    Some(e)
                };
                let next = remote.as_ref().map(|e| e.tag(k)).unwrap_or_default();
                let present = local.remove(&o.object);
                let current = present.as_ref().map(|e| e.tag(k)).unwrap_or_default();
                let attempted = tx
                    .query_row("SELECT op FROM attempts WHERE id=?", [&o.object], |r| {
                        r.get::<_, String>(0)
                    })
                    .optional()?;
                let ack = attempted.as_ref() == Some(&o.op)
                    || tx
                        .query_row("SELECT op FROM outbox WHERE id=?", [&o.object], |r| {
                            r.get::<_, String>(0)
                        })
                        .optional()?
                        .and_then(|s| serde_json::from_str::<SyncOperation>(&s).ok())
                        .is_some_and(|x| x.op == o.op);
                let remote_base = remote
                    .as_ref()
                    .filter(|e| e.note())
                    .map(|e| k.seal("sync-base", &o.object, &e.pack()))
                    .transpose()?;
                if ack {
                    if let Some(e) = present {
                        local.insert(o.object.clone(), e);
                    }
                } else if current != tag && current != next {
                    // Attempt clean 3-way merge (with lossless 2-way semantic/continuation fallback
                    // if no base snapshot existed yet) before falling back to a conflict copy.
                    let merged = if let (Some(local_e), Some(remote_e)) = (&present, &remote) {
                        let ancestor = tx
                            .query_row("SELECT data FROM bases WHERE id=?", [&o.object], |r| {
                                r.get::<_, Vec<u8>>(0)
                            })
                            .optional()?;
                        // Never reinterpret an overlapping edit as a continuation.
                        // Only legacy databases without a base need two-way fallback.
                        match ancestor {
                            Some(blob) => k
                                .open("sync-base", &o.object, &blob)
                                .ok()
                                .and_then(|bytes| Entry::unpack(&bytes).ok())
                                .and_then(|base_e| local_e.try_merge(&base_e, remote_e)),
                            None => local_e.try_merge_without_base(remote_e),
                        }
                    } else {
                        None
                    };
                    if let Some(merged_entry) = merged {
                        local.insert(o.object.clone(), merged_entry);
                    } else {
                        // A deletion wins the original ID. Keep the edited body under a fresh ID.
                        let local_removed = present
                            .as_ref()
                            .is_none_or(|e| e.path.starts_with(".trash/"));
                        let (copy, original) = if local_removed {
                            (remote, present)
                        } else {
                            (present, remote)
                        };
                        if let Some(mut copy) = copy {
                            let cid = copy.conflict(k)?;
                            tx.execute(
                                "INSERT OR REPLACE INTO conflicts VALUES(?,?)",
                                params![cid, now()],
                            )?;
                            tx.execute(
                                "INSERT OR REPLACE INTO conflict_sources VALUES(?,?)",
                                params![cid, o.object],
                            )?;
                            local.insert(cid, copy);
                        }
                        if let Some(e) = original {
                            local.insert(o.object.clone(), e);
                        }
                    }
                } else if let Some(e) = remote {
                    local.insert(o.object.clone(), e);
                }
                tx.execute(
                    "INSERT OR REPLACE INTO objects VALUES(?,?,?)",
                    params![o.object, o.base + 1, next],
                )?;
                if let Some(base_blob) = remote_base {
                    tx.execute(
                        "INSERT OR REPLACE INTO bases VALUES(?,?)",
                        params![o.object, base_blob],
                    )?;
                } else {
                    tx.execute("DELETE FROM bases WHERE id=?", [&o.object])?;
                }
                tx.execute("DELETE FROM attempts WHERE id=?", [&o.object])?;
                tx.execute("DELETE FROM outbox WHERE id=?", [&o.object])?;
                base.insert(o.object, (o.base + 1, next));
            }
            drop(rows);
            drop(stmt);
            if cursor != 0 {
                tx.execute(
                    "UPDATE sync_state SET cursor=?,last=?",
                    params![cursor, now()],
                )?;
                tx.execute("DELETE FROM inbox", [])?;
            }
            let non_notes = tx
                .prepare("SELECT id FROM identities")?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<HashSet<_>>>()?;
            let total = base
                .iter()
                .filter(|(oid, (_, tag))| !tag.is_empty() && !non_notes.contains(*oid))
                .count();
            let deleted = base
                .iter()
                .filter(|(oid, (_, tag))| {
                    !tag.is_empty()
                        && !non_notes.contains(*oid)
                        && local
                            .get(*oid)
                            .is_none_or(|e| e.path.starts_with(".trash/") && e.tag(k) != *tag)
                })
                .count();
            ensure!(
                allow_delete || deleted <= 20 || deleted * 5 <= total,
                "批量删除已暂停，请核对后确认"
            );
            let mut paths = HashSet::new();
            let mut directories = HashSet::new();
            let mut tree = Tree::new();
            let mut updated = HashMap::new();
            for (oid, mut e) in local {
                // Two offline devices can independently create the exact same
                // directory. Its children have independent IDs. Keep the first
                // (smallest ID) and let staging retire the redundant directory.
                if e.data.is_none() && !directories.insert(e.path.clone()) {
                    continue;
                }
                if !paths.insert(e.path.to_lowercase()) {
                    let pos = e
                        .path
                        .rfind('.')
                        .filter(|i| !e.path[*i..].contains('/'))
                        .unwrap_or(e.path.len());
                    e.path.insert_str(pos, &format!("-{}", &oid[..8]));
                    ensure!(paths.insert(e.path.to_lowercase()), "文件名冲突");
                }
                updated.insert(oid, e);
            }
            let mut candidates = base.keys().chain(updated.keys()).collect::<HashSet<_>>();
            let pending = tx
                .prepare("SELECT id,tag FROM outbox")?
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<HashMap<_, _>>>()?;
            let has_base = tx
                .prepare("SELECT id FROM bases")?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<HashSet<_>>>()?;
            for oid in pending.keys() {
                candidates.insert(oid);
            }
            for oid in candidates {
                let (rev, tag) = base.get(oid).cloned().unwrap_or_default();
                let entry = updated.get(oid);
                let current = entry.map(|e| e.tag(k)).unwrap_or_default();
                if current == tag {
                    if pending.contains_key(oid) {
                        tx.execute("DELETE FROM outbox WHERE id=?", [oid])?;
                    }
                    // Backfill `bases` for already-synced notes (e.g. upgraded DBs) so future
                    // concurrent edits always have a clean 3-way merge ancestor.
                    if rev > 0
                        && let Some(e) = entry
                        && e.note()
                        && !has_base.contains(oid)
                    {
                        let base_blob = k.seal("sync-base", oid, &e.pack())?;
                        tx.execute(
                            "INSERT OR REPLACE INTO bases VALUES(?,?)",
                            params![oid, base_blob],
                        )?;
                    }
                    continue;
                }
                if pending.get(oid) == Some(&current) {
                    continue;
                }
                let mut o = SyncOperation {
                    object: oid.clone(),
                    op: id(),
                    base: rev,
                    deleted: entry.is_none(),
                    digest: String::new(),
                    key_version: k.header.version,
                    device: String::new(),
                    seq: 0,
                };
                let data = k.seal(
                    "sync",
                    &aad(&o),
                    &entry.map(Entry::pack).unwrap_or_default(),
                )?;
                let base_blob = entry
                    .filter(|e| e.note())
                    .map(|e| k.seal("sync-base", oid, &e.pack()))
                    .transpose()?;
                o.digest = digest(&data);
                tx.execute(
                    "INSERT OR REPLACE INTO outbox(id,op,tag,data,base_data) VALUES(?,?,?,?,?)",
                    params![oid, serde_json::to_string(&o)?, current, data, base_blob],
                )?;
            }
            let mut identities = Vec::new();
            for (oid, e) in updated {
                if !e.note() {
                    identities.push((oid, e.path.clone()));
                }
                tree.insert(e.path, e.data);
            }
            tx.execute("DELETE FROM identities", [])?;
            for (oid, path) in identities {
                tx.execute(
                    "INSERT INTO identities VALUES(?,?,?)",
                    params![
                        oid,
                        k.fingerprint(path.as_bytes()),
                        content_tag(&tree, &path, k)
                    ],
                )?;
            }
            Ok((tree, Report::default()))
        })?;
        v.apply_tree(&old, &tree)?;
        if v.secure() {
            let index = digest(&fs::read(v.root().join("index.enc"))?);
            tx.execute("INSERT OR REPLACE INTO scanned VALUES(1,?)", [index])?;
        }
        tx.commit()?;
        Ok(Report {
            changed: old != tree,
            ..report
        })
    }
    pub fn counts(&self) -> Result<Report> {
        Ok(self.db.query_row("SELECT (SELECT count(*) FROM outbox),(SELECT count(*) FROM inbox),(SELECT count(*) FROM conflicts)",[],|r|Ok(Report{pending:r.get::<_,i64>(0)? as usize,incoming:r.get::<_,i64>(1)? as usize,conflicts:r.get::<_,i64>(2)? as usize,..Default::default()}))?)
    }
    pub fn run(
        &mut self,
        v: &RwLock<Vault>,
        root: &Path,
        r: &dyn Remote,
        allow: bool,
    ) -> Result<Report> {
        self.run_with_progress(v, root, r, allow, |_| {})
    }
    pub fn run_with_progress(
        &mut self,
        v: &RwLock<Vault>,
        root: &Path,
        r: &dyn Remote,
        allow: bool,
        mut progress: impl FnMut(usize),
    ) -> Result<Report> {
        let stage = |this: &mut Self| -> Result<bool> {
            let mut vault = v.write().unwrap();
            ensure!(vault.root() == root, "已切换笔记库");
            if vault.locked() {
                return Ok(false);
            }
            let r = this.stage(&mut vault, allow)?;
            this.emit(Transfer::Queue(r.pending, r.incoming, r.conflicts));
            Ok(r.changed)
        };
        // A crash or a bad sector can damage an already downloaded queue item.
        // Redownload before applying it. The committed cursor has not advanced.
        let broken = {
            let mut query = self.db.prepare("SELECT seq,op,data FROM inbox")?;
            let mut rows = query.query([])?;
            let mut bad = false;
            while let Some(row) = rows.next()? {
                let seq: i64 = row.get(0)?;
                let raw: String = row.get(1)?;
                let bytes: Vec<u8> = row.get(2)?;
                if serde_json::from_str::<SyncOperation>(&raw).map_or(true, |o| {
                    o.seq != seq
                        || if bytes.is_empty() {
                            self.db
                                .query_row("SELECT rev FROM objects WHERE id=?", [&o.object], |r| {
                                    r.get::<_, i64>(0)
                                })
                                .optional()
                                .ok()
                                .flatten()
                                .unwrap_or(0)
                                <= o.base
                        } else {
                            digest(&bytes) != o.digest
                        }
                }) {
                    bad = true;
                    break;
                }
            }
            bad
        };
        if broken {
            self.db.execute("DELETE FROM inbox", [])?;
        }
        let mut changed = false;
        let mut sent = 0usize;
        for attempt in 0..3 {
            changed |= stage(self)?;
            self.pull_reporting(r, &mut progress)?;
            if self.counts()?.incoming > 0 {
                changed |= stage(self)?;
                if self.counts()?.incoming > 0 {
                    return Ok(Report {
                        changed,
                        sent,
                        ..self.counts()?
                    });
                }
            }
            match self.push_counted(r, &mut sent) {
                Ok(()) => break,
                Err(e) if crate::client::is_conflict_error(&e) && attempt < 2 => {
                    // Server accepted a concurrent commit from another device.
                    // Immediately re-pull, 3-way merge in `stage`, and retry push.
                    continue;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(Report {
            changed,
            sent,
            ..self.counts()?
        })
    }
}
