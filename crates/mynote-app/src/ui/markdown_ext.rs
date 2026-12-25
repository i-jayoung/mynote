//! Rich Markdown extensions for MyNote's GPUI `TextView`:
//! - Native pure-Rust LaTeX Math parser & renderer (inline `$...$` and block `$$...$$`,
//!   supporting stacked fractions, radicals with vinculum, super/subscripts, big operators
//!   with limits, scaled delimiters, matrices/cases, Greek letters, and math operators).
//! - GitHub Alerts / Callouts (`> [!NOTE]`, `[!TIP]`, `[!IMPORTANT]`, `[!WARNING]`, `[!CAUTION]`).

use crate::theme as t;
use gpui::{
    AnyElement, App, Div, FontStyle, FontWeight, Hsla, IntoElement, ParentElement, Styled, Window,
    div, px, rgb, rgba,
};
use gpui_component::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
    MarkdownPlugin, markdown_ast as mdast,
};
use gpui_component::{h_flex, v_flex};
use std::sync::OnceLock;

/// Builds the shared `MarkdownExtensions` bundle (Math, Mermaid and alerts) with a stable
/// parser revision so `TextView` reuses parsed documents across frames without reparsing.
pub fn mynote_markdown_extensions() -> MarkdownExtensions {
    static EXT: OnceLock<MarkdownExtensions> = OnceLock::new();
    EXT.get_or_init(|| {
        MarkdownExtensions::default()
            .parser_revision(6)
            .plugin(super::rich_html::RichHtml)
            .plugin(super::mermaid::Mermaid)
            .plugin(BlockMathPlugin)
            .plugin(InlineMathPlugin)
            .block_surface("note", |_, _| {
                alert_surface("备注", rgb(0x6ba6e8).into(), rgba(0x6ba6e818).into())
            })
            .block_surface("tip", |_, _| alert_surface("提示", t::teal(), t::teal_bg()))
            .block_surface("important", |_, _| {
                alert_surface("重要", t::violet(), t::violet_bg())
            })
            .block_surface("warning", |_, _| {
                alert_surface("警告", t::amber(), t::amber_bg())
            })
            .block_surface("caution", |_, _| {
                alert_surface("注意", t::red(), t::red_bg())
            })
    })
    .clone()
}

fn alert_surface(label: &'static str, accent: Hsla, bg: Hsla) -> Div {
    v_flex()
        .w_full()
        .px(px(14.))
        .py(px(10.))
        .rounded(px(8.))
        .bg(bg)
        .border_1()
        .border_color(accent.opacity(0.28))
        .border_l_4()
        .border_color(accent)
        .child(
            div()
                .mb(px(4.))
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(accent)
                .child(label),
        )
}

// ==================== Math Markdown Plugins ====================

#[derive(Debug, Clone)]
struct ParsedMathData {
    ast: MathExpr,
}

pub(super) fn options() -> markdown::ParseOptions {
    let mut o = markdown::ParseOptions::gfm();
    o.constructs.math_text = true;
    o.constructs.math_flow = true;
    o
}
pub(super) fn fenced_math<'a>(lang: &str, src: &'a str) -> Option<&'a str> {
    if !matches!(lang.to_ascii_lowercase().as_str(), "math" | "latex" | "tex") {
        return None;
    }
    let s = src.trim();
    if s.starts_with(r"\documentclass") || s.contains(r"\begin{document}") {
        return None;
    }
    Some(
        s.strip_prefix("$$")
            .and_then(|s| s.strip_suffix("$$"))
            .or_else(|| s.strip_prefix(r"\[").and_then(|s| s.strip_suffix(r"\]")))
            .unwrap_or(s),
    )
}

pub(super) fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub(super) fn math_html(src: &str, block: bool) -> String {
    if !block && looks_like_currency(src) {
        return escape(&format!("${}$", src));
    }
    let display = if block { "block" } else { "inline" };
    let body = mathml(&parse_latex(src));
    format!(
        r#"<math xmlns="http://www.w3.org/1998/Math/MathML" display="{display}"><semantics><mrow>{body}</mrow><annotation encoding="application/x-tex">{}</annotation></semantics></math>"#,
        escape(src)
    )
}

fn mathml(expr: &MathExpr) -> String {
    use MathExpr::*;
    fn op(s: &str) -> String {
        format!("<mo>{}</mo>", escape(s))
    }
    fn script(base: String, a: Option<&MathExpr>, b: Option<&MathExpr>, large: bool) -> String {
        let tag = match (a.is_some(), b.is_some(), large) {
            (true, true, true) => "munderover",
            (true, false, true) => "munder",
            (false, true, true) => "mover",
            (true, true, false) => "msubsup",
            (true, false, false) => "msub",
            (false, true, false) => "msup",
            _ => return base,
        };
        format!(
            "<{tag}>{base}{}{}</{tag}>",
            a.map(mathml).unwrap_or_default(),
            b.map(mathml).unwrap_or_default()
        )
    }
    match expr {
        Seq(seq) => format!(
            "<mrow>{}</mrow>",
            seq.iter().map(mathml).collect::<String>()
        ),
        Ident(v) | Symbol(v) => format!("<mi>{}</mi>", escape(v)),
        Number(v) => format!("<mn>{}</mn>", escape(v)),
        Text(v) => format!("<mtext>{}</mtext>", escape(v)),
        Operator(v) => op(v),
        Bold(v) => format!("<mstyle mathvariant=\"bold\">{}</mstyle>", mathml(v)),
        Frac { num, den } => format!("<mfrac>{}{}</mfrac>", mathml(num), mathml(den)),
        Sqrt { body, index } => {
            if let Some(idx) = index {
                format!("<mroot>{}{}</mroot>", mathml(body), mathml(idx))
            } else {
                format!("<msqrt>{}</msqrt>", mathml(body))
            }
        }
        Script { base, sub, sup } => script(mathml(base), sub.as_deref(), sup.as_deref(), false),
        BigOp { sym, lower, upper } => script(op(sym), lower.as_deref(), upper.as_deref(), true),
        Delim { left, body, right } => {
            format!("<mrow>{}{}{}</mrow>", op(left), mathml(body), op(right))
        }
        Accent {
            mark,
            overline,
            underline,
            body,
        } => {
            let tag = if *underline { "munder" } else { "mover" };
            let symbol = if *underline || *overline { "―" } else { mark };
            format!("<{tag}>{}{}</{tag}>", mathml(body), op(symbol))
        }
        Matrix { left, right, rows } => {
            let mut s = format!("<mrow>{}<mtable>", op(left));
            for row in rows {
                s.push_str("<mtr>");
                for cell in row {
                    s.push_str(&format!("<mtd>{}</mtd>", mathml(cell)));
                }
                s.push_str("</mtr>");
            }
            format!("{s}</mtable>{}</mrow>", op(right))
        }
    }
}
struct BlockMathPlugin;

