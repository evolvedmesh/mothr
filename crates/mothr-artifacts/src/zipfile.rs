//! Office files are zip archives of XML parts.

use std::io::Write;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

/// A zip of `parts` in the order given (Office wants `[Content_Types].xml` first).
pub fn build(parts: &[(&str, String)]) -> anyhow::Result<Vec<u8>> {
    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, body) in parts {
        zip.start_file(*name, opts)?;
        zip.write_all(body.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

#[cfg(test)]
pub fn names(bytes: &[u8]) -> anyhow::Result<Vec<String>> {
    let zip = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
    Ok(zip.file_names().filter_map(|n| n.ok().map(|n| n.to_string())).collect())
}

#[cfg(test)]
pub fn read(bytes: &[u8], name: &str) -> anyhow::Result<String> {
    use std::io::Read;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
    let mut s = String::new();
    zip.by_name(name)?.read_to_string(&mut s)?;
    Ok(s)
}
