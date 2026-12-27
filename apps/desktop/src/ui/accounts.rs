//! Several accounts of one agent: the list in Settings where they are added, signed in, renamed
//! and removed, and the menus that choose one for a workspace or a chat.

use super::kit::*;
use super::tokens::{self, sz};
use crate::store::Store;
use gpui_kit::component::{
    Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::{DialogContent, DialogFooter},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;
use std::collections::HashMap;

mod commands;
pub use commands::account_command;

/// `accounts` as menu items, the one named by `current` (None inside: the main account) checked.
/// One without a login can't be picked.
pub fn items(mut menu: PopupMenu, accounts: &[AgentAccount], current: Option<Option<&str>>, disabled: bool, pick: impl Fn(AccountId, &mut Window, &mut App) + Clone + 'static) -> PopupMenu {
    for a in accounts {
        let (id, pick, detail) = (a.id.clone(), pick.clone(), a.detail());
        let label = if detail.is_empty() { a.label() } else { format!("{} — {detail}", a.label()) };
        menu = menu.item(
            PopupMenuItem::new(label)
                // No icon: it would take the place of the check mark.
                .checked(current == Some(a.key().as_deref()))
                .disabled(disabled || a.signed_in == Some(false))
                .on_click(move |_, window, cx| pick(id.clone(), window, cx)),
        );
    }
    menu
}

/// "Account" in a chat's menu: moves the chat to another one. Nothing without a choice.
#[allow(clippy::too_many_arguments)]
pub fn switch_menu(menu: PopupMenu, store: Entity<Store>, id: SessionId, accounts: &[AgentAccount], current: Option<AccountId>, busy: bool, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    if accounts.is_empty() {
        return menu;
    }
    let accounts = accounts.to_vec();
    menu.submenu_with_icon(Some(icon("circle-user")), "Account", window, cx, move |sub, _, _| {
        let store = store.clone();
        let sub = if busy { sub.label("Switch once this turn is done") } else { sub.label("Go on with") };
        items(sub, &accounts, Some(current.as_deref()), busy, move |account, window, cx| {
            store.update(cx, |s, cx| {
                s.dispatch(AppCommand::SetAccount { id, account: Some(account) }, window, cx);
            });
        })
    })
}

/// Ask before signing an account out and forgetting it.
fn confirm_remove(store: &Entity<Store>, a: &AgentAccount, window: &mut Window, cx: &mut App) {
    let (store, id, name) = (store.clone(), a.id.clone(), a.label());
    let agent = a.agent;
    let chats = store.read(cx).sessions.iter().filter(|s| s.meta.account.as_ref() == Some(&id) && s.meta.parent.is_none()).count();
    let text = match chats {
        0 => "Mothr signs it out and forgets it. Your subscription isn't touched, and you can add it again any time.".to_string(),
        n => format!(
            "Mothr signs it out and forgets it. Its {} here {}, and can go on once you switch {} to another account.",
            if n == 1 { "chat".to_string() } else { format!("{n} chats") },
            if n == 1 { "stays" } else { "stay" },
            if n == 1 { "it" } else { "them" },
        ),
    };
    window.open_dialog(cx, move |dialog, _, _| {
        let (store, id, text) = (store.clone(), id.clone(), text.clone());
        dialog
            .title(format!("Remove {name}?"))
            .w(sz(460.))
            .content(move |content: DialogContent, _: &mut Window, cx: &mut App| content.child(div().text_size(sz(tokens::text::BASE)).text_color(tokens::p(cx).text_muted).child(text.clone())))
            .footer(
                DialogFooter::new()
                    .gap(sz(8.))
                    .child(Button::new("account-remove-cancel").ghost().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("account-remove-yes").danger().label("Remove").on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        store.update(cx, |s, cx| {
                            s.dispatch(AppCommand::RemoveAccount { agent, id: id.clone() }, window, cx);
                        });
                    })),
            )
    });
}

/// The accounts of Claude Code, under its row in Settings.
pub struct Accounts {
    store: Entity<Store>,
    /// The account being renamed.
    renaming: Option<(AccountId, Entity<InputState>, Subscription)>,
    /// The code box of each sign-in under way.
    codes: HashMap<AccountId, (Entity<InputState>, Subscription)>,
    _sub: Subscription,
}

const AGENT: AgentKind = AgentKind::ClaudeCode;