impl MarkdownPlugin for BlockMathPlugin {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "mynote-block-math"
    }

    fn parse(&self, node: &mdast::Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let latex: &str = match node {
            mdast::Node::Math(m) => m.value.as_str(),
            mdast::Node::Code(c) => fenced_math(c.lang.as_deref()?, &c.value)?,
            // Single-line `$$formula$$` parses in markdown-rs as a Paragraph containing
            // one InlineMath child whose source starts & ends with `$$`.
            mdast::Node::Paragraph(p) => extract_sole_display_math(p, cx)?,
            _ => return None,
        };

        let ast = parse_latex(latex);
        let plain = math_to_unicode(&ast);
        let src = cx
            .node_source(node)
            .map(str::to_string)
            .unwrap_or_else(|| format!("$$\n{latex}\n$$"));
        Some(
            MarkdownNode::new(self.name(), ParsedMathData { ast })
                .text(plain)
                .markdown(src),
        )
    }

    fn render(&self, node: &MarkdownNode, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let Some(data) = node.data::<ParsedMathData>() else {
            return div().child(node.as_text().to_string()).into_any_element();
        };
        let rendered = render_math_expr(&data.ast, 16.5, true);
        div()
            .w_full()
            .my(px(4.))
            .px(px(18.))
            .py(px(14.))
            .rounded(px(9.))
            .bg(t::bg0())
            .border_1()
            .border_color(t::line())
            .flex()
            .items_center()
            .justify_center()
            .overflow_x_hidden()
            .child(rendered)
            .into_any_element()
    }
}

struct InlineMathPlugin;

impl MarkdownPlugin for InlineMathPlugin {
    fn is_block(&self) -> bool {
        false
    }

    fn name(&self) -> &str {
        "mynote-inline-math"
    }

    fn parse(&self, node: &mdast::Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let mdast::Node::InlineMath(m) = node else {
            return None;
        };
        let raw_src = cx.node_source(node).unwrap_or("");
        // Avoid turning currency prose like "$5 and $10" into math if it has leading/trailing space
        // around single `$` and no LaTeX operators/commands.
        if !raw_src.starts_with("$$") && looks_like_currency(&m.value) {
            return None;
        }
        let ast = parse_latex(&m.value);
        let plain = math_to_unicode(&ast);
        let md = if raw_src.is_empty() {
            format!("${}$", m.value)
        } else {
            raw_src.to_string()
        };
        Some(
            MarkdownNode::new(self.name(), ParsedMathData { ast })
                .text(plain)
                .markdown(md),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<InlineElement> {
        let data = node.data::<ParsedMathData>()?;
        let base_px: f32 = context.font_size().into();
        let has_tall = expr_is_tall(&data.ast);
        let expr_el = render_math_expr(&data.ast, base_px.clamp(12.0, 22.0), false);
        let chip = div()
            .px(px(3.))
            .py(px(if has_tall { 2. } else { 0.5 }))
            .rounded(px(4.))
            .bg(rgba(0xe3b25f12))
            .flex()
            .items_center()
            .child(expr_el);

        let mut inline = InlineElement::new(chip);
        if !has_tall {
            inline = inline.with_baseline(px(base_px * 0.88));
        }
        Some(inline)
    }
}

fn extract_sole_display_math<'a>(
    p: &'a mdast::Paragraph,
    cx: &MarkdownParseContext<'a>,
) -> Option<&'a str> {
    let mut found: Option<&'a str> = None;
    for child in &p.children {
        match child {
            mdast::Node::InlineMath(im) => {
                if found.is_some() {
                    return None;
                }
                let src = cx.node_source(child)?.trim();
                if src.starts_with("$$") && src.ends_with("$$") && src.len() >= 4 {
                    found = Some(im.value.as_str());
                } else {
                    return None;
                }
            }
            mdast::Node::Text(txt) if txt.value.trim().is_empty() => {}
            _ => return None,
        }
    }
    found
}

pub(super) fn looks_like_currency(inner: &str) -> bool {
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return true;
    }
    // Single-dollar spans with leading digit followed by spaces & English/CJK words like "5 and "
    let first = trimmed.chars().next().unwrap_or(' ');
    let has_math_syntax = trimmed.contains('\\')
        || trimmed.contains('^')
        || trimmed.contains('_')
        || trimmed.contains('=')
        || trimmed.contains('+')
        || trimmed.contains('-')
        || trimmed.contains('*')
        || trimmed.contains('/')
        || trimmed.contains('<')
        || trimmed.contains('>');
    first.is_ascii_digit() && !has_math_syntax && trimmed.contains(' ')
}

// ==================== LaTeX Tokenizer & AST Parser ====================

