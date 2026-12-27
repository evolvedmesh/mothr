//! Working with other computers in the window: the switcher in the sidebar's footer, the Add
//! computer form and the question before forgetting one.

use super::kit::*;
use super::options::section;
use super::tokens::{self, sz};
use crate::computers::{Computer, Computers, Status, split_ssh_port, ssh_config_hosts};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::{DialogContent, DialogFooter},
    h_flex,
    input::{Input, InputEvent, InputState},
    popover::Popover,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_client::local::REJECTED;
use mothr_core::{SshTarget, Via};

mod commands;
pub use commands::commands;

/// The switcher: a button naming the computer on screen, over a list of all of them.
///
/// `compact`: only the icon, for the rail and for a desktop that has no other computer yet.
pub fn switcher<V: 'static>(computers: Entity<Computers>, open: bool, compact: bool, on_open: impl Fn(bool, &mut Window, &mut App) + 'static, anchor: Anchor, cx: &mut Context<V>) -> AnyElement {
    let pal = tokens::p(cx);
    let (name, elsewhere, local, trouble) = {
        let c = computers.read(cx);
        let active = c.active();
        (active.name.clone(), c.needs_elsewhere(), active.is_local(), trouble(&c.list, &pal))
    };
    let on_open = std::rc::Rc::new(on_open);
    let trigger = Button::new("computer-switch")
        .ghost()
        .small()
        .icon(icon(if local { "monitor" } else { "server" }))
        .when(!compact, |b| b.label(name).w_full().dropdown_caret(true))
        .selected(open)
        .tooltip(match &trouble {
            Some((_, why)) => format!("Computers · {why}"),
            None => "Computers".to_string(),
        });
    // Chats waiting on you somewhere else show on the button itself.
    let badge = (elsewhere > 0).then(|| {
        div()
            .absolute()
            .top(sz(2.))
            .right(sz(2.))
            .size(sz(8.))
            .rounded_full()
            .bg(pal.warning)
            .border_1()
            .border_color(cx.theme().sidebar)
    });
    let close = on_open.clone();
    let panel_computers = computers.clone();
    div()
        .relative()
        .when(!compact, |d| d.flex_1().min_w_0())
        .child(
            Popover::new("computer-menu")
                .anchor(anchor)
                .open(open)
                .on_open_change({
                    let on_open = on_open.clone();
                    move |v, window, cx| on_open(*v, window, cx)
                })
                .trigger(trigger)
                .content(move |_, window, cx| panel(&panel_computers, close.clone(), window, cx)),
        )
        .children(badge)
        // A computer that can't be reached shows on the button too, not only in the list.
        .when_some(trouble, |d, (color, _)| d.child(div().absolute().top(sz(4.)).left(sz(21.)).size(sz(8.)).rounded_full().bg(color).border_1().border_color(cx.theme().sidebar)))
        .into_any_element()
}

/// The worst thing wrong with any other computer, as a color and a short sentence; `None` while
/// they are all fine (a computer still connecting is not trouble yet).
fn trouble(list: &[Computer], pal: &tokens::Palette) -> Option<(Hsla, String)> {
    let mut found: Vec<(Hsla, String)> = vec![];
    for c in list.iter().filter(|c| !c.is_local()) {
        let line = match &c.status {
            Status::Online | Status::Connecting => continue,
            Status::Reconnecting(_) => (pal.warning, format!("{} is reconnecting", c.name)),
            Status::Failed(e) if e == REJECTED => (pal.danger, format!("{} needs pairing again", c.name)),
            Status::Failed(_) => (pal.danger, format!("{} can't be reached", c.name)),
            Status::NeedsRestart(_) => (pal.danger, format!("{} needs a restart", c.name)),
        };
        found.push(line);
    }
    let color = found.iter().map(|(c, _)| *c).find(|c| *c == pal.danger).or_else(|| found.first().map(|(c, _)| *c))?;
    Some((color, found.into_iter().map(|(_, why)| why).collect::<Vec<_>>().join(", ")))
}

