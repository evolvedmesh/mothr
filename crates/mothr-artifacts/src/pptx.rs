//! A deck as a PowerPoint file (.pptx), written straight to its Open XML parts: one slide per
//! slide, a title and the body as text. Tables become lines of text; speaker notes and pictures
//! are not carried over.

use crate::docx::xml_escape;
use crate::md::{self, Block, Span};
use crate::slides::{Deck, Slide};
use crate::zipfile;

const NS: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>";

struct Paras {
    xml: String,
    links: Vec<String>,
    lines: usize,
}

fn runs(spans: &[Span], size: u32, bold: bool, italic: bool, color: &str, p: &mut Paras) -> String {
    let mut out = String::new();
    for s in spans {
        let text = if s.image.is_some() { format!("[image: {}]", s.text) } else { s.text.clone() };
        for (i, part) in text.split('\n').enumerate() {
            if i > 0 {
                out.push_str("<a:br/>");
            }
            if part.is_empty() {
                continue;
            }
            let c = if s.link.is_some() { "4B38BF" } else { color };
            let b = if bold || s.bold { " b=\"1\"" } else { "" };
            let it = if italic || s.italic || s.image.is_some() { " i=\"1\"" } else { "" };
            let u = if s.link.is_some() { " u=\"sng\"" } else { "" };
            let mono = if s.code { "<a:latin typeface=\"Consolas\"/><a:cs typeface=\"Consolas\"/>" } else { "" };
            let link = match &s.link {
                Some(url) if url.contains("://") => {
                    p.links.push(url.clone());
                    format!("<a:hlinkClick r:id=\"rIdL{}\"/>", p.links.len())
                }
                _ => String::new(),
            };
            out.push_str(&format!(
                "<a:r><a:rPr lang=\"en-US\" sz=\"{size}\"{b}{it}{u} dirty=\"0\"><a:solidFill><a:srgbClr val=\"{c}\"/></a:solidFill>{mono}{link}</a:rPr><a:t>{}</a:t></a:r>",
                xml_escape(part)
            ));
        }
    }
    out
}

fn para(p: &mut Paras, spans: &[Span], size: u32, bold: bool, italic: bool, color: &str, ppr: &str) {
    let r = runs(spans, size, bold, italic, color, p);
    p.xml.push_str(&format!("<a:p>{ppr}{r}<a:endParaRPr lang=\"en-US\" sz=\"{size}\"/></a:p>"));
    p.lines += 1;
}

const NO_BULLET: &str = "<a:pPr marL=\"0\" indent=\"0\"><a:spcBef><a:spcPts val=\"600\"/></a:spcBef><a:buNone/></a:pPr>";

fn body(p: &mut Paras, items: &[Block], size: u32, level: usize, quote: bool) {
    for b in items {
        match b {
            Block::Para(s) => para(p, s, size, false, quote, if quote { "6B6B76" } else { "1C1C1F" }, NO_BULLET),
            Block::Heading(_, s) => para(p, s, size + 200, true, false, "1C1C1F", NO_BULLET),
            Block::Image { alt, .. } => para(p, &[Span { text: alt.clone(), image: Some(String::new()), ..Default::default() }], size, false, true, "6B6B76", NO_BULLET),
            Block::Quote(inner) => body(p, inner, size, level, true),
            Block::Rule => {}
            Block::Code { text, .. } => {
                for line in text.lines() {
                    para(p, &[Span { text: line.replace('\t', "    "), code: true, ..Default::default() }], size.saturating_sub(300).max(1000), false, false, "5A2E8C", "<a:pPr marL=\"0\" indent=\"0\"><a:spcBef><a:spcPts val=\"0\"/></a:spcBef><a:buNone/></a:pPr>");
                }
            }
            Block::List { ordered, start, items } => {
                for item in items {
                    for (i, ib) in item.iter().enumerate() {
                        match ib {
                            Block::Para(s) if i == 0 => {
                                let marl = 342900 + level * 342900;
                                let bullet = if *ordered { format!("<a:buFont typeface=\"+mj-lt\"/><a:buAutoNum type=\"arabicPeriod\" startAt=\"{start}\"/>") } else { "<a:buFont typeface=\"Arial\"/><a:buChar char=\"&#8226;\"/>".to_string() };
                                let ppr = format!("<a:pPr marL=\"{marl}\" indent=\"-342900\" lvl=\"{}\"><a:spcBef><a:spcPts val=\"600\"/></a:spcBef>{bullet}</a:pPr>", level.min(8));
                                para(p, s, size, false, false, "1C1C1F", &ppr);
                            }
                            Block::List { .. } => body(p, std::slice::from_ref(ib), size, level + 1, false),
                            other => body(p, std::slice::from_ref(other), size, level + 1, false),
                        }
                    }
                }
            }
            Block::Table { head, rows } => {
                let line = |cells: &[Vec<Span>]| cells.iter().map(|c| md::plain(c)).collect::<Vec<_>>().join("   |   ");
                para(p, &[Span { text: line(head), bold: true, ..Default::default() }], size.saturating_sub(200), false, false, "1C1C1F", NO_BULLET);
                for r in rows {
                    para(p, &[Span { text: line(r), ..Default::default() }], size.saturating_sub(200), false, false, "1C1C1F", NO_BULLET);
                }
            }
        }
    }
}

