//! The computer's projects: find one, see its chats, look into it.

use crate::files::FileFinder;
use crate::hub::{self, Hub};
use crate::new_chat::Start;
use crate::shell::{self, Route};
use crate::ui::*;
use gpui_kit::component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::ContextMenuExt as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use mothr_ui::kit::*;
use mothr_ui::menus::copy_text;
use mothr_ui::tokens::{self, sz};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

type OnPick = Rc<dyn Fn(Option<ProjectRef>, &mut Window, &mut App)>;

/// Search over the computer's projects: pinned and recent ones first, and found ones as you type.
pub struct ProjectList {
    hub: Entity<Hub>,
    search: Entity<InputState>,
    hits: Vec<ProjectHit>,
    searching: bool,
    /// Offers a chat without a project.
    general: bool,
    pick: OnPick,
    _find: Task<()>,
    _subs: Vec<Subscription>,
}

impl ProjectList {
    pub fn new(hub: Entity<Hub>, pick: impl Fn(Option<ProjectRef>, &mut Window, &mut App) + 'static, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find a project"));
        let subs = vec![
            cx.observe(&hub, |_, _, cx| cx.notify()),
            cx.subscribe_in(&search, window, |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.find(cx);
                }
            }),
        ];
        let mut this = Self { hub, search, hits: vec![], searching: false, general: false, pick: Rc::new(pick), _find: Task::ready(()), _subs: subs };
        this.find(cx);
        this
    }

    pub fn with_general(mut self, on: bool) -> Self {
        self.general = on;
        self
    }

    fn find(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_string();
        self.searching = true;
        self._find = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(120)).await;
            let Ok(answer) = this.update(cx, |this, cx| this.hub.read(cx).client.find_projects(&query, 60)) else { return };
            let hits = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.searching = false;
                if let Ok(hits) = hits {
                    this.hits = hits;
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn render_project(&self, p: &ProjectRef, hit: Option<&ProjectHit>, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let path = hit.map(|h| h.display_path.clone()).filter(|p| !p.is_empty()).unwrap_or_else(|| p.path.display().to_string());
        let (names, paths) = hit.map(|h| (h.name_indices.clone(), h.path_indices.clone())).unwrap_or_default();
        let (pick, chosen) = (self.pick.clone(), p.clone());
        let (menu_hub, menu_project) = (self.hub.clone(), p.clone());
        h_flex()
            .id(SharedString::from(format!("project-{}", p.path.display())))
            .w_full()
            .min_h(sz(58.))
            .px(sz(18.))
            .py(sz(8.))
            .gap(sz(12.))
            .items_center()
            .cursor_pointer()
            .hover(|d| d.bg(pal.surface_hover))
            .active(|d| d.bg(pal.surface_hover))
            .on_click(move |_, window, cx| pick(Some(chosen.clone()), window, cx))
            .child(icon(if p.git_branch.is_some() { "folder-git-2" } else { "folder" }).flex_none().size(sz(19.)).text_color(pal.text_muted))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_size(sz(tokens::text::READ)).child(highlighted(&p.name, &names, pal.text, pal.brand)))
                    .child(div().truncate().text_size(sz(tokens::text::XS)).child(highlighted(&path, &paths, pal.text_faint, pal.brand))),
            )
            .when_some(p.git_branch.clone(), |d, b| {
                d.child(h_flex().flex_none().max_w(sz(120.)).gap(sz(4.)).items_center().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(icon("git-branch").flex_none().size(sz(11.))).child(div().truncate().child(b)))
            })
            .when(p.pinned, |d| d.child(icon("pin").flex_none().size(sz(13.)).text_color(pal.text_faint)))
            .context_menu(move |menu, _, _| {
                let (hub, path, pinned) = (menu_hub.clone(), menu_project.path.clone(), menu_project.pinned);
                let (start, copied) = (path.clone(), path.display().to_string());
                menu.item(mothr_ui::menus::item("New chat here").icon(icon("square-pen")).on_click(move |_, window, cx| shell::open(Route::New(Start { project: Some(start.clone()), ..Default::default() }), window, cx)))
                    .item(mothr_ui::menus::item(if pinned { "Unpin" } else { "Pin" }).icon(icon(if pinned { "pin-off" } else { "pin" })).on_click(move |_, window, cx| hub::command(&hub, AppCommand::PinProject { path: path.clone(), pinned: !pinned }, window, cx)))
                    .item(mothr_ui::menus::item("Copy path").icon(icon("copy")).on_click(move |_, window, cx| copy_text(copied.clone(), window, cx)))
            })
            .into_any_element()
    }
}

fn heading(text: &'static str, pal: &tokens::Palette) -> Div {
    div().px(sz(18.)).pt(sz(14.)).pb(sz(4.)).text_size(sz(tokens::text::SM)).font_weight(FontWeight::MEDIUM).text_color(pal.text_faint).child(text)
}

