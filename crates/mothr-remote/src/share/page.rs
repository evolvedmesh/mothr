//! The pages a visitor of a shared link sees around the file. They work without scripts.

use mothr_artifacts::html::escape;
use mothr_core::{ArtifactKind, SharedPage, size_label};

/// What our own pages may do: be read.
pub const POLICY: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src 'self'; frame-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

/// What the shared file may do in its frame. `sandbox` gives it an origin of its own, so what a
/// page's scripts do stays in it. Browsers refuse to show a PDF in a sandbox; a PDF runs in
/// their viewer.
pub fn view_policy(kind: ArtifactKind, mime: &str) -> &'static str {
    match kind {
        ArtifactKind::Html => "sandbox allow-scripts allow-forms allow-modals allow-popups allow-popups-to-escape-sandbox; frame-ancestors 'self'",
        // The slideshow's own script turns its pages.
        ArtifactKind::Slides => "default-src 'none'; style-src 'unsafe-inline'; img-src data: https:; script-src 'unsafe-inline'; sandbox allow-scripts allow-popups allow-popups-to-escape-sandbox; frame-ancestors 'self'",
        _ if mime == "application/pdf" => "frame-ancestors 'self'",
        _ => "default-src 'none'; style-src 'unsafe-inline'; img-src data: https:; sandbox allow-popups allow-popups-to-escape-sandbox; frame-ancestors 'self'",
    }
}

const CSS: &str = r#":root{color-scheme:light dark;--bg:#f7f7f8;--card:#fff;--fg:#1c1c1f;--muted:#6b6b76;--line:#e2e2e6;--on:#fff}
@media(prefers-color-scheme:dark){:root{--bg:#0f0f11;--card:#17171a;--fg:#ececf0;--muted:#9a9aa6;--line:#2a2a30;--on:#141416}}
*{box-sizing:border-box}html,body{margin:0;height:100%}body{display:flex;flex-direction:column;background:var(--bg);color:var(--fg);font:15px/1.5 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif}
header{display:flex;flex-wrap:wrap;gap:8px 16px;align-items:center;padding:10px 16px;border-bottom:1px solid var(--line);background:var(--card)}
header div{flex:1 1 220px;min-width:0}h1{font-size:15px;font-weight:600;margin:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}small{color:var(--muted);font-size:12.5px}
nav{display:flex;flex-wrap:wrap;gap:6px}nav a{padding:6px 11px;border:1px solid var(--line);border-radius:7px;color:var(--fg);text-decoration:none;font-size:13.5px}nav a:hover{background:var(--bg)}
iframe{flex:1;width:100%;border:0;background:#fff}iframe.own{background:var(--bg)}.picture{flex:1;min-height:0;display:flex;align-items:center;justify-content:center;padding:24px;overflow:auto}.picture img{max-width:100%;max-height:100%;object-fit:contain}
main{margin:auto;padding:32px 24px;width:100%;max-width:400px}main h1{font-size:20px;white-space:normal;margin:0 0 6px}main p{margin:0 0 18px;color:var(--muted)}
input{width:100%;font:inherit;padding:10px 12px;border:1px solid var(--line);border-radius:8px;background:var(--card);color:var(--fg)}button,main a{display:block;width:100%;margin-top:10px;font:inherit;font-weight:500;text-align:center;padding:10px 12px;border:0;border-radius:8px;background:var(--fg);color:var(--on);text-decoration:none;cursor:pointer}
:focus-visible{outline:2px solid #7c5cf0;outline-offset:2px}.wrong{color:#c9372c}@media(prefers-color-scheme:dark){.wrong{color:#ff8f85}}"#;

fn shell(title: &str, body: &str) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"robots\" content=\"noindex,nofollow\"><title>{}</title><style>{CSS}</style></head><body>{body}</body></html>\n",
        escape(title)
    )
}

/// The page of a share: what it is, its downloads, and the file.
pub fn page(token: &str, page: &SharedPage) -> String {
    let title = escape(&page.title);
    let about = format!("{} · {}", page.kind.label(), page.updated_at.format("%-d %B %Y"));
    let Some(view) = &page.view else {
        let files: String = page.downloads.iter().enumerate().map(|(i, f)| format!("<a href=\"/s/{token}/file/{i}\">Download · {}</a>", size_label(f.size))).collect();
        let name = page.downloads.first().map(|f| escape(&f.name)).unwrap_or_default();
        return shell(&page.title, &format!("<main><h1>{title}</h1><p>{name}<br>{about}</p>{files}</main>"));
    };
    let downloads: String = page
        .downloads
        .iter()
        .enumerate()
        .map(|(i, f)| format!("<a href=\"/s/{token}/file/{i}\" title=\"{} · {}\">{}</a>", escape(&f.name), size_label(f.size), if page.downloads.len() == 1 { "Download".to_string() } else { escape(&f.label) }))
        .collect();
    let nav = if downloads.is_empty() { String::new() } else { format!("<nav aria-label=\"Downloads\">{downloads}</nav>") };
    let shown = if super::is_picture(page.kind, &view.mime) {
        format!("<div class=\"picture\"><img src=\"/s/{token}/view\" alt=\"{title}\"></div>")
    } else {
        let (class, sandbox) = match page.kind {
            ArtifactKind::Html => ("", " sandbox=\"allow-scripts allow-forms allow-modals allow-popups allow-popups-to-escape-sandbox\""),
            ArtifactKind::Slides => ("own", " sandbox=\"allow-scripts allow-popups allow-popups-to-escape-sandbox\""),
            _ if view.mime == "application/pdf" => ("", ""),
            _ => ("own", " sandbox=\"allow-popups allow-popups-to-escape-sandbox\""),
        };
        format!("<iframe class=\"{class}\" src=\"/s/{token}/view\" title=\"{title}\"{sandbox}></iframe>")
    };
    shell(&page.title, &format!("<header><div><h1>{title}</h1><small>{about}</small></div>{nav}</header>{shown}"))
}

/// Asks for the password. It says nothing about what is behind it.
pub fn password(token: &str, wrong: Option<&str>) -> String {
    let note = wrong.map(|w| format!("<p class=\"wrong\" role=\"alert\">{}</p>", escape(w))).unwrap_or_default();
    shell(
        "Password needed",
        &format!("<main><h1>This file has a password</h1><p>Whoever sent you the link has it.</p>{note}<form method=\"post\" action=\"/s/{token}\"><input type=\"password\" name=\"password\" aria-label=\"Password\" placeholder=\"Password\" maxlength=\"200\" required autofocus><button>Open</button></form></main>"),
    )
}

pub fn message(title: &str, text: &str) -> String {
    shell(title, &format!("<main><h1>{}</h1><p>{}</p></main>", escape(title), escape(text)))
}
