//! What an agent makes for the user (a document, a slide deck, a page, a picture): the file it
//! shows in the side panel, and the entry that records it in the chat.

use crate::{data_dir, Entry, SessionId};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Largest file that can be shown as an artifact.
pub const MAX_ARTIFACT_BYTES: u64 = 25 * 1024 * 1024;
/// Largest file whose earlier states are kept.
const MAX_SNAPSHOT_BYTES: u64 = 2 * 1024 * 1024;
/// What can be shown: the file types an agent writes as a deliverable.
const SHOWABLE: &[&str] = &["md", "markdown", "mdx", "txt", "html", "htm", "xhtml", "svg", "png", "jpg", "jpeg", "gif", "webp", "pdf", "docx", "pptx", "xlsx", "odt", "odp", "ods", "rtf", "csv", "tsv"];
/// How many earlier states of one artifact are kept.
const MAX_VERSIONS: usize = 30;

/// How the panel shows an artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    /// Markdown text: a README, a report, notes.
    Document,
    /// Markdown with `---` between slides.
    Slides,
    /// A web page (one HTML file).
    Html,
    /// A picture: PNG, JPEG, GIF, WebP or SVG.
    Image,
    /// A page on the web that the agent published (a Claude artifact or design): opened in
    /// Mothr's web window, never copied to disk.
    Link,
    /// Anything else (a PDF, a spreadsheet): offered as a file.
    #[serde(other)]
    Other,
}

impl ArtifactKind {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "document" | "doc" | "markdown" | "md" | "text" | "report" => Self::Document,
            "slides" | "presentation" | "deck" => Self::Slides,
            "html" | "page" | "web" | "webpage" => Self::Html,
            "image" | "picture" | "svg" | "diagram" => Self::Image,
            "link" | "url" => Self::Link,
            "other" | "file" => Self::Other,
            _ => return None,
        })
    }

    /// What the panel and its cards call it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Document => "Document",
            Self::Slides => "Slides",
            Self::Html => "Web page",
            Self::Image => "Image",
            Self::Link => "Link",
            Self::Other => "File",
        }
    }

    /// The kind a file is by its name and, for Markdown, its front matter.
    pub fn infer(path: &Path, head: &str) -> Self {
        match extension(path).as_str() {
            "md" | "markdown" | "mdx" | "txt" => {
                if front_matter_flag(head) {
                    Self::Slides
                } else {
                    Self::Document
                }
            }
            "html" | "htm" | "xhtml" => Self::Html,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" => Self::Image,
            _ => Self::Other,
        }
    }

    /// The formats an artifact of this kind can be exported as, the most useful first.
    pub fn formats(self) -> &'static [ArtifactFormat] {
        use ArtifactFormat::*;
        match self {
            Self::Document => &[Pdf, Docx, Html, Source],
            Self::Slides => &[Pdf, Pptx, Html, Source],
            Self::Html => &[Source, Pdf],
            Self::Image | Self::Other => &[Source],
            Self::Link => &[],
        }
    }

    /// The file extension a new file of this kind gets.
    fn new_extension(self) -> &'static str {
        match self {
            Self::Document | Self::Slides => "md",
            Self::Html => "html",
            Self::Image => "svg",
            Self::Link | Self::Other => "txt",
        }
    }
}

/// A file an artifact can be exported as (`mothr-artifacts` makes them).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactFormat {
    /// The file itself (Markdown, HTML, a picture…).
    Source,
    /// One HTML file with styles and pictures inside.
    Html,
    Pdf,
    Docx,
    Pptx,
}

impl ArtifactFormat {
    pub fn id(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Html => "html",
            Self::Pdf => "pdf",
            Self::Docx => "docx",
            Self::Pptx => "pptx",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        [Self::Source, Self::Html, Self::Pdf, Self::Docx, Self::Pptx].into_iter().find(|f| f.id() == id)
    }

