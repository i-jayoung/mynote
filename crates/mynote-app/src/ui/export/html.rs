//! Standalone, inert HTML. User markup is never copied directly into the page.
use super::super::{
    assets, editor,
    markdown_ext::{self, escape, math_html},
    mermaid,
    rich_html::{self, Block, Part},
};
use super::document::Output;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{ImageFormat, ImageReader};
use markdown::mdast::{AlignKind, Node};
use std::collections::HashMap;

pub(super) fn render(
    title: &str,
    body: &str,
    dup: bool,
    load: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
) -> anyhow::Result<Output> {
    let title = escape(title);
    let mut page = Page {
        html: format!(
            r#"<!doctype html>
<html lang="zh-CN"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="referrer" content="no-referrer"><title>{title}</title>
<style>{}</style></head><body><main>"#,
            include_str!("note.css")
        ),
        load,
        ids: HashMap::new(),
        defs: HashMap::new(),
        missing: 0,
        bytes: 0,
        charts: 0,
    };
    if !dup {
        page.add(format!("<h1>{title}</h1>"));
    }
    page.markdown(body, 0)?;
    page.add("</main></body></html>");
    Ok(Output {
        bytes: page.html.into_bytes(),
        missing: page.missing,
    })
}

struct Page<'a> {
    html: String,
    load: &'a mut dyn FnMut(&str) -> Option<Vec<u8>>,
    ids: HashMap<String, usize>,
    defs: HashMap<String, String>,
    missing: usize,
    bytes: usize,
    charts: usize,
}
fn image_extension(data: &[u8]) -> Option<&'static str> {
    let reader = ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    let ext = match reader.format()? {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpeg",
        ImageFormat::Gif => "gif",
        ImageFormat::WebP => "webp",
        ImageFormat::Bmp => "bmp",
        _ => return None,
    };
    let (w, h) = reader.into_dimensions().ok()?;
    (w != 0 && h != 0 && u64::from(w) * u64::from(h) <= 32_000_000).then_some(ext)
}

