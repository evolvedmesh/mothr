//! Session navigator with smart grouping, search, and pinned projects.

use super::kit::*;
use mothr_ui::chats::{self, Backing, Subagents};
use mothr_ui::news;
use super::split::DraggedChat;
use super::tokens;
use super::workspaces as ws;
use crate::store::Store;
use gpui_kit::component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use gpui_kit::*;
use super::tokens::sz;
use gpui_kit::prelude::FluentBuilder as _;
use mothr_core::*;
use std::collections::BTreeMap;

mod commands;
mod tabs;

use tabs::{Key, Tabs, watch};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GroupMode {
    Smart,
    Project,
    Agent,
    Date,
}

impl GroupMode {
    fn label(self) -> &'static str {
        match self {
            GroupMode::Smart => "Smart",
            GroupMode::Project => "Repo",
            GroupMode::Agent => "Agent",
            GroupMode::Date => "Date",
        }
    }
}

pub enum SidebarEvent {
    Open(SessionId),
    /// Open a chat in a side pane next to the one on screen.
    OpenBeside(SessionId),
    NewChat,
    OpenDesigns,
    OpenProjects,
    /// A pinned project's files.
    OpenProject(ProjectRef),
    NewGeneral,
    NewChatIn(ProjectRef),
    OpenDraft(DraftId),
    DiscardDraft(DraftId),
    OpenWorkspaces,
    OpenSkills,
    OpenRemote,
    /// What the user wants to be told about.
    NotificationSettings,
}

