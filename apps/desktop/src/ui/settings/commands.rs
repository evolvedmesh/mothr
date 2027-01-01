//! Every setting and section, for the command palette. `@` in the palette lists only these, so
//! all of them are in the "Settings" category (what Mothr does with its hub, agents and repos is
//! under those names).

use super::*;
use crate::remote::generate_token;
use crate::ui::options::mode_icon;
use crate::ui::palette::{Commands, Run, anything};
use crate::ui::theme;
use crate::ui::workspace::Workspace;
use std::rc::Rc;

/// Interface sizes: what "Zoom In" and "Zoom Out" step through.
pub(super) const SIZES: [(f32, &str); 4] = [(1.0, "Compact"), (1.15, "Default"), (1.3, "Large"), (1.45, "Larger")];

/// Change the settings of the computer `store` is of.
fn change(store: &Entity<Store>, cx: &mut App, f: impl FnOnce(&mut Settings)) {
    save(&store.read(cx).hub.clone(), store, cx, f);
}

/// Change what belongs to the desktop, whichever computer is on screen.
fn change_desktop(store: &Entity<Store>, cx: &mut App, f: impl FnOnce(&mut Settings)) {
    save(&store.read(cx).desktop.clone(), store, cx, f);
}

fn save(hub: &mothr_client::local::HubClient, store: &Entity<Store>, cx: &mut App, f: impl FnOnce(&mut Settings)) {
    let mut s = hub.settings();
    f(&mut s);
    hub.update_settings(s);
    // The views show settings as they draw.
    store.update(cx, |_, cx| cx.notify());
}

fn set_size(store: &Entity<Store>, scale: f32, window: &mut Window, cx: &mut App) {
    change_desktop(store, cx, |s| s.ui_scale = scale);
    tokens::set_scale(scale);
    theme::tune(cx);
    window.refresh();
}

/// The size `step` away from `now`, if there is one.
fn next_size(now: f32, step: isize) -> Option<f32> {
    let sizes = SIZES.iter().map(|(s, _)| *s);
    if step > 0 { sizes.into_iter().find(|s| *s > now + 0.01) } else { sizes.rev().find(|s| *s < now - 0.01) }
}

/// Draw with `a` without saving it.
fn try_look(a: &Appearance, cx: &mut App) {
    tokens::set_appearance(a.clone());
    theme::tune(cx);
    cx.refresh_windows();
}

/// Empty, or a color.
fn a_color(text: &str) -> Option<&'static str> {
    parse_hex_color(text).is_none().then_some("Type a color like #8B7CF6")
}

/// Lets [`Commands::toggle`] change one setting of this computer.
fn flip(store: &Entity<Store>, set: fn(&mut Settings, bool)) -> impl Fn(bool, &mut Window, &mut App) + 'static {
    let store = store.clone();
    move |on, _, cx| change(&store, cx, |s| set(s, on))
}

impl SettingsView {
    pub fn commands(ws: &Entity<Workspace>, out: &mut Commands, _window: &mut Window, cx: &mut App) {
        let (store, view, remote, updater) = {
            let w = ws.read(cx);
            (w.store().clone(), w.settings_view().cloned(), w.remote().clone(), w.updater().clone())
        };
        let local = store.read(cx).hub.is_local();
        for section in Section::GROUPS.iter().flat_map(|(_, sections)| sections.iter().copied()).filter(|s| s.available(local)) {
            out.on(ws, "Settings", format!("Open {} Settings", title_case(section.label())), move |w, window, cx| w.open_settings(Some(section), window, cx))
                .id(format!("settings.open.{}", section.id()))
                .icon(section.icon())
                .about(section.detail());
        }
        Self::look(&store, view.as_ref(), out, cx);
        Self::desktop(&store, &updater, out, cx);
        Self::agents(ws, &store, out, cx);
        Self::chats(&store, out, cx);
        Self::notifications(ws, &store, out, cx);
        Self::repos(&store, view.as_ref(), out, cx);
        Self::remote_server(&store, view.as_ref(), &remote, out, cx);
        Self::screens(&store, out, cx);
        Self::git_graph(&store, out, cx);
    }

