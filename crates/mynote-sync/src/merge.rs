//! Deterministic three-way Markdown merge (frontmatter fields + line-level diff3).
//!
//! Only merges cleanly when edits are non-overlapping or identical. Any true
//! overlapping conflict returns `None` so callers can safely preserve a conflict
//! copy with zero data loss.

use mynote_core::frontmatter::{
    Frontmatter, iso_to_ms, merge_fields, parse_markdown, serialize_markdown,
};
use mynote_core::is_encrypted_payload;
use std::collections::HashSet;

const MAX_DIFF_LINES: usize = 1500;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Edit<'a> {
    start: usize,
    end: usize,
    lines: Vec<&'a str>,
}

fn split_lines(s: &str) -> (Vec<&str>, bool) {
    if s.is_empty() {
        return (Vec::new(), false);
    }
    let trailing = s.ends_with('\n');
    let lines: Vec<&str> = s.lines().collect();
    (lines, trailing)
}

fn diff_edits<'a>(base: &[&'a str], target: &[&'a str]) -> Option<Vec<Edit<'a>>> {
    let mut prefix = 0;
    let min_len = base.len().min(target.len());
    while prefix < min_len && base[prefix] == target[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < (min_len - prefix)
        && base[base.len() - 1 - suffix] == target[target.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let b = &base[prefix..base.len() - suffix];
    let t = &target[prefix..target.len() - suffix];
    if b.is_empty() && t.is_empty() {
        return Some(Vec::new());
    }
    if b.len() > MAX_DIFF_LINES || t.len() > MAX_DIFF_LINES {
        return None;
    }

    let n = b.len();
    let m = t.len();
    // Standard LCS table on the trimmed diff window.
    let stride = m + 1;
    let mut dp = vec![0u32; (n + 1) * stride];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i * stride + j] = if b[i] == t[j] {
                dp[(i + 1) * stride + (j + 1)] + 1
            } else {
                dp[(i + 1) * stride + j].max(dp[i * stride + (j + 1)])
            };
        }
    }

    // Walk back through the LCS table to collect contiguous edit hunks.
    let mut edits: Vec<Edit<'a>> = Vec::new();
    let mut i = 0;
    let mut j = 0;
    while i < n || j < m {
        if i < n && j < m && b[i] == t[j] {
            i += 1;
            j += 1;
            continue;
        }
        let start_i = i;
        let start_j = j;
        while i < n || j < m {
            if i < n && j < m && b[i] == t[j] {
                break;
            }
            if i < n && (j == m || dp[(i + 1) * stride + j] >= dp[i * stride + (j + 1)]) {
                i += 1;
            } else {
                j += 1;
            }
        }
        edits.push(Edit {
            start: prefix + start_i,
            end: prefix + i,
            lines: t[start_j..j].to_vec(),
        });
    }
    Some(edits)
}

fn edits_overlap(a: &Edit<'_>, b: &Edit<'_>) -> bool {
    // Pure insertion at the exact same anchor collides with another edit touching that anchor.
    if a.start == a.end && b.start == b.end {
        return a.start == b.start;
    }
    if a.start == a.end {
        return a.start >= b.start && a.start <= b.end;
    }
    if b.start == b.end {
        return b.start >= a.start && b.start <= a.end;
    }
    a.start < b.end && b.start < a.end
}

