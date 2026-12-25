use super::{Format, pdf, word};
use krilla::image::Image;
use markdown::mdast::Node;
use std::collections::HashMap;

pub(super) struct Output {
    pub bytes: Vec<u8>,
    pub missing: usize,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Title,
    Heading(u8),
    Quote,
    Code,
    Row,
    #[default]
    Text,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub mono: bool,
}
pub(super) struct Run {
    pub value: String,
    pub style: Style,
}
#[derive(Default)]
pub(super) struct Block {
    pub kind: Kind,
    pub runs: Vec<Run>,
    pub picture: Option<usize>,
}
impl Block {
    fn push(&mut self, text: impl Into<String>, style: Style) {
        self.runs.push(Run {
            value: text.into(),
            style,
        });
    }
    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.value.as_str()).collect()
    }
}
pub(super) struct Picture {
    pub bytes: Vec<u8>,
    pub image: Image,
    pub ext: &'static str,
}
impl Picture {
    pub(super) fn load(bytes: Vec<u8>) -> Option<Self> {
        let (ext, image) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            ("png", Image::from_png(bytes.clone().into(), true).ok()?)
        } else if bytes.starts_with(&[0xff, 0xd8]) {
            ("jpeg", Image::from_jpeg(bytes.clone().into(), true).ok()?)
        } else {
            return None;
        };
        let (w, h) = image.size();
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 32_000_000 {
            return None;
        }
        Some(Self { bytes, image, ext })
    }
    pub fn size(&self) -> (f32, f32) {
        let (w, h) = self.image.size();
        let scale = 0.75f32.min(480. / w as f32).min(635. / h as f32);
        (w as f32 * scale, h as f32 * scale)
    }
}

#[derive(Default)]
pub(super) struct Document {
    pub blocks: Vec<Block>,
    pub images: Vec<Picture>,
    rich: bool,
    missing: usize,
    bytes: usize,
    paths: HashMap<String, usize>,
    defs: HashMap<String, String>,
}

pub(super) fn render(
    format: Format,
    title: &str,
    body: &str,
    mut load: impl FnMut(&str) -> Option<Vec<u8>>,
) -> anyhow::Result<Output> {
    let title = title.trim();
    let title = if title.is_empty() { "无标题" } else { title };
    let dup = body
        .lines()
        .find(|line| !line.trim().is_empty())
        .filter(|line| !line.starts_with("    "))
        .and_then(|s| s.trim_start_matches(' ').strip_prefix("# "))
        .is_some_and(|s| s.trim() == title);
    if format == Format::Markdown {
        let text = if dup {
            body.to_owned()
        } else {
            format!("# {title}\n\n{body}")
        };
        return Ok(Output {
            bytes: text.into_bytes(),
            missing: 0,
        });
    }
    if format == Format::Html {
        return super::html::render(title, body, dup, &mut load);
    }
    let root = markdown::to_mdast(body, &super::super::markdown_ext::options())
        .map_err(|_| anyhow::anyhow!("无法解析 Markdown，请尝试导出原文"))?;
    let mut d = Document {
        rich: format != Format::Text,
        ..Default::default()
    };
    let mut header = Block {
        kind: Kind::Title,
        ..Default::default()
    };
    header.push(title, Style::default());
    d.blocks.push(header);
    let mut stack = vec![&root];
    while let Some(n) = stack.pop() {
        if let Node::Definition(def) = n {
            d.defs.insert(def.identifier.clone(), def.url.clone());
        }
        if let Some(children) = n.children() {
            stack.extend(children);
        }
    }
    let mut images = |path: &str| {
        if format == Format::Text {
            None
        } else {
            load(path)
        }
    };
    for n in root.children().into_iter().flatten().skip(usize::from(dup)) {
        d.block(n, Kind::Text, String::new(), 0, &mut images);
    }
    let bytes = match format {
        Format::Text => d
            .blocks
            .iter()
            .map(Block::text)
            .collect::<Vec<_>>()
            .join("\n\n")
            .into_bytes(),
        Format::Word => word::write(&d)?,
        Format::Pdf => pdf::write(&d)?,
        Format::Markdown | Format::Html => unreachable!(),
    };
    Ok(Output {
        bytes,
        missing: if format == Format::Text { 0 } else { d.missing },
    })
}