    /// Appearance. The desktop's own, so there on every computer's page.
    fn look(store: &Entity<Store>, view: Option<&Entity<Self>>, out: &mut Commands, cx: &App) {
        let s = store.read(cx).desktop.settings();
        let pal = tokens::p(cx);
        let was = s.appearance.clone();
        let put_back: Run = Rc::new({
            let was = was.clone();
            move |_, cx| try_look(&was, cx)
        });

        // Theme: moving through the list shows each.
        const THEMES: [(ThemePreference, &str, &str); 3] = [
            (ThemePreference::System, "System", "Follows your computer's light or dark mode"),
            (ThemePreference::Light, "Light", ""),
            (ThemePreference::Dark, "Dark", ""),
        ];
        let now = s.theme;
        let st = store.clone();
        out.pick_with(
            "Settings",
            "Theme…",
            "Theme (arrow keys preview it)",
            move |out, _, _| {
                for (pref, name, detail) in THEMES {
                    let st = st.clone();
                    out.add("", name, move |window, cx| {
                        change_desktop(&st, cx, |s| s.theme = pref);
                        theme::apply_preference(pref, window, cx);
                    })
                    .detail(detail)
                    .on(pref == now)
                    .preview(move |window, cx| theme::apply_preference(pref, window, cx));
                }
            },
            Some(Rc::new(move |window, cx| theme::apply_preference(now, window, cx))),
        )
        .id("settings.theme")
        .alias("Color Theme")
        .alias("Appearance Mode")
        .detail(THEMES.iter().find(|t| t.0 == now).map(|t| t.1).unwrap_or_default())
        .about("dark light system night");
        let st = store.clone();
        out.add("Settings", if pal.dark { "Switch to the Light Theme" } else { "Switch to the Dark Theme" }, move |window, cx| {
            let pref = if tokens::p(cx).dark { ThemePreference::Light } else { ThemePreference::Dark };
            change_desktop(&st, cx, |s| s.theme = pref);
            theme::apply_preference(pref, window, cx);
        })
        .id("settings.theme.flip")
        .alias("Toggle Light/Dark Theme")
        .alias("Toggle Dark Mode");

        // Accent.
        let (st, was2) = (store.clone(), was.clone());
        out.pick_with(
            "Settings",
            "Accent Color…",
            "Accent color (arrow keys preview it)",
            move |out, _, _| {
                for accent in Accent::PRESETS {
                    let st = st.clone();
                    let mut look = was2.clone();
                    look.accent = accent;
                    out.add("", accent.label(), move |_, cx| theme::edit_appearance(&st, |a| a.accent = accent, cx)).on(was2.accent == accent).preview(move |_, cx| try_look(&look, cx));
                }
                if let Some(own) = was2.custom_accent.clone().filter(|c| parse_hex_color(c).is_some()) {
                    let st = st.clone();
                    let mut look = was2.clone();
                    look.accent = Accent::Custom;
                    out.add("", "Your Own Color", move |_, cx| theme::edit_appearance(&st, |a| a.accent = Accent::Custom, cx))
                        .detail(own)
                        .on(was2.accent == Accent::Custom)
                        .preview(move |_, cx| try_look(&look, cx));
                }
            },
            Some(put_back.clone()),
        )
        .id("settings.accent")
        .detail(if was.accent == Accent::Custom { was.custom_accent.clone().unwrap_or_default() } else { was.accent.label().to_string() })
        .about(Accent::PRESETS.map(|a| a.label()).join(" "));
        let (st, input) = (store.clone(), view.map(|v| v.read(cx).accent_input.downgrade()));
        out.ask("Settings", "Custom Accent Color…", "A color, as #RRGGBB", was.custom_accent.clone().unwrap_or_default(), a_color, move |text, window, cx| {
            let Some(hex) = parse_hex_color(&text) else { return };
            let color = format!("#{hex:06X}");
            theme::edit_appearance(
                &st,
                |a| {
                    a.accent = Accent::Custom;
                    a.custom_accent = Some(color.clone());
                },
                cx,
            );
            if let Some(input) = &input {
                input.update(cx, |i, cx| i.set_value(color, window, cx)).ok();
            }
        })
        .id("settings.accent.custom");

        // Tone.
        let (st, was2) = (store.clone(), was.clone());
        out.pick_with(
            "Settings",
            "Tone…",
            "The tint of the surfaces (arrow keys preview it)",
            move |out, _, _| {
                for tone in Tone::ALL {
                    let st = st.clone();
                    let mut look = was2.clone();
                    look.tone = tone;
                    out.add("", tone.label(), move |_, cx| theme::edit_appearance(&st, |a| a.tone = tone, cx)).on(was2.tone == tone).preview(move |_, cx| try_look(&look, cx));
                }
            },
            Some(put_back),
        )
        .id("settings.tone")
        .alias("Background Tint")
        .detail(was.tone.label())
        .about(Tone::ALL.map(|t| t.label()).join(" "));

        // Size.
        let st = store.clone();
        let size = SIZES.iter().map(|s| s.0).find(|x| (x - s.ui_scale).abs() < 0.01).unwrap_or(s.ui_scale);
        out.choose("settings.size", "Interface Size", SIZES.iter().map(|(v, n)| (n.to_string(), format!("{:.0}%", v / 1.15 * 100.), *v)).collect(), &size, move |v, window, cx| set_size(&st, v, window, cx))
            .alias("Font Size")
            .alias("Text Size");
        for (id, title, step) in [("view.zoom-in", "Zoom In", 1), ("view.zoom-out", "Zoom Out", -1)] {
            if next_size(s.ui_scale, step).is_none() {
                continue;
            }
            let st = store.clone();
            out.add("View", title, move |window, cx| {
                let now = st.read(cx).desktop.settings().ui_scale;
                if let Some(size) = next_size(now, step) {
                    set_size(&st, size, window, cx);
                }
            })
            .id(id);
        }
        if (s.ui_scale - 1.15).abs() > 0.01 {
            let st = store.clone();
            out.add("View", "Reset Zoom", move |window, cx| set_size(&st, 1.15, window, cx));
        }

        // Where things sit.
        let st = store.clone();
        out.choose("settings.sidebar-side", "Sidebar Side", vec![("Left".into(), String::new(), Side::Left), ("Right".into(), String::new(), Side::Right)], &was.sidebar_side, move |v, _, cx| {
            theme::edit_appearance(&st, |a| a.sidebar_side = v, cx)
        })
        .alias("Move Sidebar");
        let st = store.clone();
        out.choose("settings.terminal-dock", "Terminal Position", Dock::ALL.map(|d| (d.label().to_string(), String::new(), d)).to_vec(), &was.terminal_dock, move |v, _, cx| {
            theme::edit_appearance(&st, |a| a.terminal_dock = v, cx)
        })
        .alias("Move Terminal")
        .alias("Dock Terminal");
    }