fn shape(id: u32, name: &str, (x, y, w, h): (i64, i64, i64, i64), anchor: &str, paras: &str) -> String {
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{name}\"/><p:cNvSpPr txBox=\"1\"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"{x}\" y=\"{y}\"/><a:ext cx=\"{w}\" cy=\"{h}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/></p:spPr><p:txBody><a:bodyPr wrap=\"square\" lIns=\"0\" rIns=\"0\" anchor=\"{anchor}\"><a:normAutofit/></a:bodyPr><a:lstStyle/>{paras}</p:txBody></p:sp>"
    )
}

/// The slide's XML and the hyperlinks it uses.
fn slide_xml(slide: &Slide) -> (String, Vec<String>) {
    let cover = slide.is_title_slide();
    // The first heading is the title; the rest is the body.
    let title_at = slide.blocks.iter().position(|b| matches!(b, Block::Heading(..)));
    let mut rest: Vec<Block> = slide.blocks.clone();
    let title = title_at.map(|i| rest.remove(i));
    let mut links = Paras { xml: String::new(), links: vec![], lines: 0 };
    let mut shapes = String::new();
    if let Some(Block::Heading(_, spans)) = &title {
        let (size, anchor, frame) = if cover { (5000, "b", (914400, 1500000, 10363200, 1700000)) } else { (3200, "b", (609600, 340000, 10972800, 1000000)) };
        let mut t = Paras { xml: String::new(), links: vec![], lines: 0 };
        let ppr = format!("<a:pPr algn=\"{}\"><a:buNone/></a:pPr>", if cover { "ctr" } else { "l" });
        para(&mut t, spans, size, true, false, "1C1C1F", &ppr);
        links.links.extend(t.links);
        shapes.push_str(&shape(2, "Title", frame, anchor, &t.xml));
    }
    if !rest.is_empty() {
        let mut b = Paras { xml: String::new(), links: links.links.clone(), lines: 0 };
        let probe = {
            let mut p = Paras { xml: String::new(), links: vec![], lines: 0 };
            body(&mut p, &rest, 2400, 0, false);
            p.lines
        };
        let size = match probe {
            0..=7 => 2400,
            8..=11 => 2000,
            12..=15 => 1800,
            _ => 1500,
        };
        body(&mut b, &rest, size, 0, false);
        let frame = if cover { (914400, 3400000, 10363200, 1800000) } else { (609600, 1500000, 10972800, 4800000) };
        let xml = if cover { b.xml.replace("<a:pPr marL=\"0\" indent=\"0\">", "<a:pPr marL=\"0\" indent=\"0\" algn=\"ctr\">") } else { b.xml };
        shapes.push_str(&shape(3, "Content", frame, "t", &xml));
        links.links = b.links;
    }
    let xml = format!(
        "{XML}<p:sld {NS}><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>{shapes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"
    );
    (xml, links.links)
}

