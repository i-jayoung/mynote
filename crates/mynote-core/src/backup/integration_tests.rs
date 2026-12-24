use super::*;
use tempfile::tempdir;

#[test]
fn old_config_and_provider_defaults() {
    let config: crate::AppConfig = serde_json::from_str(
        r#"{"vaultPath":"x","apiPort":7878,"apiEnabled":false,"apiToken":"a"}"#,
    )
    .unwrap();
    assert_eq!(config.backup, BackupConfig::default());
    assert_eq!(config.backup.keep_count, 10);
    assert!(!config.backup.backup_on_close);
}

#[test]
fn damaged_or_untrusted_archive_cannot_replace_vault() {
    let vault = tempdir().unwrap();
    let rollback = tempdir().unwrap();
    let note = vault.path().join("a.md");
    fs::write(&note, b"abcd").unwrap();
    let (_, _, manifest) = create_backup_archive(vault.path(), false).unwrap();
    fs::write(&note, b"safe").unwrap();
    assert_ne!(
        manifest.vault_fingerprint,
        compute_vault_fingerprint(vault.path(), false).unwrap()
    );
    for name in [
        "a.md",
        "../a.md",
        "C:/a.md",
        "..\\a.md",
        "a.md:evil.md",
        "a.md. ",
        ".git/config",
        "assets/NUL.txt",
        "assets/../a.md",
    ] {
        let mut zip = ZipWriter::new(Cursor::new(vec![]));
        let opts = SimpleFileOptions::default();
        zip.start_file(name, opts).unwrap();
        zip.write_all(b"evil").unwrap();
        zip.start_file(MANIFEST_NAME, opts).unwrap();
        zip.write_all(&serde_json::to_vec(&manifest).unwrap())
            .unwrap();
        let zip = zip.finish().unwrap().into_inner();
        assert!(
            restore_with_rollback(&zip, vault.path(), rollback.path()).is_err(),
            "{name}"
        );
        assert_eq!(fs::read(&note).unwrap(), b"safe");
        assert_eq!(fs::read_dir(rollback.path()).unwrap().count(), 0);
    }
    let missing = ZipWriter::new(Cursor::new(vec![]));
    let missing = missing.finish().unwrap().into_inner();
    assert!(restore_with_rollback(&missing, vault.path(), rollback.path()).is_err());
    assert_eq!(fs::read(note).unwrap(), b"safe");
}

#[test]
fn snapshot_failure_or_file_conflict_preserves_existing_notes() {
    let source = tempdir().unwrap();
    let target = tempdir().unwrap();
    let rollback = tempdir().unwrap();
    fs::create_dir(source.path().join("z")).unwrap();
    fs::write(source.path().join("z/next.md"), "next").unwrap();
    fs::write(source.path().join("a.md"), "new").unwrap();
    let (_, bytes, _) = create_backup_archive(source.path(), true).unwrap();
    let note = target.path().join("a.md");
    fs::write(&note, "old").unwrap();
    let blocked = rollback.path().join("blocked");
    fs::write(&blocked, b"file").unwrap();
    assert!(restore_with_rollback(&bytes, target.path(), &blocked).is_err());
    assert_eq!(fs::read(&note).unwrap(), b"old");
    fs::write(target.path().join("z"), b"occupied").unwrap();
    assert!(restore_with_rollback(&bytes, target.path(), rollback.path()).is_err());
    assert_eq!(fs::read(&note).unwrap(), b"old");
    assert_eq!(fs::read(target.path().join("z")).unwrap(), b"occupied");
}

#[test]
fn archive_survives_backup_without_trash() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let safety = tempdir()?;
    let v = crate::Vault::open(dir.path().to_owned())?;
    let asset = v.save_asset("sample.txt", b"archive fixture")?;
    let n = v.create_note(crate::CreateNoteInput {
        title: Some("归档备份".into()),
        folder: Some("资料/项目".into()),
        body: Some(format!("[sample]({asset})")),
        ..Default::default()
    })?;
    v.set_archived_at(&n.id, None, Some(555))?;
    let (_, bytes, _) = create_backup_archive(dir.path(), false)?;
    v.set_archived_at(&n.id, Some(555), None)?;
    drop(v);
    restore_with_rollback(&bytes, dir.path(), safety.path())?;
    let restored = crate::Vault::open(dir.path().to_owned())?.get_note(&n.id)?;
    assert_eq!(restored.archived_at, Some(555));
    assert_eq!(restored.updated, n.updated);
    assert_eq!(restored.rel_path, n.rel_path);
    assert_eq!(restored.body, n.body);
    assert_eq!(fs::read(dir.path().join(asset))?, b"archive fixture");
    Ok(())
}

