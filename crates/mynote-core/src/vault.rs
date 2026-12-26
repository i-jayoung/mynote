use crate::crypto::{decrypt_note_body, encrypt_note_body, is_encrypted_payload};
use crate::frontmatter::{Frontmatter, iso_to_ms, ms_to_iso, parse_markdown, serialize_markdown};
use crate::models::{
    CreateNoteInput, FolderInfo, Note, NoteSummary, SearchFilter, TagInfo, UpdateNoteInput,
};
use anyhow::{Context, Result, anyhow};
use rand::Rng;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;
use walkdir::WalkDir;

mod undo;
pub use undo::{RemovalGuard, UndoNote};

pub const DEFAULT_FOLDER: &str = "默认文件夹";
pub const LEGACY_DEFAULT_FOLDER: &str = "收件箱";

const IGNORED_DIRS: &[&str] = &[
    ".mynote",
    ".git",
    ".obsidian",
    "assets",
    "node_modules",
    "__pycache__",
];

/// Guard against accidentally scanning huge non-note `.md` files (e.g. dumps/logs).
const MAX_NOTE_FILE_BYTES: u64 = 16 * 1024 * 1024;

fn should_skip_walk_entry(entry: &walkdir::DirEntry) -> bool {
    let name = entry.file_name().to_string_lossy();
    if name.starts_with('.') || IGNORED_DIRS.contains(&name.as_ref()) {
        return true;
    }
    // Skip build/cache directories marked with CACHEDIR.TAG (e.g., Rust `target/`).
    entry.file_type().is_dir() && entry.path().join("CACHEDIR.TAG").is_file()
}

pub(crate) type EditHistoryEntry = (Option<SystemTime>, u64, i64);

pub struct Vault {
    pub(crate) root: PathBuf,
    pub(crate) secure: Option<std::sync::Mutex<Option<crate::secure_vault::SecureStore>>>,
    pub(crate) locations: std::sync::Mutex<HashMap<String, PathBuf>>,
    pub(crate) last_markdown: std::sync::Mutex<Option<(PathBuf, u64, u64)>>,
    pub(crate) edit_history_cache: std::sync::Mutex<HashMap<String, EditHistoryEntry>>,
    pub(crate) session_hmac_key: zeroize::Zeroizing<[u8; 32]>,
    pub(crate) verified_cipher: std::sync::Mutex<HashMap<String, [u8; 32]>>,
}

impl Vault {
    pub(crate) fn new_session_hmac_key() -> zeroize::Zeroizing<[u8; 32]> {
        let mut key = zeroize::Zeroizing::new([0u8; 32]);
        rand::thread_rng().fill(&mut key[..]);
        key
    }

