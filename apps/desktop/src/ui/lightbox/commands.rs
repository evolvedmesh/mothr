//! What the image viewer's buttons do, for the command palette.

use super::*;
use crate::ui::palette::Commands;

impl Lightbox {
    pub fn commands(this: &Entity<Self>, out: &mut Commands, cx: &App) {
        let v = this.read(cx);
        let Some(path) = v.images.get(v.index).cloned() else { return };
        if v.images.len() > 1 {
            out.on(this, "Image", "Next Image", |v, _, cx| v.step(1, cx)).keys("right");
            out.on(this, "Image", "Previous Image", |v, _, cx| v.step(-1, cx)).keys("left");
        }
        out.on(this, "Image", if v.actual { "Fit to Window" } else { "Actual Size" }, |v, _, cx| v.toggle_size(cx)).id("image.size").keys("space").alias("Zoom Image");
        let (copy, open) = (path.clone(), path);
        out.add("Image", "Copy Image", move |window, cx| crate::ui::menus::copy_image(&copy, window, cx));
        out.copy("Image", "Copy Image Path", open.display().to_string());
        out.add("Image", "Open in Default App", move |_, cx| cx.open_with_system(&open));
        out.on(this, "Image", "Close Image", |_, _, cx| cx.emit(LightboxEvent::Close)).keys("escape");
    }
}
