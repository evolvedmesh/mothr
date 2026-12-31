//! The Files panel: everything a chat made for the user in one place, whether it has a card in
//! the chat or was only written. Each opens, exports and can be shared from here.

use super::artifact::kind_icon;
use super::host::HostRef;
use super::kit::*;
use super::menus::{self, copy_text};
use super::share;
use super::tokens::{self, sz};
use gpui_kit::component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

/// While the list is on screen the files are looked at this often: they also change on disk, by a
/// script or by hand, without the chat saying so.
const LOOK_EVERY: Duration = Duration::from_secs(5);

/// From this many files on there is a field to search them.
const SEARCH_FROM: usize = 7;

pub enum FilesEvent {
    Close,
    /// Show the file (or open the page, for a link).
    Open(ChatFile),
    /// Name it in the message being written.
    Mention(PathBuf),
}

impl EventEmitter<FilesEvent> for FilesPanel {}

/// Keep it only while it is on screen: it goes on looking at the files.
pub struct FilesPanel {
    id: SessionId,
    host: HostRef,
    search: Entity<InputState>,
    _look: Task<()>,
    _subs: Vec<Subscription>,
}

/// "12 files", "1 file".
pub fn count(n: usize) -> String {
    super::pr::plural(n, "file", "files")
}

/// The line under a file's title: its name, size and age.
fn about(f: &ChatFile) -> String {
    let mut parts = vec![f.name()];
    if f.title == parts[0] {
        parts[0] = f.kind.label().to_string();
    }
    if f.missing {
        parts.push("moved or deleted".into());
        return parts.join(" · ");
    }
    parts.extend(f.size.map(size_label));
    parts.extend(f.changed().map(relative_time));
    if f.versions.len() > 1 {
        parts.push(format!("{} versions", f.versions.len()));
    }
    parts.join(" · ")
}

impl FilesPanel {
    pub fn new(id: SessionId, host: HostRef, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search files"));
        let me = cx.weak_entity();
        let heard = host.observe(
            Rc::new(move |_, cx| {
                let _ = me.update(cx, |_, cx| cx.notify());
            }),
            cx,
        );
        let typed = cx.observe(&search, |_, _, cx| cx.notify());
        let look = cx.spawn(async move |this, cx| {
            while this.update(cx, |this: &mut Self, cx| this.host.load_files(this.id, cx)).is_ok() {
                cx.background_executor().timer(LOOK_EVERY).await;
            }
        });
        Self { id, host, search, _look: look, _subs: vec![heard, typed] }
    }

    fn menu(&self, f: &ChatFile, cx: &mut Context<Self>) -> impl Fn(PopupMenu, &mut App) -> PopupMenu + Clone + 'static + use<> {
        let (me, host, f) = (cx.weak_entity(), self.host.clone(), f.clone());
        move |menu, cx| {
            let emit = |make: fn(ChatFile) -> FilesEvent| {
                let (me, f) = (me.clone(), f.clone());
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    let _ = me.update(cx, |_, cx| cx.emit(make(f.clone())));
                }
            };
            if let Some(url) = &f.url {
                return menus::link_items(menu.item(menus::item("Open").icon(icon("eye")).on_click(emit(FilesEvent::Open))), url);
            }
            let path = f.path.display().to_string();
            let copy = menus::item("Copy path").icon(icon("copy")).on_click(move |_, window, cx| copy_text(path.clone(), window, cx));
            if f.missing {
                return share::items(menu, &host, &f, cx).item(copy);
            }
            let menu = menu
                .item(menus::item("Open").icon(icon("eye")).on_click(emit(FilesEvent::Open)))
                .item(menus::item("Ask for a change").icon(icon("message-square")).on_click(emit(|f| FilesEvent::Mention(f.path))));
            let menu = share::items(menu, &host, &f, cx).separator();
            host.file_menu(&f, menu, cx).item(copy)
        }
    }

    fn render_header(&self, n: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let touch = tokens::touch();
        h_flex()
            .flex_none()
            .h(sz(if touch { 54. } else { 48. }))
            .pl(sz(if touch { 6. } else { 16. }))
            .pr(sz(8.))
            .gap(sz(10.))
            .items_center()
            .border_b_1()
            .border_color(pal.border)
            .when(touch, |d| {
                d.child(
                    div()
                        .id("close-files")
                        .flex_none()
                        .size(sz(42.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .active(|d| d.opacity(0.6))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(FilesEvent::Close)))
                        .child(icon("arrow-left").size(sz(20.))),
                )
            })
            .child(div().text_size(sz(tokens::text::LG)).font_weight(FontWeight::SEMIBOLD).child("Files"))
            .when(n > 0, |d| d.child(div().flex_none().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child(count(n))))
            .child(div().flex_1())
            .when(self.can_save(cx), |d| {
                d.child(
                    Button::new("save-files")
                        .ghost()
                        .small().tappable()
                        .icon(icon("download"))
                        .label("Download all")
                        .tooltip("Save every file as one zip")
                        .on_click(cx.listener(|this, _, window, cx| this.save_all(window, cx))),
                )
            })
            .when(!touch, |d| d.child(Button::new("close-files").ghost().small().icon(icon("x")).tooltip("Close").on_click(cx.listener(|_, _, _, cx| cx.emit(FilesEvent::Close)))))
    }

    pub fn save_all(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.host.save_files(self.id, window, cx);
    }

    /// There is more than one file to put in a zip.
    pub fn can_save(&self, cx: &App) -> bool {
        self.host.files(self.id, cx).is_some_and(|all| all.iter().filter(|f| !f.is_link() && !f.missing).count() > 1)
    }

    fn render_row(&self, i: usize, f: &ChatFile, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let touch = tokens::touch();
        let shared = self.host.shares(cx).of(f.session, &f.entry).cloned();
        let behind = shared.as_ref().is_some_and(|s| s.is_behind(f));
        let menu = self.menu(f, cx);
        let (open, gone) = (f.clone(), f.missing);
        let name = |what: &str| SharedString::from(format!("{what}-{i}"));
        h_flex()
            .id(name("file"))
            .w_full()
            .min_h(sz(if touch { 60. } else { 50. }))
            .px(sz(10.))
            .py(sz(7.))
            .gap(sz(11.))
            .items_center()
            .rounded(sz(tokens::radius::MD))
            .when(!gone, |d| d.cursor_pointer().hover(move |d| d.bg(pal.surface_hover)).on_click(cx.listener(move |_, _, _, cx| cx.emit(FilesEvent::Open(open.clone())))))
            .child(
                div()
                    .flex_none()
                    .size(sz(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(sz(tokens::radius::MD))
                    .bg(if gone { pal.surface_hover } else { pal.brand_soft })
                    .text_color(if gone { pal.text_faint } else { pal.brand })
                    .child(icon(kind_icon(f.kind)).size(sz(16.))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(sz(1.))
                    .child(div().truncate().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::MEDIUM).when(gone, |d| d.text_color(pal.text_muted)).child(f.title.clone()))
                    .child(div().truncate().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(about(f))),
            )
            // Shared files say so; the rest offer it.
            .when(shared.is_some() || can_share(f), |d| {
                let (host, file) = (self.host.clone(), f.clone());
                let button = Button::new(name("file-share")).ghost().small().tappable().on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    share::open(host.clone(), file.clone(), window, cx);
                });
                d.child(if shared.is_some() {
                    button.icon(icon("globe").text_color(if behind { pal.warning } else { pal.brand })).label("Shared").tooltip(if behind { "Shared with a link. The file changed since." } else { "Shared with a link" })
                } else {
                    button.icon(icon("link")).tooltip("Share with a link")
                })
            })
            .child(div().id(name("file-more-box")).on_click(|_, _, cx| cx.stop_propagation()).child(Button::new(name("file-more")).ghost().small().tappable().icon(icon("ellipsis")).tooltip("More").dropdown_menu({
                let menu = menu.clone();
                move |m, _, cx| menu(m, cx)
            })))
            .context_menu(move |m, _, cx| menu(m, cx))
    }
}

