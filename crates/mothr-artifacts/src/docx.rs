//! A Markdown document as a Word file (.docx), written straight to its Open XML parts.
//! Headings, lists, links, code, quotes and tables map to Word styles; pictures become their alt text.

use crate::md::{self, Block, Span};
use crate::zipfile;

pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() && c != '\t' && c != '\n' => {}
            c => out.push(c),
        }
    }
    out
}

struct Build {
    body: String,
    links: Vec<String>,
    /// Each ordered list gets its own number so it starts again at its first item.
    nums: Vec<u64>,
}

fn run(span: &Span, forced_bold: bool, b: &mut Build) -> String {
    let text = if span.image.is_some() { format!("[image: {}]", span.text) } else { span.text.clone() };
    let mut pr = String::new();
    if span.code {
        pr.push_str("<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/>");
    }
    if span.bold || forced_bold {
        pr.push_str("<w:b/>");
    }
    if span.italic || span.image.is_some() {
        pr.push_str("<w:i/>");
    }
    if span.strike {
        pr.push_str("<w:strike/>");
    }
    if span.link.is_some() {
        pr.push_str("<w:color w:val=\"4B38BF\"/><w:u w:val=\"single\"/>");
    }
    let mut inner = String::new();
    for (i, part) in text.split('\n').enumerate() {
        if i > 0 {
            inner.push_str("<w:br/>");
        }
        if !part.is_empty() {
            inner.push_str(&format!("<w:t xml:space=\"preserve\">{}</w:t>", xml_escape(part)));
        }
    }
    let r = format!("<w:r><w:rPr>{pr}</w:rPr>{inner}</w:r>");
    match &span.link {
        Some(url) if url.contains("://") || url.starts_with("mailto:") => {
            b.links.push(url.clone());
            format!("<w:hyperlink r:id=\"rIdL{}\">{r}</w:hyperlink>", b.links.len())
        }
        _ => r,
    }
}

fn para(b: &mut Build, spans: &[Span], ppr: &str, bold: bool) {
    let runs: String = spans.iter().map(|s| run(s, bold, b)).collect();
    b.body.push_str(&format!("<w:p><w:pPr>{ppr}</w:pPr>{runs}</w:p>"));
}

fn blocks(b: &mut Build, items: &[Block], style: Option<&str>, indent: u32) {
    let pstyle = |s: &str| format!("<w:pStyle w:val=\"{s}\"/>");
    let base = style.map(pstyle).unwrap_or_default();
    let ind = if indent > 0 { format!("<w:ind w:left=\"{}\"/>", indent * 360) } else { String::new() };
    for block in items {
        match block {
            Block::Heading(l, s) => para(b, s, &pstyle(&format!("Heading{}", (*l).clamp(1, 6))), false),
            Block::Para(s) => para(b, s, &format!("{base}{ind}"), false),
            Block::Image { alt, .. } => para(b, &[Span { text: alt.clone(), image: Some(String::new()), ..Default::default() }], &format!("{base}{ind}"), false),
            Block::Rule => b.body.push_str("<w:p><w:pPr><w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"1\" w:color=\"C8C8CE\"/></w:pBdr></w:pPr></w:p>"),
            Block::Quote(inner) => blocks(b, inner, Some("Quote"), indent),
            Block::Code { text, .. } => {
                for line in text.lines() {
                    para(b, &[Span { text: line.replace('\t', "    "), code: true, ..Default::default() }], &format!("{}{ind}", pstyle("Code")), false);
                }
            }
            Block::List { ordered, start, items } => list(b, *ordered, *start, items, 0, indent),
            Block::Table { head, rows } => table(b, head, rows),
        }
    }
}

