//! A project's files, to read.

use crate::hub::Hub;
use crate::platform::{File, platform};
use crate::shell::{self, Route};
use crate::ui::*;
use gpui_kit::component::{
    Sizable as _,
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    text::{TextView, TextViewState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use mothr_ui::kit::*;
use mothr_ui::message::{is_image, markdown_style};
use mothr_ui::tokens::{self, sz};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn file_icon(name: &str, dir: bool) -> &'static str {
    if dir {
        return "folder";
    }
    match extension(Path::new(name)).as_str() {
        "md" | "txt" | "pdf" => "file-text",
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" => "image",
        "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "kt" | "swift" | "c" | "h" | "cpp" | "java" | "rb" | "sh" | "html" | "css" => "file-code",
        _ => "file",
    }
}

fn human(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", bytes as f64 / 1024.),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.),
    }
}

/// Finds a file anywhere in a project: a search box, and the hits under it once something is typed.
pub struct FileFinder {
    project: PathBuf,
    hub: Entity<Hub>,
    search: Entity<InputState>,
    hits: Vec<FileHit>,
    _find: Task<()>,
    _sub: Subscription,
}

impl FileFinder {
    pub fn new(project: PathBuf, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find a file"));
        let sub = cx.subscribe_in(&search, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.find(cx);
            }
        });
        Self { project, hub, search, hits: vec![], _find: Task::ready(()), _sub: sub }
    }

    /// Something is typed, so the hits have the room.
    pub fn finding(&self, cx: &App) -> bool {
        !self.search.read(cx).value().trim().is_empty()
    }

    fn find(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_string();
        cx.notify();
        if query.is_empty() {
            self.hits.clear();
            self._find = Task::ready(());
            return;
        }
        self._find = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(120)).await;
            let Ok(answer) = this.update(cx, |this, cx| this.hub.read(cx).client.find_files(&this.project, &query)) else { return };
            let hits = answer.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.hits = hits;
                cx.notify();
            });
        });
    }
}

impl Render for FileFinder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let finding = self.finding(cx);
        let mut list = scroll("hits").pb(sz(20.));
        for (i, h) in self.hits.iter().enumerate() {
            let (name, folder) = (file_name(&h.path).to_string(), parent_path(&h.path).to_string());
            // The hub counts characters in the whole path; the name and the folder are drawn apart.
            let at = (h.path.chars().count() - name.chars().count()) as u32;
            let names: Vec<u32> = h.indices.iter().filter(|i| **i >= at).map(|i| i - at).collect();
            let folders: Vec<u32> = h.indices.iter().filter(|i| **i < at).copied().collect();
            let (project, path) = (self.project.clone(), h.path.clone());
            list = list.child(
                h_flex()
                    .id(("hit", i))
                    .w_full()
                    .px(sz(18.))
                    .py(sz(9.))
                    .gap(sz(12.))
                    .items_center()
                    .cursor_pointer()
                    .active(|d| d.bg(pal.surface_hover))
                    .on_click(move |_, window, cx| shell::open(Route::File(project.clone(), path.clone()), window, cx))
                    .child(icon(file_icon(&name, false)).flex_none().size(sz(17.)).text_color(pal.text_muted))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(highlighted(&name, &names, pal.text, pal.brand)))
                            .when(!folder.is_empty(), |d| d.child(div().truncate().text_size(sz(tokens::text::XS)).child(highlighted(&folder, &folders, pal.text_faint, pal.brand)))),
                    ),
            );
        }
        v_flex()
            .w_full()
            .map(|d| if finding { d.flex_1().min_h_0() } else { d.flex_none() })
            .child(div().flex_none().px(sz(14.)).pt(sz(10.)).pb(sz(6.)).child(Input::new(&self.search).large().cleanable(true).prefix(icon("search").size(sz(15.)).text_color(pal.text_faint))))
            .when(finding, |d| d.child(list))
    }
}

/// One folder of a project.
pub struct FolderPage {
    project: PathBuf,
    dir: String,
    listing: Option<Result<DirListing, String>>,
    finder: Entity<FileFinder>,
    _read: Task<()>,
}

impl FolderPage {
    pub fn new(project: PathBuf, dir: String, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let answer = hub.read(cx).client.list_dir(&project, &dir);
        let read = cx.spawn(async move |this, cx| {
            let listing = answer.await.map_err(|e| e.to_string());
            let _ = this.update(cx, |this: &mut Self, cx| {
                this.listing = Some(listing);
                cx.notify();
            });
        });
        let finder = cx.new(|cx| FileFinder::new(project.clone(), hub, window, cx));
        cx.observe(&finder, |_, _, cx| cx.notify()).detach();
        Self { project, dir, listing: None, finder, _read: read }
    }
}

