//! The Remote page: this computer's screen, your other computers' screens, and the computers
//! nearby that can be joined without a link.
//!
//! It is about the computer the app runs on, whichever computer's chats are on screen: viewing
//! happens here (another computer's screen opens in a window on this desk), and the computers
//! listed are the ones this desktop works with.

use super::kit::*;
use super::theme::card;
use super::tokens::{self, sz};
use crate::computers::{Computers, Joining, LOCAL, Status, Viewing};
use gpui_kit::component::{
    Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::{DialogContent, DialogFooter},
    h_flex,
    spinner::Spinner,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::{Found, JoinRequest, Nearby, ScreenStatus, VirtualDisplay};

pub struct RemotePage {
    computers: Entity<Computers>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl RemotePage {
    pub fn new(computers: Entity<Computers>, cx: &mut Context<Self>) -> Self {
        let subs = vec![cx.observe(&computers, |_, _, cx| cx.notify())];
        Self { computers, focus: cx.focus_handle(), _subs: subs }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    /// This computer: sharing its screen, and who may view it.
    fn render_here(&self, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let c = self.computers.read(cx);
        let settings = c.desktop().settings();
        let share = settings.screen.share;
        let virtual_on = settings.screen.virtual_display;
        let remote_on = settings.remote.enabled;
        let status = c.remote.screens.get(LOCAL).cloned();
        let joins = c.remote.joins.clone();
        let name = c.remote.me.as_ref().map(|m| m.name.clone()).unwrap_or_else(crate::screen::my_name);
        let loaded = c.remote.loaded;
        let computers = self.computers.clone();

        let line = screen_line(status.as_ref(), share, loaded, &pal);
        // Without a way to capture the screen there is nothing to turn on.
        let can_share = status.as_ref().is_none_or(|s| s.capture.is_some());
        let mut body = v_flex().gap(sz(12.)).child(
            h_flex()
                .gap(sz(12.))
                .items_center()
                .child(icon("monitor").size(sz(18.)).text_color(pal.text_muted))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::MEDIUM).child(format!("Share this screen · {name}")))
                        .child(div().text_size(sz(tokens::text::SM)).text_color(line.1).child(line.0)),
                )
                .child(Switch::new("screen-share-here").checked(share).disabled(!share && !can_share).on_change({
                    let computers = computers.clone();
                    move |v: &bool, _, cx| computers.update(cx, |c, cx| c.set_sharing(LOCAL, *v, cx))
                })),
        );
        if let Some(VirtualDisplay::Supported { how }) = status.as_ref().map(|s| s.virtual_display.clone())
            && (share || can_share)
        {
            body = body.child(
                h_flex()
                    .gap(sz(12.))
                    .items_center()
                    .pl(sz(30.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(sz(tokens::text::SM)).child("Virtual display"))
                            .child(div().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(format!("Each viewer gets a display of its own size, made as {how}. Off: they see your real screen."))),
                    )
                    .child(Switch::new("screen-virtual-here").small().checked(virtual_on).on_change({
                        let computers = computers.clone();
                        move |v: &bool, _, cx| computers.update(cx, |c, cx| c.set_virtual_display(LOCAL, *v, cx))
                    })),
            );
        } else if let Some(VirtualDisplay::Unsupported { why }) = status.as_ref().map(|s| s.virtual_display.clone())
            && share
        {
            body = body.child(div().pl(sz(30.)).text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(why));
        }
        if share && !remote_on {
            body = body.child(
                h_flex()
                    .pl(sz(30.))
                    .gap(sz(8.))
                    .items_center()
                    .child(div().flex_1().text_size(sz(tokens::text::XS)).text_color(pal.warning).child("Your other computers can't find this one while Remote is off (only one reached over SSH can view it)."))
                    .child(Button::new("remote-turn-on").small().label("Turn on Remote").on_click({
                        let computers = computers.clone();
                        move |_, _, cx| {
                            computers.update(cx, |c, _| {
                                let hub = c.desktop().clone();
                                let mut s = hub.settings();
                                s.remote.enabled = true;
                                if s.remote.tunnel == mothr_core::TunnelKind::None && s.remote.bind == "127.0.0.1" {
                                    s.remote.bind = "0.0.0.0".into();
                                }
                                hub.update_settings(s);
                            })
                        }
                    })),
            );
        }
        let watching = status.as_ref().map(|s| s.watching.clone()).unwrap_or_default();
        if share && !watching.is_empty() {
            body = body.child(
                h_flex()
                    .pl(sz(30.))
                    .gap(sz(8.))
                    .items_center()
                    .child(pulse_dot("screen-watching", pal.brand))
                    .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::SM)).child(format!("{} {} looking at this screen", watching.join(", "), if watching.len() == 1 { "is" } else { "are" }))),
            );
        }
        for j in joins {
            body = body.child(join_row(&self.computers, j, &pal));
        }
        card(cx).p(sz(16.)).child(body).into_any_element()
    }

    /// One of your other computers.
    fn render_computer(&self, id: &str, size: (u32, u32), cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let model = self.computers.read(cx);
        let Some(c) = model.get(id) else { return div().into_any_element() };
        let (computer_status, address) = (c.status.clone(), c.address());
        let status = model.remote.screens.get(id).cloned();
        let viewing = model.remote.viewing.get(id).cloned();
        let online = computer_status == Status::Online;
        let sharing = model.hub(id).is_some_and(|h| h.settings().screen.share);
        let (id, name) = (c.id.clone(), c.name.clone());
        let computers = self.computers.clone();
        let mut detail = match (&computer_status, &status) {
            (Status::Online, Some(s)) => screen_line(Some(s), sharing, true, &pal),
            (Status::Online, None) => ("Its Mothr is older and can't share its screen yet. Update it there.".into(), pal.text_faint),
            (Status::Connecting, _) => ("Connecting…".into(), pal.text_faint),
            (other, _) => (other.error().unwrap_or_default(), pal.danger),
        };
        if let Some(Viewing::Failed(e)) = &viewing {
            detail = (e.clone(), pal.danger);
        }
        let busy = match &viewing {
            Some(Viewing::Busy(step)) => Some(step.clone()),
            _ => None,
        };
        let can_view = online && sharing && status.as_ref().is_some_and(|s| s.running);
        let action = if let Some(step) = busy {
            h_flex().gap(sz(8.)).items_center().child(Spinner::new().small()).child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(step)).into_any_element()
        } else if online && status.is_some() && !sharing {
            Button::new(SharedString::from(format!("share-{id}"))).small().label("Share its screen").tooltip(format!("Turn on screen sharing on {name}")).on_click(move |_, _, cx| computers.update(cx, |c, cx| c.set_sharing(&id, true, cx))).into_any_element()
        } else {
            Button::new(SharedString::from(format!("view-{id}")))
                .primary()
                .small()
                .icon(icon("screen-share"))
                .label("View screen")
                .disabled(!can_view)
                .on_click(move |_, _, cx| computers.update(cx, |c, cx| c.view_screen(&id, size, cx)))
                .into_any_element()
        };
        h_flex()
            .gap(sz(12.))
            .px(sz(16.))
            .py(sz(12.))
            .items_center()
            .child(div().size(sz(8.)).flex_none().rounded_full().bg(if online { pal.success } else { pal.text_faint }))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(h_flex().gap(sz(6.)).child(div().truncate().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::MEDIUM).child(name)).child(div().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(address)))
                    .child(div().text_size(sz(tokens::text::SM)).text_color(detail.1).line_clamp(2).child(detail.0)),
            )
            .child(action)
            .into_any_element()
    }

    /// A computer found nearby that isn't added.
    fn render_nearby(&self, n: &Nearby, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let joining = self.computers.read(cx).remote.joining.get(&n.id).cloned();
        let computers = self.computers.clone();
        let where_ = match (n.found, n.same_owner) {
            (Found::Tailnet, true) => "On your tailnet · your account, joins without asking",
            (Found::Tailnet, false) => "On your tailnet · asks first",
            (Found::Network, _) => "On this network · asks first",
        };
        let (line, color) = match &joining {
            Some(Joining::Asking) => ("Asking…".to_string(), pal.text_faint),
            Some(Joining::Waiting) => (format!("Waiting for someone at {} to allow it…", n.name), pal.brand),
            Some(Joining::Failed(e)) => (e.clone(), pal.danger),
            None => (format!("{where_}{}", if n.screen { " · shares its screen" } else { "" }), pal.text_faint),
        };
        let action = match &joining {
            Some(Joining::Asking | Joining::Waiting) => {
                let id = n.id.clone();
                h_flex()
                    .gap(sz(8.))
                    .items_center()
                    .child(Spinner::new().small())
                    .child(Button::new(SharedString::from(format!("cancel-join-{}", n.id))).ghost().small().label("Cancel").on_click(move |_, _, cx| computers.update(cx, |c, cx| c.cancel_join(&id, cx))))
                    .into_any_element()
            }
            _ => {
                let n2 = n.clone();
                Button::new(SharedString::from(format!("join-{}", n.id))).small().icon(icon("plus")).label("Connect").on_click(move |_, _, cx| computers.update(cx, |c, cx| c.join(n2.clone(), cx))).into_any_element()
            }
        };
        h_flex()
            .gap(sz(12.))
            .px(sz(16.))
            .py(sz(12.))
            .items_center()
            .child(icon(if n.found == Found::Tailnet { "network" } else { "wifi" }).size(sz(15.)).text_color(pal.text_muted))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(h_flex().gap(sz(6.)).child(div().truncate().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::MEDIUM).child(n.name.clone())).child(div().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(format!("Mothr {}", n.version))))
                    .child(div().text_size(sz(tokens::text::SM)).text_color(color).line_clamp(2).child(line)),
            )
            .child(action)
            .into_any_element()
    }
}

