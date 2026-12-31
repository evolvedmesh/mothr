//! What an agent made, read and exported: Markdown documents, slide decks (Markdown with `---`
//! between slides, see [`slides`]) and web pages, as PDF, Word, PowerPoint, HTML or the source.

#[cfg(feature = "export")]
mod bundle;
#[cfg(feature = "export")]
pub mod chromium;
#[cfg(feature = "export")]
mod docx;
#[cfg(feature = "export")]
pub mod html;
pub mod md;
#[cfg(feature = "export")]
mod pdf;
#[cfg(feature = "export")]
mod pptx;
pub mod slides;
#[cfg(feature = "export")]
mod zipfile;

#[cfg(feature = "export")]
use anyhow::Context as _;
use mothr_core::ArtifactKind;
use std::path::Path;

pub use slides::{parse_deck, Deck, Slide};

#[cfg(feature = "export")]
pub use bundle::{Bundle, Part, bundle, zip};
pub use mothr_core::ArtifactFormat as Format;

/// The formats offered for an artifact of `kind`, the most useful first.
pub fn formats(kind: ArtifactKind) -> Vec<Format> {
    kind.formats().to_vec()
}

/// Whether `export` failed because the file isn't there any more.
pub fn is_missing(e: &anyhow::Error) -> bool {
    e.chain().filter_map(|c| c.downcast_ref::<std::io::Error>()).any(|io| io.kind() == std::io::ErrorKind::NotFound)
}

/// Why `format` can't be made right now, if it can't (PDF of a web page needs a browser).
#[cfg(feature = "export")]
pub fn unavailable(kind: ArtifactKind, format: Format) -> Option<&'static str> {
    (kind == ArtifactKind::Html && format == Format::Pdf && chromium::find().is_none()).then_some("Needs Chromium, Chrome or Edge installed")
}

/// A file name for an export: the title, made safe, with the format's extension.
pub fn file_name(title: &str, format: Format, source: &Path) -> String {
    // A file without a title of its own is called by its name, extension and all.
    let own = source.file_name().is_some_and(|n| n.to_string_lossy() == title.trim());
    let title = if own { title.trim().rsplit_once('.').map_or(title, |(stem, _)| stem) } else { title };
    let mut stem: String = title.chars().map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') { c } else { '-' }).collect();
    stem = stem.trim().trim_matches('.').to_string();
    if stem.is_empty() {
        stem = source.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "artifact".into());
    }
    format!("{stem}.{}", format.extension(source))
}

/// `source` exported as `format`. `base` is the folder its relative pictures are looked up in.
#[cfg(feature = "export")]
pub fn export(kind: ArtifactKind, source: &Path, base: &Path, title: &str, format: Format) -> anyhow::Result<Vec<u8>> {
    if format == Format::Source {
        return std::fs::read(source).with_context(|| format!("Couldn't read {}", source.display()));
    }
    let text = || std::fs::read_to_string(source).with_context(|| format!("Couldn't read {}", source.display()));
    match (kind, format) {
        (ArtifactKind::Document, Format::Html) => Ok(html::document(&text()?, base, title).into_bytes()),
        (ArtifactKind::Document, Format::Pdf) => Ok(pdf::document(&text()?, title)),
        (ArtifactKind::Document, Format::Docx) => docx::document(&text()?, title),
        (ArtifactKind::Slides, Format::Html) => Ok(html::deck(&parse_deck(&text()?), base).into_bytes()),
        (ArtifactKind::Slides, Format::Pdf) => Ok(pdf::deck(&parse_deck(&text()?))),
        (ArtifactKind::Slides, Format::Pptx) => pptx::deck(&parse_deck(&text()?)),
        (ArtifactKind::Html, Format::Pdf) => {
            let browser = chromium::find().context("Printing a web page to PDF needs Chromium, Chrome or Edge installed.")?;
            chromium::print_pdf(&browser, source)
        }
        _ => anyhow::bail!("A {} can't be exported as {}.", kind.label().to_lowercase(), format.label(kind)),
    }
}

#[cfg(all(test, feature = "export"))]
mod tests {
    use super::*;

    const DOC: &str = "# Notes\n\nHello **world**.\n\n- a\n- b\n";
    const DECK: &str = "# Cover\n\n---\n\n## Two\n- a\n- b\n";

    fn write(dir: &Path, name: &str, text: &str) -> std::path::PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    #[test]
    fn every_offered_format_exports() {
        let dir = tempfile::tempdir().unwrap();
        let doc = write(dir.path(), "notes.md", DOC);
        let deck = write(dir.path(), "deck.md", DECK);
        let page = write(dir.path(), "page.html", "<h1>Hi</h1>");
        for (kind, file) in [(ArtifactKind::Document, &doc), (ArtifactKind::Slides, &deck), (ArtifactKind::Html, &page)] {
            for f in formats(kind) {
                if unavailable(kind, f).is_some() {
                    continue;
                }
                let bytes = export(kind, file, dir.path(), "T", f).unwrap_or_else(|e| panic!("{kind:?} {f:?}: {e:#}"));
                assert!(!bytes.is_empty());
                match f {
                    Format::Pdf => assert!(bytes.starts_with(b"%PDF")),
                    Format::Docx | Format::Pptx => assert!(bytes.starts_with(b"PK")),
                    Format::Html => assert!(String::from_utf8(bytes).unwrap().contains("<html")),
                    Format::Source => {}
                }
            }
        }
        assert!(export(ArtifactKind::Image, &doc, dir.path(), "x", Format::Pdf).is_err());
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_name("Q3: plan/2026", Format::Pdf, Path::new("a.md")), "Q3- plan-2026.pdf");
        assert_eq!(file_name("costs.csv", Format::Source, Path::new("/x/costs.csv")), "costs.csv");
        assert_eq!(file_name("notes.md", Format::Pdf, Path::new("/x/notes.md")), "notes.pdf");
        assert_eq!(file_name("  ", Format::Source, Path::new("/x/notes.md")), "notes.md");
    }
}