#[test]
fn trash_scope_and_local_safety_copy() {
    let vault = tempdir().unwrap();
    let root = vault.path();
    let rollback = tempdir().unwrap();
    fs::create_dir_all(root.join("deep/empty")).unwrap();
    fs::create_dir(root.join(".trash")).unwrap();
    fs::write(root.join("a.md"), b"first").unwrap();
    fs::write(root.join(".trash/t.md"), b"deleted").unwrap();
    fs::write(root.join("config.json"), b"private").unwrap();
    fs::write(root.join("manifest.json"), b"user-owned").unwrap();
    let (_, bytes, m) = create_backup_archive(root, false).unwrap();
    assert_eq!((m.file_count, m.total_bytes), (1, 5));
    let (_, with_trash, m) = create_backup_archive(root, true).unwrap();
    assert_eq!(m.file_count, 2);
    fs::write(root.join("a.md"), b"edited").unwrap();
    fs::write(root.join(".trash/t.md"), b"later").unwrap();
    let result = restore_with_rollback(&bytes, root, rollback.path()).unwrap();
    assert!(root.join("deep/empty").is_dir());
    assert_eq!(fs::read(root.join(".trash/t.md")).unwrap(), b"later");
    assert_eq!(fs::read(root.join("a.md")).unwrap(), b"first");
    restore_with_rollback(&with_trash, root, rollback.path()).unwrap();
    assert_eq!(fs::read(root.join(".trash/t.md")).unwrap(), b"deleted");
    let safety = fs::read(result.safety_backup_path.unwrap()).unwrap();
    restore_with_rollback(&safety, root, rollback.path()).unwrap();
    assert_eq!(fs::read(root.join("a.md")).unwrap(), b"edited");
    assert_eq!(fs::read(root.join("manifest.json")).unwrap(), b"user-owned");
    assert_eq!(fs::read(root.join("config.json")).unwrap(), b"private");
}

#[test]
fn prune_only_recognized_files_and_reject_nested_target() {
    let vault = tempdir().unwrap();
    let dest = tempdir().unwrap();
    let mut cfg = BackupConfig::default();
    let nested = vault.path().join("nested/target");
    cfg.local.target_dir = nested.display().to_string();
    assert!(test_backup_connection(&cfg, vault.path()).is_err());
    assert!(!nested.exists());
    cfg.local.target_dir = dest.path().display().to_string();
    cfg.keep_count = 2;
    fs::write(dest.path().join("mynote-backup-personal.zip"), b"keep").unwrap();
    for name in ["20250201-000000", "20250202-000000", "20250203-000000"] {
        fs::write(
            dest.path().join(format!("mynote-backup-{name}.zip")),
            b"archive",
        )
        .unwrap();
    }
    let BackupRunResult::Completed {
        pruned,
        archive_name,
        ..
    } = run_backup(&cfg, vault.path(), true).unwrap()
    else {
        panic!()
    };
    assert_eq!(pruned, 0);
    assert!(dest.path().join("mynote-backup-personal.zip").exists());
    assert!(
        dest.path()
            .join("mynote-backup-20250203-000000.zip")
            .exists()
    );
    assert!(dest.path().join(&archive_name).exists());
    assert!(delete_remote_backup(&cfg, "../other.zip").is_err());
    delete_remote_backup(&cfg, &archive_name).unwrap();
    assert_eq!(list_remote_backups(&cfg).unwrap().len(), 3);

    cfg.keep_count = 1;
    let other = tempdir().unwrap();
    run_backup(&cfg, vault.path(), true).unwrap();
    run_backup(&cfg, other.path(), true).unwrap();
    run_backup(&cfg, vault.path(), true).unwrap();
    let names = list_remote_backups(&cfg).unwrap();
    assert_eq!(names.len(), 5);
    let owners: std::collections::HashSet<_> = names
        .iter()
        .filter_map(|item| backup_owner(&item.name))
        .collect();
    assert_eq!(owners.len(), 2);
    let visible = names
        .iter()
        .filter(|item| belongs_to_vault(&item.name, vault.path(), None).unwrap())
        .count();
    assert_eq!(visible, 4);
    for item in names
        .iter()
        .filter(|item| backup_owner(&item.name).is_some())
    {
        assert_ne!(
            belongs_to_vault(&item.name, vault.path(), None).unwrap(),
            belongs_to_vault(&item.name, other.path(), None).unwrap()
        );
    }
}