    /// What a menu calls it for an artifact of `kind`.
    pub fn label(self, kind: ArtifactKind) -> &'static str {
        match (self, kind) {
            (Self::Source, ArtifactKind::Document | ArtifactKind::Slides) => "Markdown",
            (Self::Source, ArtifactKind::Html) => "HTML file",
            (Self::Source, _) => "Original file",
            (Self::Html, ArtifactKind::Slides) => "HTML slideshow",
            (Self::Html, _) => "Web page (HTML)",
            (Self::Pdf, _) => "PDF",
            (Self::Docx, _) => "Word (.docx)",
            (Self::Pptx, _) => "PowerPoint (.pptx)",
        }
    }

    /// File extension of the result; `source` is the artifact file's own.
    pub fn extension(self, source: &Path) -> String {
        match self {
            Self::Source => source.extension().and_then(|e| e.to_str()).unwrap_or("txt").to_string(),
            other => other.id().to_string(),
        }
    }

    pub fn mime(self, source: &Path) -> &'static str {
        match self {
            Self::Source => match extension(source).as_str() {
                "md" | "markdown" => "text/markdown; charset=utf-8",
                "txt" => "text/plain; charset=utf-8",
                "html" | "htm" => "text/html; charset=utf-8",
                "png" => "image/png",
                "jpg" | "jpeg" => "image/jpeg",
                "gif" => "image/gif",
                "webp" => "image/webp",
                "svg" => "image/svg+xml",
                "pdf" => "application/pdf",
                _ => "application/octet-stream",
            },
            Self::Html => "text/html; charset=utf-8",
            Self::Pdf => "application/pdf",
            Self::Docx => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            Self::Pptx => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        }
    }
}

/// An earlier state of an artifact, kept when the agent shows it again with other content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArtifactVersion {
    pub at: DateTime<Utc>,
    /// A copy of the file as it was, under [`artifacts_dir`].
    pub file: PathBuf,
}

/// Where artifacts' copies and the files agents write for general chats are kept.
pub fn artifacts_dir() -> PathBuf {
    data_dir().join("artifacts")
}

/// The folder an agent may write a new deliverable into when the chat has no project (or no
/// better place): it exists, and nothing else uses it.
pub fn artifact_files_dir(session: SessionId) -> PathBuf {
    artifacts_dir().join(session.simple().to_string()).join("files")
}

/// Whether `path` is a file type that may be shown: a deliverable, not source, keys or settings.
pub fn showable(path: &Path) -> bool {
    SHOWABLE.contains(&extension(path).as_str())
}

/// Lowercase file extension, no dot.
pub fn extension(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// `marp: true` or `slides: true` in a Markdown file's front matter.
fn front_matter_flag(head: &str) -> bool {
    let Some(rest) = head.trim_start_matches('\u{feff}').strip_prefix("---") else { return false };
    let Some(block) = rest.split("\n---").next() else { return false };
    block.lines().any(|l| {
        let l = l.trim().replace(' ', "");
        l == "marp:true" || l == "slides:true"
    })
}

/// A page on claude.ai that an agent published, found in what it said or in a tool's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeLink {
    /// The address, with its `#fragment` (an artboard) when it had one.
    pub url: String,
    /// What the agent called it, when it linked it as `[title](address)`.
    pub title: Option<String>,
}

impl ClaudeLink {
    /// What the page is: a design project made in Claude Design, or an artifact.
    pub fn is_design_project(&self) -> bool {
        self.url.contains("claude.ai/design/p/")
    }

    /// The same page whatever its fragment or query.
    pub fn page(&self) -> &str {
        self.url.split(['#', '?']).next().unwrap_or(&self.url)
    }
}

/// The claude.ai artifacts and designs `text` links to, each page once, in the order they
/// appear: `https://claude.ai/artifact/<id>`, `https://claude.ai/code/artifact/<id>` and
/// `https://claude.ai/design/p/<id>`. Other claude.ai addresses (a gallery, a doc) are skipped.
pub fn claude_links(text: &str) -> Vec<ClaudeLink> {
    const HOST: &str = "https://claude.ai/";
    let mut out: Vec<ClaudeLink> = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find(HOST) {
        let start = from + at;
        let tail = &text[start + HOST.len()..];
        let end = tail.find(|c: char| !(c.is_ascii_alphanumeric() || "/_-.#?=&%".contains(c))).unwrap_or(tail.len());
        from = start + HOST.len() + end.max(1);
        let path = tail[..end].trim_end_matches(['.', '?', '&', '=']);
        let route = path.split(['#', '?']).next().unwrap_or(path);
        let id_of = |prefix: &str| route.strip_prefix(prefix).filter(|id| !id.is_empty() && !id.contains('/'));
        if id_of("artifact/").or_else(|| id_of("code/artifact/")).or_else(|| id_of("design/p/")).is_none() {
            continue;
        }
        let url = format!("{HOST}{path}");
        // `[title](address)`: the text in the brackets right before.
        let title = text[..start]
            .strip_suffix('(')
            .and_then(|b| b.strip_suffix("]"))
            .and_then(|b| b.rfind('[').map(|i| b[i + 1..].trim().to_string()))
            .filter(|t| !t.is_empty());
        let link = ClaudeLink { url, title };
        match out.iter_mut().find(|l| l.page() == link.page()) {
            Some(known) => {
                known.title = known.title.take().or(link.title);
                // The address with an artboard in it opens that board.
                if link.url.contains('#') && !known.url.contains('#') {
                    known.url = link.url;
                }
            }
            None => out.push(link),
        }
    }
    out
}

