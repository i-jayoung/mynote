//! A minimal editable WordprocessingML package, without macros or external relationships.
use super::document::{Document, Kind};
use std::io::{Cursor, Write};
use zip::{ZipWriter, write::SimpleFileOptions};

const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

fn text(xml: &mut String, value: &str) {
    xml.push_str("<w:t xml:space=\"preserve\">");
    for ch in value.chars() {
        match ch {
            '&' => xml.push_str("&amp;"),
            '<' => xml.push_str("&lt;"),
            '>' => xml.push_str("&gt;"),
            '\n' => xml.push_str("</w:t><w:br/><w:t xml:space=\"preserve\">"),
            '\t' => xml.push_str("</w:t><w:tab/><w:t xml:space=\"preserve\">"),
            '\u{0}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => {}
            _ => xml.push(ch),
        }
    }
    xml.push_str("</w:t>");
}

pub(super) fn write(doc: &Document) -> anyhow::Result<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let mut add = |path: &str, data: &[u8]| -> anyhow::Result<()> {
        zip.start_file(
            path,
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )?;
        zip.write_all(data)?;
        Ok(())
    };
    add("[Content_Types].xml",br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Default Extension="png" ContentType="image/png"/>
<Default Extension="jpeg" ContentType="image/jpeg"/>
<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#)?;
    add("_rels/.rels",format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="word/document.xml"/></Relationships>"#).as_bytes())?;
    let mut rels = format!(r#"<Relationships xmlns="{PKG}">"#);
    for (i, image) in doc.images.iter().enumerate() {
        let path = format!("media/image{i}.{}", image.ext);
        add(&format!("word/{path}"), &image.bytes)?;
        rels.push_str(&format!(
            r#"<Relationship Id="img{i}" Type="{REL}/image" Target="{path}"/>"#
        ));
    }
    rels.push_str("</Relationships>");
    add("word/_rels/document.xml.rels", rels.as_bytes())?;
    let mut xml = format!(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="{REL}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><w:body>"#
    );
    for (num, b) in doc.blocks.iter().enumerate() {
        if let Some(i) = b.picture {
            let (w, h) = doc.images[i].size();
            let (x, y) = ((w * 12700.) as u32, (h * 12700.) as u32);
            xml.push_str(&format!(r#"<w:p><w:r><w:drawing><wp:inline>
<wp:extent cx="{x}" cy="{y}"/><wp:docPr id="{num}" name="Image {num}"/>
<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic>
<pic:nvPicPr><pic:cNvPr id="0" name="Image"/><pic:cNvPicPr/></pic:nvPicPr>
<pic:blipFill><a:blip r:embed="img{i}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
<pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{x}" cy="{y}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr>
</pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#));
            continue;
        }
        let heading = matches!(b.kind, Kind::Heading(_) | Kind::Title);
        let sz = match b.kind {
            Kind::Title => 44,
            Kind::Heading(d) => 36 - 2 * d,
            Kind::Code => 20,
            _ => 23,
        };
        xml.push_str("<w:p><w:pPr>");
        if heading {
            xml.push_str("<w:keepNext/>");
        }
        if b.kind == Kind::Code {
            xml.push_str(r#"<w:shd w:fill="F2F4F7"/>"#);
        }
        let before = if heading { 160 } else { 0 };
        xml.push_str(&format!(
            r#"<w:spacing w:before="{before}" w:after="120" w:line="330" w:lineRule="auto"/>"#
        ));
        if matches!(b.kind, Kind::Quote | Kind::Code) {
            xml.push_str(r#"<w:ind w:left="300"/>"#);
        }
        if let Kind::Heading(level) = b.kind {
            xml.push_str(&format!(r#"<w:outlineLvl w:val="{}"/>"#, level - 1));
        }
        xml.push_str("</w:pPr>");
        for r in &b.runs {
            let font = if r.style.mono { "Consolas" } else { "Calibri" };
            xml.push_str(&format!(r#"<w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="Microsoft YaHei"/>"#));
            if heading || r.style.bold {
                xml.push_str("<w:b/>");
            }
            if r.style.italic {
                xml.push_str("<w:i/>");
            }
            if r.style.strike {
                xml.push_str("<w:strike/>");
            }
            let color = if b.kind == Kind::Quote {
                "526579"
            } else {
                "202735"
            };
            xml.push_str(&format!(
                r#"<w:color w:val="{color}"/><w:sz w:val="{sz}"/></w:rPr>"#
            ));
            text(&mut xml, &r.value);
            xml.push_str("</w:r>");
        }
        xml.push_str("</w:p>");
    }
    xml.push_str(r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1080" w:right="1080" w:bottom="1080" w:left="1080" w:header="540" w:footer="540" w:gutter="0"/></w:sectPr></w:body></w:document>"#);
    add("word/document.xml", xml.as_bytes())?;
    Ok(zip.finish()?.into_inner())
}