#[derive(Debug, Clone, PartialEq)]
enum MathExpr {
    Seq(Vec<MathExpr>),
    Ident(String),
    Number(String),
    Operator(String),
    Symbol(String),
    Text(String),
    Bold(Box<MathExpr>),
    Frac {
        num: Box<MathExpr>,
        den: Box<MathExpr>,
    },
    Sqrt {
        index: Option<Box<MathExpr>>,
        body: Box<MathExpr>,
    },
    Script {
        base: Box<MathExpr>,
        sub: Option<Box<MathExpr>>,
        sup: Option<Box<MathExpr>>,
    },
    BigOp {
        sym: String,
        lower: Option<Box<MathExpr>>,
        upper: Option<Box<MathExpr>>,
    },
    Delim {
        left: String,
        body: Box<MathExpr>,
        right: String,
    },
    Accent {
        mark: &'static str,
        overline: bool,
        underline: bool,
        body: Box<MathExpr>,
    },
    Matrix {
        left: &'static str,
        right: &'static str,
        rows: Vec<Vec<MathExpr>>,
    },
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Cmd(String),
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Caret,
    Underscore,
    Amp,
    Newline, // \\
    Char(char),
}

fn tokenize_latex(input: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut text_depth = 0usize;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        match ch {
            ' ' | '\t' | '\r' | '\n' => {
                if text_depth > 0 && !matches!(out.last(), Some(Tok::Char(' '))) {
                    out.push(Tok::Char(' '));
                }
                i += 1;
            }
            '{' => {
                if text_depth > 0
                    || matches!(out.last(), Some(Tok::Cmd(cmd))
                        if matches!(cmd.as_str(), "text" | "textrm" | "mbox" | "hbox" | "operatorname"))
                {
                    text_depth += 1;
                }
                out.push(Tok::LBrace);
                i += 1;
            }
            '}' => {
                text_depth = text_depth.saturating_sub(1);
                out.push(Tok::RBrace);
                i += 1;
            }
            '[' => {
                out.push(Tok::LBracket);
                i += 1;
            }
            ']' => {
                out.push(Tok::RBracket);
                i += 1;
            }
            '^' => {
                out.push(Tok::Caret);
                i += 1;
            }
            '_' => {
                out.push(Tok::Underscore);
                i += 1;
            }
            '&' => {
                out.push(Tok::Amp);
                i += 1;
            }
            '\\' => {
                i += 1;
                if i >= chars.len() {
                    break;
                }
                if chars[i] == '\\' {
                    out.push(Tok::Newline);
                    i += 1;
                } else if chars[i].is_ascii_alphabetic() {
                    let start = i;
                    while i < chars.len() && chars[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let cmd: String = chars[start..i].iter().collect();
                    out.push(Tok::Cmd(cmd));
                } else {
                    // Single-character command like `\{`, `\}`, `\|`, `\,`, `\;`, `\ `
                    let sym = chars[i];
                    i += 1;
                    out.push(Tok::Cmd(sym.to_string()));
                }
            }
            other => {
                out.push(Tok::Char(other));
                i += 1;
            }
        }
    }
    out
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    depth: usize,
    exceeded_depth: bool,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned()?;
        self.pos += 1;
        Some(t)
    }

    fn parse_seq_until(&mut self, stop: impl Fn(&Tok) -> bool) -> MathExpr {
        let mut items = Vec::new();
        while let Some(tok) = self.peek() {
            if stop(tok) {
                break;
            }
            if let Some(expr) = self.parse_scripted() {
                items.push(expr);
            }
        }
        if items.len() == 1 {
            items.pop().unwrap()
        } else {
            MathExpr::Seq(items)
        }
    }

    fn parse_arg(&mut self) -> MathExpr {
        match self.peek() {
            // An unbraced argument is exactly one token, even for adjacent digits (\frac12).
            Some(Tok::Char(c)) if c.is_ascii_digit() => {
                let n = c.to_string();
                self.next();
                MathExpr::Number(n)
            }
            Some(_) => self
                .parse_atom()
                .unwrap_or_else(|| MathExpr::Seq(Vec::new())),
            None => MathExpr::Seq(Vec::new()),
        }
    }

    fn parse_raw_group_text(&mut self) -> String {
        if !matches!(self.peek(), Some(Tok::LBrace)) {
            return match self.next() {
                Some(Tok::Char(c)) => c.to_string(),
                Some(Tok::Cmd(c)) => c,
                _ => String::new(),
            };
        }
        self.next(); // consume '{'
        let mut depth = 1usize;
        let mut out = String::new();
        while let Some(tok) = self.next() {
            match tok {
                Tok::LBrace => {
                    depth += 1;
                    out.push('{');
                }
                Tok::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    out.push('}');
                }
                Tok::Char(c) => out.push(c),
                Tok::LBracket => out.push('['),
                Tok::RBracket => out.push(']'),
                Tok::Cmd(c) => {
                    if c == " " || c == "," || c == ";" {
                        out.push(' ');
                    } else if let Some(sym) = lookup_symbol(&c) {
                        out.push_str(sym);
                    } else {
                        out.push_str(&c);
                    }
                }
                Tok::Caret => out.push('^'),
                Tok::Underscore => out.push('_'),
                Tok::Amp => out.push('&'),
                Tok::Newline => out.push(' '),
            }
        }
        out
    }

    fn parse_scripted(&mut self) -> Option<MathExpr> {
        let mut base = self.parse_atom()?;
        let mut sub: Option<Box<MathExpr>> = None;
        let mut sup: Option<Box<MathExpr>> = None;

        while let Some(tok) = self.peek() {
            match tok {
                Tok::Underscore => {
                    self.next();
                    sub = Some(Box::new(self.parse_arg()));
                }
                Tok::Caret => {
                    self.next();
                    sup = Some(Box::new(self.parse_arg()));
                }
                Tok::Cmd(c) if c == "limits" || c == "nolimits" => {
                    self.next();
                }
                _ => break,
            }
        }

        if sub.is_none() && sup.is_none() {
            return Some(base);
        }

        if let MathExpr::BigOp {
            sym,
            lower: _,
            upper: _,
        } = base
        {
            base = MathExpr::BigOp {
                sym,
                lower: sub,
                upper: sup,
            };
            return Some(base);
        }

        Some(MathExpr::Script {
            base: Box::new(base),
            sub,
            sup,
        })
    }

    fn parse_atom(&mut self) -> Option<MathExpr> {
        // All recursive paths (groups, environments, scripts and commands) enter here.
        // Consume even unsupported tokens exactly once so the next symbol survives.
        let tok = self.next()?;
        if self.depth >= 32 {
            self.exceeded_depth = true;
            self.pos = self.toks.len();
            return None;
        }
        self.depth += 1;
        let atom = self.parse_token(tok);
        self.depth -= 1;
        atom
    }

    fn parse_token(&mut self, tok: Tok) -> Option<MathExpr> {
        match tok {
            Tok::LBrace => {
                let inner = self.parse_seq_until(|t| matches!(t, Tok::RBrace));
                if matches!(self.peek(), Some(Tok::RBrace)) {
                    self.next();
                }
                Some(inner)
            }
            Tok::RBrace => None,
            Tok::LBracket => Some(MathExpr::Symbol("[".into())),
            Tok::RBracket => Some(MathExpr::Symbol("]".into())),
            Tok::Caret | Tok::Underscore | Tok::Amp | Tok::Newline => None,
            Tok::Char(c) => {
                if c.is_ascii_digit() {
                    let mut num = String::from(c);
                    while let Some(Tok::Char(nc)) = self.peek() {
                        if nc.is_ascii_digit() || *nc == '.' {
                            num.push(*nc);
                            self.next();
                        } else {
                            break;
                        }
                    }
                    Some(MathExpr::Number(num))
                } else if c.is_ascii_alphabetic() {
                    Some(MathExpr::Ident(c.to_string()))
                } else if matches!(c, '+' | '-' | '=' | '<' | '>' | ',') {
                    let s = if c == '-' {
                        "−".to_string()
                    } else {
                        c.to_string()
                    };
                    Some(MathExpr::Operator(s))
                } else {
                    Some(MathExpr::Symbol(c.to_string()))
                }
            }
            Tok::Cmd(cmd) => self.parse_command(&cmd),
        }
    }

    fn parse_delim_token(&mut self) -> String {
        match self.next() {
            Some(Tok::Char('.')) => String::new(),
            Some(Tok::Char(c)) => c.to_string(),
            Some(Tok::LBracket) => "[".into(),
            Some(Tok::RBracket) => "]".into(),
            Some(Tok::Cmd(c)) => match c.as_str() {
                "{" => "{".into(),
                "}" => "}".into(),
                "|" => "‖".into(),
                "langle" => "⟨".into(),
                "rangle" => "⟩".into(),
                "lfloor" => "⌊".into(),
                "rfloor" => "⌋".into(),
                "lceil" => "⌈".into(),
                "rceil" => "⌉".into(),
                other => lookup_symbol(other).unwrap_or(other).to_string(),
            },
            _ => String::new(),
        }
    }

    fn parse_command(&mut self, cmd: &str) -> Option<MathExpr> {
        match cmd {
            "frac" | "dfrac" | "tfrac" | "cfrac" => {
                let num = self.parse_arg();
                let den = self.parse_arg();
                Some(MathExpr::Frac {
                    num: Box::new(num),
                    den: Box::new(den),
                })
            }
            "binom" | "dbinom" | "tbinom" => {
                let num = self.parse_arg();
                let den = self.parse_arg();
                Some(MathExpr::Delim {
                    left: "(".into(),
                    body: Box::new(MathExpr::Matrix {
                        left: "",
                        right: "",
                        rows: vec![vec![num], vec![den]],
                    }),
                    right: ")".into(),
                })
            }
            "sqrt" => {
                let index = if matches!(self.peek(), Some(Tok::LBracket)) {
                    self.next();
                    let idx = self.parse_seq_until(|t| matches!(t, Tok::RBracket));
                    if matches!(self.peek(), Some(Tok::RBracket)) {
                        self.next();
                    }
                    Some(Box::new(idx))
                } else {
                    None
                };
                let body = self.parse_arg();
                Some(MathExpr::Sqrt {
                    index,
                    body: Box::new(body),
                })
            }
            "left" => {
                let left = self.parse_delim_token();
                let body = self.parse_seq_until(|t| matches!(t, Tok::Cmd(c) if c == "right"));
                let right = if matches!(self.peek(), Some(Tok::Cmd(c)) if c == "right") {
                    self.next();
                    self.parse_delim_token()
                } else {
                    String::new()
                };
                Some(MathExpr::Delim {
                    left,
                    body: Box::new(body),
                    right,
                })
            }
            "right" => None,
            "big" | "Big" | "bigg" | "Bigg" | "bigl" | "bigr" | "Bigl" | "Bigr" | "biggl"
            | "biggr" => {
                let d = self.parse_delim_token();
                Some(MathExpr::Symbol(d))
            }
            "text" | "textrm" | "mathrm" | "operatorname" | "mbox" | "hbox" => {
                let s = self.parse_raw_group_text();
                Some(MathExpr::Text(s))
            }
            "mathbf" | "boldsymbol" | "bm" => {
                let inner = self.parse_arg();
                Some(MathExpr::Bold(Box::new(inner)))
            }
            "mathbb" => {
                let s = self.parse_raw_group_text();
                let mapped: String = s.chars().map(map_blackboard_bold).collect();
                Some(MathExpr::Symbol(mapped))
            }
            "mathcal" | "mathscr" | "mathfrak" | "mathit" | "mathsf" | "mathtt" => {
                Some(self.parse_arg())
            }
            "hat" | "widehat" => Some(MathExpr::Accent {
                mark: "̂",
                overline: false,
                underline: false,
                body: Box::new(self.parse_arg()),
            }),
            "tilde" | "widetilde" => Some(MathExpr::Accent {
                mark: "̃",
                overline: false,
                underline: false,
                body: Box::new(self.parse_arg()),
            }),
            "vec" => Some(MathExpr::Accent {
                mark: "⃗",
                overline: false,
                underline: false,
                body: Box::new(self.parse_arg()),
            }),
            "dot" => Some(MathExpr::Accent {
                mark: "̇",
                overline: false,
                underline: false,
                body: Box::new(self.parse_arg()),
            }),
            "ddot" => Some(MathExpr::Accent {
                mark: "̈",
                overline: false,
                underline: false,
                body: Box::new(self.parse_arg()),
            }),
            "bar" | "overline" => Some(MathExpr::Accent {
                mark: "",
                overline: true,
                underline: false,
                body: Box::new(self.parse_arg()),
            }),
            "underline" => Some(MathExpr::Accent {
                mark: "",
                overline: false,
                underline: true,
                body: Box::new(self.parse_arg()),
            }),
            "begin" => {
                let env = self.parse_raw_group_text();
                Some(self.parse_environment(&env))
            }
            "end" => {
                let _ = self.parse_raw_group_text();
                None
            }
            "sum" => Some(MathExpr::BigOp {
                sym: "∑".into(),
                lower: None,
                upper: None,
            }),
            "prod" => Some(MathExpr::BigOp {
                sym: "∏".into(),
                lower: None,
                upper: None,
            }),
            "int" => Some(MathExpr::BigOp {
                sym: "∫".into(),
                lower: None,
                upper: None,
            }),
            "iint" => Some(MathExpr::BigOp {
                sym: "∬".into(),
                lower: None,
                upper: None,
            }),
            "iiint" => Some(MathExpr::BigOp {
                sym: "∭".into(),
                lower: None,
                upper: None,
            }),
            "oint" => Some(MathExpr::BigOp {
                sym: "∮".into(),
                lower: None,
                upper: None,
            }),
            "bigcup" => Some(MathExpr::BigOp {
                sym: "⋃".into(),
                lower: None,
                upper: None,
            }),
            "bigcap" => Some(MathExpr::BigOp {
                sym: "⋂".into(),
                lower: None,
                upper: None,
            }),
            "lim" | "limsup" | "liminf" | "max" | "min" | "sup" | "inf" | "arg" | "det" | "exp"
            | "log" | "ln" | "sin" | "cos" | "tan" | "cot" | "sec" | "csc" | "arcsin"
            | "arccos" | "arctan" | "sinh" | "cosh" | "tanh" | "gcd" | "deg" | "dim" | "ker"
            | "Pr" => {
                if matches!(
                    cmd,
                    "lim" | "limsup" | "liminf" | "max" | "min" | "sup" | "inf"
                ) {
                    Some(MathExpr::BigOp {
                        sym: cmd.into(),
                        lower: None,
                        upper: None,
                    })
                } else {
                    Some(MathExpr::Text(cmd.into()))
                }
            }
            "," | ";" | ":" | "!" | " " | "quad" | "qquad" => {
                let space = match cmd {
                    "!" => "",
                    "quad" => "  ",
                    "qquad" => "   ",
                    _ => " ",
                };
                Some(MathExpr::Symbol(space.into()))
            }
            "displaystyle" | "textstyle" | "scriptstyle" | "limits" | "nolimits" | "notag" => {
                Some(MathExpr::Seq(Vec::new()))
            }
            other => {
                if let Some(op) = lookup_operator(other) {
                    Some(MathExpr::Operator(op.into()))
                } else if let Some(sym) = lookup_symbol(other) {
                    Some(MathExpr::Symbol(sym.into()))
                } else {
                    Some(MathExpr::Text(other.into()))
                }
            }
        }
    }

    fn parse_environment(&mut self, env: &str) -> MathExpr {
        let mut rows: Vec<Vec<MathExpr>> = Vec::new();
        let mut cur_row: Vec<MathExpr> = Vec::new();

        loop {
            let cell = self.parse_seq_until(|t| {
                matches!(t, Tok::Amp | Tok::Newline) || matches!(t, Tok::Cmd(c) if c == "end")
            });
            let is_empty = matches!(&cell, MathExpr::Seq(v) if v.is_empty());
            match self.peek() {
                Some(Tok::Amp) => {
                    self.next();
                    cur_row.push(cell);
                }
                Some(Tok::Newline) => {
                    self.next();
                    cur_row.push(cell);
                    rows.push(std::mem::take(&mut cur_row));
                }
                Some(Tok::Cmd(c)) if c == "end" => {
                    self.next();
                    let _ = self.parse_raw_group_text();
                    if !is_empty || !cur_row.is_empty() {
                        cur_row.push(cell);
                        rows.push(cur_row);
                    }
                    break;
                }
                _ => {
                    if !is_empty || !cur_row.is_empty() {
                        cur_row.push(cell);
                        rows.push(cur_row);
                    }
                    break;
                }
            }
        }

        let (left, right) = match env {
            "pmatrix" => ("(", ")"),
            "bmatrix" => ("[", "]"),
            "Bmatrix" => ("{", "}"),
            "vmatrix" => ("|", "|"),
            "Vmatrix" => ("‖", "‖"),
            "cases" | "dcases" => ("{", ""),
            _ => ("", ""),
        };

        MathExpr::Matrix { left, right, rows }
    }
}

