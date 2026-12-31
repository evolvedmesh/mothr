//! The Artifact panel: what an agent made (a document, slides, a page, a picture), beside the
//! chat, with export. The chat shows a card for each artifact (`mothr_ui::artifact::card`); the panel opens
//! when one arrives and again from its card.

use super::kit::*;
pub use mothr_ui::artifact::Shown;
use mothr_ui::artifact::{file_label, kind_icon, source_of};
use super::tokens::{self, sz};
use super::web_pane::{Target as WebTarget, WebPane};
use crate::store::Store;
use gpui_kit::component::{
    Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    notification::Notification,
    text::{TextView, TextViewState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_artifacts::{Deck, Format};
use mothr_ui::host::Picture;
use mothr_ui::slides::slide_view;
use mothr_core::*;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use mothr_client::local::HubClient;

pub enum ArtifactEvent {
    Close,
    /// Show the list of everything the chat made in its place.
    Files,
}

mod commands;
pub use commands::export_commands;

impl EventEmitter<ArtifactEvent> for ArtifactPanel {}

/// The artifact `entry` of chat `session`, or a file it only wrote.
pub fn find(store: &Store, session: SessionId, entry: &str) -> Option<Shown> {
    store.chat_file(session, entry).as_ref().map(Shown::of)
}

// ------------------------------------------------------------------ export

/// What an export menu needs to find the artifact again.
#[derive(Clone)]
pub struct Target {
    pub store: Entity<Store>,
    pub session: SessionId,
    pub entry: EntryId,
    /// An earlier state (counting from 1), or the file as it is.
    pub version: Option<usize>,
}

/// The export formats of `kind` as menu items.
pub fn export_items(menu: PopupMenu, kind: ArtifactKind, target: Target) -> PopupMenu {
    let mut menu = menu;
    for format in mothr_artifacts::formats(kind) {
        let why = mothr_artifacts::unavailable(kind, format);
        let t = target.clone();
        let label = match why {
            Some(w) => format!("{}  ({w})", format.label(kind)),
            None => format.label(kind).to_string(),
        };
        let item = PopupMenuItem::new(label).icon(icon(if format == Format::Source { "file-down" } else { "download" })).disabled(why.is_some()).on_click(move |_, window, cx| save_as(&t, format, window, cx));
        menu = menu.item(item);
    }
    if matches!(kind, ArtifactKind::Document | ArtifactKind::Slides) {
        let t = target;
        menu = menu.separator().item(PopupMenuItem::new("Copy Markdown").icon(icon("copy")).on_click(move |_, window, cx| copy_source(&t, window, cx)));
    }
    menu
}

fn copy_source(t: &Target, window: &mut Window, cx: &mut App) {
    let Some(shown) = find(t.store.read(cx), t.session, &t.entry) else { return };
    let hub = t.store.read(cx).hub.clone();
    match crate::repo::fetch_now(&hub, &source_of(&shown, t.version)).and_then(|p| Ok(std::fs::read_to_string(p)?)) {
        Ok(text) => {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            window.push_notification(Notification::info("Markdown copied"), cx);
        }
        Err(e) => window.push_notification(Notification::error(format!("Couldn't read the file: {e}")), cx),
    }
}

/// Ask where to save, make `format` of the artifact in the background and write it.
pub fn save_as(t: &Target, format: Format, window: &mut Window, cx: &mut App) {
    let Some(shown) = find(t.store.read(cx), t.session, &t.entry) else { return };
    let source = source_of(&shown, t.version);
    let base = shown.path.parent().map(Path::to_path_buf).unwrap_or_default();
    let name = mothr_artifacts::file_name(&shown.title, format, &shown.path);
    let downloads = home_dir().join("Downloads");
    let dir = if downloads.is_dir() { downloads } else { base.clone() };
    let rx = cx.prompt_for_new_path(&dir, Some(&name));
    let (title, kind) = (shown.title.clone(), shown.kind);
    let hub = t.store.read(cx).hub.clone();
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(target))) = rx.await else { return };
            let out = target.clone();
            let made = cx
                .background_executor()
                .spawn(async move {
                    // Another computer's file comes here first.
                    let (source, base) = if hub.is_local() {
                        (source, base)
                    } else {
                        let local = crate::repo::fetch_now(&hub, &source)?;
                        let dir = local.parent().map(Path::to_path_buf).unwrap_or_default();
                        (local, dir)
                    };
                    let bytes = mothr_artifacts::export(kind, &source, &base, &title, format)?;
                    std::fs::write(&out, bytes)?;
                    anyhow::Ok(())
                })
                .await;
            let _ = cx.update(|window, cx| match made {
                Ok(()) => window.push_notification(Notification::info(format!("Saved {}", file_label(&target))), cx),
                Err(e) => window.push_notification(Notification::error(format!("Couldn't export: {e:#}")), cx),
            });
        })
        .detach();
}

