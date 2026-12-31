//! A public link to a file a chat made: the dialog that makes, shows, changes and ends it.

use super::host::HostRef;
use super::kit::*;
use super::menus::{self, copy_text};
use super::pr::{hear, hint, open_form};
use super::tokens::{self, sz};
use gpui_kit::component::{
    Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    menu::PopupMenu,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_core::*;

/// Sharing in a file's menu: the link to copy when it has one, and the dialog.
pub fn items(menu: PopupMenu, host: &HostRef, file: &ChatFile, cx: &App) -> PopupMenu {
    let shares = host.shares(cx);
    let share = shares.of(file.session, &file.entry);
    if share.is_none() && !can_share(file) {
        return menu;
    }
    let url = share.and_then(|s| shares.url(s));
    let label = if share.is_some() { "Public link…" } else { "Share with a link…" };
    let (host, file) = (host.clone(), file.clone());
    menu.when_some(url, |menu, url| menu.item(menus::item("Copy public link").icon(icon("link")).on_click(move |_, window, cx| copy_text(url.clone(), window, cx))))
        .item(menus::item(label).icon(icon("globe")).on_click(move |_, window, cx| open(host.clone(), file.clone(), window, cx)))
}

/// The dialog for `file`'s link.
pub fn open(host: HostRef, file: ChatFile, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| {
        let password = cx.new(|cx| InputState::new(window, cx).placeholder("Password").masked(true));
        let subs = vec![hear(&host, window, cx, |_: &mut ShareView, _, _, cx| cx.notify()), cx.observe(&password, |_, _, cx| cx.notify())];
        let chat = host.session(file.session, cx).and_then(|s| s.meta.parent).unwrap_or(file.session);
        // It may have changed since the list was read.
        host.load_files(chat, cx);
        ShareView { expiry: host.shares(cx).expiry, host, chat, file, protect: false, password, downloads: true, _subs: subs }
    });
    open_form("Share with a link", 500., form, window, cx);
}

struct ShareView {
    host: HostRef,
    /// The chat whose list the file is in: a subagent's is its parent's.
    chat: SessionId,
    file: ChatFile,
    expiry: ShareExpiry,
    /// The password field is shown.
    protect: bool,
    password: Entity<InputState>,
    downloads: bool,
    _subs: Vec<Subscription>,
}

/// A setting of the link: what it is, more about it, and its control.
fn row(label: &'static str, about: Option<SharedString>, control: impl IntoElement, pal: &tokens::Palette) -> Div {
    h_flex()
        .w_full()
        .min_h(sz(if tokens::touch() { 44. } else { 32. }))
        .gap(sz(12.))
        .items_center()
        .flex_wrap()
        .child(
            v_flex()
                .flex_1()
                .min_w(sz(130.))
                .child(div().text_size(sz(tokens::text::BASE)).child(label))
                .children(about.map(|a| div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child(a))),
        )
        .child(control)
}

impl ShareView {
    /// The password typed, once it is long enough.
    fn typed(&self, cx: &App) -> Option<String> {
        let typed = self.password.read(cx).unmask_value().to_string();
        (typed.chars().count() >= MIN_SHARE_PASSWORD).then_some(typed)
    }

    fn show_password(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.protect = on;
        self.password.update(cx, |p, cx| {
            p.set_value("", window, cx);
            if on {
                p.focus(window, cx);
            }
        });
        cx.notify();
    }

    fn share(&self, expiry: Option<ShareExpiry>, password: Option<String>, downloads: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.host.dispatch(AppCommand::ShareFile { id: self.file.session, entry: self.file.entry.clone(), expiry, password, downloads }, window, cx);
    }

    fn change(&self, share: &str, expiry: Option<ShareExpiry>, password: Option<String>, downloads: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        self.host.dispatch(AppCommand::ChangeShare { share: share.to_string(), expiry, password, downloads }, window, cx);
    }

    fn expiries(&self, on: Option<ShareExpiry>, pal: &tokens::Palette, pick: impl Fn(&mut Self, ShareExpiry, &mut Window, &mut Context<Self>) + Clone + 'static, cx: &mut Context<Self>) -> Div {
        segment_track(pal).children(ShareExpiry::ALL.map(|e| {
            let pick = pick.clone();
            segment(e.label(), e.label(), on == Some(e), pal).on_click(cx.listener(move |this, _, window, cx| pick(this, e, window, cx)))
        }))
    }