fn list(b: &mut Build, ordered: bool, start: u64, items: &[Vec<Block>], level: u32, indent: u32) {
    let num = if ordered {
        b.nums.push(start);
        b.nums.len() as u32 + 1 // numId 1 is the bullet list
    } else {
        1
    };
    for item in items {
        for (i, block) in item.iter().enumerate() {
            match block {
                Block::Para(s) if i == 0 => para(b, s, &format!("<w:pStyle w:val=\"ListParagraph\"/><w:numPr><w:ilvl w:val=\"{}\"/><w:numId w:val=\"{num}\"/></w:numPr>", level.min(5)), false),
                Block::List { ordered, start, items } => list(b, *ordered, *start, items, level + 1, indent),
                other => blocks(b, std::slice::from_ref(other), None, indent + level + 1),
            }
        }
    }
}

fn table(b: &mut Build, head: &[Vec<Span>], rows: &[Vec<Vec<Span>>]) {
    let cols = head.len().max(rows.iter().map(Vec::len).max().unwrap_or(0)).max(1);
    let w = 9000 / cols;
    b.body.push_str("<w:tbl><w:tblPr><w:tblStyle w:val=\"TableGrid\"/><w:tblW w:w=\"5000\" w:type=\"pct\"/><w:tblBorders>");
    for side in ["top", "left", "bottom", "right", "insideH", "insideV"] {
        b.body.push_str(&format!("<w:{side} w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"C8C8CE\"/>"));
    }
    b.body.push_str("</w:tblBorders></w:tblPr><w:tblGrid>");
    for _ in 0..cols {
        b.body.push_str(&format!("<w:gridCol w:w=\"{w}\"/>"));
    }
    b.body.push_str("</w:tblGrid>");
    let emit = |b: &mut Build, cells: &[Vec<Span>], is_head: bool| {
        b.body.push_str(if is_head { "<w:tr><w:trPr><w:tblHeader/></w:trPr>" } else { "<w:tr>" });
        for c in 0..cols {
            let shade = if is_head { "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F4F4F6\"/>" } else { "" };
            b.body.push_str(&format!("<w:tc><w:tcPr><w:tcW w:w=\"{w}\" w:type=\"dxa\"/>{shade}</w:tcPr>"));
            para(b, cells.get(c).map_or(&[][..], |c| c.as_slice()), "<w:spacing w:before=\"40\" w:after=\"40\"/>", is_head);
            b.body.push_str("</w:tc>");
        }
        b.body.push_str("</w:tr>");
    };
    if !head.is_empty() {
        emit(b, head, true);
    }
    for r in rows {
        emit(b, r, false);
    }
    b.body.push_str("</w:tbl><w:p/>");
}

const NS: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";

fn styles() -> String {
    let mut s = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:styles {NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:cs=\"Calibri\"/><w:sz w:val=\"22\"/><w:lang w:val=\"en-US\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"140\" w:line=\"300\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults>");
    s.push_str("<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style>");
    for (i, size) in [40, 32, 28, 25, 23, 22].iter().enumerate() {
        let n = i + 1;
        s.push_str(&format!(
            "<w:style w:type=\"paragraph\" w:styleId=\"Heading{n}\"><w:name w:val=\"heading {n}\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before=\"{}\" w:after=\"100\"/><w:outlineLvl w:val=\"{i}\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"{size}\"/></w:rPr></w:style>",
            if n == 1 { 240 } else { 280 }
        ));
    }
    s.push_str("<w:style w:type=\"paragraph\" w:styleId=\"ListParagraph\"><w:name w:val=\"List Paragraph\"/><w:basedOn w:val=\"Normal\"/><w:qFormat/><w:pPr><w:spacing w:after=\"60\"/><w:contextualSpacing/></w:pPr></w:style>");
    s.push_str("<w:style w:type=\"paragraph\" w:styleId=\"Quote\"><w:name w:val=\"Quote\"/><w:basedOn w:val=\"Normal\"/><w:qFormat/><w:pPr><w:pBdr><w:left w:val=\"single\" w:sz=\"18\" w:space=\"8\" w:color=\"C8C8CE\"/></w:pBdr><w:ind w:left=\"360\"/></w:pPr><w:rPr><w:color w:val=\"6B6B76\"/></w:rPr></w:style>");
    s.push_str("<w:style w:type=\"paragraph\" w:styleId=\"Code\"><w:name w:val=\"Code\"/><w:basedOn w:val=\"Normal\"/><w:qFormat/><w:pPr><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F4F4F6\"/><w:spacing w:after=\"0\" w:line=\"250\" w:lineRule=\"auto\"/></w:pPr><w:rPr><w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/><w:sz w:val=\"19\"/></w:rPr></w:style>");
    s.push_str("<w:style w:type=\"table\" w:styleId=\"TableGrid\"><w:name w:val=\"Table Grid\"/><w:tblPr><w:tblCellMar><w:left w:w=\"100\" w:type=\"dxa\"/><w:right w:w=\"100\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr></w:style>");
    s.push_str("</w:styles>");
    s
}