fn status_color(c: &Computer, pal: &tokens::Palette) -> Hsla {
    match c.status {
        Status::Online => pal.success,
        Status::Connecting => pal.brand,
        Status::Reconnecting(_) => pal.warning,
        Status::Failed(_) | Status::NeedsRestart(_) => pal.danger,
    }
}

fn status_text(c: &Computer) -> String {
    match &c.status {
        Status::Online => c.address(),
        Status::Connecting => "Connecting…".into(),
        Status::Reconnecting(e) => format!("Reconnecting… {e}"),
        Status::Failed(e) => e.clone(),
        Status::NeedsRestart(_) => c.status.error().unwrap_or_default(),
    }
}

type Close = std::rc::Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// One row of the list, read from the model.
struct Row {
    id: String,
    name: String,
    local: bool,
    active: bool,
    needs: usize,
    working: usize,
    color: Hsla,
    text: String,
    error: String,
}

fn panel(computers: &Entity<Computers>, close: Close, window: &mut Window, cx: &mut App) -> AnyElement {
    let pal = tokens::p(cx);
    let list: Vec<Row> = {
        let c = computers.read(cx);
        c.list
            .iter()
            .map(|x| Row {
                id: x.id.clone(),
                name: x.name.clone(),
                local: x.is_local(),
                active: x.id == c.active,
                needs: x.needs(),
                working: x.working(),
                color: status_color(x, &pal),
                text: status_text(x),
                error: x.status.error().unwrap_or_default(),
            })
            .collect()
    };
    let mut col = v_flex().w(sz(300.)).gap(sz(2.)).p(sz(4.));
    col = col.child(section("Computers", &pal));
    for Row { id, name, local, active, needs, working, color, text, error } in list {
        let (computers, select_close, forget_close) = (computers.clone(), close.clone(), close.clone());
        let (pick_id, forget_id) = (id.clone(), id.clone());
        let forget_computers = computers.clone();
        col = col.child(
            h_flex()
                .id(SharedString::from(format!("computer-{id}")))
                .gap(sz(8.))
                .px(sz(8.))
                .py(sz(6.))
                .items_start()
                .rounded(sz(tokens::radius::MD))
                .cursor_pointer()
                .when(active, |d| d.bg(pal.surface_hover))
                .hover(|d| d.bg(pal.surface_hover))
                .on_click(move |_, window, cx| {
                    computers.update(cx, |c, cx| c.select(&pick_id, cx));
                    select_close(false, window, cx);
                })
                .child(div().mt(sz(6.)).size(sz(8.)).flex_none().rounded_full().bg(color))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            h_flex()
                                .gap(sz(6.))
                                .items_center()
                                .child(div().min_w_0().truncate().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::MEDIUM).child(name.clone()))
                                .when(needs > 0, |d| {
                                    d.child(
                                        div()
                                            .flex_none()
                                            .px(sz(6.))
                                            .rounded_full()
                                            .bg(pal.warning.opacity(0.14))
                                            .text_size(sz(tokens::text::XS))
                                            .text_color(pal.warning)
                                            .child(format!("{needs} needs you")),
                                    )
                                })
                                .when(needs == 0 && working > 0, |d| d.child(div().flex_none().text_size(sz(tokens::text::XS)).text_color(pal.brand).child(format!("{working} working")))),
                        )
                        .child(div().text_size(sz(tokens::text::XS)).text_color(if error.is_empty() { pal.text_faint } else { pal.danger }).line_clamp(2).child(text)),
                )
                .when(!local, |d| {
                    let name = name.clone();
                    d.child(
                        div()
                            .id(SharedString::from(format!("computer-forget-{id}")))
                            .flex_none()
                            .size(sz(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(sz(tokens::radius::SM))
                            .hover(|d| d.bg(pal.surface))
                            .tooltip(|window, cx| Tooltip::new("Remove this computer").build(window, cx))
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                forget_close(false, window, cx);
                                confirm_remove(forget_computers.clone(), forget_id.clone(), name.clone(), window, cx);
                            })
                            .child(icon("x").size(sz(13.)).text_color(pal.text_faint)),
                    )
                }),
        );
    }
    let (add_computers, add_close) = (computers.clone(), close);
    let _ = window;
    col.child(div().h(px(1.)).my(sz(4.)).bg(pal.border)).child(
        h_flex()
            .id("computer-add")
            .gap(sz(8.))
            .px(sz(8.))
            .h(sz(30.))
            .items_center()
            .rounded(sz(tokens::radius::MD))
            .cursor_pointer()
            .hover(|d| d.bg(pal.surface_hover))
            .on_click(move |_, window, cx| {
                add_close(false, window, cx);
                open_add(add_computers.clone(), window, cx);
            })
            .child(icon("plus").size(sz(14.)).text_color(pal.text_muted))
            .child(div().text_size(sz(tokens::text::BASE)).child("Add computer…")),
    )
    .into_any_element()
}