    fn cipher_token(&self, ciphertext: &str, password: &str) -> [u8; 32] {
        use hmac::{Hmac, Mac};
        use sha2::Sha256;
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.session_hmac_key[..])
            .expect("HMAC accepts any key size");
        mac.update(ciphertext.as_bytes());
        mac.update(&[0u8]);
        mac.update(password.as_bytes());
        mac.finalize().into_bytes().into()
    }

    fn remember_verified_cipher(&self, id: &str, ciphertext: &str, password: &str) {
        let token = self.cipher_token(ciphertext, password);
        if let Ok(mut map) = self.verified_cipher.lock() {
            map.insert(id.to_string(), token);
        }
    }

    fn is_verified_cipher(&self, id: &str, ciphertext: &str, password: &str) -> bool {
        let expected = self.cipher_token(ciphertext, password);
        self.verified_cipher
            .lock()
            .ok()
            .and_then(|map| map.get(id).copied())
            .is_some_and(|stored| {
                // Constant-time byte comparison
                let mut diff = 0u8;
                for (a, b) in stored.iter().zip(expected.iter()) {
                    diff |= a ^ b;
                }
                diff == 0
            })
    }

    pub fn open(root: PathBuf) -> Result<Self> {
        fs::create_dir_all(&root)
            .with_context(|| format!("Failed to create vault dir: {}", root.display()))?;
        if crate::secure_vault::is_secure(&root) {
            return Ok(Self {
                root,
                locations: Default::default(),
                last_markdown: Default::default(),
                edit_history_cache: Default::default(),
                session_hmac_key: Self::new_session_hmac_key(),
                verified_cipher: Default::default(),
                secure: Some(std::sync::Mutex::new(None)),
            });
        }
        let vault = Self::open_existing_plain(root)?;
        if !vault.root.join(".mynote/sync.json").exists() {
            vault.ensure_seeded()?;
        }
        Ok(vault)
    }

    pub fn open_existing_plain(root: PathBuf) -> Result<Self> {
        anyhow::ensure!(
            root.is_dir() && !crate::secure_vault::is_secure(&root),
            "未找到普通笔记库"
        );
        Ok(Self {
            root,
            secure: None,
            locations: Default::default(),
            last_markdown: Default::default(),
            edit_history_cache: Default::default(),
            session_hmac_key: Self::new_session_hmac_key(),
            verified_cipher: Default::default(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn matches_last_write(&self, path: &Path) -> bool {
        let Some((saved, len, fingerprint)) = self.last_markdown.lock().unwrap().clone() else {
            return false;
        };
        saved == path
            && self.check_local_path(path).is_ok()
            && fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == len)
            && fs::read(path).is_ok_and(|bytes| content_hash(&bytes) == fingerprint)
    }

    /// Keep existing links, sync identities, and MCP grants on their original paths.
    /// An independently created new folder takes precedence without merging the two.
    pub fn default_folder(&self) -> &'static str {
        if self
            .is_folder(&self.root.join(DEFAULT_FOLDER))
            .unwrap_or(false)
        {
            return DEFAULT_FOLDER;
        }
        if self
            .is_folder(&self.root.join(LEGACY_DEFAULT_FOLDER))
            .unwrap_or(false)
        {
            LEGACY_DEFAULT_FOLDER
        } else {
            DEFAULT_FOLDER
        }
    }

    fn ensure_seeded(&self) -> Result<()> {
        let mut has_any = false;
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with('.') {
                has_any = true;
                break;
            }
        }
        if has_any {
            return Ok(());
        }

        for dir in [DEFAULT_FOLDER, "工作", "读书"] {
            let _ = fs::create_dir_all(self.root.join(dir));
        }

        let defaults = crate::ShortcutConfig::default();
        let fmt = crate::format_shortcut_display;
        let welcome_body = format!(
            r#"MyNote 把每条笔记存成标准的 Markdown (`.md`) 文件，放在你指定的本地文件夹里。

## 常用快捷键
- `{}` 新建笔记
- `{}` 全局快速记录（应用在后台也能呼出）
- `{}` 全局显示 / 隐藏窗口
- `{}` 命令面板与全局搜索
- `{}` 切换编辑 / 分栏 / 预览
- `{}` 专注模式，`Esc` 退出
- `{}` 加密 / 锁定当前笔记
- `{}` / `{}` 切换上一条 / 下一条笔记

## Markdown 预览
- [x] GFM 表格、任务列表、删除线、脚注[^1]
- [x] 代码块语法高亮与一键复制
- [x] 常用 LaTeX 数学公式，例如行内 $E = mc^2$
- [x] 以代码块展示 Mermaid 源码
- [ ] 在「设置 > AI 与 MCP」里一键接入 Claude / Cursor / Antigravity

| 功能 | 说明 | 状态 |
|---|---|---|
| 本地 `.md` 存储 | 可随时更改文件夹，支持 Git / 网盘同步 | 已就绪 |
| 文件夹管理 | 支持多级嵌套文件夹、新建、重命名、删除 | 已就绪 |
| 本地 HTTP API | `127.0.0.1:7878` + Bearer Token + SSE | 已就绪 |
| MCP Server & Skill | 让 AI 助手直接读写、整理你的笔记 | 已就绪 |

$$
\text{{知识}} = \int \text{{记录}} \, dt
$$

```mermaid
flowchart LR
  A[快捷键记录] --> B[(本地 .md 文件)]
  C[AI / MCP / API] --> B
  B --> D[实时同步到界面]
```

[^1]: 你可以在任何外部编辑器修改这些 `.md` 文件，MyNote 会自动监听并刷新。
"#,
            fmt(&defaults.new_note),
            fmt(&defaults.quick_capture),
            fmt(&defaults.toggle_window),
            fmt(&defaults.open_palette),
            fmt(&defaults.cycle_mode),
            fmt(&defaults.toggle_focus),
            fmt(&defaults.encrypt_note),
            fmt(&defaults.prev_note),
            fmt(&defaults.next_note),
        );
        let _ = self.create_note(CreateNoteInput {
            folder: None,
            title: Some("欢迎使用 MyNote".to_string()),
            pinned: Some(true),
            source: Some("user".to_string()),
            tags: Some(vec!["指南".to_string()]),
            body: Some(welcome_body),
        });

        let _ = self.create_note(CreateNoteInput {
            folder: None,
            title: Some("本地 API 与 MCP 接入说明".to_string()),
            pinned: Some(false),
            source: Some("user".to_string()),
            tags: Some(vec!["API".to_string(), "AI".to_string()]),
            body: Some(
                r###"MyNote 提供三种自动化接入方式，全部读写同一个本地笔记库：

## 1. MCP Server（推荐给 AI 助手）
打开左下角 **设置 → AI 与 MCP**，可以一键复制 Claude Desktop / Cursor / Antigravity 的 MCP 配置，也可以直接安装 MyNote Skill。

## 2. 本地 HTTP API
在设置中开启本地 API，将令牌放入当前终端的环境变量 `MYNOTE_TOKEN`。
```bash
curl -X POST http://127.0.0.1:7878/v1/notes \
  -H "Authorization: Bearer $MYNOTE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"title":"AI 每日摘要","body":"## 今日重点\n- ..."}'
```

## 3. Streamable HTTP MCP 端点
启用本地 API 后，MyNote 默认在 `http://127.0.0.1:7878/mcp` 提供 JSON-RPC MCP 接口，仅供本机已授权的客户端调用。
"###
                .to_string(),
            ),
        });

        Ok(())
    }

    pub fn list_notes(&self, filter: &SearchFilter) -> Result<Vec<NoteSummary>> {
        self.list_with_visitor(filter, |_| {})
    }

    pub fn list_with_visitor(
        &self,
        filter: &SearchFilter,
        mut visit: impl FnMut(&Note),
    ) -> Result<Vec<NoteSummary>> {
        let mut notes = self.scan_all_notes()?;
        let q = filter
            .query
            .as_deref()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let folder_filter = filter.folder.as_deref().map(normalize_folder);
        let tag_filter = filter.tag.as_deref().map(|s| s.trim().to_lowercase());
        let source_filter = filter.source.as_deref();

        notes.retain(|n| {
            if let Some(p) = filter.pinned
                && n.pinned != p
            {
                return false;
            }
            if let Some(archived) = filter.archived
                && n.archived_at.is_some() != archived
            {
                return false;
            }
            if let Some(ref f) = folder_filter
                && !f.is_empty()
                && n.folder != *f
                && !n.folder.starts_with(&format!("{}/", f))
            {
                return false;
            }
            if let Some(ref t) = tag_filter
                && !n.tags.iter().any(|nt| nt.to_lowercase() == *t)
            {
                return false;
            }
            if let Some(s) = source_filter {
                if s == "api" {
                    if n.source != "api" && n.source != "mcp" {
                        return false;
                    }
                } else if n.source != s {
                    return false;
                }
            }
            if let Some(ref query) = q {
                let hay = if n.encrypted {
                    format!("{}\n{}\n{}", n.title, n.folder, n.tags.join(" ")).to_lowercase()
                } else {
                    format!(
                        "{}\n{}\n{}\n{}",
                        n.title,
                        n.body,
                        n.folder,
                        n.tags.join(" ")
                    )
                    .to_lowercase()
                };
                if !hay.contains(query) {
                    return false;
                }
            }
            true
        });

        if filter.archived == Some(true) {
            notes.sort_by(|a, b| {
                b.archived_at
                    .cmp(&a.archived_at)
                    .then_with(|| b.updated.cmp(&a.updated))
            });
        } else {
            notes.sort_by(|a, b| {
                b.pinned
                    .cmp(&a.pinned)
                    .then_with(|| b.updated.cmp(&a.updated))
            });
        }

        if let Some(limit) = filter.limit {
            notes.truncate(limit);
        }

        Ok(notes
            .iter()
            .map(|note| {
                visit(note);
                NoteSummary::from(note)
            })
            .collect())
    }

    pub fn get_note(&self, id_or_title: &str) -> Result<Note> {
        self.find_note(id_or_title)?
            .ok_or_else(|| anyhow!("Note not found: {}", id_or_title.trim()))
    }

    /// Distinguish a missing document from a read failure during conflict recovery.
    pub fn find_note(&self, id_or_title: &str) -> Result<Option<Note>> {
        let key = id_or_title.trim();
        if key.is_empty() {
            return Err(anyhow!("Note ID or title cannot be empty"));
        }
        let cached = self.locations.lock().unwrap().get(key).cloned();
        if self.secure() {
            if let Some(path) = cached
                && self.exists(&path)?
            {
                let raw = String::from_utf8(self.bytes(&self.vpath(&path)?)?)?;
                let note = self.decode_note(&path, &raw, 0, 0)?;
                if note.id == key {
                    return Ok(Some(note));
                }
            }
        } else {
            if let Some(path) = cached.or_else(|| self.cached_location(key)) {
                self.check_local_path(&path)?;
                match self.read_note_file(&path) {
                    Ok(note) if note.id == key => {
                        self.locations.lock().unwrap().insert(note.id.clone(), path);
                        return Ok(Some(note));
                    }
                    Ok(_) => (),
                    Err(error) if !path.try_exists()? => drop(error),
                    Err(error) => return Err(error),
                }
            }
        }
        let notes = self.scan_all_notes()?;
        if let Some(exact) = notes.iter().position(|n| n.id == key) {
            return Ok(notes.into_iter().nth(exact));
        }
        Ok(notes
            .into_iter()
            .find(|n| !n.title.is_empty() && n.title.eq_ignore_ascii_case(key)))
    }

    pub fn create_note(&self, input: CreateNoteInput) -> Result<Note> {
        self.create_with_password(input, None)
    }

    pub fn create_with_password(
        &self,
        input: CreateNoteInput,
        password: Option<&str>,
    ) -> Result<Note> {
        let _guard = self.write_guard()?;
        self.create_locked(input, password)
    }

    pub(crate) fn create_locked(
        &self,
        input: CreateNoteInput,
        password: Option<&str>,
    ) -> Result<Note> {
        let now = crate::clock::now_ms();
        let id = new_id();
        let title = input.title.unwrap_or_default().trim().to_string();
        let folder = normalize_folder(
            input
                .folder
                .as_deref()
                .unwrap_or_else(|| self.default_folder()),
        );
        let body = input.body.unwrap_or_default();
        let pinned = input.pinned.unwrap_or(false);
        let source = input.source.unwrap_or_else(|| "user".to_string());
        let tags = clean_tags(input.tags.unwrap_or_default());

        let dir = if folder.is_empty() {
            self.root.clone()
        } else {
            self.safe_join(&folder)?
        };
        self.mkdir(&dir)?;

        let file_path = self.unique_md_path(&dir, &title)?;
        let fm = Frontmatter {
            kind: None,
            archived_at: None,
            ignore_tasks: false,
            id: id.clone(),
            title: title.clone(),
            created: ms_to_iso(now),
            updated: ms_to_iso(now),
            pinned,
            source: source.clone(),
            tags: tags.clone(),
            encrypted: password.is_some(),
        };
        let encoded = password.map(|p| encrypt_note_body(&body, p)).transpose()?;
        self.write_markdown(
            &file_path,
            &serialize_markdown(&fm, encoded.as_deref().unwrap_or(&body)),
        )?;

        let rel_path = make_rel_path(&self.root, &file_path);
        self.remember_path(&id, &file_path);
        let note = Note {
            archived_at: None,
            ignore_tasks: false,
            id,
            title,
            folder,
            body,
            pinned,
            encrypted: password.is_some(),
            source,
            tags,
            created: now,
            updated: now,
            file_path: file_path.to_string_lossy().to_string(),
            rel_path,
        };
        self.cache_summary(&note);
        Ok(note)
    }

    pub fn data_dir(&self) -> Result<PathBuf> {
        let key = if self.secure() {
            self.with_keys(|keys| {
                anyhow::ensure!(
                    crate::key_manager::valid_id(&keys.header.id),
                    "无效的库标识"
                );
                Ok(format!("secure-{}", keys.header.id))
            })?
        } else {
            format!("plain-{}", local_vault_id(&self.root)?)
        };
        Ok(crate::config::config_file_path()
            .with_file_name("vaults")
            .join(key))
    }

    pub(crate) fn write_guard(&self) -> Result<fs::File> {
        let dir = self.data_dir()?;
        fs::create_dir_all(&dir)?;
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("notes.lock"))?;
        file.lock()?;
        Ok(file)
    }

    pub fn update_note(&self, id: &str, input: UpdateNoteInput) -> Result<Note> {
        self.update_checked(id, input, None)
    }

    pub fn update_checked(
        &self,
        id: &str,
        input: UpdateNoteInput,
        expected: Option<&Note>,
    ) -> Result<Note> {
        self.update_from(id, input, expected, "编辑")
    }

    pub fn update_from(
        &self,
        id: &str,
        input: UpdateNoteInput,
        expected: Option<&Note>,
        source: &str,
    ) -> Result<Note> {
        let _guard = self.write_guard()?;
        self.apply_locked(id, input, expected, source)
    }

    pub(crate) fn apply_fields(note: &mut Note, input: UpdateNoteInput) {
        if let Some(title) = input.title {
            note.title = title.trim().to_owned();
        }
        if let Some(body) = input.body {
            note.body = body;
        }
        if let Some(append) = input.append {
            if !note.body.is_empty() && !note.body.ends_with('\n') {
                note.body.push('\n');
            }
            if !note.body.is_empty() {
                note.body.push('\n');
            }
            note.body.push_str(&append);
        }
        if let Some(folder) = input.folder {
            note.folder = normalize_folder(&folder);
        }
        if let Some(pinned) = input.pinned {
            note.pinned = pinned;
        }
        if let Some(tags) = input.tags {
            note.tags = clean_tags(tags);
        }
    }

    pub(crate) fn apply_locked(
        &self,
        id: &str,
        input: UpdateNoteInput,
        expected: Option<&Note>,
        source: &str,
    ) -> Result<Note> {
        self.apply_with_ignore(id, input, expected, source, None)
    }
    pub(crate) fn apply_with_ignore(
        &self,
        id: &str,
        input: UpdateNoteInput,
        expected: Option<&Note>,
        source: &str,
        ignore: Option<bool>,
    ) -> Result<Note> {
        let mut note = self.get_note(id)?;
        if let Some(base) = expected {
            anyhow::ensure!(
                note.id == base.id
                    && note.ignore_tasks == base.ignore_tasks
                    && note.title == base.title
                    && note.body == base.body
                    && note.encrypted == base.encrypted
                    && note.rel_path == base.rel_path
                    && note.tags == base.tags
                    && note.pinned == base.pinned
                    && note.folder == base.folder,
                "笔记已更改，请重新合并"
            );
        }
        if note.encrypted && (input.body.is_some() || input.append.is_some()) {
            return Err(anyhow!(
                "该笔记已加密，请先在客户端输入密码解锁后再修改正文"
            ));
        }
        let old_path = PathBuf::from(&note.file_path);
        let old_title = note.title.clone();
        let old_folder = note.folder.clone();
        if !note.encrypted
            && (input.body.is_some()
                || input.append.is_some()
                || input.title.is_some()
                || input.folder.is_some()
                || input.pinned.is_some()
                || input.tags.is_some())
        {
            self.remember_revision(&note, source, None)?;
        }

        if let Some(value) = ignore {
            anyhow::ensure!(!note.encrypted && note.id == id, "无法修改受保护笔记");
            note.ignore_tasks = value;
        }
        Self::apply_fields(&mut note, input);
        note.updated = crate::clock::now_ms();

        let target_dir = if note.folder.is_empty() {
            self.root.clone()
        } else {
            self.safe_join(&note.folder)?
        };
        self.mkdir(&target_dir)?;

        let title_or_folder_changed = note.title != old_title || note.folder != old_folder;
        let case_only_rename = title_or_folder_changed
            && !self.secure()
            && same_case_alias(
                &old_path,
                &target_dir.join(format!("{}.md", sanitize_filename(&note.title))),
            )?;
        let new_path = if case_only_rename {
            target_dir.join(format!("{}.md", sanitize_filename(&note.title)))
        } else if title_or_folder_changed {
            let candidate = target_dir.join(format!("{}.md", sanitize_filename(&note.title)));
            if candidate == old_path {
                old_path.clone()
            } else {
                self.unique_md_path(&target_dir, &note.title)?
            }
        } else {
            old_path.clone()
        };

        let fm = Frontmatter {
            kind: None,
            archived_at: note.archived_at,
            ignore_tasks: note.ignore_tasks,
            id: note.id.clone(),
            title: note.title.clone(),
            created: ms_to_iso(note.created),
            updated: ms_to_iso(note.updated),
            pinned: note.pinned,
            source: note.source.clone(),
            tags: note.tags.clone(),
            encrypted: note.encrypted,
        };
        let serialized = serialize_markdown(&fm, &note.body);
        if case_only_rename {
            let tmp = target_dir.join(format!(".mynote-case-{}.tmp", crate::key_manager::id()));
            fs::rename(&old_path, &tmp)?;
            if let Err(e) = fs::rename(&tmp, &new_path) {
                let _ = fs::rename(&tmp, &old_path);
                return Err(e.into());
            }
            self.write_updated(&new_path, &new_path, &serialized)?;
        } else {
            self.write_updated(&old_path, &new_path, &serialized)?;
            if new_path != old_path && self.exists(&old_path)? {
                self.move_or_drop(&old_path, None)?;
            }
        }

        note.file_path = new_path.to_string_lossy().to_string();
        note.rel_path = make_rel_path(&self.root, &new_path);
        self.remember_path(&note.id, &new_path);
        self.cache_summary(&note);
        Ok(note)
    }

    /// Encrypts an existing plaintext note on disk with `password`.
    pub fn encrypt_note(&self, id: &str, password: &str) -> Result<Note> {
        let _guard = self.write_guard()?;
        let mut note = self.get_note(id)?;
        if note.encrypted {
            return Err(anyhow!("该笔记已经处于加密状态"));
        }
        let ciphertext = encrypt_note_body(&note.body, password)?;
        self.cancel_reviews(&note.id)?;
        self.protect_history(&note.id, None, Some(password))?;
        note.encrypted = true;
        note.body = ciphertext;
        note.updated = crate::clock::now_ms();

        let fm = Frontmatter {
            kind: None,
            archived_at: note.archived_at,
            ignore_tasks: note.ignore_tasks,
            id: note.id.clone(),
            title: note.title.clone(),
            created: ms_to_iso(note.created),
            updated: ms_to_iso(note.updated),
            pinned: note.pinned,
            source: note.source.clone(),
            tags: note.tags.clone(),
            encrypted: true,
        };
        if let Err(error) = self.write_markdown(
            Path::new(&note.file_path),
            &serialize_markdown(&fm, &note.body),
        ) {
            self.protect_history(&note.id, Some(password), None)?;
            return Err(error);
        }
        self.cache_summary(&note);
        Ok(note)
    }

    /// Decrypts an encrypted note's body in memory using `password` without touching disk.
    pub fn decrypt_note_content(&self, id: &str, password: &str, in_trash: bool) -> Result<Note> {
        let mut note = if in_trash {
            self.get_trash_note(id)?
        } else {
            self.get_note(id)?
        };
        if !note.encrypted {
            return Ok(note);
        }
        note.body = decrypt_note_body(&note.body, password)?;
        Ok(note)
    }

    /// Updates an encrypted note, re-encrypting its body with a fresh salt & nonce.
    /// Returns the updated `Note` with plaintext body in memory (`encrypted: true`).
    pub fn update_encrypted_note(
        &self,
        id: &str,
        input: UpdateNoteInput,
        password: &str,
    ) -> Result<Note> {
        self.update_encrypted_checked(id, input, password, None)
    }

    pub fn update_encrypted_checked(
        &self,
        id: &str,
        input: UpdateNoteInput,
        password: &str,
        expected: Option<&Note>,
    ) -> Result<Note> {
        let _guard = self.write_guard()?;
        let mut note = self.get_note(id)?;
        anyhow::ensure!(note.encrypted, "笔记加密状态已改变");
        if let Some(base) = expected {
            anyhow::ensure!(
                note.id == base.id
                    && note.title == base.title
                    && note.body == base.body
                    && note.rel_path == base.rel_path
                    && note.tags == base.tags
                    && note.pinned == base.pinned,
                "加密笔记已更改，请重新打开"
            );
        }
        // Verify password against existing stored ciphertext before overwriting.
        // Fast path: when replacing the full body within the 5-minute edit-history window
        // and this exact on-disk ciphertext was already verified with this password in-session,
        // skip redundant PBKDF2 decryption + history decryption without weakening security.
        let replacing_full_body = input.body.is_some() && input.append.is_none();
        let skip_decrypt = replacing_full_body
            && self.is_verified_cipher(&note.id, &note.body, password)
            && self.can_skip_edit_revision(&note.id);
        let mut plain_body = if skip_decrypt {
            String::new()
        } else {
            let decrypted = decrypt_note_body(&note.body, password)?;
            self.remember_verified_cipher(&note.id, &note.body, password);
            if input.title.is_some() || input.body.is_some() || input.append.is_some() {
                let mut original = note.clone();
                original.body.clone_from(&decrypted);
                self.remember_revision(&original, "编辑", Some(password))?;
            }
            decrypted
        };
        let old_path = PathBuf::from(&note.file_path);
        let old_title = note.title.clone();
        let old_folder = note.folder.clone();

        if let Some(t) = input.title {
            note.title = t.trim().to_string();
        }
        if let Some(b) = input.body {
            plain_body = b;
        }
        if let Some(app) = input.append {
            if !plain_body.is_empty() && !plain_body.ends_with('\n') {
                plain_body.push('\n');
            }
            if !plain_body.is_empty() {
                plain_body.push('\n');
            }
            plain_body.push_str(&app);
        }
        if let Some(f) = input.folder {
            note.folder = normalize_folder(&f);
        }
        if let Some(p) = input.pinned {
            note.pinned = p;
        }
        if let Some(tags) = input.tags {
            note.tags = clean_tags(tags);
        }
        note.updated = crate::clock::now_ms();

        let target_dir = if note.folder.is_empty() {
            self.root.clone()
        } else {
            self.safe_join(&note.folder)?
        };
        self.mkdir(&target_dir)?;

        let title_or_folder_changed = note.title != old_title || note.folder != old_folder;
        let case_only_rename = title_or_folder_changed
            && !self.secure()
            && same_case_alias(
                &old_path,
                &target_dir.join(format!("{}.md", sanitize_filename(&note.title))),
            )?;
        let new_path = if case_only_rename {
            target_dir.join(format!("{}.md", sanitize_filename(&note.title)))
        } else if title_or_folder_changed {
            let candidate = target_dir.join(format!("{}.md", sanitize_filename(&note.title)));
            if candidate == old_path {
                old_path.clone()
            } else {
                self.unique_md_path(&target_dir, &note.title)?
            }
        } else {
            old_path.clone()
        };

        let ciphertext = encrypt_note_body(&plain_body, password)?;
        self.remember_verified_cipher(&note.id, &ciphertext, password);
        let fm = Frontmatter {
            kind: None,
            archived_at: note.archived_at,
            ignore_tasks: note.ignore_tasks,
            id: note.id.clone(),
            title: note.title.clone(),
            created: ms_to_iso(note.created),
            updated: ms_to_iso(note.updated),
            pinned: note.pinned,
            source: note.source.clone(),
            tags: note.tags.clone(),
            encrypted: true,
        };
        let serialized = serialize_markdown(&fm, &ciphertext);
        if case_only_rename {
            let tmp = target_dir.join(format!(".mynote-case-{}.tmp", crate::key_manager::id()));
            fs::rename(&old_path, &tmp)?;
            if let Err(e) = fs::rename(&tmp, &new_path) {
                let _ = fs::rename(&tmp, &old_path);
                return Err(e.into());
            }
            self.write_updated(&new_path, &new_path, &serialized)?;
        } else {
            self.write_updated(&old_path, &new_path, &serialized)?;
            if new_path != old_path && self.exists(&old_path)? {
                self.move_or_drop(&old_path, None)?;
            }
        }

        note.body = plain_body;
        note.file_path = new_path.to_string_lossy().to_string();
        note.rel_path = make_rel_path(&self.root, &new_path);
        self.remember_path(&note.id, &new_path);
        self.cache_summary(&note);
        Ok(note)
    }

    /// Permanently removes encryption from a note after verifying `password`.
    pub fn remove_note_encryption(&self, id: &str, password: &str) -> Result<Note> {
        let _guard = self.write_guard()?;
        let mut note = self.get_note(id)?;
        if !note.encrypted {
            return Ok(note);
        }
        let plain_body = decrypt_note_body(&note.body, password)?;
        note.encrypted = false;
        note.body = plain_body;
        note.updated = crate::clock::now_ms();

        let fm = Frontmatter {
            kind: None,
            archived_at: note.archived_at,
            ignore_tasks: note.ignore_tasks,
            id: note.id.clone(),
            title: note.title.clone(),
            created: ms_to_iso(note.created),
            updated: ms_to_iso(note.updated),
            pinned: note.pinned,
            source: note.source.clone(),
            tags: note.tags.clone(),
            encrypted: false,
        };
        self.write_markdown(
            Path::new(&note.file_path),
            &serialize_markdown(&fm, &note.body),
        )?;
        self.protect_history(&note.id, Some(password), None)?;
        self.cache_summary(&note);
        Ok(note)
    }

    /// Changes the encryption password of an encrypted note.
    pub fn change_note_password(
        &self,
        id: &str,
        old_password: &str,
        new_password: &str,
    ) -> Result<Note> {
        let _guard = self.write_guard()?;
        let mut note = self.get_note(id)?;
        if !note.encrypted {
            return Err(anyhow!("该笔记未加密"));
        }
        let plain_body = decrypt_note_body(&note.body, old_password)?;
        let new_cipher = encrypt_note_body(&plain_body, new_password)?;
        self.protect_history(&note.id, Some(old_password), Some(new_password))?;
        note.updated = crate::clock::now_ms();

        let fm = Frontmatter {
            kind: None,
            archived_at: note.archived_at,
            ignore_tasks: note.ignore_tasks,
            id: note.id.clone(),
            title: note.title.clone(),
            created: ms_to_iso(note.created),
            updated: ms_to_iso(note.updated),
            pinned: note.pinned,
            source: note.source.clone(),
            tags: note.tags.clone(),
            encrypted: true,
        };
        if let Err(error) = self.write_markdown(
            Path::new(&note.file_path),
            &serialize_markdown(&fm, &new_cipher),
        ) {
            self.protect_history(&note.id, Some(new_password), Some(old_password))?;
            return Err(error);
        }
        note.body = plain_body;
        self.cache_summary(&note);
        Ok(note)
    }

    /// Change only archive metadata. A stale undo must not undo another device's edit.
    pub fn set_archived_at(
        &self,
        id: &str,
        expected: Option<i64>,
        at: Option<i64>,
    ) -> Result<Note> {
        let _guard = self.write_guard()?;
        let mut note = self.get_note(id)?;
        anyhow::ensure!(
            note.id == id && note.archived_at == expected,
            "笔记归档状态已变化"
        );
        if at == expected {
            return Ok(note);
        }
        note.archived_at = at;
        let fm = Frontmatter {
            kind: None,
            archived_at: at,
            ignore_tasks: note.ignore_tasks,
            id: note.id.clone(),
            title: note.title.clone(),
            created: ms_to_iso(note.created),
            updated: ms_to_iso(note.updated),
            pinned: note.pinned,
            source: note.source.clone(),
            tags: note.tags.clone(),
            encrypted: note.encrypted,
        };
        self.write_markdown(
            Path::new(&note.file_path),
            &serialize_markdown(&fm, &note.body),
        )?;
        self.cache_summary(&note);
        Ok(note)
    }

    /// Archive or unarchive a note by ID or exact title (idempotent, metadata-only).
    pub fn archive_note(&self, id_or_title: &str, archived: bool) -> Result<Note> {
        self.archive_note_for(id_or_title, archived, None)
    }

    pub(crate) fn archive_note_for(
        &self,
        id_or_title: &str,
        archived: bool,
        client: Option<&crate::clients::Client>,
    ) -> Result<Note> {
        let _guard = self.write_guard()?;
        let mut note = self.get_note(id_or_title)?;
        if let Some(client) = client {
            anyhow::ensure!(client.allows(&note.folder), "找不到可访问的笔记");
        }
        let target = if archived {
            Some(note.archived_at.unwrap_or_else(crate::clock::now_ms))
        } else {
            None
        };
        if note.archived_at == target {
            return Ok(note);
        }
        note.archived_at = target;
        let fm = Frontmatter {
            kind: None,
            archived_at: target,
            ignore_tasks: note.ignore_tasks,
            id: note.id.clone(),
            title: note.title.clone(),
            created: ms_to_iso(note.created),
            updated: ms_to_iso(note.updated),
            pinned: note.pinned,
            source: note.source.clone(),
            tags: note.tags.clone(),
            encrypted: note.encrypted,
        };
        self.write_markdown(
            Path::new(&note.file_path),
            &serialize_markdown(&fm, &note.body),
        )?;
        self.cache_summary(&note);
        Ok(note)
    }

    pub fn delete_note(&self, id: &str) -> Result<Note> {
        self.delete_checked(id, false)
    }

    pub fn delete_checked(&self, id: &str, exact_id: bool) -> Result<Note> {
        let _guard = self.write_guard()?;
        let note = self.get_note(id)?;
        anyhow::ensure!(!exact_id || note.id == id, "笔记身份已更改");
        self.trash_locked(&note)?;
        Ok(note)
    }

    fn trash_locked(&self, note: &Note) -> Result<PathBuf> {
        anyhow::ensure!(!note.encrypted, "请先取消笔记加密再删除");
        let path = PathBuf::from(&note.file_path);
        anyhow::ensure!(self.exists(&path)?, "笔记已移除");
        let trash_dir = if note.folder.is_empty() {
            self.root.join(".trash")
        } else {
            self.root.join(".trash").join(&note.folder)
        };
        self.mkdir(&trash_dir)?;
        let dst = self.unique_md_path(&trash_dir, &note.title)?;
        self.move_or_drop(&path, Some(&dst))?;
        self.forget_path(&note.id);
        Ok(dst)
    }

    pub fn list_trash(&self) -> Result<Vec<NoteSummary>> {
        let mut notes = self.scan_trash_notes()?;
        notes.sort_by_key(|n| std::cmp::Reverse(n.updated));
        Ok(notes.iter().map(NoteSummary::from).collect())
    }

    pub fn get_trash_note(&self, id: &str) -> Result<Note> {
        let key = id.trim();
        if key.is_empty() {
            return Err(anyhow!("Trash note ID cannot be empty"));
        }
        self.scan_trash_notes()?
            .into_iter()
            .find(|n| n.id == key)
            .ok_or_else(|| anyhow!("Trash note not found: {}", key))
    }

    pub fn restore_note(&self, id: &str) -> Result<Note> {
        let _guard = self.write_guard()?;
        self.restore_locked(self.get_trash_note(id)?)
    }

    fn restore_locked(&self, mut note: Note) -> Result<Note> {
        let src = PathBuf::from(&note.file_path);
        let target_dir = if note.folder.is_empty() {
            self.root.clone()
        } else {
            self.safe_join(&note.folder)?
        };
        self.mkdir(&target_dir)?;
        let dst = self.unique_md_path(&target_dir, &note.title)?;
        self.move_or_drop(&src, Some(&dst))?;
        note.file_path = dst.to_string_lossy().to_string();
        note.rel_path = make_rel_path(&self.root, &dst);
        self.remember_path(&note.id, &dst);
        self.cache_summary(&note);
        Ok(note)
    }

    pub fn purge_note(&self, id: &str) -> Result<Note> {
        self.purge_note_checked(id, None)
    }

    pub fn purge_note_checked(&self, id: &str, expected: Option<&RemovalGuard>) -> Result<Note> {
        let _guard = self.write_guard()?;
        self.verify_removal(None, expected)?;
        let note = self.get_trash_note(id)?;
        anyhow::ensure!(!note.encrypted, "请先恢复笔记并取消加密再删除");
        let path = PathBuf::from(&note.file_path);
        if self.exists(&path)? {
            self.move_or_drop(&path, None)?;
        }
        Ok(note)
    }

    pub fn empty_trash(&self) -> Result<usize> {
        self.empty_trash_checked(None)
    }

    pub fn empty_trash_checked(&self, expected: Option<&RemovalGuard>) -> Result<usize> {
        let _guard = self.write_guard()?;
        self.verify_removal(None, expected)?;
        let count = if self.secure() {
            let notes = self.virtual_notes(true)?;
            anyhow::ensure!(
                !notes.iter().any(|n| n.encrypted),
                "请先恢复加密笔记并取消加密"
            );
            notes.len()
        } else {
            let root = self.root.join(".trash");
            self.check_local_path(&root)?;
            if !root.exists() {
                return Ok(0);
            }
            self.check_plain_deletion(&root, None)?
        };
        let trash_root = self.root.join(".trash");
        if self.exists(&trash_root)? {
            self.move_or_drop(&trash_root, None)?;
        }
        Ok(count)
    }

    fn scan_trash_notes(&self) -> Result<Vec<Note>> {
        let trash_root = self.root.join(".trash");
        if self.secure() {
            return self.virtual_notes(true);
        }
        self.check_local_path(&trash_root)?;
        if !trash_root.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for entry in WalkDir::new(&trash_root).min_depth(1).into_iter().flatten() {
            if !entry.file_type().is_file() {
                continue;
            }
            if !entry
                .path()
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case("md"))
                .unwrap_or(false)
            {
                continue;
            }
            if let Ok(mut note) = self.read_note_file(entry.path()) {
                let rel = make_rel_path(&trash_root, entry.path());
                note.folder = parent_folder(&rel);
                note.rel_path = rel;
                out.push(note);
            }
        }
        Ok(out)
    }

    pub fn list_folders(&self) -> Result<Vec<FolderInfo>> {
        let mut dirs = BTreeSet::new();
        let mut counts = BTreeMap::new();
        if self.secure() {
            for (p, dir) in self.virtual_paths()? {
                if p.starts_with('.') || p == "assets" || p.starts_with("assets/") {
                    continue;
                }
                if dir {
                    dirs.insert(p);
                } else if p.to_ascii_lowercase().ends_with(".md")
                    && !crate::todos::reserved(&p)
                    && !self
                        .bytes(&p)
                        .is_ok_and(|raw| std::str::from_utf8(&raw).is_ok_and(hidden_from_counts))
                {
                    *counts.entry(parent_folder(&p)).or_default() += 1;
                }
            }
        } else {
            for entry in WalkDir::new(&self.root)
                .min_depth(1)
                .into_iter()
                .filter_entry(|e| !should_skip_walk_entry(e))
                .flatten()
            {
                let path = entry.path();
                let rel = make_rel_path(&self.root, path);
                if entry.file_type().is_dir() {
                    dirs.insert(rel);
                    continue;
                }
                if entry.file_type().is_file()
                    && path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("md"))
                    && !crate::todos::reserved(&rel)
                {
                    use std::io::Read;
                    let mut header = vec![];
                    if let Ok(file) = fs::File::open(path) {
                        let _ = file.take(8192).read_to_end(&mut header);
                        if hidden_from_counts(&String::from_utf8_lossy(&header)) {
                            continue;
                        }
                    }
                    *counts.entry(parent_folder(&rel)).or_default() += 1;
                }
            }
        }
        Self::folder_totals(dirs, counts)
    }
    fn folder_totals(
        dirs: BTreeSet<String>,
        counts: BTreeMap<String, usize>,
    ) -> Result<Vec<FolderInfo>> {
        // Add each folder's direct count to its ancestors once. Scanning every
        // other folder per row made sidebar refresh quadratic in the folder count.
        let mut totals = BTreeMap::<&str, usize>::new();
        for (folder, count) in &counts {
            let mut current = folder.as_str();
            loop {
                *totals.entry(current).or_default() += count;
                let Some((parent, _)) = current.rsplit_once('/') else {
                    break;
                };
                current = parent;
            }
        }
        let preferred = if dirs.contains(DEFAULT_FOLDER) {
            DEFAULT_FOLDER
        } else {
            LEGACY_DEFAULT_FOLDER
        };
        let mut list: Vec<FolderInfo> = dirs
            .into_iter()
            .map(|path| {
                let parts: Vec<&str> = path.split('/').collect();
                let name = parts.last().copied().unwrap_or("").to_string();
                let depth = parts.len().saturating_sub(1);
                let parent = if parts.len() > 1 {
                    Some(parts[..parts.len() - 1].join("/"))
                } else {
                    None
                };
                let note_count = totals.get(path.as_str()).copied().unwrap_or_default();
                FolderInfo {
                    path,
                    name,
                    parent,
                    depth,
                    note_count,
                }
            })
            .collect();

        list.sort_by(|a, b| {
            let is_default = |f: &FolderInfo| f.path.split('/').next() == Some(preferred);
            is_default(b)
                .cmp(&is_default(a))
                .then_with(|| a.path.cmp(&b.path))
        });
        Ok(list)
    }

    pub fn create_folder(&self, folder_path: &str) -> Result<FolderInfo> {
        let norm = normalize_folder(folder_path);
        if norm.is_empty() {
            return Err(anyhow!("文件夹名称不能为空"));
        }
        let target = self.safe_join(&norm)?;
        if self.exists(&target)? {
            return Err(anyhow!("文件夹「{}」已存在", norm));
        }
        self.mkdir(&target)?;
        let parts: Vec<&str> = norm.split('/').collect();
        Ok(FolderInfo {
            name: parts.last().copied().unwrap_or("").to_string(),
            parent: if parts.len() > 1 {
                Some(parts[..parts.len() - 1].join("/"))
            } else {
                None
            },
            depth: parts.len().saturating_sub(1),
            path: norm,
            note_count: 0,
        })
    }

    pub fn rename_folder(&self, old_path: &str, new_path: &str) -> Result<String> {
        let _guard = self.write_guard()?;
        let old_norm = normalize_folder(old_path);
        let new_norm = normalize_folder(new_path);
        if old_norm.is_empty() || new_norm.is_empty() {
            return Err(anyhow!("Folder path cannot be empty"));
        }
        let src = self.safe_join(&old_norm)?;
        let dst = self.safe_join(&new_norm)?;
        if !self.is_folder(&src)? {
            return Err(anyhow!("Folder not found: {}", old_norm));
        }
        if old_norm == new_norm {
            return Ok(new_norm);
        }
        let old_lower = old_norm.to_ascii_lowercase();
        let new_lower = new_norm.to_ascii_lowercase();
        let is_sub = new_norm.starts_with(&format!("{old_norm}/"))
            || ((cfg!(windows) || cfg!(target_os = "macos"))
                && new_lower.starts_with(&format!("{old_lower}/")));
        anyhow::ensure!(!is_sub, "不能移入子目录");

        let case_only = !self.secure() && same_case_alias(&src, &dst)?;
        if !case_only && self.exists(&dst)? {
            return Err(anyhow!("Target folder already exists: {}", new_norm));
        }
        if let Some(parent) = dst.parent() {
            self.mkdir(parent)?;
        }
        if case_only {
            let parent = src.parent().unwrap_or(&self.root);
            let tmp = parent.join(format!(".mynote-ren-{}", crate::key_manager::id()));
            fs::rename(&src, &tmp)?;
            if let Err(e) = fs::rename(&tmp, &dst) {
                let _ = fs::rename(&tmp, &src);
                return Err(e.into());
            }
        } else {
            self.move_or_drop(&src, Some(&dst))?;
        }
        Ok(new_norm)
    }

    fn check_plain_deletion(
        &self,
        dir: &Path,
        mut preserve: Option<&mut Vec<Note>>,
    ) -> Result<usize> {
        let mut count = 0;
        for entry in WalkDir::new(dir).min_depth(1).follow_links(false) {
            let entry = entry?;
            if !entry.file_type().is_file()
                || !entry
                    .path()
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
            {
                continue;
            }
            let note = self.read_note_file(entry.path())?;
            if let Some(keep) = &mut preserve
                && note.archived_at.is_some()
            {
                keep.push(note);
                continue;
            }
            anyhow::ensure!(!note.encrypted, "包含加密笔记，请先取消加密再删除");
            count += 1;
        }
        Ok(count)
    }

    pub fn delete_folder(&self, folder_path: &str) -> Result<()> {
        self.delete_folder_checked(folder_path, None)
    }

    pub fn delete_folder_checked(
        &self,
        folder_path: &str,
        expected: Option<&RemovalGuard>,
    ) -> Result<()> {
        let _guard = self.write_guard()?;
        self.verify_removal(Some(folder_path), expected)?;
        let norm = normalize_folder(folder_path);
        if norm.is_empty() {
            return Err(anyhow!("Cannot delete vault root"));
        }
        anyhow::ensure!(norm != self.default_folder(), "无法删除默认文件夹");
        let target = self.safe_join(&norm)?;
        if !self.is_folder(&target)? {
            return Err(anyhow!("Folder not found: {}", norm));
        }
        if self.secure() {
            return self.trash_secure_folder(&target);
        }
        self.trash_plain_folder(&target, |dir| {
            trash::delete(dir).context("无法移入系统回收站，已取消删除")
        })
    }

    fn trash_plain_folder(
        &self,
        target: &Path,
        trash_folder: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<()> {
        let mut archived = Vec::new();
        self.check_plain_deletion(target, Some(&mut archived))?;
        if archived.is_empty() {
            return trash_folder(target);
        }
        let dest = self.safe_join(self.default_folder())?;
        anyhow::ensure!(!dest.starts_with(target), "无法删除默认文件夹");
        self.mkdir(&dest)?;
        // Keep the original paths and delay updating the catalog until the
        // system accepts the folder. A failed move must also undo prior moves.
        let mut moved = Vec::new();
        let result = (|| -> Result<()> {
            for note in archived {
                let path = self.unique_md_path(&dest, &note.title)?;
                self.move_or_drop(Path::new(&note.file_path), Some(&path))?;
                moved.push((note, path));
            }
            trash_folder(target)
        })();
        if let Err(error) = result {
            let mut stranded = 0;
            for (note, path) in moved.into_iter().rev() {
                let original = Path::new(&note.file_path);
                if !matches!(original.try_exists(), Ok(false))
                    || fs::rename(&path, original).is_err()
                {
                    self.remember_path(&note.id, &path);
                    stranded += 1;
                }
            }
            anyhow::ensure!(
                stranded == 0,
                "有 {stranded} 篇归档笔记未能移回原目录，请检查默认文件夹"
            );
            return Err(error);
        }
        for (mut note, path) in moved {
            note.folder = self.default_folder().into();
            note.rel_path = make_rel_path(&self.root, &path);
            note.file_path = path.to_string_lossy().into();
            self.remember_path(&note.id, &path);
            self.cache_summary(&note);
        }
        Ok(())
    }

    pub fn list_tags(&self) -> Result<Vec<TagInfo>> {
        let notes = self.scan_all_notes()?;
        Ok(Self::count_tags(
            notes
                .into_iter()
                .filter(|n| n.archived_at.is_none())
                .flat_map(|note| note.tags),
        ))
    }

    pub fn count_tags(tags: impl Iterator<Item = String>) -> Vec<TagInfo> {
        let mut map: BTreeMap<String, usize> = BTreeMap::new();
        for t in tags {
            *map.entry(t).or_default() += 1;
        }
        let mut list: Vec<TagInfo> = map
            .into_iter()
            .map(|(name, count)| TagInfo { name, count })
            .collect();
        list.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
        list
    }

    pub fn rename_tag(&self, old_tag: &str, new_tag: &str) -> Result<usize> {
        let old_clean = old_tag.trim().trim_start_matches('#');
        let new_clean = new_tag.trim().trim_start_matches('#');
        if old_clean.is_empty() || new_clean.is_empty() {
            return Err(anyhow!("Tag name cannot be empty"));
        }
        self.rewrite_tag(old_clean, Some(new_clean))
            .map(|changes| changes.len())
    }

    pub fn delete_tag(&self, tag: &str) -> Result<usize> {
        let clean = tag.trim().trim_start_matches('#');
        if clean.is_empty() {
            return Ok(0);
        }
        self.rewrite_tag(clean, None).map(|changes| changes.len())
    }

    pub fn rewrite_tag(&self, old: &str, replacement: Option<&str>) -> Result<Vec<UndoNote>> {
        let mut changes = Vec::new();
        let _guard = self.write_guard()?;
        let old = old.trim().trim_start_matches('#').to_lowercase();
        let replacement = replacement.map(|tag| tag.trim().trim_start_matches('#'));
        anyhow::ensure!(
            !old.is_empty() && replacement.is_none_or(|s| !s.is_empty()),
            "标签不能为空"
        );
        let updated = ms_to_iso(crate::clock::now_ms());
        let mut edit = |raw: &str| -> Option<String> {
            let (fm, body) = parse_markdown(raw);
            let mut fm = fm?;
            if !fm.tags.iter().any(|tag| tag.to_lowercase() == old) {
                return None;
            }
            let before = fm.tags.clone();
            fm.tags = clean_tags(
                fm.tags
                    .into_iter()
                    .filter_map(|tag| {
                        if tag.to_lowercase() == old {
                            replacement.map(str::to_owned)
                        } else {
                            Some(tag)
                        }
                    })
                    .collect(),
            );
            if before == fm.tags {
                return None;
            }
            changes.push(UndoNote::tags(fm.id.clone(), before, fm.tags.clone()));
            fm.updated = updated.clone();
            Some(crate::frontmatter::merge_fields(
                raw,
                &serialize_markdown(&fm, &body),
            ))
        };
        if self.secure() {
            self.with_store(|s| s.edit_markdown(edit))?;
            return Ok(changes);
        }
        // Walk once and edit by path. An ID lookup per note would rescan the entire
        // vault, and duplicate IDs in externally copied files could target the wrong file.
        for path in self.markdown_paths() {
            if let Some(new) = edit(&fs::read_to_string(&path)?) {
                anyhow::ensure!(new.len() as u64 <= MAX_NOTE_FILE_BYTES, "笔记过大");
                self.write_file(&path, new.as_bytes())?;
            }
        }
        Ok(changes)
    }

    pub fn list_assets(&self) -> Result<Vec<String>> {
        let mut paths = Vec::new();
        if self.secure() {
            for (path, directory) in self.virtual_paths()? {
                if !directory && path.starts_with("assets/") {
                    paths.push(path);
                }
            }
        } else {
            let dir = self.root.join("assets");
            self.check_local_path(&dir)?;
            if dir.is_dir() {
                for entry in WalkDir::new(dir)
                    .min_depth(1)
                    .follow_links(false)
                    .into_iter()
                    .filter_entry(|entry| self.check_local_path(entry.path()).is_ok())
                {
                    let entry = entry?;
                    if entry.file_type().is_file() {
                        let path = make_rel_path(&self.root, entry.path());
                        if crate::secure_vault::path_ok(&path).is_ok() {
                            paths.push(path);
                        }
                    }
                }
            }
        }
        paths.sort_unstable();
        Ok(paths)
    }

    pub fn preview_asset(&self, relative: &str) -> Result<Vec<u8>> {
        const MAX: usize = 32 * 1024 * 1024;
        crate::secure_vault::path_ok(relative)?;
        anyhow::ensure!(relative.starts_with("assets/"), "仅预览库内附件");
        if !self.secure() {
            let path = self.root.join(relative);
            self.check_local_path(&path)?;
            anyhow::ensure!(fs::metadata(path)?.len() <= MAX as u64, "图片超过 32 MB");
        }
        let data = self.bytes(relative)?;
        anyhow::ensure!(data.len() <= MAX, "图片超过 32 MB");
        Ok(data)
    }

    pub fn save_asset(&self, filename: &str, bytes: &[u8]) -> Result<String> {
        let _guard = self.write_guard()?;
        self.save_asset_locked(filename, bytes)
    }

    pub fn append_asset_links(&self, text: &str, files: &[(&str, &[u8], bool)]) -> Result<String> {
        let _guard = self.write_guard()?;
        self.append_asset_links_locked(text, files)
    }

    pub(crate) fn append_asset_links_locked(
        &self,
        text: &str,
        files: &[(&str, &[u8], bool)],
    ) -> Result<String> {
        let mut body = text.to_owned();
        for &(filename, bytes, image) in files {
            let name = filename.replace(['\n', '\r'], "_");
            let file_name = if name.contains('.') {
                name.clone()
            } else {
                format!("{name}.bin")
            };
            let path = self.save_asset_locked(&file_name, bytes)?;
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            if image {
                body.push('!');
            }
            let mut label = String::new();
            for ch in name.chars() {
                if matches!(
                    ch,
                    '[' | ']' | '\\' | '*' | '_' | '`' | '<' | '>' | '&' | '~' | '|'
                ) {
                    label.push('\\');
                }
                label.push(ch);
            }
            body.push_str(&format!("[{label}]({path})"));
        }
        Ok(body)
    }

    fn save_asset_locked(&self, filename: &str, bytes: &[u8]) -> Result<String> {
        use sha2::{Digest, Sha256};
        let assets_dir = self.root.join("assets");
        self.mkdir(&assets_dir)?;
        let ext_raw: String = Path::new(filename)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("png")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(16)
            .collect();
        let ext = if ext_raw.is_empty() {
            "png".to_string()
        } else {
            ext_raw.to_ascii_lowercase()
        };
        let hash = format!("{:x}", Sha256::digest(bytes));
        for index in 0..32 {
            let name = if index == 0 {
                format!("{hash}.{ext}")
            } else {
                format!("{hash}-{index}.{ext}")
            };
            let relative = format!("assets/{name}");
            let dst = assets_dir.join(&name);
            self.check_local_path(&dst)?;
            if self.exists(&dst)? {
                if self.bytes(&relative)? == bytes {
                    return Ok(relative);
                }
            } else {
                self.write_file(&dst, bytes)?;
                return Ok(relative);
            }
        }
        Err(anyhow!("无法生成唯一的附件文件名"))
    }

    /// Stream plain notes without materializing a second full vault in memory.
    pub fn visit_catalog(&self, mut visit: impl FnMut(&Note) -> bool) -> Result<Vec<FolderInfo>> {
        let mut counts = BTreeMap::new();
        let mut dirs = BTreeSet::new();
        if self.secure() {
            for (p, dir) in self.virtual_paths()? {
                if dir && !p.starts_with('.') && p != "assets" && !p.starts_with("assets/") {
                    dirs.insert(p);
                }
            }
            for note in self.virtual_notes(false)? {
                if note.archived_at.is_none() && !note.folder.is_empty() {
                    *counts.entry(note.folder.clone()).or_default() += 1;
                }
                if !visit(&note) {
                    break;
                }
            }
            return Self::folder_totals(dirs, counts);
        }
        let mut paths = std::collections::HashMap::new();
        let mut db = self.location_db().ok();
        let mut cached = HashMap::new();
        if let Some(db) = &db
            && let Ok(mut stmt) = db.prepare(
                "SELECT path,size,mtime,digest,summary FROM stamps_v1 JOIN catalog USING(id)",
            )
            && let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Vec<u8>>(4)?,
                ))
            })
        {
            for (p, size, modified, digest, data) in rows.flatten() {
                cached.insert(p, (size, modified, digest, data));
            }
        }
        let mut stamps = Vec::new();
        for entry in WalkDir::new(&self.root)
            .min_depth(1)
            .into_iter()
            .filter_entry(|e| !should_skip_walk_entry(e))
            .flatten()
        {
            if entry.file_type().is_dir() {
                dirs.insert(make_rel_path(&self.root, entry.path()));
                continue;
            }
            if !entry.file_type().is_file()
                || !entry
                    .path()
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("md"))
            {
                continue;
            }
            let path = entry.into_path();
            let rel = make_rel_path(&self.root, &path);
            if crate::todos::reserved(&rel) {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if meta.len() > MAX_NOTE_FILE_BYTES {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            if crate::todos::marked(&raw) {
                continue;
            }
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |t| t.as_nanos() as i64);
            let size = meta.len() as i64;
            // The catalog is published after the scan. A crash, cancellation or
            // concurrent edit can leave the two tables at different revisions.
            // Bind each stamp to both the file and the exact cached metadata.
            let raw_hash = content_hash(raw.as_bytes());
            let stamp_for = |data: &[u8]| {
                use std::hash::{DefaultHasher, Hasher};
                let mut h = DefaultHasher::new();
                h.write_u64(raw_hash);
                h.write(data);
                h.finish() as i64
            };
            let hit = cached.remove(&rel).and_then(|(len, stamp, hash, data)| {
                if size != len || modified != stamp || stamp_for(&data) != hash {
                    return None;
                }
                let s = serde_json::from_slice::<NoteSummary>(&data).ok()?;
                if s.rel_path != rel
                    || s.file_path != path.to_string_lossy()
                    || s.encrypted
                    || s.id.starts_with("ext_")
                {
                    return None;
                }
                let body = crate::frontmatter::cached_body(&raw)?;
                if is_encrypted_payload(&body) {
                    return None;
                }
                Some((
                    Note {
                        id: s.id,
                        title: s.title,
                        folder: s.folder,
                        body,
                        pinned: s.pinned,
                        archived_at: s.archived_at,
                        ignore_tasks: s.ignore_tasks,
                        encrypted: false,
                        source: s.source,
                        tags: s.tags,
                        created: s.created,
                        updated: s.updated,
                        file_path: s.file_path,
                        rel_path: s.rel_path,
                    },
                    hash,
                ))
            });
            let (note, digest) = if let Some(hit) = hit {
                hit
            } else {
                let mtime = modified / 1_000_000;
                let ctime = meta
                    .created()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(mtime, |t| t.as_millis() as i64);
                let Ok(note) = self.decode_note(&path, &raw, ctime, mtime) else {
                    continue;
                };
                let mut metadata = NoteSummary::from(&note);
                metadata.snippet.clear();
                (note, stamp_for(&serde_json::to_vec(&metadata)?))
            };
            if !visit(&note) {
                return Ok(vec![]);
            }
            if note.archived_at.is_none() && !note.folder.is_empty() {
                *counts.entry(note.folder.clone()).or_default() += 1;
            }
            paths.entry(note.id.clone()).or_insert(path);
            stamps.push((rel, size, modified, digest, note.id))
        }
        self.refresh_paths(paths);
        if let Some(db) = &mut db
            && let Ok(tx) = db.transaction()
        {
            if let Ok(mut stmt) = tx.prepare(
                "INSERT INTO stamps_v1 VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(path) DO UPDATE SET size=excluded.size,mtime=excluded.mtime,
                 digest=excluded.digest,id=excluded.id
                 WHERE digest!=excluded.digest OR mtime!=excluded.mtime OR id!=excluded.id",
            ) {
                for row in stamps {
                    let _ = stmt.execute(row);
                }
            }
            for p in cached.keys() {
                let _ = tx.execute("DELETE FROM stamps_v1 WHERE path=?1", [p]);
            }
            let _ = tx.commit();
        }
        Self::folder_totals(dirs, counts)
    }
    /// A watcher notification may only refresh a known, unchanged identity.
    /// Renames and unrecognized files require a directory reconciliation.
    pub fn changed_note(&self, path: &Path) -> Option<Note> {
        if self.secure() {
            return None;
        }
        self.check_local_path(path).ok()?;
        let note = self.read_note_file(path).ok()?;
        if self.locations.lock().ok()?.get(&note.id)?.as_path() != path {
            return None;
        }
        self.cache_summary(&note);
        Some(note)
    }
    pub fn known_note(&self, id: &str) -> Option<Note> {
        if self.secure() {
            return None;
        }
        let path = self
            .locations
            .lock()
            .ok()?
            .get(id)
            .cloned()
            .or_else(|| self.cached_location(id))?;
        self.check_local_path(&path).ok()?;
        self.read_note_file(&path).ok().filter(|n| n.id == id)
    }

    fn scan_all_notes(&self) -> Result<Vec<Note>> {
        if self.secure() {
            return self.virtual_notes(false);
        }
        let mut paths = std::collections::HashMap::new();
        let mut notes = Vec::new();
        for path in self.markdown_paths() {
            if let Ok(note) = self.read_note_file(&path) {
                paths.entry(note.id.clone()).or_insert(path);
                notes.push(note);
            }
        }
        self.refresh_paths(paths);
        Ok(notes)
    }

    fn markdown_paths(&self) -> impl Iterator<Item = PathBuf> + '_ {
        WalkDir::new(&self.root)
            .min_depth(1)
            .into_iter()
            .filter_entry(|e| !should_skip_walk_entry(e))
            .flatten()
            .filter(|entry| {
                entry.file_type().is_file()
                    && entry
                        .path()
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
            })
            .map(|entry| entry.into_path())
    }

    fn virtual_notes(&self, trash: bool) -> Result<Vec<Note>> {
        self.with_store(|store| {
            let mut notes = vec![];
            for (name, raw) in store.markdown(trash)? {
                if crate::todos::reserved(&name) || crate::todos::marked(&raw) {
                    continue;
                }
                let mut n = self.decode_note(&self.root.join(&name), &raw, 0, 0)?;
                if trash {
                    n.rel_path = name[7..].to_string();
                    n.folder = parent_folder(&n.rel_path);
                }
                notes.push(n);
            }
            if !trash {
                let mut locations = self.locations.lock().unwrap();
                locations.clear();
                for note in &notes {
                    locations
                        .entry(note.id.clone())
                        .or_insert_with(|| PathBuf::from(&note.file_path));
                }
            }
            Ok(notes)
        })
    }

    fn write_markdown(&self, path: &Path, content: &str) -> Result<()> {
        self.write_updated(path, path, content)
    }
    fn write_updated(&self, original: &Path, path: &Path, content: &str) -> Result<()> {
        let mut merged = content.to_owned();
        if let Ok(p) = self.vpath(original)
            && let Ok(old) = self.bytes(&p)
            && let Ok(raw) = String::from_utf8(old)
        {
            merged = crate::frontmatter::merge_fields(&raw, content);
            if raw.contains("\r\n") && !raw.replace("\r\n", "").contains('\n') {
                merged = merged.replace("\r\n", "\n").replace('\n', "\r\n");
            }
        }
        anyhow::ensure!(
            self.secure() || merged.len() as u64 <= MAX_NOTE_FILE_BYTES,
            "保存后笔记将超过 16 MB，已保留原文件"
        );
        self.write_file(path, merged.as_bytes())?;
        if !self.secure() {
            *self.last_markdown.lock().unwrap() = Some((
                path.to_owned(),
                merged.len() as u64,
                content_hash(merged.as_bytes()),
            ));
        }
        Ok(())
    }

    fn unique_md_path(&self, dir: &Path, title: &str) -> Result<PathBuf> {
        anyhow::ensure!(
            dir != self.root
                || !crate::todos::reserved(&format!("{}.md", sanitize_filename(title))),
            "该文件名由待办事项保留"
        );
        if !self.secure() {
            return Ok(unique_md_path(dir, title));
        }
        let base = sanitize_filename(title);
        for n in 1..10000 {
            let p = dir.join(if n == 1 {
                format!("{base}.md")
            } else {
                format!("{base} ({n}).md")
            });
            if !self.exists(&p)? {
                return Ok(p);
            }
        }
        Err(anyhow!("文件名冲突过多"))
    }

    fn read_note_file(&self, path: &Path) -> Result<Note> {
        let meta = fs::metadata(path)?;
        anyhow::ensure!(
            meta.len() <= MAX_NOTE_FILE_BYTES,
            "笔记文件过大（超过 16 MB），已跳过"
        );
        let raw = fs::read_to_string(path)?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or_else(crate::clock::now_ms);
        let ctime = meta
            .created()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(mtime);

        self.decode_note(path, &raw, ctime, mtime)
    }
    pub fn backup_note(&self, relative: &str, raw: &str) -> Result<Note> {
        crate::secure_vault::path_ok(relative)?;
        anyhow::ensure!(crate::backup::is_note_path(relative), "请选择有效笔记");
        self.decode_note(&self.root.join(relative), raw, 0, 0)
    }

    pub fn recover_copy(&self, relative: &str, raw: &str) -> Result<Note> {
        let _guard = self.write_guard()?;
        let mut note = self.backup_note(relative, raw)?;
        let dir = if note.folder.is_empty() {
            self.root.clone()
        } else {
            self.safe_join(&note.folder)?
        };
        self.mkdir(&dir)?;
        note.title = format!("{}（恢复副本）", note.title);
        let path = self.unique_md_path(&dir, &note.title)?;
        let now = crate::clock::now_ms();
        let fm = Frontmatter {
            kind: None,
            archived_at: note.archived_at,
            ignore_tasks: note.ignore_tasks,
            id: new_id(),
            title: note.title,
            created: ms_to_iso(now),
            updated: ms_to_iso(now),
            pinned: false,
            source: "user".into(),
            tags: note.tags,
            encrypted: note.encrypted,
        };
        let data = serialize_markdown(&fm, &note.body);
        self.write_markdown(&path, &data)?;
        self.remember_path(&fm.id, &path);
        self.decode_note(&path, &data, now, now)
    }

    pub(crate) fn decode_note(
        &self,
        path: &Path,
        raw: &str,
        ctime: i64,
        mtime: i64,
    ) -> Result<Note> {
        let rel_path = make_rel_path(&self.root, path);
        let folder = parent_folder(&rel_path);
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("无标题")
            .to_string();

        anyhow::ensure!(
            !crate::todos::reserved(&rel_path) && !crate::todos::marked(raw),
            "专用待办文件"
        );
        let (fm_opt, body) = parse_markdown(raw);
        if let Some(fm) = fm_opt {
            let encrypted = fm.encrypted || is_encrypted_payload(&body);
            Ok(Note {
                archived_at: fm.archived_at,
                ignore_tasks: fm.ignore_tasks,
                id: fm.id,
                title: fm.title,
                folder,
                body,
                pinned: fm.pinned,
                encrypted,
                source: fm.source,
                tags: fm.tags,
                created: iso_to_ms(&fm.created).unwrap_or(ctime),
                updated: iso_to_ms(&fm.updated).unwrap_or(mtime),
                file_path: path.to_string_lossy().to_string(),
                rel_path,
            })
        } else {
            // External plain .md without frontmatter — deterministic id from rel_path
            let id = format!("ext_{:x}", fnv1a_hash(rel_path.as_bytes()));
            let encrypted = is_encrypted_payload(&body);
            Ok(Note {
                id,
                archived_at: None,
                ignore_tasks: false,
                title: stem,
                folder,
                body,
                pinned: false,
                encrypted,
                source: "user".to_string(),
                tags: Vec::new(),
                created: ctime,
                updated: mtime,
                file_path: path.to_string_lossy().to_string(),
                rel_path,
            })
        }
    }

    fn safe_join(&self, rel: &str) -> Result<PathBuf> {
        let mut p = self.root.clone();
        for comp in Path::new(rel).components() {
            match comp {
                Component::Normal(seg) => {
                    let s = seg.to_string_lossy();
                    let lower = s.to_ascii_lowercase();
                    if s.starts_with('.')
                        || s.ends_with(['.', ' '])
                        || s.contains([':', '\0', '*', '?', '"', '<', '>', '|'])
                        || IGNORED_DIRS.iter().any(|d| *d == lower)
                        || matches!(lower.as_str(), "vault.meta" | "index.enc")
                        || is_windows_reserved_name(&s)
                    {
                        return Err(anyhow!("Invalid folder segment: {}", s));
                    }
                    p.push(seg);
                }
                _ => return Err(anyhow!("Invalid path: {}", rel)),
            }
        }
        Ok(p)
    }
}

