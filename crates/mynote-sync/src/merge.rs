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
const MAX_CHAR_DIFF: usize = 4000;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Edit<'a> {
    start: usize,
    end: usize,
    lines: Vec<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CharEdit {
    start: usize,
    end: usize,
    chars: Vec<char>,
}

fn diff_char_edits(base: &[char], target: &[char]) -> Option<Vec<CharEdit>> {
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
    if b.len() > MAX_CHAR_DIFF || t.len() > MAX_CHAR_DIFF {
        return None;
    }

    let n = b.len();
    let m = t.len();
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

    let mut edits = Vec::new();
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
        edits.push(CharEdit {
            start: prefix + start_i,
            end: prefix + i,
            chars: t[start_j..j].to_vec(),
        });
    }
    Some(edits)
}

fn char_edits_overlap(a: &CharEdit, b: &CharEdit) -> bool {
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

/// Character-level three-way merge for a single line (also resolves lossless prefix extensions).
fn three_way_merge_line(base: &str, local: &str, remote: &str) -> Option<String> {
    if local == remote {
        return Some(local.to_string());
    }
    if local == base {
        return Some(remote.to_string());
    }
    if remote == base {
        return Some(local.to_string());
    }
    // Lossless prefix continuation (e.g. rapid sequential typing from the same base)
    if remote.starts_with(base) && local.starts_with(remote) {
        return Some(local.to_string());
    }
    if local.starts_with(base) && remote.starts_with(local) {
        return Some(remote.to_string());
    }

    let base_c: Vec<char> = base.chars().collect();
    let local_c: Vec<char> = local.chars().collect();
    let remote_c: Vec<char> = remote.chars().collect();
    let local_edits = diff_char_edits(&base_c, &local_c)?;
    let remote_edits = diff_char_edits(&base_c, &remote_c)?;

    let mut out: Vec<char> = Vec::with_capacity(local_c.len().max(remote_c.len()));
    let mut cursor = 0usize;
    let mut li = 0usize;
    let mut ri = 0usize;

    while li < local_edits.len() || ri < remote_edits.len() {
        match (local_edits.get(li), remote_edits.get(ri)) {
            (Some(le), Some(re)) => {
                if char_edits_overlap(le, re) {
                    if le == re {
                        out.extend_from_slice(&base_c[cursor..le.start]);
                        out.extend_from_slice(&le.chars);
                        cursor = le.end;
                        li += 1;
                        ri += 1;
                    } else {
                        return None;
                    }
                } else if le.start < re.start || (le.start == re.start && le.end < re.end) {
                    out.extend_from_slice(&base_c[cursor..le.start]);
                    out.extend_from_slice(&le.chars);
                    cursor = le.end;
                    li += 1;
                } else {
                    out.extend_from_slice(&base_c[cursor..re.start]);
                    out.extend_from_slice(&re.chars);
                    cursor = re.end;
                    ri += 1;
                }
            }
            (Some(le), None) => {
                out.extend_from_slice(&base_c[cursor..le.start]);
                out.extend_from_slice(&le.chars);
                cursor = le.end;
                li += 1;
            }
            (None, Some(re)) => {
                out.extend_from_slice(&base_c[cursor..re.start]);
                out.extend_from_slice(&re.chars);
                cursor = re.end;
                ri += 1;
            }
            (None, None) => break,
        }
    }
    out.extend_from_slice(&base_c[cursor..]);
    Some(out.into_iter().collect())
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
    // Lossless prefix continuation (e.g. one side is strictly ahead along the same typing stream)
    if remote_n.starts_with(&base_n) && local_n.starts_with(&remote_n) {
        return Some(local_n);
    }
    if local_n.starts_with(&base_n) && remote_n.starts_with(&local_n) {
        return Some(remote_n);
    }

    let (base_lines, base_nl) = split_lines(&base_n);
    let (local_lines, local_nl) = split_lines(&local_n);
    let (remote_lines, remote_nl) = split_lines(&remote_n);

    let local_edits = diff_edits(&base_lines, &local_lines)?;
    let remote_edits = diff_edits(&base_lines, &remote_lines)?;

    let mut out: Vec<String> = Vec::with_capacity(local_lines.len().max(remote_lines.len()));
    let mut cursor = 0usize;
    let mut li = 0usize;
    let mut ri = 0usize;

    while li < local_edits.len() || ri < remote_edits.len() {
        match (local_edits.get(li), remote_edits.get(ri)) {
            (Some(le), Some(re)) => {
                if edits_overlap(le, re) {
                    if le == re {
                        out.extend(
                            base_lines[cursor..le.start]
                                .iter()
                                .map(|s| (*s).to_string()),
                        );
                        out.extend(le.lines.iter().map(|s| (*s).to_string()));
                        cursor = le.end;
                        li += 1;
                        ri += 1;
                    } else if le.start == re.start
                        && le.end == re.end
                        && le.end - le.start == 1
                        && le.lines.len() == 1
                        && re.lines.len() == 1
                    {
                        // Single-line concurrent edit -> attempt character-level 3-way merge
                        let merged_line =
                            three_way_merge_line(base_lines[le.start], le.lines[0], re.lines[0])?;
                        out.extend(
                            base_lines[cursor..le.start]
                                .iter()
                                .map(|s| (*s).to_string()),
                        );
                        out.push(merged_line);
                        cursor = le.end;
                        li += 1;
                        ri += 1;
                    } else {
                        return None;
                    }
                } else if le.start < re.start || (le.start == re.start && le.end < re.end) {
                    out.extend(
                        base_lines[cursor..le.start]
                            .iter()
                            .map(|s| (*s).to_string()),
                    );
                    out.extend(le.lines.iter().map(|s| (*s).to_string()));
                    cursor = le.end;
                    li += 1;
                } else {
                    out.extend(
                        base_lines[cursor..re.start]
                            .iter()
                            .map(|s| (*s).to_string()),
                    );
                    out.extend(re.lines.iter().map(|s| (*s).to_string()));
                    cursor = re.end;
                    ri += 1;
                }
            }
            (Some(le), None) => {
                out.extend(
                    base_lines[cursor..le.start]
                        .iter()
                        .map(|s| (*s).to_string()),
                );
                out.extend(le.lines.iter().map(|s| (*s).to_string()));
                cursor = le.end;
                li += 1;
            }
            (None, Some(re)) => {
                out.extend(
                    base_lines[cursor..re.start]
                        .iter()
                        .map(|s| (*s).to_string()),
                );
                out.extend(re.lines.iter().map(|s| (*s).to_string()));
                cursor = re.end;
                ri += 1;
            }
            (None, None) => break,
        }
    }
    out.extend(base_lines[cursor..].iter().map(|s| (*s).to_string()));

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

/// Returns `true` if two Markdown notes have the exact same semantic content
/// (title, tags, pinned, encrypted, and normalized body), ignoring `updated:` timestamp diffs.
pub fn markdown_semantically_equal(a_raw: &str, b_raw: &str) -> bool {
    let (Some(af), a_body) = parse_markdown(a_raw) else {
        return a_raw.replace("\r\n", "\n") == b_raw.replace("\r\n", "\n");
    };
    let (Some(bf), b_body) = parse_markdown(b_raw) else {
        return false;
    };
    if af.title != bf.title
        || af.pinned != bf.pinned
        || af.encrypted != bf.encrypted
        || af.archived_at != bf.archived_at
        || af.ignore_tasks != bf.ignore_tasks
        || af.kind != bf.kind
    {
        return false;
    }
    let a_tags: HashSet<String> = af.tags.iter().map(|t| t.to_ascii_lowercase()).collect();
    let b_tags: HashSet<String> = bf.tags.iter().map(|t| t.to_ascii_lowercase()).collect();
    if a_tags != b_tags {
        return false;
    }
    a_body.replace("\r\n", "\n") == b_body.replace("\r\n", "\n")
}

/// Lossless fallback merge when no common `base` snapshot exists yet (e.g. upgraded sync DB).
/// Only succeeds when notes are semantically identical or one is a strict continuation of the other.
pub fn merge_markdown_without_base(local_raw: &str, remote_raw: &str) -> Option<String> {
    if mynote_core::todos::marked(local_raw) || mynote_core::todos::marked(remote_raw) {
        return mynote_core::todos::merge(None, local_raw, remote_raw);
    }
    let (Some(lf), local_body) = parse_markdown(local_raw) else {
        return None;
    };
    let (Some(rf), remote_body) = parse_markdown(remote_raw) else {
        return None;
    };

    let local_n = local_body.replace("\r\n", "\n");
    let remote_n = remote_body.replace("\r\n", "\n");

    if markdown_semantically_equal(local_raw, remote_raw) {
        let pick_remote = match (iso_to_ms(&lf.updated), iso_to_ms(&rf.updated)) {
            (Some(lm), Some(rm)) => rm >= lm,
            _ => true,
        };
        return Some(if pick_remote {
            remote_raw.to_string()
        } else {
            local_raw.to_string()
        });
    }

    if lf.encrypted
        || rf.encrypted
        || is_encrypted_payload(&local_body)
        || is_encrypted_payload(&remote_body)
    {
        return None;
    }

    let title = if lf.title == rf.title {
        lf.title.clone()
    } else if lf.title.trim().is_empty() {
        rf.title.clone()
    } else if rf.title.trim().is_empty() {
        lf.title.clone()
    } else {
        return None;
    };

    let body = if local_n.starts_with(&remote_n) {
        local_n
    } else if remote_n.starts_with(&local_n) {
        remote_n
    } else {
        return None;
    };

    let tags = merge_tags(&[], &lf.tags, &rf.tags);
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
        kind: lf.kind.clone(),
        archived_at: lf.archived_at.max(rf.archived_at),
        ignore_tasks: lf.ignore_tasks || rf.ignore_tasks,
        id: lf.id.clone(),
        title,
        created: if lf.created.is_empty() {
            rf.created.clone()
        } else {
            lf.created.clone()
        },
        updated,
        pinned: lf.pinned || rf.pinned,
        source: lf.source.clone(),
        tags,
        encrypted: false,
    };
    let merged = serialize_markdown(&merged_fm, &body);
    Some(merge_fields(remote_raw, &merged))
}

/// Three-way merges a Markdown note (YAML frontmatter + body).
/// Returns `None` if the note is per-note encrypted or has conflicting title/body edits.
pub fn three_way_merge_markdown(
    base_raw: &str,
    local_raw: &str,
    remote_raw: &str,
) -> Option<String> {
    if [base_raw, local_raw, remote_raw]
        .into_iter()
        .any(mynote_core::todos::marked)
    {
        return mynote_core::todos::merge(Some(base_raw), local_raw, remote_raw);
    }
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
        kind: lf.kind.clone(),
        archived_at: if lf.archived_at == bf.archived_at {
            rf.archived_at
        } else if rf.archived_at == bf.archived_at {
            lf.archived_at
        } else {
            lf.archived_at.max(rf.archived_at)
        },
        ignore_tasks: if lf.ignore_tasks == bf.ignore_tasks {
            rf.ignore_tasks
        } else {
            lf.ignore_tasks
        },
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
        let local =
            "# Title\n\nFirst paragraph edited on Windows.\n\nMiddle stays.\n\nLast paragraph.\n";
        let remote =
            "# Title\n\nFirst paragraph.\n\nMiddle stays.\n\nLast paragraph edited on macOS.\n";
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

    #[test]
    fn merges_single_line_prefix_continuation_without_conflict() {
        let base = "三大时代阿克索德就啊啥的";
        let remote = "三大时代阿克索德就啊啥的asked";
        let local = "三大时代阿克索德就啊啥的asked askedasda";
        assert_eq!(
            three_way_merge_text(base, local, remote).as_deref(),
            Some("三大时代阿克索德就啊啥的asked askedasda")
        );
        assert_eq!(
            three_way_merge_text(base, remote, local).as_deref(),
            Some("三大时代阿克索德就啊啥的asked askedasda")
        );
    }

    #[test]
    fn merges_same_line_disjoint_char_edits_without_conflict() {
        let base = "hello world";
        let local = "HELLO world";
        let remote = "hello world!";
        assert_eq!(
            three_way_merge_text(base, local, remote).as_deref(),
            Some("HELLO world!")
        );
    }

    #[test]
    fn preserves_true_overlapping_char_conflict() {
        let base = "price: 10";
        let local = "price: 20";
        let remote = "price: 30";
        assert!(three_way_merge_text(base, local, remote).is_none());
    }

    #[test]
    fn merges_semantically_identical_notes_without_base() {
        let local = "---\nid: abc\ntitle: ''\ncreated: 2026-01-01T00:00:00.000Z\nupdated: 2026-01-02T00:00:00.000Z\npinned: false\nsource: user\ntags: []\n---\n\n三大时代阿克索德就啊啥的\n";
        let remote = "---\nid: abc\ntitle: ''\ncreated: 2026-01-01T00:00:00.000Z\nupdated: 2026-01-02T00:00:01.000Z\npinned: false\nsource: user\ntags: []\n---\n\n三大时代阿克索德就啊啥的\n";
        assert!(markdown_semantically_equal(local, remote));
        let merged =
            merge_markdown_without_base(local, remote).expect("identical content should merge");
        assert_eq!(merged, remote);
    }

    #[test]
    fn merges_continuation_without_base() {
        let remote = "---\nid: abc\ntitle: ''\ncreated: 2026-01-01T00:00:00.000Z\nupdated: 2026-01-02T00:00:00.000Z\npinned: false\nsource: user\ntags: []\n---\n\n三大时代阿克索德就啊啥的asked";
        let local = "---\nid: abc\ntitle: ''\ncreated: 2026-01-01T00:00:00.000Z\nupdated: 2026-01-02T00:00:02.000Z\npinned: false\nsource: user\ntags: []\n---\n\n三大时代阿克索德就啊啥的asked askedasda";
        let merged = merge_markdown_without_base(local, remote).expect("continuation should merge");
        let (_, body) = parse_markdown(&merged);
        assert_eq!(body, "三大时代阿克索德就啊啥的asked askedasda");
    }
}

#[cfg(test)]
mod desktop_todos {
    use super::*;
    #[test]
    fn no_base_merge_keeps_task_visibility_even_with_an_older_timestamp() {
        let visible = "---\nid: abc\ntitle: Plan\ncreated: 2026-01-01T00:00:00Z\nupdated: 2026-01-03T00:00:00Z\n---\n\n- [ ] task";
        let hidden = visible.replace(
            "updated: 2026-01-03",
            "ignore_tasks: true\nupdated: 2026-01-02",
        );
        for (a, b) in [(visible, hidden.as_str()), (hidden.as_str(), visible)] {
            let merged = merge_markdown_without_base(a, b).unwrap();
            assert!(parse_markdown(&merged).0.unwrap().ignore_tasks);
        }
    }
    use mynote_core::todos::{TodoItem, TodoStore};
    fn doc(items: Vec<TodoItem>) -> String {
        TodoStore { version: 2, items }.encode().unwrap()
    }
    #[test]
    fn concurrent_creations_edits_deletes_and_conflicts() {
        let a = TodoItem::new("left".into(), "2026-12-20".into());
        let b = TodoItem::new("right".into(), "2026-12-20".into());
        let base = doc(vec![a.clone()]);
        let right = doc(vec![b.clone()]);
        let union = merge_markdown_without_base(&base, &right).unwrap();
        assert_eq!(TodoStore::decode(&union).unwrap().items.len(), 2);
        let mut one = a.clone();
        one.text = "edited".into();
        let mut two = a.clone();
        two.done = true;
        two.completed_at = Some(100);
        let edited = doc(vec![one.clone()]);
        let done = doc(vec![two.clone()]);
        let merged = three_way_merge_markdown(&base, &edited, &done).unwrap();
        let result = TodoStore::decode(&merged).unwrap().items.remove(0);
        assert!(result.done);
        assert_eq!(result.text, "edited");
        two.text = "other".into();
        assert!(three_way_merge_markdown(&base, &edited, &doc(vec![two])).is_none());
        assert!(three_way_merge_markdown(&base, &edited, &doc(vec![])).is_none());
        let mut b2 = b.clone();
        b2.done = true;
        let merged =
            three_way_merge_markdown(&union, &doc(vec![one, b]), &doc(vec![a, b2])).unwrap();
        let items = TodoStore::decode(&merged).unwrap().items;
        assert!(items.iter().any(|v| v.done));
        assert!(items.iter().any(|v| v.text == "edited"))
    }
}
