//! Mothr on Android and iOS. The Kotlin shell in `apps/mobile` hosts a GPUI surface and hands
//! over what only the device can do; the screens are `mothr-pocket`'s.
//!
//! - [`bridge`] is the one definition of what the shell and this library say to each other.
//!   Gobley generates the Kotlin side from the built library, so it is compiled on every system.
//! - [`device`] is `mothr_pocket`'s `Platform` on top of it.
//! - `android` takes the activity's surface, touches and keys.
//! - [`background`] keeps the paired computers connected and turns what needs the user into
//!   notifications, also when the shell started the process without a screen.

// Linked for its JNI and Objective-C symbols.
extern crate gpui_mobile;

uniffi::setup_scaffolding!();

#[cfg(target_os = "android")]
mod android;
pub mod background;
pub mod bridge;
pub mod device;
pub mod saved;

/// Register the app with the iOS platform. The shell calls it before starting the run loop; it
/// does nothing elsewhere.
#[uniffi::export]
pub fn register_ios_app() {
    #[cfg(target_os = "ios")]
    gpui_mobile::ios::ffi::set_app_callback(Box::new(start));
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn start(cx: &mut gpui_kit::App) {
    use gpui_kit::component::Theme;
    use std::rc::Rc;

    if let Err(e) = mothr_pocket::start(Rc::new(device::Shell), gpui_kit::WindowOptions::default(), cx) {
        log::error!("couldn't open the window: {e:#}");
        return;
    }
    // The app draws under the system bars, so their icons follow its theme.
    device::set_dark(Theme::global(cx).mode.is_dark());
    cx.observe_global::<Theme>(|cx| device::set_dark(Theme::global(cx).mode.is_dark())).detach();
}
