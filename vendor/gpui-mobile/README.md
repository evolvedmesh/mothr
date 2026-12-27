# gpui-mobile, vendored

GPUI's platform for Android and iOS, from [longbridge/gpui-mobile](https://github.com/longbridge/gpui-mobile)
at `7548ebc` (Apache-2.0, `LICENSE-APACHE`). The phone app (`crates/mothr-mobile`) runs on it.

Why it is here instead of a git dependency:

- Upstream pins `gpui-pre =0.3.10`; the desktop app is on 0.3.12, and both have to share one GPUI
  for `mothr-ui` to be the same code on both. The one API that differs is the wgpu context, which
  now takes the surface configuration.
- The app needs the window, input, text and clipboard. The other packages (camera, maps, video,
  media session, deep links, …) and the component gallery are left out, along with the permissions
  and Java they bring.

`create_renderer` (`src/android/window.rs`) tries Vulkan and then OpenGL ES, never both at once: on
a phone without a usable Vulkan driver, upstream can't open its window.

Emoji come from the phone's own font through `crates/mothr-emoji`, instead of a 10 MB one in the APK
(`AndroidPlatform::new`).

The Java half (`dev.gpui.mobile.*`) is in `apps/mobile/androidApp/src/main/java`; its class and
method names are looked up from here over JNI, so change both together.

To update: copy `src/` from upstream again, drop the packages listed above, and go back to a plain
dependency once upstream follows the GPUI release the desktop uses.
