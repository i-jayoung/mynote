//! Keep Markdown emphasis visible even when the system substitutes an upright
//! CJK font. Shape upright once, then slant only the selected glyphs at atlas
//! creation. Line breaks, caret positions and the underlying text stay native.
mod platform;
pub use platform::application;

use gpui::{
    Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, Hsla, LineLayout,
    MissingGlyphSink, Pixels, PlatformTextSystem, RenderGlyphParams, Result, Size,
    TextRenderingMode,
};
use std::{borrow::Cow, sync::Arc};

pub const FAMILY: &str = ".MyNoteMarkdown";
struct MarkdownFonts(Arc<dyn PlatformTextSystem>);

// The desktop backends use dense font indices and OpenType glyph indices.
// Reserve high bits locally so normal and italic never share atlas entries.
const EMPHASIS: usize = 1 << (usize::BITS - 1);
const SLANT: u32 = 1 << 31;
fn native(id: FontId) -> FontId {
    FontId(id.0 & !EMPHASIS)
}

impl PlatformTextSystem for MarkdownFonts {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.0.add_fonts(fonts)
    }
    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
        self.0.set_missing_glyph_sink(sink)
    }
    fn all_font_names(&self) -> Vec<String> {
        self.0.all_font_names()
    }
    fn prewarm_fonts(&self, ids: &[FontId]) {
        self.0
            .prewarm_fonts(&ids.iter().copied().map(native).collect::<Vec<_>>())
    }
    fn font_metrics(&self, id: FontId) -> FontMetrics {
        self.0.font_metrics(native(id))
    }
    fn typographic_bounds(&self, id: FontId, g: GlyphId) -> Result<Bounds<f32>> {
        self.0.typographic_bounds(native(id), GlyphId(g.0 & !SLANT))
    }
    fn advance(&self, id: FontId, g: GlyphId) -> Result<Size<f32>> {
        self.0.advance(native(id), GlyphId(g.0 & !SLANT))
    }
    fn glyph_for_char(&self, id: FontId, c: char) -> Option<GlyphId> {
        self.0.glyph_for_char(native(id), c)
    }
    fn recommended_rendering_mode(&self, id: FontId, size: Pixels) -> TextRenderingMode {
        self.0.recommended_rendering_mode(native(id), size)
    }
    fn glyph_dilation_for_color(&self, c: Hsla) -> u8 {
        self.0.glyph_dilation_for_color(c)
    }

    fn font_id(&self, font: &Font) -> Result<FontId> {
        if font.family.as_ref() != FAMILY {
            return self.0.font_id(font);
        }
        let mut f = font.clone();
        f.family = ".SystemUIFont".into();
        let emphasis = f.style == gpui::FontStyle::Italic;
        if emphasis {
            f.style = gpui::FontStyle::Normal;
        }
        let id = self.0.font_id(&f)?;
        Ok(if emphasis {
            FontId(id.0 | EMPHASIS)
        } else {
            id
        })
    }

    fn layout_line(&self, text: &str, size: Pixels, runs: &[FontRun]) -> LineLayout {
        if !runs.iter().any(|r| r.font_id.0 & EMPHASIS != 0) {
            return self.0.layout_line(text, size, runs);
        }
        // Native shaping can merge runs and choose different fallback fonts.
        // Use source byte indices, including for glyphs in visual (RTL) order.
        let mut ranges = Vec::new();
        let mut offset = 0;
        let fonts: Vec<_> = runs
            .iter()
            .map(|r| {
                let end = offset + r.len;
                if r.font_id.0 & EMPHASIS != 0 {
                    ranges.push(offset..end);
                }
                offset = end;
                FontRun {
                    font_id: native(r.font_id),
                    len: r.len,
                }
            })
            .collect();
        let mut line = self.0.layout_line(text, size, &fonts);
        for run in &mut line.runs {
            let mut glyphs = std::mem::take(&mut run.glyphs).into_vec();
            for glyph in &mut glyphs {
                let i = ranges.partition_point(|r| r.end <= glyph.index);
                if !glyph.is_emoji && ranges.get(i).is_some_and(|r| r.contains(&glyph.index)) {
                    glyph.id.0 |= SLANT;
                }
            }
            run.glyphs = gpui::ShapedGlyphs::from_vec(glyphs);
        }
        line
    }

    fn glyph_raster_bounds(&self, p: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        if p.glyph_id.0 & SLANT == 0 {
            return self.0.glyph_raster_bounds(p);
        }
        let mut b = self.0.glyph_raster_bounds(&upright(p))?;
        if b.size.width.0 > 0 {
            let pad = padding(b.size.height);
            b.origin.x -= pad;
            b.size.width += pad + pad;
        }
        Ok(b)
    }

    fn rasterize_glyph(
        &self,
        p: &RenderGlyphParams,
        mut b: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        if p.glyph_id.0 & SLANT == 0 {
            return self.0.rasterize_glyph(p, b);
        }
        let pad = padding(b.size.height);
        b.origin.x += pad;
        b.size.width -= pad + pad;
        let (size, data) = self.0.rasterize_glyph(&upright(p), b)?;
        shear(size, &data, pad)
    }
}