// Two case variants can be distinct files, even on Windows and macOS volumes.
fn same_case_alias(old: &Path, new: &Path) -> Result<bool> {
    Ok(old != new
        && old
            .to_string_lossy()
            .eq_ignore_ascii_case(&new.to_string_lossy())
        && new.try_exists()?
        && !new.is_symlink()
        && old.canonicalize()? == new.canonicalize()?)
}

pub(crate) fn local_vault_id(root: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let root = root.canonicalize()?;
    let dir = crate::config::config_file_path().with_file_name("vaults");
    let key = format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()));
    let path = dir.join(format!("{key}.id"));
    if !path.try_exists()? {
        fs::create_dir_all(&dir)?;
        let mut file = tempfile::NamedTempFile::new_in(&dir)?;
        std::io::Write::write_all(&mut file, crate::key_manager::id().as_bytes())?;
        file.as_file().sync_all()?;
        if let Err(error) = file.persist_noclobber(&path)
            && error.error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(error.error.into());
        }
    }
    let id = fs::read_to_string(path)?;
    anyhow::ensure!(crate::key_manager::valid_id(&id), "本机笔记库标识不可用");
    Ok(id)
}

fn content_hash(bytes: &[u8]) -> u64 {
    use std::hash::{DefaultHasher, Hasher};
    let mut digest = DefaultHasher::new();
    digest.write(bytes);
    digest.finish()
}

