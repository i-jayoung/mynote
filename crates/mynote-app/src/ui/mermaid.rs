//! Rasterize Mermaid fences locally. Keep the original Markdown for selection and copy.
use crate::theme as t;
use gpui::{
    App, Image, ImageFormat, IntoElement, ObjectFit, ParentElement, Styled, StyledImage, Window,
    div, img, px,
};
use gpui_component::text::{
    MarkdownNode, MarkdownParseContext, MarkdownPlugin, markdown_ast as mdast,
};
use mermaid_rs_renderer::{RenderOptions, compute_layout, parse_mermaid_strict, render_svg};
use resvg::{tiny_skia, usvg};
use std::sync::{Arc, LazyLock};

mod charts;
pub(super) struct Mermaid;

struct Diagram {
    label: &'static str,
    image: Arc<Image>,
    width: f32,
    height: f32,
    offset: usize,
}

pub(super) static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    let mut db = usvg::fontdb::Database::new();
    db.load_system_fonts();
    db.set_sans_serif_family(if cfg!(windows) {
        "Microsoft YaHei"
    } else {
        "Helvetica"
    });
    Arc::new(db)
});

#[cfg(test)]
fn diagram(source: &str, offset: usize) -> Option<Diagram> {
    render("mermaid", source, offset)
}

pub(super) fn chart_png(lang: &str, source: &str) -> Option<Vec<u8>> {
    Some(render(lang, source, 0)?.image.bytes.to_vec())
}

fn render(lang: &str, source: &str, offset: usize) -> Option<Diagram> {
    if lang.len() > 48 {
        return None;
    }
    std::panic::catch_unwind(|| {
        let (label, svg) = svg_for(lang, source)?;
        raster(&svg, label, offset)
    })
    .ok()?
}

fn svg_for(lang: &str, source: &str) -> Option<(&'static str, String)> {
    // Bound both the input and the expanded graph before running layout.
    if source.len() > 16 * 1024 || source.lines().count() > 256 {
        return None;
    }
    let lang = lang
        .trim_start_matches("{.")
        .trim_end_matches('}')
        .to_ascii_lowercase();
    let prefixed;
    let source = match lang.as_str() {
        "chart" | "chartjs" | "chart-js" | "echarts" => {
            return Some(("数据图表", charts::svg(source)?));
        }
        "mermaid" | "mmd" => source,
        _ => {
            let keyword = [
                "flowchart",
                "sequenceDiagram",
                "classDiagram",
                "stateDiagram",
                "stateDiagram-v2",
                "erDiagram",
                "gantt",
                "mindmap",
                "pie",
                "xychart",
                "xychart-beta",
                "journey",
                "timeline",
                "gitGraph",
                "quadrantChart",
                "sankey-beta",
            ]
            .into_iter()
            .find(|k| k.eq_ignore_ascii_case(&lang))?;
            if source
                .split_whitespace()
                .next()?
                .eq_ignore_ascii_case(keyword)
            {
                source
            } else {
                let header = if keyword == "flowchart" {
                    "flowchart TD"
                } else {
                    keyword
                };
                prefixed = format!("{header}\n{source}");
                &prefixed
            }
        }
    };
    let graph = parse_mermaid_strict(source).ok()?.graph;
    if graph.nodes.len() > 120 || graph.edges.len() > 200 || graph.subgraphs.len() > 32 {
        return None;
    }
    let mut options = RenderOptions::modern();
    options.theme = mermaid_rs_renderer::Theme::dark();
    options.theme.background = "#15161b".into();
    options.theme.primary_color = "#292c36".into();
    options.theme.primary_text_color = "#e7e4dd".into();
    options.theme.primary_border_color = "#e3b25f".into();
    options.theme.line_color = "#a8abb6".into();
    options.theme.text_color = "#e7e4dd".into();
    options.theme.edge_label_background = "#1f2128".into();
    options.theme.sequence_actor_fill = "#292c36".into();
    options.theme.sequence_actor_border = "#6fc3b2".into();
    options.theme.sequence_actor_line = "#a8abb6".into();
    options.theme.font_family = "Microsoft YaHei, PingFang SC, Arial, sans-serif".into();
    options.theme.pie_colors = [
        "#79b8cf", "#f3bb64", "#89c5a1", "#c5a2e8", "#f48f8f", "#89a2df", "#d5ca72", "#e7a9c4",
        "#74c9c4", "#d69f79", "#abc97b", "#a4b4ca",
    ]
    .map(String::from);
    let layout = compute_layout(&graph, &options.theme, &options.layout);
    let svg = render_svg(&layout, &options.theme, &options.layout);
    Some(("Mermaid", svg))
}