/// Open the file at `path` on the hub's computer with this computer's app for it. Another
/// computer's comes here first.
pub fn open_with_system(hub: &Arc<HubClient>, path: &Path, window: &mut Window, cx: &mut App) {
    if hub.is_local() {
        return cx.open_with_system(path);
    }
    let (hub, path) = (hub.clone(), path.to_path_buf());
    window
        .spawn(cx, async move |cx| {
            let got = cx.background_executor().spawn(async move { crate::repo::fetch_now(&hub, &path) }).await;
            let _ = cx.update(|window, cx| match got {
                Ok(local) => cx.open_with_system(&local),
                Err(e) => window.push_notification(Notification::error(format!("Couldn't get the file: {e:#}")), cx),
            });
        })
        .detach();
}

/// Ask where to save, and put every file of chat `id` there as one zip.
pub fn save_all(store: &Entity<Store>, id: SessionId, window: &mut Window, cx: &mut App) {
    let s = store.read(cx);
    let title = s.session(id).map(|s| s.meta.title.clone()).unwrap_or_default();
    let hub = s.hub.clone();
    let name = mothr_artifacts::file_name(&format!("{title} files"), Format::Source, Path::new("files.zip"));
    let downloads = home_dir().join("Downloads");
    let rx = cx.prompt_for_new_path(&if downloads.is_dir() { downloads } else { home_dir() }, Some(&name));
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(target))) = rx.await else { return };
            let out = target.clone();
            let made = cx.background_executor().spawn(async move { anyhow::Ok(std::fs::write(&out, hub.chat_files_zip(id)?)?) }).await;
            let _ = cx.update(|window, cx| match made {
                Ok(()) => window.push_notification(Notification::info(format!("Saved {}", file_label(&target))), cx),
                Err(e) => window.push_notification(Notification::error(format!("Couldn't save the files: {e:#}")), cx),
            });
        })
        .detach();
}

// ------------------------------------------------------------------ panel

enum Body {
    Loading,
    Missing,
    Doc(Entity<TextViewState>),
    Slides(Deck),
    /// A web page: a picture of it when a browser can make one.
    Page(Option<PathBuf>),
    Image,
    Other,
}

pub struct ArtifactPanel {
    session: SessionId,
    entry: EntryId,
    store: Entity<Store>,
    /// An earlier state being looked at (counting from 1); the file as it is when `None`.
    version: Option<usize>,
    shown: Option<Shown>,
    body: Body,
    /// The file the body was read from, and its modification time then.
    stamp: Option<(PathBuf, Option<SystemTime>)>,
    /// The hub the chat is on: its computer's files are fetched, not read.
    hub: Arc<HubClient>,
    /// When another computer's file was last asked about, and what it said.
    stat: Option<(PathBuf, Instant, Option<SystemTime>)>,
    slide: usize,
    /// Width and height of the area the slides and pictures fill, measured while painting.
    room: Rc<Cell<(f32, f32)>>,
    used_room: (f32, f32),
    focus: FocusHandle,
    /// The pane that shows a link's page in the Mothr window.
    web: Option<Entity<WebPane>>,
    _load: Task<()>,
    _watch: Task<()>,
    _subs: Vec<Subscription>,
}

