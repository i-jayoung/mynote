use super::*;
use client::*;
use mynote_core::{
    Vault,
    key_manager::{KeyManager, VaultMode},
    secure_vault::Tree,
};
use std::sync::RwLock;
fn local_url(default: u16) -> String {
    let port = std::env::var("MYNOTE_TEST_PORT")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(default);
    format!("http://127.0.0.1:{port}")
}
#[test]
#[ignore = "run node local.mjs in mynote-cloud with fresh ephemeral storage"]
fn local_worker() -> Result<()> {
    exercise_worker(
        &local_url(8806),
        "local-only-fixture-for-integration-tests",
        "fixture-password",
        "fixture-master",
    )
}
#[test]
#[ignore = "dedicated private staging environment only"]
fn staging_worker() -> Result<()> {
    let url = std::env::var("MYNOTE_STAGING")?;
    anyhow::ensure!(
        url.starts_with("https://mynote-sync-staging.") && url.ends_with(".workers.dev")
    );
    let account = std::env::var("MYNOTE_TEST_ACCOUNT")?;
    let (a, key, _, is_owner) = CloudClient::sign_in(&url, "tester", &account, "Windows A")?;
    let (b, second, _, _) = CloudClient::sign_in(&url, "tester", &account, "Windows B")?;
    assert!(is_owner);
    assert_eq!(key.header, second.header);
    let member = format!("sample-{}", mynote_core::key_manager::id());
    let password = mynote_core::key_manager::id();
    a.create_member(&member, &password)?;
    let (c, k, _, admin) = CloudClient::sign_in(&url, &member, &password, "Windows C")?;
    assert!(!admin);
    assert_ne!(key.header.id, k.header.id);
    assert!(c.join(&key).is_err());
    assert!(a.join(&k).is_err());
    assert!(c.revoke(b.device()).is_err());
    assert_eq!(c.devices()?.len(), 1);
    let next_password = mynote_core::key_manager::id();
    let mut k = k;
    c.change_home_password(&member, &next_password, &mut k)?;
    let (d, fresh, _, _) = CloudClient::sign_in(&url, &member, &next_password, "Windows D")?;
    assert_eq!(fresh.header, k.header);
    let t = tempfile::tempdir()?;
    let p = t.path().join("one");
    let q = t.path().join("two");
    let v = k.header.id.clone();
    let left = RwLock::new(Vault::create_secure(&p, k, &Tree::new())?);
    let right = RwLock::new(Vault::create_secure(&q, fresh, &Tree::new())?);
    let first = CloudVault {
        client: c,
        id: v.clone(),
    };
    let second = CloudVault {
        client: d,
        id: v.clone(),
    };
    let note = left
        .read()
        .unwrap()
        .create_note(mynote_core::CreateNoteInput {
            title: Some("sample".into()),
            body: Some("sample body".into()),
            ..Default::default()
        })?;
    left.read()
        .unwrap()
        .encrypt_note(&note.id, "per-note-test")?;
    let mut x = SyncEngine::open(&t.path().join("left"), &v)?;
    let mut y = SyncEngine::open(&t.path().join("right"), &v)?;
    assert_eq!(note.folder, mynote_core::vault::DEFAULT_FOLDER);
    assert_eq!(x.run(&left, &p, &first, false)?.sent, 2); // inbox directory + note
    assert_eq!(x.run(&left, &p, &first, false)?.sent, 0);
    assert!(y.run(&right, &q, &second, false)?.changed);
    assert!(
        right
            .read()
            .unwrap()
            .decrypt_note_content(&note.id, "per-note-test", false)?
            .body
            .contains("sample body")
    );
    assert!(
        right
            .read()
            .unwrap()
            .decrypt_note_content(&note.id, "wrong", false)
            .is_err()
    );
    right.read().unwrap().delete_note(&note.id)?;
    y.run(&right, &q, &second, false)?;
    x.run(&left, &p, &first, false)?;
    assert!(left.read().unwrap().get_trash_note(&note.id)?.encrypted);
    first.client.end_session()?;
    second.client.end_session()?;
    a.end_session()?;
    b.end_session()?;
    exercise_worker(
        &url,
        &std::env::var("MYNOTE_INIT")?,
        &std::env::var("MYNOTE_TEST_ACCOUNT")?,
        &std::env::var("MYNOTE_TEST_MASTER")?,
    )
}
fn exercise_worker(url: &str, init: &str, password: &str, master: &str) -> Result<()> {
    let login = |init: &str| CloudClient::login(url, "tester", password, init, "Windows");
    let a = login(init).or_else(|_| login(""))?;
    assert!(login(init).is_err());
    let b = login("")?;
    let (k, _) = KeyManager::create(VaultMode::Secure, master)?;
    a.create(&k)?;
    let id = k.header.id.clone();
    let ra = CloudVault {
        client: a,
        id: id.clone(),
    };
    let rb = CloudVault {
        client: b,
        id: id.clone(),
    };
    assert!(rb.changes(0, false).is_err());
    let h = rb
        .client
        .vaults()?
        .into_iter()
        .find(|h| h.id == id)
        .unwrap();
    assert!(h.unlock("bad-password").is_err());
    let k2 = h.unlock(master)?;
    rb.client.join(&k2)?;
    let temp = tempfile::tempdir()?;
    let p = temp.path().join("a");
    let q = temp.path().join("b");
    let a = RwLock::new(Vault::create_secure(
        &p,
        k,
        &Tree::from([("Private.md".into(), Some(b"hidden".to_vec()))]),
    )?);
    let b = RwLock::new(Vault::create_secure(&q, k2, &Tree::new())?);
    let mut x = SyncEngine::open(&temp.path().join("x"), &id)?;
    let mut y = SyncEngine::open(&temp.path().join("y"), &id)?;
    assert_eq!(x.run(&a, &p, &ra, false)?.sent, 1);
    assert!(y.run(&b, &q, &rb, false)?.changed);
    assert_eq!(
        a.read().unwrap().export_tree()?,
        b.read().unwrap().export_tree()?
    );
    for (v, text) in [(&a, "pc"), (&b, "mac")] {
        let v = v.read().unwrap();
        let mut tree = v.export_tree()?;
        tree.get_mut("Private.md")
            .unwrap()
            .as_mut()
            .unwrap()
            .extend(text.as_bytes());
        v.replace_secure(&tree)?;
    }
    x.run(&a, &p, &ra, false)?;
    assert_eq!(y.run(&b, &q, &rb, false)?.conflicts, 1);
    x.run(&a, &p, &ra, false)?;
    assert_eq!(a.read().unwrap().export_tree()?.len(), 2);
    assert_eq!(
        a.read().unwrap().export_tree()?,
        b.read().unwrap().export_tree()?
    );
    // A metadata-only operation must sync even though the edit timestamp stays fixed.
    let note = a
        .read()
        .unwrap()
        .create_note(mynote_core::CreateNoteInput {
            title: Some("归档往返".into()),
            body: Some("原文".into()),
            ..Default::default()
        })?;
    x.run(&a, &p, &ra, false)?;
    y.run(&b, &q, &rb, false)?;
    a.read()
        .unwrap()
        .set_archived_at(&note.id, None, Some(1000))?;
    assert_eq!(x.run(&a, &p, &ra, false)?.sent, 1);
    assert!(y.run(&b, &q, &rb, false)?.changed);
    let archived = b.read().unwrap().get_note(&note.id)?;
    assert_eq!(archived.archived_at, Some(1000));
    assert_eq!(archived.updated, note.updated);
    b.read()
        .unwrap()
        .set_archived_at(&note.id, Some(1000), None)?;
    assert_eq!(y.run(&b, &q, &rb, false)?.sent, 1);
    assert!(x.run(&a, &p, &ra, false)?.changed);
    assert_eq!(a.read().unwrap().get_note(&note.id)?.archived_at, None);
    use mynote_core::{backup::BackupProvider, snapshot};
    let v = a.read().unwrap();
    let tree = v.export_tree()?;
    let bytes = v.with_keys(|k| snapshot::encode(k, &tree))?;
    let name = "mynote-backup-20261213-180000.mnbak";
    ra.upload(name, &bytes)?;
    let mut collision = bytes.clone();
    collision.push(0);
    assert!(rb.upload(name, &collision).is_err());
    assert_eq!(rb.list()?[0].name, name);
    assert_eq!(rb.list()?[0].size_bytes, bytes.len() as u64);
    assert_eq!(rb.download(name)?, bytes);
    ra.delete(name)?;
    assert!(ra.list()?.is_empty());
    ra.client.revoke(rb.client.device())?;
    assert!(rb.changes(0, false).is_err());
    let mut changed = h.unlock(master)?;
    changed.change_password(&format!("{master}-changed"))?;
    ra.client.update_header(&changed)?;
    let h2 = ra
        .client
        .vaults()?
        .into_iter()
        .find(|h| h.id == id)
        .unwrap();
    assert!(h2.unlock(master).is_err());
    v.adopt_header(h2)?;
    v.lock();
    v.unlock(&format!("{master}-changed"))?;
    Ok(())
}
use std::cell::{Cell, RefCell};
#[derive(Default)]
struct Cloud {
    items: RefCell<Vec<(protocol::SyncOperation, Vec<u8>)>>,
    corrupt: Cell<bool>,
    interrupt: Cell<bool>,
}
impl Remote for Cloud {
    fn changes(&self, after: i64, _: bool) -> Result<Vec<protocol::SyncOperation>> {
        Ok(self
            .items
            .borrow()
            .iter()
            .skip(after as usize)
            .take(200)
            .map(|p| p.0.clone())
            .collect())
    }
    fn fetch(&self, hash: &str) -> Result<Vec<u8>> {
        if self.corrupt.get() {
            return Ok(vec![42]);
        }
        Ok(self
            .items
            .borrow()
            .iter()
            .find(|p| p.0.digest == hash)
            .unwrap()
            .1
            .clone())
    }
    fn commit(&self, op: &protocol::SyncOperation, bytes: &[u8]) -> Result<()> {
        let mut v = self.items.borrow_mut();
        if v.iter().any(|p| p.0.op == op.op) {
            return Ok(());
        }
        let count = v.iter().filter(|p| p.0.object == op.object).count();
        if count as i64 != op.base {
            return Err(crate::client::ConflictError.into());
        }
        let mut o = op.clone();
        o.seq = v.len() as i64 + 1;
        v.push((o, bytes.to_owned()));
        anyhow::ensure!(!self.interrupt.replace(false), "connection interrupted");
        Ok(())
    }
}
fn pair(n: usize) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (k, _) = KeyManager::create(VaultMode::Secure, "master-one-2-3")?;
    let id = k.header.id.clone();
    let p = temp.path().join("a");
    let q = temp.path().join("b");
    let db = temp.path().join("x.sqlite");
    let b = RwLock::new(Vault::create_secure(
        &q,
        k.header.unlock("master-one-2-3")?,
        &Tree::new(),
    )?);
    let mut tree = Tree::new();
    for i in 0..n {
        tree.insert(
            format!("secret{i}.md"),
            Some(b"---\nid: duplicate\ncustom: private-field\n---\nprivate-content".to_vec()),
        );
    }
    let a = RwLock::new(Vault::create_secure(&p, k, &tree)?);
    let r = Cloud::default();
    let mut x = SyncEngine::open(&db, &id)?;
    let mut y = SyncEngine::open(&temp.path().join("y"), &id)?;
    x.stage(&mut a.write().unwrap(), false)?;
    x.verify_queue()?;
    assert_eq!(x.counts()?.pending, n);
    drop(x);
    let mut x = SyncEngine::open(&db, &id)?;
    r.interrupt.set(true);
    assert!(x.push(&r).is_err());
    assert_eq!(r.items.borrow().len(), 1);
    assert_eq!(x.run(&a, &p, &r, false)?.sent, n - 1);
    // Acknowledged echoes need no inbox rows or second secure tree scan.
    x.pull(&r)?;
    assert_eq!(x.counts()?.incoming, 0);
    assert_eq!(x.run(&a, &p, &r, false)?.sent, 0);
    let local = a.read().unwrap().export_tree()?;
    assert!(
        String::from_utf8_lossy(local["secret0.md"].as_ref().unwrap()).contains("private-field")
    );
    for (_, d) in r.items.borrow().iter() {
        assert!(!String::from_utf8_lossy(d).contains("private-content"))
    }
    r.corrupt.set(true);
    assert!(y.run(&b, &q, &r, false).is_err());
    assert!(b.read().unwrap().export_tree()?.is_empty());
    r.corrupt.set(false);
    b.read().unwrap().lock();
    assert_eq!(y.run(&b, &q, &r, false)?.incoming, n);
    b.read().unwrap().unlock("master-one-2-3")?;
    y.run(&b, &q, &r, false)?;
    assert_eq!(local, b.read().unwrap().export_tree()?);
    let mut updated = local.clone();
    for i in 0..2 {
        updated
            .get_mut(&format!("secret{i}.md"))
            .unwrap()
            .as_mut()
            .unwrap()
            .push(33);
    }
    a.read().unwrap().replace_secure(&updated)?;
    assert_eq!(x.run(&a, &p, &r, false)?.sent, 2);
    y.run(&b, &q, &r, false)?;
    assert_eq!(updated, b.read().unwrap().export_tree()?);
    updated.remove("secret0.md");
    a.read().unwrap().replace_secure(&updated)?;
    assert_eq!(x.run(&a, &p, &r, false)?.sent, 1);
    y.run(&b, &q, &r, false)?;
    assert_eq!(updated, b.read().unwrap().export_tree()?);
    a.read().unwrap().replace_secure(&Tree::new())?;
    assert!(x.run(&a, &p, &r, false).is_err());
    assert_eq!(r.items.borrow().len(), n + 3);
    drop(x);
    assert!(!String::from_utf8_lossy(&std::fs::read(db)?).contains("secret0.md"));
    Ok(())
}
#[test]
fn offline_reopen_tamper_lock_mass_delete() -> Result<()> {
    pair(100)
}
#[test]
#[ignore = "large disk I/O test"]
fn ten_thousand() -> Result<()> {
    pair(10_000)
}

