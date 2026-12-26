//! The desktop todo document is synced as Markdown but never indexed as a note.
use crate::{
    Note, UpdateNoteInput, Vault,
    knowledge::{Document, TaskLine},
};
use anyhow::{Context, Result, ensure};
use jiff::{Span, civil::Date};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const FILE: &str = "_mynote_todos.md";
pub fn reserved(path: &str) -> bool {
    path.eq_ignore_ascii_case(FILE)
        || (path.starts_with("_mynote_todos（冲突副本-") && path.ends_with("）.md"))
}
pub fn marked(raw: &str) -> bool {
    if !raw.contains("mynote-todos") {
        return false;
    }
    let mut lines = raw.trim_start_matches('\u{feff}').lines();
    lines.next() == Some("---")
        && lines.take_while(|l| *l != "---").any(|l| {
            l.split_once(':').is_some_and(|(k, v)| {
                k.trim_matches([' ', '\'', '"']) == "kind"
                    && v.split('#')
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .trim_matches(['\'', '"'])
                        == "mynote-todos"
            })
        })
}
pub fn valid_date(s: &str) -> Option<Date> {
    (s.len() == 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-')
        .then(|| s.parse::<Date>().ok())
        .flatten()
        .filter(|d| d.to_string() == s)
}
pub fn dates(text: &str) -> impl Iterator<Item = Date> + '_ {
    text.as_bytes().windows(10).filter_map(|v| {
        if v[4] == b'-' && v[7] == b'-' {
            valid_date(std::str::from_utf8(v).ok()?)
        } else {
            None
        }
    })
}
pub fn next_monday(today: Date) -> Date {
    today.saturating_add(Span::new().days(7 - today.weekday().to_monday_zero_offset()))
}
/// Full JSON-serializable view of an independent todo for API / MCP responses.
/// (`TodoItem` skips `text` and `done` during serialization for inline Markdown storage.)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoRecord {
    pub id: String,
    pub text: String,
    pub date: String,
    pub done: bool,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<i64>,
}

impl From<TodoItem> for TodoRecord {
    fn from(item: TodoItem) -> Self {
        Self {
            id: item.id,
            text: item.text,
            date: item.date,
            done: item.done,
            created_at: item.created_at,
            updated_at: item.updated_at,
            completed_at: item.completed_at,
        }
    }
}

impl From<&TodoItem> for TodoRecord {
    fn from(item: &TodoItem) -> Self {
        Self {
            id: item.id.clone(),
            text: item.text.clone(),
            date: item.date.clone(),
            done: item.done,
            created_at: item.created_at,
            updated_at: item.updated_at,
            completed_at: item.completed_at,
        }
    }
}

