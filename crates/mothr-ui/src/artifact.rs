//! What an agent made (a document, slides, a page, a picture), as a card in the chat.

use super::kit::*;
use super::tokens::{self, sz};
use gpui_kit::component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenu},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use std::path::{Path, PathBuf};

/// An artifact as the transcript records it.
#[derive(Clone)]
pub struct Shown {
    pub title: String,
    pub kind: ArtifactKind,
    pub path: PathBuf,
    pub versions: Vec<ArtifactVersion>,
    /// The page, for a link.
    pub url: Option<String>,
}

/// The artifact `entry` of a chat.
pub fn find_in(session: &SessionState, entry: &str) -> Option<Shown> {
    session.entries.iter().find_map(|e| match e {
        Entry::Artifact { id, title, kind, path, versions, url, .. } if id == entry => Some(Shown { title: title.clone(), kind: *kind, path: path.clone(), versions: versions.clone(), url: url.clone() }),
        _ => None,
    })
}

impl Shown {
    /// A file from the chat's list ([`super::files`]), which may have no card.
    pub fn of(file: &ChatFile) -> Self {
        Self { title: file.title.clone(), kind: file.kind, path: file.path.clone(), versions: file.versions.clone(), url: file.url.clone() }
    }
}

pub fn kind_icon(kind: ArtifactKind) -> &'static str {
    match kind {
        ArtifactKind::Document => "file-text",
        ArtifactKind::Slides => "presentation",
        ArtifactKind::Html => "globe",
        ArtifactKind::Image => "image",
        ArtifactKind::Link => "palette",
        ArtifactKind::Other => "file",
    }
}

pub fn file_label(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The file an artifact is right now: an earlier copy or the live file.
pub fn source_of(shown: &Shown, version: Option<usize>) -> PathBuf {
    match version {
        Some(v) if v >= 1 && v <= shown.versions.len() => shown.versions[v - 1].file.clone(),
        _ => shown.path.clone(),
    }
}

/// The compact card the transcript shows for an artifact: a click opens it, `export` fills the
/// download button's menu.
pub fn card(entry: &str, shown: &Shown, export: impl Fn(PopupMenu, &mut App) -> PopupMenu + 'static, on_open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static, pal: &tokens::Palette) -> impl IntoElement {
    let pal = *pal;
    let kind = shown.kind;
    let meta = match (shown.versions.len(), &shown.url) {
        (_, Some(url)) => format!("Web page · {}", url.trim_start_matches("https://").split(['#', '?']).next().unwrap_or_default()),
        (0 | 1, None) => format!("{} · {}", kind.label(), file_label(&shown.path)),
        (n, None) => format!("{} · {} · {n} versions", kind.label(), file_label(&shown.path)),
    };
    let id = SharedString::from(format!("artifact-card-{}", entry));
    h_flex()
        .id(id)
        .w_full()
        .max_w(sz(520.))
        .gap(sz(12.))
        .p(sz(10.))
        .items_center()
        .rounded(sz(tokens::radius::LG))
        .border_1()
        .border_color(pal.border)
        .bg(pal.surface)
        .cursor_pointer()
        .hover(move |d| d.bg(pal.surface_hover).border_color(pal.border_strong))
        .on_click(on_open)
        .child(
            div()
                .flex_none()
                .size(sz(36.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(sz(tokens::radius::MD))
                .bg(pal.brand_soft)
                .text_color(pal.brand)
                .child(icon(kind_icon(kind)).size(sz(18.))),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(sz(1.))
                .child(div().truncate().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::MEDIUM).child(shown.title.clone()))
                .child(div().truncate().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(meta)),
        )
        .when(kind != ArtifactKind::Link, |d| {
            d.child(
                Button::new(SharedString::from(format!("artifact-export-{}", entry)))
                    .ghost()
                    .small().tappable()
                    .icon(icon("download"))
                    .tooltip("Export")
                    .dropdown_menu(move |menu, _, cx| export(menu, cx)),
            )
        })
}
