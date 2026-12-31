//! The public server for shared files, over real HTTP: what it hands out, to whom, and that
//! nothing else is there.

use mothr_core::{ArtifactKind, ShareSource, SharedFile, SharedPage};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Source {
    pages: Mutex<Vec<(String, SharedPage)>>,
    opens: AtomicUsize,
    guesses: AtomicUsize,
}

impl ShareSource for Source {
    fn page(&self, token: &str) -> Option<SharedPage> {
        self.pages.lock().iter().find(|(t, _)| t == token).map(|(_, p)| p.clone())
    }
    fn check_password(&self, _: &str, password: &str) -> bool {
        self.guesses.fetch_add(1, Ordering::SeqCst);
        password == "open sesame"
    }
    fn opened(&self, _: &str) {
        self.opens.fetch_add(1, Ordering::SeqCst);
    }
}

struct Served {
    base: String,
    source: Arc<Source>,
    _dir: tempdir::Dir,
}

mod tempdir {
    pub struct Dir(pub std::path::PathBuf);
    impl Dir {
        pub fn new() -> Self {
            let p = std::env::temp_dir().join(format!("mothr-share-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

async fn serve() -> Served {
    let dir = tempdir::Dir::new();
    let file = |name: &str, mime: &str, text: &str| {
        let path = dir.0.join(name);
        std::fs::write(&path, text).unwrap();
        SharedFile { label: "PDF".into(), name: name.into(), mime: mime.into(), path, size: text.len() as u64 }
    };
    let page = |id: &str, title: &str, kind, view, downloads, unlock: Option<&str>| SharedPage { id: id.into(), title: title.into(), kind, view, downloads, unlock: unlock.map(str::to_string), updated_at: chrono::Utc::now() };
    let html = file("view.html", "text/html; charset=utf-8", "<h1>Hello</h1><script>1</script>");
    let pages = vec![
        ("tok-open".to_string(), page("1", "Q3 <plan>", ArtifactKind::Html, Some(html.clone()), vec![file("plan.pdf", "application/pdf", "%PDF-1")], None)),
        ("tok-lock".to_string(), page("2", "Salaries", ArtifactKind::Document, Some(html), vec![], Some("unlocked-value"))),
        ("tok-xlsx".to_string(), page("3", "Sheet", ArtifactKind::Other, None, vec![file("a.xlsx", "application/octet-stream", "PK")], None)),
    ];
    let source = Arc::new(Source { pages: Mutex::new(pages), opens: AtomicUsize::new(0), guesses: AtomicUsize::new(0) });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = mothr_remote::share::router(source.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    Served { base, source, _dir: dir }
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).no_proxy().build().unwrap()
}

#[tokio::test]
async fn a_link_shows_the_file_and_its_downloads() {
    let s = serve().await;
    let res = client().get(format!("{}/s/tok-open", s.base)).send().await.unwrap();
    assert_eq!(res.status(), 200);
    let h = res.headers().clone();
    assert!(h["content-security-policy"].to_str().unwrap().starts_with("default-src 'none'"));
    assert_eq!((h["cache-control"].to_str().unwrap(), h["referrer-policy"].to_str().unwrap(), h["x-frame-options"].to_str().unwrap()), ("private, no-store", "no-referrer", "DENY"));
    assert!(h["x-robots-tag"].to_str().unwrap().contains("noindex"));
    let text = res.text().await.unwrap();
    assert!(text.contains("Q3 &lt;plan&gt;") && !text.contains("<plan>"), "{text}");
    assert!(text.contains("src=\"/s/tok-open/view\"") && text.contains("sandbox=\"allow-scripts"));
    // The page alone (a chat app's preview) doesn't count as opening it.
    assert_eq!(s.source.opens.load(Ordering::SeqCst), 0);

    let view = client().get(format!("{}/s/tok-open/view", s.base)).send().await.unwrap();
    let policy = view.headers()["content-security-policy"].to_str().unwrap().to_string();
    assert!(policy.starts_with("sandbox allow-scripts") && !policy.contains("allow-same-origin"));
    assert_eq!(view.headers()["x-frame-options"], "SAMEORIGIN");
    assert!(view.text().await.unwrap().contains("<h1>Hello</h1>"));
    assert_eq!(s.source.opens.load(Ordering::SeqCst), 1);

    let file = client().get(format!("{}/s/tok-open/file/0", s.base)).send().await.unwrap();
    assert!(file.headers()["content-disposition"].to_str().unwrap().starts_with("attachment; filename=\"plan.pdf\""));
    assert_eq!(file.headers()["content-length"], "6");
    assert_eq!(file.bytes().await.unwrap().as_ref(), b"%PDF-1");

    // A file browsers can't show is offered to download.
    let sheet = client().get(format!("{}/s/tok-xlsx", s.base)).send().await.unwrap().text().await.unwrap();
    assert!(sheet.contains("/s/tok-xlsx/file/0") && !sheet.contains("<iframe"));
}

#[tokio::test]
async fn nothing_else_is_there() {
    let s = serve().await;
    for path in ["/", "/s", "/s/", "/s/nope", "/s/nope/view", "/s/tok-open/file/1", "/s/tok-open/file/../view/x", "/s/tok-open/../../etc/passwd", "/api/snapshot", "/api/hello", "/api/join", "/api/command", "/api/ws", "/manifest.webmanifest", "/s/tok-xlsx/view"] {
        let res = client().get(format!("{}{path}", s.base)).send().await.unwrap();
        assert_eq!(res.status(), 404, "{path}");
        assert!(res.text().await.unwrap().contains("This link doesn't work"), "{path}");
    }
    assert!(client().get(format!("{}/robots.txt", s.base)).send().await.unwrap().text().await.unwrap().contains("Disallow: /"));
    // Ended: gone at once.
    s.source.pages.lock().clear();
    assert_eq!(client().get(format!("{}/s/tok-open/view", s.base)).send().await.unwrap().status(), 404);
}

#[tokio::test]
async fn a_password_guards_everything_behind_it() {
    let s = serve().await;
    let c = client();
    let url = format!("{}/s/tok-lock", s.base);
    let asks = c.get(&url).send().await.unwrap().text().await.unwrap();
    assert!(asks.contains("type=\"password\"") && !asks.contains("Salaries"));
    assert_eq!(c.get(format!("{url}/view")).send().await.unwrap().status(), 404);
    assert_eq!(c.get(format!("{url}/view")).header("cookie", "mothr_share=guess").send().await.unwrap().status(), 404);

    let form = |p: &str| c.post(&url).header("content-type", "application/x-www-form-urlencoded").body(format!("password={p}"));
    let wrong = form("nope").send().await.unwrap();
    assert_eq!(wrong.status(), 401);
    assert!(wrong.headers().get("set-cookie").is_none());

    let right = form("open+sesame").send().await.unwrap();
    assert_eq!((right.status().as_u16(), right.headers()["location"].to_str().unwrap()), (303, "/s/tok-lock"));
    let set = right.headers()["set-cookie"].to_str().unwrap().to_string();
    for part in ["Path=/s/tok-lock", "HttpOnly", "Secure", "SameSite=Lax"] {
        assert!(set.contains(part), "{set}");
    }
    let cookie = set.split(';').next().unwrap().to_string();
    assert!(c.get(&url).header("cookie", &cookie).send().await.unwrap().text().await.unwrap().contains("Salaries"));
    assert_eq!(c.get(format!("{url}/view")).header("cookie", &cookie).send().await.unwrap().status(), 200);
}

#[tokio::test]
async fn guessing_passwords_is_slowed_down() {
    let s = serve().await;
    let c = client();
    let url = format!("{}/s/tok-lock", s.base);
    let guess = |p: &'static str| c.post(&url).body(format!("password={p}")).send();
    // At once: one is checked, the others are turned away without a look.
    let all = futures::future::join_all((0..8).map(|_| guess("nope"))).await;
    let turned_away = all.iter().filter(|r| r.as_ref().unwrap().status() == 429).count();
    assert_eq!((turned_away, s.source.guesses.load(Ordering::SeqCst)), (7, 1));
    for _ in 0..4 {
        assert_eq!(guess("nope").await.unwrap().status(), 401);
    }
    let sixth = guess("open+sesame").await.unwrap();
    assert_eq!(sixth.status(), 429);
    assert!(sixth.headers().contains_key("retry-after"));
    assert_eq!(s.source.guesses.load(Ordering::SeqCst), 5);
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    assert_eq!(guess("open+sesame").await.unwrap().status(), 303);
}
