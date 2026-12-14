use mynote_core::Note;
use mynote_core::knowledge::Document;
pub(super) use mynote_core::knowledge::locate;
use std::collections::HashMap;

pub(super) struct Catalog {
    root: std::path::PathBuf,
    pub notes: Vec<mynote_core::NoteSummary>,
    pub index: Index,
    pub folders: Vec<mynote_core::FolderInfo>,
    pub trash: Vec<mynote_core::NoteSummary>,
    /// True when the startup thread already completed a full scan (cold cache fallback),
    /// allowing `MyNoteApp` to skip the redundant post-window `start_catalog` scan.
    pub full_ready: bool,
}

impl Catalog {
    fn load(backend: &super::AppBackend, allow_cold_scan: bool) -> Option<Self> {
        let root = {
            let vault = backend.vault.read().ok()?;
            if vault.secure() {
                return None;
            }
            vault.root().to_owned()
        };
        if let Ok(vault) = backend.vault.read()
            && vault.root() == root
            && !vault.secure()
            && let Ok(notes) = vault.cached_catalog()
            && !notes.is_empty()
        {
            drop(vault);
            let mut index = Index::default();
            for note in &notes {
                index.add_metadata(note);
            }
            return Some(Self {
                root,
                notes,
                index,
                folders: Vec::new(),
                trash: Vec::new(),
                full_ready: false,
            });
        }
        if !allow_cold_scan {
            return None;
        }
        // Cold start (first open or empty index.sqlite): scan immediately on the startup thread
        // while GPUI initializes GPU/fonts so normal vaults display all notes on frame 1 without
        // ever flashing "正在索引… / 正在读取笔记…".
        let vault = mynote_core::Vault::open_existing_plain(root.clone()).ok()?;
        let mut index = Index::default();
        let notes = vault
            .list_with_visitor(&mynote_core::SearchFilter::default(), |note| {
                index.update(note)
            })
            .ok()?;
        let folders = vault.list_folders().unwrap_or_default();
        let trash = vault.list_trash().unwrap_or_default();
        Some(Self {
            root,
            notes,
            index,
            folders,
            trash,
            full_ready: true,
        })
    }
}

/// Read the disposable catalog (or complete a cold scan for small/medium vaults)
/// while the application initializes the GPU and fonts.
#[derive(Default)]
pub(crate) struct StartupCatalog(Option<std::thread::JoinHandle<Option<Catalog>>>);

impl StartupCatalog {
    pub(crate) fn start(backend: &std::sync::Arc<super::AppBackend>) -> Self {
        if backend.config.read().unwrap().secure {
            return Self::default();
        }
        let backend = backend.clone();
        Self(
            std::thread::Builder::new()
                .name("catalog".into())
                .spawn(move || Catalog::load(&backend, true))
                .ok(),
        )
    }

    pub(super) fn take(
        self,
        backend: &super::AppBackend,
        root: &std::path::Path,
    ) -> Option<Catalog> {
        let catalog = match self.0 {
            Some(task) => {
                // Wait briefly (up to 60ms) if the startup thread is nearly done;
                // never block window creation on huge 10k-note cold vaults.
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(60);
                while !task.is_finished() && std::time::Instant::now() < deadline {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                if task.is_finished() {
                    task.join().ok().flatten()
                } else {
                    None
                }
            }
            None => Catalog::load(backend, false),
        }?;
        (catalog.root == root && backend.vault.read().ok()?.root() == root).then_some(catalog)
    }
}

#[derive(Default)]
pub(super) struct Index {
    documents: HashMap<String, (String, String, String)>,
    pub knowledge: HashMap<String, Document>,
    pub relations: std::cell::RefCell<Option<super::knowledge::Relations>>,
}

impl Index {
    pub fn add_metadata(&mut self, note: &mynote_core::NoteSummary) {
        self.documents.insert(
            note.id.clone(),
            (
                format!("{}\n{}\n{}", note.title, note.folder, note.tags.join(" ")).to_lowercase(),
                String::new(),
                String::new(),
            ),
        );
    }