    /// Updates and the background hub.
    fn desktop(store: &Entity<Store>, updater: &Entity<Updater>, out: &mut Commands, cx: &App) {
        let desktop = store.read(cx).desktop.clone();
        let s = desktop.settings();
        if updater.read(cx).can_install() {
            let (st, u) = (store.clone(), updater.clone());
            out.toggle("settings.auto-update", "Automatic Updates", s.auto_update, move |on, _, cx| {
                change_desktop(&st, cx, |s| s.auto_update = on);
                if on {
                    u.update(cx, |u, cx| u.install(cx));
                }
            });
        } else if !cfg!(windows) {
            out.copy("Mothr", "Copy the Install Command", crate::update::INSTALL_COMMAND);
        }
        let st = store.clone();
        out.toggle("settings.keep-running", "Keeping Chats Running After Mothr Closes", s.keep_chats_running, move |on, _, cx| change_desktop(&st, cx, |s| s.keep_chats_running = on)).alias("Background Chats");
        let (st, hub) = (store.clone(), desktop.clone());
        out.add("Mothr", "Stop Background Chats", move |_, cx| {
            let (hub, st) = (hub.clone(), st.clone());
            let task = cx.background_spawn(async move { hub.stop_chats() });
            cx.spawn(async move |cx| {
                if let Err(e) = task.await {
                    st.update(cx, |_, cx| cx.emit(crate::store::StoreEvent::Toast(NoticeLevel::Error, format!("Couldn't stop the chats: {e:#}"))));
                }
            })
            .detach();
        })
        .alias("Stop All Chats")
        .detail("On this computer");
        out.add("Mothr", "Restart the Background Hub", move |_, cx| {
            let hub = desktop.clone();
            cx.background_spawn(async move { hub.restart_hub() }).detach();
        })
        .detail("Stops the chats that are working");
        out.copy("Mothr", "Copy the Hub's Log Path", mothr_core::HubState::log_path().display().to_string());
    }

