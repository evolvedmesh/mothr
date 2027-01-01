//! The window's frame, which lives in the sidebar: its header (the Mothr mark, finding a project,
//! back/forward, collapsing it) doubles as the window's title bar, and its footer holds what
//! runs and what's left (live activity, a new Mothr version, account limits, Mothr Remote) next
//! to light/dark and Settings. Collapsed, the sidebar becomes a rail of the same controls.

use super::*;
use super::super::workspaces::{KEYS_NEXT, KEYS_OVERVIEW, KEYS_PREV};
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, menu::{ContextMenuExt as _, PopupMenuItem}};

/// The open sidebar's width, and the collapsed rail's.
pub(super) const SIDEBAR_W: f32 = 286.;
pub(super) const RAIL_W: f32 = 52.;

/// Keyboard hint for the project finder.
const FINDER_KEYS: &str = if cfg!(target_os = "macos") { "⌘P" } else { "Ctrl+P" };

/// A newer Mothr, offered in the sidebar.
pub(super) struct UpdateOffer {
    pub(super) label: String,
    tooltip: String,
    icon: &'static str,
    /// Installing: shown, not clickable.
    pub(super) busy: bool,
    failed: bool,
    /// Clicking installs and restarts (otherwise it opens Settings → Updates).
    pub(super) can_update: bool,
}

/// Chats working, or waiting on you, right now.
pub(super) struct Activity {
    needs: Vec<(SessionId, String)>,
    working: Vec<(SessionId, String)>,
}

impl Activity {
    fn is_empty(&self) -> bool {
        self.needs.is_empty() && self.working.is_empty()
    }

    /// Each of them, with whether it waits on you.
    pub(super) fn waiting(&self) -> impl Iterator<Item = (bool, &SessionId, &str)> {
        self.needs.iter().map(|(id, t)| (true, id, t.as_str())).chain(self.working.iter().map(|(id, t)| (false, id, t.as_str())))
    }

    /// The chat to open: the first one waiting on you, else the first one working.
    pub(super) fn first(&self) -> Option<SessionId> {
        self.needs.first().or(self.working.first()).map(|(id, _)| *id)
    }

    fn label(&self) -> String {
        let mut parts = vec![];
        if !self.needs.is_empty() {
            parts.push(format!("{} needs you", self.needs.len()));
        }
        if !self.working.is_empty() {
            parts.push(format!("{} working", self.working.len()));
        }
        parts.join(" · ")
    }

