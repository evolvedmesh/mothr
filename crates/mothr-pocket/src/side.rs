//! What opens beside a chat (its changes, pull request and subagents), the usage tab, and the
//! conversations the agents keep on their own.

use crate::host::host;
use crate::hub::{self, Hub, HubEvent};
use crate::shell::{self, Route};
use crate::ui::*;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use mothr_ui::changes::{ChangesEvent, ChangesPanel};
use mothr_ui::files::{FilesEvent, FilesPanel};
use mothr_ui::kit::*;
use mothr_ui::tokens::{self, sz};
use std::rc::Rc;

/// A chat's changed files with their diffs, and the edits waiting for a decision.
pub struct ChangesPage(Entity<ChangesPanel>);

impl ChangesPage {
    pub fn new(id: SessionId, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let panel = cx.new(|cx| ChangesPanel::new(id, host(&hub), cx));
        cx.subscribe_in(&panel, window, |_, _, ev, window, cx| match ev {
            ChangesEvent::Close => shell::back(window, cx),
        })
        .detach();
        Self(panel)
    }
}

impl Render for ChangesPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

/// Everything a chat made for the user.
pub struct FilesPage(Entity<FilesPanel>);

impl FilesPage {
    pub fn new(id: SessionId, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let panel = cx.new(|cx| FilesPanel::new(id, host(&hub), window, cx));
        cx.subscribe_in(&panel, window, move |_, _, ev, window, cx| match ev {
            FilesEvent::Close => shell::back(window, cx),
            FilesEvent::Open(file) => crate::artifact::open(&hub, file.session, file.entry.clone(), window, cx),
            FilesEvent::Mention(path) => {
                hub.update(cx, |_, cx| cx.emit(HubEvent::Mention(id, path.clone())));
                shell::open(Route::Chat(id), window, cx);
            }
        })
        .detach();
        Self(panel)
    }
}

impl Render for FilesPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

/// From the chat's edits to a merge.
pub struct PrPage {
    id: SessionId,
    hub: Entity<Hub>,
    _sub: Subscription,
}

impl PrPage {
    pub fn new(id: SessionId, hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        hub::command(&hub, AppCommand::PrRefresh { id }, window, cx);
        let sub = cx.observe(&hub, |_, _, cx| cx.notify());
        Self { id, hub, _sub: sub }
    }
}

impl Render for PrPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let title = self.hub.read(cx).store.meta(self.id).map(|m| m.title.clone());
        // The forms open over the page, which stays.
        let close: mothr_ui::pr::Close = Rc::new(|_, _| {});
        let project = self.hub.read(cx).store.meta(self.id).map(|m| m.project.clone());
        let runs = project.filter(|p| self.hub.read(cx).store.github.repos.iter().any(|r| r.project == *p && !r.runs.is_empty()));
        let host = host(&self.hub);
        v_flex()
            .size_full()
            .child(title_bar("Pull request", title, &pal))
            .child(
                scroll("pr")
                    .p(sz(10.))
                    .gap(sz(18.))
                    .child(mothr_ui::pr::panel(&host, self.id, false, &close, cx))
                    .when_some(runs, |d, p| d.child(div().pt(sz(14.)).border_t_1().border_color(pal.border).child(mothr_ui::github::panel(&host, &p, cx)))),
            )
    }
}

/// The chats this chat's agent started.
pub struct SubagentsPage {
    id: SessionId,
    hub: Entity<Hub>,
    _sub: Subscription,
}

impl SubagentsPage {
    pub fn new(id: SessionId, hub: Entity<Hub>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&hub, |_, _, cx| cx.notify());
        Self { id, hub, _sub: sub }
    }
}

impl Render for SubagentsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let store = &self.hub.read(cx).store;
        let title = store.meta(self.id).map(|m| m.title.clone());
        let mut list = scroll("subagents").py(sz(8.));
        for s in store.subagents(self.id) {
            let id = s.meta.id;
            let row = mothr_ui::chats::row(&s.meta, crate::chats::subagents(store, id), mothr_ui::chats::Backing::Own, cx);
            list = list.child(row.on_click(move |_, window, cx| shell::open(Route::Chat(id), window, cx))).child(
                div().pl(sz(68.)).pr(sz(18.)).pb(sz(8.)).max_h(sz(42.)).overflow_hidden().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(mothr_client::headline(s)),
            );
        }
        v_flex().size_full().child(title_bar("Subagents", title, &pal)).child(list)
    }
}