impl Accounts {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&store, |this, store, cx| {
            let store = store.read(cx);
            this.codes.retain(|id, _| store.accounts.iter().any(|a| a.id == *id && a.sign_in.is_some()));
            cx.notify();
        });
        Self { store, renaming: None, codes: HashMap::new(), _sub: sub }
    }

    fn dispatch(&self, command: AppCommand, window: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| {
            s.dispatch(command, window, cx);
        });
    }

    fn start_rename(&mut self, a: &AgentAccount, window: &mut Window, cx: &mut Context<Self>) {
        let hint = a.email.clone().unwrap_or_else(|| "Work, Personal…".into());
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(a.name.clone()));
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let Some((id, input, _)) = this.renaming.take() else { return };
                let name = input.read(cx).value().to_string();
                this.dispatch(AppCommand::RenameAccount { agent: AGENT, id, name }, window, cx);
                cx.notify();
            }
        });
        input.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        self.renaming = Some((a.id.clone(), input, sub));
        cx.notify();
    }

    /// The box for the code the sign-in page shows.
    fn code_input(&mut self, id: &AccountId, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some((input, _)) = self.codes.get(id) {
            return input.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Code from the sign-in page"));
        let key = id.clone();
        let sub = cx.subscribe_in(&input, window, move |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } => this.send_code(&key, window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        self.codes.insert(id.clone(), (input.clone(), sub));
        input
    }

    fn send_code(&mut self, id: &AccountId, window: &mut Window, cx: &mut Context<Self>) {
        let code = self.codes.get(id).map(|(i, _)| i.read(cx).value().trim().to_string()).unwrap_or_default();
        if !code.is_empty() {
            self.dispatch(AppCommand::AccountSignInCode { agent: AGENT, id: id.clone(), code }, window, cx);
        }
    }

    /// A sign-in under way: where to go, and the code it ends with.
    fn render_sign_in(&mut self, a: &AgentAccount, flow: &AccountSignIn, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let id = a.id.clone();
        let note = |text: &'static str| div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(text);
        let cancel = {
            let id = id.clone();
            Button::new(SharedString::from(format!("account-cancel-{id}")))
                .small()
                .ghost()
                .label("Cancel")
                .on_click(cx.listener(move |this, _, window, cx| this.dispatch(AppCommand::AccountSignInCancel { agent: AGENT, id: id.clone() }, window, cx)))
        };
        let Some(url) = flow.url.clone() else {
            return h_flex().gap(sz(8.)).items_center().child(note("Starting the sign-in…")).child(div().flex_1()).child(cancel).into_any_element();
        };
        let local = self.store.read(cx).hub.is_local();
        let input = self.code_input(&id, window, cx);
        let empty = input.read(cx).value().trim().is_empty();
        let copy = url.clone();
        v_flex()
            .gap(sz(8.))
            .child(note(if local {
                "Sign in on the page that opened in your browser. If that browser is signed in to another Claude account, open the link in a private window or another profile and enter the code it shows."
            } else {
                "Open the sign-in page, sign in, and enter the code it shows."
            }))
            .child(
                h_flex()
                    .gap(sz(6.))
                    .items_center()
                    .flex_wrap()
                    .child(Button::new(SharedString::from(format!("account-copy-{id}"))).small().outline().icon(icon("copy")).label("Copy link").on_click(move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                        window.push_notification("Link copied", cx);
                    }))
                    .child(
                        Button::new(SharedString::from(format!("account-open-{id}")))
                            .small()
                            .ghost()
                            .icon(icon("external-link"))
                            .label("Open page")
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                    .child(div().flex_1().min_w(sz(180.)).child(Input::new(&input).small()))
                    .child({
                        let id = id.clone();
                        Button::new(SharedString::from(format!("account-code-{id}")))
                            .small()
                            .primary()
                            .disabled(empty || flow.checking)
                            .label(if flow.checking { "Checking…" } else { "Sign in" })
                            .on_click(cx.listener(move |this, _, window, cx| this.send_code(&id, window, cx)))
                    })
                    .child(cancel),
            )
            .into_any_element()
    }

    fn render_account(&mut self, a: &AgentAccount, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let id = a.id.clone();
        let renaming = self.renaming.as_ref().filter(|(r, ..)| *r == id).map(|(_, input, _)| input.clone());
        let detail = match a.detail() {
            d if d.is_empty() && a.signed_in.is_none() => "Checking…".into(),
            d => d,
        };
        let signed_out = a.signed_in == Some(false);
        let title: AnyElement = match renaming {
            Some(input) => div()
                .max_w(sz(260.))
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.renaming = None;
                        cx.notify();
                    }
                }))
                .child(Input::new(&input).small())
                .into_any_element(),
            None => h_flex()
                .gap(sz(8.))
                .items_center()
                .child(div().min_w_0().truncate().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::MEDIUM).child(a.label()))
                .when(a.is_main() && a.label() != "Default", |d| {
                    d.child(div().flex_none().text_size(sz(tokens::text::XS)).px(sz(6.)).rounded(sz(tokens::radius::SM)).bg(pal.surface_hover).text_color(pal.text_muted).child("Default"))
                })
                .into_any_element(),
        };
        let weak = cx.entity().downgrade();
        let menu_account = a.clone();
        let main = a.is_main();
        let more = Button::new(SharedString::from(format!("account-more-{id}"))).ghost().small().icon(icon("ellipsis")).tooltip("Account options").dropdown_menu(move |menu, _, _| {
            let (w1, w2, w3) = (weak.clone(), weak.clone(), weak.clone());
            let (a1, a2, a3) = (menu_account.clone(), menu_account.clone(), menu_account.clone());
            menu.item(PopupMenuItem::new("Rename").icon(icon("pencil")).on_click(move |_, window, cx| {
                w1.update(cx, |t, cx| t.start_rename(&a1, window, cx)).ok();
            }))
            .item(PopupMenuItem::new("Sign in again").icon(icon("log-in")).on_click(move |_, window, cx| {
                w2.update(cx, |t, cx| t.dispatch(AppCommand::AccountSignIn { agent: AGENT, id: a2.id.clone() }, window, cx)).ok();
            }))
            // The login Claude Code has on its own isn't Mothr's to remove.
            .when(!main, |menu| {
                menu.separator().item(PopupMenuItem::new("Remove…").icon(icon("trash")).on_click(move |_, window, cx| {
                    w3.update(cx, |t, cx| confirm_remove(&t.store, &a3, window, cx)).ok();
                }))
            })
        });
        let sign_in = (signed_out && a.sign_in.is_none()).then(|| {
            let id = id.clone();
            Button::new(SharedString::from(format!("account-signin-{id}")))
                .small()
                .outline()
                .icon(icon("log-in"))
                .label("Sign in")
                .on_click(cx.listener(move |this, _, window, cx| this.dispatch(AppCommand::AccountSignIn { agent: AGENT, id: id.clone() }, window, cx)))
        });
        let flow = a.sign_in.clone().map(|f| self.render_sign_in(a, &f, window, cx));
        v_flex()
            .gap(sz(8.))
            .py(sz(8.))
            .child(
                h_flex()
                    .gap(sz(10.))
                    .items_center()
                    .child(icon("circle-user").size(sz(16.)).flex_none().text_color(pal.text_faint))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(title)
                            .when(!detail.is_empty(), |d| d.child(div().text_size(sz(tokens::text::XS)).truncate().text_color(if signed_out { pal.warning } else { pal.text_muted }).child(detail))),
                    )
                    .children(sign_in)
                    .child(more),
            )
            .when_some(flow, |d, f| d.child(div().pl(sz(26.)).child(f)))
            .into_any_element()
    }
}

