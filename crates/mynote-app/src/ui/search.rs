use mynote_core::Note;
use mynote_core::knowledge::Document;
pub(super) use mynote_core::knowledge::locate;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use super::workspace::Workspace;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
pub(super) struct Catalog {
    pub notes: Vec<mynote_core::NoteSummary>,
    pub index: Index,
    pub folders: Vec<mynote_core::FolderInfo>,
    pub trash: Vec<mynote_core::NoteSummary>,
    pub tags: Vec<mynote_core::TagInfo>,
    pub complete: bool,
}
pub(super) enum Stage {
    Session(Box<anyhow::Result<Option<Workspace>>>),
    Data(Box<Catalog>),
    Failed,
}
#[derive(Default)]
pub(crate) struct StartupCatalog(pub(super) Option<(std::path::PathBuf, UnboundedReceiver<Stage>)>);
impl StartupCatalog {
    pub(crate) fn start(backend: &std::sync::Arc<super::AppBackend>) -> Self {
        let root = backend.config.read().unwrap().vault_path.clone();
        let path = root.clone();
        let backend = backend.clone();
        let (tx, rx) = unbounded_channel();
        let job = std::thread::Builder::new()
            .name("catalog".into())
            .spawn(move || {
                let run = || -> anyhow::Result<()> {
                    let guard = backend
                        .vault
                        .read()
                        .map_err(|_| anyhow::anyhow!("笔记库不可用"))?;
                    if guard.locked() || guard.root() != path {
                        return Ok(());
                    }
                    let v = &*guard;
                    let workspace = Workspace::load(v);
                    let last = workspace
                        .as_ref()
                        .ok()
                        .and_then(Option::as_ref)
                        .and_then(Workspace::id)
                        .map(str::to_owned);
                    if tx.send(Stage::Session(Box::new(workspace))).is_err() {
                        return Ok(());
                    }
                    let mut notes = if v.secure() {
                        vec![]
                    } else {
                        v.cached_catalog().unwrap_or_default()
                    };
                    let warm = !notes.is_empty();
                    if warm {
                        let mut index = Index::default();
                        for n in &notes {
                            index.add_metadata(n);
                        }
                        let active = last.as_deref().or_else(|| {
                            notes
                                .iter()
                                .find(|n| n.archived_at.is_none())
                                .map(|n| n.id.as_str())
                        });
                        if let Some(n) = active.and_then(|id| v.known_note(id)) {
                            index.update(&n)
                        }
                        if tx
                            .send(Stage::Data(Box::new(Catalog {
                                notes: std::mem::take(&mut notes),
                                index,
                                folders: vec![],
                                tags: vec![],
                                trash: vec![],
                                complete: false,
                            })))
                            .is_err()
                        {
                            return Ok(());
                        }
                    }
                    let mut index = Index::default();
                    let folders = v.visit_catalog(|note| {
                        if tx.is_closed() {
                            return false;
                        }
                        notes.push(note.into());
                        index.update(note);
                        if !warm && notes.len() == 48 {
                            let mut batch = Index::default();
                            for row in &notes {
                                if let Some(n) = index.cached(&row.id) {
                                    batch.update(n)
                                }
                            }
                            return tx
                                .send(Stage::Data(Box::new(Catalog {
                                    notes: notes.clone(),
                                    index: batch,
                                    folders: vec![],
                                    tags: vec![],
                                    trash: vec![],
                                    complete: false,
                                })))
                                .is_ok();
                        }
                        true
                    })?;
                    if tx.is_closed() {
                        return Ok(());
                    }
                    notes.sort_by_key(|n| std::cmp::Reverse((n.pinned, n.updated)));
                    let tags = mynote_core::Vault::count_tags(
                        notes
                            .iter()
                            .filter(|n| n.archived_at.is_none())
                            .flat_map(|n| n.tags.iter().cloned()),
                    );
                    let cache = (!v.secure()).then(|| notes.clone());
                    let data = Catalog {
                        notes,
                        index,
                        folders,
                        trash: v.list_trash()?,
                        tags,
                        complete: true,
                    };
                    if tx.send(Stage::Data(Box::new(data))).is_ok()
                        && let Some(cache) = cache
                    {
                        let _ = v.index_catalog(&cache);
                    }
                    Ok(())
                };
                if run().is_err() {
                    let _ = tx.send(Stage::Failed);
                }
            });
        if job.is_err() {
            return Self::default();
        }
        Self(Some((root, rx)))
    }
}

#[derive(Default)]
struct IndexedNote {
    aliases: String,
    files: Vec<(String, String)>,
    metadata: String,
    body: String,
    note: Option<std::sync::Arc<Note>>,
    // A redraw with the same filter only needs to look up the previous result.
    last_match: Cell<Option<(u64, bool)>>,
}

#[derive(Default)]
struct Query {
    text: String,
    generation: u64,
}

#[derive(Default)]
pub(super) struct Index {
    documents: HashMap<String, IndexedNote>,
    query: RefCell<Query>,
    pub revision: u64,
    pending: usize,
    due: std::collections::BTreeMap<jiff::civil::Date, usize>,
    pending_dates: HashMap<String, Vec<Option<jiff::civil::Date>>>,
    pub knowledge: HashMap<String, Document>,
    pub relations: std::cell::RefCell<Option<super::knowledge::Relations>>,
}

