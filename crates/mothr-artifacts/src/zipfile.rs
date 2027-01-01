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

/// A file to put in a zip.
pub struct Whole {
    pub name: String,
    /// When it was last changed; it keeps that when it is unpacked.
    pub modified: Option<std::time::SystemTime>,
    pub bytes: Vec<u8>,
}

/// A zip of whole files.
pub fn build_files(parts: &[Whole]) -> anyhow::Result<Vec<u8>> {
    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for part in parts {
        let at = part.modified.and_then(zip_time).unwrap_or_default();
        zip.start_file(part.name.as_str(), opts.last_modified_time(at))?;
        zip.write_all(&part.bytes)?;
    }
    Ok(zip.finish()?.into_inner())
}

/// Zips hold local time, from 1980 on.
fn zip_time(at: std::time::SystemTime) -> Option<zip::DateTime> {
    use chrono::{Datelike, Timelike};
    let t = chrono::DateTime::<chrono::Local>::from(at);
    zip::DateTime::from_date_and_time(t.year().try_into().ok()?, t.month() as u8, t.day() as u8, t.hour() as u8, t.minute() as u8, t.second() as u8).ok()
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