/// What to say about a computer's sharing, and in what color.
fn screen_line(status: Option<&ScreenStatus>, share: bool, loaded: bool, pal: &tokens::Palette) -> (String, Hsla) {
    let Some(s) = status else {
        return (if loaded { "Its hub didn't answer.".into() } else { "Looking…".into() }, pal.text_faint);
    };
    if let Some(e) = &s.error {
        return (e.clone(), if share { pal.danger } else { pal.text_faint });
    }
    if !share {
        return ("Off. Your other computers can view and control it when it's on.".into(), pal.text_faint);
    }
    if !s.running {
        return ("Starting…".into(), pal.text_faint);
    }
    let mut line = match &s.capture {
        Some(how) => format!("On · {how}"),
        None => "On".to_string(),
    };
    if let Some((who, at)) = &s.last_session {
        let when = super::kit::relative_time(*at);
        line.push_str(&format!(" · {who} viewed it {}", if when == "now" { "just now".to_string() } else { format!("{when} ago") }));
    }
    match &s.warning {
        Some(w) => (format!("{line}. {w}"), pal.warning),
        None => (line, pal.success),
    }
}

fn join_row(computers: &Entity<Computers>, j: JoinRequest, pal: &tokens::Palette) -> AnyElement {
    let (allow, deny) = (computers.clone(), computers.clone());
    let (a_id, d_id) = (j.id.clone(), j.id.clone());
    h_flex()
        .gap(sz(10.))
        .px(sz(12.))
        .py(sz(10.))
        .items_center()
        .rounded(sz(tokens::radius::MD))
        .bg(pal.brand.opacity(0.08))
        .child(icon("user-plus").size(sz(15.)).text_color(pal.brand))
        .child(div().flex_1().min_w_0().text_size(sz(tokens::text::SM)).child(format!("{} ({}) asks to connect to this computer", j.name, j.from)))
        .child(Button::new(SharedString::from(format!("deny-{}", j.id))).ghost().small().label("Deny").on_click(move |_, _, cx| deny.update(cx, |c, cx| c.answer_join(&d_id, false, cx))))
        .child(Button::new(SharedString::from(format!("allow-{}", j.id))).primary().small().label("Allow").on_click(move |_, _, cx| allow.update(cx, |c, cx| c.answer_join(&a_id, true, cx))))
        .into_any_element()
}