    fn password_field(&self, pal: &tokens::Palette, save: Option<Button>) -> Div {
        v_flex()
            .w_full()
            .gap(sz(5.))
            .child(h_flex().gap(sz(8.)).items_center().child(div().flex_1().min_w_0().child(Input::new(&self.password).tappable().mask_toggle())).children(save))
            .child(hint(format!("At least {MIN_SHARE_PASSWORD} characters. Send it apart from the link."), pal.text_faint))
    }

    /// What the link would be, before there is one.
    fn render_new(&self, preparing: bool, cx: &mut Context<Self>) -> Div {
        let pal = tokens::p(cx);
        let protect = self.protect;
        let blocked = preparing || (protect && self.typed(cx).is_none());
        v_flex()
            .w_full()
            .gap(sz(10.))
            .child(hint("Anyone with the link can open this file, and nothing else on the computer.", pal.text_muted))
            .child(row(
                "Works for",
                None,
                self.expiries(
                    Some(self.expiry),
                    &pal,
                    |this, e, _, cx| {
                        this.expiry = e;
                        cx.notify();
                    },
                    cx,
                ),
                &pal,
            ))
            .child(row("Ask for a password", None, Switch::new("share-protect").checked(protect).on_change(cx.listener(|this, v: &bool, window, cx| this.show_password(*v, window, cx))), &pal))
            .when(protect, |d| d.child(self.password_field(&pal, None)))
            .child(row(
                "Allow downloads",
                None,
                Switch::new("share-downloads").checked(self.downloads).on_change(cx.listener(|this, v: &bool, _, cx| {
                    this.downloads = *v;
                    cx.notify();
                })),
                &pal,
            ))
            .child(hint("People see the file as it is now. When it changes, you decide whether to update the link.", pal.text_faint))
            .child(
                h_flex()
                    .pt(sz(4.))
                    .gap(sz(8.))
                    .justify_end()
                    .child(Button::new("share-cancel").ghost().tappable().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("share-go").primary().tappable().icon(icon("link")).label("Create link").loading(preparing).disabled(blocked).on_click(cx.listener(|this, _, window, cx| {
                        let password = if this.protect { this.typed(cx) } else { None };
                        this.share(Some(this.expiry), password, this.downloads, window, cx);
                        this.show_password(false, window, cx);
                    }))),
            )
    }