fn raster(svg: &str, label: &'static str, offset: usize) -> Option<Diagram> {
    // Do not let SVG image references load files, remote resources or nested data.
    let settings = usvg::Options {
        fontdb: FONTS.clone(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(svg, &settings).ok()?;
    let size = tree.size();
    let (width, height) = (size.width(), size.height());
    let scale = (2048.0 / width.max(height)).min(2.0);
    let mut pixels = tiny_skia::Pixmap::new(
        (width * scale).ceil().min(2048.) as u32,
        (height * scale).ceil().min(2048.) as u32,
    )?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixels.as_mut(),
    );
    let png = pixels.encode_png().ok()?;
    Some(Diagram {
        label,
        image: Arc::new(Image::from_bytes(ImageFormat::Png, png)),
        width,
        height,
        offset,
    })
}

impl MarkdownPlugin for Mermaid {
    fn name(&self) -> &str {
        "mynote-mermaid"
    }
    fn is_block(&self) -> bool {
        true
    }

    fn parse(&self, node: &mdast::Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let mdast::Node::Code(code) = node else {
            return None;
        };
        let offset = cx.offset() + node.position()?.start.offset;
        let data = render(code.lang.as_deref()?, &code.value, offset)?;
        Some(
            MarkdownNode::new(self.name(), data)
                .text(code.value.clone())
                .markdown(cx.node_source(node)?.to_owned()),
        )
    }

    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(data) = node.data::<Diagram>() else {
            return div().child(node.as_text().to_owned());
        };
        div()
            .w_full()
            .my(px(6.))
            .rounded(px(9.))
            .overflow_hidden()
            .border_1()
            .border_color(t::line())
            .bg(t::bg0())
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .px(px(12.))
                    .py(px(6.))
                    .text_size(px(12.))
                    .text_color(t::fg2())
                    .child(data.label)
                    .child(super::editor::copy_code_button(
                        node.as_text().to_owned().into(),
                        data.offset,
                        "复制源码",
                        window,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .w_full()
                    .justify_center()
                    .p(px(10.))
                    .bg(t::bg0())
                    .child(
                        img(data.image.clone())
                            .w_full()
                            .max_w(px(data.width))
                            .aspect_ratio(data.width / data.height)
                            .object_fit(ObjectFit::Contain),
                    ),
            )
    }
}

#[cfg(all(test, windows))]
pub(super) fn test_diagram(src: &str) -> bool {
    diagram(src, 0).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_diagrams_as_bounded_png() {
        for source in [
            "flowchart LR\n A[编辑笔记] --> B{保存} --> C[完成]",
            "sequenceDiagram\n Alice->>Bob: Hello\n Bob-->>Alice: OK",
            "pie title Features\n \"Notes\" : 60\n \"Sync\" : 40",
            "classDiagram\n Animal <|-- Cat",
            "gantt\n    title 开发计划\n    dateFormat YYYY-MM-DD\n    section 设计\n    原型 :a1, 2026-01-01, 5d\n    界面 :a2, after a1, 5d",
            "stateDiagram-v2\n [*] --> Running\n Running --> [*]",
            "erDiagram\n CUSTOMER ||--o{ ORDER : places",
        ] {
            let d = diagram(source, 0).expect(source);
            let bytes = &d.image.bytes;
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
            for &dim in bytes[16..24].as_chunks::<4>().0 {
                assert!((1..=2048).contains(&u32::from_be_bytes(dim)));
            }
        }
    }

    #[test]
    fn extra_fences_and_untrusted_chart_data() {
        for (lang, src) in [
            ("mmd", "flowchart LR\n A-->B"),
            ("mindmap", "  root((计划))\n    任务\n    进度"),
            (
                "chartjs",
                r#"{"type":"bar","data":{"labels":["A","B"],"datasets":[{"data":[3,-1]},{"type":"line","data":[0,2]}]}}"#,
            ),
            (
                "echarts",
                r#"{"series":[{"type":"pie","data":[{"name":"甲","value":10},{"name":"乙","value":3}]}]}"#,
            ),
            (
                "chart",
                "type: bar\nlabels: [一, 二]\nseries:\n  - data: [5, 10]",
            ),
        ] {
            assert!(chart_png(lang, src).is_some(), "{lang}");
        }
        assert!(chart_png("chart", "type: line\nlabels: [a,b]\nseries: [{data: [2]}]").is_none());
        assert!(chart_png("echarts", "option = { formatter: () => alert(1) }").is_none());
        assert!(chart_png("rust", "graph LR\nA-->B").is_none());
    }

    #[test]
    fn falls_back_to_code_on_unknown_or_large_input() {
        assert!(diagram("unrecognized\nA --> B", 0).is_none());
        assert!(diagram(&format!("graph TD\n{}", "A-->B\n".repeat(300)), 0).is_none());
        assert!(diagram(&format!("graph LR\nA[{}]", "x".repeat(17000)), 0).is_none());
    }
}