fn confirm_remove(computers: Entity<Computers>, id: String, name: String, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, _| {
        let (computers, id, name) = (computers.clone(), id.clone(), name.clone());
        let body = {
            let name = name.clone();
            move |content: DialogContent, _: &mut Window, cx: &mut App| {
                let pal = tokens::p(cx);
                content.child(div().text_size(sz(tokens::text::BASE)).text_color(pal.text_muted).child(format!("Mothr stops using {name}. Its chats keep running there, and you can add it again any time.")))
            }
        };
        dialog.title(format!("Remove {name}?")).w(sz(460.)).content(body).footer(
            DialogFooter::new()
                .gap(sz(8.))
                .child(Button::new("computer-remove-cancel").ghost().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                .child(Button::new("computer-remove-yes").danger().label("Remove").on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    computers.update(cx, |c, cx| c.remove(&id, cx));
                })),
        )
    });
}

// ----------------------------------------------------------------------------- Add computer

#[derive(Clone, Copy, PartialEq)]
enum Way {
    Ssh,
    Link,
}

/// Open the Add computer form.
pub fn open_add(computers: Entity<Computers>, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| AddComputer::new(computers, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        let form = form.clone();
        dialog.title("Add a computer").w(sz(560.)).content(move |content: DialogContent, _: &mut Window, _: &mut App| content.child(form.clone()))
    });
}

struct AddComputer {
    computers: Entity<Computers>,
    way: Way,
    host: Entity<InputState>,
    link: Entity<InputState>,
    name: Entity<InputState>,
    /// The hosts of `~/.ssh/config`, to pick from.
    known: Vec<String>,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

impl AddComputer {
    fn new(computers: Entity<Computers>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let host = cx.new(|cx| InputState::new(window, cx).placeholder("user@host, or a name from ~/.ssh/config"));
        let link = cx.new(|cx| InputState::new(window, cx).placeholder("https://…/?token=…"));
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name (optional)"));
        host.update(cx, |h, cx| h.focus(window, cx));
        let subs = [&host, &link, &name]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, ev: &InputEvent, window, cx| match ev {
                    InputEvent::PressEnter { .. } => this.add(window, cx),
                    InputEvent::Change => {
                        this.error = None;
                        cx.notify();
                    }
                    _ => {}
                })
            })
            .collect();
        Self { computers, way: Way::Ssh, host, link, name, known: ssh_config_hosts(), error: None, _subs: subs }
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        let result = match self.way {
            Way::Ssh => self.ssh_target(cx).map(|t| (if name.is_empty() { t.short_name() } else { name }, Via::Ssh(t), None)),
            Way::Link => self.pairing(cx).map(|(base, token, host)| (if name.is_empty() { host } else { name }, Via::Link { url: base }, Some(token))),
        };
        match result {
            Ok((name, via, token)) => {
                let taken = self.computers.read(cx).list.iter().any(|c| c.via.as_ref().is_some_and(|v| v == &via));
                if taken {
                    self.error = Some("That computer is already added.".into());
                    cx.notify();
                    return;
                }
                self.computers.update(cx, |c, cx| {
                    c.add(name, via, token, cx);
                });
                window.close_dialog(cx);
            }
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }

    fn ssh_target(&self, cx: &App) -> Result<SshTarget, String> {
        let text = self.host.read(cx).value().trim().to_string();
        if text.is_empty() {
            return Err("Enter the computer to log in to, like me@devbox.".into());
        }
        if text.starts_with('-') || text.contains(char::is_whitespace) {
            return Err("That doesn't look like a host. Use user@host or a name from ~/.ssh/config.".into());
        }
        let (host, port) = split_ssh_port(&text);
        Ok(SshTarget { host, port, identity: None })
    }

    /// The link's address and token, and a name for the computer from its address.
    fn pairing(&self, cx: &App) -> Result<(String, String, String), String> {
        let text = self.link.read(cx).value().to_string();
        let p = mothr_client::Pairing::parse(&text)?;
        let authority = p.base.split_once("://").map_or(p.base.as_str(), |(_, a)| a);
        let host = authority.rsplit_once(':').filter(|(_, port)| port.chars().all(|c| c.is_ascii_digit())).map_or(authority, |(h, _)| h).to_string();
        Ok((p.base.clone(), p.token.clone(), host))
    }
}

