//! `mothr-webview --url <address> [--title <text>] [--profile <folder>] [--bounds x,y,w,h]`
//!
//! Shows one page in a window of its own and exits when the window closes. `--profile` is where
//! cookies and storage are kept, so signing in to a site once is enough.
//!
//! Mothr drives it over stdin and stdout, one line each:
//!
//! - in: `navigate <address>`, `reload`, `title <text>`, `focus`, `bounds x,y,w,h`, `close`
//! - out: `url <address>` after each page that loads, `title <text>` when the page's title
//!   changes, `closed` when the window closes

use std::io::{BufRead, Write};
use std::path::PathBuf;
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::WindowBuilder;
use wry::{WebContext, WebViewBuilder};

/// What the window is asked to do, from stdin or from the page itself.
#[derive(Debug, PartialEq)]
enum Cmd {
    Navigate(String),
    Reload,
    /// Mothr names the window.
    Title(String),
    /// The page's own title changed.
    PageTitle(String),
    Focus,
    Bounds(Bounds),
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Bounds {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// `x,y,w,h` in logical pixels.
fn parse_bounds(s: &str) -> Option<Bounds> {
    let n: Vec<f64> = s.split(',').map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
    match n[..] {
        [x, y, w, h] if w >= 200.0 && h >= 200.0 => Some(Bounds { x, y, w, h }),
        _ => None,
    }
}

/// One line from Mothr.
fn parse_command(line: &str) -> Option<Cmd> {
    let line = line.trim();
    let (word, rest) = line.split_once(' ').map_or((line, ""), |(w, r)| (w, r.trim()));
    Some(match word {
        "navigate" if !rest.is_empty() => Cmd::Navigate(rest.to_string()),
        "reload" => Cmd::Reload,
        "title" => Cmd::Title(rest.to_string()),
        "focus" => Cmd::Focus,
        "bounds" => Cmd::Bounds(parse_bounds(rest)?),
        "close" => Cmd::Close,
        _ => return None,
    })
}

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn main() {
    let (mut url, mut title, mut profile, mut bounds) = (None, String::from("Mothr"), None, None);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--url" => url = args.next(),
            "--title" => title = args.next().unwrap_or(title),
            "--profile" => profile = args.next().map(PathBuf::from),
            "--bounds" => bounds = args.next().and_then(|b| parse_bounds(&b)),
            _ => {}
        }
    }
    let Some(url) = url else {
        eprintln!("usage: mothr-webview --url <address> [--title <text>] [--profile <folder>] [--bounds x,y,w,h]");
        std::process::exit(2);
    };
    if let Err(e) = run(&url, &title, profile, bounds) {
        eprintln!("mothr-webview: {e}");
        std::process::exit(1);
    }
}

fn run(url: &str, title: &str, profile: Option<PathBuf>, bounds: Option<Bounds>) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(p) = &profile {
        std::fs::create_dir_all(p)?;
    }
    let event_loop = EventLoopBuilder::<Cmd>::with_user_event().build();
    let mut builder = WindowBuilder::new().with_title(title).with_inner_size(LogicalSize::new(1100.0, 760.0));
    if let Some(b) = bounds {
        builder = builder.with_inner_size(LogicalSize::new(b.w, b.h)).with_position(LogicalPosition::new(b.x, b.y));
    }
    let window = builder.build(&event_loop)?;
    let proxy = event_loop.create_proxy();
    spawn_reader(proxy.clone());
    let mut context = WebContext::new(profile);
    let (on_title, on_new_window) = (proxy.clone(), proxy);
    let builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(url)
        .with_on_page_load_handler(move |event, address| {
            if matches!(event, wry::PageLoadEvent::Finished) {
                say(&format!("url {address}"));
            }
        })
        .with_document_title_changed_handler(move |t| {
            let _ = on_title.send_event(Cmd::PageTitle(t));
        })
        // A link that asks for a window of its own (a sign-in popup) opens in this one.
        .with_new_window_req_handler(move |address, _| {
            let _ = on_new_window.send_event(Cmd::Navigate(address));
            wry::NewWindowResponse::Deny
        });
    #[cfg(not(target_os = "linux"))]
    let webview = builder.build(&window)?;
    #[cfg(target_os = "linux")]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window.default_vbox().ok_or("no window to put the page in")?;
        builder.build_gtk(vbox)?
    };
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } | Event::UserEvent(Cmd::Close) => {
                say("closed");
                *flow = ControlFlow::Exit;
            }
            Event::UserEvent(Cmd::Navigate(address)) => {
                let _ = webview.load_url(&address);
            }
            Event::UserEvent(Cmd::Reload) => {
                let _ = webview.evaluate_script("location.reload()");
            }
            Event::UserEvent(Cmd::Title(t)) => window.set_title(&t),
            Event::UserEvent(Cmd::PageTitle(t)) => say(&format!("title {t}")),
            Event::UserEvent(Cmd::Focus) => window.set_focus(),
            Event::UserEvent(Cmd::Bounds(b)) => {
                window.set_inner_size(LogicalSize::new(b.w, b.h));
                window.set_outer_position(LogicalPosition::new(b.x, b.y));
            }
            _ => {}
        }
    });
}

/// Read Mothr's commands from stdin; when it closes (Mothr quit), close the window.
fn spawn_reader(proxy: EventLoopProxy<Cmd>) {
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if let Some(cmd) = parse_command(&line) {
                let _ = proxy.send_event(cmd);
            }
        }
        let _ = proxy.send_event(Cmd::Close);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_parse() {
        assert_eq!(parse_command("navigate https://claude.ai/artifact/x\n"), Some(Cmd::Navigate("https://claude.ai/artifact/x".into())));
        assert_eq!(parse_command("reload"), Some(Cmd::Reload));
        assert_eq!(parse_command("title My design"), Some(Cmd::Title("My design".into())));
        assert_eq!(parse_command("bounds 10, 20,800,600"), Some(Cmd::Bounds(Bounds { x: 10.0, y: 20.0, w: 800.0, h: 600.0 })));
        assert_eq!(parse_command("bounds 1,2,3,4"), None);
        assert_eq!(parse_command("navigate"), None);
        assert_eq!(parse_command("nope"), None);
    }
}