#[test]
fn attachment_and_folder_moves_keep_identity() -> Result<()> {
    let t = tempfile::tempdir()?;
    let p = t.path().join("a");
    let q = t.path().join("b");
    let (k, _) = KeyManager::create(VaultMode::Secure, "master-two-3-4")?;
    let id = k.header.id.clone();
    let b = RwLock::new(Vault::create_secure(
        &q,
        k.header.unlock("master-two-3-4")?,
        &Tree::new(),
    )?);
    let a = RwLock::new(Vault::create_secure(
        &p,
        k,
        &Tree::from([("assets/nested/a.png".into(), Some(vec![7, 0, 1]))]),
    )?);
    let mut x = SyncEngine::open(&t.path().join("x"), &id)?;
    let mut y = SyncEngine::open(&t.path().join("y"), &id)?;
    let r = Cloud::default();
    assert_eq!(x.run(&a, &p, &r, false)?.sent, 3);
    assert_eq!(y.run(&b, &q, &r, false)?.sent, 0);
    b.read().unwrap().replace_secure(&Tree::from([(
        "assets/moved/a.png".into(),
        Some(vec![7, 0, 1]),
    )]))?;
    assert_eq!(y.run(&b, &q, &r, false)?.sent, 2);
    assert!(
        r.items.borrow()[3..]
            .iter()
            .all(|(op, _)| op.base == 1 && !op.deleted)
    );
    x.run(&a, &p, &r, false)?;
    assert_eq!(
        a.read().unwrap().export_tree()?,
        b.read().unwrap().export_tree()?
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn windows_plain_reopen_and_move() -> Result<()> {
    use mynote_core::UpdateNoteInput;
    use std::fs;
    let t = tempfile::tempdir()?;
    let p = t.path().join("plain-a");
    let q = t.path().join("plain-b");
    fs::create_dir_all(&p)?;
    fs::create_dir_all(&q)?;
    let (k, _) = KeyManager::create(VaultMode::Plain, "plain-password-a")?;
    let id = k.header.id.clone();
    engine::remember(&p, &k)?;
    engine::remember(&q, &k)?;
    drop(k);
    fs::write(
        p.join("原文.md"),
        "---\nextra: 我的自定义字段\n---\n笔记内容",
    )?;
    let a = RwLock::new(Vault::open(p.clone())?);
    let b = RwLock::new(Vault::open(q.clone())?);
    let mut x = SyncEngine::open(&t.path().join("first"), &id)?;
    let mut y = SyncEngine::open(&t.path().join("second"), &id)?;
    let r = Cloud::default();
    assert_eq!(x.run(&a, &p, &r, false)?.sent, 1);
    y.run(&b, &q, &r, false)?;
    let raw = fs::read_to_string(q.join("原文.md"))?;
    assert!(raw.contains("我的自定义字段") && raw.contains("笔记内容"));
    let note = b.read().unwrap().list_notes(&Default::default())?.remove(0);
    b.read().unwrap().update_note(
        &note.id,
        UpdateNoteInput {
            title: Some("新标题".into()),
            ..Default::default()
        },
    )?;
    assert_eq!(y.run(&b, &q, &r, false)?.sent, 1);
    x.run(&a, &p, &r, false)?;
    assert_eq!(a.read().unwrap().get_note(&note.id)?.title, "新标题");
    assert!(fs::read_to_string(p.join("新标题.md"))?.contains("我的自定义字段"));
    let file = mynote_core::config_file_path()
        .parent()
        .unwrap()
        .join("credentials")
        .join(format!("plain-{id}.bin"));
    fs::remove_file(file)?;
    Ok(())
}

#[test]
#[ignore = "isolated miniflare instance"]
fn account_spaces() -> Result<()> {
    let url = local_url(8813);
    let url = url.as_str();
    let password = "test-account-password";
    let owner = CloudClient::login(
        url,
        "testowner",
        password,
        "local-only-fixture-for-integration-tests",
        "bootstrap",
    )?;
    owner.end_session()?;
    let (first, k, _, admin) = CloudClient::sign_in(url, "testowner", password, "a")?;
    assert!(admin);
    let (second, k2, _, _) = CloudClient::sign_in(url, "testowner", password, "b")?;
    assert_eq!(k.header, k2.header);
    let other = "independent-password";
    first.create_member("second", other)?;
    assert!(first.create_member("second", other).is_err());
    let (member, mut m, _, admin) = CloudClient::sign_in(url, "second", other, "c")?;
    assert!(!admin);
    assert!(member.create_member("third", other).is_err());
    assert!(member.join(&k).is_err());
    assert!(first.join(&m).is_err());
    assert!(member.revoke(first.device()).is_err());
    assert_eq!(member.devices()?.len(), 1);
    member.revoke("others")?;
    assert_eq!(second.devices()?.len(), 2);
    let data = m.seal("fixture", "one", b"saved")?;
    member.change_home_password("second", "changed-test-password", &mut m)?;
    assert!(CloudClient::sign_in(url, "second", other, "c").is_err());
    let (third, after, _, _) = CloudClient::sign_in(url, "second", "changed-test-password", "c")?;
    assert_eq!(&*after.open("fixture", "one", &data)?, b"saved");
    assert_eq!(second.devices()?.len(), 2);
    third.end_session()?;
    member.end_session()?;
    first.end_session()?;
    second.end_session()?;
    Ok(())
}

#[test]
fn lost_ack_then_offline_edit_or_undo() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (key, _) = KeyManager::create(VaultMode::Secure, "unit-test-passphrase")?;
    let id = key.header.id.clone();
    let root = temp.path().join("a");
    let db = temp.path().join("x");
    let file = |body: &str| {
        Tree::from([(
            "test.md".to_owned(),
            Some(format!("---\nid: unique-id\ntitle: Example\n---\n{body}").into_bytes()),
        )])
    };
    let a = RwLock::new(Vault::create_secure(&root, key, &file("original"))?);
    let cloud = Cloud::default();
    let mut x = SyncEngine::open(&db, &id)?;
    x.run(&a, &root, &cloud, false)?;
    let original = a.read().unwrap().export_tree()?;
    let mut latest = original.clone();
    latest
        .get_mut("test.md")
        .unwrap()
        .as_mut()
        .unwrap()
        .extend_from_slice(b" latest");
    for tree in [original.clone(), latest] {
        a.read().unwrap().replace_secure(&file("draft"))?;
        cloud.interrupt.set(true);
        assert!(x.run(&a, &root, &cloud, false).is_err());
        drop(x);
        x = SyncEngine::open(&db, &id)?;
        a.read().unwrap().replace_secure(&tree)?;
        x.stage(&mut a.write().unwrap(), false)?;
        let report = x.run(&a, &root, &cloud, false)?;
        assert_eq!(report.conflicts, 0);
        assert_eq!(report.sent, 1);
        assert_eq!(a.read().unwrap().export_tree()?, tree);
        assert_eq!(x.run(&a, &root, &cloud, false)?.sent, 0);
    }
    Ok(())
}

#[test]
fn damaged_inbox_refetches_after_restart() -> Result<()> {
    let t = tempfile::tempdir()?;
    let (key, _) = KeyManager::create(VaultMode::Secure, "unit-test-passphrase")?;
    let id = key.header.id.clone();
    let p = t.path().join("first");
    let q = t.path().join("second");
    let db = t.path().join("db");
    let b = RwLock::new(Vault::create_secure(
        &q,
        key.header.unlock("unit-test-passphrase")?,
        &Tree::new(),
    )?);
    let a = RwLock::new(Vault::create_secure(
        &p,
        key,
        &Tree::from([("note.md".to_owned(), Some(b"content".to_vec()))]),
    )?);
    let cloud = Cloud::default();
    SyncEngine::open(&t.path().join("first.db"), &id)?.run(&a, &p, &cloud, false)?;
    SyncEngine::open(&db, &id)?.pull(&cloud)?;
    rusqlite::Connection::open(&db)?.execute("UPDATE inbox SET data = x'00'", [])?;
    let mut x = SyncEngine::open(&db, &id)?;
    cloud.corrupt.set(true);
    assert!(x.run(&b, &q, &cloud, false).is_err());
    assert!(b.read().unwrap().export_tree()?.is_empty());
    cloud.corrupt.set(false);
    x.run(&b, &q, &cloud, false)?;
    assert_eq!(
        b.read().unwrap().export_tree()?,
        a.read().unwrap().export_tree()?
    );
    Ok(())
}

#[test]
fn archive_sync_preserves_concurrent_edits_and_isolates_plain_vault() -> Result<()> {
    let t = tempfile::tempdir()?;
    let (key, _) = KeyManager::create(VaultMode::Secure, "unit-test-passphrase")?;
    let id = key.header.id.clone();
    let p = t.path().join("a");
    let q = t.path().join("b");
    let b = RwLock::new(Vault::create_secure(
        &q,
        key.header.unlock("unit-test-passphrase")?,
        &Tree::new(),
    )?);
    let a = RwLock::new(Vault::create_secure(&p, key, &Tree::new())?);
    let local = Vault::open(t.path().join("local"))?;
    let input = mynote_core::CreateNoteInput {
        title: Some("客户资料".into()),
        body: Some("初稿".into()),
        ..Default::default()
    };
    let independent = local.create_note(input.clone())?;
    let note = a.read().unwrap().create_note(input)?;
    let cloud = Cloud::default();
    let mut x = SyncEngine::open(&t.path().join("x"), &id)?;
    let mut y = SyncEngine::open(&t.path().join("y"), &id)?;
    x.run(&a, &p, &cloud, false)?;
    y.run(&b, &q, &cloud, false)?;
    for (from, to, body) in [(None, Some(123), "补充一"), (Some(123), None, "补充二")] {
        a.read().unwrap().set_archived_at(&note.id, from, to)?;
        b.read().unwrap().update_note(
            &note.id,
            mynote_core::UpdateNoteInput {
                append: Some(body.into()),
                ..Default::default()
            },
        )?;
        assert_eq!(x.run(&a, &p, &cloud, false)?.sent, 1);
        assert_eq!(y.run(&b, &q, &cloud, false)?.conflicts, 0);
        assert_eq!(x.run(&a, &p, &cloud, false)?.conflicts, 0);
        for vault in [&a, &b] {
            let merged = vault.read().unwrap().get_note(&note.id)?;
            assert_eq!(merged.archived_at, to);
            assert!(merged.body.ends_with(body));
        }
        assert_eq!(local.get_note(&independent.id)?.archived_at, None);
    }
    // One device pins and later undoes; the other edits between the two.
    let original = a.read().unwrap().get_note(&note.id)?;
    let pinned = a.read().unwrap().update_note(
        &note.id,
        mynote_core::UpdateNoteInput {
            pinned: Some(true),
            ..Default::default()
        },
    )?;
    let inverse = mynote_core::vault::UndoNote::metadata(&original, &pinned).unwrap();
    x.run(&a, &p, &cloud, false)?;
    y.run(&b, &q, &cloud, false)?;
    assert!(b.read().unwrap().get_note(&note.id)?.pinned);
    b.read().unwrap().update_note(
        &note.id,
        mynote_core::UpdateNoteInput {
            append: Some("远端修改".into()),
            ..Default::default()
        },
    )?;
    y.run(&b, &q, &cloud, false)?;
    x.run(&a, &p, &cloud, false)?;
    a.read().unwrap().undo_notes(vec![inverse])?;
    x.run(&a, &p, &cloud, false)?;
    y.run(&b, &q, &cloud, false)?;
    for v in [&a, &b] {
        let current = v.read().unwrap().get_note(&note.id)?;
        assert!(!current.pinned && current.body.ends_with("远端修改"));
    }
    let local_copy = local.get_note(&independent.id)?;
    assert!(!local_copy.pinned && local_copy.body == "初稿");
    Ok(())
}

#[test]
fn concurrent_non_overlapping_edits_three_way_merge_without_conflict() -> Result<()> {
    let t = tempfile::tempdir()?;
    let (key, _) = KeyManager::create(VaultMode::Secure, "unit-test-passphrase")?;
    let id = key.header.id.clone();
    let p = t.path().join("win");
    let q = t.path().join("mac");
    let base_md = "---\nid: note-merge-1\ntitle: Roadmap\ncreated: 2026-01-01T00:00:00.000Z\nupdated: 2026-01-01T00:00:00.000Z\npinned: false\nsource: user\ntags:\n- plan\n---\n\n# Section 1\nOld line A\n\n# Section 2\nMiddle unchanged\n\n# Section 3\nOld line B\n";
    let a = RwLock::new(Vault::create_secure(
        &p,
        key.header.unlock("unit-test-passphrase")?,
        &Tree::from([("Roadmap.md".to_owned(), Some(base_md.as_bytes().to_vec()))]),
    )?);
    let b = RwLock::new(Vault::create_secure(&q, key, &Tree::new())?);
    let cloud = Cloud::default();
    let mut x = SyncEngine::open(&t.path().join("x.db"), &id)?;
    let mut y = SyncEngine::open(&t.path().join("y.db"), &id)?;

    // Initial sync: both devices share the exact base revision.
    assert_eq!(x.run(&a, &p, &cloud, false)?.sent, 1);
    assert!(y.run(&b, &q, &cloud, false)?.changed);

    // Device A edits Section 1 and adds tag `win`.
    let win_md = "---\nid: note-merge-1\ntitle: Roadmap\ncreated: 2026-01-01T00:00:00.000Z\nupdated: 2026-01-02T00:00:00.000Z\npinned: true\nsource: user\ntags:\n- plan\n- win\n---\n\n# Section 1\nWindows updated line A\n\n# Section 2\nMiddle unchanged\n\n# Section 3\nOld line B\n";
    a.read().unwrap().replace_secure(&Tree::from([(
        "Roadmap.md".to_owned(),
        Some(win_md.as_bytes().to_vec()),
    )]))?;

    // Device B edits Section 3 and adds tag `mac` before pulling Device A's edit.
    let mac_md = "---\nid: note-merge-1\ntitle: Roadmap\ncreated: 2026-01-01T00:00:00.000Z\nupdated: 2026-01-03T00:00:00.000Z\npinned: false\nsource: user\ntags:\n- plan\n- mac\n---\n\n# Section 1\nOld line A\n\n# Section 2\nMiddle unchanged\n\n# Section 3\nmacOS updated line B\n";
    b.read().unwrap().replace_secure(&Tree::from([(
        "Roadmap.md".to_owned(),
        Some(mac_md.as_bytes().to_vec()),
    )]))?;

    // Device A pushes first.
    assert_eq!(x.run(&a, &p, &cloud, false)?.sent, 1);
    // Device B pulls + 3-way merges + pushes merged note in one run with ZERO conflicts!
    let rep_b = y.run(&b, &q, &cloud, false)?;
    assert_eq!(rep_b.conflicts, 0);
    assert_eq!(rep_b.sent, 1);
    // Device A pulls the clean merged result.
    let rep_a = x.run(&a, &p, &cloud, false)?;
    assert_eq!(rep_a.conflicts, 0);
    assert!(rep_a.changed);

    assert_eq!(
        a.read().unwrap().export_tree()?,
        b.read().unwrap().export_tree()?
    );
    let note = a.read().unwrap().get_note("note-merge-1")?;
    assert!(note.pinned);
    assert!(note.tags.iter().any(|t| t == "plan"));
    assert!(note.tags.iter().any(|t| t == "win"));
    assert!(note.tags.iter().any(|t| t == "mac"));
    assert!(note.body.contains("Windows updated line A"));
    assert!(note.body.contains("macOS updated line B"));
    Ok(())
}

#[test]
fn offline_folder_and_overlapping_shortened_note_converge() -> Result<()> {
    let t = tempfile::tempdir()?;
    let (key, _) = KeyManager::create(VaultMode::Secure, "unit-test-passphrase")?;
    let id = key.header.id.clone();
    let p = t.path().join("first");
    let q = t.path().join("second");
    let note = |body: &str| {
        Tree::from([(
            "folder/test.md".to_owned(),
            Some(
                format!(
                    "---\nid: test-note\ntitle: Test\ncreated: date\nupdated: date\n---\n\n{body}"
                )
                .into_bytes(),
            ),
        )])
    };
    let a = RwLock::new(Vault::create_secure(
        &p,
        key.header.unlock("unit-test-passphrase")?,
        &note("Price: 100"),
    )?);
    let b = RwLock::new(Vault::create_secure(
        &q,
        key,
        &Tree::from([("folder".to_owned(), None)]),
    )?);
    let cloud = Cloud::default();
    let mut x = SyncEngine::open(&t.path().join("x"), &id)?;
    let mut y = SyncEngine::open(&t.path().join("y"), &id)?;
    x.run(&a, &p, &cloud, false)?;
    y.run(&b, &q, &cloud, false)?;
    x.run(&a, &p, &cloud, false)?;
    assert_eq!(a.read().unwrap().export_tree()?.len(), 2);
    assert_eq!(
        a.read().unwrap().export_tree()?,
        b.read().unwrap().export_tree()?
    );

    // The shorter replacement is a prefix of the other, but neither is a continuation.
    a.read().unwrap().replace_secure(&note("Price: 2"))?;
    b.read().unwrap().replace_secure(&note("Price: 23"))?;
    x.run(&a, &p, &cloud, false)?;
    assert_eq!(y.run(&b, &q, &cloud, false)?.conflicts, 1);
    x.run(&a, &p, &cloud, false)?;
    let tree = a.read().unwrap().export_tree()?;
    assert_eq!(tree, b.read().unwrap().export_tree()?);
    let bodies = tree
        .values()
        .flatten()
        .map(|v| std::str::from_utf8(v).unwrap())
        .collect::<Vec<_>>();
    assert!(bodies.iter().any(|s| s.ends_with("Price: 2")));
    assert!(bodies.iter().any(|s| s.ends_with("Price: 23")));
    Ok(())
}

#[test]
fn overlapping_same_line_edit_still_preserves_conflict_copy() -> Result<()> {
    let t = tempfile::tempdir()?;
    let (key, _) = KeyManager::create(VaultMode::Secure, "unit-test-passphrase")?;
    let id = key.header.id.clone();
    let p = t.path().join("win");
    let q = t.path().join("mac");
    let base_md = "---\nid: note-conflict-1\ntitle: Shared\ncreated: 2026-01-01T00:00:00.000Z\nupdated: 2026-01-01T00:00:00.000Z\npinned: false\nsource: user\n---\n\nSame line\n";
    let a = RwLock::new(Vault::create_secure(
        &p,
        key.header.unlock("unit-test-passphrase")?,
        &Tree::from([("Shared.md".to_owned(), Some(base_md.as_bytes().to_vec()))]),
    )?);
    let b = RwLock::new(Vault::create_secure(&q, key, &Tree::new())?);
    let cloud = Cloud::default();
    let mut x = SyncEngine::open(&t.path().join("x.db"), &id)?;
    let mut y = SyncEngine::open(&t.path().join("y.db"), &id)?;
    x.run(&a, &p, &cloud, false)?;
    y.run(&b, &q, &cloud, false)?;

    let win_md = base_md.replace("Same line", "Windows version");
    let mac_md = base_md.replace("Same line", "macOS version");
    a.read().unwrap().replace_secure(&Tree::from([(
        "Shared.md".to_owned(),
        Some(win_md.as_bytes().to_vec()),
    )]))?;
    b.read().unwrap().replace_secure(&Tree::from([(
        "Shared.md".to_owned(),
        Some(mac_md.as_bytes().to_vec()),
    )]))?;

    x.run(&a, &p, &cloud, false)?;
    let rep_b = y.run(&b, &q, &cloud, false)?;
    assert_eq!(rep_b.conflicts, 1);
    let conflicts = y.note_conflicts(&b.read().unwrap())?;
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].1.as_deref(), Some("note-conflict-1"));
    assert_ne!(conflicts[0].0, "note-conflict-1");
    y.acknowledge()?;
    assert!(y.note_conflicts(&b.read().unwrap())?.is_empty());
    x.run(&a, &p, &cloud, false)?;
    assert_eq!(a.read().unwrap().export_tree()?.len(), 2);
    assert_eq!(
        a.read().unwrap().export_tree()?,
        b.read().unwrap().export_tree()?
    );
    Ok(())
}

