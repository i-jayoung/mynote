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

pub(super) struct Mermaid;

struct Diagram {
    image: Arc<Image>,
    width: f32,
    height: f32,
    offset: usize,
}

static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    let mut db = usvg::fontdb::Database::new();
    db.load_system_fonts();
    db.set_sans_serif_family(if cfg!(windows) {
        "Microsoft YaHei"
    } else {
        "Helvetica"
    });
    Arc::new(db)
});

fn diagram(source: &str, offset: usize) -> Option<Diagram> {
    // Bound both the input and the expanded graph before running layout.
    if source.len() > 16 * 1024 || source.lines().count() > 256 {
        return None;
    }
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
    // Do not let SVG image references load files, remote resources or nested data.
    let settings = usvg::Options {
        fontdb: FONTS.clone(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(&svg, &settings).ok()?;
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
        if !code.lang.as_deref()?.eq_ignore_ascii_case("mermaid") {
            return None;
        }
        let offset = cx.offset() + node.position()?.start.offset;
        // A partial edit or a renderer error should leave the normal code block intact.
        let data = std::panic::catch_unwind(|| diagram(&code.value, offset)).ok()??;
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
                    .child("Mermaid")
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
    fn falls_back_to_code_on_unknown_or_large_input() {
        assert!(diagram("unrecognized\nA --> B", 0).is_none());
        assert!(diagram(&format!("graph TD\n{}", "A-->B\n".repeat(300)), 0).is_none());
        assert!(diagram(&format!("graph LR\nA[{}]", "x".repeat(17000)), 0).is_none());
    }
}