    fn tooltip(&self) -> String {
        self.needs
            .iter()
            .map(|(_, t)| format!("Needs you · {t}"))
            .chain(self.working.iter().map(|(_, t)| format!("Working · {t}")))
            .take(6)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl Workspace {
    pub(super) fn activity(&self, cx: &App) -> Activity {
        let store = self.store.read(cx);
        let top = || store.sessions.iter().filter(|s| s.meta.parent.is_none());
        Activity {
            needs: top().filter(|s| s.meta.status == SessionStatus::NeedsInput).map(|s| (s.meta.id, s.meta.title.clone())).collect(),
            working: top()
                .filter(|s| matches!(s.meta.status, SessionStatus::Working | SessionStatus::Starting))
                .map(|s| (s.meta.id, s.meta.title.clone()))
                .collect(),
        }
    }

    pub(super) fn update_offer(&self, cx: &App) -> Option<UpdateOffer> {
        let u = self.updater.read(cx);
        let can = u.can_install();
        let busy_chats = self.store.read(cx).sessions.iter().filter(|s| s.meta.status.is_live()).count();
        let stops = match busy_chats {
            0 => String::new(),
            1 => " Restarting stops the working chat; you can resume it afterwards.".into(),
            n => format!(" Restarting stops {n} working chats; you can resume them afterwards."),
        };
        let offer = |label: String, tooltip: String, icon, busy, failed, can_update| Some(UpdateOffer { label, tooltip, icon, busy, failed, can_update });
        match u.state() {
            UpdateState::Available { version, .. } if can => offer(
                format!("Update to Mothr {version}"),
                format!("Downloads Mothr {version}, installs it and restarts.{stops}"),
                "circle-arrow-down",
                false,
                false,
                true,
            ),
            UpdateState::Available { version, .. } => offer(
                format!("Mothr {version} is available"),
                "This copy doesn't update itself. See Settings → Updates.".into(),
                "circle-arrow-down",
                false,
                false,
                false,
            ),
            UpdateState::Installing { version } => offer(format!("Updating to Mothr {version}…"), "Downloading and checking the new version".into(), "circle-arrow-down", true, false, false),
            UpdateState::Ready { version } => offer(
                "Restart to update".into(),
                format!("Mothr {version} is installed; restart to use it.{stops}"),
                "rotate-cw",
                false,
                false,
                true,
            ),
            UpdateState::Failed(e) if u.latest_version().is_some_and(|v| v != crate::update::VERSION) => {
                offer("Couldn't update Mothr".into(), format!("{e}\nClick for details"), "circle-alert", false, true, false)
            }
            _ => None,
        }
    }

    pub(super) fn click_update(&mut self, can_update: bool, window: &mut Window, cx: &mut Context<Self>) {
        if can_update {
            Updater::update_now(&self.updater, cx);
        } else {
            self.open_settings(Some(Section::Updates), window, cx);
        }
    }

    /// A newer Mothr, just above the footer: click to update.
    fn render_update_row(&self, offer: UpdateOffer, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let accent = if offer.failed { pal.warning } else { pal.brand };
        let UpdateOffer { label, tooltip, icon: icon_name, busy, can_update, .. } = offer;
        div().px_3().pb_2().child(
            h_flex()
                .id("sidebar-update")
                .w_full()
                .h(sz(30.))
                .px(sz(10.))
                .gap(sz(8.))
                .items_center()
                .rounded(sz(tokens::radius::MD))
                .border_1()
                .border_color(pal.border)
                .bg(pal.surface_hover.opacity(0.5))
                .text_size(sz(tokens::text::SM))
                .font_weight(FontWeight::MEDIUM)
                .text_color(pal.text)
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx))
                .when(!busy, |d| {
                    d.cursor_pointer()
                        .hover(|d| d.bg(pal.surface_hover))
                        .on_click(cx.listener(move |this, _, window, cx| this.click_update(can_update, window, cx)))
                })
                .map(|d| if busy { d.child(pulse_dot("sidebar-update-dot", accent)) } else { d.child(icon(icon_name).size(sz(15.)).text_color(accent)) })
                .child(div().flex_1().min_w_0().truncate().child(label))
                .when(!busy, |d| d.child(icon("chevron-right").size(sz(13.)).text_color(pal.text_faint)))
                .with_animation(
                    "sidebar-update-in",
                    Animation::new(Duration::from_millis(240)).with_easing(ease_out_quint()),
                    |d, t| d.opacity(t).mt(sz((1.0 - t) * 4.0)),
                ),
        )
    }

    /// The open sidebar: header, the chat list, live activity and the footer.
    pub(super) fn render_sidebar_panel(&mut self, right: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let activity = self.activity(cx);
        v_flex()
            .h_full()
            .w(sz(SIDEBAR_W))
            .flex_none()
            .relative()
            .bg(theme.sidebar)
            // The line to the page is no border: the tab of the page on screen opens it, so it has
            // to be below the sidebar's rows.
            .map(|d| if right { d.pl(px(1.)) } else { d.pr(px(1.)) })
            .child(div().absolute().top_0().bottom_0().w(px(1.)).bg(theme.sidebar_border).map(|d| if right { d.left_0() } else { d.right_0() }))
            .child(self.render_sidebar_header(right, cx))
            .child(div().flex_1().min_h_0().child(self.sidebar.clone()))
            .when(!activity.is_empty(), |d| d.child(self.render_activity_row(&activity, cx)))
            .when_some(self.update_offer(cx), |d, offer| d.child(self.render_update_row(offer, cx)))
            .child(self.render_sidebar_footer(right, cx))
            .with_animation(
                "sidebar-in",
                Animation::new(Duration::from_millis(180)).with_easing(ease_out_quint()),
                |d, t| d.opacity(t),
            )
            .into_any_element()
    }

