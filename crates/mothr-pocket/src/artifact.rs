//! What an agent made, full screen: documents, slides and pictures are drawn here, web pages and
//! PDFs by the device.

use crate::host::{export_items, host};
use crate::hub::{self, Hub};
use crate::platform::{File, platform};
use crate::shell::{self, Route};
use crate::ui::*;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::DropdownMenu as _,
    text::{TextView, TextViewState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_artifacts::slides::{Deck, parse_deck};
use mothr_client::Client;
use mothr_core::*;
use mothr_ui::artifact::{Shown, source_of};
use mothr_ui::host::Picture;
use mothr_ui::kit::*;
use mothr_ui::message::markdown_style;
use mothr_ui::slides::slide_view;
use mothr_ui::tokens::{self, Palette, sz};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

/// Open an artifact the way its kind is best seen.
pub fn open(hub: &Entity<Hub>, id: SessionId, entry: EntryId, window: &mut Window, cx: &mut App) {
    let Some(shown) = hub.read(cx).chat_file(id, &entry).as_ref().map(Shown::of) else { return };
    if let Some(url) = &shown.url {
        return platform(cx).open_url(url, cx);
    }
    let pdf = extension(&shown.path) == "pdf";
    if shown.kind == ArtifactKind::Html || pdf {
        if platform(cx).show_served(&shown.title, &Client::artifact_route(id, &entry)) {
            return;
        }
        let answer = hub.read(cx).client.artifact(id, &entry, None, None);
        return show_page(shown.title, answer, window, cx);
    }
    shell::open(Route::Artifact(id, entry), window, cx);
}

/// A design as one page, as the computer exports it.
pub fn open_design(hub: &Entity<Hub>, id: SessionId, window: &mut Window, cx: &mut App) {
    if platform(cx).show_served("Design", &Client::design_route(id)) {
        return;
    }
    let answer = hub.read(cx).client.design_page(id);
    show_page("Design".into(), answer, window, cx);
}

fn show_page(title: String, answer: mothr_client::Answer<mothr_client::Download>, window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            let answer = answer.await;
            let _ = cx.update(|window, cx| match answer {
                Ok(d) => platform(cx).show_page(&title, File { name: d.name, mime: d.mime, bytes: d.bytes }),
                Err(e) => hub::fail(e.to_string(), window, cx),
            });
        })
        .detach();
}

/// A picture as large as there is room.
pub fn picture(p: &Picture, pal: &Palette) -> AnyElement {
    match p {
        Picture::File(path) => img(path.clone()).max_w_full().max_h_full().object_fit(ObjectFit::Contain).into_any_element(),
        Picture::Bytes(image) => img(image.clone()).max_w_full().max_h_full().object_fit(ObjectFit::Contain).into_any_element(),
        Picture::Loading => working_dots("picture", pal.brand).into_any_element(),
        Picture::Missing => div().text_color(pal.text_muted).child("Can't show this picture").into_any_element(),
    }
}

enum Body {
    Loading,
    Doc(Entity<TextViewState>),
    Slides(Rc<Deck>),
    Picture,
    Nothing(String),
}

pub struct ArtifactPage {
    id: SessionId,
    entry: EntryId,
    hub: Entity<Hub>,
    /// The version on screen; None = the file as it is now.
    version: Option<usize>,
    /// What `body` was read from: the file, and how many versions there were.
    read: Option<(PathBuf, usize)>,
    body: Body,
    width: Rc<Cell<f32>>,
    _load: Task<()>,
    _sub: Subscription,
}