impl Render for FilesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let all = self.host.files(self.id, cx).map(<[ChatFile]>::to_vec);
        let n = all.as_ref().map_or(0, Vec::len);
        let words = if n >= SEARCH_FROM { self.search.read(cx).value().to_lowercase() } else { String::new() };
        let found: Vec<ChatFile> = all.iter().flatten().filter(|f| f.matches(&words)).cloned().collect();
        let centre = |what: Div| div().flex_1().min_h_0().flex().items_center().justify_center().child(what).into_any_element();
        let body = if all.is_none() {
            centre(working_dots("files", pal.brand))
        } else if n == 0 {
            centre(empty_state("files", "No files yet", "Documents, slides, web pages and pictures this chat makes show up here.", cx))
        } else if found.is_empty() {
            centre(empty_state("search", "Nothing found", "No file of this chat has that in its name.", cx))
        } else {
            let mut col = v_flex().w_full().p(sz(8.)).gap(sz(1.));
            let mut last = None;
            // The split is only worth a heading when there are both.
            let split = found.iter().any(|f| f.origin == FileOrigin::Written) && found.iter().any(|f| f.origin == FileOrigin::Shown);
            for (i, f) in found.iter().enumerate() {
                if split && last != Some(f.origin) {
                    last = Some(f.origin);
                    let label = if f.origin == FileOrigin::Shown { "Shown in the chat" } else { "Also created" };
                    col = col.child(div().px(sz(10.)).pt(sz(if i == 0 { 6. } else { 14. })).pb(sz(4.)).child(section_label(label, cx)));
                }
                col = col.child(self.render_row(i, f, cx));
            }
            div().id("files-list").flex_1().min_h_0().overflow_y_scroll().child(col).into_any_element()
        };
        v_flex()
            .id("files-panel")
            .size_full()
            .bg(pal.bg)
            .child(self.render_header(n, cx))
            .when(n >= SEARCH_FROM, |d| d.child(div().flex_none().px(sz(16.)).pt(sz(10.)).child(Input::new(&self.search).small().tappable().cleanable(true).prefix(icon("search").size(sz(14.)).text_color(pal.text_faint)))))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{about, count};
    use mothr_core::{ArtifactKind, ChatFile, FileOrigin, SessionId};

    fn file(title: &str) -> ChatFile {
        ChatFile {
            session: SessionId::nil(),
            entry: "a".into(),
            title: title.into(),
            kind: ArtifactKind::Document,
            path: "/w/report.md".into(),
            url: None,
            origin: FileOrigin::Shown,
            at: None,
            versions: vec![],
            size: Some(2048),
            modified: None,
            missing: false,
        }
    }

    #[test]
    fn a_row_says_what_the_file_is() {
        assert_eq!(about(&file("Report")), "report.md · 2 KB");
        // Its name isn't repeated when that is its title.
        assert_eq!(about(&file("report.md")), "Document · 2 KB");
        assert_eq!(about(&ChatFile { missing: true, ..file("Report") }), "report.md · moved or deleted");
        assert_eq!((count(1), count(2)), ("1 file".to_string(), "2 files".to_string()));
    }
}