    pub fn update(&mut self, note: &Note) {
        self.relations.get_mut().take();
        self.knowledge
            .insert(note.id.clone(), Document::parse(note));
        self.documents.insert(
            note.id.clone(),
            (
                format!("{}\n{}\n{}", note.title, note.folder, note.tags.join(" ")).to_lowercase(),
                if note.encrypted {
                    String::new()
                } else {
                    note.body.to_lowercase()
                },
                if note.encrypted {
                    String::new()
                } else {
                    note.body.clone()
                },
            ),
        );
    }

    pub fn transfer(&mut self, id: &str, previous: &mut Self) {
        if let Some(data) = previous.documents.remove(id) {
            self.documents.insert(id.into(), data);
        }
        if let Some(data) = previous.knowledge.remove(id) {
            self.knowledge.insert(id.into(), data);
        }
    }

    pub fn same_body(&self, left: &str, right: &str) -> bool {
        self.documents
            .get(left)
            .zip(self.documents.get(right))
            .is_some_and(|(first, second)| {
                !first.2.trim().is_empty() && first.2.trim() == second.2.trim()
            })
    }

    pub fn matches(&self, id: &str, query: &str) -> bool {
        query.is_empty()
            || self
                .documents
                .get(id)
                .is_some_and(|(metadata, body, _)| metadata.contains(query) || body.contains(query))
    }

    pub fn snippet(&self, id: &str, query: &str) -> Option<String> {
        if query.is_empty() {
            return None;
        }
        let body = &self.documents.get(id)?.2;
        Some(mynote_core::knowledge::snippet(body, locate(body, query)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "creates 10,000 temporary Markdown files"]
    fn benchmark_ten_thousand_notes() -> anyhow::Result<()> {
        use std::time::Instant;
        fn measure(name: &str, mut operation: impl FnMut()) {
            let mut times = Vec::new();
            operation();
            for _ in 0..40 {
                let start = Instant::now();
                operation();
                times.push(start.elapsed());
            }
            times.sort();
            println!("{name} P50 {:?} P95 {:?}", times[19], times[37]);
        }
        let dir = tempfile::tempdir()?;
        for number in 0..10_000 {
            let body = format!(
                "---\nid: n{number}\ntitle: 开发笔记 {number}\n---\n\n{}\n\nfn parse_{number}() {{}}\n",
                "中文搜索与 Markdown editor. ".repeat(20)
            );
            std::fs::write(dir.path().join(format!("{number}.md")), body)?;
        }
        let vault = mynote_core::Vault::open(dir.path().into())?;
        let mut index = Index::default();
        let start = Instant::now();
        let notes = vault.list_with_visitor(&Default::default(), |note| index.update(note))?;
        assert_eq!(notes.len(), 10_000);
        vault.index_catalog(&notes)?;
        println!("cold build {:?}", start.elapsed());
        let target = notes[5000].id.clone();
        let reopened = mynote_core::Vault::open(dir.path().into())?;
        measure("SQLite metadata", || {
            assert_eq!(reopened.cached_catalog().unwrap().len(), 10_000)
        });
        measure("body contains", || {
            assert_eq!(
                notes
                    .iter()
                    .filter(|note| index.matches(&note.id, "parse_9853("))
                    .count(),
                1
            )
        });
        measure("single file read", || {
            assert_eq!(reopened.get_note(&target).unwrap().id, target)
        });
        Ok(())
    }

    #[test]
    fn results_are_utf8_safe_and_exclude_encrypted_text() {
        let text = format!("İ{}\n```\n🚀 搜索AbC\n```", "正文".repeat(3000));
        let hit = locate(&text, "搜索abc").unwrap();
        assert_eq!(&text[hit], "搜索AbC");
        let folder = tempfile::tempdir().unwrap();
        let vault = mynote_core::Vault::open(folder.path().into()).unwrap();
        let mut note = vault
            .create_note(mynote_core::CreateNoteInput {
                body: Some(text),
                ..Default::default()
            })
            .unwrap();
        let mut index = Index::default();
        index.update(&note);
        assert!(index.matches(&note.id, "搜索abc"));
        note.encrypted = true;
        index.update(&note);
        assert!(!index.matches(&note.id, "搜索abc"));
    }
}