impl Render for AddComputer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let way = self.way;
        let tab = |id: &'static str, label: &'static str, this_way: Way, cx: &mut Context<Self>| {
            Button::new(id).small().label(label).map(|b| if way == this_way { b.primary() } else { b.outline() }).on_click(cx.listener(move |this, _, window, cx| {
                this.way = this_way;
                this.error = None;
                match this_way {
                    Way::Ssh => this.host.update(cx, |h, cx| h.focus(window, cx)),
                    Way::Link => this.link.update(cx, |h, cx| h.focus(window, cx)),
                }
                cx.notify();
            }))
        };
        let help = match way {
            Way::Ssh => "Mothr logs in with your SSH keys (no password prompts), puts its hub on that computer if it isn't there, and starts it. The hub keeps your chats running there, so they carry on when this window closes. Linux and macOS computers.",
            Way::Link => "On the other computer run mothr-hubd pair (or open Settings → Remote in its Mothr app) and paste the link it shows. Use it for a computer on Tailscale, your network or a Dev Tunnel.",
        };
        let hosts = (way == Way::Ssh && !self.known.is_empty()).then(|| {
            let mut row = h_flex().flex_wrap().gap(sz(6.));
            for h in self.known.iter().take(8) {
                let pick = h.clone();
                row = row.child(
                    div()
                        .id(SharedString::from(format!("ssh-host-{h}")))
                        .px(sz(8.))
                        .h(sz(24.))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .bg(pal.surface_hover)
                        .text_size(sz(tokens::text::SM))
                        .text_color(pal.text_muted)
                        .cursor_pointer()
                        .hover(|d| d.text_color(pal.text))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.host.update(cx, |h, cx| h.set_value(pick.clone(), window, cx));
                            cx.notify();
                        }))
                        .child(h.clone()),
                );
            }
            row
        });
        let adding = cx.entity();
        v_flex()
            .w_full()
            .gap(sz(12.))
            .child(h_flex().gap(sz(8.)).child(tab("add-computer-ssh", "Over SSH", Way::Ssh, cx)).child(tab("add-computer-link", "Pairing link", Way::Link, cx)))
            .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(help))
            .child(match way {
                Way::Ssh => Input::new(&self.host).into_any_element(),
                Way::Link => Input::new(&self.link).into_any_element(),
            })
            .children(hosts)
            .child(Input::new(&self.name))
            .when_some(self.error.clone(), |d, e| d.child(div().text_size(sz(tokens::text::SM)).text_color(pal.danger).child(e)))
            .child(
                DialogFooter::new()
                    .gap(sz(8.))
                    .child(Button::new("add-computer-cancel").ghost().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("add-computer-go").primary().label("Add and connect").on_click(move |_, window, cx| adding.update(cx, |this, cx| this.add(window, cx)))),
            )
    }
}
