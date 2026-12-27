//! The chat list: what waits for the user first, with the answer a tap away, then unsent drafts
//! and every chat by how recent it is.

use crate::host::host;
use crate::hub::{self, Hub};
use crate::new_chat::Start;
use crate::platform::{Kind, platform};
use crate::shell::{self, Route};
use crate::ui::*;
use gpui_kit::component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt as _, PopupMenu},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_client::{Attention, ConnectionState};
use mothr_core::*;
use mothr_ui::chats::{self, Backing, Subagents};
use mothr_ui::kit::*;
use mothr_ui::menus::copy_text;
use mothr_ui::tokens::{self, Palette, sz};

pub struct ChatsPage {
    hub: Entity<Hub>,
    search: Entity<InputState>,
    searching: bool,
    _subs: Vec<Subscription>,
}

impl ChatsPage {
    pub fn new(hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search chats"));
        let subs = vec![
            cx.observe(&hub, |_, _, cx| cx.notify()),
            cx.observe(&crate::updates::updates(cx), |_, _, cx| cx.notify()),
            cx.subscribe(&search, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        Self { hub, search, searching: false, _subs: subs }
    }

    fn render_head(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let h = self.hub.read(cx);
        let dot = match h.conn.state {
            ConnectionState::Connected => pal.success,
            ConnectionState::Unauthorized => pal.danger,
            _ => pal.warning,
        };
        let name = h.name();
        let searching = self.searching;
        // A page in a browser is about the computer it came from.
        let web = platform(cx).kind() == Kind::Web;
        let elsewhere = shell::computers(cx).map_or(0, |c| c.read(cx).waiting_elsewhere(cx));
        bar()
            .h(sz(62.))
            .pl(sz(18.))
            .child(
                v_flex()
                    .id("computer")
                    .flex_1()
                    .min_w_0()
                    .when(!web, |d| d.cursor_pointer().on_click(|_, window, cx| crate::computers::open_switcher(window, cx)))
                    .child(div().text_size(sz(tokens::text::XXL)).font_weight(FontWeight::SEMIBOLD).line_height(relative(1.15)).child("Chats"))
                    .child(
                        h_flex()
                            .gap(sz(6.))
                            .items_center()
                            .text_size(sz(tokens::text::SM))
                            .text_color(pal.text_muted)
                            .child(div().flex_none().size(sz(7.)).rounded_full().bg(dot))
                            .child(div().min_w_0().truncate().child(name))
                            .when(!web, |d| d.child(icon("chevrons-up-down").flex_none().size(sz(12.)).text_color(pal.text_faint)))
                            .when(elsewhere > 0, |d| d.child(div().flex_none().text_color(pal.warning).child(format!("{elsewhere} waiting elsewhere")))),
                    ),
            )
            .child(icon_button("search", if searching { "x" } else { "search" }).on_click(cx.listener(|this, _, window, cx| {
                this.searching = !this.searching;
                this.search.update(cx, |s, cx| {
                    s.set_value("", window, cx);
                    if this.searching {
                        s.focus(window, cx);
                    }
                });
                cx.notify();
            })))
            .child(icon_button("new-chat", "square-pen").text_color(pal.brand).on_click(|_, window, cx| shell::open_only(Route::New(Start::default()), window, cx)))
    }

    /// A request, with what can be answered here answered here.
    fn render_request(&self, a: &Attention, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let path = a.open_path.clone();
        let (key, chat) = (a.key.clone(), a.chat);
        // Agents often put the whole command in the title of what they ask for.
        let text = match a.text.split_once('\n') {
            Some((title, detail)) if title.contains(detail.trim()) => title.to_string(),
            _ => a.text.clone(),
        };
        let mut answers = h_flex().gap(sz(8.)).pt(sz(4.));
        for (i, r) in a.replies.iter().enumerate() {
            let (hub, command) = (self.hub.clone(), r.command.clone());
            answers = answers.child(
                Button::new(SharedString::from(format!("{key}-{i}")))
                    .h(sz(38.))
                    .flex_1()
                    .label(r.label.clone())
                    .when(r.allow, |b| b.primary())
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        hub::command(&hub, AppCommand::Session { id: chat, command: command.clone() }, window, cx);
                    }),
            );
        }
        v_flex()
            .id(SharedString::from(a.key.clone()))
            .mx(sz(12.))
            .p(sz(14.))
            .gap(sz(6.))
            .rounded(sz(tokens::radius::LG))
            .border_1()
            .border_color(pal.warning.opacity(0.35))
            .bg(pal.warning.opacity(0.06))
            .cursor_pointer()
            .on_click(move |_, window, cx| {
                for (i, id) in path.iter().enumerate() {
                    if i == 0 { shell::open_only(Route::Chat(*id), window, cx) } else { shell::open(Route::Chat(*id), window, cx) }
                }
            })
            .child(
                h_flex()
                    .gap(sz(8.))
                    .items_center()
                    .child(agent_avatar(a.agent, 22.))
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(a.chat_title.clone()))
                    .child(div().flex_none().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(relative_time(a.at))),
            )
            .child(div().text_size(sz(tokens::text::SM)).text_color(pal.warning).child(a.title.clone()))
            .child(div().max_h(sz(76.)).overflow_hidden().text_size(sz(tokens::text::BASE)).text_color(pal.text_muted).child(text))
            .when(!a.replies.is_empty(), |d| d.child(answers))
            .into_any_element()
    }

    fn render_draft(&self, d: &Draft, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let (id, hub) = (d.id, self.hub.clone());
        let place = if d.general { "General".to_string() } else { d.project.as_ref().map(|p| p.name.clone()).unwrap_or_default() };
        let text = d.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("New chat").to_string();
        h_flex()
            .id(SharedString::from(format!("draft-{id}")))
            .mx_2()
            .pl(sz(10.))
            .pr(sz(4.))
            .py(sz(7.))
            .gap(sz(12.))
            .items_center()
            .rounded(sz(tokens::radius::MD))
            .cursor_pointer()
            .active(|s| s.bg(pal.surface_hover))
            .on_click(move |_, window, cx| shell::open_only(Route::New(Start { draft: Some(id), ..Default::default() }), window, cx))
            .child(
                div()
                    .flex_none()
                    .size(sz(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(sz(tokens::radius::MD))
                    .border_1()
                    .border_dashed()
                    .border_color(pal.border_strong)
                    .child(icon("pencil").size(sz(15.)).text_color(pal.text_faint)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_size(sz(tokens::text::READ)).text_color(pal.text_muted).child(text))
                    .child(div().truncate().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child(if place.is_empty() { "Draft".to_string() } else { format!("Draft · {place}") })),
            )
            .child(icon_button(SharedString::from(format!("drop-{id}")), "x").text_color(pal.text_faint).on_click(move |_, window, cx| {
                cx.stop_propagation();
                delete_draft(&hub, id, window, cx);
            }))
            .into_any_element()
    }

    fn render_chat(&self, id: SessionId, cx: &mut Context<Self>) -> Option<AnyElement> {
        let store = &self.hub.read(cx).store;
        let m = store.meta(id)?.clone();
        let subs = subagents(store, id);
        let hub = self.hub.clone();
        Some(
            chats::row(&m, subs, Backing::Own, cx)
                .on_click(move |_, window, cx| shell::open_only(Route::Chat(id), window, cx))
                .context_menu(move |menu, _, cx| chat_menu(menu, &hub, id, cx))
                .into_any_element(),
        )
    }
}

pub fn subagents(store: &mothr_client::Store, id: SessionId) -> Subagents {
    let (running, total) = store.subagent_counts(id);
    let waiting = store.subagents(id).iter().filter(|s| s.meta.status == SessionStatus::NeedsInput).count();
    Subagents { running, total, waiting }
}

pub fn delete_draft(hub: &Entity<Hub>, id: DraftId, window: &mut Window, cx: &mut App) {
    use gpui_kit::component::{WindowExt as _, notification::Notification};
    let answer = hub.read(cx).client.delete_draft(id);
    hub::say_failure(answer, window, cx);
    let hub = hub.clone();
    window.push_notification(
        Notification::info("Draft deleted").action(move |_, _, cx| {
            let hub = hub.clone();
            Button::new("undo").small().tappable().label("Undo").on_click(cx.listener(move |n, _, window, cx| {
                let answer = hub.read(cx).client.undo_delete_draft(id);
                hub::say_failure(answer, window, cx);
                n.dismiss(window, cx);
            }))
        }),
        cx,
    );
}

/// What can be done with a chat from where it is listed and from its own screen.
pub fn chat_menu(menu: PopupMenu, hub: &Entity<Hub>, id: SessionId, cx: &App) -> PopupMenu {
    let store = &hub.read(cx).store;
    let Some(m) = store.meta(id).cloned() else { return menu };
    let item = |label: &'static str, icon_name: &'static str, command: AppCommand| {
        let hub = hub.clone();
        mothr_ui::menus::item(label).icon(icon(icon_name)).on_click(move |_, window, cx| hub::command(&hub, command.clone(), window, cx))
    };
    let (title, folder) = (m.title.clone(), m.cwd().display().to_string());
    let mut menu = menu
        .item(item(if m.pinned { "Unpin" } else { "Pin" }, if m.pinned { "pin-off" } else { "pin" }, AppCommand::PinSession { id, pinned: !m.pinned }))
        .when(m.unread, |menu| menu.item(item("Mark as read", "check-check", AppCommand::MarkRead { id })));
    let (rename_hub, rename_title) = (hub.clone(), m.title.clone());
    menu = menu.item(mothr_ui::menus::item("Rename…").icon(icon("pencil")).on_click(move |_, window, cx| {
        let hub = rename_hub.clone();
        ask_text("Rename chat", &rename_title, "Title", move |title, window, cx| hub::command(&hub, AppCommand::Rename { id, title }, window, cx), window, cx);
    }));
    let others: Vec<Workspace> = store.workspaces.iter().filter(|w| Some(w.id) != m.workspace).cloned().collect();
    if store.workspaces.len() > 1 {
        menu = menu.separator().label("Move to workspace");
        for w in others {
            let (hub, to) = (hub.clone(), w.id);
            menu = menu.item(mothr_ui::menus::item(w.name).icon(icon("layers")).on_click(move |_, window, cx| hub::command(&hub, AppCommand::SetWorkspace { id, workspace: to }, window, cx)));
        }
    }
    let accounts = store.account_choices(m.agent);
    if accounts.len() > 1 && !m.status.is_busy() {
        menu = menu.separator().label("Account");
        for a in accounts {
            let (hub, to) = (hub.clone(), a.id.clone());
            let on = m.account.as_deref().unwrap_or(MAIN_ACCOUNT) == a.id;
            menu = menu.item(mothr_ui::menus::item(a.label()).checked(on).on_click(move |_, window, cx| hub::command(&hub, AppCommand::SetAccount { id, account: Some(to.clone()) }, window, cx)));
        }
    }
    let menu = menu
        .separator()
        .item(mothr_ui::menus::item("Copy title").icon(icon("copy")).on_click(move |_, window, cx| copy_text(title.clone(), window, cx)))
        .item(mothr_ui::menus::item("Copy folder").icon(icon("folder")).on_click(move |_, window, cx| copy_text(folder.clone(), window, cx)))
        .when_some(mothr_ui::worktree::live(&m).cloned(), |menu, w| {
            let ask = hub.clone();
            menu.item(mothr_ui::menus::item("Copy branch").icon(icon("git-branch")).on_click(move |_, window, cx| copy_text(w.branch.clone(), window, cx)))
                .item(mothr_ui::menus::item("Remove worktree…").icon(icon("folder-x")).on_click(move |_, window, cx| mothr_ui::worktree::ask(host(&ask), id, false, window, cx)))
        });
    let gone = hub.clone();
    menu.separator().item(item("Archive", "archive", AppCommand::Archive { id, archived: true })).item(mothr_ui::menus::item("Delete").icon(icon("trash")).on_click(move |_, window, cx| delete_chat(&gone, id, window, cx)))
}

/// Delete a chat, after a question: there is no undo.
fn delete_chat(hub: &Entity<Hub>, id: SessionId, window: &mut Window, cx: &mut App) {
    use gpui_kit::component::{WindowExt as _, dialog::DialogFooter};
    let Some(m) = hub.read(cx).store.meta(id).cloned() else { return };
    if m.parent.is_none() && mothr_ui::worktree::live(&m).is_some() {
        // This one asks about the worktree too.
        return mothr_ui::worktree::delete_chat(&host(hub), id, window, cx);
    }
    let (hub, computer) = (hub.clone(), hub.read(cx).name());
    window.open_dialog(cx, move |dialog, window, _| {
        let hub = hub.clone();
        let (title, name) = (m.title.clone(), computer.clone());
        dialog
            .title("Delete this chat?")
            .w(mothr_ui::pr::fit(400., window))
            .content(move |content, _, cx| content.child(div().text_color(tokens::p(cx).text_muted).child(format!("“{title}” is deleted from {name}."))))
            .footer(
                DialogFooter::new()
                    .gap(sz(8.))
                    .child(Button::new("keep").ghost().tappable().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("delete").danger().tappable().label("Delete").on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        hub::command(&hub, AppCommand::Delete { id }, window, cx);
                    })),
            )
    });
}