/// The screen size to ask a stream for: the display this window is on, in pixels.
pub(super) fn stream_size(window: &Window, cx: &App) -> (u32, u32) {
    let scale = window.scale_factor();
    let size = window.display(cx).map(|d| d.bounds().size).unwrap_or(size(px(1920.), px(1080.)));
    let even = |v: f32| (((v * scale).round() as u32) / 2 * 2).clamp(640, 7680);
    (even(f32::from(size.width)), even(f32::from(size.height)))
}

impl Render for RemotePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.computers.update(cx, |c, _| c.want_remote());
        let pal = tokens::p(cx);
        let size = stream_size(window, cx);
        let here = self.render_here(cx);
        let (others, nearby, loaded): (Vec<_>, Vec<Nearby>, bool) = {
            let c = self.computers.read(cx);
            let others: Vec<String> = c.list.iter().filter(|x| !x.is_local()).map(|x| x.id.clone()).collect();
            (others, c.remote.new_nearby(&c.list).cloned().collect(), c.remote.loaded)
        };
        let mut yours = v_flex();
        for (i, id) in others.iter().enumerate() {
            yours = yours.when(i > 0, |d| d.child(div().h(px(1.)).bg(pal.border))).child(self.render_computer(id, size, cx));
        }
        let mut near = v_flex();
        for (i, n) in nearby.iter().enumerate() {
            near = near.when(i > 0, |d| d.child(div().h(px(1.)).bg(pal.border))).child(self.render_nearby(n, cx));
        }
        let heading = |title: &'static str, note: Option<String>| {
            h_flex()
                .gap(sz(8.))
                .items_baseline()
                .child(div().text_size(sz(tokens::text::SM)).font_weight(FontWeight::SEMIBOLD).text_color(pal.text_muted).child(title))
                .children(note.map(|n| div().text_size(sz(tokens::text::XS)).text_color(pal.text_faint).child(n)))
        };
        let computers = self.computers.clone();
        v_flex()
            .id("remote-page")
            .key_context("RemotePage")
            .track_focus(&self.focus)
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .w_full()
                    .max_w(sz(820.))
                    .mx_auto()
                    .px(sz(24.))
                    .pt(sz(28.))
                    .pb(sz(32.))
                    .gap(sz(18.))
                    .child(
                        v_flex()
                            .gap(sz(2.))
                            .child(div().text_size(sz(tokens::text::XXL)).font_weight(FontWeight::SEMIBOLD).child("Remote"))
                            .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child("See and control your other computers' screens, and let them see this one. Low-latency streams with mouse and keyboard, straight from Mothr.")),
                    )
                    .child(v_flex().gap(sz(8.)).child(heading("THIS COMPUTER", None)).child(here))
                    .child(
                        v_flex()
                            .gap(sz(8.))
                            .child(heading("YOUR COMPUTERS", None))
                            .child(if others.is_empty() {
                                card(cx)
                                    .p(sz(16.))
                                    .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child("No other computers yet. Connect one found nearby, or add one over SSH or with a pairing link."))
                                    .into_any_element()
                            } else {
                                card(cx).child(yours).into_any_element()
                            }),
                    )
                    .child(
                        v_flex()
                            .gap(sz(8.))
                            .child(h_flex().child(heading("NEARBY", Some("Computers running Mothr on this network or your tailnet".into()))).child(div().flex_1()).child(
                                Button::new("remote-add-computer").ghost().small().icon(icon("plus")).label("Add by SSH or link").on_click(move |_, window, cx| super::computers::open_add(computers.clone(), window, cx)),
                            ))
                            .child(if nearby.is_empty() {
                                card(cx)
                                    .p(sz(16.))
                                    .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child(if loaded {
                                        "None found. A computer shows up here once its Mothr has Remote on: on this network, or on your tailnet with Tailscale."
                                    } else {
                                        "Looking…"
                                    }))
                                    .into_any_element()
                            } else {
                                card(cx).child(near).into_any_element()
                            }),
                    ),
            )
    }
}

/// Ask whether a computer may join this one.
pub fn ask_join(computers: Entity<Computers>, request: JoinRequest, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, _| {
        let (allow, deny, request) = (computers.clone(), computers.clone(), request.clone());
        let (a_id, d_id) = (request.id.clone(), request.id.clone());
        let body = {
            let request = request.clone();
            move |content: DialogContent, _: &mut Window, cx: &mut App| {
                let pal = tokens::p(cx);
                content.child(div().text_size(sz(tokens::text::BASE)).text_color(pal.text_muted).child(format!(
                    "From {}. Allowed, it can use Mothr here like you do: run chats, read this computer's files, and view this screen while you share it. You can remove it later by changing the pairing token in Settings → Remote.",
                    request.from
                )))
            }
        };
        dialog.title(format!("Let {} connect?", request.name)).w(sz(500.)).content(body).footer(
            DialogFooter::new()
                .gap(sz(8.))
                .child(Button::new("join-deny").ghost().label("Deny").on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    deny.update(cx, |c, cx| c.answer_join(&d_id, false, cx));
                }))
                .child(Button::new("join-allow").primary().label("Allow").on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    allow.update(cx, |c, cx| c.answer_join(&a_id, true, cx));
                })),
        )
    });
}