impl Index {
    pub fn add_metadata(&mut self, note: &mynote_core::NoteSummary) {
        self.documents.insert(
            note.id.clone(),
            IndexedNote {
                aliases: super::finder::aliases(&note.title),
                metadata: format!("{}\n{}\n{}", note.title, note.folder, note.tags.join(" "))
                    .to_lowercase(),
                ..Default::default()
            },
        );
    }

    fn track_dates(&mut self, id: &str, dates: Vec<Option<jiff::civil::Date>>) {
        if let Some(old) = self.pending_dates.remove(id) {
            self.pending -= old.len();
            for d in old.into_iter().flatten() {
                if let Some(n) = self.due.get_mut(&d) {
                    *n -= 1;
                    if *n == 0 {
                        self.due.remove(&d);
                    }
                }
            }
        }
        if dates.is_empty() {
            return;
        }
        self.pending += dates.len();
        for d in dates.iter().flatten() {
            *self.due.entry(*d).or_default() += 1
        }
        self.pending_dates.insert(id.to_string(), dates);
    }
    pub fn task_counts(&self, day: jiff::civil::Date) -> (usize, usize) {
        (self.pending, self.due.range(..day).map(|(_, n)| n).sum())
    }
    pub fn update(&mut self, note: &Note) {
        self.revision += 1;
        self.relations.get_mut().take();
        let doc = Document::parse(note);
        let dates = doc
            .tasks
            .iter()
            .filter(|t| !t.checked)
            .map(|t| {
                mynote_core::todos::dates(&t.text)
                    .next()
                    .or_else(|| mynote_core::todos::valid_date(&note.title))
            })
            .collect();
        self.track_dates(&note.id, dates);
        self.knowledge.insert(note.id.clone(), doc);
        self.documents.insert(
            note.id.clone(),
            IndexedNote {
                aliases: super::finder::aliases(&note.title),
                metadata: format!("{}\n{}\n{}", note.title, note.folder, note.tags.join(" "))
                    .to_lowercase(),
                files: if note.encrypted {
                    vec![]
                } else {
                    super::assets::indexed_files(&note.body)
                },
                body: if note.encrypted {
                    String::new()
                } else {
                    note.body.to_lowercase()
                },
                note: (!note.encrypted).then(|| std::sync::Arc::new(note.clone())),
                ..Default::default()
            },
        );
    }

    pub fn transfer(&mut self, id: &str, previous: &mut Self) {
        self.track_dates(id, previous.pending_dates.remove(id).unwrap_or_default());
        if let Some(data) = previous.documents.remove(id) {
            // Query generations are local to each catalog.
            data.last_match.set(None);
            self.documents.insert(id.into(), data);
        }
        if let Some(data) = previous.knowledge.remove(id) {
            self.knowledge.insert(id.into(), data);
        }
    }

    pub fn aliases(&self, id: &str) -> &str {
        self.documents.get(id).map_or("", |d| d.aliases.as_str())
    }
    pub fn files(&self, id: &str) -> &[(String, String)] {
        self.documents.get(id).map_or(&[], |d| d.files.as_slice())
    }
    pub fn set_archived(&mut self, id: &str, at: Option<i64>) {
        if let Some(note) = self.documents.get_mut(id).and_then(|doc| doc.note.as_mut()) {
            std::sync::Arc::make_mut(note).archived_at = at;
        }
        self.revision += 1;
    }
    pub fn cached(&self, id: &str) -> Option<&Note> {
        self.documents.get(id)?.note.as_deref()
    }
    pub fn same_body(&self, left: &str, right: &str) -> bool {
        self.cached(left)
            .zip(self.cached(right))
            .is_some_and(|(first, second)| {
                !first.body.trim().is_empty() && first.body.trim() == second.body.trim()
            })
    }

    pub fn matches(&self, id: &str, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let Some(doc) = self.documents.get(id) else {
            return false;
        };
        // Don't retain or compare a large paste on every row.
        let scan = || doc.metadata.contains(query) || doc.body.contains(query);
        if query.len() > 256 {
            return scan();
        }
        let mut current = self.query.borrow_mut();
        if current.text != query {
            current.text = query.to_owned();
            current.generation += 1;
        }
        if let Some((generation, matched)) = doc.last_match.get()
            && generation == current.generation
        {
            return matched;
        }
        let matched = scan();
        doc.last_match.set(Some((current.generation, matched)));
        matched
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
        let mut query = "parse_9853(";
        measure("body contains (new query)", || {
            query = if query == "parse_9853(" {
                "parse_3285("
            } else {
                "parse_9853("
            };
            assert_eq!(
                notes
                    .iter()
                    .filter(|note| index.matches(&note.id, query))
                    .count(),
                1
            )
        });
        measure("body contains (same query)", || {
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
    fn matches_refresh_after_edits_and_catalog_transfer() -> anyhow::Result<()> {
        let folder = tempfile::tempdir()?;
        let vault = mynote_core::Vault::open(folder.path().into())?;
        let mut note = vault.create_note(mynote_core::CreateNoteInput {
            body: Some("第一版".into()),
            ..Default::default()
        })?;
        let mut old = Index::default();
        let mut fresh = Index::default();
        old.update(&note);
        fresh.update(&note);
        assert!(old.matches(&note.id, "第一版"));
        assert!(!fresh.matches(&note.id, "第二版"));
        fresh.transfer(&note.id, &mut old);
        assert!(!fresh.matches(&note.id, "第二版"));
        note.body = "第二版".into();
        fresh.update(&note);
        assert!(fresh.matches(&note.id, "第二版"));
        assert!(!fresh.matches(&note.id, "第一版"));
        assert!(fresh.matches(&note.id, ""));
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
