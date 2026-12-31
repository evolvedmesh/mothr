//! Settings → Remote (the phone server: how it is reached, pairing, who may connect) and Screen
//! sharing (how other computers' screens look here).

use super::*;
use crate::remote::{generate_token, qr_matrix};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::{Button, ButtonVariants as _}};

impl SettingsView {
    pub(super) fn render_remote(&mut self, s: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let status = self.remote.status();
        let busy = self.remote.is_busy();
        let pairing = self.remote.pairing_url();
        let r = s.remote.clone();
        let tunnels = self.tunnels.clone();

        let mut tunnel_row = h_flex().gap_2().flex_wrap();
        for kind in [TunnelKind::None, TunnelKind::Tailscale, TunnelKind::DevTunnel] {
            let available = tunnels.supports(kind);
            let selected = r.tunnel == kind;
            tunnel_row = tunnel_row.child(
                v_flex()
                    .id(ElementId::Name(format!("tunnel-{kind:?}").into()))
                    .w(sz(168.))
                    .p_3()
                    .gap_1()
                    .rounded(sz(10.))
                    .border_1()
                    .border_color(if selected { theme.primary } else { theme.border })
                    .when(selected, |d| d.bg(theme.primary.opacity(0.07)))
                    .when(!available, |d| d.opacity(0.5))
                    .when(available, |d| {
                        d.cursor_pointer().hover(|d| d.bg(theme.list_hover)).on_click(cx.listener(move |this, _, _, cx| {
                            this.update(cx, |s| {
                                s.remote.tunnel = kind;
                                if kind == TunnelKind::None {
                                    s.remote.bind = "0.0.0.0".into();
                                } else {
                                    s.remote.bind = "127.0.0.1".into();
                                }
                            })
                        }))
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(icon(match kind {
                                TunnelKind::None => "wifi",
                                TunnelKind::Tailscale => "network",
                                TunnelKind::DevTunnel => "link",
                            }).size(sz(15.)))
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(match kind {
                                TunnelKind::None => "Local network",
                                TunnelKind::Tailscale => "Tailscale",
                                TunnelKind::DevTunnel => "Dev Tunnels",
                            })),
                    )
                    .child(div().text_xs().text_color(theme.muted_foreground).child(match (kind, available) {
                        (_, false) => "Not installed".to_string(),
                        (TunnelKind::None, _) => "Same Wi-Fi / LAN only".into(),
                        (TunnelKind::Tailscale, _) => "Private to your tailnet".into(),
                        (TunnelKind::DevTunnel, _) => "Microsoft dev tunnel".into(),
                    })),
            );
        }

        // With Tailscale or a tunnel the local address is loopback: no use to a phone.
        let public_label = if r.tunnel == TunnelKind::Tailscale { "Tailnet" } else { "Public" };
        let urls = v_flex()
            .gap_2()
            .when_some(status.public_url.clone(), |d, u| d.child(url_row(public_label, u, cx)))
            .when_some(status.local_url.clone().filter(|_| r.tunnel == TunnelKind::None), |d, u| d.child(url_row("Local", u, cx)));

        let qr = pairing.as_ref().map(|p| qr_code(p, 3.4));
        let copy_link = pairing.clone();
        let tailscale_help = r.tunnel == TunnelKind::Tailscale
            && status.public_url.is_some()
            && status.warning.is_none()
            && status.connected_clients == 0;

        let switch = Switch::new("remote-enabled").checked(r.enabled).on_change(cx.listener(|this, v: &bool, _, cx| {
            let v = *v;
            this.update(cx, |s| {
                s.remote.enabled = v;
                // LAN mode must listen on the network to be reachable from a phone.
                if v && s.remote.tunnel == TunnelKind::None && s.remote.bind == "127.0.0.1" {
                    s.remote.bind = "0.0.0.0".into();
                }
            })
        }));
        let enable = row(
            "Mothr Remote",
            "Let paired phones, browsers and computers connect to this computer",
            h_flex().gap(sz(10.)).items_center().when(busy, |d| d.child(gpui_kit::component::spinner::Spinner::new().small())).child(switch),
            cx,
        );
        let connection = wide_row(
            "Connection",
            if tunnels.tailscale.is_none() { "To reach this computer from anywhere, install Tailscale from tailscale.com/download." } else { "How they reach it" },
            tunnel_row,
            cx,
        );
        let mut main = vec![enable, connection];
        if status.running || status.error.is_some() {
            main.push(
                h_flex()
                    .gap_6()
                    .items_start()
                    .when_some(qr, |d, q| {
                        d.child(
                            v_flex()
                                .items_center()
                                .gap_2()
                                .child(q)
                                .child(div().text_xs().text_color(theme.muted_foreground).child("Scan with the Mothr app"))
                                .when_some(copy_link, |d, link| {
                                    d.child(Button::new("copy-pairing-link").ghost().small().icon(icon("copy")).label("Copy pairing link").on_click(
                                        move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(link.clone())),
                                    ))
                                }),
                        )
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_3()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(div().size(sz(8.)).rounded_full().bg(if status.running { theme.success } else { theme.danger }))
                                    .child(div().text_sm().child(if status.running {
                                        format!(
                                            "Running · {} device{} connected",
                                            status.connected_clients,
                                            if status.connected_clients == 1 { "" } else { "s" }
                                        )
                                    } else {
                                        "Not running".into()
                                    })),
                            )
                            .child(urls)
                            .when_some(status.error.clone(), |d, e| {
                                d.child(div().w_full().text_xs().text_color(theme.danger).child(e))
                            })
                            .when_some(status.warning.clone(), |d, w| {
                                d.child(div().w_full().text_xs().text_color(theme.warning).child(w))
                            })
                            .when(tailscale_help, |d| {
                                d.child(div().w_full().text_xs().text_color(theme.muted_foreground).child(
                                    "Keep Tailscale on on your phone, signed in to the same account. If it can't connect, check that your firewall allows this port on the Tailscale interface.",
                                ))
                            }),
                    )
                    .into_any_element(),
            );
        }