fn new_id() -> String {
    const CHARS: &[u8] = b"0123456789abcdefghjkmnpqrstvwxyz";
    let mut rng = rand::thread_rng();
    let ts = crate::clock::now_ms() as u64;
    let mut out = format!("{:x}", ts);
    for _ in 0..6 {
        out.push(CHARS[rng.gen_range(0..CHARS.len())] as char);
    }
    out
}

fn fnv1a_hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn normalize_folder(raw: &str) -> String {
    raw.replace('\\', "/")
        .split('/')
        .map(|s| s.trim())
        // Preserve '..' so safe_join rejects it instead of silently retargeting an operation.
        .filter(|s| !s.is_empty() && *s != ".")
        .collect::<Vec<_>>()
        .join("/")
}

fn clean_tags(tags: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for t in tags {
        let c = t.trim().trim_start_matches('#').to_string();
        if !c.is_empty() && seen.insert(c.to_lowercase()) {
            out.push(c);
        }
    }
    out
}

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub fn sanitize_filename(title: &str) -> String {
    let cleaned: String = title
        .trim()
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\n' | '\r' | '\t' => '-',
            _ => c,
        })
        .take(80)
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim().to_string();
    if cleaned.is_empty() {
        "无标题".to_string()
    } else if is_windows_reserved_name(&cleaned) {
        format!("_{cleaned}")
    } else {
        cleaned
    }
}

