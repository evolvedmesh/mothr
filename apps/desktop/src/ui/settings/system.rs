//! Settings → Updates and Background hub, and what another computer is.

use super::*;
use crate::update::UpdateState;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, button::{Button, ButtonVariants as _}};

impl SettingsView {
    /// What a computer other than this one is, and what here belongs to the desktop instead.
    pub(super) fn render_computer(&self, cx: &App) -> AnyElement {
        let pal = tokens::p(cx);
        let store = self.store.read(cx);
        let info = store.hub.info();
        let since = info.started_at.with_timezone(&chrono::Local).format("%b %-d, %H:%M");
        let line = |title: &'static str, value: String| {
            let value = div().min_w_0().text_size(sz(tokens::text::BASE)).text_color(pal.text_muted).child(value);
            row(title, "", value, cx)
        };
        v_flex()
            .gap(sz(8.))
            .child(rows(
                [
                    line("Name", store.computer_name.clone()),
                    line("Mothr there", format!("{} (running since {since})", info.version)),
                    line("Its data folder", info.data_dir.display().to_string()),
                ],
                cx,
            ))
            .child(
                div()
                    .text_size(sz(tokens::text::SM))
                    .text_color(pal.text_muted)
                    .child("Appearance, updates and the background hub belong to this desktop; switch back to This computer to change them."),
            )
            .into_any_element()
    }

    /// The running version, whether a newer one exists, and installing it.
    pub(super) fn render_updates(&mut self, s: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let u = self.updater.read(cx);
        let state = u.state().clone();
        let can_install = u.can_install();
        let release_url = u.release_url().map(str::to_string);
        let download_url = u.download_url().map(str::to_string);
        let checked = u.checked_at().map(relative_time);
        let busy_chats = self.store.read(cx).sessions.iter().filter(|c| c.meta.status.is_live()).count();

        let (line, tone) = match &state {
            UpdateState::Idle => ("Checks for updates shortly after Mothr starts".to_string(), pal.text_muted),
            UpdateState::Checking => ("Checking for updates…".into(), pal.text_muted),
            UpdateState::UpToDate => (
                match checked.as_deref() {
                    Some("now") | None => "Up to date".into(),
                    Some(t) => format!("Up to date · checked {t} ago"),
                },
                pal.text_muted,
            ),
            UpdateState::Available { version, .. } => (format!("Mothr {version} is available"), pal.text),
            UpdateState::Installing { version } => (format!("Installing Mothr {version}…"), pal.text_muted),
            UpdateState::Ready { version } => (format!("Mothr {version} is installed"), pal.text),
            UpdateState::Failed(e) => (format!("Couldn't update: {e}"), pal.warning),
        };

        let updater = self.updater.clone();
        let mut actions = h_flex().gap(sz(8.)).flex_wrap().items_center();
        match &state {
            UpdateState::Ready { .. } => {
                let u2 = updater.clone();
                actions = actions.child(
                    Button::new("restart-update").small().primary().icon(icon("refresh-cw")).label("Restart to update").on_click(move |_, _, cx| {
                        Updater::restart(&u2, cx);
                    }),
                );
            }
            UpdateState::Available { version, .. } if can_install => {
                let u2 = updater.clone();
                actions = actions.child(
                    Button::new("install-update").small().primary().icon(icon("download")).label(format!("Install {version}")).on_click(move |_, _, cx| {
                        u2.update(cx, |u, cx| u.install(cx));
                    }),
                );
            }
            // The portable Windows zip, or a Mac app that can't replace itself: the new version's
            // installer or disk image is a download.
            UpdateState::Available { version, .. } if cfg!(any(windows, target_os = "macos")) => {
                if let Some(url) = download_url {
                    actions = actions.child(
                        Button::new("download-update").small().primary().icon(icon("download")).label(format!("Download {version}")).on_click(move |_, _, cx| cx.open_url(&url)),
                    );
                }
            }
            _ => {}
        }
        if !matches!(state, UpdateState::Checking | UpdateState::Installing { .. }) {
            let u2 = updater.clone();
            actions = actions.child(Button::new("check-update").small().outline().icon(icon("refresh-cw")).label("Check now").on_click(move |_, _, cx| {
                u2.update(cx, |u, cx| u.check(true, cx));
            }));
        }
        if let Some(url) = release_url.filter(|_| matches!(state, UpdateState::Available { .. } | UpdateState::Ready { .. } | UpdateState::UpToDate)) {
            actions = actions.child(Button::new("release-notes").small().ghost().icon(icon("external-link")).label("What’s new").on_click(move |_, _, cx| cx.open_url(&url)));
        }

        let small = |color: Hsla| div().text_size(sz(tokens::text::SM)).text_color(color);
        let version = label(format!("Mothr {}", crate::update::VERSION), "", cx).child(small(tone).child(line)).when(matches!(state, UpdateState::Ready { .. }) && busy_chats > 0, |d| {
            d.child(small(pal.text_faint).child(format!(
                "Restarting stops {busy_chats} working {}; you can resume {} afterwards.",
                if busy_chats == 1 { "chat" } else { "chats" },
                if busy_chats == 1 { "it" } else { "them" },
            )))
        });
        let how = if can_install {
            let auto = Switch::new("auto-update").checked(s.auto_update).on_change(cx.listener(|this, v: &bool, _, cx| {
                let v = *v;
                this.update(cx, |s| s.auto_update = v);
                if v {
                    this.updater.update(cx, |u, cx| u.install(cx));
                }
            }));
            row("Install updates automatically", "In the background; they start next time", auto, cx)
        } else if cfg!(windows) {
            // The portable zip.
            small(pal.text_muted)
                .child("This copy wasn’t installed with the Mothr installer, so it doesn’t update itself. Install Mothr with the setup from the release page to get updates; your chats and settings stay.")
                .into_any_element()
        } else {
            v_flex()
                .gap(sz(4.))
                .child(small(pal.text_muted).child(if cfg!(target_os = "macos") {
                    // Read-only or translocated: started from Downloads or the disk image.
                    "Mothr can’t replace itself where it is, so it doesn’t update itself. Move it to Applications, or install it with:"
                } else {
                    "This copy wasn’t installed with the Mothr installer, so it doesn’t update itself. To get updates, install Mothr with:"
                }))
                .child(
                    h_flex()
                        .gap(sz(8.))
                        .items_center()
                        .child(div().flex_1().min_w_0().text_size(sz(tokens::text::SM)).font_family(cx.theme().mono_font_family.clone()).truncate().child(crate::update::INSTALL_COMMAND))
                        .child(Button::new("copy-install").ghost().small().icon(icon("copy")).tooltip("Copy").on_click(|_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(crate::update::INSTALL_COMMAND.to_string()))
                        })),
                )
                .into_any_element()
        };
        rows([row_with(version, actions), how], cx).into_any_element()
    }

    /// The background hub the chats run in: since when, how busy, and the ways to stop it.
    pub(super) fn render_hub(&mut self, s: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let hub = self.store.read(cx).hub.clone();
        let info = hub.info();
        let busy = self.store.read(cx).sessions.iter().filter(|c| c.meta.parent.is_none() && c.meta.status.is_busy()).count();
        let since = info.started_at.with_timezone(&chrono::Local).format("%b %-d, %H:%M");
        let work = match busy {
            0 => "no chats working".to_string(),
            1 => "1 chat working".to_string(),
            n => format!("{n} chats working"),
        };
        let outdated = hub.hub_is_outdated();
        let (stop_hub, restart_hub) = (hub.clone(), hub.clone());
        let keep = self.toggle(
            "keep-running",
            "Keep chats running after Mothr closes",
            "Quitting leaves them working, and a paired phone keeps connecting. The hub exits a few minutes after the last chat is done.",
            s.keep_chats_running,
            |s, v| s.keep_chats_running = v,
            cx,
        );
        let state = label(format!("Running since {since}"), format!("{work} · Mothr {}", info.version), cx)
            .when(outdated, |d| d.child(div().text_size(sz(tokens::text::SM)).text_color(pal.warning).child("An older version than this app: restart it to update.")));
        let stop = Button::new("stop-chats").small().outline().icon(icon("square")).label("Stop background chats").disabled(busy == 0).on_click(cx.listener(move |_, _, _, cx| {
            let hub = stop_hub.clone();
            let task = cx.background_spawn(async move { hub.stop_chats() });
            cx.spawn(async move |this, cx| {
                if let Err(e) = task.await {
                    let _ = this.update(cx, |this, cx| this.store.update(cx, |_, cx| cx.emit(crate::store::StoreEvent::Toast(NoticeLevel::Error, format!("Couldn't stop the chats: {e:#}")))));
                }
            })
            .detach();
        }));
        let restart = Button::new("restart-hub").small().outline().icon(icon("refresh-cw")).label("Restart hub").on_click(move |_, _, cx| {
            let hub = restart_hub.clone();
            cx.background_spawn(async move { hub.restart_hub() }).detach();
        });
        v_flex()
            .gap(sz(8.))
            .child(rows([keep, row_with(state, h_flex().gap(sz(8.)).flex_wrap().child(stop).child(restart))], cx))
            .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_faint).child(format!("Its log is {}", tildify(&mothr_core::HubState::log_path()))))
            .into_any_element()
    }
}