        let token = h_flex()
            .gap(sz(4.))
            .flex_wrap()
            .items_center()
            .child(
                div()
                    .text_xs()
                    .font_family(theme.mono_font_family.clone())
                    .px_2()
                    .py_1()
                    .rounded(sz(6.))
                    .bg(theme.muted)
                    .child(if self.show_token { r.token.clone() } else { "•".repeat(24) }),
            )
            .child(Button::new("show-token").ghost().small().icon(icon(if self.show_token { "eye-off" } else { "eye" })).on_click(cx.listener(
                |this, _, _, cx| {
                    this.show_token = !this.show_token;
                    cx.notify();
                },
            )))
            .child(
                Button::new("regen-token")
                    .ghost()
                    .small()
                    .icon(icon("refresh-cw"))
                    .label("Regenerate")
                    .tooltip("Disconnects every paired device")
                    .on_click(cx.listener(|this, _, _, cx| this.update(cx, |s| s.remote.token = generate_token()))),
            );
        let access = [
            row("Pairing token", "Part of the pairing link. A new one disconnects every paired device", token, cx),
            self.toggle(
                "remote-trust-tailnet",
                "Let my devices on Tailscale in",
                "A computer on your tailnet signed in to the same Tailscale account connects from its Remote page without asking. Off, it asks like any other.",
                r.trust_tailnet,
                |s, v| s.remote.trust_tailnet = v,
                cx,
            ),
            self.toggle(
                "remote-discoverable",
                "Show this computer on the network",
                "Your other computers on this network list it under Nearby. Connecting still needs your OK here.",
                r.discoverable,
                |s, v| s.remote.discoverable = v,
                cx,
            ),
        ];
        let shared = self.render_sharing(s, cx);
        groups()
            .child(rows(main, cx))
            .child(group("Who can connect", "", rows(access, cx), cx))
            .child(group("Shared files", "Public links to files your chats made. People with a link see that file and nothing else.", shared, cx))
            .into_any_element()
    }

    /// How files get a public link, and the ones that have one.
    fn render_sharing(&self, s: &Settings, cx: &mut Context<Self>) -> Div {
        let pal = tokens::p(cx);
        let mut via = segment_track(&pal);
        for v in ShareVia::ALL {
            let there = v == ShareVia::Auto || !mothr_remote::share::usable(v, &self.tunnels).is_empty();
            if there || s.sharing.via == v {
                via = via.child(segment(SharedString::from(format!("share-via-{v:?}")), v.label(), s.sharing.via == v, &pal).on_click(cx.listener(move |this, _, _, cx| this.update(cx, |s| s.sharing.via = v))));
            }
        }
        let mut expiry = segment_track(&pal);
        for e in ShareExpiry::ALL {
            expiry = expiry.child(segment(SharedString::from(format!("share-expiry-{e:?}")), e.label(), s.sharing.expiry == e, &pal).on_click(cx.listener(move |this, _, _, cx| this.update(cx, |s| s.sharing.expiry = e))));
        }
        let through = if mothr_remote::share::usable(ShareVia::Auto, &self.tunnels).is_empty() {
            "Install Tailscale or cloudflared on this computer to make links."
        } else {
            "Runs only while something is shared. Tailscale Funnel keeps the same address; the others get a new one each time they start."
        };
        let mut items = vec![row("Goes through", through, via, cx), row("New links work for", "You can choose another end for each link.", expiry, cx)];
        let shares = self.store.read(cx).shares.clone();
        let store = self.store.clone();
        let send = move |command: AppCommand, window: &mut Window, cx: &mut App| {
            store.update(cx, |s, cx| {
                s.dispatch(command, window, cx);
            })
        };
        if !shares.list.is_empty() {
            let (color, state) = match shares.status.phase {
                SharingPhase::Online => (pal.success, format!("Online through {}", shares.status.via.map_or("a tunnel", ShareVia::label))),
                SharingPhase::Failed => (pal.danger, "Not reachable".to_string()),
                SharingPhase::Off | SharingPhase::Starting => (pal.warning, "Getting a public address…".to_string()),
            };
            let (retry, stop) = (send.clone(), send.clone());
            items.push(row_with(
                h_flex()
                    .gap(sz(9.))
                    .items_start()
                    .child(div().flex_none().mt(sz(6.)).size(sz(8.)).rounded_full().bg(color))
                    .child(label(state, shares.status.error.clone().unwrap_or_default(), cx)),
                h_flex()
                    .gap(sz(6.))
                    .when(shares.status.phase == SharingPhase::Failed, |d| {
                        d.child(Button::new("sharing-retry").small().label("Try again").on_click(move |_, window, cx| retry(AppCommand::RetrySharing, window, cx)))
                    })
                    .child(Button::new("sharing-stop-all").ghost().small().text_color(pal.danger).label("Stop all").on_click(move |_, window, cx| stop(AppCommand::StopAllShares, window, cx))),
            ));
        }
        for share in &shares.list {
            let mut about = vec![share.ends(chrono::Utc::now()), share.opened()];
            if share.password {
                about.push("Password".into());
            }
            let (id, send) = (share.id.clone(), send.clone());
            items.push(row(
                share.title.clone(),
                about.join(" · "),
                h_flex()
                    .gap(sz(4.))
                    .when_some(shares.url(share), |d, url| {
                        d.child(Button::new(SharedString::from(format!("share-copy-{id}"))).ghost().small().icon(icon("copy")).label("Copy link").on_click(move |_, window, cx| mothr_ui::menus::copy_text(url.clone(), window, cx)))
                    })
                    .child(Button::new(SharedString::from(format!("share-stop-{id}"))).ghost().small().label("Stop").tooltip("The link stops working at once").on_click(move |_, window, cx| send(AppCommand::StopShare { share: id.clone() }, window, cx))),
                cx,
            ));
        }
        rows(items, cx)
    }

    pub(super) fn render_screen(&mut self, s: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let screen = s.screen.clone();
        let mut fps = segment_track(&pal);
        for rate in [30u32, 60, 90, 120] {
            fps = fps.child(
                segment(SharedString::from(format!("screen-fps-{rate}")), rate.to_string(), screen.fps == rate, &pal)
                    .on_click(cx.listener(move |this, _, _, cx| this.update(cx, |s| s.screen.fps = rate))),
            );
        }
        let mut quality = segment_track(&pal);
        for (kbps, label) in [(0u32, "Auto"), (5_000, "5 Mbps"), (10_000, "10"), (20_000, "20"), (40_000, "40")] {
            quality = quality.child(
                segment(SharedString::from(format!("screen-bitrate-{kbps}")), label, screen.bitrate_kbps == kbps, &pal)
                    .on_click(cx.listener(move |this, _, _, cx| this.update(cx, |s| s.screen.bitrate_kbps = kbps))),
            );
        }
        let fullscreen = self.toggle(
            "screen-fullscreen",
            "Open streams full screen",
            "Off, a stream opens in a window. Ctrl+Alt+Shift+F switches, Ctrl+Alt+Shift+Q closes it. Esc five times gives the keyboard back to this computer.",
            screen.fullscreen,
            |s, v| s.screen.fullscreen = v,
            cx,
        );
        rows(
            [
                row("Frames a second", "What viewing another screen asks for.", fps, cx),
                row("Picture quality", "The most a stream uses. It goes lower by itself on a slow link; Auto picks from the size.", quality, cx),
                fullscreen,
            ],
            cx,
        )
        .into_any_element()
    }
}

fn url_row(label: &'static str, url: String, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let u2 = url.clone();
    let u3 = url.clone();
    h_flex()
        .gap_2()
        .items_center()
        .child(div().w(sz(56.)).text_xs().text_color(theme.muted_foreground).child(label))
        .child(div().flex_1().text_sm().font_family(theme.mono_font_family.clone()).truncate().child(url))
        .child(Button::new(ElementId::Name(format!("copy-{label}").into())).ghost().small().icon(icon("copy")).tooltip("Copy").on_click(
            move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(u2.clone())),
        ))
        .child(Button::new(ElementId::Name(format!("open-{label}").into())).ghost().small().icon(icon("external-link")).on_click(
            move |_, _, cx| cx.open_url(&u3),
        ))
}

/// Draw a QR code natively from its module matrix.
fn qr_code(data: &str, module: f32) -> impl IntoElement + use<> {
    let m = qr_matrix(data);
    let mut col = v_flex();
    for row in &m {
        let mut r = h_flex();
        for &dark in row {
            r = r.child(div().size(sz(module)).bg(if dark { gpui_kit::black() } else { gpui_kit::white() }));
        }
        col = col.child(r);
    }
    div().p_3().rounded(sz(10.)).bg(gpui_kit::white()).child(col)
}