    /// The link itself, or why there is none yet.
    fn render_link(&self, url: Option<String>, status: &SharingStatus, cx: &mut Context<Self>) -> Div {
        let pal = tokens::p(cx);
        let framed = |border: Hsla| h_flex().w_full().min_h(sz(40.)).pl(sz(12.)).pr(sz(6.)).py(sz(5.)).gap(sz(8.)).items_center().rounded(sz(tokens::radius::MD)).border_1().border_color(border).bg(pal.surface);
        if let Some(url) = url {
            let (copy, open) = (url.clone(), url.clone());
            return framed(pal.border)
                .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::BASE)).child(url.trim_start_matches("https://").to_string()))
                .child(Button::new("share-open").ghost().small().tappable().icon(icon("external-link")).tooltip("Open the link").on_click(move |_, _, cx| cx.open_url(&open)))
                .child(Button::new("share-copy").primary().small().tappable().icon(icon("copy")).label("Copy link").on_click(move |_, window, cx| copy_text(copy.clone(), window, cx)));
        }
        if status.phase == SharingPhase::Failed {
            let why = status.error.clone().unwrap_or_else(|| "The link can't be reached from the internet.".into());
            return framed(pal.warning.opacity(0.4))
                .py(sz(9.))
                .items_start()
                .child(div().flex_none().pt(sz(2.)).child(icon("triangle-alert").size(sz(14.)).text_color(pal.warning)))
                .child(
                    v_flex().flex_1().min_w_0().gap(sz(7.)).child(div().text_size(sz(tokens::text::SM)).child(why)).child(
                        h_flex()
                            .gap(sz(6.))
                            .child(Button::new("share-retry").small().tappable().label("Try again").on_click(cx.listener(|this, _, window, cx| this.host.dispatch(AppCommand::RetrySharing, window, cx))))
                            .children(status.help_url.clone().map(|url| Button::new("share-help").ghost().small().tappable().icon(icon("external-link")).label("Set it up").on_click(move |_, _, cx| cx.open_url(&url)))),
                    ),
                );
        }
        framed(pal.border).child(working_dots("share-starting", pal.brand)).child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child("Getting a public address…"))
    }

    fn render_shared(&self, share: Share, url: Option<String>, status: &SharingStatus, preparing: bool, cx: &mut Context<Self>) -> Div {
        let pal = tokens::p(cx);
        let now = self.host.files(self.chat, cx).and_then(|all| all.iter().find(|f| f.session == self.file.session && f.entry == self.file.entry)).unwrap_or(&self.file);
        let behind = share.is_behind(now) && !now.missing;
        let protect = self.protect;
        let id = share.id.clone();
        let with = |f: fn(&mut Self, &str, &bool, &mut Window, &mut Context<Self>)| {
            let id = id.clone();
            cx.listener(move |this: &mut Self, v: &bool, window: &mut Window, cx: &mut Context<Self>| f(this, &id, v, window, cx))
        };
        let protect_switch = Switch::new("share-protect").checked(share.password || protect).on_change(with(|this, id, on, window, cx| {
            this.show_password(*on, window, cx);
            if !on {
                this.change(id, None, Some(String::new()), None, window, cx);
            }
        }));
        let downloads_switch = Switch::new("share-downloads").checked(share.downloads).on_change(with(|this, id, on, window, cx| this.change(id, None, None, Some(*on), window, cx)));
        let save = {
            let id = id.clone();
            Button::new("share-password").tappable().label("Set").disabled(self.typed(cx).is_none()).on_click(cx.listener(move |this, _, window, cx| {
                let password = this.typed(cx);
                this.change(&id, None, password, None, window, cx);
                this.show_password(false, window, cx);
            }))
        };
        let extend = {
            let id = id.clone();
            self.expiries(share.expires_at.is_none().then_some(ShareExpiry::Never), &pal, move |this, e, window, cx| this.change(&id, Some(e), None, None, window, cx), cx)
        };
        let stays = if status.via.is_some_and(ShareVia::is_temporary) {
            "It works while the chat's computer is on and running Mothr. After a restart the address is a new one: copy the link again."
        } else {
            "It works while the chat's computer is on and running Mothr."
        };
        v_flex()
            .w_full()
            .gap(sz(10.))
            .child(self.render_link(url, status, cx))
            .child(hint(format!("{}. {stays}", share.opened()), pal.text_faint))
            .when(behind || preparing, |d| {
                let (password, downloads) = (None, share.downloads);
                d.child(
                    h_flex()
                        .w_full()
                        .px(sz(12.))
                        .py(sz(7.))
                        .gap(sz(8.))
                        .items_center()
                        .rounded(sz(tokens::radius::MD))
                        .bg(pal.warning.opacity(0.08))
                        .child(div().flex_1().min_w_0().text_size(sz(tokens::text::SM)).child("The file changed since it was shared."))
                        .child(Button::new("share-update").small().tappable().label("Update the link").loading(preparing).on_click(cx.listener(move |this, _, window, cx| this.share(None, password.clone(), downloads, window, cx)))),
                )
            })
            .child(row("End date", Some(share.ends(chrono::Utc::now()).into()), extend, &pal))
            .child(row(
                "Ask for a password",
                None,
                h_flex()
                    .gap(sz(10.))
                    .items_center()
                    .when(share.password && !protect, |d| d.child(Button::new("share-new-password").ghost().small().tappable().label("Change").on_click(cx.listener(|this, _, window, cx| this.show_password(true, window, cx)))))
                    .child(protect_switch),
                &pal,
            ))
            .when(protect, |d| d.child(self.password_field(&pal, Some(save))))
            .child(row("Allow downloads", None, downloads_switch, &pal))
            .child(
                h_flex()
                    .pt(sz(4.))
                    .gap(sz(8.))
                    .child(Button::new("share-stop").ghost().tappable().text_color(pal.danger).label("Stop sharing").on_click(cx.listener(move |this, _, window, cx| {
                        this.show_password(false, window, cx);
                        this.host.dispatch(AppCommand::StopShare { share: id.clone() }, window, cx);
                    })))
                    .child(div().flex_1())
                    .child(Button::new("share-done").tappable().label("Done").on_click(|_, window, cx| window.close_dialog(cx))),
            )
    }
}

impl Render for ShareView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let shares = self.host.shares(cx);
        let share = shares.of(self.file.session, &self.file.entry).cloned();
        let preparing = shares.is_preparing(self.file.session, &self.file.entry);
        let (url, status) = (share.as_ref().and_then(|s| shares.url(s)), shares.status.clone());
        let body = match share {
            Some(share) => self.render_shared(share, url, &status, preparing, cx),
            None => self.render_new(preparing, cx),
        };
        v_flex()
            .w_full()
            .gap(sz(12.))
            .child(
                h_flex()
                    .gap(sz(9.))
                    .items_center()
                    .child(icon(super::artifact::kind_icon(self.file.kind)).flex_none().size(sz(15.)).text_color(pal.text_muted))
                    .child(div().min_w_0().truncate().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::MEDIUM).child(self.file.title.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child(self.file.name())),
            )
            .child(body)
    }
}