fn resolve_todo_date(raw: Option<&str>) -> Result<Option<String>> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if s.eq_ignore_ascii_case("today") {
        return Ok(Some(crate::clock::local_now().date().to_string()));
    }
    ensure!(valid_date(s).is_some(), "日期格式必须为 YYYY-MM-DD");
    Ok(Some(s.to_owned()))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoItem {
    pub id: String,
    #[serde(skip)]
    pub text: String,
    pub date: String,
    #[serde(skip)]
    pub done: bool,
    #[serde(rename = "created", alias = "c")]
    pub created_at: i64,
    #[serde(rename = "updated", alias = "u")]
    pub updated_at: i64,
    #[serde(
        rename = "completed",
        alias = "done",
        skip_serializing_if = "Option::is_none"
    )]
    pub completed_at: Option<i64>,
}
impl TodoItem {
    pub fn new(text: String, date: String) -> Self {
        let now = crate::clock::now_ms();
        Self {
            id: format!("t_{}", crate::key_manager::id()),
            text,
            date,
            done: false,
            created_at: now,
            updated_at: now,
            completed_at: None,
        }
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.id.is_empty()
                && self
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                && valid_date(&self.date).is_some()
                && !self.text.trim().is_empty()
                && !self.text.contains(['\n', '\r']),
            "待办编号、日期或内容无效"
        );
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TodoStore {
    pub version: u32,
    pub items: Vec<TodoItem>,
}
impl Default for TodoStore {
    fn default() -> Self {
        Self {
            version: 2,
            items: vec![],
        }
    }
}
impl TodoStore {
    pub fn decode(raw: &str) -> Result<Self> {
        let norm = raw.trim_start_matches('\u{feff}').replace("\r\n", "\n");
        let (header, body) = norm
            .strip_prefix("---\n")
            .and_then(|s| s.split_once("\n---\n"))
            .context("同名文件已存在或待办文件损坏，请保留原件并检查")?;
        let yaml: serde_yaml::Value = serde_yaml::from_str(header)?;
        ensure!(
            yaml["kind"].as_str() == Some("mynote-todos"),
            "同名普通笔记占用待办文件名，请先移走该笔记"
        );
        let version = yaml["version"].as_u64().context("缺少待办版本")?;
        ensure!(matches!(version, 1 | 2), "未知待办版本，请升级后重试");
        let mut ids = BTreeSet::new();
        let mut items = vec![];
        for line in body.lines().filter(|l| !l.trim().is_empty()) {
            if version == 1 && (line.starts_with("  - [") || line.starts_with("  >")) {
                continue;
            }
            let (head, meta) = line
                .trim_end()
                .strip_suffix(" -->")
                .and_then(|s| s.rsplit_once(" <!-- todo:"))
                .context("待办行损坏，已保留原件")?;
            let done = matches!(head.get(..6), Some("- [x] " | "- [X] "));
            ensure!(done || head.starts_with("- [ ] "), "无法识别待办勾选框");
            let mut data: serde_json::Value = serde_json::from_str(meta)?;
            if version == 1 && data["date"].is_null() {
                let due = data["due"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| {
                        crate::clock::local_at(data["c"].as_i64()?).map(|t| t.date().to_string())
                    })
                    .context("旧待办日期无法转换")?;
                data["date"] = due.into();
            }
            let mut item: TodoItem = serde_json::from_value(data)?;
            item.text = head[6..].to_owned();
            item.done = done;
            if !done {
                item.completed_at = None
            }
            item.validate()?;
            ensure!(ids.insert(item.id.clone()), "重复的待办编号");
            items.push(item);
        }
        items.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(Self {
            version: version as u32,
            items,
        })
    }
    pub fn encode(&self) -> Result<String> {
        use std::fmt::Write;
        let created = self.items.iter().map(|t| t.created_at).min().unwrap_or(0);
        let updated = self
            .items
            .iter()
            .map(|t| t.updated_at)
            .max()
            .unwrap_or(created);
        let mut raw = format!(
            "---\nid: mynote_todos_store\ntitle: 待办事项\nkind: mynote-todos\nversion: 2\ncreated: {}\nupdated: {}\n---\n",
            crate::frontmatter::ms_to_iso(created),
            crate::frontmatter::ms_to_iso(updated)
        );
        let mut sorted = self.items.iter().collect::<Vec<_>>();
        sorted.sort_by_key(|t| &t.id);
        for t in sorted {
            t.validate()?;
            writeln!(
                raw,
                "\n- [{}] {} <!-- todo:{} -->",
                if t.done { "x" } else { " " },
                t.text,
                serde_json::to_string(t)?
            )?
        }
        ensure!(
            Self::decode(&raw)?.items.len() == self.items.len(),
            "无法验证待办"
        );
        Ok(raw)
    }
}
pub type Delta = (Option<TodoItem>, Option<TodoItem>);
impl Vault {
    fn todo_raw(&self) -> Result<Option<String>> {
        let path = self.root().join(FILE);
        self.check_local_path(&path)?;
        if !self.exists(&path)? {
            return Ok(None);
        }
        Ok(Some(String::from_utf8(self.bytes(FILE)?)?))
    }
    pub fn load_todos(&self) -> Result<TodoStore> {
        self.todo_raw()?
            .as_deref()
            .map(TodoStore::decode)
            .transpose()
            .map(Option::unwrap_or_default)
    }

