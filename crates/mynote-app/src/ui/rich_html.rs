//! A small, non-executable subset of inline HTML for Markdown previews.
use super::*;
use gpui::{AnyElement, StatefulInteractiveElement, relative, rgb};
use gpui_component::{
    ActiveTheme as _, Icon, Sizable as _,
    text::{MarkdownNode, MarkdownParseContext, MarkdownPlugin, TextView, markdown_ast as md},
};
use gpui_kit_assets::IconName as I;
use regex::Regex;
use std::sync::OnceLock;

macro_rules! re {
    ($pattern:literal) => {{
        static RE: OnceLock<Regex> = OnceLock::new();
        RE.get_or_init(|| Regex::new($pattern).unwrap())
    }};
}

// CommonMark normally splits a details block at its first blank line.
// Preserve every byte offset for task toggles, link hits and outline navigation.
// Only the transient preview copy is changed. Never alter fenced examples.
pub(super) fn prepare(text: &str) -> String {
    if !text.contains('<') || !re!(r"(?i)<details\b").is_match(text) {
        return text.to_owned();
    }
    let mut bytes = text.as_bytes().to_vec();
    let mut fence = state::MarkdownFence::default();
    let mut start = 0;
    let mut depth = 0;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let pos = offset;
        offset += line.len();
        if fence.contains_line(line.trim_end_matches(['\r', '\n']))
            || line.starts_with("    ")
            || line.starts_with('\t')
        {
            continue;
        }
        let s = line.trim();
        if depth == 0 && !re!(r"(?i)^<details(?:\s|>)").is_match(s) {
            continue;
        }
        for m in re!(r"(?i)</?details(?:\s[^>]*)?>").find_iter(s) {
            if m.as_str().starts_with("</") {
                if depth == 0 {
                    continue;
                }
                depth -= 1;
                if depth == 0
                    && m.end() == s.len()
                    && !text[start..offset].contains(['\x1e', '\x1f'])
                    && text[offset..]
                        .lines()
                        .next()
                        .is_none_or(|l| l.trim().is_empty())
                    && details_pattern().is_match(text[start..offset].trim())
                {
                    for ch in &mut bytes[start..pos] {
                        if *ch == b'\n' {
                            *ch = 0x1e
                        } else if *ch == b'\r' {
                            *ch = 0x1f
                        }
                    }
                }
            } else {
                if depth == 0 {
                    start = pos
                }
                depth += 1;
            }
        }
    }
    String::from_utf8(bytes).expect("only ASCII line breaks replaced")
}

