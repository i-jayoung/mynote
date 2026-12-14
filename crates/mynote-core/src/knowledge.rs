use crate::{Note, NoteSummary, Vault};
use anyhow::{Result, ensure};
use chrono::{DateTime, Datelike, Local};
use serde::Serialize;
use std::collections::HashSet;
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

impl Document {
    pub fn parse(note: &Note) -> Self {
        Self::scan(note, |_, _| {})
    }

    pub fn retarget(note: &Note, old: &str, new: &str) -> Option<String> {
        if new.trim().is_empty() || new.contains(['[', ']', '|', '#', '\n', '\r']) {
            return None;
        }
        let mut spans = Vec::new();
        let old = old.to_lowercase();
        Self::scan(note, |name, span| {
            if name.to_lowercase() == old {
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

    fn scan(note: &Note, mut visit: impl FnMut(&str, Range<usize>)) -> Self {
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
            if matches!(line.get(..3), Some("- [" | "* [" | "+ ["))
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
                        visit(target, index..index + target.len());
                        result.links.insert(target.to_lowercase());
                    }
                    remaining = after;
                } else {
                    remaining = &remaining[1..];
                }
            }
        }
        result
    }

    pub fn references(&self, target: &NoteSummary, unique_title: bool) -> bool {
        let title = target.title.to_lowercase();
        let path = target.rel_path.trim_end_matches(".md").to_lowercase();
        (unique_title && self.links.contains(&title))
            || (path.contains('/') && self.links.contains(&path))
            || (!target.folder.is_empty()
                && self
                    .links
                    .contains(&format!("{}/{}", target.folder.to_lowercase(), title)))
    }
}

impl Vault {
    pub fn daily_note(
        &self,
        day: chrono::NaiveDate,
        append: Option<&str>,
    ) -> Result<(Note, bool, Option<usize>)> {
        use chrono::TimeZone;
        let _guard = self.write_guard()?;
        let title = day.to_string();
        let folder = day.format("每日笔记/%Y/%m").to_string();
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
        if let Some(note) = existing {
            if let Some(text) = append {
                let updated = self.apply_locked(
                    &note.id,
                    crate::UpdateNoteInput {
                        append: Some(text.into()),
                        ..Default::default()
                    },
                    Some(&note),
                    "每日追加",
                )?;
                return Ok((updated, true, None));
            }
            return Ok((note, false, None));
        }
        let now = Local::now();
        let date = Local
            .from_local_datetime(&day.and_time(now.time()))
            .earliest()
            .or_else(|| {
                Local
                    .from_local_datetime(&day.and_hms_opt(12, 0, 0).unwrap())
                    .earliest()
            })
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

pub fn template(raw: &str, title: &str, now: DateTime<Local>) -> (String, Option<usize>) {
    let date = now.date_naive();
    let weekday =
        ["一", "二", "三", "四", "五", "六", "日"][now.weekday().num_days_from_monday() as usize];
    let replacements = [
        ("date", date.to_string()),
        ("time", now.format("%H:%M").to_string()),
        ("datetime", now.format("%Y-%m-%d %H:%M").to_string()),
        ("weekday", format!("星期{weekday}")),
        ("yesterday", date.pred_opt().unwrap_or(date).to_string()),
        ("tomorrow", date.succ_opt().unwrap_or(date).to_string()),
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
    fn daily_is_idempotent_and_uses_selected_date_for_variables() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let vault = Vault::open(dir.path().into())?;
        vault.create_note(crate::CreateNoteInput {
            title: Some("每日笔记".into()),
            folder: Some("模板".into()),
            body: Some("{{date}} {{cursor}}{{tomorrow}}".into()),
            ..Default::default()
        })?;
        let date = chrono::NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
        let (day, _, cursor) = vault.daily_note(date, None)?;
        assert_eq!(cursor, Some(11));
        assert_eq!(day.body.trim(), "2024-02-29 2024-03-01");
        let (updated, _, _) = vault.daily_note(date, Some("新记录"))?;
        assert_eq!(day.id, updated.id);
        assert_eq!(updated.folder, "每日笔记/2024/02");
        assert!(updated.body.ends_with("新记录"));
        assert!(!vault.daily_note(date, None)?.1);
        Ok(())
    }

    #[test]
    fn template_does_not_interpret_title_as_code() {
        let (body, cursor) = template("{{title}} {{cursor}}{{unknown}}", "{{time}}", Local::now());
        assert_eq!(body, "{{time}} {{unknown}}");
        assert_eq!(cursor, Some(9));
    }
}