/// Ask for a line of text in a dialog.
pub fn ask_text(title: &'static str, value: &str, placeholder: &'static str, done: impl Fn(String, &mut Window, &mut App) + 'static, window: &mut Window, cx: &mut App) {
    use gpui_kit::component::{WindowExt as _, dialog::DialogFooter};
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value.to_string()));
    input.update(cx, |i, cx| i.focus(window, cx));
    let done = std::rc::Rc::new(done);
    window.open_dialog(cx, move |dialog, window, _| {
        let (field, input, done) = (input.clone(), input.clone(), done.clone());
        dialog.title(title).w(mothr_ui::pr::fit(400., window)).content(move |content, _, _| content.child(Input::new(&field).large())).footer(
            DialogFooter::new()
                .gap(sz(8.))
                .child(Button::new("cancel").ghost().tappable().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                .child(Button::new("save").primary().tappable().label("Save").on_click(move |_, window, cx| {
                    let text = input.read(cx).value().trim().to_string();
                    window.close_dialog(cx);
                    if !text.is_empty() {
                        done(text, window, cx);
                    }
                })),
        )
    });
}

fn heading(text: &'static str, pal: &Palette) -> Div {
    div().px(sz(18.)).pt(sz(16.)).pb(sz(4.)).text_size(sz(tokens::text::SM)).font_weight(FontWeight::MEDIUM).text_color(pal.text_faint).child(text)
}

