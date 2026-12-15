use chrono::{DateTime, Utc};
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
        && let Ok(fm) = serde_yaml::from_str::<Frontmatter>(yaml)
    {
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
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn iso_to_ms(s: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|dt| dt.timestamp_millis())
        .or_else(|| {
            chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S")
                .ok()
                .map(|ndt| ndt.and_utc().timestamp_millis())
        })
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
        for k in ["tags", "encrypted", "ignore_tasks"] {
            old.remove(k);
        }
        old.extend(fresh);
        if let Ok(yaml) = serde_yaml::to_string(&old) {
            return format!("---\n{yaml}---\n{body}");
        }
    }
    new.into()
}
pub fn normalized(raw: &str, path: &str, force: bool) -> Result<(String, String), anyhow::Error> {
    let (fm, mut body) = parse_markdown(raw);
    let now = ms_to_iso(Utc::now().timestamp_millis());
    let mut fm = if let Some(f) = fm {
        if !force && !f.id.trim().is_empty() {
            return Ok((f.id, raw.to_owned()));
        }
        f
    } else {
        let mut fallback = Frontmatter {
            kind: None,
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
