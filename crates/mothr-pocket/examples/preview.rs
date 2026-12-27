//! The phone and web app in a desktop window, for working on it without a phone:
//!
//! ```sh
//! MOTHR_PREVIEW_LINK='http://127.0.0.1:7979/?token=…' cargo run -p mothr-pocket --example preview
//! ```
//!
//! - `MOTHR_PREVIEW_LINK`: the pairing link of a computer (the demo hub of `mothr-remote` will do).
//! - `MOTHR_PREVIEW_STATE`: a file that keeps what the app remembers; without it, nothing is kept.
//! - `MOTHR_PREVIEW_MOUSE=1`: sized for a mouse, like the web app on a computer.
//! - `MOTHR_PREVIEW_THEME=dark|light`, `MOTHR_PREVIEW_SIZE=412x892`.
//! - `MOTHR_PREVIEW_INSETS=top,bottom,keyboard`: what the system would draw over.
//!
//! The `F1` key is the system's Back.

use futures::channel::oneshot;
use gpui_kit::*;
use mothr_pocket::platform::{DeviceEvent, File, Insets, Kind, Platform, Reply, can_go_back, send};
use std::path::PathBuf;
use std::rc::Rc;

struct Desk;

fn env(name: &str) -> Option<String> {
    std::env::var(format!("MOTHR_PREVIEW_{name}")).ok().filter(|v| !v.is_empty())
}

impl Desk {
    fn state() -> Option<PathBuf> {
        env("STATE").map(PathBuf::from)
    }
}

impl Platform for Desk {
    fn kind(&self) -> Kind {
        Kind::Preview
    }
    fn touch(&self) -> bool {
        env("MOUSE").is_none()
    }
    fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").into()
    }
    fn load(&self) -> Option<String> {
        let saved = Self::state().and_then(|p| std::fs::read_to_string(p).ok());
        let mut state: serde_json::Value = saved.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| serde_json::json!({}));
        if let Some(link) = env("LINK") {
            state["computers"] = serde_json::json!([{ "link": link }]);
            state["current"] = link.into();
        }
        if let Some(theme) = env("THEME") {
            state["theme"] = theme.into();
        }
        Some(state.to_string())
    }
    fn save(&self, state: &str) {
        if let Some(p) = Self::state()
            && let Err(e) = std::fs::write(&p, state)
        {
            eprintln!("couldn't save {}: {e}", p.display());
        }
    }
    fn copy(&self, text: &str, cx: &mut App) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
    }
    fn open_url(&self, url: &str, _: &mut App) {
        println!("open {url}");
    }
    fn share_text(&self, text: &str) {
        println!("share {text}");
    }
    fn share_file(&self, file: File) {
        println!("share {} ({}, {} bytes)", file.name, file.mime, file.bytes.len());
    }
    fn save_file(&self, file: File) {
        println!("save {} ({}, {} bytes)", file.name, file.mime, file.bytes.len());
    }
    fn show_page(&self, title: &str, file: File) {
        println!("page {title}: {} ({}, {} bytes)", file.name, file.mime, file.bytes.len());
    }
    fn scan_code(&self) -> Option<Reply<String>> {
        None
    }
    fn pick_files(&self, _: bool) -> Reply<Vec<File>> {
        oneshot::channel().1
    }
}

fn numbers(text: &str, by: char) -> Vec<f32> {
    text.split(by).filter_map(|n| n.trim().parse().ok()).collect()
}

fn main() {
    let size = env("SIZE").map(|s| numbers(&s, 'x')).filter(|n| n.len() == 2).unwrap_or(vec![412., 892.]);
    if let Some(n) = env("INSETS").map(|s| numbers(&s, ',')) {
        let at = |i: usize| n.get(i).copied().unwrap_or(0.);
        send(DeviceEvent::Insets(Insets { top: at(0), bottom: at(1), keyboard: at(2), ..Default::default() }));
    }
    gpui_kit::application().with_assets(mothr_ui::assets::Assets).run(move |cx| {
        cx.observe_keystrokes(|ev, _, _| {
            if ev.keystroke.key == "f1" && can_go_back() {
                send(DeviceEvent::Back);
            }
        })
        .detach();
        let bounds = Bounds::centered(None, gpui_kit::size(px(size[0]), px(size[1])), cx);
        let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
        if let Err(e) = mothr_pocket::start(Rc::new(Desk), options, cx) {
            eprintln!("couldn't open the window: {e:#}");
            cx.quit();
        }
    });
}