fn parse_latex(input: &str) -> MathExpr {
    // Very long formulas would create thousands of individual GPUI elements.
    if input.len() > 16 * 1024 {
        return MathExpr::Text(input.to_owned());
    }
    let toks = tokenize_latex(input);
    let mut parser = Parser {
        toks,
        pos: 0,
        depth: 0,
        exceeded_depth: false,
    };
    let expr = parser.parse_seq_until(|_| false);
    if parser.exceeded_depth {
        MathExpr::Text(input.to_owned())
    } else {
        expr
    }
}

fn map_blackboard_bold(ch: char) -> char {
    match ch {
        'C' => 'ℂ',
        'H' => 'ℍ',
        'N' => 'ℕ',
        'P' => 'ℙ',
        'Q' => 'ℚ',
        'R' => 'ℝ',
        'Z' => 'ℤ',
        'E' => '𝔼',
        other => other,
    }
}

fn lookup_operator(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "neq" | "ne" => "≠",
        "leq" | "le" => "≤",
        "geq" | "ge" => "≥",
        "ll" => "≪",
        "gg" => "≫",
        "approx" => "≈",
        "equiv" => "≡",
        "sim" => "∼",
        "simeq" => "≃",
        "cong" => "≅",
        "propto" => "∝",
        "pm" => "±",
        "mp" => "∓",
        "times" => "×",
        "cdot" | "centerdot" => "·",
        "div" => "÷",
        "ast" => "∗",
        "star" => "⋆",
        "circ" => "∘",
        "oplus" => "⊕",
        "otimes" => "⊗",
        "cup" => "∪",
        "cap" => "∩",
        "setminus" => "∖",
        "in" => "∈",
        "notin" => "∉",
        "ni" => "∋",
        "subset" => "⊂",
        "supset" => "⊃",
        "subseteq" => "⊆",
        "supseteq" => "⊇",
        "to" | "rightarrow" => "→",
        "leftarrow" => "←",
        "leftrightarrow" => "↔",
        "Rightarrow" | "implies" => "⇒",
        "Leftarrow" => "⇐",
        "Leftrightarrow" | "iff" => "⇔",
        "mapsto" => "↦",
        "land" | "wedge" => "∧",
        "lor" | "vee" => "∨",
        "mid" => "∣",
        "parallel" => "∥",
        "perp" => "⊥",
        _ => return None,
    })
}