fn unique_md_path(dir: &Path, title: &str) -> PathBuf {
    let base = sanitize_filename(title);
    let first = dir.join(format!("{}.md", base));
    if !first.exists() {
        return first;
    }
    for i in 2..9999 {
        let p = dir.join(format!("{} ({}).md", base, i));
        if !p.exists() {
            return p;
        }
    }
    dir.join(format!("{}_{}.md", base, new_id()))
}

fn make_rel_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn hidden_from_counts(raw: &str) -> bool {
    crate::todos::marked(raw)
        || (raw.contains("archived_at:")
            && crate::frontmatter::parse_markdown(raw)
                .0
                .is_some_and(|fm| fm.archived_at.is_some()))
}

fn parent_folder(rel: &str) -> String {
    match rel.rfind('/') {
        Some(idx) => rel[..idx].to_string(),
        None => String::new(),
    }
}

/// Summary of a completed vault directory migration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationReport {
    pub same_path: bool,
    pub moved_files: usize,
    pub moved_dirs: usize,
    pub renamed_conflicts: usize,
    pub cleanup_incomplete: bool,
}

/// Holds verified migration state between Phase 1 (copy & verify) and Phase 3 (source cleanup).
#[derive(Debug, Clone)]
pub struct VaultMigrationState {
    src_root: PathBuf,
    migrated_files: Vec<PathBuf>,
    migrated_dirs: Vec<PathBuf>,
    pub report: MigrationReport,
}