/// An unsent new-chat box, listed until it is sent or discarded.
#[derive(Clone)]
pub struct DraftRow {
    pub id: DraftId,
    pub preview: String,
    pub agent: Option<AgentKind>,
    pub project: String,
    pub active: bool,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

pub struct Sidebar {
    store: Entity<Store>,
    search: Entity<InputState>,
    query: String,
    mode: GroupMode,
    active: Option<SessionId>,
    /// The Design page is showing.
    designs_active: bool,
    /// The Projects page is showing.
    projects_active: bool,
    /// The Workspaces page is showing.
    workspaces_active: bool,
    /// The Skills page is showing.
    skills_active: bool,
    remote_active: bool,
    computers: Option<Entity<crate::computers::Computers>>,
    /// The workspace whose chats were last drawn, and which way the list slides when it changes.
    shown_workspace: Option<(WorkspaceId, usize)>,
    slide: f32,
    drafts: Vec<DraftRow>,
    collapsed: std::collections::HashSet<String>,
    tabs: Tabs,
    _subs: Vec<Subscription>,
}

/// Where the lists of notifications lead.
fn news_go(bar: WeakEntity<Sidebar>) -> news::Go {
    let settings = bar.clone();
    news::Go {
        chat: std::rc::Rc::new(move |path, _, cx| {
            if let Some(id) = path.last().copied() {
                bar.update(cx, |_, cx| cx.emit(SidebarEvent::Open(id))).ok();
            }
        }),
        settings: std::rc::Rc::new(move |_, cx| _ = settings.update(cx, |_, cx| cx.emit(SidebarEvent::NotificationSettings))),
    }
}

/// The bell: everything that is new, on this computer. `boxed` beside New chat, bare in the rail.
pub fn bell(store: &Entity<Store>, bar: WeakEntity<Sidebar>, boxed: bool, cx: &App) -> AnyElement {
    let pal = tokens::p(cx);
    let host = super::host::host(store);
    let count = news::count(&host, None, cx);
    let quiet = boxed && count.new == 0;
    let bell = Button::new("sb-news")
        .ghost()
        .tooltip(news::tip(count))
        .when(boxed, |b| b.size(sz(34.)).rounded(sz(tokens::radius::MD)).border_1().border_color(pal.border_strong))
        .child(icon("bell").size(sz(15.)).text_color(if quiet { pal.text_muted } else { pal.text }));
    let list = news::popover("sb-news-list", bell, Anchor::TopLeft, host, None, news_go(bar))
        // Developer hook: screenshots can't click, so MOTHR_DEV_NEWS=open starts it open.
        .default_open(std::env::var("MOTHR_DEV_NEWS").is_ok_and(|v| v == "open"));
    div().relative().flex_none().child(list).children(news::badge(count, if boxed { -5. } else { -1. }, cx)).into_any_element()
}

impl Sidebar {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search chats"));
        let subs = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |this, s, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.query = s.read(cx).value().to_string();
                    cx.notify();
                }
            }),
        ];
        Self { store, search, query: String::new(), mode: GroupMode::Smart, active: None, designs_active: false, projects_active: false, workspaces_active: false, skills_active: false, remote_active: false, computers: None, shown_workspace: None, slide: 0., drafts: vec![], collapsed: Default::default(), tabs: Tabs::default(), _subs: subs }
    }

    pub fn set_active(&mut self, id: Option<SessionId>, designs: bool, projects: bool, workspaces: bool, skills: bool, cx: &mut Context<Self>) {
        self.active = id;
        self.designs_active = designs;
        self.projects_active = projects;
        self.workspaces_active = workspaces;
        self.skills_active = skills;
        cx.notify();
    }

    pub fn set_remote_active(&mut self, on: bool, cx: &mut Context<Self>) {
        self.remote_active = on;
        cx.notify();
    }

    /// The computers, for the Remote row to count who asks to join.
    pub fn set_computers(&mut self, computers: Entity<crate::computers::Computers>, cx: &mut Context<Self>) {
        cx.observe(&computers, |_, _, cx| cx.notify()).detach();
        self.computers = Some(computers);
    }

    pub fn set_drafts(&mut self, drafts: Vec<DraftRow>, cx: &mut Context<Self>) {
        self.drafts = drafts;
        cx.notify();
    }

    /// The row of the page on screen.
    fn selected(&self) -> Option<Key> {
        let pages = [
            (self.designs_active, "design"),
            (self.projects_active, "projects"),
            (self.workspaces_active, "workspaces"),
            (self.skills_active, "skills"),
            (self.remote_active, "remote"),
        ];
        let page = pages.into_iter().find(|(on, _)| *on).map(|(_, id)| Key::Nav(id));
        page.or(self.active.map(Key::Chat)).or_else(|| self.drafts.iter().find(|d| d.active).map(|d| Key::Draft(d.id)))
    }

    fn render_draft(&self, d: &DraftRow, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let id = d.id;
        let row = chats::draft(id, d.agent, d.preview.clone(), &d.project, Backing::List { active: d.active }, cx)
            .group("draft")
            .on_hover(watch(cx.entity_id()))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::OpenDraft(id))))
            .child(
                div()
                    .id(ElementId::Name(format!("draft-x-{id}").into()))
                    .invisible()
                    .group_hover("draft", |x| x.visible())
                    .p(sz(4.))
                    .rounded(sz(tokens::radius::SM))
                    .hover(|x| x.bg(pal.surface_hover))
                    .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new("Discard draft").build(window, cx))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(SidebarEvent::DiscardDraft(id));
                    }))
                    .child(icon("x").size(sz(12.)).text_color(pal.text_faint)),
            );
        self.tabs.row(Key::Draft(id), row)
    }

    /// The way into a page, with what is worth knowing about it at the end.
    fn render_nav(&self, id: &'static str, icon_name: &'static str, label: &'static str, open: fn() -> SidebarEvent, end: Vec<AnyElement>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let active = self.selected() == Some(Key::Nav(id));
        let row = h_flex()
            .id(ElementId::Name(format!("sb-{id}").into()))
            .mx_2()
            .h(sz(32.))
            .pl(sz(8.))
            .pr(sz(10.))
            .gap(sz(9.))
            .items_center()
            .rounded(sz(tokens::radius::LG))
            .cursor_pointer()
            .on_hover(watch(cx.entity_id()))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(open())))
            // As wide as a chat's mark, so every name in the sidebar starts on one line.
            .child(div().flex_none().w(sz(28.)).flex().justify_center().child(icon(icon_name).size(sz(15.)).text_color(if active { pal.text } else { pal.text_muted })))
            .child(
                div()
                    .flex_1()
                    .text_size(sz(tokens::text::BASE))
                    .text_color(if active { pal.text } else { pal.text.opacity(0.82) })
                    .when(active, |d| d.font_weight(FontWeight::MEDIUM))
                    .child(label),
            )
            .children(end);
        self.tabs.row(Key::Nav(id), row)
    }

    /// The pages above the chats: the Design page carries the state of design agents, Remote says
    /// when a computer asks to join.
    fn render_pages(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let small = |text: String, color: Hsla| div().text_size(sz(tokens::text::XS)).text_color(color).child(text).into_any_element();
        let needs_you = || small("Needs you".into(), pal.warning);
        let count = |n: usize| small(n.to_string(), pal.text_faint);
        let store = self.store.read(cx);

        let designing = |wanted: fn(&SessionStatus) -> bool| store.sessions.iter().any(|s| s.meta.kind == SessionKind::Design && s.meta.parent.is_none() && wanted(&s.meta.status));
        let needs = designing(|s| *s == SessionStatus::NeedsInput);
        let working = designing(|s| matches!(s, SessionStatus::Working | SessionStatus::Starting));
        let status = needs.then_some(SessionStatus::NeedsInput).or(working.then_some(SessionStatus::Working));
        let mut design = vec![];
        design.extend(needs.then(needs_you));
        design.extend(status.map(|s| status_dot("sb-design-dot", &s, cx)));

        let projects = store.project_count.map(count).into_iter().collect();
        let workspaces = vec![count(store.workspaces.len())];
        let enabled = store.skills.iter().filter(|s| s.enabled).count();
        let mut skills = vec![];
        skills.extend((!store.skills_installing.is_empty()).then(|| pulse_dot("sb-skills-dot", pal.brand).into_any_element()));
        skills.extend((enabled > 0).then(|| count(enabled)));
        let asking = self.computers.as_ref().is_some_and(|c| !c.read(cx).remote.joins.is_empty());
        let remote = asking.then(needs_you).into_iter().collect();

        v_flex()
            .gap(sz(2.))
            .child(self.render_nav("design", "palette", "Design", || SidebarEvent::OpenDesigns, design, cx))
            .child(self.render_nav("projects", "folder-git-2", "Repos", || SidebarEvent::OpenProjects, projects, cx))
            .child(self.render_nav("workspaces", "layers", "Workspaces", || SidebarEvent::OpenWorkspaces, workspaces, cx))
            .child(self.render_nav("skills", "puzzle", "Skills", || SidebarEvent::OpenSkills, skills, cx))
            .child(self.render_nav("remote", "screen-share", "Remote", || SidebarEvent::OpenRemote, remote, cx))
    }

    fn groups(&self, store: &Store) -> Vec<(String, Vec<SessionMeta>)> {
        let q = self.query.to_lowercase();
        let workspace = store.active_workspace_id();
        let mut metas: Vec<SessionMeta> = store
            .sessions
            .iter()
            .map(|s| s.meta.clone())
            .filter(|m| m.parent.is_none() && m.kind != SessionKind::Design)
            .filter(|m| store.workspace_of(m) == workspace)
            .filter(|m| {
                q.is_empty()
                    || m.title.to_lowercase().contains(&q)
                    || m.projects().any(|p| folder_name(p).to_lowercase().contains(&q))
                    || m.agent.display_name().to_lowercase().contains(&q)
            })
            .collect();
        metas.sort_by(SessionMeta::list_order);

        let mut out: Vec<(String, Vec<SessionMeta>)> = vec![];
        let push = |name: String, m: SessionMeta, out: &mut Vec<(String, Vec<SessionMeta>)>| {
            if let Some(g) = out.iter_mut().find(|(n, _)| *n == name) {
                g.1.push(m);
            } else {
                out.push((name, vec![m]));
            }
        };
        let date_bucket = |m: &SessionMeta| -> String {
            let days = (chrono::Local::now().date_naive() - m.updated_at.with_timezone(&chrono::Local).date_naive()).num_days();
            match days {
                0 => "Today".into(),
                1 => "Yesterday".into(),
                2..=6 => "This week".into(),
                7..=30 => "This month".into(),
                _ => "Older".into(),
            }
        };
        match self.mode {
            GroupMode::Smart => {
                // Pinned → Needs you → Working → custom groups → by recency.
                for m in metas {
                    let g = if m.pinned {
                        "Pinned".to_string()
                    } else if m.status == SessionStatus::NeedsInput {
                        "Needs you".to_string()
                    } else if matches!(m.status, SessionStatus::Working | SessionStatus::Starting) {
                        "Working".to_string()
                    } else if let Some(g) = &m.group {
                        g.clone()
                    } else {
                        date_bucket(&m)
                    };
                    push(g, m, &mut out);
                }
                let rank = |n: &str| match n {
                    "Pinned" => 0,
                    "Needs you" => 1,
                    "Working" => 2,
                    "Today" => 4,
                    "Yesterday" => 5,
                    "This week" => 6,
                    "This month" => 7,
                    "Older" => 8,
                    _ => 3,
                };
                out.sort_by_key(|(n, _)| rank(n));
            }
            GroupMode::Project => {
                let mut map: BTreeMap<String, Vec<SessionMeta>> = BTreeMap::new();
                for m in metas {
                    map.entry(m.project_name()).or_default().push(m);
                }
                let mut v: Vec<_> = map.into_iter().collect();
                v.sort_by(|a, b| SessionMeta::list_order(&a.1[0], &b.1[0]));
                out = v;
            }
            GroupMode::Agent => {
                for m in metas {
                    push(m.agent.display_name().to_string(), m, &mut out);
                }
            }
            GroupMode::Date => {
                for m in metas {
                    push(date_bucket(&m), m, &mut out);
                }
            }
        }
        out
    }

    fn render_row(&self, m: &SessionMeta, counts: (usize, usize, usize), others: &[Workspace], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let others = others.to_vec();
        let (running, total, waiting) = counts;
        let id = m.id;
        let store = self.store.clone();
        let beside = cx.entity().downgrade();
        let pinned = m.pinned;
        let accounts = self.store.read(cx).accounts_of(m);
        let (account, busy) = (m.account.clone(), m.status.is_busy());
        let active = self.selected() == Some(Key::Chat(id));
        let host = super::host::host(&self.store);
        let new = news::count(&host, Some(id), cx);
        let list = (new.new > 0).then(|| news::popover(SharedString::from(format!("news-list-{id}")), news::pill(id, new, cx), Anchor::TopLeft, host, Some(id), news_go(cx.weak_entity())));
        let row = chats::row(m, Subagents { running, total, waiting }, Backing::List { active }, cx)
            .on_hover(watch(cx.entity_id()))
            // The row takes no part in what happens in the list.
            .children(list.map(|l| div().flex_none().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(l)))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::Open(id))))
            // Drop it on the main area to open it beside the chat there.
            .on_drag(DraggedChat { id, title: m.title.clone().into(), agent: m.agent }, |d, _, _, cx| cx.new(|_| d.clone()))
            .context_menu(move |menu, window, cx| {
                let s1 = store.clone();
                let s2 = store.clone();
                let s3 = store.clone();
                let s4 = store.clone();
                let others = others.clone();
                let menu = if others.is_empty() {
                    menu
                } else {
                    menu.submenu_with_icon(Some(icon("layers")), "Move to workspace", window, cx, move |mut sub, _, _| {
                        for w in &others {
                            let store = s4.clone();
                            let to = w.id;
                            sub = sub.item(PopupMenuItem::new(w.name.clone()).icon(icon(ws::workspace_icon(w))).on_click(move |_, window, cx| {
                                store.update(cx, |s, cx| {
                                    s.dispatch(AppCommand::SetWorkspace { id, workspace: to }, window, cx);
                                });
                            }));
                        }
                        sub
                    })
                };
                let beside = beside.clone();
                menu.item(PopupMenuItem::new("Open beside").icon(icon("columns-2")).on_click(move |_, _, cx| {
                    beside.update(cx, |_, cx| cx.emit(SidebarEvent::OpenBeside(id))).ok();
                }))
                .item(
                    PopupMenuItem::new(if pinned { "Unpin" } else { "Pin" })
                        .icon(icon(if pinned { "pin-off" } else { "pin" }))
                        .on_click(move |_, window, cx| {
                            s1.update(cx, |s, cx| {
                                s.dispatch(AppCommand::PinSession { id, pinned: !pinned }, window, cx);
                            });
                        }),
                )
                .item(PopupMenuItem::new("Archive").icon(icon("archive")).on_click(move |_, window, cx| {
                    s2.update(cx, |s, cx| {
                        s.dispatch(AppCommand::Archive { id, archived: true }, window, cx);
                    });
                }))
                .map(|menu| super::accounts::switch_menu(menu, store.clone(), id, &accounts, account.clone(), busy, window, cx))
                .separator()
                .item(PopupMenuItem::new("Delete").icon(icon("delete")).on_click(move |_, window, cx| super::worktree::delete_chat(&super::host::host(&s3), id, window, cx)))
            });
        self.tabs.row(Key::Chat(id), row)
    }
}