impl Render for FolderPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let root = folder_name(&self.project);
        let (title, sub) = if self.dir.is_empty() { (root, None) } else { (file_name(&self.dir).to_string(), Some(format!("{root}/{}", self.dir))) };
        let finding = self.finder.read(cx).finding(cx);
        let body = match &self.listing {
            None => centre(working_dots("folder", pal.brand)),
            Some(Err(e)) => centre(empty_state("triangle-alert", "Couldn't read the folder", e.clone(), cx)),
            Some(Ok(l)) if l.entries.is_empty() => centre(empty_state("folder", "Empty", "There is nothing in this folder.", cx)),
            Some(Ok(l)) => {
                let mut list = scroll("folder").pb(sz(20.));
                for (i, e) in l.entries.iter().enumerate() {
                    let (project, path, dir) = (self.project.clone(), e.path.clone(), e.dir);
                    list = list.child(
                        h_flex()
                            .id(("entry", i))
                            .w_full()
                            .h(sz(48.))
                            .px(sz(18.))
                            .gap(sz(12.))
                            .items_center()
                            .cursor_pointer()
                            .hover(|d| d.bg(pal.surface_hover))
                            .active(|d| d.bg(pal.surface_hover))
                            .on_click(move |_, window, cx| {
                                let route = if dir { Route::Folder(project.clone(), path.clone()) } else { Route::File(project.clone(), path.clone()) };
                                shell::open(route, window, cx);
                            })
                            .child(icon(file_icon(&e.name, dir)).flex_none().size(sz(17.)).text_color(if dir { pal.brand } else { pal.text_muted }))
                            .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::READ)).child(e.name.clone()))
                            .when(!dir, |d| d.child(div().flex_none().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(human(e.size)))),
                    );
                }
                if l.truncated {
                    list = list.child(div().px(sz(18.)).py(sz(10.)).text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child("There is more in this folder than is shown. Search for the rest."));
                }
                list.into_any_element()
            }
        };
        v_flex().size_full().child(title_bar(title, sub, &pal)).child(self.finder.clone()).when(!finding, |d| d.child(body))
    }
}

fn centre(what: impl IntoElement) -> AnyElement {
    div().flex_1().min_h_0().flex().items_center().justify_center().child(what).into_any_element()
}

enum Shown {
    Loading,
    Code(Entity<EditorState>),
    Markdown(Entity<TextViewState>),
    Picture,
    Nothing(&'static str, String),
}

/// One file of a project.
pub struct FilePage {
    project: PathBuf,
    path: String,
    hub: Entity<Hub>,
    content: Option<FileContent>,
    shown: Shown,
    /// Markdown as it is written.
    source: bool,
    _subs: Vec<Subscription>,
}

impl FilePage {
    pub fn new(project: PathBuf, path: String, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let full = project.join(&path);
        let subs = vec![cx.observe(&hub, |_, _, cx| cx.notify())];
        let mut this = Self { project, path, hub, content: None, shown: Shown::Loading, source: false, _subs: subs };
        if is_image(&full) {
            this.shown = Shown::Picture;
            return this;
        }
        let answer = this.hub.read(cx).client.read_file(&this.project, &this.path);
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match answer {
                    Ok(c) => {
                        this.content = Some(c);
                        this.show(window, cx);
                    }
                    Err(e) => this.shown = Shown::Nothing("Couldn't read the file", e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        this
    }

    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = &self.content else { return };
        self.shown = match &c.text {
            None => Shown::Nothing("Not a text file", human(c.size)),
            Some(text) if c.language == "markdown" && !self.source => Shown::Markdown(cx.new(|cx| TextViewState::markdown(text, cx).selectable(true))),
            Some(text) => {
                let (language, text) = (c.language.clone(), text.clone());
                Shown::Code(cx.new(|cx| EditorState::new(window, cx).language(language).soft_wrap(false).default_value(text)))
            }
        };
        cx.notify();
    }
}

impl Render for FilePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let folder = parent_path(&self.path);
        let markdown = self.content.as_ref().is_some_and(|c| c.language == "markdown");
        let cut = self.content.as_ref().is_some_and(|c| c.truncated);
        let full = self.project.join(&self.path);
        let body = match &self.shown {
            Shown::Loading => centre(working_dots("file", pal.brand)),
            Shown::Nothing(title, body) => centre(empty_state("file", title, body.clone(), cx)),
            Shown::Picture => {
                let picture = Hub::picture(&self.hub, &full, cx);
                div().flex_1().min_h_0().p(sz(14.)).flex().items_center().justify_center().child(crate::artifact::picture(&picture, &pal)).into_any_element()
            }
            Shown::Markdown(state) => scroll("markdown").px(sz(18.)).py(sz(14.)).child(TextView::new(state).selectable(true).style(markdown_style(cx))).into_any_element(),
            Shown::Code(state) => div()
                .flex_1()
                .min_h_0()
                .font_family(tokens::FONT_MONO)
                .text_size(sz(tokens::text::SM))
                .child(Editor::new(state).readonly(true).bordered(false).appearance(false).h_full())
                .into_any_element(),
        };
        let (hub, name, share) = (self.hub.clone(), file_name(&self.path).to_string(), full);
        v_flex()
            .size_full()
            .child(
                title_bar(name.clone(), Some(if folder.is_empty() { folder_name(&self.project) } else { format!("{}/{folder}", folder_name(&self.project)) }), &pal)
                    .when(markdown, |d| {
                        let source = self.source;
                        d.child(icon_button("source", if source { "eye" } else { "code" }).text_color(pal.text_muted).on_click(cx.listener(move |this, _, window, cx| {
                            this.source = !source;
                            this.show(window, cx);
                        })))
                    })
                    .child(icon_button("share", "share-2").text_color(pal.text_muted).on_click(move |_, window, cx| {
                        let answer = hub.read(cx).client.fetch_file(&share);
                        let (name, mime) = (name.clone(), mothr_ui::message::mime_for(&share).unwrap_or_else(|| "application/octet-stream".into()));
                        window
                            .spawn(cx, async move |cx| {
                                let answer = answer.await;
                                let _ = cx.update(|window, cx| match answer {
                                    Ok(bytes) => platform(cx).share_file(File { name, mime, bytes }),
                                    Err(e) => crate::hub::fail(e.to_string(), window, cx),
                                });
                            })
                            .detach();
                    })),
            )
            .child(body)
            .when(cut, |d| d.child(div().flex_none().px(sz(18.)).py(sz(8.)).border_t_1().border_color(pal.border).text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child("Only the start of this file is shown.")))
    }
}