impl Document {
    fn block(
        &mut self,
        n: &Node,
        kind: Kind,
        prefix: String,
        depth: usize,
        load: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    ) {
        let children = n.children().map(Vec::as_slice).unwrap_or_default();
        let mut b = Block {
            kind,
            ..Default::default()
        };
        let normal = Style::default();
        if !prefix.is_empty() {
            b.push(prefix.clone(), normal);
        }
        match n {
            Node::List(list) => {
                for (i, item) in children.iter().enumerate() {
                    let mark = match item {
                        Node::ListItem(li) if li.checked == Some(true) => "[x] ".into(),
                        Node::ListItem(li) if li.checked == Some(false) => "[ ] ".into(),
                        _ if list.ordered => format!("{}. ", list.start.unwrap_or(1) as usize + i),
                        _ => "• ".into(),
                    };
                    let marker = format!("{}{mark}", "  ".repeat(depth.min(16)));
                    self.block(item, kind, marker, depth + 1, load);
                }
                return;
            }
            Node::Blockquote(_)
            | Node::ListItem(_)
            | Node::Table(_)
            | Node::FootnoteDefinition(_) => {
                let prefix = if let Node::FootnoteDefinition(d) = n {
                    format!("{prefix}[{}] ", d.identifier)
                } else {
                    prefix
                };
                let kind = if matches!(n, Node::Blockquote(_)) {
                    Kind::Quote
                } else {
                    kind
                };
                for (i, child) in children.iter().enumerate() {
                    self.block(
                        child,
                        kind,
                        if i == 0 {
                            prefix.clone()
                        } else {
                            String::new()
                        },
                        depth,
                        load,
                    );
                }
                return;
            }
            Node::TableRow(_) => {
                b.kind = Kind::Row;
                for (i, cell) in children.iter().enumerate() {
                    if i > 0 {
                        b.push("   |   ", normal);
                    }
                    self.inline(cell, &mut b, normal, load);
                }
            }
            Node::Heading(h) => {
                b.kind = Kind::Heading(h.depth);
                self.inline(n, &mut b, normal, load);
            }
            Node::Code(code) => {
                if self.rich
                    && self.bytes < 48 * 1024 * 1024
                    && self.images.len() < 128
                    && let Some(lang) = code.lang.as_deref()
                    && let Some(pic) =
                        super::super::mermaid::chart_png(lang, &code.value).and_then(Picture::load)
                    && self.bytes + pic.bytes.len() <= 48 * 1024 * 1024
                {
                    self.bytes += pic.bytes.len();
                    b.picture = Some(self.images.len());
                    self.images.push(pic);
                } else {
                    b.kind = Kind::Code;
                    b.push(
                        &code.value,
                        Style {
                            mono: true,
                            ..normal
                        },
                    );
                }
            }
            Node::Math(m) => b.push(&m.value, normal),
            Node::ThematicBreak(_) => b.push("────────────", normal),
            Node::Definition(_) => return,
            _ => self.inline(n, &mut b, normal, load),
        }
        if !b.runs.is_empty() || b.picture.is_some() {
            self.blocks.push(b);
        }
    }

    fn inline(
        &mut self,
        n: &Node,
        b: &mut Block,
        mut style: Style,
        load: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    ) {
        let mut link = None;
        match n {
            Node::InlineMath(t) if super::super::markdown_ext::looks_like_currency(&t.value) => {
                b.push(format!("${}$", t.value), style)
            }
            Node::InlineMath(t) => b.push(&t.value, style),
            Node::Text(t) => b.push(&t.value, style),
            Node::Html(t) => b.push(&t.value, style),
            Node::Break(_) => b.push("\n", style),
            Node::InlineCode(t) => b.push(
                &t.value,
                Style {
                    mono: true,
                    ..style
                },
            ),
            Node::Strong(_) => style.bold = true,
            Node::Emphasis(_) => style.italic = true,
            Node::Delete(_) => style.strike = true,
            Node::Image(i) => self.image(&i.url, &i.alt, b, load),
            Node::ImageReference(i) => self.image(
                &self.defs.get(&i.identifier).cloned().unwrap_or_default(),
                &i.alt,
                b,
                load,
            ),
            Node::Link(i) => link = Some(i.url.clone()),
            Node::LinkReference(i) => link = self.defs.get(&i.identifier).cloned(),
            Node::FootnoteReference(i) => b.push(format!("[{}]", i.identifier), style),
            _ => {}
        }
        for child in n.children().into_iter().flatten() {
            self.inline(child, b, style, load);
        }
        if let Some(url) = link
            && !url.is_empty()
            && n.to_string() != url
        {
            b.push(format!(" ({url})"), style);
        }
    }

    fn image(
        &mut self,
        url: &str,
        alt: &str,
        b: &mut Block,
        load: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    ) {
        // Resolve only validated paths from this vault. No HTTP or file:// fetch.
        let picture = super::super::assets::asset_path(url).and_then(|path| {
            if let Some(&i) = self.paths.get(&path) {
                return Some(i);
            }
            if self.bytes >= 48 * 1024 * 1024 {
                return None;
            }
            let data = load(&path)?;
            self.bytes += data.len();
            if self.bytes > 48 * 1024 * 1024 {
                return None;
            }
            let p = Picture::load(data)?;
            let i = self.images.len();
            self.images.push(p);
            self.paths.insert(path, i);
            Some(i)
        });
        if let Some(index) = picture {
            if !b.runs.is_empty() || b.picture.is_some() {
                let kind = b.kind;
                self.blocks.push(std::mem::replace(
                    b,
                    Block {
                        kind,
                        ..Default::default()
                    },
                ));
            }
            self.blocks.push(Block {
                picture: Some(index),
                ..Default::default()
            });
        } else {
            self.missing += 1;
            b.push(format!("[图片：{alt}] {url}"), Style::default());
        }
    }
}