fn lookup_symbol(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        // Lowercase Greek
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" | "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" | "vartheta" => "θ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" | "varpi" => "π",
        "rho" | "varrho" => "ρ",
        "sigma" | "varsigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" => "ϕ",
        "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        // Uppercase Greek
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Upsilon" => "Υ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        // Common symbols
        "infty" => "∞",
        "partial" => "∂",
        "nabla" => "∇",
        "forall" => "∀",
        "exists" => "∃",
        "nexists" => "∄",
        "emptyset" | "varnothing" => "∅",
        "neg" | "lnot" => "¬",
        "angle" => "∠",
        "degree" => "°",
        "prime" => "′",
        "ldots" | "dots" => "…",
        "cdots" => "⋯",
        "vdots" => "⋮",
        "ddots" => "⋱",
        "therefore" => "∴",
        "because" => "∵",
        "hbar" => "ℏ",
        "ell" => "ℓ",
        "Re" => "ℜ",
        "Im" => "ℑ",
        "aleph" => "ℵ",
        "{" => "{",
        "}" => "}",
        "|" => "‖",
        "%" => "%",
        "$" => "$",
        "#" => "#",
        "&" => "&",
        "_" => "_",
        "langle" => "⟨",
        "rangle" => "⟩",
        _ => return None,
    })
}