#[test]
fn single_recovery_verifies_archive_keeps_ciphertext_and_leaves_original() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let vault = crate::Vault::open(dir.path().into())?;
    let original = vault.create_with_password(
        crate::CreateNoteInput {
            title: Some("单篇".into()),
            body: Some("敏感文本".into()),
            ..Default::default()
        },
        Some("test123"),
    )?;
    let (_, archive, _) = create_backup_archive(dir.path(), false)?;
    let mut recovered = None;
    verified_notes(&archive, |path, raw| {
        if path == original.rel_path {
            recovered = Some(vault.recover_copy(path, raw)?);
        }
        Ok(())
    })?;
    let recovered = recovered.unwrap();
    assert!(recovered.encrypted);
    assert_ne!(recovered.id, original.id);
    assert_ne!(recovered.file_path, original.file_path);
    assert_eq!(vault.get_note(&original.id)?.body, recovered.body);
    assert_eq!(
        vault
            .decrypt_note_content(&recovered.id, "test123", false)?
            .body
            .trim(),
        "敏感文本"
    );
    assert!(verified_notes(&archive[..archive.len() / 2], |_, _| panic!()).is_err());
    Ok(())
}

#[test]
fn encrypted_body_is_copied_verbatim() {
    let temp = tempdir().unwrap();
    let vault = crate::Vault::open(temp.path().to_owned()).unwrap();
    let note = vault
        .create_note(crate::CreateNoteInput {
            body: Some("test confidential body".into()),
            title: Some("secret".into()),
            ..Default::default()
        })
        .unwrap();
    vault.encrypt_note(&note.id, "unit test only").unwrap();
    let (_, bytes, _) = create_backup_archive(temp.path(), false).unwrap();
    let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut found = false;
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).unwrap();
        if !file.name().unwrap().ends_with(".md") {
            continue;
        }
        let mut data = String::new();
        file.read_to_string(&mut data).unwrap();
        assert!(!data.contains("test confidential body"));
        assert_eq!(
            data,
            fs::read_to_string(temp.path().join(file.name().unwrap().as_ref())).unwrap()
        );
        if data.contains(&note.id) {
            found = true;
        }
    }
    assert!(found);
}

// Loopback HTTP fixtures use synthetic data exclusively, never a user's account.
fn server(responses: Vec<String>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    use std::io::{BufRead, BufReader};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let thread = std::thread::spawn(move || {
        let mut requests = vec![];
        for response in responses {
            let (mut conn, _) = listener.accept().unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut reader = BufReader::new(&conn);
            let mut request = String::new();
            let mut size = 0;
            loop {
                let mut line = String::new();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if let Some(len) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
                    size = len.trim().parse().unwrap();
                }
                request.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            let mut bytes = vec![0; size];
            reader.read_exact(&mut bytes).unwrap();
            request.push_str(&String::from_utf8_lossy(&bytes));
            requests.push(request);
            write!(
                conn,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{response}",
                response.len()
            )
            .unwrap();
        }
        requests
    });
    (base, thread)
}

const NAME: &str = "mynote-backup-20261213-080000.zip";

#[test]
fn webdav_roundtrip_and_auth() {
    let (endpoint, server) = server(vec![
        "".into(),
        "".into(),
        format!(
            "<multistatus xmlns='DAV:'><response><href>/notes/{NAME}</href></response></multistatus>"
        ),
        "archive".into(),
        "".into(),
    ]);
    let dav = WebDavProvider::new(WebDavBackupConfig {
        endpoint,
        username: "user".into(),
        password: "pass".into(),
        remote_dir: "notes".into(),
    })
    .unwrap();
    dav.upload(NAME, b"archive").unwrap();
    assert_eq!(dav.list().unwrap()[0].name, NAME);
    assert_eq!(dav.download(NAME).unwrap(), b"archive");
    dav.delete(NAME).unwrap();
    let requests = server.join().unwrap();
    for (req, method) in requests
        .iter()
        .zip(["MKCOL", "PUT", "PROPFIND", "GET", "DELETE"])
    {
        assert!(req.starts_with(&format!("{method} /notes")));
        assert!(req.contains("Basic dXNlcjpwYXNz"));
    }
}

