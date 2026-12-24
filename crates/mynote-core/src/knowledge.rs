use crate::{Note, NoteSummary, Vault};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct TaskLine {
    pub line: usize,
    pub checked: bool,
    pub text: String,
    pub offset: usize,
}

#[derive(Default)]
pub struct Document {
    pub tasks: Vec<TaskLine>,
    pub links: HashSet<String>,
}

#[derive(Debug, PartialEq)]
pub struct WikiLink {
    pub range: Range<usize>,
    pub row: usize,
    pub key: String,
}

impl Document {
    pub fn parse(note: &Note) -> Self {
        Self::scan(note, |_, _, _, _| {})
    }

    pub fn wiki_links(note: &Note) -> Vec<WikiLink> {
        let mut links = Vec::new();
        if !note.encrypted && note.body.contains("[[") {
            Self::scan(note, |key, _, range, row| {
                links.push(WikiLink {
                    range,
                    row,
                    key: key.to_owned(),
                });
            });
        }
        links
    }

    pub fn retarget(note: &Note, old: &str, new: &str) -> Option<String> {
        if new.trim().is_empty() || new.contains(['[', ']', '|', '#', '\n', '\r']) {
            return None;
        }
        let mut spans = Vec::new();
        let old = link_key(old);
        Self::scan(note, |key, span, _, _| {
            if key == old {
                spans.push(span);
            }
        });
        if spans.is_empty() {
            return None;
        }
        let mut body = note.body.clone();
        for span in spans.into_iter().rev() {
            body.replace_range(span, new);
        }
        Some(body)
    }

    fn scan(note: &Note, mut visit: impl FnMut(&str, Range<usize>, Range<usize>, usize)) -> Self {
        let mut result = Self::default();
        if note.encrypted {
            return result;
        }
        let mut fence: Option<(char, usize)> = None;
        let mut offset = 0;
        for (line_number, raw) in note.body.split_inclusive('\n').enumerate() {
            let line = raw.trim();
            let start = offset + raw.len() - raw.trim_start().len();
            offset += raw.len();
            if let Some((marker, count)) = fence {
                if line.chars().count() >= count && line.chars().all(|letter| letter == marker) {
                    fence = None;
                }
                continue;
            }
            if let Some(marker @ ('`' | '~')) = line.chars().next() {
                let count = line.chars().take_while(|letter| *letter == marker).count();
                if count >= 3 {
                    fence = Some((marker, count));
                    continue;
                }
            }
            if !note.ignore_tasks
                && matches!(line.get(..3), Some("- [" | "* [" | "+ ["))
                && matches!(line.get(3..5), Some(" ]" | "x]" | "X]"))
                && line[5..].chars().next().is_none_or(char::is_whitespace)
            {
                result.tasks.push(TaskLine {
                    line: line_number + 1,
                    checked: line.as_bytes()[3] != b' ',
                    text: line[5..].trim().to_owned(),
                    offset: start + 3,
                });
            }
            let mut remaining = line;
            while let Some(index) = remaining.find(['`', '[', '\\']) {
                remaining = &remaining[index..];
                if let Some(rest) = remaining.strip_prefix('\\') {
                    remaining = rest
                        .chars()
                        .next()
                        .map_or("", |letter| &rest[letter.len_utf8()..]);
                } else if remaining.starts_with('`') {
                    let marker =
                        &remaining[..remaining.len() - remaining.trim_start_matches('`').len()];
                    remaining = remaining[marker.len()..]
                        .split_once(marker)
                        .map_or("", |(_, rest)| rest);
                } else if let Some(rest) = remaining.strip_prefix("[[") {
                    let Some((raw, after)) = rest.split_once("]]") else {
                        break;
                    };
                    let target = raw.split(['|', '#']).next().unwrap_or_default().trim();
                    if !target.is_empty() {
                        let index = target.as_ptr() as usize - note.body.as_ptr() as usize;
                        let open = remaining.as_ptr() as usize - note.body.as_ptr() as usize;
                        let key = link_key(target);
                        visit(
                            &key,
                            index..index + target.len(),
                            open..open + raw.len() + 4,
                            line_number,
                        );
                        result.links.insert(key);
                    }
                    remaining = after;
                } else {
                    remaining = &remaining[1..];
                }
            }
        }
        result
    }
}

// Resolve paths and titles identically in desktop links and scoped MCP backlinks.
// A conflicting title must be disambiguated by a path, never by list order.
fn link_key(value: &str) -> String {
    let mut key = value.trim().replace('\\', "/").to_lowercase();
    if key.ends_with(".md") {
        key.truncate(key.len() - 3);
    }
    key
}

#[derive(Default)]
pub struct LinkMap<'a> {
    aliases: HashMap<String, Option<&'a str>>,
    files: HashMap<String, Option<&'a str>>,
}