fn numbering(starts: &[u64]) -> String {
    let mut s = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:numbering {NS}>");
    for (id, (fmt, text)) in [("bullet", "\u{2022}"), ("decimal", "%1.")].iter().enumerate() {
        s.push_str(&format!("<w:abstractNum w:abstractNumId=\"{id}\"><w:multiLevelType w:val=\"hybridMultilevel\"/>"));
        for lvl in 0..6 {
            let text = if *fmt == "decimal" { format!("%{}.", lvl + 1) } else { text.to_string() };
            let hang = 360;
            s.push_str(&format!(
                "<w:lvl w:ilvl=\"{lvl}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{fmt}\"/><w:lvlText w:val=\"{text}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{}\" w:hanging=\"{hang}\"/></w:pPr></w:lvl>",
                (lvl + 1) * 540
            ));
        }
        s.push_str("</w:abstractNum>");
    }
    s.push_str("<w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num>");
    for (i, start) in starts.iter().enumerate() {
        s.push_str(&format!("<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"1\"/><w:lvlOverride w:ilvl=\"0\"><w:startOverride w:val=\"{start}\"/></w:lvlOverride></w:num>", i + 2));
    }
    s.push_str("</w:numbering>");
    s
}

pub fn document(markdown: &str, title: &str) -> anyhow::Result<Vec<u8>> {
    let mut b = Build { body: String::new(), links: vec![], nums: vec![] };
    blocks(&mut b, &md::parse(markdown), None, 0);
    let doc = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:document {NS}><w:body>{}<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1304\" w:right=\"1304\" w:bottom=\"1304\" w:left=\"1304\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>",
        b.body
    );
    let mut rels = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering\" Target=\"numbering.xml\"/>");
    for (i, url) in b.links.iter().enumerate() {
        rels.push_str(&format!("<Relationship Id=\"rIdL{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink\" Target=\"{}\" TargetMode=\"External\"/>", i + 1, xml_escape(url)));
    }
    rels.push_str("</Relationships>");
    zipfile::build(&[
        ("[Content_Types].xml", "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/><Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/><Override PartName=\"/word/numbering.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml\"/><Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/></Types>".to_string()),
        ("_rels/.rels", "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/></Relationships>".to_string()),
        ("docProps/core.xml", format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{}</dc:title></cp:coreProperties>", xml_escape(title))),
        ("word/document.xml", doc),
        ("word/styles.xml", styles()),
        ("word/numbering.xml", numbering(&b.nums)),
        ("word/_rels/document.xml.rels", rels),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_zip_with_the_word_parts() {
        let bytes = document("# Hi & bye\n\nText with **bold** and a [link](https://x.y).\n\n1. a\n2. b\n\n- x\n  - y\n\n> q\n\n```\ncode\n```\n\n| A | B |\n|--|--|\n| 1 | 2 |\n", "Hi").unwrap();
        let names = zipfile::names(&bytes).unwrap();
        for part in ["[Content_Types].xml", "word/document.xml", "word/styles.xml", "word/numbering.xml", "_rels/.rels"] {
            assert!(names.iter().any(|n| n == part), "{part} missing from {names:?}");
        }
        let doc = zipfile::read(&bytes, "word/document.xml").unwrap();
        assert!(doc.contains("Heading1") && doc.contains("Hi &amp; bye") && doc.contains("w:hyperlink") && doc.contains("<w:tbl>"));
        assert!(doc.contains("w:numId w:val=\"2\""));
    }
}