const THEME: &str = "<a:theme xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" name=\"Mothr\"><a:themeElements><a:clrScheme name=\"Mothr\"><a:dk1><a:srgbClr val=\"1C1C1F\"/></a:dk1><a:lt1><a:srgbClr val=\"FFFFFF\"/></a:lt1><a:dk2><a:srgbClr val=\"44444C\"/></a:dk2><a:lt2><a:srgbClr val=\"F4F4F6\"/></a:lt2><a:accent1><a:srgbClr val=\"6D4EE0\"/></a:accent1><a:accent2><a:srgbClr val=\"3B82F6\"/></a:accent2><a:accent3><a:srgbClr val=\"10B981\"/></a:accent3><a:accent4><a:srgbClr val=\"F59E0B\"/></a:accent4><a:accent5><a:srgbClr val=\"EF4444\"/></a:accent5><a:accent6><a:srgbClr val=\"6B6B76\"/></a:accent6><a:hlink><a:srgbClr val=\"4B38BF\"/></a:hlink><a:folHlink><a:srgbClr val=\"6D4EE0\"/></a:folHlink></a:clrScheme><a:fontScheme name=\"Mothr\"><a:majorFont><a:latin typeface=\"Calibri\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:majorFont><a:minorFont><a:latin typeface=\"Calibri\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:minorFont></a:fontScheme><a:fmtScheme name=\"Mothr\"><a:fillStyleLst><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:fillStyleLst><a:lnStyleLst><a:ln w=\"6350\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln><a:ln w=\"12700\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln><a:ln w=\"19050\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln></a:lnStyleLst><a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst><a:bgFillStyleLst><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>";

fn master() -> String {
    format!(
        "{XML}<p:sldMaster {NS}><p:cSld><p:bg><p:bgRef idx=\"1001\"><a:schemeClr val=\"bg1\"/></p:bgRef></p:bg><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr></p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/><p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rId1\"/></p:sldLayoutIdLst><p:txStyles><p:titleStyle><a:lvl1pPr><a:defRPr sz=\"3200\" b=\"1\"/></a:lvl1pPr></p:titleStyle><p:bodyStyle><a:lvl1pPr><a:defRPr sz=\"2400\"/></a:lvl1pPr></p:bodyStyle><p:otherStyle><a:lvl1pPr><a:defRPr sz=\"1800\"/></a:lvl1pPr></p:otherStyle></p:txStyles></p:sldMaster>"
    )
}

fn layout() -> String {
    format!("{XML}<p:sldLayout {NS} type=\"blank\" preserve=\"1\"><p:cSld name=\"Blank\"><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>")
}

