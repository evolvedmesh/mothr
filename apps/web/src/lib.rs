//! Mothr in a browser: the phone app's screens (`mothr-pocket`) on GPUI's web platform, one canvas
//! in the page. `mothr-remote` serves it, and the page talks to the hub it came from.
#![cfg(target_family = "wasm")]

mod device;

use gpui_kit::{App, Application, WindowOptions};
use gpui_web::{CanvasFontFallback, WebBackendPreference, WebPlatform};
use std::rc::Rc;
use wasm_bindgen::prelude::*;

/// WebGL2. The page is mostly opened over plain `http://` on the local network or a tailnet, where
/// browsers don't offer WebGPU at all; one backend everywhere means one that is known to work.
/// `?backend=webgpu` tries the other.
fn backend() -> WebBackendPreference {
    let query = web_sys::window().and_then(|w| w.location().search().ok()).unwrap_or_default();
    if query.split(['?', '&']).any(|kv| kv == "backend=webgpu") { WebBackendPreference::WebGpu } else { WebBackendPreference::WebGl }
}

/// Emoji and CJK come from the browser's own fonts, which the bundled ones don't have.
fn application() -> Application {
    Application::with_platform(Rc::new(WebPlatform::new_with_backend_and_font_fallback(false, backend(), CanvasFontFallback::EmojiAndCjk)))
}

#[wasm_bindgen(start)]
pub fn start() {
    gpui_platform::web_init();
    application().with_assets(mothr_pocket::Assets).run(|cx: &mut App| {
        device::listen();
        if let Err(e) = mothr_pocket::start(Rc::new(device::Browser::default()), WindowOptions::default(), cx) {
            tracing::error!("couldn't open the app: {e:#}");
        }
        cx.activate(true);
    });
}
