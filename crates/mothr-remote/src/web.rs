//! The web app (`apps/web`): the page, and the script and WebAssembly module it loads.

use axum::extract::Path;
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use std::borrow::Cow;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::LazyLock;

include!(concat!(env!("OUT_DIR"), "/web.rs"));

const PAGE: &str = include_str!("../assets/app.html");

/// Only the app's own script runs, and it may compile its module. `blob:` frames show a PDF the
/// app holds.
const CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'unsafe-inline'; img-src 'self' data: blob:; frame-src 'self' blob:; connect-src 'self' ws: wss:; manifest-src 'self'; worker-src 'self'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'";

/// Both files, gzipped.
struct Bundle {
    js: Cow<'static, [u8]>,
    wasm: Cow<'static, [u8]>,
    /// Names this build in the files' addresses, so browsers can keep them for good.
    tag: String,
}

impl Bundle {
    fn new(js: Cow<'static, [u8]>, wasm: Cow<'static, [u8]>) -> Self {
        let mut h = DefaultHasher::new();
        (&js, &wasm).hash(&mut h);
        Self { js, wasm, tag: format!("{:016x}", h.finish()) }
    }

    /// `MOTHR_WEB_DIR` (for working on the web app) or the one built in.
    fn find() -> Option<Self> {
        if let Some(dir) = std::env::var_os("MOTHR_WEB_DIR") {
            let read = |name: &str| {
                let path = std::path::Path::new(&dir).join(name);
                std::fs::read(&path).map(Cow::Owned).map_err(|e| tracing::error!("couldn't read {}: {e}", path.display())).ok()
            };
            return Some(Self::new(read("mothr.js.gz")?, read("mothr.wasm.gz")?));
        }
        EMBEDDED.map(|(js, wasm)| Self::new(js.into(), wasm.into()))
    }
}

static BUNDLE: LazyLock<Option<Bundle>> = LazyLock::new(Bundle::find);

pub(crate) fn page() -> Response {
    page_of(BUNDLE.as_ref())
}

fn page_of(bundle: Option<&Bundle>) -> Response {
    let (note, script) = match bundle {
        Some(b) => ("Loading…", format!("<script defer src=\"/web/{0}/mothr.js\" data-wasm=\"/web/{0}/mothr.wasm\"></script>", b.tag)),
        None => ("This build of Mothr has no web app. Build it with `bun apps/web/build.ts`, then build Mothr again. The phone app works without it.", String::new()),
    };
    let body = PAGE.replace("{{NOTE}}", note).replace("{{SCRIPT}}", &script);
    ([(header::CACHE_CONTROL, "no-cache"), (header::CONTENT_SECURITY_POLICY, CSP)], Html(body)).into_response()
}

/// The files hold no secret, so they need no pairing.
pub(crate) async fn file(Path((tag, name)): Path<(String, String)>) -> Response {
    file_of(BUNDLE.as_ref(), &tag, &name)
}

fn file_of(bundle: Option<&Bundle>, tag: &str, name: &str) -> Response {
    let found = bundle.filter(|b| b.tag == tag).and_then(|b| match name {
        "mothr.js" => Some((&b.js, "text/javascript; charset=utf-8")),
        "mothr.wasm" => Some((&b.wasm, "application/wasm")),
        _ => None,
    });
    let Some((bytes, mime)) = found else { return (StatusCode::NOT_FOUND, "not found").into_response() };
    // Every browser that runs WebAssembly takes gzip.
    let headers = [(header::CONTENT_TYPE, mime), (header::CONTENT_ENCODING, "gzip"), (header::CACHE_CONTROL, "public, max-age=31536000, immutable")];
    (headers, bytes.clone()).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn text(res: Response) -> String {
        String::from_utf8(axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap()
    }

    #[tokio::test]
    async fn the_page_names_the_files_of_its_build() {
        let b = Bundle::new(Cow::Borrowed(b"js"), Cow::Borrowed(b"wasm"));
        let html = text(page_of(Some(&b))).await;
        for (name, mime, bytes) in [("mothr.js", "text/javascript; charset=utf-8", "js"), ("mothr.wasm", "application/wasm", "wasm")] {
            assert!(html.contains(&format!("\"/web/{}/{name}\"", b.tag)), "{html}");
            let res = file_of(Some(&b), &b.tag, name);
            assert_eq!(res.headers()[header::CONTENT_TYPE], mime);
            assert_eq!(res.headers()[header::CONTENT_ENCODING], "gzip");
            assert_eq!(text(res).await, bytes);
        }
        assert_eq!(file_of(Some(&b), "older", "mothr.js").status(), StatusCode::NOT_FOUND);
        assert_eq!(file_of(Some(&b), &b.tag, "../secret").status(), StatusCode::NOT_FOUND);
        assert_ne!(b.tag, Bundle::new(Cow::Borrowed(b"js"), Cow::Borrowed(b"wasm2")).tag);
    }

    #[tokio::test]
    async fn without_the_web_app_the_page_says_so() {
        let html = text(page_of(None)).await;
        assert!(html.contains("has no web app") && !html.contains("<script"), "{html}");
    }
}