/// The card for a Claude page: the same address gives the same entry, so a page the agent
/// mentions again updates its card instead of adding one.
pub fn link_entry(link: &ClaudeLink) -> Entry {
    let title = link.title.clone().unwrap_or_else(|| if link.is_design_project() { "Claude design".into() } else { "Claude artifact".into() });
    Entry::Artifact { id: link_id(link.page()), title, kind: ArtifactKind::Link, path: PathBuf::new(), versions: vec![], at: Utc::now(), url: Some(link.url.clone()) }
}

/// The id of the entry for the page at `page` (see [`artifact_id`]).
pub fn link_id(page: &str) -> String {
    artifact_id(Path::new(page)).replacen("art-", "link-", 1)
}

/// What the agent passed to the `present_artifact` tool.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ArtifactRequest {
    /// An existing file; relative paths start from the chat's folder.
    #[serde(default)]
    pub path: Option<String>,
    /// The content itself, when the agent has no file: Mothr saves it.
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
}

/// Register what the agent made as an artifact of `session` (running in `cwd`): resolve and
/// check the file, keep a copy when it changed since last time, and build the chat entry.
/// Showing the same file again gives the same entry id, so the entry updates in place.
pub fn present(session: SessionId, cwd: &Path, req: &ArtifactRequest) -> anyhow::Result<Entry> {
    let wanted = req.kind.as_deref().and_then(ArtifactKind::parse);
    let path = match (req.path.as_deref().map(str::trim).filter(|p| !p.is_empty()), req.content.as_deref()) {
        (Some(p), None) => resolve(cwd, p),
        // Content is saved in Mothr's own folder, never at a path the agent names: that would
        // write files without the agent's permission prompts.
        (_, Some(text)) => save_content(session, req, wanted, text)?,
        (None, None) => anyhow::bail!("Pass `path` (a file you wrote) or `content`."),
    };
    let meta = std::fs::metadata(&path).map_err(|_| anyhow::anyhow!("{} doesn't exist. Write the file first, then call this again.", path.display()))?;
    anyhow::ensure!(meta.is_file(), "{} is not a file.", path.display());
    anyhow::ensure!(meta.len() <= MAX_ARTIFACT_BYTES, "{} is larger than {} MB.", path.display(), MAX_ARTIFACT_BYTES / 1024 / 1024);
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    // Anything else (keys, dotfiles, source) could leak when shown to a paired phone or browser.
    anyhow::ensure!(
        showable(&path),
        "{} isn't a document, slide deck, web page, picture or office file, so it can't be shown. Write it as Markdown (.md) or HTML first.",
        path.display()
    );
    let head = read_head(&path);
    let kind = wanted.unwrap_or_else(|| ArtifactKind::infer(&path, &head));
    let title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .or_else(|| heading_title(&head))
        .unwrap_or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Untitled".into()));
    let id = artifact_id(&path);
    let versions = if kind == ArtifactKind::Image { vec![] } else { snapshot(session, &id, &path, meta.len()) };
    Ok(Entry::Artifact { id, title, kind, path, versions, at: Utc::now(), url: None })
}

/// The id of the entry for the artifact at `path`: stable, so that showing the file again updates
/// the card instead of adding another.
pub fn artifact_id(path: &Path) -> String {
    // FNV-1a: the value is persisted, so it can't be the std hasher, which may change.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in path.to_string_lossy().bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
    }
    format!("art-{h:016x}")
}

fn resolve(cwd: &Path, p: &str) -> PathBuf {
    let p = p.strip_prefix("file://").unwrap_or(p);
    let p = match p.strip_prefix("~/") {
        Some(rest) => crate::home_dir().join(rest),
        None => PathBuf::from(p),
    };
    if p.is_absolute() { p } else { cwd.join(p) }
}

