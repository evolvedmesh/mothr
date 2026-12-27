//! The paired computers: which one is on screen, their names, and letting go of one.

use crate::chats::ask_text;
use crate::hub::{Computers, Hub};
use crate::shell::{self, Route};
use crate::ui::*;
use gpui_kit::component::{
    WindowExt as _, h_flex,
    button::{Button, ButtonVariants as _},
    dialog::DialogFooter,
    menu::DropdownMenu as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_client::ConnectionState;
use mothr_ui::kit::*;
use mothr_ui::tokens::{self, Palette, sz};

/// How the link to a computer is, in a word or two, and its color.
pub fn state_of(hub: &Hub, pal: &Palette) -> (String, Hsla) {
    match hub.conn.state {
        ConnectionState::Connected if hub.conn.needs_you > 0 => (format!("{} need{} you", hub.conn.needs_you, if hub.conn.needs_you == 1 { "s" } else { "" }), pal.warning),
        ConnectionState::Connected => ("Connected".into(), pal.success),
        ConnectionState::Connecting => ("Connecting…".into(), pal.text_faint),
        ConnectionState::Unauthorized => ("Needs a new pairing link".into(), pal.danger),
        ConnectionState::Idle | ConnectionState::Reconnecting => ("Can't be reached".into(), pal.text_faint),
    }
}

/// The rows of the paired computers. A tap on one goes to it.
fn rows(computers: &Entity<Computers>, manage: bool, pal: &Palette, cx: &App) -> Vec<AnyElement> {
    let list = computers.read(cx);
    let current = list.current().map(|h| h.entity_id());
    let names: Vec<String> = list.list.iter().map(|h| h.read(cx).name()).collect();
    list.list
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let hub = h.read(cx);
            let on = Some(h.entity_id()) == current;
            let name = names[i].clone();
            let (state, color) = state_of(hub, pal);
            // Two that go by the same name are told apart by where they are.
            let twin = names.iter().filter(|n| **n == name).count() > 1;
            let sub = if twin { format!("{state} · {}", hub.client.server()) } else { state };
            let link = hub.saved.link.clone();
            let go = {
                let (computers, link) = (computers.clone(), link.clone());
                move |window: &mut Window, cx: &mut App| {
                    computers.update(cx, |c, cx| c.switch(&link, cx));
                    if manage { shell::back(window, cx) } else { shell::close_sheet(window, cx) }
                }
            };
            row(("computer", i), None, name.clone(), None, pal)
                .cursor_pointer()
                .active(|d| d.opacity(0.7))
                .on_click(move |_, window, cx| go(window, cx))
                .child(h_flex().flex_none().max_w(sz(190.)).gap(sz(6.)).items_center().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(div().flex_none().size(sz(7.)).rounded_full().bg(color)).child(div().truncate().child(sub)))
                .when(on, |d| d.child(icon("check").flex_none().size(sz(17.)).text_color(pal.brand)))
                .when(manage, |d| {
                    let computers = computers.clone();
                    d.child(Button::new(("computer-menu", i)).ghost().tappable().icon(icon("ellipsis-vertical")).dropdown_menu(move |menu, _, _| {
                        let (rename, remove) = ((computers.clone(), link.clone(), name.clone()), (computers.clone(), link.clone(), name.clone()));
                        menu.item(mothr_ui::menus::item("Rename").icon(icon("pencil")).on_click(move |_, window, cx| {
                            let (computers, link, name) = rename.clone();
                            ask_text("Rename the computer", &name, "Name", move |text, _, cx| computers.update(cx, |c, cx| c.rename(&link, &text, cx)), window, cx);
                        }))
                        .item(mothr_ui::menus::item("Unpair").icon(icon("unplug")).on_click(move |_, window, cx| unpair(remove.clone(), window, cx)))
                    }))
                })
                .into_any_element()
        })
        .collect()
}

fn unpair((computers, link, name): (Entity<Computers>, String, String), window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, window, _| {
        let (computers, link) = (computers.clone(), link.clone());
        dialog
            .title(format!("Unpair {name}?"))
            .w(mothr_ui::pr::fit(400., window))
            .content(|content, _, _| content.child("This device forgets it and its link. The chats stay on the computer."))
            .footer(
                DialogFooter::new()
                    .gap(sz(8.))
                    .child(Button::new("keep").ghost().tappable().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("unpair").danger().tappable().label("Unpair").on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        computers.update(cx, |c, cx| c.remove(&link, cx));
                    })),
            )
    });
}

/// The sheet behind the computer's name on the chat list.
pub fn open_switcher(window: &mut Window, cx: &mut App) {
    let Some(computers) = shell::computers(cx) else { return };
    let sheet = shell::drawn(cx, move |_, cx| {
        let pal = tokens::p(cx);
        v_flex()
            .p(sz(14.))
            .gap(sz(12.))
            .child(group(None, rows(&computers, false, &pal, cx), &pal))
            .child(
                h_flex()
                    .gap(sz(8.))
                    .child(Button::new("add").outline().icon(icon("plus")).tappable().label("Add a computer").on_click(|_, window, cx| {
                        shell::close_sheet(window, cx);
                        shell::open(Route::Pair, window, cx);
                    }))
                    .child(Button::new("manage").ghost().tappable().label("Manage").on_click(|_, window, cx| {
                        shell::close_sheet(window, cx);
                        shell::open(Route::Computers, window, cx);
                    })),
            )
            .into_any_element()
    });
    shell::open_sheet("Computers", sheet, window, cx);
}

pub struct ComputersPage {
    computers: Entity<Computers>,
    _sub: Subscription,
}

impl ComputersPage {
    pub fn new(computers: Entity<Computers>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&computers, |_, _, cx| cx.notify());
        Self { computers, _sub: sub }
    }
}

impl Render for ComputersPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        v_flex().size_full().child(title_bar("Computers", None, &pal)).child(
            scroll("computers")
                .p(sz(14.))
                .gap(sz(14.))
                .child(group(None, rows(&self.computers, true, &pal, cx), &pal))
                .child(big_button("add", "Add a computer").outline().icon(icon("plus")).on_click(|_, window, cx| shell::open(Route::Pair, window, cx))),
        )
    }
}