impl Render for ChatsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let query = self.search.read(cx).value().trim().to_string();
        let store = &self.hub.read(cx).store;
        let loaded = store.loaded;
        let requests: Vec<Attention> = if query.is_empty() { store.attention().into_iter().filter(|a| a.kind.is_waiting()).collect() } else { vec![] };
        let drafts: Vec<Draft> = if query.is_empty() { store.drafts.iter().filter(|d| !d.is_empty()).cloned().collect() } else { vec![] };
        let groups = store.groups(&query);
        let empty = requests.is_empty() && drafts.is_empty() && groups.is_empty();

        let mut list = scroll("chats").pb(sz(20.));
        if !requests.is_empty() {
            list = list.child(heading("Needs you", &pal)).child(v_flex().gap(sz(10.)).pt(sz(4.)).children(requests.iter().map(|a| self.render_request(a, cx))));
        }
        if !drafts.is_empty() {
            list = list.child(heading("Drafts", &pal)).children(drafts.iter().map(|d| self.render_draft(d, cx)));
        }
        for g in groups {
            // Those are the cards above.
            let shown: Vec<SessionId> = g.chats.into_iter().filter(|id| !requests.iter().any(|r| r.open_path.first() == Some(id))).collect();
            if shown.is_empty() {
                continue;
            }
            list = list.child(heading(g.kind.label(), &pal)).children(shown.into_iter().filter_map(|id| self.render_chat(id, cx)).collect::<Vec<_>>());
        }
        v_flex()
            .size_full()
            .child(self.render_head(cx))
            .children(crate::updates::banner(cx))
            .when(self.searching, |d| d.child(div().flex_none().px(sz(14.)).pb(sz(8.)).child(Input::new(&self.search).large().prefix(icon("search").size(sz(15.)).text_color(pal.text_faint)))))
            .map(|d| {
                if !empty {
                    return d.child(list);
                }
                let body = if !loaded {
                    v_flex().items_center().gap(sz(12.)).child(working_dots("loading", pal.brand)).child(div().text_color(pal.text_muted).child("Reading your chats…"))
                } else if !query.is_empty() {
                    empty_state("search", "Nothing found", format!("No chat matches “{query}”."), cx)
                } else {
                    empty_state("message-square", "No chats yet", "Start one, and the agent works on your computer.", cx)
                        .child(Button::new("first-chat").primary().tappable().icon(icon("plus")).label("New chat").on_click(|_, window, cx| shell::open_only(Route::New(Start::default()), window, cx)))
                };
                d.child(div().flex_1().min_h_0().flex().items_center().justify_center().child(body))
            })
    }
}
