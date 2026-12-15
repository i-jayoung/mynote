use crate::{NoteSummary, Vault};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

fn safe_markdown(path: &Path) -> bool {
    !crate::todos::reserved(&path.to_string_lossy()) && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("md")) &&
        path.components().all(|segment| matches!(segment, Component::Normal(name)
            if !name.to_string_lossy().starts_with('.') && !matches!(name.to_str(), Some("assets"|"node_modules"|"__pycache__"))))
}

impl Vault {
    pub(crate) fn location_db(&self) -> Result<Connection> {
        anyhow::ensure!(!self.secure(), "安全库仅使用内存索引");
        let dir = self.data_dir()?;
        std::fs::create_dir_all(&dir)?;
        let db = Connection::open(dir.join("index.sqlite"))?;
        let _ = db.busy_timeout(std::time::Duration::from_millis(500));
        let _ = db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;");
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS stamps_v1(path TEXT PRIMARY KEY, size INTEGER, mtime INTEGER, digest INTEGER, id TEXT);
            CREATE TABLE IF NOT EXISTS paths(id TEXT PRIMARY KEY, path TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS catalog(id TEXT PRIMARY KEY, summary BLOB NOT NULL);",
        )?;
        Ok(db)
    }

    pub(crate) fn cache_summary(&self, note: &crate::Note) {
        if self.secure() {
            return;
        }
        // The Markdown write has already succeeded. The cache is disposable.
        let mut metadata = NoteSummary::from(note);
        metadata.snippet.clear();
        if let Ok(bytes) = serde_json::to_vec(&metadata)
            && let Ok(db) = self.location_db()
        {
            let _ = db.execute(
                "INSERT OR REPLACE INTO catalog VALUES (?1, ?2)",
                params![note.id, bytes],
            );
        }
    }

    pub fn cached_catalog(&self) -> Result<Vec<NoteSummary>> {
        match self.read_catalog() {
            Ok(rows) => Ok(rows),
            Err(e) => {
                // Rebuild only a proven corrupt disposable database. A busy or
                // read-only database is left alone.
                if !self.secure()
                    && e.downcast_ref::<rusqlite::Error>()
                        .and_then(|e| e.sqlite_error_code())
                        .is_some_and(|code| {
                            matches!(
                                code,
                                rusqlite::ErrorCode::DatabaseCorrupt
                                    | rusqlite::ErrorCode::NotADatabase
                            )
                        })
                {
                    let dir = self.data_dir()?;
                    let suffix = crate::key_manager::id();
                    for name in ["index.sqlite", "index.sqlite-wal", "index.sqlite-shm"] {
                        let src = dir.join(name);
                        if src.try_exists()? {
                            std::fs::rename(&src, dir.join(format!("{name}.{suffix}.damaged")))?;
                        }
                    }
                    return self.read_catalog();
                }
                Err(e)
            }
        }
    }
    fn read_catalog(&self) -> Result<Vec<NoteSummary>> {
        let db = self.location_db()?;
        let mut query = db.prepare("SELECT summary FROM catalog")?;
        let mut rows = query.query([])?;
        let mut notes = Vec::new();
        while let Some(row) = rows.next()? {
            let note: NoteSummary = serde_json::from_slice(row.get_ref(0)?.as_blob()?)?;
            if note.id != "mynote_todos_store"
                && Path::new(&note.file_path)
                    .strip_prefix(&self.root)
                    .is_ok_and(safe_markdown)
            {
                notes.push(note);
            }
        }
        self.locations.lock().unwrap().extend(
            notes
                .iter()
                .map(|note| (note.id.clone(), PathBuf::from(&note.file_path))),
        );
        notes.sort_by_key(|note| std::cmp::Reverse((note.pinned, note.updated)));
        Ok(notes)
    }