/// Performs a clean line-level three-way merge.
/// Returns `None` if both sides made different overlapping edits.
pub fn three_way_merge_text(base: &str, local: &str, remote: &str) -> Option<String> {
    let base_n = base.replace("\r\n", "\n");
    let local_n = local.replace("\r\n", "\n");
    let remote_n = remote.replace("\r\n", "\n");

    if local_n == remote_n {
        return Some(local_n);
    }
    if local_n == base_n {
        return Some(remote_n);
    }
    if remote_n == base_n {
        return Some(local_n);
    }

    let (base_lines, base_nl) = split_lines(&base_n);
    let (local_lines, local_nl) = split_lines(&local_n);
    let (remote_lines, remote_nl) = split_lines(&remote_n);

    let local_edits = diff_edits(&base_lines, &local_lines)?;
    let remote_edits = diff_edits(&base_lines, &remote_lines)?;

    let mut out: Vec<&str> = Vec::with_capacity(local_lines.len().max(remote_lines.len()));
    let mut cursor = 0usize;
    let mut li = 0usize;
    let mut ri = 0usize;

    while li < local_edits.len() || ri < remote_edits.len() {
        match (local_edits.get(li), remote_edits.get(ri)) {
            (Some(le), Some(re)) => {
                if edits_overlap(le, re) {
                    if le == re {
                        out.extend_from_slice(&base_lines[cursor..le.start]);
                        out.extend_from_slice(&le.lines);
                        cursor = le.end;
                        li += 1;
                        ri += 1;
                    } else {
                        return None;
                    }
                } else if le.start < re.start || (le.start == re.start && le.end < re.end) {
                    out.extend_from_slice(&base_lines[cursor..le.start]);
                    out.extend_from_slice(&le.lines);
                    cursor = le.end;
                    li += 1;
                } else {
                    out.extend_from_slice(&base_lines[cursor..re.start]);
                    out.extend_from_slice(&re.lines);
                    cursor = re.end;
                    ri += 1;
                }
            }
            (Some(le), None) => {
                out.extend_from_slice(&base_lines[cursor..le.start]);
                out.extend_from_slice(&le.lines);
                cursor = le.end;
                li += 1;
            }
            (None, Some(re)) => {
                out.extend_from_slice(&base_lines[cursor..re.start]);
                out.extend_from_slice(&re.lines);
                cursor = re.end;
                ri += 1;
            }
            (None, None) => break,
        }
    }
    out.extend_from_slice(&base_lines[cursor..]);

    let trailing_nl = if local_nl == remote_nl {
        local_nl
    } else if local_nl == base_nl {
        remote_nl
    } else {
        local_nl
    };

    let mut result = out.join("\n");
    if trailing_nl && !result.is_empty() {
        result.push('\n');
    }
    Some(result)
}

fn merge_tags(base: &[String], local: &[String], remote: &[String]) -> Vec<String> {
    let base_set: HashSet<String> = base.iter().map(|t| t.to_ascii_lowercase()).collect();
    let local_set: HashSet<String> = local.iter().map(|t| t.to_ascii_lowercase()).collect();
    let remote_set: HashSet<String> = remote.iter().map(|t| t.to_ascii_lowercase()).collect();

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut push_unique = |tag: &str| {
        let key = tag.to_ascii_lowercase();
        if !key.is_empty() && seen.insert(key) {
            out.push(tag.to_string());
        }
    };

    // Keep tags that were in base and not deleted by either side.
    for t in base {
        let k = t.to_ascii_lowercase();
        if local_set.contains(&k) && remote_set.contains(&k) {
            push_unique(t);
        }
    }
    // Add tags newly added on local.
    for t in local {
        let k = t.to_ascii_lowercase();
        if !base_set.contains(&k) {
            push_unique(t);
        }
    }
    // Add tags newly added on remote.
    for t in remote {
        let k = t.to_ascii_lowercase();
        if !base_set.contains(&k) {
            push_unique(t);
        }
    }
    out
}