fn upright(p: &RenderGlyphParams) -> RenderGlyphParams {
    let mut params = p.clone();
    params.glyph_id.0 &= !SLANT;
    params
}

// About 12 degrees, centered on the bitmap. The extra pixel covers
// subpixel positioning on macOS. No change to the glyph advance.
const SLOPE: f32 = 0.21;
fn padding(height: DevicePixels) -> DevicePixels {
    DevicePixels((height.0 as f32 * SLOPE * 0.5).ceil() as i32)
}

fn shear(
    mut size: Size<DevicePixels>,
    data: &[u8],
    pad: DevicePixels,
) -> Result<(Size<DevicePixels>, Vec<u8>)> {
    let w = size.width.0 as usize;
    let h = size.height.0 as usize;
    anyhow::ensure!(
        w > 0 && h > 0 && data.len().is_multiple_of(w * h),
        "invalid glyph bitmap"
    );
    let channels = data.len() / (w * h);
    anyhow::ensure!(matches!(channels, 1 | 4), "unsupported glyph format");
    let dst_w = w + 2 * pad.0 as usize;
    let mut out = vec![0; dst_w * h * channels];
    for (y, row) in data.chunks_exact(w * channels).enumerate() {
        let x = pad.0 as f32 + ((h - 1) as f32 * 0.5 - y as f32) * SLOPE;
        let start = (y * dst_w + x.floor() as usize) * channels;
        let fraction = (x.fract() * 256.).round() as u16;
        for (i, &value) in row.iter().enumerate() {
            let right = ((value as u16 * fraction + 128) >> 8) as u8;
            out[start + i] += value - right;
            out[start + i + channels] = right;
        }
    }
    size.width += pad + pad;
    Ok((size, out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{NoopTextSystem, font, px};

    #[test]
    fn emphasis_survives_a_font_with_no_italic_face() {
        // GPUI's test backend resolves every style to the same upright face.
        let sys = MarkdownFonts(Arc::new(NoopTextSystem::new()));
        let normal = sys.font_id(&font(FAMILY)).unwrap();
        let italic = sys.font_id(&font(FAMILY).bold().italic()).unwrap();
        let runs = [
            FontRun {
                font_id: normal,
                len: 3,
            },
            FontRun {
                font_id: italic,
                len: "中A🙂".len(),
            },
            FontRun {
                font_id: normal,
                len: 3,
            },
        ];
        let line = sys.layout_line("前中A🙂后", px(16.), &runs);
        let marked: Vec<_> = line
            .runs
            .iter()
            .flat_map(|run| run.glyphs.iter())
            .filter(|g| g.id.0 & SLANT != 0)
            .map(|g| g.index)
            .collect();
        assert_eq!(marked, [3, 6]);
    }

    #[test]
    fn shear_keeps_ink_inside_the_bitmap_for_grayscale_and_subpixel_text() {
        for channels in [1, 4] {
            for h in 1..=64 {
                let size = gpui::size(DevicePixels(3), DevicePixels(h));
                let data = vec![255; 3 * h as usize * channels];
                let (result, ink) = shear(size, &data, padding(size.height)).unwrap();
                let row = result.width.0 as usize * channels;
                assert_eq!(ink.len(), row * h as usize);
                for line in ink.chunks_exact(row) {
                    assert_eq!(
                        line.iter().map(|&v| v as usize).sum::<usize>(),
                        3 * channels * 255
                    );
                }
                if h > 10 {
                    assert!(
                        ink[..row].iter().position(|&v| v > 0)
                            > ink[ink.len() - row..].iter().position(|&v| v > 0)
                    );
                }
            }
        }
    }
}