impl Render for Accounts {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let accounts: Vec<AgentAccount> = self.store.read(cx).accounts.iter().filter(|a| a.agent == AGENT).cloned().collect();
        let several = accounts.len() > 1;
        // A hub from before accounts lists none, and can't add any.
        if accounts.is_empty() {
            return div().into_any_element();
        }
        let rows: Vec<AnyElement> = accounts.iter().map(|a| self.render_account(a, window, cx)).collect();
        v_flex()
            .px(sz(14.))
            .pt(sz(4.))
            .pb(sz(12.))
            .border_t_1()
            .border_color(pal.border)
            .children(rows)
            .child(
                h_flex()
                    .gap(sz(10.))
                    .pt(sz(4.))
                    .items_center()
                    .child(
                        Button::new("account-add")
                            .small()
                            .outline()
                            .icon(icon("plus"))
                            .label("Add account")
                            .on_click(cx.listener(|this, _, window, cx| this.dispatch(AppCommand::AddAccount { agent: AGENT, name: String::new() }, window, cx))),
                    )
                    .child(div().flex_1().min_w_0().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(if several {
                        "Pick one per workspace, or for a single chat in the new-chat box."
                    } else {
                        "Use a second Claude subscription, such as work and personal. Settings, skills and past chats are shared."
                    })),
            )
            .into_any_element()
    }
}