impl VaultMigrationState {
    /// Removes the migrated files and empty subdirectories from the old vault root.
    /// Call only after the new vault has been opened and persisted in config.
    pub fn cleanup_source(mut self) -> MigrationReport {
        if self.report.same_path || !self.src_root.exists() {
            return self.report;
        }

        for file in &self.migrated_files {
            if file.exists() && fs::remove_file(file).is_err() {
                self.report.cleanup_incomplete = true;
            }
        }

        // Remove subdirectories bottom-up (deepest first).
        let mut dirs = self.migrated_dirs;
        dirs.sort_by_cached_key(|dir| std::cmp::Reverse(dir.components().count()));
        for dir in &dirs {
            if dir.exists() && fs::remove_dir(dir).is_err() {
                self.report.cleanup_incomplete = true;
            }
        }

        // Remove the old root itself if it is now completely empty (best-effort with short retries
        // so Windows file watchers have time to release their directory handle).
        if !self.report.cleanup_incomplete && self.src_root.exists() {
            let is_empty = fs::read_dir(&self.src_root)
                .map(|mut it| it.next().is_none())
                .unwrap_or(false);
            if is_empty {
                for attempt in 0..5 {
                    if fs::remove_dir(&self.src_root).is_ok() {
                        break;
                    }
                    if attempt < 4 {
                        std::thread::sleep(std::time::Duration::from_millis(60));
                    }
                }
            }
        }

        self.report
    }
}

