//! Pairing with a computer: scan the code it shows, or paste its link.

use crate::hub::{self, Computers};
use crate::platform::{Haptic, platform};
use crate::shell::{self, Route};
use crate::ui::*;
use gpui_kit::component::{
    Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogFooter,
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_ui::kit::*;
use mothr_ui::tokens::{self, Palette, sz};

pub struct PairPage {
    computers: Entity<Computers>,
    link: Entity<InputState>,
    error: Option<String>,
    _sub: Subscription,
}

impl PairPage {
    pub fn new(computers: Entity<Computers>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let link = cx.new(|cx| InputState::new(window, cx).placeholder("http://…/?token=…"));
        let sub = cx.subscribe_in(&link, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                this.error = None;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.pair(window, cx),
            _ => {}
        });
        Self { computers, link, error: None, _sub: sub }
    }

    fn pair(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let link = self.link.read(cx).value().trim().to_string();
        match self.computers.update(cx, |c, cx| c.add(&link, cx)) {
            Ok(()) => {
                platform(cx).haptic(Haptic::Success);
                shell::show_tab(shell::Tab::Chats, window, cx);
            }
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }
}

/// A link another app opened this one with. Any app or web page can do that, so the user says
/// whether it's a computer of theirs, unless it is one they paired before.
pub fn ask(link: String, computers: Entity<Computers>, window: &mut Window, cx: &mut App) {
    let (server, link) = match mothr_client::Pairing::parse(&link) {
        Ok(p) => (p.base.clone(), p.link()),
        Err(e) => return hub::fail(e, window, cx),
    };
    let known = computers.read(cx).has(&link, cx);
    let add = move |window: &mut Window, cx: &mut App| match computers.update(cx, |c, cx| c.add(&link, cx)) {
        Ok(()) => shell::show_tab(shell::Tab::Chats, window, cx),
        Err(e) => hub::fail(e, window, cx),
    };
    if known {
        return add(window, cx);
    }
    window.open_dialog(cx, move |dialog, window, _| {
        let (server, add) = (server.clone(), add.clone());
        dialog
            .title("Pair with this computer?")
            .w(mothr_ui::pr::fit(400., window))
            .content(move |content, _, cx| {
                let pal = tokens::p(cx);
                content.child(
                    v_flex()
                        .gap(sz(10.))
                        .child(div().font_family(tokens::FONT_MONO).text_size(sz(tokens::text::SM)).child(server.clone()))
                        .child(div().text_color(pal.text_muted).child("Only pair with a computer of yours: what you write and attach goes to it.")),
                )
            })
            .footer(
                DialogFooter::new()
                    .gap(sz(8.))
                    .child(Button::new("link-cancel").ghost().tappable().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("link-pair").primary().tappable().label("Pair").on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        add(window, cx);
                    })),
            )
    });
}

/// Scan the code and pair with what it holds.
fn scan(computers: &Entity<Computers>, window: &mut Window, cx: &mut App) {
    let Some(code) = platform(cx).scan_code() else { return };
    let computers = computers.clone();
    window
        .spawn(cx, async move |cx| {
            // Dropped: the user went back.
            let Ok(link) = code.await else { return };
            let _ = cx.update(|window, cx| match computers.update(cx, |c, cx| c.add(link.trim(), cx)) {
                Ok(()) => {
                    platform(cx).haptic(Haptic::Success);
                    shell::show_tab(shell::Tab::Chats, window, cx);
                }
                Err(_) => hub::fail("That code isn't a Mothr pairing link.", window, cx),
            });
        })
        .detach();
}

fn can_scan(cx: &App) -> bool {
    // Asking opens nothing where it can't be done; where it can, only phones have the camera.
    use crate::platform::Kind;
    matches!(platform(cx).kind(), Kind::Android | Kind::Ios)
}

fn step(n: &'static str, text: impl IntoElement, pal: &Palette) -> Div {
    h_flex()
        .w_full()
        .gap(sz(12.))
        .items_start()
        .child(div().flex_none().size(sz(24.)).flex().items_center().justify_center().rounded_full().bg(pal.surface_hover).text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(n))
        .child(div().flex_1().min_w_0().pt(sz(2.)).child(text))
}

impl Render for PairPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let ready = !self.link.read(cx).value().trim().is_empty();
        let computers = self.computers.clone();
        let scans = can_scan(cx);
        let scan_button = big_button("scan", "Scan the code").primary().icon(icon("scan-line")).on_click(move |_, window, cx| scan(&computers, window, cx));
        let pair = big_button("pair", "Pair").disabled(!ready).on_click(cx.listener(|this, _, window, cx| this.pair(window, cx)));
        v_flex().size_full().child(title_bar("Add a computer", None, &pal)).child(
            scroll("pair").child(
                v_flex()
                    .w_full()
                    .max_w(sz(520.))
                    .mx_auto()
                    .px(sz(18.))
                    .py(sz(18.))
                    .gap(sz(18.))
                    .child(
                        v_flex()
                            .gap(sz(12.))
                            .child(step("1", "On the computer, open Mothr → Settings → Remote and turn Remote on.", &pal))
                            .child(step("2", if scans { "Scan the code it shows, or copy the link from there and paste it here." } else { "Copy the pairing link it shows and paste it here." }, &pal)),
                    )
                    .when(scans, |d| d.child(scan_button))
                    .child(
                        v_flex()
                            .gap(sz(8.))
                            .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child("Pairing link"))
                            .child(Input::new(&self.link).large().tappable())
                            .when_some(self.error.clone(), |d, e| d.child(div().text_size(sz(tokens::text::SM)).text_color(pal.danger).child(e)))
                            .child(if scans { pair.outline() } else { pair.primary() }),
                    )
                    .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child("The link holds a secret token: whoever has it can use your agents. A server without a screen shows it with `mothr-hubd pair`.")),
            ),
        )
    }
}

/// What there is to see before a computer is paired. In a browser the page's own link was the
/// pairing, so all it can say is where to get a new one.
pub fn welcome(unauthorized: bool, computers: Entity<Computers>, cx: &App) -> AnyElement {
    let pal = tokens::p(cx);
    let web = platform(cx).kind() == crate::platform::Kind::Web;
    let (title, text) = match (web, unauthorized) {
        (true, _) => ("This link doesn't work", "Open the link again from Mothr on your computer: Settings → Remote. A link made before the token was changed no longer works."),
        (_, true) => ("Pair again", "The computer has a new token since this device was paired."),
        _ => ("Your agents, wherever you are", "Pair with the computer they run on to read, answer and start chats from here."),
    };
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .px(sz(28.))
        .child(
            v_flex()
                .w_full()
                .max_w(sz(380.))
                .items_center()
                .gap(sz(14.))
                .child(logo_mark(64., &pal))
                .child(div().pt(sz(6.)).text_center().text_size(sz(tokens::text::XXL)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_center().text_color(pal.text_muted).child(text))
                .when(!web, |d| {
                    let scans = can_scan(cx);
                    d.child(
                        v_flex()
                            .pt(sz(14.))
                            .w_full()
                            .gap(sz(10.))
                            .when(scans, |d| d.child(big_button("welcome-scan", "Scan the code").primary().icon(icon("scan-line")).on_click(move |_, window, cx| scan(&computers, window, cx))))
                            .child({
                                let b = big_button("welcome-link", if scans { "Enter a link" } else { "Pair a computer" });
                                if scans { b.outline() } else { b.primary() }.on_click(|_, window, cx| shell::open(Route::Pair, window, cx))
                            }),
                    )
                }),
        )
        .into_any_element()
}
