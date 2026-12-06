//! Documents and decks as one self-contained HTML file: styles inline, pictures as data URIs.

use crate::md;
use crate::slides::Deck;
use base64::Engine;
use pulldown_cmark::{CowStr, Event, Parser, Tag};
use std::path::Path;

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

pub fn mime_for(path: &Path) -> &'static str {
    match mothr_core::extension(path).as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// A local picture as a `data:` URI; `None` for web addresses, missing files or big pictures.
fn data_uri(base: &Path, src: &str) -> Option<String> {
    if src.contains("://") || src.starts_with("data:") {
        return None;
    }
    let src = src.split(['?', '#']).next().unwrap_or(src);
    let path = if Path::new(src).is_absolute() { src.into() } else { base.join(src) };
    if std::fs::metadata(&path).ok()?.len() > 8 * 1024 * 1024 {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    Some(format!("data:{};base64,{}", mime_for(&path), base64::engine::general_purpose::STANDARD.encode(bytes)))
}

/// Markdown as an HTML fragment. Pictures next to the file are embedded; `<script>` is shown as
/// text rather than kept.
pub fn fragment(markdown: &str, base: &Path) -> String {
    let events = Parser::new_ext(markdown, md::options()).map(|ev| match ev {
        Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
            let dest = data_uri(base, &dest_url).map(CowStr::from).unwrap_or(dest_url);
            Event::Start(Tag::Image { link_type, dest_url: dest, title, id })
        }
        Event::Html(h) | Event::InlineHtml(h) if h.to_ascii_lowercase().contains("<script") => Event::Text(h),
        other => other,
    });
    let mut out = String::new();
    pulldown_cmark::html::push_html(&mut out, events);
    out
}

