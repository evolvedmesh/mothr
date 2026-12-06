//! `mothr-webview --url <address> [--title <text>] [--profile <folder>]`
//!
//! Shows one page in a window of its own and exits when the window closes. `--profile` is where
//! cookies and storage are kept, so signing in to a site once is enough.

use std::path::PathBuf;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::WindowBuilder;
use wry::{WebContext, WebViewBuilder};

fn main() {
    let (mut url, mut title, mut profile) = (None, String::from("Mothr"), None);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--url" => url = args.next(),
            "--title" => title = args.next().unwrap_or(title),
            "--profile" => profile = args.next().map(PathBuf::from),
            _ => {}
        }
    }
    let Some(url) = url else {
        eprintln!("usage: mothr-webview --url <address> [--title <text>] [--profile <folder>]");
        std::process::exit(2);
    };
    if let Err(e) = run(&url, &title, profile) {
        eprintln!("mothr-webview: {e}");
        std::process::exit(1);
    }
}

fn run(url: &str, title: &str, profile: Option<PathBuf>) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(p) = &profile {
        std::fs::create_dir_all(p)?;
    }
    let event_loop = EventLoop::new();
    let window = WindowBuilder::new().with_title(title).with_inner_size(tao::dpi::LogicalSize::new(1100.0, 760.0)).build(&event_loop)?;
    let mut context = WebContext::new(profile);
    let builder = WebViewBuilder::new_with_web_context(&mut context).with_url(url);
    #[cfg(not(target_os = "linux"))]
    let _webview = builder.build(&window)?;
    #[cfg(target_os = "linux")]
    let _webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window.default_vbox().ok_or("no window to put the page in")?;
        builder.build_gtk(vbox)?
    };
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        if let Event::WindowEvent { event: WindowEvent::CloseRequested, .. } = event {
            *flow = ControlFlow::Exit;
        }
    });
}
