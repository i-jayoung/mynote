use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Frontmatter {
    pub id: String,
    pub title: String,
    pub created: String,
    pub updated: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default = "default_source")]
    pub source: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub encrypted: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub ignore_tasks: bool,
    #[serde(
        default,
        rename = "mynote_archived_at",
        skip_serializing_if = "Option::is_none"
    )]
    pub archived_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn default_source() -> String {
    "user".to_string()
}

fn normalize_lines(raw: &str) -> std::borrow::Cow<'_, str> {
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    if raw.contains("\r\n") {
        raw.replace("\r\n", "\n").into()
    } else {
        raw.into()
    }
}

fn parts(raw: &str) -> Option<(&str, &str)> {
    let rest = raw.strip_prefix("---\n")?;
    rest.split_once("\n---\n")
        .or_else(|| rest.strip_suffix("\n---").map(|yaml| (yaml, "")))
}

pub(crate) fn cached_body(raw: &str) -> Option<String> {
    let normalized = normalize_lines(raw);
    let (_, body) = parts(&normalized)?;
    Some(body.strip_prefix('\n').unwrap_or(body).to_owned())
}
pub fn parse_markdown(raw: &str) -> (Option<Frontmatter>, String) {
    let normalized = normalize_lines(raw);
    if let Some((yaml, body)) = parts(&normalized)
        && let Ok(mut fm) = serde_yaml::from_str::<Frontmatter>(yaml)
    {
        // Preview builds used a bare integer key. Other YAML values with that
        // name belong to the user and must not invalidate the entire header.
        if fm.archived_at.is_none()
            && yaml.contains("archived_at")
            && let Ok(fields) = serde_yaml::from_str::<serde_yaml::Mapping>(yaml)
        {
            fm.archived_at = fields.get("archived_at").and_then(|v| v.as_i64());
        }
        // serialize_markdown adds exactly one separator before a nonempty body.
        return (Some(fm), body.strip_prefix('\n').unwrap_or(body).to_owned());
    }
    (None, normalized.into_owned())
}

pub fn serialize_markdown(fm: &Frontmatter, body: &str) -> String {
    let yaml = serde_yaml::to_string(fm).unwrap_or_default();
    let yaml_clean = yaml.trim_start_matches("---\n").trim_end();
    if body.is_empty() {
        format!("---\n{}\n---\n", yaml_clean)
    } else {
        format!("---\n{}\n---\n\n{}", yaml_clean, body)
    }
}

pub fn ms_to_iso(ms: i64) -> String {
    let timestamp =
        jiff::Timestamp::from_millisecond(ms).unwrap_or_else(|_| jiff::Timestamp::now());
    format!("{timestamp:.3}")
}

pub fn iso_to_ms(s: &str) -> Option<i64> {
    s.parse::<jiff::Timestamp>()
        .ok()
        .or_else(|| {
            let naive = jiff::civil::DateTime::strptime("%Y-%m-%dT%H:%M:%S", s).ok()?;
            jiff::tz::TimeZone::UTC.to_timestamp(naive).ok()
        })
        .map(|ts| ts.as_millisecond())
}

pub fn merge_fields(original: &str, new: &str) -> String {
    let normalized = normalize_lines(original);
    if let Some((prev, _)) = parts(&normalized)
        && let Some((next, body)) = parts(new)
        && let (Ok(mut old), Ok(fresh)) = (
            serde_yaml::from_str::<serde_yaml::Mapping>(prev),
            serde_yaml::from_str::<serde_yaml::Mapping>(next),
        )
    {
        if old.get("archived_at").is_some_and(|v| v.as_i64().is_some()) {
            old.remove("archived_at");
        }
        for k in ["tags", "encrypted", "ignore_tasks", "mynote_archived_at"] {
            old.remove(k);
        }
        old.extend(fresh);
        if let Ok(yaml) = serde_yaml::to_string(&old) {
            // The YAML emitter may omit its trailing newline. Keep the closing
            // delimiter on its own line without stripping block scalar data.
            let newline = if yaml.ends_with('\n') { "" } else { "\n" };
            return format!("---\n{yaml}{newline}---\n{body}");
        }
    }
    new.into()
}