const DOC_CSS: &str = r#":root{color-scheme:light dark;--bg:#fff;--fg:#1c1c1f;--muted:#6b6b76;--line:#e4e4e8;--code:#f4f4f6;--accent:#6d4ee0}
@media(prefers-color-scheme:dark){:root{--bg:#141416;--fg:#e8e8ec;--muted:#9a9aa6;--line:#2c2c32;--code:#1e1e22;--accent:#a592f5}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:16px/1.65 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif}
article{max-width:740px;margin:0 auto;padding:48px 24px 96px}
h1,h2,h3,h4{line-height:1.25;margin:1.8em 0 .5em}h1{font-size:2em;margin-top:0}h2{font-size:1.5em;border-bottom:1px solid var(--line);padding-bottom:.25em}h3{font-size:1.2em}
p,ul,ol,pre,blockquote,table{margin:0 0 1em}a{color:var(--accent)}img{max-width:100%;height:auto;border-radius:6px}
code{font:.9em ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;background:var(--code);padding:.15em .35em;border-radius:4px}
pre{background:var(--code);padding:14px 16px;border-radius:8px;overflow:auto}pre code{background:none;padding:0}
blockquote{border-left:3px solid var(--line);padding-left:16px;color:var(--muted);margin-left:0}
table{border-collapse:collapse;width:100%}th,td{border:1px solid var(--line);padding:6px 10px;text-align:left}th{background:var(--code)}hr{border:0;border-top:1px solid var(--line);margin:2em 0}
@media print{:root{--bg:#fff;--fg:#000}article{max-width:none;padding:0}}"#;

/// A document as a page.
pub fn document(markdown: &str, base: &Path, title: &str) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>{DOC_CSS}</style></head><body><article>\n{}</article></body></html>\n",
        escape(title),
        fragment(markdown, base)
    )
}

const DECK_CSS: &str = r#":root{--bg:#0e0e10;--fg:#f2f2f5;--muted:#a3a3ad;--code:#1c1c20;--accent:#a592f5}
*{box-sizing:border-box}html,body{margin:0;height:100%;background:#000;color:var(--fg);font-family:system-ui,-apple-system,"Segoe UI",Roboto,sans-serif;overflow:hidden}
.stage{position:fixed;inset:0;display:flex;align-items:center;justify-content:center}
.slide{display:none;width:min(100vw,calc(100vh*16/9));aspect-ratio:16/9;background:var(--bg);padding:5.5% 7%;font-size:min(2.1vw,3.7vh);line-height:1.45;overflow:hidden;flex-direction:column;justify-content:flex-start}
.slide.on{display:flex}.slide.cover{justify-content:center}
.slide h1{font-size:2.3em;line-height:1.1;margin:0 0 .35em}.slide h2{font-size:1.7em;line-height:1.15;margin:0 0 .6em}.slide h3{font-size:1.25em;margin:.4em 0}
.slide p{margin:0 0 .7em}.slide ul,.slide ol{margin:0 0 .7em;padding-left:1.2em}.slide li{margin:.25em 0}.slide a{color:var(--accent)}
.slide pre{background:var(--code);padding:.6em .9em;border-radius:.4em;font-size:.72em;overflow:hidden}.slide code{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}
.slide img{max-width:100%;max-height:60%;object-fit:contain}.slide blockquote{margin:0 0 .7em;padding-left:.8em;border-left:.15em solid var(--accent);color:var(--muted)}
.slide table{border-collapse:collapse}.slide th,.slide td{border:1px solid #33333a;padding:.2em .6em}
.slide.cover h1{font-size:3em}.slide.cover p{color:var(--muted);font-size:1.2em}
.bar{position:fixed;left:0;right:0;bottom:0;height:3px;background:#222}.bar i{display:block;height:100%;background:var(--accent);width:0}
.count{position:fixed;right:14px;bottom:10px;font:12px system-ui;color:var(--muted)}
@media print{@page{size:13.333in 7.5in;margin:0}html,body{overflow:visible;height:auto}.stage{position:static;display:block}.slide{display:flex!important;width:13.333in;height:7.5in;aspect-ratio:auto;font-size:21pt;break-after:page}.bar,.count{display:none}}"#;

const DECK_JS: &str = r#"(function(){var s=[].slice.call(document.querySelectorAll('.slide')),i=0,c=document.getElementById('c'),b=document.querySelector('.bar i');
function go(n){i=Math.max(0,Math.min(s.length-1,n));s.forEach(function(e,k){e.classList.toggle('on',k===i)});c.textContent=(i+1)+' / '+s.length;b.style.width=((i+1)/s.length*100)+'%';location.hash=i+1}
document.addEventListener('keydown',function(e){if(['ArrowRight','ArrowDown','PageDown',' ','Enter'].indexOf(e.key)>=0){go(i+1);e.preventDefault()}else if(['ArrowLeft','ArrowUp','PageUp','Backspace'].indexOf(e.key)>=0){go(i-1);e.preventDefault()}else if(e.key==='Home')go(0);else if(e.key==='End')go(s.length-1)});
document.addEventListener('click',function(e){if(e.target.closest('a'))return;go(e.clientX<innerWidth/3?i-1:i+1)});
go((parseInt(location.hash.slice(1))||1)-1)})();"#;

/// A deck as a page that pages with the arrow keys or a click; printing it gives one slide per page.
pub fn deck(deck: &Deck, base: &Path) -> String {
    let mut body = String::new();
    for s in &deck.slides {
        body.push_str(&format!("<section class=\"slide{}\">\n{}</section>\n", if s.is_title_slide() { " cover" } else { "" }, fragment(&s.markdown, base)));
    }
    format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>{DECK_CSS}</style></head><body><div class=\"stage\">\n{body}</div><div class=\"bar\"><i></i></div><div class=\"count\" id=\"c\"></div><script>{DECK_JS}</script></body></html>\n",
        escape(&deck.title)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_embed_local_pictures_and_defang_scripts() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("p.png"), b"\x89PNG").unwrap();
        let html = document("# Hi\n\n![p](p.png)\n\n![web](https://x.y/a.png)\n\n<script>alert(1)</script>\n", dir.path(), "A & B");
        assert!(html.contains("<title>A &amp; B</title>"));
        assert!(html.contains("src=\"data:image/png;base64,"));
        assert!(html.contains("src=\"https://x.y/a.png\""));
        assert!(!html.contains("<script>alert"));
        assert!(html.contains("&lt;script&gt;alert(1)"));
    }

    #[test]
    fn decks_have_one_section_per_slide() {
        let d = crate::slides::parse_deck("# Cover\n\n---\n\n## Two\n- a\n- b\n");
        let html = deck(&d, Path::new("."));
        assert_eq!(html.matches("<section").count(), 2);
        assert!(html.contains("slide cover"));
        assert!(html.contains("ArrowRight"));
    }
}