impl<'a> LinkMap<'a> {
    pub fn new(notes: impl IntoIterator<Item = &'a NoteSummary>) -> Self {
        fn add<'a>(map: &mut HashMap<String, Option<&'a str>>, key: String, id: &'a str) {
            if key.is_empty() {
                return;
            }
            map.entry(key)
                .and_modify(|prior| {
                    if *prior != Some(id) {
                        *prior = None
                    }
                })
                .or_insert(Some(id));
        }
        let mut result = Self::default();
        for note in notes {
            let path = link_key(&note.rel_path);
            add(&mut result.files, path.clone(), &note.id);
            add(&mut result.aliases, link_key(&note.title), &note.id);
            if !note.folder.is_empty() {
                add(
                    &mut result.aliases,
                    link_key(&format!("{}/{}", note.folder, note.title)),
                    &note.id,
                );
            }
            if !path.contains('/') {
                add(&mut result.aliases, path, &note.id);
            }
        }
        result
    }

    pub fn resolve(&self, key: &str) -> Option<&'a str> {
        let explicit = key.starts_with("./") || key.starts_with('/');
        let path = key
            .strip_prefix("./")
            .unwrap_or(key)
            .trim_start_matches('/');
        if explicit || path.contains('/') {
            if let Some(id) = self.files.get(path) {
                return *id;
            }
            if explicit {
                return None;
            }
        }
        self.aliases.get(path).copied().flatten()
    }

    pub fn ambiguous(&self, key: &str) -> bool {
        self.resolve(key).is_none() && self.aliases.get(key).is_some_and(Option::is_none)
    }

    pub fn references(&self, doc: &Document, id: &str) -> bool {
        doc.links.iter().any(|key| self.resolve(key) == Some(id))
    }
}

impl Vault {
    pub fn daily_note(
        &self,
        day: jiff::civil::Date,
        append: Option<&str>,
    ) -> Result<(Note, bool, Option<usize>)> {
        self.daily_note_with_tags(day, append, &[])
    }

    pub fn daily_note_with_tags(
        &self,
        day: jiff::civil::Date,
        append: Option<&str>,
        tags: &[String],
    ) -> Result<(Note, bool, Option<usize>)> {
        self.daily_note_with_assets(day, append, tags, &[])
    }

    pub fn daily_note_with_assets(
        &self,
        day: jiff::civil::Date,
        append: Option<&str>,
        tags: &[String],
        files: &[(&str, &[u8], bool)],
    ) -> Result<(Note, bool, Option<usize>)> {
        self.daily_note_recording_previous(day, append, tags, files, &mut None)
    }

    pub fn daily_note_recording_previous(
        &self,
        day: jiff::civil::Date,
        append: Option<&str>,
        tags: &[String],
        files: &[(&str, &[u8], bool)],
        previous: &mut Option<Note>,
    ) -> Result<(Note, bool, Option<usize>)> {
        *previous = None;
        let _guard = self.write_guard()?;
        let title = day.to_string();
        let folder = day.strftime("每日笔记/%Y/%m").to_string();
        let mut custom = None;
        let mut existing = None;
        self.list_with_visitor(&Default::default(), |note| {
            if note.folder == folder && note.title == title && existing.is_none() {
                existing = Some(note.clone());
            }
            if note.folder == "模板"
                && note.title == "每日笔记"
                && !note.encrypted
                && custom.is_none()
            {
                custom = Some(note.body.clone());
            }
        })?;
        // Validate under the same write lock as the attachment and daily note writes.
        ensure!(files.is_empty() || append.is_some(), "附件缺少追加内容");
        let append = if let Some(text) = append {
            ensure!(
                !existing.as_ref().is_some_and(|n| n.encrypted),
                "今日笔记已加密"
            );
            Some(self.append_asset_links_locked(text, files)?)
        } else {
            None
        };
        let append = append.as_deref();
        if let Some(note) = existing {
            if let Some(text) = append {
                let updated = self.apply_locked(
                    &note.id,
                    crate::UpdateNoteInput {
                        append: Some(text.into()),
                        tags: (!tags.is_empty())
                            .then(|| note.tags.iter().chain(tags).cloned().collect()),
                        ..Default::default()
                    },
                    Some(&note),
                    "每日追加",
                )?;
                *previous = Some(note);
                return Ok((updated, true, None));
            }
            return Ok((note, false, None));
        }
        let zone = jiff::tz::TimeZone::system();
        let now = zone.to_datetime(jiff::Timestamp::now());
        let date = [day.to_datetime(now.time()), day.at(12, 0, 0, 0)]
            .into_iter()
            .find(|&dt| crate::clock::resolve_local(&zone, dt).is_some())
            .ok_or_else(|| anyhow::anyhow!("本地日期无效"))?;
        let (mut body,cursor)=template(custom.as_deref().unwrap_or("# {{date}} {{weekday}}\n\n## 今日计划\n\n- [ ] {{cursor}}\n\n## 随手记录\n\n## 工作进展\n\n## 今日总结\n\n## 明日计划\n"),&title,date);
        if let Some(text) = append {
            body.push_str("\n\n");
            body.push_str(text);
        }
        let note = self.create_locked(
            crate::CreateNoteInput {
                title: Some(title),
                body: Some(body),
                folder: Some(folder),
                tags: Some(tags.to_vec()),
                ..Default::default()
            },
            None,
        )?;
        Ok((note, true, cursor))
    }

