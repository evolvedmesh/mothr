//! A viewer without a window, for trying a host: connects, types what it's told, and saves the
//! picture it got as a PNG.
//!
//! ```sh
//! # host side (on the display to share), the arguments as `mothr_screen::host::ServeArgs`:
//! echo '{"token":"t","viewer":"probe","width":1280,"height":800,"fps":30,"bitrate_kbps":0,
//!        "virtual_display":false,"display":null,"host_name":"test"}' | mothr --screen-serve
//! # prints {"port":…,"fingerprint":"…"}; then:
//! cargo run -p mothr-screen --example probe -- 127.0.0.1 <port> <fingerprint> t out.png "echo hi"
//! ```

use mothr_screen::codec::{Decoder, to_rgba};
use mothr_screen::yuv::Picture;
use mothr_screen::proto::{self, Hello, Input, ToHost, ToViewer};
use std::time::{Duration, Instant};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [host, port, fingerprint, token, out, rest @ ..] = args.as_slice() else {
        anyhow::bail!("usage: probe HOST PORT FINGERPRINT TOKEN OUT.png [TEXT TO TYPE]");
    };
    let conn = mothr_screen::net::connect(host, port.parse()?, fingerprint).await?;
    let (mut send, mut recv) = conn.open_bi().await?;
    proto::send(&mut send, &ToHost::Hello(Hello { token: token.clone(), viewer: "probe".into() })).await?;
    let welcome: Option<ToViewer> = proto::recv(&mut recv).await?;
    println!("host: {welcome:?}");
    let mut video = conn.accept_uni().await?;
    // Frames are read whole by a task of their own (a read cut short would lose the framing).
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let mut buf = Vec::new();
            match proto::read_frame(&mut video, &mut buf).await {
                Ok(Some(h)) if tx.send((h, buf)).is_ok() => {}
                _ => return,
            }
        }
    });
    let mut decoder = Decoder::new()?;
    let mut pic = Picture::default();
    let mut size = None;
    let mut frames = 0u32;
    let mut bytes = 0usize;
    let started = Instant::now();
    let mut typed = rest.is_empty();
    while started.elapsed() < Duration::from_secs(6) {
        let Ok(next) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await else { continue };
        let Some((header, buf)) = next else { break };
        frames += 1;
        bytes += buf.len();
        if decoder.decode(&buf, &mut pic)? {
            if size.is_none() {
                println!("decoding on {}", decoder.name());
            }
            size = Some((pic.width, pic.height));
        }
        proto::send(&mut send, &ToHost::Shown { captured_us: header.captured_us }).await?;
        if frames == 1 {
            println!("first frame: {}x{} key={} {} bytes", header.width, header.height, header.keyframe, header.len);
        }
        if !typed && size.is_some() {
            typed = true;
            proto::send(&mut send, &ToHost::Input(Input::Move { x: 0.5, y: 0.5 })).await?;
            for c in rest.join(" ").chars().chain(['\n']) {
                let Some((code, shift)) = key_for(c) else { continue };
                if shift {
                    proto::send(&mut send, &ToHost::Input(Input::Key { code: "ShiftLeft".into(), down: true })).await?;
                }
                for down in [true, false] {
                    proto::send(&mut send, &ToHost::Input(Input::Key { code: code.clone(), down })).await?;
                }
                if shift {
                    proto::send(&mut send, &ToHost::Input(Input::Key { code: "ShiftLeft".into(), down: false })).await?;
                }
            }
        }
    }
    let (w, h) = size.ok_or_else(|| anyhow::anyhow!("no picture decoded"))?;
    let secs = started.elapsed().as_secs_f64();
    println!("{frames} frames in {secs:.1}s ({:.1} Mbit/s), last {w}x{h}", bytes as f64 * 8.0 / secs / 1e6);
    xcap::image::RgbaImage::from_raw(w, h, to_rgba(&pic)).ok_or_else(|| anyhow::anyhow!("a picture of the wrong size"))?.save(out)?;
    conn.close(0u32.into(), b"bye");
    Ok(())
}

/// The key (and Shift) that types `c` on a US layout.
fn key_for(c: char) -> Option<(String, bool)> {
    Some(match c {
        'a'..='z' => (format!("Key{}", c.to_ascii_uppercase()), false),
        'A'..='Z' => (format!("Key{c}"), true),
        '0'..='9' => (format!("Digit{c}"), false),
        ' ' => ("Space".into(), false),
        '\n' => ("Enter".into(), false),
        '-' => ("Minus".into(), false),
        '.' => ("Period".into(), false),
        '/' => ("Slash".into(), false),
        _ => return None,
    })
}