impl Render for Sidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let store = self.store.read(cx);
        let groups = self.groups(store);
        let active_ws = store.active_workspace().map(|w| (w.id, store.workspaces.iter().position(|x| x.id == w.id).unwrap_or(0)));
        let others: Vec<Workspace> = store.workspaces.iter().filter(|w| Some(w.id) != active_ws.map(|a| a.0)).cloned().collect();
        let multi = store.workspaces.len() > 1;
        let pinned_projects = store.pinned.clone();
        let total = store.sessions.iter().filter(|s| s.meta.kind != SessionKind::Design && s.meta.parent.is_none() && store.workspace_of(&s.meta) == active_ws.map(|a| a.0)).count();
        // Switching workspaces slides the list in from the side you moved towards.
        if active_ws != self.shown_workspace {
            if let (Some((_, from)), Some((_, to))) = (self.shown_workspace, active_ws) {
                self.slide = if to >= from { 1. } else { -1. };
            }
            self.shown_workspace = active_ws;
            self.tabs.forget_places();
        }
        let slide = self.slide;
        let list_key = active_ws.map(|a| a.0.to_string()).unwrap_or_default();
        let mode = self.mode;
        let weak = cx.entity().downgrade();

        self.tabs.begin(self.selected());
        let mut list = v_flex().gap(sz(2.)).pb_3().child(self.tabs.content());
        if groups.is_empty() && self.drafts.is_empty() {
            list = list.child(empty_state(
                "message-square-plus",
                if total == 0 { if multi { "No chats in this workspace" } else { "No chats yet" } } else { "No matches" },
                if total == 0 { "Start a chat with any installed agent." } else { "Try a different search." },
                cx,
            ));
        }
        let q = self.query.to_lowercase();
        let drafts: Vec<DraftRow> = self.drafts.iter().filter(|d| q.is_empty() || d.preview.to_lowercase().contains(&q)).cloned().collect();
        if !drafts.is_empty() {
            let head = h_flex()
                .px(sz(18.))
                .pt(sz(14.))
                .pb(sz(5.))
                .gap(sz(6.))
                .child(div().text_size(sz(tokens::text::XS)).font_weight(FontWeight::MEDIUM).text_color(pal.text_faint).child("Drafts"))
                .child(div().text_size(sz(tokens::text::XS)).text_color(pal.text_faint.opacity(0.7)).child(drafts.len().to_string()));
            list = list.child(self.tabs.row(Key::Group("Drafts".into()), head));
            for d in &drafts {
                list = list.child(self.render_draft(d, cx));
            }
        }
        for (name, metas) in groups {
            let collapsed = self.collapsed.contains(&name);
            let key = name.clone();
            let accent = name == "Needs you";
            list = list.child(self.tabs.row(
                Key::Group(name.clone()),
                h_flex()
                    .id(ElementId::Name(format!("group-{name}").into()))
                    .group("grp")
                    .px(sz(18.))
                    .pt(sz(14.))
                    .pb(sz(5.))
                    .gap(sz(6.))
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.collapsed.remove(&key) {
                            this.collapsed.insert(key.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(sz(tokens::text::XS))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if accent { pal.warning } else { pal.text_faint })
                            .child(name.clone()),
                    )
                    .child(div().text_size(sz(tokens::text::XS)).text_color(pal.text_faint.opacity(0.7)).child(metas.len().to_string()))
                    .child(div().flex_1())
                    .child(
                        div()
                            .invisible()
                            .group_hover("grp", |d| d.visible())
                            .child(icon(if collapsed { "chevron-right" } else { "chevron-down" }).size(sz(12.)).text_color(pal.text_faint)),
                    ),
            ));
            if !collapsed {
                for m in &metas {
                    let counts = self.store.read(cx).subagent_counts(m.id);
                    list = list.child(self.render_row(m, counts, &others, cx));
                }
            }
        }

        let pages = self.render_pages(cx);
        let backdrop = self.tabs.backdrop(tokens::appearance().sidebar_side == Side::Right, pal);
        let viewport = self.tabs.viewport();
        let bell = bell(&self.store, cx.weak_entity(), true, cx);
        let list = div().child(list).with_animation(
            ElementId::Name(format!("ws-list-{list_key}").into()),
            Animation::new(std::time::Duration::from_millis(220)).with_easing(ease_out_quint()),
            move |d, t| d.opacity(0.3 + 0.7 * t).ml(sz((1.0 - t) * 14.0 * slide)),
        );
        v_flex()
            .relative()
            .size_full()
            .child(backdrop)
            .child(
                v_flex()
                    .pt_3()
                    .pb_1()
                    .gap(sz(8.))
                    .child(
                        h_flex()
                            .px_3()
                            .gap(sz(6.))
                            .child(
                                h_flex()
                                    .id("sb-new-chat")
                                    .flex_1()
                                    .h(sz(34.))
                                    .px_3()
                                    .gap_2()
                                    .items_center()
                                    .rounded(sz(tokens::radius::MD))
                                    .bg(pal.surface)
                                    .border_1()
                                    .border_color(pal.border_strong)
                                    .text_color(pal.text)
                                    .shadow(tokens::shadow_sm(&pal))
                                    .cursor_pointer()
                                    .hover(|d| d.bg(pal.surface_hover))
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::NewChat)))
                                    .child(icon("square-pen").size(sz(15.)))
                                    .child(div().flex_1().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::MEDIUM).child("New chat"))
                                    .child(div().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(SHORTCUT_NEW)),
                            )
                            .child(
                                div()
                                    .id("sb-new-general")
                                    .size(sz(34.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(sz(tokens::radius::MD))
                                    .border_1()
                                    .border_color(pal.border_strong)
                                    .cursor_pointer()
                                    .hover(|d| d.bg(pal.surface_hover))
                                    .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new("General chat — no repo  (Ctrl+Shift+G)").build(window, cx))
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::NewGeneral)))
                                    .child(icon("globe").size(sz(15.)).text_color(pal.text_muted)),
                            )
                            .child(bell)
                    )
                    .child(pages)
                    .child(
                        h_flex()
                            .px_3()
                            .gap(sz(4.))
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .rounded(sz(tokens::radius::MD))
                                    .bg(pal.surface_hover.opacity(0.7))
                                    .child(Input::new(&self.search).small().appearance(false).prefix(icon("search").small().text_color(pal.text_faint)).cleanable(true)),
                            )
                            .child(
                                Button::new("group-mode")
                                    .ghost()
                                    .small()
                                    .icon(icon("list-filter"))
                                    .tooltip(format!("Group by: {}", mode.label()))
                                    .dropdown_menu(move |menu, _, _| {
                                        let mut menu = menu.label("Group chats by");
                                        for m in [GroupMode::Smart, GroupMode::Project, GroupMode::Agent, GroupMode::Date] {
                                            let weak = weak.clone();
                                            menu = menu.item(PopupMenuItem::new(m.label()).checked(m == mode).on_click(move |_, _, cx| {
                                                if let Some(sb) = weak.upgrade() {
                                                    sb.update(cx, |this, cx| {
                                                        this.mode = m;
                                                        cx.notify();
                                                    });
                                                }
                                            }));
                                        }
                                        menu
                                    }),
                            ),
                    )
            )
            .child(div().relative().flex_1().min_h_0().child(viewport).child(div().id("session-list").size_full().overflow_y_scroll().child(list)))
            .when(!pinned_projects.is_empty(), |d| {
                let mut projects = v_flex().gap(sz(1.)).px_2().pb_1();
                for p in pinned_projects.iter().take(6) {
                    let p2 = p.clone();
                    let p3 = p.clone();
                    projects = projects.child(
                        h_flex()
                            .id(ElementId::Name(format!("pp-{}", p.path.display()).into()))
                            .group("pp")
                            .px(sz(10.))
                            .py(sz(5.))
                            .gap_2()
                            .rounded(sz(tokens::radius::SM))
                            .items_center()
                            .cursor_pointer()
                            .hover(|d| d.bg(pal.surface_hover.opacity(0.6)))
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::OpenProject(p2.clone()))))
                            .child(icon("folder-git-2").size(sz(14.)).text_color(pal.text_faint))
                            .child(div().flex_1().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).truncate().child(p.name.clone()))
                            .child(
                                div()
                                    .id(ElementId::Name(format!("pp-chat-{}", p.path.display()).into()))
                                    .invisible()
                                    .group_hover("pp", |d| d.visible())
                                    .p(sz(2.))
                                    .rounded(sz(tokens::radius::XS))
                                    .hover(|d| d.bg(pal.surface_hover))
                                    .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new("New chat here").build(window, cx))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.emit(SidebarEvent::NewChatIn(p3.clone()));
                                    }))
                                    .child(icon("plus").size(sz(12.)).text_color(pal.text_faint)),
                            ),
                    );
                }
                d.child(
                    v_flex()
                        .pt_2()
                        .child(div().px(sz(18.)).pb_1().text_size(sz(tokens::text::XS)).font_weight(FontWeight::MEDIUM).text_color(pal.text_faint).child("Pinned repos"))
                        .child(projects),
                )
            })
    }
}

#[cfg(target_os = "macos")]
const SHORTCUT_NEW: &str = "⌘N";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_NEW: &str = "Ctrl N";
