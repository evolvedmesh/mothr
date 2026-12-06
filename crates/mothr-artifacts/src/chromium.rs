//! Printing a web page to PDF with a headless Chromium-family browser, when one is installed.
//! There's no Rust HTML engine to do it, so this is the one export that needs an outside tool.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A Chromium, Chrome or Edge to print with.
pub fn find() -> Option<PathBuf> {
    for name in ["chromium", "chromium-browser", "google-chrome", "google-chrome-stable", "chrome", "microsoft-edge", "microsoft-edge-stable", "msedge"] {
        if let Ok(p) = which::which(name) {
            return Some(p);
        }
    }
    let known: &[&str] = if cfg!(windows) {
        &[
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        ]
    } else if cfg!(target_os = "macos") {
        &[
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ]
    } else {
        &[]
    };
    known.iter().map(PathBuf::from).find(|p| p.is_file())
}

/// The page at `file` as PDF bytes.
pub fn print_pdf(browser: &Path, file: &Path) -> anyhow::Result<Vec<u8>> {
    run(browser, file, "page.pdf", |out| vec!["--no-pdf-header-footer".into(), format!("--print-to-pdf={}", out.display())])
}

/// A picture (PNG bytes) of the page at `file` as a window of `width` × `height` pixels shows it.
pub fn screenshot(browser: &Path, file: &Path, width: u32, height: u32) -> anyhow::Result<Vec<u8>> {
    run(browser, file, "page.png", |out| vec![format!("--screenshot={}", out.display()), format!("--window-size={width},{height}"), "--hide-scrollbars".into()])
}

/// Run the browser headless on `file` with `args(out)`, and read what it wrote to `out`.
fn run(browser: &Path, file: &Path, out_name: &str, args: impl Fn(&Path) -> Vec<String>) -> anyhow::Result<Vec<u8>> {
    static RUNS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let work = std::env::temp_dir().join(format!("mothr-browser-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&work)?;
    let out = work.join(out_name);
    let url = file_url(&std::fs::canonicalize(file)?);
    let mut cmd = std::process::Command::new(browser);
    mothr_core::process::no_window(&mut cmd);
    cmd.arg("--headless")
        .arg("--disable-gpu")
        .arg("--no-first-run")
        .arg(format!("--user-data-dir={}", work.join("profile").display()))
        .args(args(&out))
        .arg(&url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = cmd.spawn()?;
    let start = Instant::now();
    let result = loop {
        if let Some(status) = child.try_wait()? {
            break if status.success() || out.exists() { Ok(()) } else { Err(anyhow::anyhow!("The browser couldn't print the page ({status}).")) };
        }
        if start.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            break Err(anyhow::anyhow!("The browser took too long to print the page."));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let bytes = result.and_then(|()| Ok(std::fs::read(&out)?));
    let _ = std::fs::remove_dir_all(&work);
    bytes
}

fn file_url(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    // Windows' long-path prefix (`\\?\C:\…`, which canonicalize adds) isn't part of a URL.
    let s = s.strip_prefix("//?/").unwrap_or(&s).to_string();
    let mut enc = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' | b':' => enc.push(b as char),
            b => enc.push_str(&format!("%{b:02X}")),
        }
    }
    if enc.starts_with('/') { format!("file://{enc}") } else { format!("file:///{enc}") }
}

#[cfg(test)]
mod tests {
    #[test]
    fn file_urls_escape_spaces() {
        assert_eq!(super::file_url(std::path::Path::new("/a b/c.html")), "file:///a%20b/c.html");
    }
}