/// Three-way merges a Markdown note (YAML frontmatter + body).
/// Returns `None` if the note is per-note encrypted or has conflicting title/body edits.
pub fn three_way_merge_markdown(
    base_raw: &str,
    local_raw: &str,
    remote_raw: &str,
) -> Option<String> {
    let (Some(bf), base_body) = parse_markdown(base_raw) else {
        return None;
    };
    let (Some(lf), local_body) = parse_markdown(local_raw) else {
        return None;
    };
    let (Some(rf), remote_body) = parse_markdown(remote_raw) else {
        return None;
    };

    if bf.encrypted
        || lf.encrypted
        || rf.encrypted
        || is_encrypted_payload(&local_body)
        || is_encrypted_payload(&remote_body)
    {
        return None;
    }

    let title = if lf.title == rf.title {
        lf.title.clone()
    } else if lf.title == bf.title {
        rf.title.clone()
    } else if rf.title == bf.title {
        lf.title.clone()
    } else {
        return None;
    };

    let pinned = if lf.pinned == rf.pinned {
        lf.pinned
    } else if lf.pinned == bf.pinned {
        rf.pinned
    } else {
        lf.pinned
    };

    let tags = merge_tags(&bf.tags, &lf.tags, &rf.tags);
    let body = three_way_merge_text(&base_body, &local_body, &remote_body)?;

    let updated = match (iso_to_ms(&lf.updated), iso_to_ms(&rf.updated)) {
        (Some(lm), Some(rm)) => {
            if rm >= lm {
                rf.updated.clone()
            } else {
                lf.updated.clone()
            }
        }
        (_, Some(_)) => rf.updated.clone(),
        _ => lf.updated.clone(),
    };

    let merged_fm = Frontmatter {
        id: lf.id.clone(),
        title,
        created: bf.created.clone(),
        updated,
        pinned,
        source: if lf.source == bf.source {
            rf.source.clone()
        } else {
            lf.source.clone()
        },
        tags,
        encrypted: false,
    };

    let serialized = serialize_markdown(&merged_fm, &body);
    let step1 = merge_fields(remote_raw, &serialized);
    Some(merge_fields(local_raw, &step1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_non_overlapping_paragraphs_cleanly() {
        let base = "# Title\n\nFirst paragraph.\n\nMiddle stays.\n\nLast paragraph.\n";
        let local = "# Title\n\nFirst paragraph edited on Windows.\n\nMiddle stays.\n\nLast paragraph.\n";
        let remote = "# Title\n\nFirst paragraph.\n\nMiddle stays.\n\nLast paragraph edited on macOS.\n";
        let merged = three_way_merge_text(base, local, remote).expect("should merge cleanly");
        assert_eq!(
            merged,
            "# Title\n\nFirst paragraph edited on Windows.\n\nMiddle stays.\n\nLast paragraph edited on macOS.\n"
        );
    }

    #[test]
    fn merges_disjoint_task_checkboxes() {
        let base = "- [ ] A\n- [ ] B\n- [ ] C\n";
        let local = "- [x] A\n- [ ] B\n- [ ] C\n";
        let remote = "- [ ] A\n- [ ] B\n- [x] C\n";
        assert_eq!(
            three_way_merge_text(base, local, remote).as_deref(),
            Some("- [x] A\n- [ ] B\n- [x] C\n")
        );
    }

    #[test]
    fn detects_overlapping_line_conflict() {
        let base = "line 1\nline 2\nline 3\n";
        let local = "line 1\nwindows edit\nline 3\n";
        let remote = "line 1\nmac edit\nline 3\n";
        assert!(three_way_merge_text(base, local, remote).is_none());
    }

    #[test]
    fn merges_markdown_frontmatter_and_body_without_conflict() {
        let base = "---\nid: abc\ntitle: Plan\ncreated: 2026-01-01T00:00:00.000Z\nupdated: 2026-01-01T00:00:00.000Z\npinned: false\nsource: user\ntags:\n- work\n---\n\nLine 1\nLine 2\nLine 3\n";
        let local = "---\nid: abc\ntitle: Plan\ncreated: 2026-01-01T00:00:00.000Z\nupdated: 2026-01-02T00:00:00.000Z\npinned: true\nsource: user\ntags:\n- work\n- win\n---\n\nLine 1 local\nLine 2\nLine 3\n";
        let remote = "---\nid: abc\ntitle: Plan\ncreated: 2026-01-01T00:00:00.000Z\nupdated: 2026-01-03T00:00:00.000Z\npinned: false\nsource: user\ntags:\n- work\n- mac\n---\n\nLine 1\nLine 2\nLine 3 remote\n";
        let merged = three_way_merge_markdown(base, local, remote).expect("should merge");
        let (fm, body) = parse_markdown(&merged);
        let fm = fm.unwrap();
        assert!(fm.pinned);
        assert_eq!(fm.tags, vec!["work", "win", "mac"]);
        assert_eq!(body, "Line 1 local\nLine 2\nLine 3 remote\n");
    }
}
