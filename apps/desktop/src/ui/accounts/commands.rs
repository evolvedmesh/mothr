//! Choosing and managing an agent's accounts, for the command palette.

use super::*;
use crate::ui::palette::{Commands, anything, not_empty};
use std::rc::Rc;

/// Asks which of `choices` to use; one that is signed out isn't offered.
pub fn account_command(out: &mut Commands, category: &'static str, title: &str, choices: Vec<AgentAccount>, current: Option<AccountId>, pick: impl Fn(AccountId, &mut Window, &mut App) + 'static) {
    let pick = Rc::new(pick);
    out.pick(category, title, "Which account", move |out, _, _| {
        for a in choices.iter().filter(|a| a.signed_in != Some(false)) {
            let (pick, id) = (pick.clone(), a.id.clone());
            out.add("", a.label(), move |window, cx| pick(id.clone(), window, cx)).detail(a.detail()).icon("circle-user").on(a.key() == current);
        }
    })
    .alias("Switch Account");
}

impl Accounts {
    /// Adding, signing in, renaming and removing. Signing in goes on in Settings, which `show`
    /// opens.
    pub fn commands(store: &Entity<Store>, out: &mut Commands, show: impl Fn(&mut Window, &mut App) + Clone + 'static, cx: &App) {
        let send = |command: AppCommand| {
            let (store, show) = (store.clone(), show.clone());
            move |window: &mut Window, cx: &mut App| {
                store.update(cx, |s, cx| s.dispatch(command.clone(), window, cx));
                show(window, cx);
            }
        };
        let s = store.read(cx);
        for agent in s.available_agents().into_iter().filter(|a| a.supports_accounts()) {
            out.add("Account", format!("Add a {} Account", agent.display_name()), send(AppCommand::AddAccount { agent, name: String::new() })).alias("Sign In to Another Account");
        }
        for a in &s.accounts {
            let (agent, id, name) = (a.agent, a.id.clone(), a.label());
            if let Some(flow) = &a.sign_in {
                if let Some(url) = &flow.url {
                    out.link("Account", format!("Open the Sign-In Page of {name}"), url.clone());
                    out.copy("Account", format!("Copy the Sign-In Link of {name}"), url.clone());
                }
                let (store2, id2) = (store.clone(), id.clone());
                out.ask("Account", format!("Enter the Code for {name}…"), "Code from the sign-in page", "", not_empty, move |code, window, cx| {
                    store2.update(cx, |s, cx| s.dispatch(AppCommand::AccountSignInCode { agent, id: id2.clone(), code: code.trim().to_string() }, window, cx));
                });
                out.send(store, "Account", format!("Cancel Signing In to {name}"), AppCommand::AccountSignInCancel { agent, id: id.clone() });
            } else {
                out.add("Account", format!("Sign In to {name}"), send(AppCommand::AccountSignIn { agent, id: id.clone() })).id(format!("account.sign-in.{id}")).detail(a.detail());
            }
            let (store2, id2) = (store.clone(), id.clone());
            out.ask("Account", format!("Rename {name}…"), "What to call the account (empty shows its email)", a.name.clone(), anything, move |name, window, cx| {
                store2.update(cx, |s, cx| s.dispatch(AppCommand::RenameAccount { agent, id: id2.clone(), name }, window, cx));
            })
            .id(format!("account.rename.{id}"));
            if !a.is_main() {
                let (store, a) = (store.clone(), a.clone());
                out.add("Account", "Remove Account…", move |window, cx| confirm_remove(&store, &a, window, cx)).id(format!("account.remove.{id}")).detail(name.clone());
            }
        }
    }
}