/// Every account's limits.
pub struct UsagePage {
    hub: Entity<Hub>,
    _sub: Subscription,
}

impl UsagePage {
    pub fn new(hub: Entity<Hub>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&hub, |_, _, cx| cx.notify());
        Self { hub, _sub: sub }
    }
}

impl Render for UsagePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host = host(&self.hub);
        v_flex().size_full().child(tab_bar("Usage").child(mothr_ui::usage::refresh_button(&host))).child(scroll("usage").px(sz(14.)).pt(sz(4.)).pb(sz(20.)).child(mothr_ui::usage::details(&host, None, cx)))
    }
}

/// Conversations started outside Mothr, to pick up here.
pub struct PastPage {
    hub: Entity<Hub>,
    agent: Option<AgentKind>,
    chats: Option<Result<Vec<PastChat>, String>>,
    _read: Task<()>,
}

impl PastPage {
    pub fn new(hub: Entity<Hub>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let agent = hub.read(cx).store.agent_list().into_iter().find(|(_, a)| a.is_some_and(|a| a.available())).map(|(k, _)| k);
        let mut this = Self { hub, agent, chats: None, _read: Task::ready(()) };
        this.read(cx);
        this
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let Some(agent) = self.agent else { return };
        self.chats = None;
        let answer = self.hub.read(cx).client.past_chats(agent);
        self._read = cx.spawn(async move |this, cx| {
            let chats = answer.await.map_err(|e| e.to_string());
            let _ = this.update(cx, |this, cx| {
                this.chats = Some(chats);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn resume(&self, c: &PastChat, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = c.chat {
            return shell::replace(Route::Chat(id), window, cx);
        }
        let answer = self.hub.read(cx).client.command(AppCommand::ResumePast { agent: c.agent, agent_session_id: c.id.clone(), project: c.cwd.clone(), title: Some(c.title.clone()), workspace: None });
        window
            .spawn(cx, async move |cx| {
                let answer = answer.await;
                let _ = cx.update(|window, cx| match answer {
                    Ok(Some(id)) => shell::replace(Route::Chat(id), window, cx),
                    Ok(None) => {}
                    Err(e) => hub::fail(e.to_string(), window, cx),
                });
            })
            .detach();
    }
}

impl Render for PastPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let agents: Vec<AgentKind> = self.hub.read(cx).store.agent_list().into_iter().filter(|(_, a)| a.is_some_and(|a| a.available())).map(|(k, _)| k).collect();
        let mut tabs = h_flex().id("agents").flex_none().w_full().px(sz(14.)).py(sz(10.)).gap(sz(8.)).overflow_x_scroll();
        for k in agents {
            let on = self.agent == Some(k);
            tabs = tabs.child(
                chip(SharedString::from(format!("past-{}", k.id())), None, k.display_name(), if on { pal.text } else { pal.text_muted }, &pal).when(on, |d| d.bg(pal.surface_hover).border_color(pal.border_strong)).on_click(cx.listener(move |this, _, _, cx| {
                    this.agent = Some(k);
                    this.read(cx);
                })),
            );
        }
        let body = match &self.chats {
            None => div().flex_1().flex().items_center().justify_center().child(working_dots("past", pal.brand)).into_any_element(),
            Some(Err(e)) => div().flex_1().flex().items_center().justify_center().child(empty_state("triangle-alert", "Couldn't read them", e.clone(), cx)).into_any_element(),
            Some(Ok(chats)) if chats.is_empty() => div().flex_1().flex().items_center().justify_center().child(empty_state("rotate-ccw-clock", "Nothing here", "This agent has no conversations of its own.", cx)).into_any_element(),
            Some(Ok(chats)) => {
                let rows = chats.iter().enumerate().map(|(i, c)| {
                    let chat = c.clone();
                    let when = c.updated_at.map(relative_time).unwrap_or_default();
                    let sub = format!("{} · {when}", folder_name(&c.cwd));
                    link_row(("past", i), None, c.title.clone(), Some(sub), &pal, cx.listener(move |this, _, window, cx| this.resume(&chat, window, cx))).into_any_element()
                });
                scroll("past-chats").px(sz(14.)).pb(sz(20.)).child(group(None, rows.collect(), &pal)).into_any_element()
            }
        };
        v_flex().size_full().child(title_bar("Past chats", Some("Started outside Mothr".into()), &pal)).child(tabs).child(body)
    }
}