fn expr_is_tall(expr: &MathExpr) -> bool {
    match expr {
        MathExpr::Frac { .. } | MathExpr::Matrix { .. } => true,
        MathExpr::BigOp { lower: Some(_), .. } | MathExpr::BigOp { upper: Some(_), .. } => true,
        MathExpr::Seq(v) => v.iter().any(expr_is_tall),
        MathExpr::Sqrt { body, .. }
        | MathExpr::Bold(body)
        | MathExpr::Delim { body, .. }
        | MathExpr::Accent { body, .. } => expr_is_tall(body),
        MathExpr::Script { base, sub, sup } => {
            expr_is_tall(base)
                || sub.as_deref().is_some_and(expr_is_tall)
                || sup.as_deref().is_some_and(expr_is_tall)
        }
        _ => false,
    }
}

// ==================== Native GPUI Math Renderer ====================

fn render_math_expr(expr: &MathExpr, size_px: f32, display: bool) -> AnyElement {
    let math_fg = t::fg();
    let op_fg = t::amber();
    match expr {
        MathExpr::Seq(items) => h_flex()
            .items_center()
            .gap(px(1.5))
            .children(
                items
                    .iter()
                    .filter(|e| !matches!(e, MathExpr::Seq(v) if v.is_empty()))
                    .map(|e| render_math_expr(e, size_px, display)),
            )
            .into_any_element(),

        MathExpr::Ident(s) => div()
            .text_size(px(size_px))
            .line_height(px(size_px * 1.25))
            .italic()
            .text_color(math_fg)
            .child(s.clone())
            .into_any_element(),

        MathExpr::Number(s) => div()
            .text_size(px(size_px))
            .line_height(px(size_px * 1.25))
            .text_color(math_fg)
            .child(s.clone())
            .into_any_element(),

        MathExpr::Operator(s) => {
            let pad = if s == "," { 1.5 } else { 3.5 };
            div()
                .px(px(pad))
                .text_size(px(size_px))
                .line_height(px(size_px * 1.25))
                .text_color(
                    if matches!(s.as_str(), "=" | "≠" | "≤" | "≥" | "≈" | "→" | "⇒" | "⇔")
                    {
                        op_fg
                    } else {
                        t::fg2()
                    },
                )
                .child(s.clone())
                .into_any_element()
        }

        MathExpr::Symbol(s) => div()
            .text_size(px(size_px))
            .line_height(px(size_px * 1.25))
            .text_color(math_fg)
            .child(s.clone())
            .into_any_element(),

        MathExpr::Text(s) => div()
            .px(px(2.))
            .text_size(px(size_px * 0.94))
            .line_height(px(size_px * 1.25))
            .text_color(math_fg)
            .child(s.clone())
            .into_any_element(),

        MathExpr::Bold(inner) => div()
            .font_weight(FontWeight::BOLD)
            .child(render_math_expr(inner, size_px, display))
            .into_any_element(),

        MathExpr::Frac { num, den } => {
            let inner_sz = (size_px * if display { 0.86 } else { 0.78 }).max(10.0);
            v_flex()
                .px(px(3.))
                .items_center()
                .justify_center()
                .child(
                    div()
                        .px(px(3.))
                        .pb(px(1.5))
                        .child(render_math_expr(num, inner_sz, false)),
                )
                .child(div().w_full().h(px(1.)).bg(t::fg2()))
                .child(
                    div()
                        .px(px(3.))
                        .pt(px(1.5))
                        .child(render_math_expr(den, inner_sz, false)),
                )
                .into_any_element()
        }

        MathExpr::Sqrt { index, body } => {
            let tall = expr_is_tall(body);
            let rad_sz = if tall { size_px * 1.35 } else { size_px * 1.1 };
            h_flex()
                .items_center()
                .px(px(1.5))
                .when_some(index.as_deref(), |row, idx| {
                    row.child(
                        div()
                            .mb(px(size_px * 0.55))
                            .mr(px(-2.))
                            .child(render_math_expr(idx, (size_px * 0.62).max(9.0), false)),
                    )
                })
                .child(
                    div()
                        .text_size(px(rad_sz))
                        .line_height(px(rad_sz))
                        .text_color(t::fg2())
                        .child("√"),
                )
                .child(
                    div()
                        .border_t_1()
                        .border_color(t::fg2())
                        .pt(px(1.))
                        .px(px(2.5))
                        .child(render_math_expr(body, size_px, false)),
                )
                .into_any_element()
        }

        MathExpr::Script { base, sub, sup } => {
            let script_sz = (size_px * 0.72).max(9.5);
            let base_el = render_math_expr(base, size_px, display);
            let base_tall = expr_is_tall(base);
            let lift = if base_tall {
                size_px * 0.65
            } else {
                size_px * 0.42
            };
            let drop_px = if base_tall {
                size_px * 0.5
            } else {
                size_px * 0.3
            };
            match (sup.as_deref(), sub.as_deref()) {
                (Some(up), Some(dn)) => h_flex()
                    .items_center()
                    .child(base_el)
                    .child(
                        v_flex()
                            .ml(px(1.))
                            .justify_between()
                            .gap(px(1.))
                            .child(render_math_expr(up, script_sz, false))
                            .child(render_math_expr(dn, script_sz, false)),
                    )
                    .into_any_element(),
                (Some(up), None) => h_flex()
                    .items_center()
                    .child(base_el)
                    .child(
                        div()
                            .ml(px(1.))
                            .mb(px(lift))
                            .child(render_math_expr(up, script_sz, false)),
                    )
                    .into_any_element(),
                (None, Some(dn)) => h_flex()
                    .items_center()
                    .child(base_el)
                    .child(
                        div()
                            .ml(px(1.))
                            .mt(px(drop_px))
                            .child(render_math_expr(dn, script_sz, false)),
                    )
                    .into_any_element(),
                (None, None) => base_el,
            }
        }

        MathExpr::BigOp { sym, lower, upper } => {
            let is_word = sym.chars().all(|c| c.is_ascii_alphabetic());
            let op_sz = if display && !is_word {
                size_px * 1.45
            } else if !is_word {
                size_px * 1.18
            } else {
                size_px
            };
            let lim_sz = (size_px * 0.68).max(9.5);
            let sym_el = div()
                .text_size(px(op_sz))
                .line_height(px(op_sz * 1.05))
                .text_color(t::amber())
                .child(sym.clone());

            if display && (lower.is_some() || upper.is_some()) {
                v_flex()
                    .px(px(3.))
                    .items_center()
                    .justify_center()
                    .when_some(upper.as_deref(), |col, u| {
                        col.child(render_math_expr(u, lim_sz, false))
                    })
                    .child(sym_el)
                    .when_some(lower.as_deref(), |col, l| {
                        col.child(render_math_expr(l, lim_sz, false))
                    })
                    .into_any_element()
            } else {
                h_flex()
                    .px(px(2.))
                    .items_center()
                    .child(sym_el)
                    .when(lower.is_some() || upper.is_some(), |row| {
                        row.child(
                            v_flex()
                                .ml(px(1.5))
                                .when_some(upper.as_deref(), |c, u| {
                                    c.child(render_math_expr(u, lim_sz, false))
                                })
                                .when_some(lower.as_deref(), |c, l| {
                                    c.child(render_math_expr(l, lim_sz, false))
                                }),
                        )
                    })
                    .into_any_element()
            }
        }

        MathExpr::Delim { left, body, right } => {
            let tall = expr_is_tall(body);
            let delim_sz = if tall { size_px * 1.65 } else { size_px * 1.08 };
            h_flex()
                .items_center()
                .when(!left.is_empty(), |r| {
                    r.child(
                        div()
                            .text_size(px(delim_sz))
                            .line_height(px(delim_sz))
                            .font_weight(FontWeight::LIGHT)
                            .text_color(t::fg2())
                            .child(left.clone()),
                    )
                })
                .child(
                    div()
                        .px(px(1.5))
                        .child(render_math_expr(body, size_px, display)),
                )
                .when(!right.is_empty(), |r| {
                    r.child(
                        div()
                            .text_size(px(delim_sz))
                            .line_height(px(delim_sz))
                            .font_weight(FontWeight::LIGHT)
                            .text_color(t::fg2())
                            .child(right.clone()),
                    )
                })
                .into_any_element()
        }

        MathExpr::Accent {
            mark,
            overline,
            underline,
            body,
        } => {
            if *overline {
                div()
                    .border_t_1()
                    .border_color(math_fg)
                    .pt(px(1.))
                    .child(render_math_expr(body, size_px, display))
                    .into_any_element()
            } else if *underline {
                div()
                    .border_b_1()
                    .border_color(math_fg)
                    .pb(px(1.))
                    .child(render_math_expr(body, size_px, display))
                    .into_any_element()
            } else {
                let text = format!("{}{}", math_to_unicode(body), mark);
                div()
                    .text_size(px(size_px))
                    .line_height(px(size_px * 1.25))
                    .text_color(math_fg)
                    .child(text)
                    .into_any_element()
            }
        }

        MathExpr::Matrix { left, right, rows } => {
            let cell_sz = (size_px * 0.9).max(11.0);
            let delim_sz = ((rows.len().max(2) as f32) * cell_sz * 0.92).min(size_px * 3.0);
            let grid = v_flex()
                .gap(px(4.))
                .px(px(4.))
                .children(rows.iter().map(|row| {
                    h_flex()
                        .items_center()
                        .justify_center()
                        .gap(px(14.))
                        .children(
                            row.iter()
                                .map(|cell| render_math_expr(cell, cell_sz, false)),
                        )
                }));

            h_flex()
                .items_center()
                .when(!left.is_empty(), |r| {
                    r.child(
                        div()
                            .text_size(px(delim_sz))
                            .line_height(px(delim_sz))
                            .font_weight(FontWeight::LIGHT)
                            .text_color(t::fg2())
                            .child(*left),
                    )
                })
                .child(grid)
                .when(!right.is_empty(), |r| {
                    r.child(
                        div()
                            .text_size(px(delim_sz))
                            .line_height(px(delim_sz))
                            .font_weight(FontWeight::LIGHT)
                            .text_color(t::fg2())
                            .child(*right),
                    )
                })
                .into_any_element()
        }
    }
}