/// Save inline content as a file of its own and return it.
fn save_content(session: SessionId, req: &ArtifactRequest, kind: Option<ArtifactKind>, text: &str) -> anyhow::Result<PathBuf> {
    anyhow::ensure!(text.len() as u64 <= MAX_ARTIFACT_BYTES, "The content is too large.");
    let lead = text.trim_start().to_ascii_lowercase();
    let kind = kind.unwrap_or(if lead.starts_with("<svg") {
        ArtifactKind::Image
    } else if lead.starts_with("<!doctype html") || lead.starts_with("<html") {
        ArtifactKind::Html
    } else {
        ArtifactKind::infer(Path::new("x.md"), text)
    });
    let ext = kind.new_extension();
    let stem = slug(req.title.as_deref().unwrap_or("artifact"));
    let dir = artifact_files_dir(session);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{stem}.{ext}"));
    std::fs::write(&path, text)?;
    Ok(path)
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() { "artifact".into() } else { out.chars().take(60).collect() }
}

/// The start of a text file ("" for binary files).
fn read_head(path: &Path) -> String {
    use std::io::Read;
    let mut buf = vec![0u8; 4096];
    let Ok(mut f) = std::fs::File::open(path) else { return String::new() };
    let n = f.read(&mut buf).unwrap_or(0);
    buf.truncate(n);
    String::from_utf8(buf).unwrap_or_default()
}

