//! Choosing a folder on the computer whose hub is in use: the system's dialog for this computer,
//! a typed path for another (its folders can't be browsed from here).

use super::tokens::{self, sz};
use gpui_kit::component::{
    WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::{DialogContent, DialogFooter},
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::*;
use mothr_client::local::HubClient;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// Ask for a folder; `done` gets it. `computer` names where it is, for another computer's.
pub fn pick(hub: &Arc<HubClient>, computer: String, prompt: &'static str, window: &mut Window, cx: &mut App, done: impl Fn(PathBuf, &mut Window, &mut App) + 'static) {
    if hub.is_local() {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(prompt.into()) });
        let done = Rc::new(done);
        window
            .spawn(cx, async move |cx| {
                if let Ok(Ok(Some(paths))) = rx.await
                    && let Some(path) = paths.into_iter().next()
                {
                    let _ = cx.update(|window, cx| done(path, window, cx));
                }
            })
            .detach();
        return;
    }
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("/home/you/projects/repo"));
    input.update(cx, |i, cx| i.focus(window, cx));
    let done = Rc::new(done);
    let enter = {
        let (input, done) = (input.clone(), done.clone());
        window.subscribe(&input.clone(), cx, move |_, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                accept(&input, &done, window, cx);
            }
        })
    };
    enter.detach();
    window.open_dialog(cx, move |dialog, _, _| {
        let (input, done) = (input.clone(), done.clone());
        let title = format!("{prompt} on {computer}");
        let body = {
            let input = input.clone();
            move |content: DialogContent, _: &mut Window, cx: &mut App| {
                let pal = tokens::p(cx);
                content.child(
                    v_flex()
                        .gap(sz(8.))
                        .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child("Type the folder's full path on that computer."))
                        .child(Input::new(&input)),
                )
            }
        };
        dialog.title(title).w(sz(480.)).content(body).footer(
            DialogFooter::new()
                .gap(sz(8.))
                .child(Button::new("folder-cancel").ghost().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                .child(Button::new("folder-ok").primary().label("Open").on_click(move |_, window, cx| accept(&input, &done, window, cx))),
        )
    });
}

fn accept(input: &Entity<InputState>, done: &Rc<impl Fn(PathBuf, &mut Window, &mut App) + 'static + ?Sized>, window: &mut Window, cx: &mut App) {
    let text = input.read(cx).value().trim().to_string();
    // A whole path on a Unix computer, or a drive on a Windows one.
    let whole = text.starts_with('/') || text.as_bytes().get(1) == Some(&b':');
    if !whole {
        return;
    }
    window.close_dialog(cx);
    done(PathBuf::from(text), window, cx);
}