    pub fn toggle_task(&self, id: &str, task: &TaskLine) -> Result<Note> {
        let note = self.get_note(id)?;
        ensure!(
            note.id == id && !note.encrypted && Document::parse(&note).tasks.contains(task),
            "任务位置或内容已变化，请刷新列表"
        );
        let mut body = note.body.clone();
        body.replace_range(
            task.offset..task.offset + 1,
            if task.checked { " " } else { "x" },
        );
        self.update_checked(
            id,
            crate::UpdateNoteInput {
                body: Some(body),
                ..Default::default()
            },
            Some(&note),
        )
    }
}

pub fn locate(text: &str, query: &str) -> Option<Range<usize>> {
    if query.is_empty() {
        return None;
    }
    let offset = text.to_lowercase().find(query)?;
    let mut start = None;
    let mut folded = 0;
    for (index, letter) in text.char_indices() {
        let width: usize = letter.to_lowercase().map(char::len_utf8).sum();
        if start.is_none() && folded + width > offset {
            start = Some(index);
        }
        folded += width;
        if folded >= offset + query.len() {
            return Some(start?..index + letter.len_utf8());
        }
    }
    None
}

pub fn snippet(body: &str, hit: Range<usize>) -> String {
    let left = body.floor_char_boundary(hit.start.saturating_sub(45));
    let right = body.floor_char_boundary((hit.end + 72).min(body.len()));
    body[left..right].replace(['\r', '\n'], " ")
}