    /// The agents, and what new chats start with.
    fn agents(ws: &Entity<Workspace>, store: &Entity<Store>, out: &mut Commands, cx: &App) {
        let st = store.read(cx);
        let s = st.hub.settings();
        for a in &st.agents {
            let (kind, on, store) = (a.kind, !s.agents.get(&a.kind).is_some_and(|o| o.disabled), store.clone());
            out.toggle("", kind.display_name(), on, move |on, _, cx| change(&store, cx, |s| s.agents.entry(kind).or_default().disabled = !on)).id(format!("settings.agent.{}", kind.id())).alias("Agents");
        }
        out.send(store, "Agents", "Rescan Agents", AppCommand::RescanAgents).alias("Find Agents").alias("Detect Agents");
        let view = ws.downgrade();
        let show = move |window: &mut Window, cx: &mut App| {
            view.update(cx, |w, cx| w.open_settings(Some(Section::Agents), window, cx)).ok();
        };
        crate::ui::accounts::Accounts::commands(store, out, show, cx);

        let available = st.available_agents();
        out.toggle("settings.remember-agent", "Remembering the Last Agent and Model", s.remember_last_selection, flip(store, |s, v| s.remember_last_selection = v));
        if !available.is_empty() {
            let store = store.clone();
            let choices = available.iter().map(|k| (k.display_name().to_string(), String::new(), Some(*k))).collect();
            // Picking one only means something when the last one used isn't what new chats get.
            out.choose("settings.default-agent", "Default Agent", choices, &s.default_agent.filter(|_| !s.remember_last_selection), move |v, _, cx| {
                change(&store, cx, |s| {
                    s.default_agent = v;
                    s.remember_last_selection = false;
                })
            });
        }
        for k in available.iter().copied() {
            let mode = s.agents.get(&k).and_then(|o| o.default_mode).unwrap_or(s.default_mode).for_agent(k);
            let store = store.clone();
            out.pick("Settings", format!("Default Permission Mode for {}…", k.display_name()), "Which mode new chats start in", move |out, _, _| {
                for spec in k.modes() {
                    let (m, store) = (spec.mode, store.clone());
                    out.add("", spec.label, move |_, cx| change(&store, cx, |s| s.agents.entry(k).or_default().default_mode = Some(m))).detail(spec.description).icon(mode_icon(m)).on(m == mode);
                }
            })
            .detail(k.mode_label(mode))
            .about(k.modes().iter().map(|m| m.label).collect::<Vec<_>>().join(" "));
        }
        out.toggle("settings.remember-mode", "Remembering the Permission Mode", s.remember_permission_mode, flip(store, |s, v| s.remember_permission_mode = v));
        for k in available.into_iter().filter(|k| k.supports_claude_design()) {
            let store = store.clone();
            let choices = DesignEngine::ALL.map(|e| (e.label().to_string(), e.detail().to_string(), e)).to_vec();
            out.choose("", &format!("Design with {}", k.display_name()), choices, &s.design_engine(k), move |e, _, cx| change(&store, cx, |s| s.agents.entry(k).or_default().design_engine = Some(e)))
                .id(format!("settings.design-engine.{}", k.id()))
                .alias("Design Engine");
        }
        out.toggle("settings.skills-auto", "Letting Agents Pick Skills on Their Own", s.skills_auto, flip(store, |s, v| s.skills_auto = v)).alias("Automatic Skills");
    }

    fn chats(store: &Entity<Store>, out: &mut Commands, cx: &App) {
        let s = store.read(cx).hub.settings();
        let st = store.clone();
        let choices = ChatDetail::ALL
            .map(|d| {
                let about = match d {
                    ChatDetail::Compact => "Finished tool calls fold into one line",
                    ChatDetail::Full => "Every tool call on its own line",
                };
                (d.label().to_string(), about.to_string(), d)
            })
            .to_vec();
        out.choose("settings.chat-detail", "Chat Detail", choices, &s.chat_detail, move |d, _, cx| change(&st, cx, |s| s.chat_detail = d)).alias("Compact Chats").alias("Fold Tool Calls");
        out.toggle("settings.thinking", "Agent Reasoning in Chats", s.show_thinking, flip(store, |s, v| s.show_thinking = v)).alias("Show Thinking");
        let st = store.clone();
        let steps = [0.7f32, 0.8, 0.9];
        let now = steps.into_iter().find(|t| (t - s.warn_threshold).abs() < 0.01).unwrap_or(s.warn_threshold);
        out.choose("settings.warn", "Warn at Limit Usage", steps.map(|t| (format!("{:.0}%", t * 100.), "of an agent's limit used".into(), t)).to_vec(), &now, move |t, _, cx| change(&st, cx, |s| s.warn_threshold = t))
            .alias("Usage Warning");
    }

