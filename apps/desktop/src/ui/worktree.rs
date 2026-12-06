//! A chat's git worktree in the desktop app: the question when a chat or its worktree goes,
//! and the small actions on the folder.

use super::kit::*;
use super::tokens::{self, sz};
use crate::store::Store;
use gpui_kit::component::{
    WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::{DialogContent, DialogFooter},
    h_flex,
    switch::Switch,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;

/// "fix-login" for "mothr/fix-login": what a chat's branch is called where room is short.
pub fn short_branch(branch: &str) -> &str {
    branch.strip_prefix(mothr_git::worktree::BRANCH_PREFIX).unwrap_or(branch)
}

/// The chat's worktree while it still exists on disk.
pub fn live(meta: &SessionMeta) -> Option<&Worktree> {
    meta.worktree.as_ref().filter(|w| !w.removed && !w.creating)
}

/// Delete a chat. A chat with a worktree asks first whether the worktree goes with it.
pub fn delete_chat(store: &Entity<Store>, id: SessionId, window: &mut Window, cx: &mut App) {
    let has_worktree = store.read(cx).session(id).is_some_and(|s| s.meta.parent.is_none() && live(&s.meta).is_some());
    if has_worktree {
        ask(store.clone(), id, true, window, cx);
    } else {
        store.update(cx, |s, cx| {
            s.dispatch(AppCommand::Delete { id }, window, cx);
        });
    }
}

/// Ask before removing a chat's worktree (and with it the chat, when `delete_chat`): what it has
/// that would be lost, and whether its branch goes too. Nothing is removed without a yes.
pub fn ask(store: Entity<Store>, id: SessionId, delete_chat: bool, window: &mut Window, cx: &mut App) {
    let Some(meta) = store.read(cx).session(id).map(|s| s.meta.clone()) else { return };
    let Some(w) = live(&meta).cloned() else { return };
    let hub = store.read(cx).hub.clone();
    let status = cx.background_executor().spawn(async move { hub.worktree_status(id) });
    window
        .spawn(cx, async move |cx| {
            let status = status.await.unwrap_or_default();
            let _ = cx.update(|window, cx| open(store, meta, w, status, delete_chat, window, cx));
        })
        .detach();
}

fn open(store: Entity<Store>, meta: SessionMeta, w: Worktree, status: WorktreeStatus, delete_chat: bool, window: &mut Window, cx: &mut App) {
    let id = meta.id;
    let branch_too = cx.new(|_| false);
    let risk = status.describe();
    window.open_dialog(cx, move |dialog, _, _| {
        let (store, w, risk, branch_too) = (store.clone(), w.clone(), risk.clone(), branch_too.clone());
        let at_risk = status.at_risk();
        let title = if delete_chat { "Delete this chat?" } else { "Remove the worktree?" };
        let body = {
            let (w, risk, branch_too) = (w.clone(), risk.clone(), branch_too.clone());
            move |content: DialogContent, _: &mut Window, cx: &mut App| {
                let pal = tokens::p(cx);
                let delete_too = *branch_too.read(cx);
                let toggle = branch_too.clone();
                content.child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap(sz(10.))
                        .text_size(sz(tokens::text::BASE))
                        .child(div().text_color(pal.text_muted).child(format!("This chat runs in a worktree on {}, started from {}. Its folder stays on disk until you remove it.", w.branch, w.base)))
                        .when_some(risk.clone(), |d, r| {
                            d.child(
                                h_flex()
                                    .gap(sz(8.))
                                    .items_start()
                                    .text_color(pal.warning)
                                    .child(icon("triangle-alert").size(sz(15.)).mt(sz(2.)))
                                    .child(div().flex_1().min_w_0().child(format!("It has {r}. Removing the folder loses the uncommitted files; deleting the branch loses the commits."))),
                            )
                        })
                        .child(
                            h_flex()
                                .gap(sz(10.))
                                .items_center()
                                .text_color(pal.text_muted)
                                .child(Switch::new("worktree-drop-branch").checked(delete_too).on_change(move |v: &bool, window, cx| {
                                    let v = *v;
                                    toggle.update(cx, |t, cx| {
                                        *t = v;
                                        cx.notify();
                                    });
                                    window.refresh();
                                }))
                                .child(div().flex_1().min_w_0().child(format!("Also delete the branch {}", w.branch))),
                        ),
                )
            }
        };
        let remove = {
            let (store, branch_too) = (store.clone(), branch_too.clone());
            Button::new("worktree-remove")
                .danger()
                .label(if delete_chat { "Delete and remove worktree" } else { "Remove worktree" })
                .on_click(move |_, window, cx| {
                    let delete_branch = *branch_too.read(cx);
                    window.close_dialog(cx);
                    store.update(cx, |s, cx| {
                        // They have read what is at stake: go ahead even with changes in it.
                        s.dispatch(AppCommand::RemoveWorktree { id, delete_branch, force: at_risk }, window, cx);
                        if delete_chat {
                            s.dispatch(AppCommand::Delete { id }, window, cx);
                        }
                    });
                })
        };
        let keep = delete_chat.then(|| {
            let store = store.clone();
            Button::new("worktree-keep").label("Delete, keep worktree").on_click(move |_, window, cx| {
                window.close_dialog(cx);
                store.update(cx, |s, cx| {
                    s.dispatch(AppCommand::Delete { id }, window, cx);
                });
            })
        });
        dialog.title(title).w(sz(520.)).content(body).footer(
            DialogFooter::new()
                .gap(sz(8.))
                .child(Button::new("worktree-cancel").ghost().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                .children(keep)
                .child(remove),
        )
    });
}

/// Show the worktree folder in the file manager.
pub fn open_folder(path: &std::path::Path, cx: &mut App) {
    cx.open_url(&format!("file://{}", path.display()));
}

/// Put the worktree's path on the clipboard.
pub fn copy_path(path: &std::path::Path, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
}

/// The quiet branch label after a chat's folder in its header.
pub fn tag(w: &Worktree, pal: &tokens::Palette) -> impl IntoElement + use<> {
    let (text, color) = if w.creating {
        ("Creating worktree…".to_string(), pal.brand)
    } else if w.removed {
        ("worktree removed".to_string(), pal.text_faint)
    } else {
        (w.branch.clone(), pal.text_faint)
    };
    let tip = format!("{} on {}, started from {}", tildify(&w.path), w.branch, w.base);
    h_flex()
        .id("worktree-tag")
        .flex_none()
        .gap(sz(4.))
        .items_center()
        .text_color(color)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(div().text_color(pal.text_faint).child("·"))
        .child(icon("git-fork").size(sz(11.)))
        .child(text)
}