#[derive(Default, Debug)]
pub(super) struct Style {
    pub(super) fg: Option<u32>,
    pub(super) bg: Option<u32>,
    pub(super) size: Option<f32>,
}
fn attr<'a>(raw: &'a str, key: &str) -> Option<&'a str> {
    re!(r#"(?i)([a-z][\w-]*)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#)
        .captures_iter(raw)
        .find(|c| c[1].eq_ignore_ascii_case(key))
        .and_then(|c| (2..=4).find_map(|i| c.get(i)))
        .map(|m| m.as_str().trim())
}
fn color(value: &str) -> Option<u32> {
    let s = value.trim().to_ascii_lowercase();
    if let Some(hex) = s.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return match hex.len() {
            3 => {
                u32::from_str_radix(&hex.chars().flat_map(|c| [c, c]).collect::<String>(), 16).ok()
            }
            6 => u32::from_str_radix(hex, 16).ok(),
            _ => None,
        };
    }
    if let Some(parts) = s.strip_prefix("rgb(").and_then(|r| r.strip_suffix(')')) {
        let mut parts = parts.split(',').map(|n| n.trim().parse::<u8>().ok());
        let c = u32::from_be_bytes([0, parts.next()??, parts.next()??, parts.next()??]);
        return parts.next().is_none().then_some(c);
    }
    Some(match s.as_str() {
        "red" => 0xff6767,
        "green" => 0x45be78,
        "blue" => 0x629aff,
        "yellow" => 0xffdf65,
        "white" => 0xffffff,
        "black" => 0x000000,
        "orange" => 0xffa500,
        "purple" => 0xb68df6,
        "pink" => 0xffb6c1,
        "gray" | "grey" => 0x9296a3,
        "cyan" => 0x00eeee,
        "lime" => 0x53e34f,
        _ => return None,
    })
}
fn size(s: &str) -> Option<f32> {
    let s = s.trim().to_ascii_lowercase();
    let (number, k) = if let Some(v) = s.strip_suffix("px") {
        (v, 1.)
    } else if let Some(v) = s.strip_suffix("pt") {
        (v, 4. / 3.)
    } else if let Some(v) = s.strip_suffix("em") {
        (v.trim_end_matches('r'), 15.)
    } else if let Some(v) = s.strip_suffix('%') {
        (v, 0.15)
    } else {
        return match s.as_str() {
            "small" | "smaller" => Some(12.),
            "large" | "larger" => Some(20.),
            "x-large" => Some(24.),
            _ => None,
        };
    };
    let n = number.parse::<f32>().ok()? * k;
    (n.is_finite() && n > 0.).then(|| n.clamp(9., 48.))
}
fn style(tag: &str, attrs: &str) -> Style {
    let mut f = Style {
        fg: attr(attrs, "color").and_then(color),
        bg: attr(attrs, "bgcolor").and_then(color),
        size: attr(attrs, "size").and_then(|v| match v.parse::<usize>() {
            Ok(n @ 1..=7) => Some([10., 12., 15., 18., 23., 30., 40.][n - 1]),
            _ => size(v),
        }),
    };
    match tag {
        "big" => f.size = Some(21.),
        "small" => f.size = Some(12.),
        "mark" => f.bg = Some(0xffdf65),
        _ => {}
    }
    for prop in attr(attrs, "style").unwrap_or_default().split(';') {
        let Some((k, v)) = prop.split_once(':') else {
            continue;
        };
        match k.trim().to_ascii_lowercase().as_str() {
            "color" => f.fg = color(v),
            "background-color" | "background" => f.bg = color(v),
            "font-size" => f.size = size(v),
            _ => {}
        }
    }
    if let Some(bg) = f.bg
        && f.fg.is_none()
    {
        let brightness = (bg >> 16) * 299 + ((bg >> 8) & 255) * 587 + (bg & 255) * 114;
        f.fg = Some(if brightness > 145000 {
            0x202128
        } else {
            0xffffff
        })
    }
    f
}
pub(super) enum Part {
    Run(String, Style),
    Bar(f32),
}
pub(super) enum Block {
    Definition(String, Vec<String>),
    Lines(Vec<Vec<Part>>),
    Fold {
        title: String,
        content: String,
        expanded: AtomicBool,
        id: usize,
    },
}
// Extend only plain paragraphs. Preserve native handling of links, code,
// escapes, footnotes, math, emphasis and raw HTML.
pub(super) fn shorthand(src: &str) -> Option<Block> {
    if src.contains(['\\', '\u{60}', '<', '>', '$', '*', '[', ']']) || src.contains("~~") {
        return None;
    }
    let mut lines = src.lines();
    let term = lines.next()?.trim();
    if !term.is_empty() && lines.clone().next().is_some() {
        let defs = lines
            .map(|l| l.trim().strip_prefix(": ").map(str::to_owned))
            .collect::<Option<Vec<_>>>()?;
        return Some(Block::Definition(term.to_owned(), defs));
    }
    let mut end = 0;
    let mut runs = Vec::new();
    let tokens = re!(
        r"==([^=\n]+)==|\^([0-9+\-=()]+)\^|~([0-9+\-=()]+)~|:(smile|heart|rocket|fire|star|tada|joy|sparkles|thumbsup|warning|bulb|white_check_mark):"
    );
    for parts in tokens.captures_iter(src) {
        let span = parts.get(0)?;
        if span.start() > end {
            runs.push(Part::Run(
                src[end..span.start()].to_owned(),
                Style::default(),
            ))
        }
        let mut f = Style::default();
        let text = if let Some(m) = parts.get(1) {
            f.fg = Some(0xffdd96);
            f.bg = Some(0x50402b);
            m.as_str().to_owned()
        } else if let Some(m) = parts.get(2).or_else(|| parts.get(3)) {
            let symbols = if parts.get(2).is_some() {
                "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾"
            } else {
                "₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎"
            };
            m.as_str()
                .chars()
                .map(|v| symbols.chars().nth("0123456789+-=()".find(v)?))
                .collect::<Option<String>>()?
        } else {
            match &parts[4] {
                "smile" => "😄",
                "heart" => "❤️",
                "rocket" => "🚀",
                "fire" => "🔥",
                "star" => "⭐",
                "tada" => "🎉",
                "joy" => "😂",
                "sparkles" => "✨",
                "thumbsup" => "👍",
                "warning" => "⚠️",
                "bulb" => "💡",
                "white_check_mark" => "✅",
                _ => return None,
            }
            .to_owned()
        };
        runs.push(Part::Run(text, f));
        end = span.end()
    }
    if end == 0 {
        return None;
    }
    if end < src.len() {
        runs.push(Part::Run(src[end..].to_string(), Style::default()))
    }
    Some(Block::Lines(vec![runs]))
}
fn details_pattern() -> &'static Regex {
    re!(r"(?is)^<details\b([^>]*)>\s*<summary\b[^>]*>(.*?)</summary>(.*)</details>$")
}
pub(super) fn parse(raw: &str, id: usize) -> Option<Block> {
    let s = raw.trim();
    if let Some(c) = details_pattern().captures(s) {
        let expanded = AtomicBool::new(re!(r"(?i)(?:^|\s)open(?:\s|=|$)").is_match(&c[1]));
        return Some(Block::Fold {
            title: c[2].trim().to_string(),
            content: c[3].trim().to_string(),
            expanded,
            id,
        });
    }
    let mut lines = Vec::new();
    let mut matched = false;
    for line in s.lines() {
        let mut parts = Vec::new();
        let mut end = 0;
        for c in re!(r"(?i)<(span|font|big|small|mark|progress)\b([^>]*)>([^<>]*)</(span|font|big|small|mark|progress)>").captures_iter(line){
            if !c[1].eq_ignore_ascii_case(&c[4]){return None}
            let full=c.get(0)?;
            let prefix=&line[end..full.start()];
            if prefix.contains(['<','>']){return None}
            if !prefix.is_empty(){parts.push(Part::Run(prefix.to_owned(),Style::default()))}
            end=full.end();
            let tag=c[1].to_ascii_lowercase();
            if tag=="progress"{
                let max=attr(&c[2],"max").unwrap_or("1").parse::<f32>().ok()?;
                let n=attr(&c[2],"value")?.parse::<f32>().ok()?;
                if !max.is_finite()||max<=0.||!n.is_finite(){return None}
                let fraction=(n/max).clamp(0.,1.);
                if line[end..].trim()==format!("{:.0}%",100.*fraction){end=line.len()}
                parts.push(Part::Bar(fraction))
            }else{
                let f=style(&tag,&c[2]);
                if f.fg.is_none()&&f.bg.is_none()&&f.size.is_none(){return None}
                parts.push(Part::Run(c[3].replace("&lt;","<").replace("&gt;",">").replace("&amp;","&"),f))
            }
            matched=true
        }
        if line[end..].contains(['<', '>']) {
            return None;
        }
        if end < line.len() {
            parts.push(Part::Run(line[end..].to_string(), Style::default()))
        }
        lines.push(parts)
    }
    matched.then_some(Block::Lines(lines))
}
#[cfg(all(test, windows))]
pub(super) static RENDERED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(all(test, windows))]
thread_local! {pub(super) static FOLD:std::cell::Cell<Option<(gpui::Point<gpui::Pixels>,bool)>>=const{std::cell::Cell::new(None)};}
pub(super) struct RichHtml;
impl MarkdownPlugin for RichHtml {
    fn name(&self) -> &str {
        "mynote-html"
    }
    fn is_block(&self) -> bool {
        true
    }
    fn parse(&self, node: &md::Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let short = matches!(node,md::Node::Paragraph(p) if p.children.iter().all(|n|matches!(n,md::Node::Text(_)|md::Node::Delete(_))));
        match node {
            _ if short => {}
            md::Node::Html(_) => {}
            md::Node::Paragraph(p)
                if p.children.iter().any(|n| matches!(n, md::Node::Html(_)))
                    && p.children.iter().all(|n| {
                        matches!(
                            n,
                            md::Node::Html(_) | md::Node::Text(_) | md::Node::Break(_)
                        )
                    }) => {}
            _ => return None,
        }
        let raw = cx.node_source(node)?;
        let (parsed, src) = if short {
            if !raw.contains(['~', '^', '=', ':']) {
                return None;
            }
            (shorthand(raw)?, raw.to_owned())
        } else {
            let src = raw.replace('\x1e', "\n").replace('\x1f', "\r");
            (
                parse(&src, cx.offset() + node.position()?.start.offset)?,
                src,
            )
        };
        let plain = match &parsed {
            Block::Definition(term, defs) => format!("{term}\n{}", defs.join("\n")),
            Block::Fold { title, content, .. } => format!("{title}\n{content}"),
            Block::Lines(lines) => lines
                .iter()
                .map(|line| {
                    line.iter()
                        .map(|part| match part {
                            Part::Run(text, _) => text.clone(),
                            Part::Bar(n) => format!("{:.0}%", n * 100.),
                        })
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n"),
        };
        Some(
            MarkdownNode::new(self.name(), parsed)
                .markdown(src)
                .text(plain),
        )
    }
    fn render(&self, node: &MarkdownNode, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(block) = node.data::<Block>() else {
            return div().into_any_element();
        };
        #[cfg(all(test, windows))]
        RENDERED.fetch_or(
            match block {
                Block::Fold { .. } => 1,
                Block::Lines(l) if l.iter().flatten().any(|p| matches!(p, Part::Bar(_))) => 2,
                _ => 4,
            },
            Ordering::Relaxed,
        );
        match block {
            Block::Definition(term, defs) => v_flex()
                .w_full()
                .gap(px(5.))
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t::amber_hover())
                        .child(term.clone()),
                )
                .children(defs.iter().map(|d| {
                    div()
                        .ml(px(4.))
                        .pl(px(12.))
                        .border_l_2()
                        .border_color(t::line2())
                        .text_color(t::fg())
                        .child(d.clone())
                }))
                .into_any_element(),
            Block::Fold {
                title,
                content,
                expanded,
                id,
            } => {
                let open = expanded.load(Ordering::Relaxed);
                let data = node.clone();
                let header = h_flex().id(("fold", *id));
                #[cfg(all(test, windows))]
                let header = header.relative().child(
                    gpui::canvas(
                        move |b, _, _| FOLD.set(Some((b.center(), open))),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                );
                v_flex()
                    .w_full()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(t::line2())
                    .overflow_hidden()
                    .child(
                        header
                            .cursor_pointer()
                            .items_center()
                            .gap(px(8.))
                            .p(px(10.))
                            .bg(t::bg3())
                            .hover(|v| v.bg(t::bg4()))
                            .child(
                                Icon::new(if open {
                                    I::ChevronDown
                                } else {
                                    I::ChevronRight
                                })
                                .small()
                                .text_color(t::amber()),
                            )
                            .child(title.clone())
                            .on_click(move |_, w, c| {
                                c.stop_propagation();
                                if let Some(Block::Fold { expanded, .. }) = data.data::<Block>() {
                                    expanded.fetch_xor(true, Ordering::Relaxed);
                                    w.refresh()
                                }
                            }),
                    )
                    .when(open, |panel| {
                        panel.child(
                            div().p(px(12.)).child(
                                TextView::markdown(("fold-body", *id), content.clone())
                                    .style(super::editor::build_markdown_style(
                                        cx.theme().highlight_theme.clone(),
                                    ))
                                    .markdown_extensions(
                                        super::markdown_ext::mynote_markdown_extensions(),
                                    )
                                    .selectable(true),
                            ),
                        )
                    })
                    .into_any_element()
            }
            Block::Lines(lines) => v_flex()
                .gap(px(4.))
                .w_full()
                .children(lines.iter().map(|parts| {
                    h_flex()
                        .items_center()
                        .flex_wrap()
                        .w_full()
                        .children(parts.iter().map(|part| -> AnyElement {
                            match part {
                                Part::Run(text, f) => div()
                                    .min_w(px(0.))
                                    .max_w_full()
                                    .when_some(f.fg, |v, fg| v.text_color(rgb(fg)))
                                    .when_some(f.bg, |v, bg| {
                                        v.bg(rgb(bg)).rounded(px(3.)).px(px(3.))
                                    })
                                    .when_some(f.size, |v, s| {
                                        v.text_size(px(s)).line_height(px(s * 1.48))
                                    })
                                    .child(text.clone())
                                    .into_any_element(),
                                Part::Bar(n) => h_flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .w_full()
                                    .max_w(px(320.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .h(px(8.))
                                            .bg(t::bg4())
                                            .rounded(px(4.))
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(relative(*n))
                                                    .rounded(px(4.))
                                                    .bg(t::amber()),
                                            ),
                                    )
                                    .child(
                                        div().text_size(px(12.)).child(format!("{:.0}%", n * 100.)),
                                    )
                                    .into_any_element(),
                            }
                        }))
                }))
                .into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safe_extensions() {
        let Some(Block::Lines(l)) = shorthand("X^2^ H~2~O ==重点== :smile:") else {
            panic!()
        };
        let joined = l
            .iter()
            .flatten()
            .filter_map(|x| match x {
                Part::Run(s, _) => Some(s.as_str()),
                _ => None,
            })
            .collect::<String>();
        assert_eq!(joined, "X² H₂O 重点 😄");
        assert!(matches!(
            shorthand("术语\n: 定义"),
            Some(Block::Definition(..))
        ));
        assert!(shorthand("~~删除~~").is_none());
        assert!(shorthand(r"\==转义==").is_none());
        let Some(Block::Lines(l)) = parse(r#"<progress value="70" max="100"></progress> 70%"#, 0)
        else {
            panic!()
        };
        assert_eq!(l[0].len(), 1)
    }
    #[test]
    fn inline_styles() {
        assert_eq!(
            style("span", " style='color: red; font-size: 24px'").size,
            Some(24.)
        );
        assert_eq!(style("font", " color=blue").fg, Some(0x629aff));
        assert_eq!(style("font", " size=\"2\"").size, Some(12.));
        assert_eq!(
            style("span", " style='background-color: yellow'").fg,
            Some(0x202128)
        );
        assert_eq!(color("#0af"), Some(0x00aaff));
        assert!(parse("<script>foo</script>", 0).is_none());
        assert!(parse("<progress max='0' value='70'>70%</progress>", 0).is_none());
        let Some(Block::Lines(l)) = parse("<progress value=\"70\" max=100>70%</progress>", 0)
        else {
            panic!()
        };
        assert!(matches!(l[0][0],Part::Bar(f) if (f-0.7).abs()<0.001));
    }
    #[test]
    fn details_preserve_offsets_and_fences() {
        let d = "<details open>\n<summary>点击展开</summary>\n\n- 一\n- 二\n\n</details>";
        let doc = format!("~~~html\n{d}\n~~~\n\n{d}\n\n- [ ] 后续任务");
        let encoded = prepare(&doc);
        assert_eq!(encoded.len(), doc.len());
        let invalid = "<details>\nno summary\n</details>";
        assert_eq!(prepare(invalid), invalid);
        assert!(encoded.starts_with(&format!("~~~html\n{d}\n~~~")));
        assert_eq!(encoded.find("- [ ]"), doc.find("- [ ]"));
        assert!(encoded.contains("\x1e"));
        let Some(Block::Fold {
            expanded, content, ..
        }) = parse(d, 0)
        else {
            panic!()
        };
        assert!(expanded.load(Ordering::Relaxed));
        assert_eq!(content, "- 一\n- 二")
    }
}