/// Resolves `path` to a canonical path even when leaf directories do not exist yet,
/// so nested/overlapping path validation runs before creating any target directories.
fn resolve_path_for_compare(path: &Path) -> Result<PathBuf> {
    if path.exists() {
        return fs::canonicalize(path).with_context(|| format!("无法访问目录：{}", path.display()));
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut tail = Vec::new();
    let mut cur = abs.as_path();
    while !cur.exists() {
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        }
        match cur.parent() {
            Some(parent) => cur = parent,
            None => break,
        }
    }
    let mut base = if cur.exists() {
        fs::canonicalize(cur).with_context(|| format!("无法访问目录：{}", cur.display()))?
    } else {
        cur.to_path_buf()
    };
    for seg in tail.into_iter().rev() {
        base.push(seg);
    }
    Ok(base)
}

/// Phase 1 of vault migration: validates paths, copies all notes, folders, `.trash`, `assets`,
/// and any other files from `src` to `dst` without overwriting conflicting files, and verifies
/// copied byte lengths before anything in `src` is touched.
pub fn copy_vault_contents(src: &Path, dst: &Path) -> Result<VaultMigrationState> {
    if !src.exists() {
        fs::create_dir_all(dst)
            .with_context(|| format!("无法创建目标文件夹：{}", dst.display()))?;
        return Ok(VaultMigrationState {
            src_root: src.to_path_buf(),
            migrated_files: Vec::new(),
            migrated_dirs: Vec::new(),
            report: MigrationReport::default(),
        });
    }

    let src_canon = resolve_path_for_compare(src)?;
    let dst_canon = resolve_path_for_compare(dst)?;

    if src_canon == dst_canon {
        return Ok(VaultMigrationState {
            src_root: src.to_path_buf(),
            migrated_files: Vec::new(),
            migrated_dirs: Vec::new(),
            report: MigrationReport {
                same_path: true,
                ..Default::default()
            },
        });
    }
    if dst_canon.starts_with(&src_canon) {
        return Err(anyhow!("不能将存储位置迁移到当前笔记目录的子文件夹中"));
    }
    if src_canon.starts_with(&dst_canon) {
        return Err(anyhow!(
            "不能将存储位置迁移到当前笔记目录的上级目录中，请选择独立的文件夹"
        ));
    }

    fs::create_dir_all(dst).with_context(|| format!("无法创建目标文件夹：{}", dst.display()))?;

    // Verify target directory is writable before copying any user files.
    let probe = dst.join(format!(".mynote_migrate_probe_{}.tmp", new_id()));
    fs::write(&probe, b"ok").with_context(|| format!("目标文件夹不可写：{}", dst.display()))?;
    let _ = fs::remove_file(&probe);

    let mut migrated_dirs = Vec::new();
    let mut migrated_files = Vec::new();
    let mut report = MigrationReport::default();

    for entry_res in WalkDir::new(src).min_depth(1).follow_links(false) {
        let entry = entry_res.with_context(|| "遍历原笔记目录失败")?;
        let src_path = entry.path();
        let rel = src_path
            .strip_prefix(src)
            .with_context(|| "解析相对路径失败")?;
        let target = dst.join(rel);

        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)
                .with_context(|| format!("无法创建目录：{}", target.display()))?;
            migrated_dirs.push(src_path.to_path_buf());
            report.moved_dirs += 1;
        } else if entry.file_type().is_file() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("无法创建父目录：{}", parent.display()))?;
            }
            let src_len = fs::metadata(src_path)?.len();
            if target.exists() {
                if !files_identical(src_path, &target)? {
                    let non_conflict = if crate::todos::reserved(&rel.to_string_lossy()) {
                        // A generic "(迁移)" copy would be hidden from both lists.
                        crate::todos::TodoStore::decode(&fs::read_to_string(src_path)?)
                            .context("待办文件冲突，请先检查原库与目标库")?;
                        let copy = dst.join(format!("_mynote_todos（冲突副本-{}）.md", new_id()));
                        anyhow::ensure!(!copy.try_exists()?, "待办副本已存在");
                        copy
                    } else {
                        unique_migrated_path(&target)
                    };
                    fs::copy(src_path, &non_conflict).with_context(|| {
                        format!(
                            "复制文件失败：{} -> {}",
                            src_path.display(),
                            non_conflict.display()
                        )
                    })?;
                    let copied_len = fs::metadata(&non_conflict)?.len();
                    if copied_len != src_len {
                        return Err(anyhow!(
                            "文件校验失败（大小不一致）：{}",
                            non_conflict.display()
                        ));
                    }
                    report.renamed_conflicts += 1;
                }
            } else {
                fs::copy(src_path, &target).with_context(|| {
                    format!(
                        "复制文件失败：{} -> {}",
                        src_path.display(),
                        target.display()
                    )
                })?;
                let copied_len = fs::metadata(&target)?.len();
                if copied_len != src_len {
                    return Err(anyhow!("文件校验失败（大小不一致）：{}", target.display()));
                }
            }
            migrated_files.push(src_path.to_path_buf());
            report.moved_files += 1;
        }
    }

    Ok(VaultMigrationState {
        src_root: src.to_path_buf(),
        migrated_files,
        migrated_dirs,
        report,
    })
}

/// Convenience one-shot migration (copy, verify, then clean up source).
pub fn migrate_vault(src: &Path, dst: &Path) -> Result<MigrationReport> {
    let state = copy_vault_contents(src, dst)?;
    Ok(state.cleanup_source())
}

fn files_identical(a: &Path, b: &Path) -> Result<bool> {
    use std::io::Read;
    let ma = fs::metadata(a)?;
    let mb = fs::metadata(b)?;
    if ma.len() != mb.len() {
        return Ok(false);
    }
    let mut fa = fs::File::open(a)?;
    let mut fb = fs::File::open(b)?;
    let mut buf_a = [0u8; 64 * 1024];
    let mut buf_b = [0u8; 64 * 1024];
    loop {
        let na = fa.read(&mut buf_a)?;
        if na == 0 {
            return Ok(true);
        }
        let mut read_b = 0;
        while read_b < na {
            let nb = fb.read(&mut buf_b[read_b..na])?;
            if nb == 0 {
                return Ok(false);
            }
            read_b += nb;
        }
        if buf_a[..na] != buf_b[..na] {
            return Ok(false);
        }
    }
}