pub fn template(raw: &str, title: &str, now: jiff::civil::DateTime) -> (String, Option<usize>) {
    let date = now.date();
    let weekday =
        ["一", "二", "三", "四", "五", "六", "日"][now.weekday().to_monday_zero_offset() as usize];
    let replacements = [
        ("date", date.to_string()),
        ("time", now.strftime("%H:%M").to_string()),
        ("datetime", now.strftime("%Y-%m-%d %H:%M").to_string()),
        ("weekday", format!("星期{weekday}")),
        ("yesterday", date.yesterday().unwrap_or(date).to_string()),
        ("tomorrow", date.tomorrow().unwrap_or(date).to_string()),
        ("title", title.to_owned()),
    ];
    let mut output = String::new();
    let mut cursor = None;
    let mut rest = raw;
    while let Some((prefix, tail)) = rest.split_once("{{") {
        let Some((key, after)) = tail.split_once("}}") else {
            break;
        };
        output.push_str(prefix);
        if key == "cursor" {
            cursor.get_or_insert(output.len());
        } else if let Some((_, value)) = replacements.iter().find(|(name, _)| *name == key) {
            output.push_str(value);
        } else {
            output.push_str("{{");
            output.push_str(key);
            output.push_str("}}");
        }
        rest = after;
    }
    output.push_str(rest);
    (output, cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wiki_hits_use_source_bytes_and_keep_repeated_links() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::open(temp.path().into())?;
        let mut note = vault.create_note(Default::default())?;
        note.body = "中文 `[[code]]` \\[[escaped]]\r\n  [[ 收件箱/ZeroTier.md#标题|别名 ]] 与 [[收件箱/zerotier]]\n```\n[[skip]]\n```\n[[未完成".into();
        let hits = Document::wiki_links(&note);
        assert_eq!(hits.len(), 2);
        assert!(
            hits.iter()
                .all(|hit| hit.row == 1 && hit.key == "收件箱/zerotier")
        );
        assert_eq!(
            &note.body[hits[0].range.clone()],
            "[[ 收件箱/ZeroTier.md#标题|别名 ]]"
        );
        assert_eq!(&note.body[hits[1].range.clone()], "[[收件箱/zerotier]]");
        note.encrypted = true;
        assert!(Document::wiki_links(&note).is_empty());
        Ok(())
    }

    #[test]
    fn checked_task_revalidates_original_line_and_ignores_code() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::open(temp.path().into())?;
        let note = vault.create_note(crate::CreateNoteInput {
            body: Some("中文 [[项目#进度|文字]] `[[代码]]` \\[[忽略]]\n  - [ ] 任务\n~~~\n- [ ] 忽略\n[[忽略]]\n~~~".into()),
            ..Default::default()
        })?;
        let mut renamed = note.clone();
        renamed.body = "  [[ 项目 #进度|文字]] [[项目]] `[[项目]]`\n~~~md\n[[项目]]\n~~~".into();
        assert_eq!(
            Document::retarget(&renamed, "项目", "研究/方案").unwrap(),
            "  [[ 研究/方案 #进度|文字]] [[研究/方案]] `[[项目]]`\n~~~md\n[[项目]]\n~~~"
        );
        assert!(Document::retarget(&renamed, "项目", "a]]").is_none());
        renamed.encrypted = true;
        assert!(Document::retarget(&renamed, "项目", "x").is_none());
        let doc = Document::parse(&note);
        assert_eq!(doc.links, HashSet::from(["项目".into()]));
        assert_eq!(doc.tasks.len(), 1);
        assert!(
            vault
                .toggle_task(&note.id, &doc.tasks[0])?
                .body
                .contains("- [x] 任务")
        );
        assert!(vault.toggle_task(&note.id, &doc.tasks[0]).is_err());
        Ok(())
    }

    #[test]
    fn links_preserve_ambiguity_and_resolve_paths_and_extensions() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let vault = Vault::open(temp.path().into())?;
        let make = |folder: &str| {
            vault.create_note(crate::CreateNoteInput {
                title: Some("Plan".into()),
                folder: Some(folder.into()),
                ..Default::default()
            })
        };
        let first = make("项目")?;
        let second = make("归档")?;
        let notes = vault.list_notes(&Default::default())?;
        let map = LinkMap::new(&notes);
        assert!(map.ambiguous("plan"));
        let mut source = first.clone();
        source.body = "[[项目\\PLAN.MD#标题|查看]] [[Plan]] `[[归档/Plan]]`".into();
        let doc = Document::parse(&source);
        assert!(map.references(&doc, &first.id));
        assert!(!map.references(&doc, &second.id));
        assert_eq!(
            Document::retarget(&source, "项目/plan", "新建/目标").unwrap(),
            "[[新建/目标#标题|查看]] [[Plan]] `[[归档/Plan]]`"
        );
        Ok(())
    }

    #[test]
    fn encrypted_daily_rejects_attachments_before_writing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::open(dir.path().into())?;
        let date = jiff::civil::Date::new(2026, 12, 24)?;
        let (day, _, _) =
            vault.daily_note_with_assets(date, Some("第一条"), &[], &[("a.pdf", b"abc", false)])?;
        assert!(day.body.contains("[a.pdf](assets/"));
        let before = vault.list_assets()?;
        vault.encrypt_note(&day.id, "test-password")?;
        assert!(
            vault
                .daily_note_with_assets(date, Some("第二条"), &[], &[("b.txt", b"secret", false)])
                .is_err()
        );
        assert_eq!(vault.list_assets()?, before);
        Ok(())
    }

    #[test]
    fn daily_is_idempotent_and_uses_selected_date_for_variables() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::open(dir.path().into())?;
        vault.create_note(crate::CreateNoteInput {
            title: Some("每日笔记".into()),
            folder: Some("模板".into()),
            body: Some("{{date}} {{cursor}}{{tomorrow}}".into()),
            ..Default::default()
        })?;
        let date = jiff::civil::Date::new(2024, 2, 29).unwrap();
        let (day, _, cursor) = vault.daily_note(date, None)?;
        assert_eq!(cursor, Some(11));
        assert_eq!(day.body.trim(), "2024-02-29 2024-03-01");
        let (updated, _, _) = vault.daily_note(date, Some("新记录"))?;
        assert_eq!(day.id, updated.id);
        assert_eq!(updated.folder, "每日笔记/2024/02");
        assert!(updated.body.ends_with("新记录"));
        let (tagged, _, _) = vault.daily_note_with_tags(date, Some("订单"), &["客户".into()])?;
        let (more, _, _) = vault.daily_note_with_tags(date, Some("交付"), &["进度".into()])?;
        assert_eq!(tagged.id, more.id);
        assert!(more.tags.iter().any(|s| s == "客户"));
        assert!(more.tags.iter().any(|s| s == "进度"));
        assert!(more.body.contains("订单") && more.body.ends_with("交付"));
        assert!(!vault.daily_note(date, None)?.1);
        Ok(())
    }

    #[test]
    fn template_does_not_interpret_title_as_code() {
        let (body, cursor) = template(
            "{{title}} {{cursor}}{{unknown}}",
            "{{time}}",
            crate::clock::local_now(),
        );
        assert_eq!(body, "{{time}} {{unknown}}");
        assert_eq!(cursor, Some(9));
    }
}