    /// The header is the window's title bar: drag it to move the window, double-click it to
    /// maximize; the window's own buttons sit here when Mothr draws them.
    fn render_sidebar_header(&mut self, right: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let (back, fwd) = (!self.history.back.is_empty(), !self.history.forward.is_empty());
        TitleBar::new()
            .bg(pal.chrome)
            .border_b_0()
            .pr(sz(6.))
            .child(
                h_flex()
                    .gap(sz(8.))
                    .pl(sz(4.))
                    .items_center()
                    .child(logo_mark(22., &pal))
                    .child(div().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::SEMIBOLD).child("Mothr")),
            )
            .child(
                h_flex()
                    .gap(sz(1.))
                    .items_center()
                    // Clicks on the controls must not start a window move.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Button::new("find-project")
                            .ghost()
                            .small()
                            .icon(icon("search"))
                            .tooltip(format!("Find a repo  ({FINDER_KEYS})"))
                            .on_click(cx.listener(|this, _, window, cx| this.open_picker(PickerFor::Chat, window, cx))),
                    )
                    .child(
                        Button::new("go-back")
                            .ghost()
                            .small()
                            .icon(icon("chevron-left"))
                            .disabled(!back)
                            .tooltip("Back")
                            .on_click(cx.listener(|this, _, window, cx| this.go_history(NavigationDirection::Back, window, cx))),
                    )
                    .child(
                        Button::new("go-forward")
                            .ghost()
                            .small()
                            .icon(icon("chevron-right"))
                            .disabled(!fwd)
                            .tooltip("Forward")
                            .on_click(cx.listener(|this, _, window, cx| this.go_history(NavigationDirection::Forward, window, cx))),
                    )
                    .child(
                        Button::new("toggle-sidebar")
                            .ghost()
                            .small()
                            .icon(icon(if right { "panel-right" } else { "panel-left" }))
                            .tooltip("Collapse sidebar  (Ctrl+B)")
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
                    ),
            )
    }

    /// Chats working or waiting on you, above the footer while there are any. Opens the first.
    fn render_activity_row(&self, activity: &Activity, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let color = if activity.needs.is_empty() { pal.brand } else { pal.warning };
        let tip = activity.tooltip();
        let target = activity.first();
        div().px_3().pb_2().child(
            h_flex()
                .id("sidebar-activity")
                .w_full()
                .h(sz(30.))
                .px(sz(10.))
                .gap(sz(8.))
                .items_center()
                .rounded(sz(tokens::radius::MD))
                .bg(color.opacity(0.10))
                .text_size(sz(tokens::text::SM))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .cursor_pointer()
                .hover(|d| d.bg(color.opacity(0.17)))
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
                .when_some(target, |d, id| d.on_click(cx.listener(move |this, _, window, cx| this.open_session(id, window, cx))))
                .child(pulse_dot("sidebar-activity-dot", color))
                .child(div().flex_1().min_w_0().truncate().child(activity.label()))
                .child(icon("chevron-right").size(sz(13.)))
                .with_animation(
                    "sidebar-activity-in",
                    Animation::new(Duration::from_millis(240)).with_easing(ease_out_quint()),
                    |d, t| d.opacity(t).mt(sz((1.0 - t) * 4.0)),
                ),
        )
    }

    /// The footer: which workspace you are in, then the account limits, Mothr Remote while it is
    /// on, and light/dark and Settings. One hairline above, two quiet rows, no boxes.
    fn render_sidebar_footer(&mut self, right: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let usage = self.usage_button(right, cx);
        let workspace = self.render_workspace_row(cx);
        let several = self.computers.read(cx).list.len() > 1;
        let computer_row = several.then(|| h_flex().h(sz(34.)).items_center().child(self.computer_switcher(false, right, cx)));
        v_flex()
            .flex_none()
            .px_3()
            .pt(sz(6.))
            .pb(sz(8.))
            .gap(sz(2.))
            .border_t_1()
            .border_color(pal.border)
            .children(computer_row)
            .child(workspace)
            .child(
                h_flex()
                    .h(sz(34.))
                    .gap(sz(2.))
                    .items_center()
                    .child(usage)
                    .children(self.remote_indicator(false, cx))
                    .child(div().flex_1())
                    // With other computers the switcher has a row of its own above.
                    .when(!several, |d| d.child(self.computer_switcher(true, right, cx)))
                    .child(self.theme_button(cx))
                    .child(self.settings_button(cx)),
            )
    }

    /// The open workspace's name (opens the overview) and one dot per workspace.
    fn render_workspace_row(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pal = tokens::p(cx);
        let store = self.store.read(cx);
        let dots = super::super::workspaces::dots(store);
        let current = store.active_workspace().cloned();
        let full = store.workspaces.len() >= MAX_WORKSPACES;
        let can_delete = store.workspaces.len() > 1;
        let (name, ws_icon) = match &current {
            Some(w) => (w.name.clone(), super::super::workspaces::workspace_icon(w)),
            None => (String::new(), "layers"),
        };
        let mut row = h_flex().flex_none().items_center();
        for d in dots {
            let id = d.id;
            let tip = d.tooltip();
            let me = cx.entity().downgrade();
            let store = self.store.clone();
            row = row.child(
                div()
                    .id(ElementId::Name(format!("ws-dot-{id}").into()))
                    .h(sz(26.))
                    .min_w(sz(18.))
                    .px(sz(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(sz(tokens::radius::SM))
                    .cursor_pointer()
                    .hover(|x| x.bg(pal.surface_hover))
                    .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| this.switch_workspace(id, window, cx)))
                    .child(super::super::workspaces::dot_mark(&d, &pal, false))
                    .context_menu(move |menu, _, _| {
                        let (rename, all) = (me.clone(), me.clone());
                        let store = store.clone();
                        menu.item(PopupMenuItem::new("Rename").icon(icon("pencil")).on_click(move |_, window, cx| {
                            rename
                                .update(cx, |this, cx| {
                                    this.open_workspaces(window, cx);
                                    this.workspaces.update(cx, |w, cx| w.rename(id, window, cx));
                                })
                                .ok();
                        }))
                        .item(PopupMenuItem::new("All workspaces").icon(icon("layers")).on_click(move |_, window, cx| {
                            all.update(cx, |this, cx| this.open_workspaces(window, cx)).ok();
                        }))
                        .separator()
                        .item(PopupMenuItem::new("Delete").icon(icon("trash")).disabled(!can_delete).on_click(move |_, window, cx| {
                            store.update(cx, |s, cx| {
                                s.dispatch(AppCommand::DeleteWorkspace { id }, window, cx);
                            });
                        }))
                    }),
            );
        }
        h_flex()
            .h(sz(32.))
            .gap(sz(4.))
            .items_center()
            .child(
                h_flex()
                    .id("ws-current")
                    .flex_1()
                    .min_w_0()
                    .h(sz(30.))
                    .px(sz(8.))
                    .gap(sz(8.))
                    .items_center()
                    .rounded(sz(tokens::radius::MD))
                    .cursor_pointer()
                    .hover(|d| d.bg(pal.surface_hover.opacity(0.6)))
                    .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new(format!("All workspaces  ({KEYS_OVERVIEW})")).build(window, cx))
                    .on_click(cx.listener(|this, _, window, cx| this.open_workspaces(window, cx)))
                    .child(icon(ws_icon).size(sz(14.)).text_color(pal.text_muted))
                    .child(div().min_w_0().truncate().text_size(sz(tokens::text::SM)).font_weight(FontWeight::MEDIUM).text_color(pal.text_muted).child(name)),
            )
            .child(
                div()
                    .id("ws-dots")
                    .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new(format!("Switch workspace  ({KEYS_PREV} / {KEYS_NEXT})")).build(window, cx))
                    .child(row),
            )
            .when(!full, |d| {
                d.child(
                    div()
                        .id("ws-add")
                        .size(sz(26.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(sz(tokens::radius::SM))
                        .cursor_pointer()
                        .hover(|x| x.bg(pal.surface_hover))
                        .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new("New workspace").build(window, cx))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_workspaces(window, cx);
                            this.workspaces.update(cx, |w, cx| w.create(window, cx));
                        }))
                        .child(icon("plus").size(sz(13.)).text_color(pal.text_faint)),
                )
            })
    }

    /// The collapsed sidebar: the same controls as icons, top and bottom.
    pub(super) fn render_rail(&mut self, right: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let pal = tokens::p(cx);
        let activity = self.activity(cx);
        let dots = super::super::workspaces::dots(self.store.read(cx));
        let usage_open = self.usage_open;
        // macOS draws its window buttons over the top-left corner.
        let top_gap = if cfg!(target_os = "macos") && !right { 30. } else { 8. };
        v_flex()
            .id("sidebar-rail")
            .h_full()
            .w(sz(RAIL_W))
            .flex_none()
            .pt(sz(top_gap))
            .pb(sz(8.))
            .gap(sz(4.))
            .items_center()
            .map(|d| if right { d.border_l_1() } else { d.border_r_1() })
            .border_color(theme.sidebar_border)
            .bg(theme.sidebar)
            .child(
                Button::new("rail-expand")
                    .ghost()
                    .icon(icon(if right { "panel-right" } else { "panel-left" }))
                    .tooltip("Show sidebar  (Ctrl+B)")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
            )
            .child(
                Button::new("rail-new-chat")
                    .ghost()
                    .icon(icon("square-pen"))
                    .tooltip("New chat  (Ctrl+N)")
                    .on_click(cx.listener(|this, _, window, cx| this.new_chat(None, window, cx))),
            )
            .child(
                Button::new("rail-find")
                    .ghost()
                    .icon(icon("search"))
                    .tooltip(format!("Find a repo  ({FINDER_KEYS})"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_picker(PickerFor::Chat, window, cx))),
            )
            .child(crate::ui::sidebar::bell(&self.store, self.sidebar.downgrade(), false, cx))
            // The empty middle moves the window, as the header would.
            .child(
                div()
                    .id("rail-drag")
                    .flex_1()
                    .w_full()
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
            )
            .when(dots.len() > 1, |d| {
                // The workspaces, top to bottom; the open one is a longer pill.
                let mut col = v_flex().pb(sz(6.)).gap(sz(1.)).items_center();
                for dot in &dots {
                    let id = dot.id;
                    let tip = dot.tooltip();
                    col = col.child(
                        div()
                            .id(ElementId::Name(format!("rail-ws-{id}").into()))
                            .w(sz(22.))
                            .min_h(sz(14.))
                            .py(sz(3.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(sz(tokens::radius::SM))
                            .cursor_pointer()
                            .hover(|x| x.bg(pal.surface_hover))
                            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
                            .on_click(cx.listener(move |this, _, window, cx| this.switch_workspace(id, window, cx)))
                            .child(super::super::workspaces::dot_mark(dot, &pal, true)),
                    );
                }
                d.child(col)
            })
            .when(!activity.is_empty(), |d| {
                let color = if activity.needs.is_empty() { pal.brand } else { pal.warning };
                let tip = format!("{}\n{}", activity.label(), activity.tooltip());
                let count = activity.needs.len() + activity.working.len();
                let target = activity.first();
                d.child(
                    h_flex()
                        .id("rail-activity")
                        .size(sz(34.))
                        .gap(sz(3.))
                        .justify_center()
                        .items_center()
                        .rounded(sz(tokens::radius::MD))
                        .bg(color.opacity(0.10))
                        .text_size(sz(tokens::text::XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .cursor_pointer()
                        .hover(|d| d.bg(color.opacity(0.18)))
                        .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
                        .when_some(target, |d, id| d.on_click(cx.listener(move |this, _, window, cx| this.open_session(id, window, cx))))
                        .child(pulse_dot("rail-activity-dot", color))
                        .child(count.to_string()),
                )
            })
            .when_some(self.update_offer(cx), |d, offer| {
                let pal = tokens::p(cx);
                let tip = format!("{}\n{}", offer.label, offer.tooltip);
                let can_update = offer.can_update;
                let accent = if offer.failed { pal.warning } else { pal.brand };
                d.child(
                    div()
                        .id("rail-update")
                        .size(sz(34.))
                        .flex()
                        .justify_center()
                        .items_center()
                        .rounded(sz(tokens::radius::MD))
                        .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
                        .map(|d| {
                            if offer.busy {
                                d.child(pulse_dot("rail-update-dot", accent))
                            } else {
                                d.cursor_pointer()
                                    .hover(|d| d.bg(pal.surface_hover))
                                    .on_click(cx.listener(move |this, _, window, cx| this.click_update(can_update, window, cx)))
                                    .child(icon(offer.icon).size(sz(17.)).text_color(accent))
                            }
                        }),
                )
            })
            .child(
                Button::new("rail-usage")
                    .ghost()
                    .icon(icon("gauge"))
                    .selected(usage_open)
                    .tooltip("Usage & limits")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.usage_open = !this.usage_open;
                        cx.notify();
                    })),
            )
            .children(self.remote_indicator(true, cx))
            .when(self.computers.read(cx).list.len() > 1, |d| d.child(self.computer_switcher(true, right, cx)))
            .child(self.theme_button(cx))
            .child(self.settings_button(cx))
            .into_any_element()
    }

    /// Account limits: one ring per account; hover for the card, click to pin it.
    fn usage_button(&mut self, right: bool, cx: &mut Context<Self>) -> AnyElement {
        let current = match self.route {
            Route::Session(id) => Some(id),
            _ => None,
        };
        // The card opens upwards from the footer, over the chat rather than off the window.
        let anchor = if right { Anchor::BottomRight } else { Anchor::BottomLeft };
        usage::limits_button(
            super::super::host::host(&self.store),
            current,
            self.usage_open,
            anchor,
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.usage_open = !this.usage_open;
                cx.notify();
            }),
            cx,
        )
    }

    /// The computer switcher: this one's name over the list of all of them.
    fn computer_switcher(&mut self, compact: bool, right: bool, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
        let anchor = if right { Anchor::BottomRight } else { Anchor::BottomLeft };
        super::super::computers::switcher(
            self.computers.clone(),
            self.computers_open,
            compact,
            move |open, _, cx| {
                weak.update(cx, |this, cx| {
                    this.computers_open = open;
                    cx.notify();
                })
                .ok();
            },
            anchor,
            cx,
        )
    }

    /// Shown while Mothr Remote is on; opens its settings.
    fn remote_indicator(&self, compact: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let remote = self.remote.status();
        if !remote.running {
            return None;
        }
        let pal = tokens::p(cx);
        let label = if remote.connected_clients > 0 { remote.connected_clients.to_string() } else { "Remote".into() };
        Some(
            h_flex()
                .id(if compact { "rail-remote" } else { "remote-indicator" })
                .gap(sz(5.))
                .px(sz(8.))
                .h(sz(26.))
                .justify_center()
                .items_center()
                .rounded_full()
                .bg(pal.success.opacity(0.10))
                .text_size(sz(tokens::text::XS))
                .text_color(pal.success)
                .cursor_pointer()
                .hover(|d| d.bg(pal.success.opacity(0.18)))
                .on_click(cx.listener(|this, _, window, cx| this.open_settings(Some(Section::Remote), window, cx)))
                .child(icon("radio-tower").size(sz(12.)))
                .when(!compact || remote.connected_clients > 0, |d| d.child(label))
                .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new("Mothr Remote is on").build(window, cx))
                .into_any_element(),
        )
    }

    /// A quiet icon button of the footer and the rail: muted until you hover it, tinted while its
    /// page is open.
    fn footer_button(&self, id: &'static str, name: &'static str, tip: SharedString, active: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let pal = tokens::p(cx);
        div()
            .id(id)
            .flex_none()
            .size(sz(30.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(sz(tokens::radius::MD))
            .cursor_pointer()
            .when(active, |d| d.bg(pal.surface_hover))
            .hover(move |d| d.bg(pal.surface_hover))
            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
            .child(icon(name).size(sz(16.)).text_color(if active { pal.text } else { pal.text_muted }))
    }

    fn theme_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let dark = tokens::p(cx).dark;
        self.footer_button("toggle-theme", if dark { "sun" } else { "moon" }, if dark { "Light mode" } else { "Dark mode" }.into(), false, cx)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_theme(window, cx)))
    }

    fn settings_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        self.footer_button("open-settings", "settings", "Settings  (Ctrl+,)".into(), self.route == Route::Settings, cx)
            .on_click(cx.listener(|this, _, window, cx| this.navigate(Route::Settings, window, cx)))
    }
}