/// Converts a parsed `MathExpr` to clean readable Unicode text for selection, copy, and accessibility.
fn math_to_unicode(expr: &MathExpr) -> String {
    match expr {
        MathExpr::Seq(items) => items.iter().map(math_to_unicode).collect(),
        MathExpr::Ident(s) | MathExpr::Number(s) | MathExpr::Symbol(s) | MathExpr::Text(s) => {
            s.clone()
        }
        MathExpr::Operator(s) => format!(" {s} "),
        MathExpr::Bold(b) => math_to_unicode(b),
        MathExpr::Frac { num, den } => {
            format!("({})/({})", math_to_unicode(num), math_to_unicode(den))
        }
        MathExpr::Sqrt { index, body } => match index {
            Some(i) => format!("{}√({})", math_to_unicode(i), math_to_unicode(body)),
            None => format!("√({})", math_to_unicode(body)),
        },
        MathExpr::Script { base, sub, sup } => {
            let mut out = math_to_unicode(base);
            if let Some(s) = sub {
                out.push('_');
                out.push_str(&math_to_unicode(s));
            }
            if let Some(s) = sup {
                out.push('^');
                out.push_str(&math_to_unicode(s));
            }
            out
        }
        MathExpr::BigOp { sym, lower, upper } => {
            let mut out = sym.clone();
            if let Some(l) = lower {
                out.push('_');
                out.push_str(&math_to_unicode(l));
            }
            if let Some(u) = upper {
                out.push('^');
                out.push_str(&math_to_unicode(u));
            }
            out
        }
        MathExpr::Delim { left, body, right } => {
            format!("{left}{}{right}", math_to_unicode(body))
        }
        MathExpr::Accent { mark, body, .. } => format!("{}{mark}", math_to_unicode(body)),
        MathExpr::Matrix { left, right, rows } => {
            let inner: Vec<String> = rows
                .iter()
                .map(|r| r.iter().map(math_to_unicode).collect::<Vec<_>>().join(", "))
                .collect();
            format!("{left}{}{right}", inner.join("; "))
        }
    }
}