impl ArtifactPage {
    pub fn new(id: SessionId, entry: EntryId, hub: Entity<Hub>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&hub, |this, _, cx| this.look(cx));
        let mut this = Self { id, entry, hub, version: None, read: None, body: Body::Loading, width: Rc::default(), _load: Task::ready(()), _sub: sub };
        this.look(cx);
        this
    }

    fn shown(&self, cx: &App) -> Option<Shown> {
        self.hub.read(cx).chat_file(self.id, &self.entry).as_ref().map(Shown::of)
    }

    /// Read the file again when there is a new version of it.
    fn look(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(shown) = self.shown(cx) else { return };
        let source = source_of(&shown, self.version);
        let now = (source.clone(), shown.versions.len());
        if self.read.as_ref() == Some(&now) {
            return;
        }
        self.read = Some(now);
        if shown.kind == ArtifactKind::Image {
            self.body = Body::Picture;
            return;
        }
        if !matches!(shown.kind, ArtifactKind::Document | ArtifactKind::Slides) {
            self.body = Body::Nothing(mothr_ui::artifact::file_label(&shown.path));
            return;
        }
        let answer = self.hub.read(cx).client.artifact(self.id, &self.entry, None, self.version);
        self._load = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.body = match answer {
                    Ok(file) => {
                        let text = String::from_utf8_lossy(&file.bytes).into_owned();
                        if shown.kind == ArtifactKind::Slides { Body::Slides(Rc::new(parse_deck(&text))) } else { Body::Doc(cx.new(|cx| TextViewState::markdown(&text, cx).selectable(true))) }
                    }
                    Err(e) => Body::Nothing(e.to_string()),
                };
                cx.notify();
            });
        });
    }

    fn render_slides(&self, deck: &Rc<Deck>, base: PathBuf, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let (width, me) = (self.width.clone(), cx.entity_id());
        let w = self.width.get();
        let measure = canvas(
            move |bounds, _, cx| {
                let now = f32::from(bounds.size.width);
                if (width.replace(now) - now).abs() > 0.5 {
                    cx.notify(me);
                }
            },
            |_, _, _, _| (),
        )
        .absolute()
        .size_full();
        let hub = self.hub.clone();
        let n = deck.slides.len();
        let mut list = scroll("slides").px(sz(14.)).py(sz(14.));
        let mut col = v_flex().relative().w_full().max_w(sz(900.)).mx_auto().gap(sz(16.)).child(measure);
        for (i, s) in deck.slides.iter().enumerate().filter(|_| w > 0.) {
            let picture = |src: &str| {
                let path = base.join(src);
                // One on the web isn't the computer's to give.
                if src.contains("://") { Picture::Missing } else { Hub::picture(&hub, &path, cx) }
            };
            col = col.child(
                v_flex()
                    .gap(sz(6.))
                    .child(div().rounded(sz(tokens::radius::MD)).border_1().border_color(pal.border).overflow_hidden().child(slide_view(s, w - 2., &picture, &pal)))
                    .child(div().px(sz(2.)).text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child(format!("{} of {n}", i + 1)))
                    .when_some(Some(s.notes.clone()).filter(|n| !n.trim().is_empty()), |d, notes| d.child(div().px(sz(2.)).text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(notes))),
            );
        }
        list = list.child(col);
        list.into_any_element()
    }
}

impl Render for ArtifactPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let centre = |what: AnyElement| div().flex_1().min_h_0().flex().items_center().justify_center().child(what).into_any_element();
        let Some(shown) = self.shown(cx) else {
            return v_flex().size_full().child(bar().child(back())).child(centre(empty_state("file", "Not found", "It may have been removed.", cx).into_any_element()));
        };
        let source = source_of(&shown, self.version);
        let body = match &self.body {
            Body::Loading => centre(working_dots("artifact", pal.brand).into_any_element()),
            Body::Nothing(why) => centre(empty_state("file", "No preview", why.clone(), cx).into_any_element()),
            Body::Doc(state) => scroll("doc")
                .child(div().w_full().max_w(sz(760.)).mx_auto().px(sz(20.)).py(sz(18.)).text_size(sz(tokens::text::READ)).child(TextView::new(state).selectable(true).style(markdown_style(cx))))
                .into_any_element(),
            Body::Slides(deck) => self.render_slides(&deck.clone(), source.parent().map(PathBuf::from).unwrap_or_default(), cx),
            Body::Picture => div().flex_1().min_h_0().p(sz(14.)).flex().items_center().justify_center().child(picture(&Hub::picture(&self.hub, &source, cx), &pal)).into_any_element(),
        };
        let n = shown.versions.len();
        let (hub, id, entry, kind, version) = (self.hub.clone(), self.id, self.entry.clone(), shown.kind, self.version);
        let me = cx.weak_entity();
        v_flex()
            .size_full()
            .child(
                title_bar(shown.title.clone(), Some(mothr_ui::artifact::file_label(&shown.path)), &pal)
                    .when(n > 1, |d| {
                        let on = version.unwrap_or(n);
                        d.child(Button::new("version").ghost().tappable().label(format!("v{on}")).dropdown_caret(true).dropdown_menu(move |mut menu, _, _| {
                            for v in (1..=n).rev() {
                                let me = me.clone();
                                let label = if v == n { format!("Version {v} (latest)") } else { format!("Version {v}") };
                                menu = menu.item(mothr_ui::menus::item(label).checked(v == on).on_click(move |_, _, cx| {
                                    let _ = me.update(cx, |this, cx| {
                                        this.version = (v != n).then_some(v);
                                        this.look(cx);
                                    });
                                }));
                            }
                            menu
                        }))
                    })
                    .child(Button::new("export").ghost().w(sz(38.)).h(sz(42.)).icon(icon("share-2").size(sz(18.))).dropdown_menu(move |menu, _, cx| {
                        let menu = export_items(menu, &hub, id, &entry, kind, version);
                        match hub.read(cx).chat_file(id, &entry) {
                            Some(file) => mothr_ui::share::items(menu.separator(), &host(&hub), &file, cx),
                            None => menu,
                        }
                    })),
            )
            .child(h_flex().flex_1().min_h_0().w_full().child(v_flex().size_full().child(body)))
    }
}
