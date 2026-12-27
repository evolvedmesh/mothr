//! What the image viewer's buttons do, for the command palette.

use crate::ui::palette::Commands;
use gpui_kit::*;
use mothr_ui::host::Picture;
use mothr_ui::lightbox::{Lightbox, LightboxEvent};
use mothr_ui::menus::copy_image;

pub fn commands(this: &Entity<Lightbox>, out: &mut Commands, cx: &App) {
    let v = this.read(cx);
    let Some((path, images)) = v.showing() else { return };
    let (copy, open) = (path.to_path_buf(), path.to_path_buf());
    if images > 1 {
        out.on(this, "Image", "Next Image", |v, _, cx| v.step(1, cx)).keys("right");
        out.on(this, "Image", "Previous Image", |v, _, cx| v.step(-1, cx)).keys("left");
    }
    out.on(this, "Image", if v.actual_size() { "Fit to Window" } else { "Actual Size" }, |v, _, cx| v.toggle_size(cx)).id("image.size").keys("space").alias("Zoom Image");
    out.add("Image", "Copy Image", move |window, cx| copy_image(&Picture::File(copy.clone()), window, cx));
    out.copy("Image", "Copy Image Path", open.display().to_string());
    out.add("Image", "Open in Default App", move |_, cx| cx.open_with_system(&open));
    out.on(this, "Image", "Close Image", |_, _, cx| cx.emit(LightboxEvent::Close)).keys("escape");
}
