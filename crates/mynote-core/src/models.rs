use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: String,
    pub title: String,
    pub folder: String,
    pub body: String,
    pub pinned: bool,
    #[serde(default)]
    pub encrypted: bool,
    #[serde(default)]
    pub ignore_tasks: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<i64>,
    pub source: String, // "user" | "api" | "mcp"
    pub tags: Vec<String>,
    pub created: i64, // unix ms
    pub updated: i64, // unix ms
    pub file_path: String,
    pub rel_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteSummary {
    pub id: String,
    pub title: String,
    pub folder: String,
    pub snippet: String,
    pub pinned: bool,
    #[serde(default)]
    pub encrypted: bool,
    #[serde(default)]
    pub ignore_tasks: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<i64>,
    pub source: String,
    pub tags: Vec<String>,
    pub created: i64,
    pub updated: i64,
    pub file_path: String,
    pub rel_path: String,
    pub word_count: usize,
}

impl From<&Note> for NoteSummary {
    fn from(n: &Note) -> Self {
        let (snippet, word_count) = if n.encrypted {
            ("已加密笔记 · 输入密码解锁查看".to_string(), 0)
        } else {
            (
                make_snippet(&n.body),
                n.body.chars().filter(|c| !c.is_whitespace()).count(),
            )
        };
        Self {
            id: n.id.clone(),
            title: n.title.clone(),
            folder: n.folder.clone(),
            snippet,
            pinned: n.pinned,
            encrypted: n.encrypted,
            archived_at: n.archived_at,
            ignore_tasks: n.ignore_tasks,
            source: n.source.clone(),
            tags: n.tags.clone(),
            created: n.created,
            updated: n.updated,
            file_path: n.file_path.clone(),
            rel_path: n.rel_path.clone(),
            word_count,
        }
    }
}

pub fn make_snippet(body: &str) -> String {
    let mut out = String::new();
    let mut in_code = false;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code || trimmed.is_empty() {
            continue;
        }
        let cleaned = trimmed
            .trim_start_matches('#')
            .trim_start_matches('>')
            .trim_start_matches('-')
            .trim_start_matches('*')
            .trim()
            .trim_start_matches("[ ]")
            .trim_start_matches("[x]")
            .trim_start_matches("[X]")
            .trim()
            .replace('`', "")
            .replace("**", "")
            .replace("__", "");
        if !cleaned.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&cleaned);
            if out.chars().count() >= 100 {
                break;
            }
        }
    }
    out.chars().take(100).collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderInfo {
    pub path: String,
    pub name: String,
    pub parent: Option<String>,
    pub depth: usize,
    pub note_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagInfo {
    pub name: String,
    pub count: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchFilter {
    pub query: Option<String>,
    pub folder: Option<String>,
    pub tag: Option<String>,
    pub pinned: Option<bool>,
    #[serde(default)]
    pub archived: Option<bool>,
    pub source: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateNoteInput {
    pub title: Option<String>,
    pub body: Option<String>,
    pub folder: Option<String>,
    pub pinned: Option<bool>,
    pub source: Option<String>,
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateNoteInput {
    pub title: Option<String>,
    pub body: Option<String>,
    pub append: Option<String>,
    pub folder: Option<String>,
    pub pinned: Option<bool>,
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultEvent {
    pub kind: String, // "created" | "updated" | "deleted" | "folders_changed" | "vault_changed"
    pub note_id: Option<String>,
    pub title: Option<String>,
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiLogEntry {
    pub time: i64,
    pub method: String,
    pub path: String,
    pub status: u16,
}
