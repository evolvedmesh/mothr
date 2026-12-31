//! What leaves the computer when a file is shared: a copy that needs nothing else, and the
//! formats it is offered in.

use crate::{Format, export, file_name, html};
use anyhow::Context as _;
use mothr_core::ArtifactKind;
use std::path::Path;

/// A file of a [`Bundle`], in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub label: String,
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Bundle {
    /// What a browser shows. `None` for a file browsers can't show.
    pub view: Option<Part>,
    /// The formats to download, the most useful first.
    pub downloads: Vec<Part>,
}

/// A copy of `source` to hand out: pictures and styles are inside the page, so it reads the same
/// anywhere and names no path of this computer.
pub fn bundle(kind: ArtifactKind, source: &Path, title: &str) -> anyhow::Result<Bundle> {
    let base = source.parent().unwrap_or(Path::new(""));
    let part = |format: Format, bytes: Vec<u8>| Part { label: format.label(kind).into(), name: file_name(title, format, source), mime: format.mime(source).into(), bytes };
    let make = |format: Format| export(kind, source, base, title, format).map(|bytes| part(format, bytes));
    Ok(match kind {
        ArtifactKind::Document => Bundle { view: Some(make(Format::Html)?), downloads: vec![make(Format::Pdf)?, make(Format::Docx)?, make(Format::Source)?] },
        ArtifactKind::Slides => Bundle { view: Some(make(Format::Html)?), downloads: vec![make(Format::Pdf)?, make(Format::Pptx)?, make(Format::Source)?] },
        ArtifactKind::Html => {
            let bytes = std::fs::read(source).with_context(|| format!("Couldn't read {}", source.display()))?;
            let page = part(Format::Source, html::inline_files(&String::from_utf8_lossy(&bytes), base).into_bytes());
            Bundle { view: Some(page.clone()), downloads: vec![page] }
        }
        ArtifactKind::Image | ArtifactKind::Other => {
            let file = make(Format::Source)?;
            let shows = kind == ArtifactKind::Image || file.mime == "application/pdf";
            Bundle { view: shows.then(|| file.clone()), downloads: vec![file] }
        }
        ArtifactKind::Link => anyhow::bail!("A page on the web has an address of its own."),
    })
}

/// The files at `paths` as one zip, under the names given; two of the same name are told apart.
/// Files that are gone are left out.
pub fn zip(files: &[(String, std::path::PathBuf)]) -> anyhow::Result<Vec<u8>> {
    let mut used = std::collections::HashSet::new();
    let mut parts = vec![];
    for (name, path) in files {
        let Ok(bytes) = std::fs::read(path) else { continue };
        let (stem, ext) = name.rsplit_once('.').map_or((name.as_str(), String::new()), |(s, e)| (s, format!(".{e}")));
        let mut unique = name.clone();
        let mut n = 2;
        while !used.insert(unique.to_lowercase()) {
            unique = format!("{stem} ({n}){ext}");
            n += 1;
        }
        let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        parts.push(crate::zipfile::Whole { name: unique, modified, bytes });
    }
    anyhow::ensure!(!parts.is_empty(), "None of the files is there any more.");
    crate::zipfile::build_files(&parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_has_the_page_and_its_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let doc = dir.path().join("notes.md");
        std::fs::write(&doc, "# Notes\n\nHello\n").unwrap();
        let b = bundle(ArtifactKind::Document, &doc, "Notes").unwrap();
        assert!(b.view.unwrap().mime.starts_with("text/html"));
        assert_eq!(b.downloads.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Notes.pdf", "Notes.docx", "Notes.md"]);
        let sheet = dir.path().join("a.xlsx");
        std::fs::write(&sheet, "PK").unwrap();
        let b = bundle(ArtifactKind::Other, &sheet, "Sheet").unwrap();
        assert_eq!((b.view, b.downloads.len()), (None, 1));
        assert!(bundle(ArtifactKind::Link, &doc, "x").is_err());
        assert!(bundle(ArtifactKind::Document, &dir.path().join("gone.md"), "x").is_err());
    }

    #[test]
    fn a_page_takes_the_files_beside_it_along_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let site = dir.path().join("site");
        std::fs::create_dir_all(site.join("img")).unwrap();
        std::fs::write(dir.path().join("secret.png"), "outside").unwrap();
        std::fs::write(site.join("img/a.png"), "png").unwrap();
        std::fs::write(site.join("style.css"), "b{}").unwrap();
        std::fs::write(site.join(".env"), "KEY=1").unwrap();
        let page = site.join("index.html");
        std::fs::write(
            &page,
            "<link rel=stylesheet href='style.css'><img alt=x src=\"img/a.png\"><img src=\"../secret.png\"><img src=\"/etc/passwd\"><img src=\".env\"><img src=\"https://x.y/z.png\"><a href=\"img/a.png\">a</a><p data-src=\"img/a.png\">src=\"img/a.png\"</p>",
        )
        .unwrap();
        let html = String::from_utf8(bundle(ArtifactKind::Html, &page, "Site").unwrap().view.unwrap().bytes).unwrap();
        assert!(html.contains("href='data:text/css;base64,"), "{html}");
        assert!(html.contains("<img alt=x src=\"data:image/png;base64,"), "{html}");
        for kept in ["src=\"../secret.png\"", "src=\"/etc/passwd\"", "src=\".env\"", "src=\"https://x.y/z.png\"", "<a href=\"img/a.png\">", "data-src=\"img/a.png\"", ">src=\"img/a.png\"<"] {
            assert!(html.contains(kept), "{kept} in {html}");
        }
    }

    #[test]
    fn a_zip_keeps_every_file_apart() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.md"), dir.path().join("b.md"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        let bytes = zip(&[("notes.md".into(), a), ("notes.md".into(), b), ("gone.md".into(), dir.path().join("gone.md"))]).unwrap();
        let mut names = crate::zipfile::names(&bytes).unwrap();
        names.sort();
        assert_eq!(names, ["notes (2).md", "notes.md"]);
        assert!(zip(&[("gone.md".into(), dir.path().join("gone.md"))]).is_err());
    }
}