fn unique_migrated_path(target: &Path) -> PathBuf {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let stem = target
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = target.extension().and_then(|s| s.to_str());
    let make = |suffix: &str| match ext {
        Some(e) if !e.is_empty() => parent.join(format!("{} ({}).{}", stem, suffix, e)),
        _ => parent.join(format!("{} ({})", stem, suffix)),
    };
    let first = make("迁移");
    if !first.exists() {
        return first;
    }
    for i in 2..9999 {
        let p = make(&format!("迁移 {}", i));
        if !p.exists() {
            return p;
        }
    }
    make(&format!("迁移 {}", new_id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_folder_trash_restores_archived_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let v = Vault::open(temp.path().to_owned())?;
        let mut notes = vec![];
        for folder in ["project", "project/sub"] {
            let n = v.create_note(CreateNoteInput {
                title: Some("same".into()),
                folder: Some(folder.into()),
                ..Default::default()
            })?;
            v.set_archived_at(&n.id, None, Some(123))?;
            notes.push(n);
        }
        let target = v.safe_join("project")?;
        let result = v.trash_plain_folder(&target, |_| {
            assert!(notes.iter().all(|n| !Path::new(&n.file_path).exists()));
            Err(anyhow!("trash unavailable"))
        });
        assert_eq!(result.unwrap_err().to_string(), "trash unavailable");
        for n in notes {
            let restored = v.get_note(&n.id)?;
            assert_eq!(restored.rel_path, n.rel_path);
            assert_eq!(restored.archived_at, Some(123));
        }
        Ok(())
    }

    #[test]
    fn archive_refuses_to_make_plain_note_unreadable() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let v = Vault::open(temp.path().to_owned())?;
        let n = v.create_note(CreateNoteInput {
            body: Some("body".into()),
            ..Default::default()
        })?;
        let mut raw = fs::read(&n.file_path)?;
        raw.resize(MAX_NOTE_FILE_BYTES as usize, b'x');
        fs::write(&n.file_path, &raw)?;
        assert!(
            v.set_archived_at(&n.id, None, Some(123))
                .unwrap_err()
                .to_string()
                .contains("16 MB")
        );
        assert!(fs::read(&n.file_path)? == raw);
        Ok(())
    }

    #[test]
    fn archive_is_vault_scoped_preserves_content_and_survives_trash() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let v = Vault::open(temp.path().to_owned())?;
        let n = v.create_note(CreateNoteInput {
            title: Some("资料".into()),
            body: Some("- [ ] 未完成\n![图](assets/a.png)".into()),
            folder: Some("项目/资料".into()),
            pinned: Some(true),
            tags: Some(vec!["资料".into()]),
            ..Default::default()
        })?;
        let saved = v.set_archived_at(&n.id, None, Some(123))?;
        assert_eq!(saved.updated, n.updated);
        assert_eq!(saved.rel_path, n.rel_path);
        assert_eq!(v.get_note(&n.id)?.body, n.body);
        assert!(v.list_tags()?.iter().all(|t| t.name != "资料"));
        assert!(
            v.list_folders()?
                .iter()
                .filter(|f| f.path.starts_with("项目"))
                .all(|f| f.note_count == 0)
        );
        assert!(v.set_archived_at(&n.id, Some(124), None).is_err());
        v.update_note(
            &n.id,
            UpdateNoteInput {
                append: Some("补充".into()),
                ..Default::default()
            },
        )?;
        v.delete_note(&n.id)?;
        assert_eq!(v.restore_note(&n.id)?.archived_at, Some(123));
        v.set_archived_at(&n.id, Some(123), None)?;
        let active = v.get_note(&n.id)?;
        assert_eq!(active.archived_at, None);
        assert!(active.pinned && active.body.ends_with("补充") && active.tags == n.tags);
        v.encrypt_note(&n.id, "archive-pass")?;
        let protected = v.get_note(&n.id)?;
        v.set_archived_at(&n.id, None, Some(456))?;
        let archived = v.get_note(&n.id)?;
        assert_eq!(protected.body, archived.body);
        assert!(archived.encrypted);
        assert_eq!(
            v.decrypt_note_content(&n.id, "archive-pass", false)?.body,
            active.body
        );
        assert!(v.delete_note(&n.id).is_err());
        assert_eq!(v.empty_trash()?, 0);
        assert_eq!(v.get_note(&n.id)?.archived_at, Some(456));
        Ok(())
    }

    #[test]
    fn default_folder_is_seeded_and_protected() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let v = Vault::open(temp.path().into())?;
        assert_eq!(v.list_folders()?[0].path, DEFAULT_FOLDER);
        assert_eq!(v.create_note(Default::default())?.folder, DEFAULT_FOLDER);
        assert!(!temp.path().join(LEGACY_DEFAULT_FOLDER).exists());
        assert!(v.delete_folder(DEFAULT_FOLDER).is_err());
        Ok(())
    }

    #[test]
    fn old_vault_keeps_real_paths_and_does_not_merge_existing_roots() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let old = temp.path().join(LEGACY_DEFAULT_FOLDER);
        fs::create_dir_all(old.join("子目录"))?;
        fs::write(old.join("子目录/原文.md"), "旧内容")?;
        let v = Vault::open(temp.path().into())?;
        let note = v.create_note(Default::default())?;
        assert_eq!(note.folder, LEGACY_DEFAULT_FOLDER);
        assert!(v.delete_folder(LEGACY_DEFAULT_FOLDER).is_err());
        assert!(!temp.path().join(DEFAULT_FOLDER).exists());
        v.create_folder(DEFAULT_FOLDER)?;
        assert_eq!(v.create_note(Default::default())?.folder, DEFAULT_FOLDER);
        assert_eq!(v.get_note(&note.id)?.folder, LEGACY_DEFAULT_FOLDER);
        assert_eq!(fs::read_to_string(old.join("子目录/原文.md"))?, "旧内容");
        assert_eq!(v.list_folders()?[0].path, DEFAULT_FOLDER);
        Ok(())
    }

    #[test]
    fn encrypted_notes_require_removing_encryption_before_delete() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::open(temp.path().into())?;
        let note = vault.create_with_password(
            CreateNoteInput {
                folder: Some("项目/私密".into()),
                title: Some("保留".into()),
                body: Some("密文保护".into()),
                ..Default::default()
            },
            Some("note password"),
        )?;
        let id = &note.id;
        assert!(vault.delete_note(id).is_err());
        assert_eq!(
            vault.decrypt_note_content(id, "note password", false)?.body,
            "密文保护"
        );
        assert!(vault.delete_checked(id, true).is_err());
        assert!(vault.delete_folder("项目").is_err());
        assert!(vault.list_trash()?.is_empty());
        let plain = vault.create_note(CreateNoteInput::default())?;
        vault.delete_note(&plain.id)?;
        fs::rename(&note.file_path, temp.path().join(".trash/保留.md"))?;
        assert!(vault.purge_note(id).is_err());
        assert!(vault.empty_trash().is_err());
        assert_eq!(vault.list_trash()?.len(), 2);
        vault.restore_note(id)?;
        vault.remove_note_encryption(id, "note password")?;
        vault.delete_checked(id, true)?;
        assert_eq!(vault.empty_trash()?, 2);
        Ok(())
    }

    #[test]
    fn renaming_case_never_overwrites_an_independent_note() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let v = Vault::open(temp.path().to_owned())?;
        let note = v.create_note(CreateNoteInput {
            title: Some("Test".into()),
            folder: Some("Case".into()),
            body: Some("one".into()),
            ..Default::default()
        })?;
        let lower = temp.path().join("Case/test.md");
        let distinct = !lower.exists();
        if distinct {
            fs::write(&lower, "two")?;
        }
        let changed = v.update_note(
            &note.id,
            UpdateNoteInput {
                title: Some("test".into()),
                ..Default::default()
            },
        )?;
        assert_eq!(v.get_note(&note.id)?.body, "one");
        if distinct {
            assert_eq!(fs::read_to_string(lower)?, "two");
        } else {
            assert_eq!(changed.rel_path, "Case/test.md");
        }
        Ok(())
    }

    #[test]
    fn simultaneous_external_edits_are_not_self_writes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::open(temp.path().to_owned())?;
        let note = vault.create_note(CreateNoteInput {
            title: Some("监听测试".into()),
            body: Some("one".into()),
            ..Default::default()
        })?;
        let path = Path::new(&note.file_path);
        assert!(vault.matches_last_write(path));
        let raw = fs::read_to_string(path)?;
        fs::write(path, raw.replace("one", "two"))?;
        assert!(!vault.matches_last_write(path));
        Ok(())
    }

    #[test]
    fn folders_and_tags_preserve_external_copies_and_metadata() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let v = Vault::open(temp.path().to_owned())?;
        let body = "\n\n# 标题\n\n正文";
        let n = v.create_note(CreateNoteInput {
            title: Some("原件".into()),
            folder: Some("工程/甲".into()),
            tags: Some(vec!["Ä".into(), "分类".into()]),
            body: Some(body.into()),
            ..Default::default()
        })?;
        let original = fs::read_to_string(&n.file_path)?;
        let copy = temp.path().join("工程/甲/副本.md");
        let external = original.replacen("---\n", "---\ncustom: keep\n", 1);
        fs::write(&copy, format!("\u{feff}{}", external.replace('\n', "\r\n")))?;
        v.create_folder("工程/乙")?;
        v.create_folder("工程二")?;
        let folders = v.list_folders()?;
        for (folder, count) in [("工程", 2), ("工程/甲", 2), ("工程/乙", 0), ("工程二", 0)]
        {
            assert_eq!(
                folders
                    .iter()
                    .find(|f| f.path == folder)
                    .unwrap()
                    .note_count,
                count
            );
        }
        assert_eq!(v.rename_tag("#ä", "分类")?, 2);
        assert_eq!(v.delete_tag("分类")?, 2);
        let raw = fs::read_to_string(&copy)?;
        assert!(raw.contains("custom: keep"));
        let (fm, actual) = parse_markdown(&raw);
        assert_eq!(actual, body);
        assert!(fm.unwrap().tags.is_empty());
        assert!(v.delete_folder("默认文件夹/").is_err());
        assert!(v.rename_folder("../工程", "错位").is_err());
        assert!(v.delete_folder(&n.rel_path).is_err());
        assert!(Path::new(&n.file_path).is_file());
        Ok(())
    }

    fn temp_test_dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("mynote_vault_test_{}_{}", tag, new_id()));
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn attachments_are_reused_only_for_matching_bytes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::open(dir.path().into())?;
        let first = vault.save_asset("a.png", b"original")?;
        assert_eq!(vault.list_assets()?, vec![first.clone()]);
        assert_eq!(vault.preview_asset(&first)?, b"original");
        assert!(vault.preview_asset("assets/../example.md").is_err());
        assert!(vault.preview_asset("example.md").is_err());
        assert_eq!(first, vault.save_asset("b.PNG", b"original")?);
        fs::write(dir.path().join(&first), b"external")?;
        let second = vault.save_asset("c.png", b"original")?;
        assert_ne!(first, second);
        assert_eq!(vault.bytes(&first)?, b"external");
        assert_eq!(vault.bytes(&second)?, b"original");
        Ok(())
    }

    #[test]
    fn test_migrate_vault_complete_with_trash_assets_and_empty_dirs() {
        let src = temp_test_dir("src");
        let dst = temp_test_dir("dst");

        let vault = Vault::open(src.clone()).unwrap();
        vault.create_folder("工作/项目A").unwrap();
        vault.create_folder("空文件夹").unwrap();
        let n1 = vault
            .create_note(CreateNoteInput {
                title: Some("正常笔记".into()),
                body: Some("hello world".into()),
                folder: Some("工作/项目A".into()),
                ..Default::default()
            })
            .unwrap();
        let n2 = vault
            .create_note(CreateNoteInput {
                title: Some("回收站笔记".into()),
                body: Some("in trash".into()),
                folder: Some("收件箱".into()),
                ..Default::default()
            })
            .unwrap();
        vault.delete_note(&n2.id).unwrap();
        let asset_rel = vault.save_asset("pic.png", b"\x89PNGfake").unwrap();

        let report = migrate_vault(&src, &dst).unwrap();
        assert!(!report.same_path);
        assert!(!report.cleanup_incomplete);
        assert!(report.moved_files >= 4);
        assert!(!src.exists(), "empty old vault root should be cleaned up");

        let migrated = Vault::open(dst.clone()).unwrap();
        let loaded_n1 = migrated.get_note(&n1.id).unwrap();
        assert_eq!(loaded_n1.title, "正常笔记");
        assert_eq!(loaded_n1.body, "hello world");
        assert_eq!(loaded_n1.folder, "工作/项目A");
        assert!(dst.join("空文件夹").is_dir());
        assert_eq!(fs::read(dst.join(&asset_rel)).unwrap(), b"\x89PNGfake");
        let trash = migrated.list_trash().unwrap();
        assert_eq!(trash.len(), 1);
        assert_eq!(trash[0].id, n2.id);

        let _ = fs::remove_dir_all(&dst);
    }

    #[test]
    fn test_migrate_vault_rejects_nested_and_preserves_conflicts() {
        let src = temp_test_dir("conflict_src");
        let dst = temp_test_dir("conflict_dst");

        // Nested subdir or parent dir must be rejected
        assert!(migrate_vault(&src, &src.join("sub")).is_err());
        assert!(migrate_vault(&src.join("sub"), &src).is_ok()); // non-existent src is a safe no-op
        fs::create_dir_all(src.join("sub")).unwrap();
        assert!(migrate_vault(&src.join("sub"), &src).is_err());

        // Same path is a no-op
        let same = migrate_vault(&src, &src).unwrap();
        assert!(same.same_path);

        // Conflicting file in dst must be preserved, not overwritten
        fs::write(src.join("note.md"), "from-old").unwrap();
        fs::write(dst.join("note.md"), "already-in-new").unwrap();
        fs::write(src.join("same.md"), "identical").unwrap();
        fs::write(dst.join("same.md"), "identical").unwrap();

        let report = migrate_vault(&src, &dst).unwrap();
        assert_eq!(report.renamed_conflicts, 1);
        assert_eq!(
            fs::read_to_string(dst.join("note.md")).unwrap(),
            "already-in-new"
        );
        assert_eq!(
            fs::read_to_string(dst.join("note (迁移).md")).unwrap(),
            "from-old"
        );
        assert_eq!(
            fs::read_to_string(dst.join("same.md")).unwrap(),
            "identical"
        );

        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }

    #[test]
    fn test_scan_skips_cachedir_pycache_and_oversized_files() {
        let dir = temp_test_dir("scan_guards");
        fs::create_dir_all(dir.join("notes")).unwrap();
        fs::write(dir.join("notes/normal.md"), "# 正常笔记\nhello").unwrap();

        // Build/cache dir marked with CACHEDIR.TAG (e.g., Rust target/) should be skipped
        fs::create_dir_all(dir.join("target/debug")).unwrap();
        fs::write(
            dir.join("target/CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )
        .unwrap();
        fs::write(dir.join("target/debug/readme.md"), "# ignored").unwrap();

        // __pycache__ should be skipped
        fs::create_dir_all(dir.join("__pycache__")).unwrap();
        fs::write(dir.join("__pycache__/temp.md"), "# ignored").unwrap();

        // Oversized (> 16 MiB) markdown file should be skipped safely without stalling
        let big_file = fs::File::create(dir.join("notes/huge.md")).unwrap();
        big_file.set_len(MAX_NOTE_FILE_BYTES + 1024).unwrap();
        drop(big_file);

        let vault = Vault::open_existing_plain(dir.clone()).unwrap();
        let notes = vault.list_notes(&SearchFilter::default()).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].title, "normal");

        let folders = vault.list_folders().unwrap();
        assert!(folders.iter().any(|f| f.path == "notes"));
        assert!(!folders.iter().any(|f| f.path.starts_with("target")));
        assert!(!folders.iter().any(|f| f.path == "__pycache__"));

        let _ = fs::remove_dir_all(&dir);
    }
}