/// The first `# Heading` in the head of a Markdown file.
pub(crate) fn heading_title(head: &str) -> Option<String> {
    head.lines().find_map(|l| l.strip_prefix("# ")).map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

/// Copy `path` into the artifact's own folder if it differs from the newest copy, and list the
/// copies, oldest first.
fn snapshot(session: SessionId, id: &str, path: &Path, len: u64) -> Vec<ArtifactVersion> {
    let dir = artifacts_dir().join(session.simple().to_string()).join(id);
    let ext = extension(path);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).collect()).unwrap_or_default();
    files.sort();
    if len <= MAX_SNAPSHOT_BYTES
        && let Ok(now) = std::fs::read(path)
    {
        let same = files.last().and_then(|f| std::fs::read(f).ok()).is_some_and(|last| last == now);
        if !same && std::fs::create_dir_all(&dir).is_ok() {
            let n = files.last().and_then(|f| f.file_stem()?.to_str()?.parse::<usize>().ok()).unwrap_or(0) + 1;
            let file = dir.join(format!("{n:03}.{ext}"));
            if std::fs::write(&file, now).is_ok() {
                files.push(file);
            }
        }
    }
    if files.len() > MAX_VERSIONS {
        for old in files.drain(..files.len() - MAX_VERSIONS) {
            let _ = std::fs::remove_file(old);
        }
    }
    files
        .into_iter()
        .map(|file| {
            let at = std::fs::metadata(&file).and_then(|m| m.modified()).map(DateTime::<Utc>::from).unwrap_or_else(|_| Utc::now());
            ArtifactVersion { at, file }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_come_from_names_and_front_matter() {
        assert_eq!(ArtifactKind::infer(Path::new("a/README.md"), "# Hi"), ArtifactKind::Document);
        assert_eq!(ArtifactKind::infer(Path::new("deck.md"), "---\nmarp: true\n---\n# One"), ArtifactKind::Slides);
        assert_eq!(ArtifactKind::infer(Path::new("a.HTML"), ""), ArtifactKind::Html);
        assert_eq!(ArtifactKind::infer(Path::new("a.svg"), ""), ArtifactKind::Image);
        assert_eq!(ArtifactKind::infer(Path::new("a.pdf"), ""), ArtifactKind::Other);
        assert_eq!(ArtifactKind::parse("Presentation"), Some(ArtifactKind::Slides));
        assert_eq!(ArtifactKind::parse("nope"), None);
    }

    #[test]
    fn claude_links_are_found_once_and_keep_their_titles() {
        let text = "Done: [Login Card](https://claude.ai/artifact/R6Hcej_ch-RDs#artboard-Main).\n\
            Also https://claude.ai/code/artifact/bcd2878f-a88d, the gallery https://claude.ai/code/artifacts,\n\
            the project https://claude.ai/design/p/abc123? and again https://claude.ai/artifact/R6Hcej_ch-RDs.";
        let links = claude_links(text);
        let urls: Vec<&str> = links.iter().map(|l| l.url.as_str()).collect();
        assert_eq!(urls, ["https://claude.ai/artifact/R6Hcej_ch-RDs#artboard-Main", "https://claude.ai/code/artifact/bcd2878f-a88d", "https://claude.ai/design/p/abc123"]);
        assert_eq!(links[0].title.as_deref(), Some("Login Card"));
        assert!(links[2].is_design_project() && !links[0].is_design_project());
        assert!(claude_links("https://claude.ai/ and https://claude.ai/code/artifacts and https://example.com/artifact/x").is_empty());
        // The same page gives the same entry.
        let (a, b) = (link_entry(&links[0]), link_entry(&claude_links("https://claude.ai/artifact/R6Hcej_ch-RDs")[0]));
        assert_eq!(a.id(), b.id());
        assert!(a.id().starts_with("link-"));
        assert!(matches!(&a, Entry::Artifact { kind: ArtifactKind::Link, url: Some(u), title, .. } if u.ends_with("#artboard-Main") && title == "Login Card"));
        assert!(matches!(&b, Entry::Artifact { title, .. } if title == "Claude artifact"));
    }

    #[test]
    fn unknown_kinds_from_newer_versions_load_as_other() {
        let k: ArtifactKind = serde_json::from_str("\"spreadsheet\"").unwrap();
        assert_eq!(k, ArtifactKind::Other);
    }

    #[test]
    fn ids_are_stable_per_path() {
        assert_eq!(artifact_id(Path::new("/a/b.md")), artifact_id(Path::new("/a/b.md")));
        assert_ne!(artifact_id(Path::new("/a/b.md")), artifact_id(Path::new("/a/c.md")));
        assert_eq!(artifact_id(Path::new("")), "art-cbf29ce484222325");
    }

    #[test]
    fn presenting_a_file_twice_keeps_one_entry_and_versions_changes() {
        let home = tempfile::tempdir().unwrap();
        // SAFETY: this test is the only one in the crate that sets MOTHR_HOME.
        unsafe { std::env::set_var("MOTHR_HOME", home.path()) };
        let work = tempfile::tempdir().unwrap();
        std::fs::write(work.path().join("notes.md"), "# Plan\n\nOne.\n").unwrap();
        let sid = SessionId::new_v4();
        let req = ArtifactRequest { path: Some("notes.md".into()), ..Default::default() };
        let Entry::Artifact { id, title, kind, versions, .. } = present(sid, work.path(), &req).unwrap() else { panic!("not an artifact") };
        assert_eq!((title.as_str(), kind, versions.len()), ("Plan", ArtifactKind::Document, 1));
        // Unchanged: no new copy.
        let Entry::Artifact { versions, .. } = present(sid, work.path(), &req).unwrap() else { panic!() };
        assert_eq!(versions.len(), 1);
        std::fs::write(work.path().join("notes.md"), "# Plan\n\nTwo.\n").unwrap();
        let Entry::Artifact { id: id2, versions, .. } = present(sid, work.path(), &req).unwrap() else { panic!() };
        assert_eq!(id, id2);
        assert_eq!(versions.len(), 2);
        assert_eq!(std::fs::read_to_string(&versions[0].file).unwrap(), "# Plan\n\nOne.\n");
        // Inline content is saved for the agent.
        let inline = ArtifactRequest { content: Some("<h1>Hi</h1>".into()), title: Some("My page!".into()), kind: Some("html".into()), ..Default::default() };
        let Entry::Artifact { path, kind, .. } = present(sid, work.path(), &inline).unwrap() else { panic!() };
        assert_eq!(kind, ArtifactKind::Html);
        assert!(path.ends_with("my-page.html"), "{path:?}");
        // Only deliverable file types: not keys or dotfiles.
        std::fs::write(work.path().join("id_rsa"), "secret").unwrap();
        let err = present(sid, work.path(), &ArtifactRequest { path: Some("id_rsa".into()), ..Default::default() }).unwrap_err();
        assert!(err.to_string().contains("can't be shown"), "{err}");
        // Bad input says what to do.
        let err = present(sid, work.path(), &ArtifactRequest { path: Some("missing.md".into()), ..Default::default() }).unwrap_err();
        assert!(err.to_string().contains("Write the file first"));
        assert!(present(sid, work.path(), &ArtifactRequest::default()).is_err());
    }
}
