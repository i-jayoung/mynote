use anyhow::Result;
use mynote_core::{
    CreateNoteInput, NoteSummary, Vault,
    todos::{FILE, TodoItem, TodoStore},
};
use std::fs;

#[test]
fn migration_keeps_both_todo_stores_reachable() -> Result<()> {
    let src = tempfile::tempdir()?;
    let dst = tempfile::tempdir()?;
    for (dir, text) in [(&src, "原库"), (&dst, "目标库")] {
        let v = Vault::open_existing_plain(dir.path().into())?;
        v.change_todos(&[(None, Some(TodoItem::new(text.into(), "2026-12-15".into())))])?;
    }
    mynote_core::migrate_vault(src.path(), dst.path())?;
    let v = Vault::open_existing_plain(dst.path().into())?;
    let copies = v.todo_conflicts()?;
    assert_eq!(copies.len(), 1);
    assert_eq!(v.load_todos()?.items[0].text, "目标库");
    assert_eq!(v.recover_todos(&copies[0])?.items.len(), 2);
    Ok(())
}

#[test]
fn interrupted_catalog_refresh_never_pairs_old_metadata_with_new_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let v = Vault::open_existing_plain(dir.path().into())?;
    let note = v.create_note(CreateNoteInput {
        title: Some("旧标题".into()),
        body: Some("- [ ] 原任务".into()),
        ..Default::default()
    })?;
    v.visit_catalog(|_| true)?;
    let raw = fs::read_to_string(&note.file_path)?;
    fs::write(
        &note.file_path,
        raw.replace("旧标题", "新标题")
            .replacen("---\n", "---\nignore_tasks: true\n", 1),
    )?;
    // Simulate closing the app after scanning but before index_catalog.
    v.visit_catalog(|_| true)?;
    drop(v);
    let reopened = Vault::open_existing_plain(dir.path().into())?;
    let mut seen = Vec::new();
    reopened.visit_catalog(|n| {
        seen.push((n.title.clone(), n.ignore_tasks));
        true
    })?;
    assert_eq!(seen, [("新标题".to_string(), true)]);
    Ok(())
}

#[test]
fn stale_task_delete_cannot_retarget_a_different_duplicate() -> Result<()> {
    use mynote_core::{
        knowledge::Document,
        todos::{LineEdit, edit_lines},
    };
    let dir = tempfile::tempdir()?;
    let v = Vault::open_existing_plain(dir.path().into())?;
    let mut note = v.create_note(CreateNoteInput {
        body: Some("- [ ] A\n- [ ] A\n".into()),
        ..Default::default()
    })?;
    let selected = Document::parse(&note).tasks.remove(1);
    note.body = "- [ ] A\n- [ ] B\n".into();
    assert!(edit_lines(&note, &[(selected, LineEdit::Delete)]).is_err());
    Ok(())
}

#[test]
fn altered_copy_is_invisible_and_import_is_idempotent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let v = Vault::open_existing_plain(dir.path().into())?;
    let mut left = TodoItem::new("保留本地".into(), "2026-12-15".into());
    v.change_todos(&[(None, Some(left.clone()))])?;
    left.text = "另一台设备修改".into();
    let alternate = TodoStore {
        version: 2,
        items: vec![left],
    }
    .encode()?;
    let file = "_mynote_todos（冲突副本-abcdef00）.md";
    let nested = dir.path().join("手册");
    fs::create_dir(&nested)?;
    fs::write(nested.join("改名.md"), &alternate)?;
    assert_eq!(v.list_folders()?[0].note_count, 0);
    for _ in 0..2 {
        fs::write(dir.path().join(file), &alternate)?;
        assert!(v.list_notes(&Default::default())?.is_empty());
        let conflicts = v.todo_conflicts()?;
        assert_eq!(conflicts, [file]);
        let store = v.recover_todos(file)?;
        assert_eq!(store.items.len(), 2);
        assert!(store.items.iter().any(|t| t.text == "保留本地"));
        assert!(v.todo_conflicts()?.is_empty());
    }
    Ok(())
}

#[test]
fn legacy_store_is_not_migrated_on_read() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let v = Vault::open_existing_plain(dir.path().into())?;
    let old = r#"---
id: mynote_todos_store
title: 待办事项
kind: mynote-todos
version: 1
---
- [ ] 原有待办 <!-- todo:{"id":"t_001","list":"inbox","due":"2026-12-16","c":1797280000000,"u":1797280100000} -->
  - [ ] 旧版子任务 <!-- sub:s_01 -->
  > 旧版备注
"#;
    let path = dir.path().join(FILE);
    fs::write(&path, old)?;
    let store = v.load_todos()?;
    assert_eq!(store.version, 1);
    assert_eq!(fs::read_to_string(&path)?, old);
    let item = TodoItem::new("新增".to_owned(), "2026-12-20".to_owned());
    let migrated = v.change_todos(&[(None, Some(item))])?;
    assert_eq!(migrated.version, 2);
    assert_eq!(migrated.items.len(), 2);
    assert!(
        fs::read_dir(v.data_dir()?)?
            .flatten()
            .any(|f| f.file_name().to_string_lossy().starts_with("todo-v1-"))
    );
    Ok(())
}

#[test]
fn invalid_sqlite_and_external_updates_do_not_change_source() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let v = Vault::open_existing_plain(dir.path().into())?;
    let home = v.data_dir()?;
    fs::create_dir_all(&home)?;
    fs::write(home.join("index.sqlite"), b"bad header")?;
    assert!(v.cached_catalog()?.is_empty());
    let note = v.create_note(CreateNoteInput {
        title: Some("内容".into()),
        body: Some("- [ ] 旧任务".into()),
        ..Default::default()
    })?;
    for pass in 0..3 {
        let mut rows = vec![];
        v.visit_catalog(|n| {
            rows.push(NoteSummary::from(n));
            true
        })?;
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0]
                .snippet
                .contains(if pass == 2 { "新任务" } else { "旧任务" })
        );
        v.index_catalog(&rows)?;
        if pass == 1 {
            let raw = fs::read_to_string(&note.file_path)?;
            fs::write(&note.file_path, raw.replace("旧任务", "新任务"))?;
        }
    }
    assert!(v.cached_catalog()?[0].snippet.is_empty());
    assert!(
        v.change_task_note(&note, Some(String::new()), None)
            .is_err()
    );
    assert!(v.get_note(&note.id)?.body.contains("新任务"));
    Ok(())
}