impl Render for ProjectList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let query = self.search.read(cx).value().trim().to_string();
        let mut list = scroll("projects").pb(sz(20.));
        if query.is_empty() {
            if self.general {
                let pick = self.pick.clone();
                list = list.child(row("general", Some("message-square"), "No project", Some("A general chat, not tied to a folder".into()), &pal).px(sz(18.)).cursor_pointer().on_click(move |_, window, cx| pick(None, window, cx)));
            }
            let store = &self.hub.read(cx).store;
            let (pinned, recent) = (store.pinned_projects.clone(), store.recent_projects.clone());
            let shown: Vec<PathBuf> = pinned.iter().chain(&recent).map(|p| p.path.clone()).collect();
            if !pinned.is_empty() {
                list = list.child(heading("Pinned", &pal)).children(pinned.iter().map(|p| self.render_project(p, None, cx)).collect::<Vec<_>>());
            }
            let recent: Vec<_> = recent.into_iter().filter(|p| !pinned.iter().any(|q| q.path == p.path)).collect();
            if !recent.is_empty() {
                list = list.child(heading("Recent", &pal)).children(recent.iter().map(|p| self.render_project(p, None, cx)).collect::<Vec<_>>());
            }
            let rest: Vec<_> = self.hits.iter().filter(|h| !shown.contains(&h.project.path)).cloned().collect();
            if !rest.is_empty() {
                list = list.child(heading("On this computer", &pal)).children(rest.iter().map(|h| self.render_project(&h.project, Some(h), cx)).collect::<Vec<_>>());
            }
        } else {
            let hits = self.hits.clone();
            if hits.is_empty() && !self.searching {
                list = list.child(div().pt(sz(60.)).flex().justify_center().child(empty_state("search", "Nothing found", format!("No project matches “{query}”."), cx)));
            }
            list = list.children(hits.iter().map(|h| self.render_project(&h.project, Some(h), cx)).collect::<Vec<_>>());
        }
        v_flex()
            .size_full()
            .child(div().flex_none().px(sz(14.)).py(sz(6.)).child(Input::new(&self.search).large().cleanable(true).prefix(icon("search").size(sz(15.)).text_color(pal.text_faint))))
            .child(list)
    }
}

/// The projects tab.
pub struct ProjectsPage {
    hub: Entity<Hub>,
    list: Entity<ProjectList>,
}

impl ProjectsPage {
    pub fn new(hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let open = |p: Option<ProjectRef>, window: &mut Window, cx: &mut App| {
            if let Some(p) = p {
                shell::open_only(Route::Project(p.path), window, cx);
            }
        };
        let list = cx.new(|cx| ProjectList::new(hub.clone(), open, window, cx));
        Self { hub, list }
    }
}

impl Render for ProjectsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let hub = self.hub.clone();
        v_flex()
            .size_full()
            .child(tab_bar("Projects").child(icon_button("rescan", "refresh-cw").text_color(pal.text_muted).on_click(move |_, window, cx| hub::command(&hub, AppCommand::RescanProjects, window, cx))))
            .child(div().flex_1().min_h_0().child(self.list.clone()))
    }
}

/// One project: its chats, and its files.
pub struct ProjectPage {
    path: PathBuf,
    hub: Entity<Hub>,
    finder: Entity<FileFinder>,
    _sub: Subscription,
}

impl ProjectPage {
    pub fn new(path: PathBuf, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&hub, |_, _, cx| cx.notify());
        let finder = cx.new(|cx| FileFinder::new(path.clone(), hub.clone(), window, cx));
        Self { path, hub, finder, _sub: sub }
    }
}

impl Render for ProjectPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let store = &self.hub.read(cx).store;
        let project = store.project_ref(&self.path.display().to_string());
        let mut chats: Vec<&SessionState> = store.sessions.values().map(|s| &**s).filter(|s| s.meta.parent.is_none() && (s.meta.project == self.path || s.meta.extra_projects.contains(&self.path))).collect();
        chats.sort_by_key(|s| std::cmp::Reverse(s.meta.updated_at));
        let finding = self.finder.read(cx).finding(cx);
        let (start, pin, browse) = (self.path.clone(), (self.hub.clone(), self.path.clone(), project.pinned), self.path.clone());
        let mut body = scroll("project").pb(sz(24.));
        if !finding {
            let mut rows = vec![];
            for s in chats.iter().take(20) {
                let id = s.meta.id;
                rows.push(mothr_ui::chats::row(&s.meta, crate::chats::subagents(store, id), mothr_ui::chats::Backing::Own, cx).on_click(move |_, window, cx| shell::open(Route::Chat(id), window, cx)).into_any_element());
            }
            body = body
                .child(div().px(sz(14.)).pt(sz(6.)).child(group(
                    None,
                    vec![link_row("browse", Some("folder-open"), "Browse files", Some(self.path.display().to_string()), &pal, move |_, window, cx| shell::open(Route::Folder(browse.clone(), String::new()), window, cx)).into_any_element()],
                    &pal,
                )))
                .when(!rows.is_empty(), |d| d.child(heading("Chats", &pal)))
                .children(rows);
        }
        v_flex()
            .size_full()
            .child(
                title_bar(project.name.clone(), project.git_branch.clone().map(|b| format!("on {b}")), &pal)
                    .child(icon_button("pin", if project.pinned { "pin-off" } else { "pin" }).text_color(pal.text_muted).on_click(move |_, window, cx| {
                        let (hub, path, pinned) = &pin;
                        hub::command(hub, AppCommand::PinProject { path: path.clone(), pinned: !pinned }, window, cx);
                    }))
                    .child(Button::new("new-here").primary().icon(icon("square-pen")).tappable().label("New chat").on_click(move |_, window, cx| shell::open(Route::New(Start { project: Some(start.clone()), ..Default::default() }), window, cx))),
            )
            .child(self.finder.clone())
            .when(!finding, |d| d.child(body))
    }
}