    pub fn list_todos_filtered(
        &self,
        done: Option<bool>,
        date: Option<&str>,
        query: Option<&str>,
        limit: Option<usize>,
    ) -> Result<Vec<TodoRecord>> {
        let date_filter = resolve_todo_date(date)?;
        let q = query
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let mut items = self.load_todos()?.items;
        items.retain(|item| {
            if let Some(flag) = done
                && item.done != flag
            {
                return false;
            }
            if let Some(ref d) = date_filter
                && item.date != *d
            {
                return false;
            }
            if let Some(ref needle) = q
                && !item.text.to_lowercase().contains(needle)
            {
                return false;
            }
            true
        });
        items.sort_by(|a, b| {
            a.done
                .cmp(&b.done)
                .then_with(|| a.date.cmp(&b.date))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        if let Some(max) = limit {
            items.truncate(max.clamp(1, 500));
        }
        Ok(items.into_iter().map(TodoRecord::from).collect())
    }

    pub fn create_todo_item(&self, text: &str, date: Option<&str>) -> Result<TodoRecord> {
        let trimmed = text.trim();
        ensure!(
            !trimmed.is_empty() && !trimmed.contains(['\n', '\r']),
            "请输入单行待办内容"
        );
        let date = resolve_todo_date(date)?
            .unwrap_or_else(|| crate::clock::local_now().date().to_string());
        let item = TodoItem::new(trimmed.to_owned(), date);
        item.validate()?;
        self.change_todos(&[(None, Some(item.clone()))])?;
        Ok(TodoRecord::from(item))
    }

    pub fn update_todo_item(
        &self,
        id: &str,
        text: Option<&str>,
        date: Option<&str>,
        done: Option<bool>,
    ) -> Result<TodoRecord> {
        let key = id.trim();
        ensure!(!key.is_empty(), "缺少待办编号");
        ensure!(
            text.is_some() || date.is_some() || done.is_some(),
            "请至少提供一个待修改字段（text、date 或 done）"
        );
        let before = self
            .load_todos()?
            .items
            .into_iter()
            .find(|item| item.id == key)
            .context("找不到指定的待办事项")?;
        let mut after = before.clone();
        if let Some(new_text) = text {
            let trimmed = new_text.trim();
            ensure!(
                !trimmed.is_empty() && !trimmed.contains(['\n', '\r']),
                "请输入单行待办内容"
            );
            after.text = trimmed.to_owned();
        }
        if let Some(new_date) = date {
            after.date = resolve_todo_date(Some(new_date))?.context("日期格式必须为 YYYY-MM-DD")?;
        }
        let now = crate::clock::now_ms();
        if let Some(flag) = done {
            after.done = flag;
            after.completed_at = if flag {
                before.completed_at.or(Some(now))
            } else {
                None
            };
        }
        after.updated_at = now;
        after.validate()?;
        self.change_todos(&[(Some(before), Some(after.clone()))])?;
        Ok(TodoRecord::from(after))
    }
    pub fn change_todos(&self, changes: &[Delta]) -> Result<TodoStore> {
        let _lock = self.write_guard()?;
        let raw = self.todo_raw()?;
        let mut store = raw
            .as_deref()
            .map(TodoStore::decode)
            .transpose()?
            .unwrap_or_default();
        if store.version == 1 {
            let original = raw.as_ref().unwrap();
            let name = format!("todo-v1-{:x}", Sha256::digest(original));
            self.write_private(&name, original)?;
            ensure!(
                self.read_private::<String>(&name)? == *original,
                "旧待办备份验证失败"
            );
            store.version = 2;
        }
        let mut items = store
            .items
            .into_iter()
            .map(|i| (i.id.clone(), i))
            .collect::<BTreeMap<_, _>>();
        for (before, after) in changes {
            let key = &before.as_ref().or(after.as_ref()).context("缺少待办")?.id;
            ensure!(
                items.get(key) == before.as_ref(),
                "待办已被修改，请刷新后重试"
            );
            if let Some(item) = after {
                ensure!(&item.id == key, "编号不一致");
                items.insert(key.clone(), item.clone());
            } else {
                items.remove(key);
            }
        }
        store.items = items.into_values().collect();
        let bytes = store.encode()?;
        ensure!(self.todo_raw()? == raw, "待办文件已被其他程序更改");
        self.write_file(&self.root().join(FILE), bytes.as_bytes())?;
        Ok(store)
    }
    pub fn change_task_note(
        &self,
        base: &Note,
        body: Option<String>,
        ignore: Option<bool>,
    ) -> Result<Note> {
        let _guard = self.write_guard()?;
        ensure!(!base.encrypted, "不能修改加密笔记");
        self.apply_with_ignore(
            &base.id,
            UpdateNoteInput {
                body,
                ..Default::default()
            },
            Some(base),
            "user",
            ignore,
        )
    }
    pub fn todo_conflicts(&self) -> Result<Vec<String>> {
        let names = if self.secure() {
            self.virtual_paths()?
                .into_iter()
                .filter(|(_, dir)| !*dir)
                .map(|(p, _)| p)
                .collect()
        } else {
            std::fs::read_dir(self.root())?
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .collect::<Vec<_>>()
        };
        Ok(names
            .into_iter()
            .filter(|p| reserved(p) && !p.eq_ignore_ascii_case(FILE))
            .collect())
    }
    pub fn recover_todos(&self, name: &str) -> Result<TodoStore> {
        ensure!(
            self.todo_conflicts()?.iter().any(|p| p == name),
            "冲突文件已变动"
        );
        let raw = self.bytes(name)?;
        let backup = TodoStore::decode(std::str::from_utf8(&raw)?)?;
        let current = self.load_todos()?;
        let existing: BTreeMap<_, _> = current.items.iter().map(|t| (&t.id, t)).collect();
        let mut changes = vec![];
        for mut t in backup.items {
            if existing.get(&t.id).copied() == Some(&t) {
                continue;
            }
            t.id = format!(
                "recovered_{:x}",
                Sha256::digest(format!("{}:{}:{}:{}", t.id, t.text, t.date, t.done))
            );
            if !existing.contains_key(&t.id) {
                changes.push((None, Some(t)))
            }
        }
        let result = if changes.is_empty() {
            current
        } else {
            self.change_todos(&changes)?
        };
        let _guard = self.write_guard()?;
        ensure!(self.bytes(name)? == raw, "冲突文件已变动，已保留");
        self.write_private(
            &format!("todo-conflict-{:x}", Sha256::digest(&raw)),
            &String::from_utf8(raw)?,
        )?;
        self.move_or_drop(&self.root().join(name), None)?;
        Ok(result)
    }
}

fn field<T: Eq + Clone>(base: &T, l: &T, r: &T) -> Option<T> {
    if l == base {
        Some(r.clone())
    } else if l == r || base == r {
        Some(l.clone())
    } else {
        None
    }
}
pub fn merge(base: Option<&str>, left: &str, right: &str) -> Option<String> {
    fn map(raw: &str) -> Option<BTreeMap<String, TodoItem>> {
        let s = TodoStore::decode(raw).ok()?;
        if s.version != 2 {
            return None;
        }
        Some(s.items.into_iter().map(|i| (i.id.clone(), i)).collect())
    }
    let b = match base {
        Some(v) => map(v)?,
        None => BTreeMap::new(),
    };
    let l = map(left)?;
    let r = map(right)?;
    let mut store = TodoStore::default();
    for id in b
        .keys()
        .chain(l.keys())
        .chain(r.keys())
        .collect::<BTreeSet<_>>()
    {
        let (base, x, y) = (b.get(id), l.get(id), r.get(id));
        if let Some(one) = field(&base, &x, &y) {
            if let Some(i) = one {
                store.items.push(i.clone())
            }
            continue;
        }
        let (base, x, y) = (base?, x?, y?);
        let mut i = base.clone();
        i.text = field(&base.text, &x.text, &y.text)?;
        i.date = field(&base.date, &x.date, &y.date)?;
        i.done = field(&base.done, &x.done, &y.done)?;
        i.completed_at = if i.done {
            x.completed_at.max(y.completed_at)
        } else {
            None
        };
        i.updated_at = x.updated_at.max(y.updated_at);
        store.items.push(i)
    }
    store.encode().ok()
}

pub fn resolve(note: &Note, old: &TaskLine) -> Result<TaskLine> {
    let tasks = Document::parse(note).tasks;
    if tasks.contains(old) {
        return Ok(old.clone());
    }
    let mut matches = tasks
        .into_iter()
        .filter(|t| t.text == old.text && t.checked == old.checked);
    let found = matches.next().context("任务行已变动，请重新选择")?;
    ensure!(matches.next().is_none(), "存在多条相同任务，请重新选择");
    Ok(found)
}
#[derive(Clone)]
pub enum LineEdit {
    Set(bool),
    Text(String),
    Delete,
}
pub fn edit_lines(note: &Note, edits: &[(TaskLine, LineEdit)]) -> Result<String> {
    ensure!(!note.encrypted && !note.ignore_tasks, "无法修改该笔记");
    let tasks = Document::parse(note).tasks;
    let mut changes = BTreeMap::new();
    for (line, action) in edits {
        // Only navigation may search for moved text. Mutations must never
        // silently switch to another occurrence after an external edit.
        ensure!(
            tasks.get(tasks.partition_point(|v| v.offset < line.offset)) == Some(line),
            "任务行已变动，请重新选择"
        );
        ensure!(
            changes.insert(line.offset, action).is_none(),
            "重复修改同一行"
        );
    }
    // Build in source order so deleting many rows never shifts a long suffix
    // once per task. All offsets still refer to the validated original body.
    let source = &note.body;
    let mut body = String::with_capacity(source.len());
    let mut cursor = 0;
    for (at, action) in changes {
        let end = source[at..].find('\n').map_or(source.len(), |n| at + n);
        let (start, stop, replacement) = match action {
            LineEdit::Set(done) => (at, at + 1, if *done { "x" } else { " " }),
            LineEdit::Text(text) => {
                ensure!(
                    !text.trim().is_empty() && !text.contains(['\n', '\r']),
                    "请输入单行内容"
                );
                let tail = &source[at + 2..end];
                let content = tail.trim();
                if content.is_empty() {
                    body.push_str(&source[cursor..at + 2]);
                    body.push(' ');
                    body.push_str(text.trim());
                    cursor = at + 2;
                    continue;
                } else {
                    let start = at + 2 + tail.len() - tail.trim_start().len();
                    (start, start + content.len(), text.trim())
                }
            }
            LineEdit::Delete => {
                let start = source[..at].rfind('\n').map_or(0, |i| i + 1);
                (start, (end + 1).min(source.len()), "")
            }
        };
        body.push_str(&source[cursor..start]);
        body.push_str(replacement);
        cursor = stop;
    }
    body.push_str(&source[cursor..]);
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CreateNoteInput, SearchFilter, backup};
    fn item(text: &str) -> TodoItem {
        TodoItem::new(text.to_owned(), "2028-02-29".into())
    }
    #[test]
    fn date_rules() {
        assert_eq!(dates("2027-02-29 📅2028-02-29 2028-03-01").count(), 2);
        assert!(valid_date("2026-1-01").is_none());
        assert_eq!(
            next_monday("2026-12-28".parse().unwrap()).to_string(),
            "2027-01-04"
        );
    }
    #[test]
    fn roundtrip_collision_and_concurrent_writes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let v = Vault::open_existing_plain(tmp.path().into())?;
        let path = tmp.path().join(FILE);
        assert_eq!(v.load_todos()?, TodoStore::default());
        assert!(!path.exists());
        let t = item("中文 🦀 <!-- todo:stuff --> | [x]");
        let add = (None, Some(t.clone()));
        for raw in [
            "# 私人笔记",
            "---\nkind: mynote-todos\nversion: 3\n---\n",
            "---\nkind: mynote-todos\nversion: 2\n---\n\n- [ ] malformed",
        ] {
            std::fs::write(&path, raw)?;
            assert!(v.change_todos(std::slice::from_ref(&add)).is_err());
            assert_eq!(std::fs::read_to_string(&path)?, raw);
        }
        std::fs::remove_file(&path)?;
        let s = v.change_todos(std::slice::from_ref(&add))?;
        assert_eq!(s, v.load_todos()?);
        assert!(v.change_todos(&[add]).is_err());
        let raw = s.encode()?.replace("- [ ] 中文", "- [x] 手改");
        let modified = TodoStore::decode(&raw)?;
        assert!(modified.items[0].done);
        assert!(v.list_notes(&SearchFilter::default())?.is_empty());
        assert!(v.get_note("mynote_todos_store").is_err());
        let (_, archive, manifest) = backup::create_backup_archive(tmp.path(), true)?;
        assert_eq!(manifest.note_count, 0);
        assert_eq!(manifest.file_count, 1);
        let stage = tempfile::tempdir()?;
        backup::restore_backup_archive(&archive, stage.path())?;
        assert_eq!(
            Vault::open_existing_plain(stage.path().into())?.load_todos()?,
            s
        );
        v.change_todos(&[(Some(t.clone()), None)])?;
        let extra = item("new");
        v.change_todos(&[(None, Some(extra))])?;
        assert_eq!(v.change_todos(&[(None, Some(t))])?.items.len(), 2);
        Ok(())
    }
    #[test]
    fn task_text_ignore_and_safe_deletion() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let v = Vault::open_existing_plain(temp.path().into())?;
        let n = v.create_note(CreateNoteInput {
            body: Some("开头\n  * [X]   重要 🦀\n+ [ ] 待办\n尾行".into()),
            ..Default::default()
        })?;
        let tasks = Document::parse(&n).tasks;
        let body = edit_lines(
            &n,
            &[
                (tasks[0].clone(), LineEdit::Text("改后".into())),
                (tasks[1].clone(), LineEdit::Delete),
            ],
        )?;
        assert_eq!(body, "开头\n  * [X]   改后\n尾行");
        let updated = v.change_task_note(&n, Some(body), None)?;
        assert!(v.change_task_note(&n, Some("stale".into()), None).is_err());
        let hidden = v.change_task_note(&updated, None, Some(true))?;
        assert!(Document::parse(&hidden).tasks.is_empty());
        let moved = v.update_note(
            &n.id,
            UpdateNoteInput {
                folder: Some("手册".into()),
                title: Some("教程".into()),
                ..Default::default()
            },
        )?;
        assert!(v.get_note(&moved.id)?.ignore_tasks);
        let restored = v.change_task_note(&moved, None, Some(false))?;
        assert_eq!(Document::parse(&restored).tasks.len(), 1);
        let mut copy = restored;
        copy.body = "😀\r\n- [ ] 待办\r\n- [ ] 待办\r\n".into();
        assert!(resolve(&copy, &tasks[1]).is_err());
        let first = Document::parse(&copy).tasks.remove(0);
        assert_eq!(
            edit_lines(&copy, &[(first, LineEdit::Delete)])?,
            "😀\r\n- [ ] 待办\r\n"
        );
        copy.body = "- [ ]\r\n- [x] 第二行\r\n- [ ] 删除\r\n末尾".into();
        let lines = Document::parse(&copy).tasks;
        assert_eq!(
            edit_lines(
                &copy,
                &[
                    (lines[2].clone(), LineEdit::Delete),
                    (lines[0].clone(), LineEdit::Text("填空".into())),
                    (lines[1].clone(), LineEdit::Set(false)),
                ]
            )?,
            "- [ ] 填空\r\n- [ ] 第二行\r\n末尾"
        );
        Ok(())
    }
    #[test]
    fn secure_storage_and_snapshot() -> Result<()> {
        use crate::{
            key_manager::{KeyManager, VaultMode},
            snapshot,
        };
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("secure");
        let (keys, _) = KeyManager::create(VaultMode::Secure, "password-1")?;
        let v = Vault::create_secure(&root, keys, &Default::default())?;
        let store = v.change_todos(&[(None, Some(item("private-todo-2026")))])?;
        assert!(v.list_notes(&SearchFilter::default())?.is_empty());
        assert!(!root.join(FILE).exists());
        let tree = v.export_tree()?;
        let package = v.with_keys(|k| snapshot::encode(k, &tree))?;
        assert_eq!(tree, v.with_keys(|k| snapshot::decrypt(&package, k))?);
        v.lock();
        assert!(v.load_todos().is_err());
        v.unlock("password-1")?;
        assert_eq!(v.load_todos()?, store);
        Ok(())
    }
}
