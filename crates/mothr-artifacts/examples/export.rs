//! `cargo run -p mothr-artifacts --example export -- <kind> <file> <format> <out>`
//! Exports a file the way the app does: kind is document, slides or html; format is source,
//! html, pdf, docx or pptx.

use mothr_artifacts::{export, Format};
use mothr_core::ArtifactKind;
use std::path::Path;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [kind, file, format, out] = args.as_slice() else { anyhow::bail!("usage: export <kind> <file> <format> <out>") };
    let kind = ArtifactKind::parse(kind).ok_or_else(|| anyhow::anyhow!("unknown kind"))?;
    let format = Format::from_id(format).ok_or_else(|| anyhow::anyhow!("unknown format"))?;
    let file = Path::new(file);
    let bytes = export(kind, file, file.parent().unwrap_or(Path::new(".")), "Example", format)?;
    std::fs::write(out, &bytes)?;
    println!("{} bytes -> {out}", bytes.len());
    Ok(())
}