trait FluentExt: Sized {
    fn when(self, cond: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if cond { f(self) } else { self }
    }
    fn when_some<T>(self, opt: Option<T>, f: impl FnOnce(Self, T) -> Self) -> Self {
        if let Some(v) = opt { f(self, v) } else { self }
    }
}
impl<T> FluentExt for T {}

#[allow(dead_code)]
fn _keep_font_style_import(_: FontStyle) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_text_spaces_and_unbraced_arguments() {
        assert_eq!(
            math_to_unicode(&parse_latex(r"\frac12\text{ if x is positive}")),
            "(1)/(2) if x is positive"
        );
        assert_eq!(math_to_unicode(&parse_latex("a}b")), "ab");
    }

    #[test]
    fn falls_back_to_source_for_excessive_math_nesting() {
        for input in [
            "{".repeat(1024),
            r"\sqrt".repeat(1024),
            "x".repeat(17 * 1024),
        ] {
            assert_eq!(parse_latex(&input), MathExpr::Text(input));
        }
    }

    #[test]
    fn parses_quadratic_and_normal_distribution_latex() {
        let q = parse_latex(r"x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}");
        let u = math_to_unicode(&q);
        assert!(u.contains("±"));
        assert!(u.contains("√("));
        assert!(u.contains("2a"));

        let n = parse_latex(
            r"f(x) = \frac{1}{\sigma\sqrt{2\pi}} e^{-\frac{1}{2}\left(\frac{x-\mu}{\sigma}\right)^2}",
        );
        let nu = math_to_unicode(&n);
        assert!(nu.contains("σ"));
        assert!(nu.contains("π"));
        assert!(nu.contains("μ"));
        assert!(expr_is_tall(&n));
    }

    #[test]
    fn parses_big_op_and_matrix() {
        let s = parse_latex(r"\sum_{i=1}^{n} i^2 = \frac{n(n+1)(2n+1)}{6}");
        assert!(math_to_unicode(&s).contains('∑'));

        let m = parse_latex(r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}");
        assert_eq!(math_to_unicode(&m), "(a, b; c, d)");
    }

    #[test]
    fn currency_filter_ignores_plain_dollar_prose() {
        assert!(looks_like_currency("5 and "));
        assert!(!looks_like_currency(r"a \neq 0"));
        assert!(!looks_like_currency("ax^2 + bx + c = 0"));
    }
}