pub fn normalized(raw: &str, path: &str, force: bool) -> Result<(String, String), anyhow::Error> {
    let (fm, mut body) = parse_markdown(raw);
    let now = ms_to_iso(crate::clock::now_ms());
    let mut fm = if let Some(f) = fm {
        if !force && !f.id.trim().is_empty() {
            return Ok((f.id, raw.to_owned()));
        }
        f
    } else {
        let mut fallback = Frontmatter {
            kind: None,
            archived_at: None,
            ignore_tasks: false,
            id: String::new(),
            title: std::path::Path::new(path)
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            created: now.clone(),
            updated: now,
            source: "user".into(),
            pinned: false,
            tags: vec![],
            encrypted: crate::is_encrypted_payload(&body),
        };
        if let Some((yaml, rest)) = parts(&body)
            && let Ok(map) = serde_yaml::from_str::<serde_yaml::Mapping>(yaml)
        {
            if let Some(s) = map.get("title").and_then(|x| x.as_str()) {
                fallback.title = s.into();
            }
            if let Some(s) = map.get("id").and_then(|x| x.as_str()) {
                fallback.id = s.trim().into();
            }
            if let Some(s) = map.get("tags") {
                if let Ok(list) = serde_yaml::from_value::<Vec<String>>(s.clone()) {
                    fallback.tags = list;
                } else if let Some(single) = s.as_str() {
                    let trimmed = single.trim();
                    if !trimmed.is_empty() {
                        fallback.tags = vec![trimmed.to_string()];
                    }
                }
            }
            fallback.pinned = map.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false);
            fallback.encrypted |= map
                .get("encrypted")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            body = rest.strip_prefix('\n').unwrap_or(rest).to_owned();
        }
        fallback
    };
    if force || fm.id.trim().is_empty() {
        fm.id = crate::key_manager::id();
    }
    Ok((
        fm.id.clone(),
        merge_fields(raw, &serialize_markdown(&fm, &body)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_preserves_custom_dates_and_migrates_preview_timestamps() {
        let raw = HEADER.replace("extra:", "archived_at: '2025-03-01'\nextra:");
        let (fm, body) = parse_markdown(&raw);
        let mut fm = fm.unwrap();
        assert!(fm.encrypted && fm.id == "00123" && fm.archived_at.is_none());
        fm.archived_at = Some(1234);
        let saved = merge_fields(&raw, &serialize_markdown(&fm, &body));
        assert!(saved.contains("2025-03-01"));
        assert_eq!(parse_markdown(&saved).0.unwrap().archived_at, Some(1234));
        let preview = HEADER.replace("extra:", "archived_at: 1234\nextra:");
        assert_eq!(parse_markdown(&preview).0.unwrap().archived_at, Some(1234));
        fm.archived_at = None;
        let active = serialize_markdown(&fm, &body);
        assert!(merge_fields(&saved, &active).contains("2025-03-01"));
        assert!(!merge_fields(&preview, &active).contains("archived_at:"));
    }

    const HEADER: &str = "---\nid: 00123\ntitle: '旧笔记: #1'\ncreated: 2024-02-29T10:00:00.000Z\nupdated: 2024-02-29T18:00:00+08:00\npinned: true\ntags: ['001', 'true', 中文]\nencrypted: true\nignore_tasks: true\nextra:\n  nested: [a, b]\n---\n\n正文";

    #[test]
    fn existing_headers_keep_strings_flags_and_external_fields() {
        let original = format!("\u{feff}{}", HEADER.replace('\n', "\r\n"));
        let (fm, body) = parse_markdown(&original);
        let mut fm = fm.unwrap();
        assert!(fm.pinned && fm.encrypted && fm.ignore_tasks);
        assert_eq!(fm.id, "00123");
        assert_eq!(fm.tags, ["001", "true", "中文"]);
        assert_eq!(body, "正文");
        fm.encrypted = false;
        fm.ignore_tasks = false;
        fm.tags.clear();
        let merged = merge_fields(&original, &serialize_markdown(&fm, "\n下一行\n"));
        let (read, body) = parse_markdown(&merged);
        let read = read.unwrap_or_else(|| panic!("{merged:?}"));
        assert_eq!(read.id, fm.id);
        assert_eq!(read.title, fm.title);
        assert!(read.pinned && !read.encrypted && !read.ignore_tasks && read.tags.is_empty());
        assert_eq!(body, "\n下一行\n");
        let fields: serde_yaml::Value = serde_yaml::from_str(parts(&merged).unwrap().0).unwrap();
        assert_eq!(fields["extra"]["nested"][1].as_str(), Some("b"));
    }

    #[test]
    fn yaml_round_trip_preserves_string_like_scalars_and_multiline_text() {
        let mut fm = parse_markdown(HEADER).0.unwrap();
        for text in [
            "123",
            "001",
            "true",
            "null",
            "#",
            "a: b",
            " 中文 ",
            "摘要\n---\n内容",
            "2026-01-01",
            "😀\t文本",
            "",
            "第一行\n第二行\n",
        ] {
            fm.title = text.into();
            fm.tags = vec![text.into()];
            let written = serialize_markdown(&fm, "正文\n");
            for raw in [&written, &merge_fields(HEADER, &written)] {
                let (read, body) = parse_markdown(raw);
                let read = read.unwrap_or_else(|| panic!("{raw:?}"));
                assert_eq!(read.title, text, "{raw:?}");
                assert_eq!(read.tags, fm.tags, "{raw:?}");
                assert!(read.encrypted && read.ignore_tasks);
                assert_eq!(body, "正文\n");
            }
        }
    }

    #[test]
    fn iso_milliseconds_and_offsets_match_existing_notes() {
        for ms in [-1001, -1, 0, 1, 999, 1709200800123] {
            assert_eq!(iso_to_ms(&ms_to_iso(ms)), Some(ms));
        }
        assert_eq!(ms_to_iso(-1), "1969-12-31T23:59:59.999Z");
        assert_eq!(iso_to_ms("1970-01-01T00:00:00"), Some(0));
        assert_eq!(iso_to_ms("1970-01-01T08:00:00.001+08:00"), Some(1));
        assert_eq!(iso_to_ms("2025-02-29T00:00:00Z"), None);
    }
}
