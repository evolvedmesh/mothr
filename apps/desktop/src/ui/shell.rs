//! The window's root: one `Workspace` per connected computer, the one of the computer on screen
//! shown. Computers that aren't connected (yet, or any more) show why instead.

use super::kit::*;
use super::tokens::{self, sz};
use super::palette;
use super::workspace::{Seat, Workspace};
use crate::computers::{ComputerId, Computers, ComputersEvent, LOCAL, Status};
use crate::hub_link::Linked;
use crate::remote::RemoteController;
use crate::update::Updater;
use gpui_kit::component::{
    Disableable as _, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_client::local::HubClient;
use std::collections::HashMap;
use std::sync::Arc;

mod commands;
pub use commands::{chat_icon, chat_line, chats_of};

pub struct Shell {
    computers: Entity<Computers>,
    desktop: Arc<HubClient>,
    updater: Entity<Updater>,
    workspaces: HashMap<ComputerId, Entity<Workspace>>,
    /// The command palette, while it is open.
    palette: Option<palette::Open>,
    _subs: Vec<Subscription>,
}

impl Shell {
    /// `local` is the connected hub of this computer; the saved computers connect in the
    /// background and appear as they do.
    pub fn new(rt: tokio::runtime::Handle, local: Linked, updater: Entity<Updater>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let desktop = local.hub.clone();
        let computers = cx.new(|cx| Computers::new(rt, desktop.clone(), cx));
        let subs = vec![
            cx.observe(&computers, |_, _, cx| cx.notify()),
            cx.subscribe_in(&computers, window, |this, _, ev: &ComputersEvent, window, cx| match ev {
                ComputersEvent::JoinAsked(request) => super::remote::ask_join(this.computers.clone(), request.clone(), window, cx),
                ComputersEvent::Connected(id, linked) => {
                    if let Some(linked) = linked.lock().take() {
                        this.add_workspace(id.clone(), linked, window, cx);
                    }
                }
                ComputersEvent::Removed(id) => {
                    this.workspaces.remove(id);
                    cx.notify();
                }
                ComputersEvent::Switched => {
                    let active = this.computers.read(cx).active.clone();
                    if let Some(ws) = this.workspaces.get(&active).cloned() {
                        ws.update(cx, |w, cx| w.focus_content(window, cx));
                    }
                    cx.notify();
                }
            }),
        ];
        let mut this = Self { computers, desktop, updater, workspaces: HashMap::new(), palette: None, _subs: subs };
        palette::register(&cx.entity(), window, cx);
        this.add_workspace(LOCAL.into(), local, window, cx);
        this
    }

    fn add_workspace(&mut self, id: ComputerId, linked: Linked, window: &mut Window, cx: &mut Context<Self>) {
        let remote = RemoteController::new(linked.hub.clone());
        let (computers, desktop, updater) = (self.computers.clone(), self.desktop.clone(), self.updater.clone());
        let me = id.clone();
        let ws = cx.new(|cx| Workspace::new(linked, Seat { desktop, computers, me }, remote, updater, window, cx));
        let store = ws.read(cx).store().clone();
        self.computers.update(cx, |c, cx| c.watch(&id, store, cx));
        // A computer that reconnects (or is retried) has a fresh link: it replaces the old view.
        self.workspaces.insert(id.clone(), ws.clone());
        if self.computers.read(cx).active == id {
            ws.update(cx, |w, cx| w.focus_content(window, cx));
        }
        cx.notify();
    }

    /// What shows for a computer that isn't connected.
    fn render_gate(&self, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let Some(c) = self.computers.read(cx).get(id) else { return div().into_any_element() };
        let (name, status, address) = (c.name.clone(), c.status.clone(), c.address());
        let id = id.to_string();
        let (title, detail, working) = match &status {
            Status::Connecting => (format!("Connecting to {name}…"), format!("{address}. Starting its hub takes a moment the first time."), true),
            Status::Failed(e) => (format!("Can't reach {name}"), format!("{e}. Mothr tries again every few seconds."), false),
            Status::NeedsRestart(info) => (
                format!("{name}'s hub needs a restart"),
                format!("Mothr {} is running there with {} working. This version can't talk to it. Restarting it stops those chats; they can be resumed.", info.version, if info.live_chats == 1 { "1 chat".to_string() } else { format!("{} chats", info.live_chats) }),
                false,
            ),
            Status::Online | Status::Reconnecting(_) => (format!("Opening {name}…"), String::new(), true),
        };
        let restart = matches!(status, Status::NeedsRestart(_));
        let (computers, retry_id, forget_id) = (self.computers.clone(), id.clone(), id.clone());
        let (back, forget) = (self.computers.clone(), self.computers.clone());
        v_flex()
            .size_full()
            .bg(pal.bg)
            .text_color(pal.text)
            .child(TitleBar::new())
            .child(
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(sz(14.))
                    .px(sz(40.))
                    .child(if working { gpui_kit::component::spinner::Spinner::new().into_any_element() } else { icon("server-off").size(sz(26.)).text_color(pal.text_muted).into_any_element() })
                    .child(div().text_size(sz(tokens::text::XL)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().max_w(sz(520.)).text_center().text_size(sz(tokens::text::BASE)).text_color(pal.text_muted).child(detail))
                    .child(
                        h_flex()
                            .gap(sz(8.))
                            .child(Button::new("computer-back").label("Back to this computer").on_click(move |_, _, cx| back.update(cx, |c, cx| c.select(LOCAL, cx))))
                            .when(restart, |d| {
                                d.child(Button::new("computer-restart").primary().label("Restart its hub").on_click(move |_, _, cx| computers.update(cx, |c, cx| c.connect(&retry_id, true, cx))))
                            })
                            .when(!restart && !working, |d| {
                                let computers = self.computers.clone();
                                let retry_id = id.clone();
                                d.child(Button::new("computer-retry").primary().label("Try again").on_click(move |_, _, cx| computers.update(cx, |c, cx| c.connect(&retry_id, false, cx))))
                            })
                            .child(Button::new("computer-forget").ghost().label("Remove").disabled(false).on_click(move |_, _, cx| forget.update(cx, |c, cx| c.remove(&forget_id, cx)))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.computers.read(cx).active.clone();
        let content = match self.workspaces.get(&active) {
            Some(ws) => ws.clone().into_any_element(),
            None => self.render_gate(&active, cx),
        };
        div().size_full().relative().child(content).children(self.palette.as_ref().map(palette::Open::element))
    }
}