#[test]
fn s3_pagination_and_signed_requests() {
    let (endpoint,server)=server(vec!["".into(),"<ListBucketResult><IsTruncated>true</IsTruncated><NextContinuationToken>x+y</NextContinuationToken></ListBucketResult>".into(),format!("<ListBucketResult><Contents><Key>MyNoteBackups/{NAME}</Key></Contents></ListBucketResult>"),"archive".into(),"".into()]);
    let s3 = S3Provider::new(S3BackupConfig {
        endpoint,
        access_key_id: "key".into(),
        secret_access_key: "private".into(),
        bucket: "test".into(),
        ..Default::default()
    })
    .unwrap();
    s3.upload(NAME, b"archive").unwrap();
    assert_eq!(s3.list().unwrap()[0].name, NAME);
    assert_eq!(s3.download(NAME).unwrap(), b"archive");
    s3.delete(NAME).unwrap();
    let requests = server.join().unwrap();
    assert!(requests[2].contains("continuation-token=x%2By"));
    for req in requests {
        assert!(req.contains("AWS4-HMAC-SHA256 Credential=key/"));
        assert!(!req.contains("private"));
        assert!(req.contains("/test/"));
    }
}

fn mock_git(host: GitHostKind, base: String) -> GitProvider {
    let mut git = GitProvider::new(GitBackupConfig {
        host,
        repo: "test/repo".into(),
        token: "test_token".into(),
        branch: "backup".into(),
        ..Default::default()
    })
    .unwrap();
    git.base = base;
    git
}

#[test]
fn git_apis_private_check_and_content_lifecycle() {
    for host in [GitHostKind::GitHub, GitHostKind::Gitee] {
        let (url, public) = server(vec![r#"{"private":false}"#.into()]);
        assert!(mock_git(host, url).upload(NAME, b"archive").is_err());
        assert_eq!(public.join().unwrap().len(), 1);
        let entry =
            serde_json::json!({"name":NAME,"sha":"abc123","type":"file","size":7}).to_string();
        let mut replies = vec![
            r#"{"private":true,"permissions":{"push":true}}"#.into(),
            "{}".into(),
            format!("[{entry}]"),
        ];
        if host == GitHostKind::GitHub {
            replies.push("archive".into());
        } else {
            replies.extend([entry.clone(), r#"{"content":"YXJjaGl2ZQ=="}"#.into()]);
        }
        replies.extend([entry, "{}".into()]);
        let (url, thread) = server(replies);
        let git = mock_git(host, url);
        git.upload(NAME, b"archive").unwrap();
        assert_eq!(git.list().unwrap()[0].name, NAME);
        assert_eq!(git.download(NAME).unwrap(), b"archive");
        git.delete(NAME).unwrap();
        let req = thread.join().unwrap();
        assert!(req[1].contains("YXJjaGl2ZQ=="));
        assert!(req[2].contains("ref=backup"));
        assert!(req.last().unwrap().starts_with("DELETE "));
        assert!(req.last().unwrap().contains("abc123"));
        if host == GitHostKind::GitHub {
            assert!(req[1].starts_with("PUT "));
            assert!(req.iter().all(|s| s.contains("Bearer test_token")));
        } else {
            assert!(req[1].starts_with("POST "));
            assert!(req.iter().all(|s| s.contains("access_token")));
        }
    }
}

#[test]
fn restore_v036_zip_and_assets() -> anyhow::Result<()> {
    let root = tempdir()?;
    let rollback = tempdir()?;
    let data = include_bytes!("../../tests/legacy-036.zip");
    restore_with_rollback(data, root.path(), rollback.path())?;
    assert_eq!(
        fs::read_to_string(root.path().join("旧版.md"))?,
        "# 旧笔记\n\n正文"
    );
    assert_eq!(fs::read(root.path().join("assets/test.dat"))?, [7, 0, 3]);
    Ok(())
}