impl ArtifactPanel {
    pub fn new(session: SessionId, entry: EntryId, store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let subs = vec![cx.observe(&store, |this, _, cx| this.sync(cx))];
        // The agent may change the file while the panel is open: look for it twice a second.
        let watch = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(600)).await;
                if this.update(cx, |this, cx| this.sync(cx)).is_err() {
                    break;
                }
            }
        });
        let hub = store.read(cx).hub.clone();
        let mut this = Self {
            session,
            entry,
            store,
            hub,
            stat: None,
            version: None,
            shown: None,
            body: Body::Loading,
            stamp: None,
            // Developer hook for screenshots: MOTHR_DEV_SLIDE=<n> starts on slide n (from 1).
            slide: std::env::var("MOTHR_DEV_SLIDE").ok().and_then(|v| v.parse::<usize>().ok()).map_or(0, |n| n.saturating_sub(1)),
            room: Rc::new(Cell::new((0., 0.))),
            used_room: (0., 0.),
            focus: cx.focus_handle(),
            web: None,
            _load: Task::ready(()),
            _watch: watch,
            _subs: subs,
        };
        this.sync(cx);
        this
    }

    /// Show another artifact of the chat, or of one of its subagents.
    pub fn show(&mut self, session: SessionId, entry: EntryId, cx: &mut Context<Self>) {
        if (self.session, &self.entry) != (session, &entry) {
            (self.session, self.entry) = (session, entry);
            self.shown = None;
            self.version = None;
            self.slide = 0;
            self.stamp = None;
            self.body = Body::Loading;
            self.sync(cx);
        }
    }

    /// The file being looked at, where the hub's computer has it.
    fn source(&self) -> Option<PathBuf> {
        self.shown.as_ref().map(|s| source_of(s, self.version))
    }

    /// The file to read here: the same one for a hub on this computer, else the copy kept of it
    /// (fetched when the file is loaded).
    fn file(&self) -> Option<PathBuf> {
        self.source().map(|p| if self.hub.is_local() { p } else { crate::repo::cache_path(&self.hub.origin(), &p) })
    }

    /// When the file changed. For another computer's, asked at most every two seconds.
    fn modified(&mut self, file: &Path) -> Option<SystemTime> {
        if self.hub.is_local() {
            return std::fs::metadata(file).and_then(|m| m.modified()).ok();
        }
        match &self.stat {
            Some((p, at, mtime)) if p == file && at.elapsed() < Duration::from_secs(2) => *mtime,
            _ => {
                let mtime = crate::repo::modified(&self.hub, file);
                self.stat = Some((file.to_path_buf(), Instant::now(), mtime));
                mtime
            }
        }
    }

    /// Notice a changed entry or file, and read it again.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let shown = find(self.store.read(cx), self.session, &self.entry);
        let Some(shown) = shown else {
            if self.shown.take().is_some() {
                self.body = Body::Missing;
                cx.notify();
            }
            return;
        };
        let changed_entry = self.shown.as_ref().is_none_or(|s| s.path != shown.path || s.kind != shown.kind || s.title != shown.title || s.versions.len() != shown.versions.len());
        let is_link = shown.kind == ArtifactKind::Link;
        self.shown = Some(shown);
        if is_link {
            // Nothing to read: the page is in the web window.
            cx.notify();
            return;
        }
        if self.version.is_some_and(|v| v > self.shown.as_ref().map_or(0, |s| s.versions.len())) {
            self.version = None;
        }
        let Some(file) = self.source() else { return };
        let mtime = self.modified(&file);
        let stale = self.stamp.as_ref() != Some(&(file.clone(), mtime));
        if changed_entry || stale || self.room_changed() {
            self.stamp = Some((file, mtime));
            self.load(cx);
            cx.notify();
        }
    }

    /// Pictures of web pages are made for the room there is.
    fn room_changed(&self) -> bool {
        matches!(self.body, Body::Page(_)) && {
            let (w, h) = self.room.get();
            (w - self.used_room.0).abs() > 120. || (h - self.used_room.1).abs() > 120.
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (Some(shown), Some(source), Some(file)) = (self.shown.clone(), self.source(), self.file()) else { return };
        let hub = self.hub.clone();
        let kind = shown.kind;
        if kind == ArtifactKind::Link {
            return;
        }
        let (room_w, room_h) = self.room.get();
        self.used_room = (room_w, room_h);
        self._load = cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    // Another computer's file comes first (over the copy of an earlier look).
                    if !hub.is_local() && crate::repo::fetch_now(&hub, &source).is_err() {
                        return Err(());
                    }
                    match kind {
                        ArtifactKind::Document | ArtifactKind::Slides => std::fs::read_to_string(&file).map(Loaded::Text).map_err(|_| ()),
                        ArtifactKind::Html => Ok(Loaded::Page(snapshot_of(&file, room_w, room_h))),
                        ArtifactKind::Image => file.is_file().then_some(Loaded::Image).ok_or(()),
                        ArtifactKind::Other | ArtifactKind::Link => file.is_file().then_some(Loaded::Other).ok_or(()),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.body = match loaded {
                    Err(()) => Body::Missing,
                    Ok(Loaded::Text(text)) if kind == ArtifactKind::Slides => {
                        let deck = mothr_artifacts::parse_deck(&text);
                        this.slide = this.slide.min(deck.slides.len().saturating_sub(1));
                        Body::Slides(deck)
                    }
                    Ok(Loaded::Text(text)) => match &mut this.body {
                        Body::Doc(state) => {
                            let state = state.clone();
                            state.update(cx, |s, cx| s.set_text(&text, cx));
                            Body::Doc(state)
                        }
                        _ => Body::Doc(cx.new(|cx| TextViewState::markdown(&text, cx).selectable(true))),
                    },
                    Ok(Loaded::Page(shot)) => Body::Page(shot),
                    Ok(Loaded::Image) => Body::Image,
                    Ok(Loaded::Other) => Body::Other,
                };
                cx.notify();
            });
        });
    }

    fn target(&self) -> Target {
        Target { store: self.store.clone(), session: self.session, entry: self.entry.clone(), version: self.version }
    }

    fn go(&mut self, to: usize, cx: &mut Context<Self>) {
        if let Body::Slides(deck) = &self.body {
            let last = deck.slides.len().saturating_sub(1);
            self.slide = to.min(last);
            cx.notify();
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let last = match &self.body {
            Body::Slides(d) => d.slides.len().saturating_sub(1),
            _ => return,
        };
        match ev.keystroke.key.as_str() {
            "right" | "down" | "pagedown" | "space" => self.go(self.slide + 1, cx),
            "left" | "up" | "pageup" => self.go(self.slide.saturating_sub(1), cx),
            "home" => self.go(0, cx),
            "end" => self.go(last, cx),
            _ => {}
        }
    }

    fn open_file(&self, cx: &mut App) {
        if let Some(f) = self.file() {
            cx.open_with_system(&f);
        }
    }

    /// The way back to everything the chat made.
    fn back_to_files(&self, cx: &mut Context<Self>) -> Button {
        Button::new("artifact-files").ghost().small().icon(icon("arrow-left")).tooltip("All files of this chat").on_click(cx.listener(|_, _, _, cx| cx.emit(ArtifactEvent::Files)))
    }

    /// Its public link: made, shown and ended in a dialog.
    fn share(&self, window: &mut Window, cx: &mut App) {
        if let Some(file) = self.store.read(cx).chat_file(self.session, &self.entry) {
            mothr_ui::share::open(super::host::host(&self.store), file, window, cx);
        }
    }

    fn is_shared(&self, cx: &App) -> bool {
        self.store.read(cx).shares.of(self.session, &self.entry).is_some()
    }

    fn render_header(&self, shown: &Shown, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let kind = shown.kind;
        let n = shown.versions.len();
        let version = self.version;
        let me = cx.entity().downgrade();
        let target = self.target();
        h_flex()
            .flex_none()
            .h(sz(48.))
            .px(sz(8.))
            .gap(sz(6.))
            .items_center()
            .border_b_1()
            .border_color(pal.border)
            .child(self.back_to_files(cx))
            .child(icon(kind_icon(kind)).flex_none().size(sz(16.)).text_color(pal.text_muted))
            .child(div().min_w_0().truncate().text_size(sz(tokens::text::LG)).font_weight(FontWeight::SEMIBOLD).child(shown.title.clone()))
            .child(div().flex_none().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child(kind.label()))
            .child(div().flex_1())
            .when(n > 1, |d| {
                let label = match version {
                    Some(v) => format!("Version {v} of {n}"),
                    None => "Latest".to_string(),
                };
                let dates: Vec<String> = shown.versions.iter().map(|v| relative_time(v.at)).collect();
                d.child(Button::new("artifact-version").ghost().small().label(label).icon(icon("clock")).tooltip("Earlier versions").dropdown_menu(move |menu, _, _| {
                    let mut menu = menu;
                    let me2 = me.clone();
                    menu = menu.item(PopupMenuItem::new("Latest").checked(version.is_none()).on_click(move |_, _, cx| {
                        me2.update(cx, |this, cx| this.pick_version(None, cx)).ok();
                    }));
                    for v in (1..=n).rev() {
                        let me2 = me.clone();
                        menu = menu.item(PopupMenuItem::new(format!("Version {v}  ·  {}", dates[v - 1])).checked(version == Some(v)).on_click(move |_, _, cx| {
                            me2.update(cx, |this, cx| this.pick_version(Some(v), cx)).ok();
                        }));
                    }
                    menu
                }))
            })
            .child({
                let shared = self.is_shared(cx);
                Button::new("artifact-share")
                    .ghost()
                    .small()
                    .icon(icon(if shared { "globe" } else { "link" }).when(shared, |i| i.text_color(pal.brand)))
                    .tooltip(if shared { "Shared with a link" } else { "Share with a link" })
                    .on_click(cx.listener(|this, _, window, cx| this.share(window, cx)))
            })
            .child(Button::new("artifact-export").small().icon(icon("download")).label("Export").dropdown_menu(move |menu, _, _| export_items(menu, kind, target.clone())))
            .child(Button::new("artifact-open").ghost().small().icon(icon("external-link")).tooltip("Open the file").on_click(cx.listener(|this, _, _, cx| this.open_file(cx))))
            .child(
                Button::new("artifact-reveal")
                    .ghost()
                    .small()
                    .icon(icon("folder-open"))
                    .disabled(!self.hub.is_local())
                    .tooltip(if self.hub.is_local() { "Show in folder" } else { "The file is on another computer" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(f) = this.file() {
                            cx.reveal_path(&f);
                        }
                    })),
            )
            .child(Button::new("artifact-close").ghost().small().icon(icon("x")).tooltip("Close").on_click(cx.listener(|_, _, _, cx| cx.emit(ArtifactEvent::Close))))
    }

    fn pick_version(&mut self, v: Option<usize>, cx: &mut Context<Self>) {
        self.version = v;
        self.stamp = None;
        self.sync(cx);
    }

    /// The area slides, pages and pictures fill; it reports its size back while painting.
    fn room(&self, content: impl IntoElement) -> impl IntoElement {
        let cell = self.room.clone();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                canvas(
                    move |bounds, window, _| {
                        let now = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                        if now != cell.get() {
                            cell.set(now);
                            window.refresh();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(content)
    }

    fn render_slides(&self, deck: &Deck, shown: &Shown, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let n = deck.slides.len();
        let at = self.slide.min(n.saturating_sub(1));
        let Some(slide) = deck.slides.get(at) else { return empty_state("presentation", "No slides", "The file has no slides yet.", cx).into_any_element() };
        let base = shown.path.parent().map(Path::to_path_buf).unwrap_or_default();
        let picture = move |src: &str| Picture::File(if Path::new(src).is_absolute() { PathBuf::from(src) } else { base.join(src) });
        let (room_w, room_h) = self.room.get();
        // The stage is as wide as the room allows at 16:9, leaving space for the strip below.
        let reserved = f32::from(sz(150.));
        let pad = f32::from(sz(20.));
        let stage_w = (room_w - pad * 2.).min((room_h - reserved).max(60.) * 16. / 9.).max(120.);
        let notes = slide.notes.clone();
        let mut strip = h_flex().id("slide-strip").flex_none().gap(sz(8.)).px(sz(16.)).py(sz(10.)).overflow_x_scroll().border_t_1().border_color(pal.border);
        for (i, s) in deck.slides.iter().enumerate() {
            let selected = i == at;
            strip = strip.child(
                div()
                    .id(ElementId::Name(format!("slide-thumb-{i}").into()))
                    .flex_none()
                    .rounded(sz(tokens::radius::SM))
                    .border_2()
                    .border_color(if selected { pal.brand } else { pal.border })
                    .cursor_pointer()
                    .hover(move |d| d.border_color(if selected { pal.brand } else { pal.border_strong }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.go(i, cx);
                        window.focus(&this.focus, cx);
                    }))
                    .child(slide_view(s, f32::from(sz(96.)), &picture, &pal)),
            );
        }
        let controls = h_flex()
            .flex_none()
            .gap(sz(6.))
            .items_center()
            .justify_center()
            .child(Button::new("slide-prev").ghost().small().icon(icon("chevron-left")).disabled(at == 0).tooltip("Previous  (←)").on_click(cx.listener(move |this, _, _, cx| this.go(at.saturating_sub(1), cx))))
            .child(div().min_w(sz(56.)).text_center().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(format!("{} / {n}", at + 1)))
            .child(Button::new("slide-next").ghost().small().icon(icon("chevron-right")).disabled(at + 1 >= n).tooltip("Next  (→)").on_click(cx.listener(move |this, _, _, cx| this.go(at + 1, cx))));
        v_flex()
            .size_full()
            .child(
                self.room(
                    v_flex().size_full().items_center().justify_center().gap(sz(10.)).child(div().rounded(sz(tokens::radius::MD)).border_1().border_color(pal.border).overflow_hidden().child(slide_view(slide, stage_w, &picture, &pal))).child(controls),
                ),
            )
            .when(!notes.is_empty(), |d| {
                d.child(div().flex_none().max_h(sz(72.)).overflow_hidden().px(sz(20.)).pb(sz(6.)).text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(format!("Notes: {notes}")))
            })
            .child(strip)
            .into_any_element()
    }

    fn render_body(&self, shown: &Shown, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let path = shown.path.display().to_string();
        match &self.body {
            Body::Loading => div().size_full().into_any_element(),
            Body::Missing => empty_state("file-question", "The file is gone", path, cx).into_any_element(),
            Body::Doc(state) => div()
                .id("artifact-doc")
                .size_full()
                .overflow_y_scroll()
                .child(div().w_full().max_w(sz(720.)).mx_auto().px(sz(28.)).py(sz(24.)).child(TextView::new(state).selectable(true).style(mothr_ui::message::markdown_style(cx))))
                .into_any_element(),
            Body::Slides(deck) => self.render_slides(deck, shown, cx),
            Body::Image => {
                let file = self.file().unwrap_or_default();
                self.room(div().size_full().p(sz(20.)).flex().items_center().justify_center().child(img(file).max_w_full().max_h_full().object_fit(ObjectFit::Contain).with_fallback(|| div().child("Can't preview this image").into_any_element())))
                    .into_any_element()
            }
            Body::Page(shot) => {
                let live = shown.path.clone();
                v_flex()
                    .size_full()
                    .child(self.room(match shot {
                        Some(shot) => div()
                            .id("artifact-page")
                            .size_full()
                            .overflow_y_scroll()
                            .p(sz(16.))
                            .child(img(shot.clone()).w_full().rounded(sz(tokens::radius::MD)).border_1().border_color(pal.border))
                            .into_any_element(),
                        None => empty_state("globe", "Web page", "Open it in a window to see it and use it.", cx).into_any_element(),
                    }))
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(sz(8.))
                            .px(sz(16.))
                            .py(sz(10.))
                            .items_center()
                            .border_t_1()
                            .border_color(pal.border)
                            .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child(if shot.is_some() { "A still picture of the page" } else { "Web pages open in a window of their own" }))
                            .child(Button::new("page-open").primary().small().icon(icon("app-window")).label("Open page").on_click(move |_, _, cx| crate::webview::open_file(&live, cx))),
                    )
                    .into_any_element()
            }
            Body::Other => empty_state("file", "No preview for this file", path, cx)
                .child(Button::new("other-open").small().label("Open the file").on_click(cx.listener(|this, _, _, cx| this.open_file(cx))))
                .into_any_element(),
        }
    }
}