const MAX_IMAGES: usize = 48 * 1024 * 1024;
impl Page<'_> {
    fn add(&mut self, s: impl AsRef<str>) {
        self.html.push_str(s.as_ref());
    }

    fn markdown(&mut self, body: &str, depth: usize) -> anyhow::Result<()> {
        let src = rich_html::prepare(body);
        let root = markdown::to_mdast(&src, &markdown_ext::options())
            .map_err(|_| anyhow::anyhow!("无法解析 Markdown"))?;
        let mut stack = vec![&root];
        while let Some(n) = stack.pop() {
            if let Node::Definition(d) = n {
                self.defs.insert(d.identifier.clone(), d.url.clone());
            }
            if let Some(kids) = n.children() {
                stack.extend(kids);
            }
        }
        self.node(&root, &src, depth)
    }

    fn embed(&mut self, bytes: &[u8], ext: &str, alt: &str) {
        self.bytes += bytes.len();
        self.add(format!(
            "<img alt=\"{}\" src=\"data:image/{ext};base64,",
            escape(alt)
        ));
        STANDARD.encode_string(bytes, &mut self.html);
        self.add("\">");
    }
    fn image(&mut self, url: &str, alt: &str) {
        if self.bytes < MAX_IMAGES
            && let Some(path) = assets::asset_path(url)
            && let Some(data) = (self.load)(&path)
            && data.len() <= MAX_IMAGES - self.bytes
            && let Some(ext) = image_extension(&data)
        {
            self.embed(&data, ext, alt);
            return;
        }
        self.missing += 1;
        self.add(format!(
            "<span class=\"missing\">[图片：{}] {}</span>",
            escape(alt),
            escape(url)
        ));
    }

    fn rich(&mut self, block: Block, depth: usize) -> anyhow::Result<()> {
        match block {
            Block::Definition(term, defs) => {
                self.add(format!("<dl><dt>{}</dt>", escape(&term)));
                for d in defs {
                    self.add(format!("<dd>{}</dd>", escape(&d)));
                }
                self.add("</dl>");
            }
            Block::Lines(lines) => {
                for (i, runs) in lines.into_iter().enumerate() {
                    if i != 0 {
                        self.add("<br>");
                    }
                    for r in runs {
                        match r {
                            Part::Bar(v) => {
                                self.add(format!("<progress value=\"{v}\" max=\"1\"></progress>"))
                            }
                            Part::Run(text, style) => {
                                let mut css = String::new();
                                if let Some(c) = style.fg {
                                    css += &format!("color:#{c:06x};");
                                }
                                if let Some(c) = style.bg {
                                    css += &format!("background:#{c:06x};");
                                }
                                if let Some(f) = style.size {
                                    css += &format!("font-size:{f}px;");
                                }
                                if css.is_empty() {
                                    self.add(escape(&text));
                                } else {
                                    self.add(format!(
                                        "<span style=\"{css}\">{}</span>",
                                        escape(&text)
                                    ));
                                }
                            }
                        }
                    }
                }
            }
            Block::Fold {
                title,
                content,
                expanded,
                ..
            } => {
                let open = if expanded.into_inner() { " open" } else { "" };
                self.add(format!(
                    "<details{open}><summary>{}</summary>",
                    escape(&title)
                ));
                if depth < 8 {
                    let defs = std::mem::take(&mut self.defs);
                    self.markdown(&content, depth + 1)?;
                    self.defs = defs;
                } else {
                    self.add(escape(&content));
                }
                self.add("</details>");
            }
        }
        Ok(())
    }

    fn node(&mut self, n: &Node, src: &str, depth: usize) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.html.len() < 96 * 1024 * 1024,
            "导出文件过大，请拆分笔记"
        );
        let kids = n.children().map(Vec::as_slice).unwrap_or_default();
        let raw = || {
            n.position()
                .and_then(|p| src.get(p.start.offset..p.end.offset))
                .unwrap_or_default()
        };
        let tag = match n {
            Node::Root(_) => "",
            Node::Paragraph(_) => {
                if kids.iter().all(|n| {
                    matches!(
                        n,
                        Node::Text(_) | Node::Delete(_) | Node::Html(_) | Node::Break(_)
                    )
                }) && let Some(b) = rich_html::shorthand(raw()).or_else(|| {
                    raw()
                        .contains('<')
                        .then(|| rich_html::parse(raw(), 0))
                        .flatten()
                }) {
                    self.add("<div class=\"para\">");
                    self.rich(b, depth)?;
                    self.add("</div>");
                    return Ok(());
                }
                "p"
            }
            Node::Heading(h) => {
                let key = editor::slug(&n.to_string());
                let count = self.ids.entry(key.clone()).or_default();
                let id = if *count == 0 {
                    key
                } else {
                    format!("{key}-{count}")
                };
                *count += 1;
                let tag = match h.depth {
                    1 => "h1",
                    2 => "h2",
                    3 => "h3",
                    4 => "h4",
                    5 => "h5",
                    _ => "h6",
                };
                self.add(format!("<{tag} id=\"{id}\">"));
                tag
            }
            Node::Text(t) => {
                self.add(escape(&t.value));
                return Ok(());
            }
            Node::Strong(_) => "strong",
            Node::Emphasis(_) => "em",
            Node::Delete(_) => "del",
            Node::Blockquote(q) => {
                // Work on the first text run only, preserving links and formatting below it.
                if let Some(Node::Paragraph(first)) = q.children.first()
                    && let Some(Node::Text(t)) = first.children.first()
                    && let Some((key, label)) = [
                        ("NOTE", "备注"),
                        ("TIP", "提示"),
                        ("IMPORTANT", "重要"),
                        ("WARNING", "警告"),
                        ("CAUTION", "注意"),
                    ]
                    .into_iter()
                    .find(|(k, _)| {
                        t.value
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .trim()
                            .eq_ignore_ascii_case(&format!("[!{k}]"))
                    })
                {
                    self.add(format!(
                        "<blockquote class=\"{key}\"><strong>{label}</strong><p>"
                    ));
                    if let Some((_, rest)) = t.value.split_once('\n') {
                        self.add(escape(rest));
                    }
                    for n in &first.children[1..] {
                        self.node(n, src, depth)?;
                    }
                    self.add("</p>");
                    for n in &q.children[1..] {
                        self.node(n, src, depth)?;
                    }
                    self.add("</blockquote>");
                    return Ok(());
                }
                "blockquote"
            }
            Node::List(l) if l.ordered => {
                self.add(format!("<ol start=\"{}\">", l.start.unwrap_or(1)));
                "ol"
            }
            Node::List(_) => "ul",
            Node::ListItem(item) => {
                if let Some(done) = item.checked {
                    self.add(format!(
                        "<li class=\"task\"><input type=\"checkbox\" disabled{}>",
                        if done { " checked" } else { "" }
                    ));
                } else {
                    self.add("<li>");
                }
                "li"
            }
            Node::Table(t) => {
                self.add("<div class=\"table\"><table>");
                for (i, row) in kids.iter().enumerate() {
                    if i == 0 {
                        self.add("<thead>");
                    } else if i == 1 {
                        self.add("<tbody>");
                    }
                    self.add("<tr>");
                    let cell = if i == 0 { "th" } else { "td" };
                    for (j, a) in t.align.iter().enumerate() {
                        let align = match a {
                            AlignKind::Right => "right",
                            AlignKind::Center => "center",
                            _ => "left",
                        };
                        self.add(format!("<{cell} style=\"text-align:{align}\">"));
                        if let Some(c) = row.children().and_then(|r| r.get(j)) {
                            self.node(c, src, depth)?;
                        }
                        self.add(format!("</{cell}>"));
                    }
                    self.add("</tr>");
                    if i == 0 {
                        self.add("</thead>");
                    }
                }
                if kids.len() > 1 {
                    self.add("</tbody>");
                }
                self.add("</table></div>");
                return Ok(());
            }
            Node::Definition(_) => return Ok(()),
            Node::Link(_) | Node::LinkReference(_) => {
                let url = match n {
                    Node::Link(l) => Some(l.url.as_str()),
                    Node::LinkReference(l) => self.defs.get(&l.identifier).map(String::as_str),
                    _ => None,
                };
                if let Some(url) = url.filter(|s| editor::external_link(s) || s.starts_with('#')) {
                    self.add(format!("<a href=\"{}\" rel=\"noreferrer\">", escape(url)));
                    "a"
                } else {
                    ""
                }
            }
            Node::Image(i) => {
                self.image(&i.url, &i.alt);
                return Ok(());
            }
            Node::ImageReference(i) => {
                self.image(
                    &self.defs.get(&i.identifier).cloned().unwrap_or_default(),
                    &i.alt,
                );
                return Ok(());
            }
            Node::FootnoteDefinition(d) => {
                let id = escape(&d.identifier);
                self.add(format!("<aside id=\"fn-{id}\"><b>[{id}]</b> "));
                "aside"
            }
            Node::FootnoteReference(r) => {
                let id = escape(&r.identifier);
                self.add(format!("<sup><a href=\"#fn-{id}\">[{id}]</a></sup>"));
                return Ok(());
            }
            Node::InlineCode(c) => {
                self.add(format!("<code>{}</code>", escape(&c.value)));
                return Ok(());
            }
            Node::Math(m) => {
                self.add(math_html(&m.value, true));
                return Ok(());
            }
            Node::InlineMath(m) => {
                self.add(math_html(&m.value, raw().starts_with("$$")));
                return Ok(());
            }
            Node::Code(c) => {
                let lang = c.lang.as_deref().unwrap_or_default();
                if let Some(math) = markdown_ext::fenced_math(lang, &c.value) {
                    self.add(math_html(math, true));
                } else if self.charts < 128
                    && self.bytes < MAX_IMAGES
                    && let Some(bytes) = mermaid::chart_png(lang, &c.value)
                    && bytes.len() <= MAX_IMAGES - self.bytes
                {
                    self.charts += 1;
                    self.add("<figure>");
                    self.embed(&bytes, "png", lang);
                    self.add("</figure>");
                } else {
                    self.add(format!("<pre><code>{}</code></pre>", escape(&c.value)));
                }
                return Ok(());
            }
            Node::Html(h) => {
                let s = h.value.replace('\x1e', "\n").replace('\x1f', "\r");
                if let Some(b) = rich_html::parse(&s, 0) {
                    self.rich(b, depth)?;
                } else {
                    let literal = s.to_ascii_lowercase();
                    match literal.as_str() {
                        "<br>" | "<br/>" | "<br />" => self.add("<br>"),
                        "<kbd>" | "</kbd>" | "<sup>" | "</sup>" | "<sub>" | "</sub>" | "<u>"
                        | "</u>" | "<mark>" | "</mark>" | "<b>" | "</b>" | "<i>" | "</i>" => {
                            self.add(literal)
                        }
                        _ => self.add(escape(&s)),
                    }
                }
                return Ok(());
            }
            Node::Break(_) => {
                self.add("<br>");
                return Ok(());
            }
            Node::ThematicBreak(_) => {
                self.add("<hr>");
                return Ok(());
            }
            _ => "",
        };
        if matches!(tag, "p" | "strong" | "em" | "del" | "blockquote" | "ul") {
            self.add(format!("<{tag}>"));
        }
        for k in kids {
            self.node(k, src, depth)?;
        }
        if !tag.is_empty() {
            self.add(format!("</{tag}>"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_html_has_no_active_user_content() {
        let src = r##"# 示例

[危险](javascript:alert%281%29) ![本地](file:///private.png) ![外部](https://example.org/p.png)

<script>alert(1)</script>

<img src=x onerror=alert(1)>

<details open>
<summary>标题</summary>

**内容**

</details>

[引用][id] 与脚注[^1]

| 左 | 右 |
|:---|---:|
| 甲 | 乙 |

$$
\frac{a}{b}
$$

~~~math
x^2
~~~

~~~chart
type: line
labels: [A,B,C]
series: [{data: [2,-1,4]}]
~~~

~~~mermaid
graph LR
A-->B
~~~

~~~unknown
<script>bad()</script>
~~~

[id]: https://example.com/
[^1]: 说明"##;
        let doc = render("示例", src, true, &mut |_| panic!()).unwrap();
        let s = String::from_utf8(doc.bytes).unwrap();
        assert_eq!(doc.missing, 2);
        assert_eq!(s.matches("<h1").count(), 1);
        assert_eq!(s.matches("data:image/png;base64,").count(), 2);
        for part in [
            "<table>",
            "text-align:right",
            "<details open>",
            "<strong>内容</strong>",
            "<mfrac>",
            "<msup>",
            "&lt;script&gt;",
            "href=\"https://example.com/\"",
            "href=\"#fn-1\"",
        ] {
            assert!(s.contains(part), "{part}");
        }
        for part in [
            "<script",
            "<img src=x",
            "href=\"javascript",
            "src=\"http",
            "src=\"file:",
        ] {
            assert!(!s.contains(part), "{part}");
        }
    }
}
