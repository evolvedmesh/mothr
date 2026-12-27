//! Context menus: the items several views share (a link, a picture, a path) and a menu a view
//! opens itself at a point.

use super::kit::*;
use gpui_kit::component::{
    WindowExt as _,
    menu::{PopupMenu, PopupMenuItem},
    notification::Notification,
};
use gpui_kit::*;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

/// A context menu that a view opens from its own handler, at the pointer.
///
/// gpui-kit's `context_menu` builds its items when the right button goes down, before a
/// Markdown link has said it was clicked (links answer on the button's release). A view that
/// wants "Copy link" for the link under the pointer opens this one from the link's handler
/// instead, and from its own right-button release everywhere else.
#[derive(Clone, Default)]
pub struct MenuHost(Rc<RefCell<Option<Open>>>);

struct Open {
    menu: Entity<PopupMenu>,
    at: Point<Pixels>,
    _dismiss: Subscription,
}

impl MenuHost {
    /// Opens the menu `build` makes at `at` (window coordinates), in place of one already open.
    pub fn open<V: 'static>(
        &self,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<V>,
        build: impl FnOnce(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu,
    ) {
        let menu = PopupMenu::build(window, cx, build);
        if menu.read(cx).is_empty() {
            return;
        }
        let state = Rc::downgrade(&self.0);
        let view = cx.entity().downgrade();
        let dismiss = window.subscribe(&menu, cx, move |_, _: &DismissEvent, _, cx| {
            if let Some(state) = state.upgrade() {
                // This subscription is the one running: let it go once it has.
                let open = state.borrow_mut().take();
                cx.defer(move |_| drop(open));
            }
            view.update(cx, |_, cx| cx.notify()).ok();
        });
        menu.focus_handle(cx).focus(window, cx);
        *self.0.borrow_mut() = Some(Open { menu, at, _dismiss: dismiss });
        cx.notify();
    }

    pub fn is_open(&self) -> bool {
        self.0.borrow().is_some()
    }

    /// The open menu, to add anywhere in the view's tree: it draws above everything.
    pub fn element(&self, window: &Window) -> Option<AnyElement> {
        let open = self.0.borrow();
        let open = open.as_ref()?;
        let size = window.bounds().size;
        Some(
            deferred(
                anchored().child(
                    // Scrolling under an open menu would leave it pointing at nothing.
                    div().w(size.width).h(size.height).on_scroll(|_, _, cx| cx.stop_propagation()).child(
                        anchored().position(open.at).snap_to_window_with_margin(px(8.)).child(open.menu.clone()),
                    ),
                ),
            )
            .with_priority(gpui_kit::base::POPUP_PRIORITY)
            .into_any_element(),
        )
    }
}

/// Puts `text` on the clipboard and says so.
pub fn copy_text(text: impl Into<String>, window: &mut Window, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
    window.push_notification(Notification::success("Copied to clipboard").autohide(true), cx);
}

/// "Open link" and "Copy link" for `url`.
pub fn link_items(menu: PopupMenu, url: &str) -> PopupMenu {
    let (open, copy) = (url.to_string(), url.to_string());
    menu.item(PopupMenuItem::new("Open link").icon(icon("external-link")).on_click(move |_, _, cx| cx.open_url(&open)))
        .item(PopupMenuItem::new("Copy link").icon(icon("link")).on_click(move |_, window, cx| copy_text(copy.clone(), window, cx)))
}

/// What a picture on this computer offers: look at it, copy it or its path, open it elsewhere.
/// `view` is false inside the image viewer itself.
pub fn image_items(menu: PopupMenu, path: &Path, view: bool) -> PopupMenu {
    let (show, copy, copy_path, open) = (path.to_path_buf(), path.to_path_buf(), path.to_path_buf(), path.to_path_buf());
    let menu = if view {
        menu.item(PopupMenuItem::new("View").icon(icon("eye")).on_click(move |_, window, cx| {
            window.dispatch_action(Box::new(super::lightbox::ViewImage { path: show.clone() }), cx)
        }))
    } else {
        menu
    };
    menu.item(PopupMenuItem::new("Copy image").icon(icon("image")).on_click(move |_, window, cx| copy_image(&copy, window, cx)))
    .item(PopupMenuItem::new("Copy path").icon(icon("copy")).on_click(move |_, window, cx| copy_text(copy_path.display().to_string(), window, cx)))
    .separator()
    .item(PopupMenuItem::new("Open in default app").icon(icon("external-link")).on_click(move |_, _, cx| cx.open_with_system(&open)))
}

/// Puts the picture itself on the clipboard, to paste into another app.
pub fn copy_image(path: &Path, window: &mut Window, cx: &mut App) {
    // The path is on this computer: another computer's pictures are shown from a copy kept here.
    let bytes = image_format(path).and_then(|format| std::fs::read(path).ok().map(|bytes| (format, bytes)));
    let note = match bytes {
        Some((format, bytes)) => {
            cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(format, bytes)));
            Notification::success("Image copied")
        }
        None => Notification::error("Couldn't read the image"),
    };
    window.push_notification(note.autohide(true), cx);
}

fn image_format(path: &Path) -> Option<ImageFormat> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    ImageFormat::from_mime_type(match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "svg" => "image/svg+xml",
        _ => return None,
    })
}

/// `text` as a Markdown quote, ready to answer under.
pub fn quote(text: &str) -> String {
    let mut out: String = text.trim().lines().map(|l| if l.trim().is_empty() { ">\n".to_string() } else { format!("> {l}\n") }).collect();
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::{ImageFormat, image_format, quote};
    use std::path::Path;

    #[test]
    fn quotes_every_line() {
        assert_eq!(quote("one\n\ntwo\n"), "> one\n>\n> two\n\n");
    }

    #[test]
    fn knows_picture_formats() {
        assert_eq!(image_format(Path::new("a/b.JPG")), Some(ImageFormat::Jpeg));
        assert_eq!(image_format(Path::new("shot.png")), Some(ImageFormat::Png));
        assert_eq!(image_format(Path::new("notes.txt")), None);
    }
}