fn rels(items: &[(String, &str, String, bool)]) -> String {
    let mut s = format!("{XML}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
    for (id, kind, target, external) in items {
        s.push_str(&format!("<Relationship Id=\"{id}\" Type=\"{REL}/{kind}\" Target=\"{}\"{}/>", xml_escape(target), if *external { " TargetMode=\"External\"" } else { "" }));
    }
    s.push_str("</Relationships>");
    s
}

pub fn deck(deck: &Deck) -> anyhow::Result<Vec<u8>> {
    let slides: Vec<&Slide> = deck.slides.iter().collect();
    let mut parts: Vec<(String, String)> = vec![];
    let mut types = format!("{XML}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/ppt/presentation.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml\"/><Override PartName=\"/ppt/slideMasters/slideMaster1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml\"/><Override PartName=\"/ppt/slideLayouts/slideLayout1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml\"/><Override PartName=\"/ppt/theme/theme1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\"/><Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>");
    let mut sld_ids = String::new();
    let mut pres_rels = vec![("rId1".to_string(), "slideMaster", "slideMasters/slideMaster1.xml".to_string(), false)];
    for (i, s) in slides.iter().enumerate() {
        let n = i + 1;
        let (xml, links) = slide_xml(s);
        let mut r = vec![("rId1".to_string(), "slideLayout", "../slideLayouts/slideLayout1.xml".to_string(), false)];
        for (k, url) in links.into_iter().enumerate() {
            r.push((format!("rIdL{}", k + 1), "hyperlink", url, true));
        }
        parts.push((format!("ppt/slides/slide{n}.xml"), xml));
        parts.push((format!("ppt/slides/_rels/slide{n}.xml.rels"), rels(&r)));
        types.push_str(&format!("<Override PartName=\"/ppt/slides/slide{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slide+xml\"/>"));
        pres_rels.push((format!("rId{}", n + 1), "slide", format!("slides/slide{n}.xml"), false));
        sld_ids.push_str(&format!("<p:sldId id=\"{}\" r:id=\"rId{}\"/>", 255 + n, n + 1));
    }
    pres_rels.push((format!("rId{}", slides.len() + 2), "theme", "theme/theme1.xml".to_string(), false));
    types.push_str("</Types>");
    let presentation = format!("{XML}<p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/></p:sldMasterIdLst><p:sldIdLst>{sld_ids}</p:sldIdLst><p:sldSz cx=\"12192000\" cy=\"6858000\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/></p:presentation>");
    let mut all: Vec<(String, String)> = vec![
        ("[Content_Types].xml".into(), types),
        ("_rels/.rels".into(), format!("{XML}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{REL}/officeDocument\" Target=\"ppt/presentation.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/></Relationships>")),
        ("docProps/core.xml".into(), format!("{XML}<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{}</dc:title></cp:coreProperties>", xml_escape(&deck.title))),
        ("ppt/presentation.xml".into(), presentation),
        ("ppt/_rels/presentation.xml.rels".into(), rels(&pres_rels)),
        ("ppt/slideMasters/slideMaster1.xml".into(), master()),
        ("ppt/slideMasters/_rels/slideMaster1.xml.rels".into(), rels(&[("rId1".into(), "slideLayout", "../slideLayouts/slideLayout1.xml".into(), false), ("rId2".into(), "theme", "../theme/theme1.xml".into(), false)])),
        ("ppt/slideLayouts/slideLayout1.xml".into(), layout()),
        ("ppt/slideLayouts/_rels/slideLayout1.xml.rels".into(), rels(&[("rId1".into(), "slideMaster", "../slideMasters/slideMaster1.xml".into(), false)])),
        ("ppt/theme/theme1.xml".into(), format!("{XML}{THEME}")),
    ];
    all.extend(parts);
    let refs: Vec<(&str, String)> = all.iter().map(|(n, b)| (n.as_str(), b.clone())).collect();
    zipfile::build(&refs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_zip_with_a_part_per_slide() {
        let d = crate::slides::parse_deck("# Cover & more\nA subtitle\n---\n## Points\n- one\n  - nested\n- [two](https://x.y)\n\n1. a\n2. b\n\n```\ncode\n```\n---\n## Table\n| A | B |\n|--|--|\n| 1 | 2 |\n");
        let bytes = deck(&d).unwrap();
        let names = zipfile::names(&bytes).unwrap();
        for part in ["[Content_Types].xml", "ppt/presentation.xml", "ppt/slides/slide1.xml", "ppt/slides/slide3.xml", "ppt/slideMasters/slideMaster1.xml", "ppt/theme/theme1.xml"] {
            assert!(names.iter().any(|n| n == part), "{part} missing from {names:?}");
        }
        assert!(!names.iter().any(|n| n == "ppt/slides/slide4.xml"));
        assert!(zipfile::read(&bytes, "ppt/slides/slide1.xml").unwrap().contains("Cover &amp; more"));
        let two = zipfile::read(&bytes, "ppt/slides/slide2.xml").unwrap();
        assert!(two.contains("buChar") && two.contains("buAutoNum") && two.contains("hlinkClick"));
        assert!(zipfile::read(&bytes, "ppt/slides/_rels/slide2.xml.rels").unwrap().contains("https://x.y"));
        assert_eq!(zipfile::read(&bytes, "ppt/presentation.xml").unwrap().matches("<p:sldId ").count(), 3);
    }
}
