//! A note owns references, not the shared bytes in its vault.
use markdown::mdast::Node;
use std::collections::{HashMap, HashSet};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Reference {
    pub path: String,
    pub name: String,
}

pub(in crate::ui) fn asset_path(url: &str) -> Option<String> {
    let clean = url.split(['?', '#']).next()?;
    let path = crate::backend::image_loader::percent_decode_str(clean);
    let path = path.strip_prefix("./").unwrap_or(&path);
    let rest = path.strip_prefix("assets/")?;
    if rest
        .split('/')
        .any(|p| p.starts_with('.') || p.chars().any(char::is_control))
        || mynote_core::secure_vault::path_ok(path).is_err()
    {
        return None;
    }
    Some(path.to_string())
}

fn name_for(path: &str, label: &str) -> String {
    let leaf = path.rsplit('/').next().unwrap_or(path);
    let (stem, ext) = leaf.rsplit_once('.').unwrap_or((leaf, ""));
    let hash = stem.len() == 64 && stem.bytes().all(|b| b.is_ascii_hexdigit());
    let mut name = label.trim().trim_matches('.').replace(
        |c: char| {
            c.is_control()
                || matches!(
                    c,
                    '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\u{202e}'
                )
        },
        "_",
    );
    if name.is_empty() || name == leaf || name == stem {
        if !hash {
            return leaf.into();
        }
        name = "附件".into();
    }
    // Preserve the stored extension when an alt text has no extension or differs.
    if !ext.is_empty()
        && !name
            .rsplit_once('.')
            .is_some_and(|(_, x)| x.eq_ignore_ascii_case(ext))
    {
        name.push('.');
        name.push_str(ext);
    }
    name
}

pub(super) fn parse(body: &str) -> Vec<Reference> {
    if !body.contains("assets/") {
        return vec![];
    }
    let Ok(root) = markdown::to_mdast(body, &markdown::ParseOptions::gfm()) else {
        return vec![];
    };
    let mut stack = vec![&root];
    let mut defs = HashMap::new();
    let mut links = vec![];
    while let Some(node) = stack.pop() {
        match node {
            Node::Definition(d) => {
                defs.entry(&d.identifier).or_insert(d.url.as_str());
            }
            Node::Link(_) | Node::Image(_) | Node::LinkReference(_) | Node::ImageReference(_) => {
                links.push(node)
            }
            _ => {}
        }
        if let Some(children) = node.children() {
            stack.extend(children.iter().rev());
        }
    }
    let mut seen = HashSet::new();
    links
        .into_iter()
        .filter_map(|node| {
            let url = match node {
                Node::Link(l) => l.url.as_str(),
                Node::Image(i) => i.url.as_str(),
                Node::LinkReference(r) => *defs.get(&r.identifier)?,
                Node::ImageReference(r) => *defs.get(&r.identifier)?,
                _ => return None,
            };
            let path = asset_path(url)?;
            if !seen.insert(path.clone()) {
                return None;
            }
            let label = match node {
                Node::Image(i) => i.alt.clone(),
                Node::ImageReference(i) => i.alt.clone(),
                _ => node.to_string(),
            };
            Some(Reference {
                name: name_for(&path, &label),
                path,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_referenced_assets_in_document_order() {
        let body = r#"[README.md](assets/2798.md) ![发票](./assets/a%20b.png "一月")
[再次引用](assets/2798.md#section) [报价单][pdf]
[外部](https://example.com/assets/a.pdf)
`[示例](assets/example.pdf)`

~~~
[代码](assets/code.md)
~~~

[pdf]: assets/quote.pdf
[unused]: assets/unused.pdf"#;
        let refs = parse(body);
        assert_eq!(
            refs.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["README.md", "发票.png", "报价单.pdf"]
        );
        assert_eq!(refs[1].path, "assets/a b.png");
        assert!(parse("无附件").is_empty());
    }

    #[test]
    fn global_search_keeps_distinct_paths_for_identical_labels() {
        let files = super::super::indexed_files(
            "[发票](assets/a.pdf) [发票](assets/b.pdf) [外部](https://example.org/assets/b.pdf)",
        );
        assert_eq!(
            files,
            vec![
                ("发票.pdf".into(), "assets/a.pdf".into()),
                ("发票.pdf".into(), "assets/b.pdf".into())
            ]
        );
    }

    #[test]
    fn only_safe_relative_paths_and_filenames() {
        for s in [
            "assets/../a",
            "assets/%2e%2e/a",
            "assets/a%5cb",
            "assets//a",
            "file:///assets/a",
            "assets/C:/x",
        ] {
            assert!(asset_path(s).is_none(), "{s}");
        }
        assert_eq!(name_for("assets/abc.txt", "../报告.pdf"), "_报告.pdf.txt");
        assert_eq!(
            name_for(&format!("assets/{}.jpg", "a".repeat(64)), ""),
            "附件.jpg"
        );
    }
}