enum Loaded {
    Text(String),
    Page(Option<PathBuf>),
    Image,
    Other,
}

/// A picture of the web page at `file`, kept in the temp folder, when a browser can make one.
fn snapshot_of(file: &Path, width: f32, height: f32) -> Option<PathBuf> {
    let browser = mothr_artifacts::chromium::find()?;
    let (w, h) = ((width as u32).clamp(480, 1600), (height as u32).clamp(320, 1200));
    let bytes = mothr_artifacts::chromium::screenshot(&browser, file, w.max(900), h.max(600)).ok()?;
    let out = std::env::temp_dir().join(format!("mothr-page-{}-{}.png", std::process::id(), bytes.len() ^ (w as usize) ^ file.to_string_lossy().len()));
    // A new name each time so the image cache doesn't hold the old picture.
    let out = out.with_file_name(format!("{}-{}.png", out.file_stem()?.to_string_lossy(), SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)));
    std::fs::write(&out, bytes).ok()?;
    Some(out)
}

impl Render for ArtifactPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let Some(shown) = self.shown.clone() else {
            return v_flex().size_full().bg(pal.bg).child(empty_state("file-question", "Nothing to show", "This artifact is no longer in the chat.", cx)).into_any_element();
        };
        if let (ArtifactKind::Link, Some(url)) = (shown.kind, shown.url.clone()) {
            let pane = self.web.get_or_insert_with(|| cx.new(|cx| WebPane::new("claude".into(), "Claude · Mothr".into(), false, cx))).clone();
            let target = WebTarget { label: shown.title.clone(), detail: url.trim_start_matches("https://").to_string(), url, icon: "palette" };
            pane.update(cx, |p, cx| p.set_targets(vec![target], window, cx));
            return v_flex()
                .id("artifact-panel")
                .size_full()
                .bg(pal.bg)
                .child(
                    h_flex()
                        .flex_none()
                        .h(sz(48.))
                        .px(sz(8.))
                        .gap(sz(8.))
                        .items_center()
                        .border_b_1()
                        .border_color(pal.border)
                        .child(self.back_to_files(cx))
                        .child(div().min_w_0().truncate().text_size(sz(tokens::text::LG)).font_weight(FontWeight::SEMIBOLD).child(shown.title.clone()))
                        .child(div().flex_none().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child("On claude.ai"))
                        .child(div().flex_1())
                        .child(Button::new("artifact-close").ghost().small().icon(icon("x")).tooltip("Close").on_click(cx.listener(|_, _, _, cx| cx.emit(ArtifactEvent::Close)))),
                )
                .child(div().flex_1().min_h_0().child(pane))
                .into_any_element();
        }
        v_flex()
            .id("artifact-panel")
            .size_full()
            .bg(pal.bg)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.on_key(ev, cx)))
            .child(self.render_header(&shown, cx))
            .child(div().flex_1().min_h_0().child(self.render_body(&shown, cx)))
            .into_any_element()
    }
}

// ------------------------------------------------------------------ slides, drawn natively