#[test]
fn two_secure_devices_create_edit_and_recover_todos_offline() -> Result<()> {
    use mynote_core::todos::TodoItem;
    let temp = tempfile::tempdir()?;
    let (key, _) = KeyManager::create(VaultMode::Secure, "offline-test-passphrase")?;
    let id = key.header.id.clone();
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    let a = RwLock::new(Vault::create_secure(
        &first,
        key.header.unlock("offline-test-passphrase")?,
        &Tree::new(),
    )?);
    let b = RwLock::new(Vault::create_secure(&second, key, &Tree::new())?);
    let cloud = Cloud::default();
    let mut x = SyncEngine::open(&temp.path().join("one.db"), &id)?;
    let mut y = SyncEngine::open(&temp.path().join("two.db"), &id)?;
    let t = TodoItem::new("核对账单".into(), "2026-12-15".into());
    let other = TodoItem::new("整理资料".into(), "2026-12-16".into());
    a.read().unwrap().change_todos(&[(None, Some(t.clone()))])?;
    b.read()
        .unwrap()
        .change_todos(&[(None, Some(other.clone()))])?;
    x.run(&a, &first, &cloud, false)?;
    assert_eq!(y.run(&b, &second, &cloud, false)?.conflicts, 0);
    x.run(&a, &first, &cloud, false)?;
    assert_eq!(a.read().unwrap().load_todos()?.items.len(), 2);
    let mut edit = t.clone();
    edit.text = "核对上月账单".into();
    let mut tick = t.clone();
    tick.done = true;
    tick.completed_at = Some(t.created_at + 1);
    a.read()
        .unwrap()
        .change_todos(&[(Some(t.clone()), Some(edit))])?;
    b.read()
        .unwrap()
        .change_todos(&[(Some(t.clone()), Some(tick))])?;
    x.run(&a, &first, &cloud, false)?;
    assert_eq!(y.run(&b, &second, &cloud, false)?.conflicts, 0);
    x.run(&a, &first, &cloud, false)?;
    let merged = a.read().unwrap().load_todos()?;
    assert_eq!(merged, b.read().unwrap().load_todos()?);
    assert!(
        merged
            .items
            .iter()
            .any(|i| i.text == "核对上月账单" && i.done)
    );
    // Deleting on one replica must not erase the offline edit on the other.
    let mut offline = other.clone();
    offline.text = "保留离线修改".into();
    a.read()
        .unwrap()
        .change_todos(&[(Some(other.clone()), None)])?;
    b.read()
        .unwrap()
        .change_todos(&[(Some(other), Some(offline))])?;
    x.run(&a, &first, &cloud, false)?;
    assert_eq!(y.run(&b, &second, &cloud, false)?.conflicts, 1);
    let vault = b.read().unwrap();
    assert!(vault.list_notes(&Default::default())?.is_empty());
    let copies = vault.todo_conflicts()?;
    assert_eq!(copies.len(), 1);
    let restored = vault.recover_todos(&copies[0])?;
    assert!(restored.items.iter().any(|t| t.text == "保留离线修改"));
    assert_eq!(restored.items.len(), 2);
    Ok(())
}

#[test]
fn corrupted_download_keeps_only_complete_verified_batches() -> Result<()> {
    use mynote_core::key_manager::id;
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("sync.db");
    let mut engine = SyncEngine::open(&root, &id())?;
    let cloud = Cloud::default();
    for i in 0..10 {
        let bytes = vec![i];
        let op = protocol::SyncOperation {
            object: id(),
            op: id(),
            base: 0,
            deleted: false,
            digest: protocol::digest(&bytes),
            key_version: 1,
            seq: 0,
            device: String::new(),
        };
        cloud.commit(&op, &bytes)?;
    }
    cloud.items.borrow_mut()[6].1 = vec![99];
    assert!(engine.pull(&cloud).is_err());
    assert_eq!(engine.counts()?.incoming, 4);
    cloud.items.borrow_mut()[6].1 = vec![6];
    engine.pull(&cloud)?;
    assert_eq!(engine.counts()?.incoming, 10);
    Ok(())
}