    /// The desktop's own, as its theme is.
    fn notifications(ws: &Entity<Workspace>, store: &Entity<Store>, out: &mut Commands, cx: &App) {
        let chosen = store.read(cx).desktop.settings().notifications;
        for kind in NotifyKind::ALL {
            let st = store.clone();
            out.toggle("", &format!("Notifications When {}", title_case(kind.label())), chosen.is_on(kind), move |on, _, cx| change_desktop(&st, cx, |s| s.notifications.switch(kind, on)))
                .id(format!("settings.notify.{}", kind.id()))
                .about(kind.detail())
                .alias("Notifications")
                .alias("Alerts");
        }
        let s = store.read(cx).desktop.settings();
        let st = store.clone();
        out.toggle("settings.notify.others-wait", "Muting Phones and Browsers While You Use Mothr Here", s.others_wait, move |on, _, cx| change_desktop(&st, cx, |s| s.others_wait = on)).alias("Notifications").alias("Do Not Disturb");
        for (label, secs) in super::notifications::AWAY_AFTER.into_iter().filter(|(_, secs)| s.others_wait && *secs != s.away_after_secs) {
            let st = store.clone();
            out.add("Settings", format!("Unmute Phones and Browsers After {label}"), move |_, cx| change_desktop(&st, cx, |s| s.away_after_secs = secs)).id(format!("settings.notify.away.{secs}")).alias("Idle");
        }
        let alerts = ws.read(cx).alerts().clone();
        out.add("Settings", "Send a Test Notification", move |_, cx| alerts.read(cx).try_out(cx)).id("settings.notify.try").icon("bell");
    }

    fn repos(store: &Entity<Store>, view: Option<&Entity<Self>>, out: &mut Commands, cx: &App) {
        let s = store.read(cx).hub.settings();
        let st = store.clone();
        out.add("Settings", "Add a Folder to Scan for Repos…", move |window, cx| {
            let (hub, computer) = {
                let s = st.read(cx);
                (s.hub.clone(), s.computer_name.clone())
            };
            let st = st.clone();
            crate::ui::folder::pick(&hub, computer, "Add a folder to scan for repos", window, cx, move |path, _, cx| {
                change(&st, cx, |s| {
                    if !s.project_roots.contains(&path) {
                        s.project_roots.push(path);
                    }
                })
            });
        })
        .alias("Add Repo Folder")
        .alias("Project Roots");
        if !s.project_roots.is_empty() {
            let (st, roots) = (store.clone(), s.project_roots.clone());
            out.pick("Settings", "Stop Scanning a Folder for Repos…", "Which folder to stop scanning", move |out, _, _| {
                for root in &roots {
                    let (st, path) = (st.clone(), root.clone());
                    out.add("", tildify(root), move |_, cx| change(&st, cx, |s| s.project_roots.retain(|r| *r != path))).icon("folder");
                }
            })
            .alias("Remove Repo Folder")
            .about(roots_line(&s.project_roots));
        }
        let (st, input) = (store.clone(), view.map(|v| v.read(cx).base_input.downgrade()));
        out.ask("Settings", "Base Branches…", "Where new chats start from; commas, best first", s.base_branches.join(", "), anything, move |text, window, cx| {
            let list: Vec<String> = text.split(',').map(|b| b.trim().to_string()).filter(|b| !b.is_empty()).collect();
            let shown = list.join(", ");
            change(&st, cx, |s| s.base_branches = list);
            if let Some(input) = &input {
                input.update(cx, |i, cx| i.set_value(shown, window, cx)).ok();
            }
        })
        .detail(s.base_branches.join(", "));
        out.toggle("settings.warn-branch", "Checking the Branch Before a Chat", s.warn_off_base_branch, flip(store, |s, v| s.warn_off_base_branch = v));
        out.toggle("settings.worktree", "A Worktree for Each Chat", s.worktree_by_default, flip(store, |s, v| s.worktree_by_default = v)).alias("Worktrees by Default");
        out.toggle("settings.github-actions", "GitHub Actions", s.github_actions, flip(store, |s, v| s.github_actions = v)).alias("Workflow Runs");
    }

