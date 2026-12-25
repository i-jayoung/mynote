//! A4, in points. Use real text with embedded font subsets, not a screenshot.
use super::document::{Document, Kind};
use krilla::{
    color::rgb,
    geom::{Point, Size, Transform},
    page::PageSettings,
    paint::Fill,
    text::{Font, TextDirection},
};
use resvg::usvg::fontdb::{Family, Query, Weight};
use std::collections::{HashMap, HashSet};

const LEFT: f32 = 56.;
const RIGHT: f32 = 539.;
const BOTTOM: f32 = 779.;

struct Fonts {
    faces: Vec<Font>,
    metrics: HashMap<(char, bool), (usize, f32)>,
}

impl Fonts {
    fn load(doc: &Document) -> anyhow::Result<Self> {
        let db = &*super::super::mermaid::FONTS;
        let mut fonts = Self {
            faces: vec![],
            metrics: HashMap::new(),
        };
        let mut regular: HashSet<_> = " 0123456789".chars().collect();
        let mut bold = HashSet::new();
        for b in &doc.blocks {
            for run in &b.runs {
                let chars = run.value.chars().filter(|ch| !ch.is_control());
                regular.extend(chars.clone());
                if run.style.bold || matches!(b.kind, Kind::Title | Kind::Heading(_)) {
                    bold.extend(chars);
                }
            }
        }
        for (is_bold, mut missing) in [(false, regular), (true, bold)] {
            let mut seen = HashSet::new();
            let preferred = [
                "Microsoft YaHei",
                "PingFang SC",
                "Noto Sans CJK SC",
                "Source Han Sans SC",
                "SimSun",
                "Songti SC",
                "Arial",
                "Segoe UI Symbol",
                "Apple Symbols",
                "DejaVu Sans",
            ];
            let ids = preferred
                .iter()
                .filter_map(|name| {
                    db.query(&Query {
                        families: &[Family::Name(name)],
                        weight: if is_bold {
                            Weight::BOLD
                        } else {
                            Weight::NORMAL
                        },
                        ..Default::default()
                    })
                })
                .chain(db.faces().filter(|_| !is_bold).map(|f| f.id));
            for id in ids {
                if missing.is_empty() {
                    break;
                }
                if !seen.insert(id) {
                    continue;
                }
                db.with_face_data(id, |bytes, index| {
                    let face = ttf_parser::Face::parse(bytes, index).ok()?;
                    let widths: Vec<_> = missing
                        .iter()
                        .filter_map(|&ch| {
                            let gid = face.glyph_index(ch)?;
                            let width =
                                face.glyph_hor_advance(gid)? as f32 / face.units_per_em() as f32;
                            Some((ch, width))
                        })
                        .collect();
                    if widths.is_empty() {
                        return None;
                    }
                    let font = Font::new(bytes.to_vec().into(), index)?;
                    for (ch, width) in widths {
                        missing.remove(&ch);
                        fonts
                            .metrics
                            .insert((ch, is_bold), (fonts.faces.len(), width));
                    }
                    fonts.faces.push(font);
                    Some(())
                });
            }
        }
        anyhow::ensure!(!fonts.faces.is_empty(), "没有找到可用于 PDF 的系统字体");
        Ok(fonts)
    }
    fn glyph(&self, ch: char, bold: bool) -> Option<(usize, f32)> {
        self.metrics
            .get(&(ch, bold))
            .or_else(|| self.metrics.get(&(ch, false)))
            .copied()
    }
}

struct Piece {
    x: f32,
    font: usize,
    value: String,
}
enum Content {
    Text(Vec<Piece>, f32, Kind),
    Image(usize),
}
struct Line {
    height: f32,
    after: f32,
    content: Content,
}