    pub fn index_catalog(&self, notes: &[NoteSummary]) -> Result<()> {
        let mut db = self.location_db()?;
        let transaction = db.transaction()?;
        transaction.execute_batch("CREATE TEMP TABLE seen(id TEXT PRIMARY KEY)")?;
        {
            let mut mark = transaction.prepare("INSERT OR IGNORE INTO seen VALUES (?1)")?;
            let mut insert=transaction.prepare("INSERT INTO catalog VALUES (?1, ?2)
                ON CONFLICT(id) DO UPDATE SET summary=excluded.summary WHERE catalog.summary!=excluded.summary")?;
            for note in notes {
                let mut metadata = note.clone();
                metadata.snippet.clear();
                mark.execute([&note.id])?;
                insert.execute(params![note.id, serde_json::to_vec(&metadata)?])?;
            }
        }
        transaction.execute(
            "DELETE FROM catalog WHERE id NOT IN (SELECT id FROM seen)",
            [],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn cached_location(&self, id: &str) -> Option<PathBuf> {
        if self.secure() {
            return None;
        }
        let relative: String = self
            .location_db()
            .ok()?
            .query_row("SELECT path FROM paths WHERE id=?1", [id], |row| row.get(0))
            .optional()
            .ok()??;
        safe_markdown(Path::new(&relative)).then(|| self.root.join(relative))
    }

    pub(crate) fn remember_path(&self, id: &str, path: &Path) {
        if self.secure() {
            let _ = self.with_store(|_| {
                self.locations
                    .lock()
                    .unwrap()
                    .insert(id.to_owned(), path.to_owned());
                Ok(())
            });
            return;
        }
        let changed = self
            .locations
            .lock()
            .unwrap()
            .insert(id.to_owned(), path.to_owned())
            .as_deref()
            != Some(path);
        if changed
            && let Ok(relative) = path.strip_prefix(&self.root)
            && let Some(relative) = relative.to_str()
            && let Ok(db) = self.location_db()
        {
            let _ = db.execute(
                "INSERT OR REPLACE INTO paths VALUES (?1, ?2)",
                params![id, relative],
            );
        }
    }

    pub(crate) fn refresh_paths(&self, paths: HashMap<String, PathBuf>) {
        let previous = {
            let mut current = self.locations.lock().unwrap();
            if *current == paths {
                return;
            }
            std::mem::replace(&mut *current, paths.clone())
        };
        let Ok(mut db) = self.location_db() else {
            return;
        };
        let mut update = || -> Result<()> {
            let transaction = db.transaction()?;
            {
                let mut insert = transaction.prepare("INSERT INTO paths VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET path=excluded.path WHERE paths.path != excluded.path")?;
                for (id, path) in &paths {
                    if previous.get(id) != Some(path)
                        && let Some(relative) = path.strip_prefix(&self.root)?.to_str()
                    {
                        insert.execute(params![id, relative])?;
                    }
                }
            }
            for id in previous.keys().filter(|id| !paths.contains_key(*id)) {
                transaction.execute("DELETE FROM paths WHERE id=?1", [id])?;
            }
            transaction.commit()?;
            Ok(())
        };
        let _ = update();
    }

    pub(crate) fn forget_path(&self, id: &str) {
        self.locations.lock().unwrap().remove(id);
        if !self.secure()
            && let Ok(db) = self.location_db()
        {
            let _ = db.execute("DELETE FROM paths WHERE id=?1", [id]);
            let _ = db.execute("DELETE FROM catalog WHERE id=?1", [id]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_refresh_single_summary_without_a_scan() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::open(dir.path().into())?;
        let note = vault.create_note(crate::CreateNoteInput::default())?;
        let id = &note.id;
        let cached = || {
            vault
                .cached_catalog()
                .unwrap()
                .into_iter()
                .find(|item| &item.id == id)
        };
        assert!(cached().is_some());
        vault.update_note(
            id,
            crate::UpdateNoteInput {
                title: Some("已修改".into()),
                ..Default::default()
            },
        )?;
        assert_eq!(cached().unwrap().title, "已修改");
        vault.delete_note(id)?;
        assert!(cached().is_none());
        vault.restore_note(id)?;
        assert_eq!(cached().unwrap().title, "已修改");
        Ok(())
    }

    #[test]
    fn catalog_excludes_body_and_reconciles_external_deletes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::open(dir.path().into())?;
        let note = vault.create_note(crate::CreateNoteInput {
            body: Some("PRIVATE_BODY_326".into()),
            ..Default::default()
        })?;
        vault.index_catalog(&vault.list_notes(&Default::default())?)?;
        let other = Vault::open(dir.path().into())?;
        assert!(
            other
                .cached_catalog()?
                .iter()
                .any(|item| item.id == note.id && item.snippet.is_empty())
        );
        let bytes = std::fs::read(vault.data_dir()?.join("index.sqlite"))?;
        assert!(!String::from_utf8_lossy(&bytes).contains("PRIVATE_BODY_326"));
        std::fs::remove_file(&note.file_path)?;
        other.index_catalog(&other.list_notes(&Default::default())?)?;
        assert!(
            !vault
                .cached_catalog()?
                .iter()
                .any(|item| item.id == note.id)
        );
        Ok(())
    }

    #[test]
    fn index_is_optional_and_cannot_read_hidden_or_outside_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::open(dir.path().to_owned())?;
        let note = vault.create_note(crate::CreateNoteInput::default())?;
        let reopened = Vault::open(dir.path().to_owned())?;
        assert_eq!(
            reopened.cached_location(&note.id),
            Some(PathBuf::from(&note.file_path))
        );
        for path in [
            "../secret.md",
            ".trash/secret.md",
            "assets/secret.md",
            "/outside.md",
            "script.exe",
        ] {
            reopened.location_db()?.execute(
                "UPDATE paths SET path=?1 WHERE id=?2",
                params![path, note.id],
            )?;
            assert!(reopened.cached_location(&note.id).is_none());
        }
        assert_eq!(reopened.get_note(&note.id)?.id, note.id);
        reopened.delete_note(&note.id)?;
        assert!(reopened.get_note(&note.id).is_err());
        Ok(())
    }
}