    fn remote_server(store: &Entity<Store>, view: Option<&Entity<Self>>, remote: &RemoteController, out: &mut Commands, cx: &App) {
        let hub = store.read(cx).hub.clone();
        let s = hub.settings();
        out.toggle(
            "settings.remote",
            "Mothr Remote",
            s.remote.enabled,
            flip(store, |s, on| {
                s.remote.enabled = on;
                // LAN mode must listen on the network to be reachable from a phone.
                if on && s.remote.tunnel == TunnelKind::None && s.remote.bind == "127.0.0.1" {
                    s.remote.bind = "0.0.0.0".into();
                }
            }),
        )
        .alias("Phone Server")
        .alias("Remote Control");
        let kinds = [(TunnelKind::None, "Local Network", "Same Wi-Fi / LAN only"), (TunnelKind::Tailscale, "Tailscale", "Private to your tailnet"), (TunnelKind::DevTunnel, "Dev Tunnels", "Microsoft dev tunnel")];
        let (st, now) = (store.clone(), s.remote.tunnel);
        out.pick("Settings", "Remote Connection…", "How phones and other computers reach this one", move |out, _, _| {
            let tunnels = if hub.is_local() { detect_tunnels() } else { hub.get::<TunnelAvailability>("/api/hub/tunnels", &[]).unwrap_or_default() };
            for (kind, name, detail) in kinds.into_iter().filter(|(k, ..)| tunnels.supports(*k)) {
                let st = st.clone();
                out.add("", name, move |_, cx| {
                    change(&st, cx, |s| {
                        s.remote.tunnel = kind;
                        s.remote.bind = if kind == TunnelKind::None { "0.0.0.0" } else { "127.0.0.1" }.into();
                    })
                })
                .detail(detail)
                .on(kind == now);
            }
        })
        .detail(kinds.iter().find(|k| k.0 == now).map(|k| k.1).unwrap_or_default())
        .about("tunnel tailscale lan wifi");
        if let Some(link) = remote.pairing_url() {
            out.copy("Remote", "Copy the Pairing Link", link).alias("Pair a Phone");
        }
        let status = remote.status();
        for (name, url) in [("Public", status.public_url), ("Local", status.local_url.filter(|_| s.remote.tunnel == TunnelKind::None))] {
            if let Some(url) = url {
                out.copy("Remote", format!("Copy the {name} Address"), url.clone()).detail(url.clone());
                out.link("Remote", format!("Open the {name} Address"), url.clone()).detail(url);
            }
        }
        // Reads the token out only where it is shown: on the Remote page.
        if let Some(view) = view.filter(|v| v.read(cx).section == Section::Remote) {
            let shown = view.read(cx).show_token;
            out.on(view, "Remote", if shown { "Hide the Pairing Token" } else { "Show the Pairing Token" }, |v, _, cx| {
                v.show_token = !v.show_token;
                cx.notify();
            })
            .id("remote.show-token");
        }
        let st = store.clone();
        out.add("Remote", "Regenerate the Pairing Token", move |_, cx| change(&st, cx, |s| s.remote.token = generate_token())).detail("Disconnects every paired device").alias("Disconnect All Devices");
        let (st, now) = (store.clone(), s.sharing.via);
        out.pick("Settings", "Public Links Go Through…", "What puts shared files on the internet", move |out, _, _| {
            for via in ShareVia::ALL {
                let st = st.clone();
                out.add("", via.label(), move |_, cx| change(&st, cx, |s| s.sharing.via = via)).on(via == now);
            }
        })
        .detail(now.label())
        .about("share files tunnel funnel cloudflare");
        let (st, now) = (store.clone(), s.sharing.expiry);
        out.pick("Settings", "New Public Links Work for…", "How long, unless a link says otherwise", move |out, _, _| {
            for expiry in ShareExpiry::ALL {
                let st = st.clone();
                out.add("", expiry.label(), move |_, cx| change(&st, cx, |s| s.sharing.expiry = expiry)).on(expiry == now);
            }
        })
        .detail(now.label())
        .about("share files expire end date");
        if !store.read(cx).shares.list.is_empty() {
            out.send(store, "Files", "Stop Sharing All Files", AppCommand::StopAllShares).id("files.stop-all").about("public links unpublish");
        }
        out.toggle("settings.trust-tailnet", "Letting Your Devices on Tailscale In", s.remote.trust_tailnet, flip(store, |s, v| s.remote.trust_tailnet = v));
        out.toggle("settings.discoverable", "Showing This Computer on the Network", s.remote.discoverable, flip(store, |s, v| s.remote.discoverable = v)).alias("Nearby Discovery");
    }