fn lines(doc: &Document, fonts: &Fonts) -> anyhow::Result<Vec<Line>> {
    let mut lines = vec![];
    for b in &doc.blocks {
        if let Some(i) = b.picture {
            lines.push(Line {
                height: doc.images[i].size().1,
                after: 12.,
                content: Content::Image(i),
            });
            continue;
        }
        let size = match b.kind {
            Kind::Title => 23.,
            Kind::Heading(level) => 19. - level as f32,
            Kind::Code => 10.,
            _ => 11.5,
        };
        let start = if matches!(b.kind, Kind::Quote | Kind::Code) {
            LEFT + 14.
        } else {
            LEFT
        };
        let height = size * 1.55;
        let mut x = start;
        let mut row: Vec<Piece> = vec![];
        let push = |lines: &mut Vec<Line>, row: &mut Vec<Piece>, after| {
            lines.push(Line {
                height,
                after,
                content: Content::Text(std::mem::take(row), size, b.kind),
            })
        };
        for run in &b.runs {
            let bold = run.style.bold || matches!(b.kind, Kind::Title | Kind::Heading(_));
            let text = run.value.replace('\t', "    ");
            for word in text.split_inclusive(|ch: char| !ch.is_ascii_alphanumeric()) {
                let width = word
                    .chars()
                    .filter_map(|ch| fonts.glyph(ch, bold))
                    .map(|(_, w)| w * size)
                    .sum::<f32>();
                if x > start
                    && word.starts_with(|ch: char| ch.is_ascii_alphanumeric())
                    && x + width > RIGHT
                    && width <= RIGHT - start
                {
                    push(&mut lines, &mut row, 0.);
                    x = start;
                }
                for ch in word.chars() {
                    if ch == '\n' {
                        push(&mut lines, &mut row, 0.);
                        x = start;
                        continue;
                    }
                    if ch.is_control()
                        || matches!(ch, '\u{fe0f}' | '\u{fe0e}' | '\u{200b}' | '\u{200d}')
                    {
                        continue;
                    }
                    let Some((font, w)) = fonts.glyph(ch, bold) else {
                        anyhow::bail!("系统缺少字符 U+{:04X} 的字体，请尝试 Word 格式", ch as u32);
                    };
                    if x + w * size > RIGHT {
                        push(&mut lines, &mut row, 0.);
                        x = start;
                        if ch == ' ' {
                            continue;
                        }
                    }
                    if let Some(piece) = row.last_mut().filter(|p| p.font == font) {
                        piece.value.push(ch);
                    } else {
                        row.push(Piece {
                            x,
                            font,
                            value: ch.to_string(),
                        });
                    }
                    x += size * w;
                }
            }
        }
        push(
            &mut lines,
            &mut row,
            if b.kind == Kind::Row { 2. } else { 9. },
        );
    }
    Ok(lines)
}

pub(super) fn write(doc: &Document) -> anyhow::Result<Vec<u8>> {
    let fonts = Fonts::load(doc)?;
    let rows = lines(doc, &fonts)?;
    let mut pdf = krilla::Document::new();
    let mut next = 0;
    let mut number = 0;
    let color = |r, g, b| {
        Some(Fill {
            paint: rgb::Color::new(r, g, b).into(),
            ..Default::default()
        })
    };
    while next < rows.len() {
        let mut page = pdf.start_page_with(PageSettings::from_wh(595., 842.).unwrap());
        let mut s = page.surface();
        let mut y = 52.;
        number += 1;
        for line in &rows[next..] {
            let min = if matches!(line.content, Content::Text(_, _, Kind::Heading(_))) {
                25.
            } else {
                0.
            };
            if y + line.height + min > BOTTOM {
                break;
            }
            match &line.content {
                Content::Text(pieces, size, kind) => {
                    s.set_fill(match kind {
                        Kind::Title | Kind::Heading(_) => color(22, 33, 51),
                        Kind::Quote | Kind::Code => color(75, 97, 120),
                        _ => color(40, 48, 60),
                    });
                    for p in pieces {
                        s.draw_text(
                            Point::from_xy(p.x, y + size),
                            fonts.faces[p.font].clone(),
                            *size,
                            &p.value,
                            false,
                            TextDirection::Auto,
                        );
                    }
                }
                Content::Image(i) => {
                    let image = &doc.images[*i];
                    let (w, h) = image.size();
                    s.push_transform(&Transform::from_translate((595. - w) / 2., y));
                    s.draw_image(image.image.clone(), Size::from_wh(w, h).unwrap());
                    s.pop();
                }
            }
            next += 1;
            y += line.height + line.after;
        }
        if let Some((idx, _)) = fonts.glyph('0', false) {
            s.set_fill(color(110, 120, 134));
            s.draw_text(
                Point::from_xy(LEFT, 811.),
                fonts.faces[idx].clone(),
                9.,
                &number.to_string(),
                false,
                TextDirection::Auto,
            );
        }
        s.finish();
        page.finish();
    }
    pdf.finish()
        .map_err(|_| anyhow::anyhow!("PDF 生成失败，请检查字体或图片"))
}