    /// How other computers' screens look here.
    fn screens(store: &Entity<Store>, out: &mut Commands, cx: &App) {
        let s = store.read(cx).hub.settings().screen;
        let st = store.clone();
        out.choose("settings.screen-fps", "Screen Sharing Frames a Second", [30u32, 60, 90, 120].map(|f| (f.to_string(), String::new(), f)).to_vec(), &s.fps, move |v, _, cx| change(&st, cx, |s| s.screen.fps = v))
            .alias("Stream FPS");
        let st = store.clone();
        let rates = [(0u32, "Auto"), (5_000, "5 Mbps"), (10_000, "10 Mbps"), (20_000, "20 Mbps"), (40_000, "40 Mbps")];
        out.choose("settings.screen-quality", "Screen Sharing Picture Quality", rates.map(|(v, n)| (n.to_string(), String::new(), v)).to_vec(), &s.bitrate_kbps, move |v, _, cx| change(&st, cx, |s| s.screen.bitrate_kbps = v))
            .alias("Stream Bitrate");
        out.toggle("settings.screen-fullscreen", "Opening Streams Full Screen", s.fullscreen, flip(store, |s, v| s.screen.fullscreen = v));
    }

    /// What the git graph shows. An open one follows.
    fn git_graph(store: &Entity<Store>, out: &mut Commands, cx: &App) {
        let g = store.read(cx).desktop.settings().git_graph;
        type Set = fn(&mut Settings, bool);
        let all: [(&'static str, &str, bool, Set); 10] = [
            ("settings.graph.remotes", "Remote Branches in the Git Graph", g.remotes, |s, v| s.git_graph.remotes = v),
            ("settings.graph.tags", "Tags in the Git Graph", g.tags, |s, v| s.git_graph.tags = v),
            ("settings.graph.stashes", "Stashes in the Git Graph", g.stashes, |s, v| s.git_graph.stashes = v),
            ("settings.graph.reflogs", "Reflog Commits in the Git Graph", g.reflogs, |s, v| s.git_graph.reflogs = v),
            ("settings.graph.first-parent", "First Parent Only in the Git Graph", g.first_parent, |s, v| s.git_graph.first_parent = v),
            ("settings.graph.date", "the Date Column in the Git Graph", g.show_date, |s, v| s.git_graph.show_date = v),
            ("settings.graph.author", "the Author Column in the Git Graph", g.show_author, |s, v| s.git_graph.show_author = v),
            ("settings.graph.hash", "the Commit Column in the Git Graph", g.show_hash, |s, v| s.git_graph.show_hash = v),
            ("settings.graph.file-list", "Changed Files as a Flat List in the Git Graph", g.file_list, |s, v| s.git_graph.file_list = v),
            ("settings.graph.detach", "Checking Out Commits Without Asking", g.detach_without_asking, |s, v| s.git_graph.detach_without_asking = v),
        ];
        for (id, name, on, set) in all {
            let st = store.clone();
            out.toggle(id, name, on, move |on, _, cx| change_desktop(&st, cx, |s| set(s, on)));
        }
    }
}

/// "New chats" → "New Chats", as commands are written.
fn title_case(label: &str) -> String {
    let words = label.split(' ').map(|w| {
        let mut letters = w.chars();
        letters.next().map(|c| c.to_uppercase().chain(letters).collect::<String>()).unwrap_or_default()
    });
    words.collect::<Vec<_>>().join(" ")
}

fn roots_line(roots: &[std::path::PathBuf]) -> String {
    roots.iter().map(|r| tildify(r)).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::{next_size, title_case};

    #[test]
    fn section_names_become_titles() {
        assert_eq!(title_case("Background hub"), "Background Hub");
        assert_eq!(title_case("Repos"), "Repos");
    }

    #[test]
    fn zoom_steps_through_the_sizes_and_stops_at_the_ends() {
        assert_eq!(next_size(1.15, 1), Some(1.3));
        assert_eq!(next_size(1.15, -1), Some(1.0));
        assert_eq!(next_size(1.45, 1), None);
        assert_eq!(next_size(1.0, -1), None);
        // A size typed into the settings file.
        assert_eq!(next_size(1.2, 1), Some(1.3));
        assert_eq!(next_size(1.2, -1), Some(1.15));
    }
}
