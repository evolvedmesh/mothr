//! Settings → Agents: the agents found, turning them off, and Claude's accounts.

use super::*;
use gpui_kit::component::{Sizable as _, button::Button};

impl SettingsView {
    pub(super) fn render_agents(&mut self, s: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let agents = self.store.read(cx).agents.clone();
        let mut list = v_flex().gap(sz(8.));
        for a in &agents {
            let kind = a.kind;
            let disabled = s.agents.get(&kind).is_some_and(|o| o.disabled);
            let accounts = (a.available() && kind.supports_accounts()).then(|| self.accounts.clone());
            let (state, tint) = if a.available() {
                ("Ready", pal.success)
            } else if disabled {
                ("Disabled", pal.text_muted)
            } else {
                ("Not found", pal.text_muted)
            };
            let small = || div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted);
            list = list.child(
                card(cx)
                    .child(
                        h_flex()
                            .gap(sz(12.))
                            .p(sz(12.))
                            .items_center()
                            .child(agent_avatar(kind, 34.))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        h_flex()
                                            .gap(sz(8.))
                                            .items_center()
                                            .child(div().text_size(sz(tokens::text::BASE)).font_weight(FontWeight::SEMIBOLD).child(kind.display_name()))
                                            .when_some(a.version.clone(), |d, v| d.child(small().child(format!("v{v}"))))
                                            .child(
                                                div()
                                                    .text_size(sz(tokens::text::XS))
                                                    .px(sz(6.))
                                                    .py(sz(1.))
                                                    .rounded(sz(tokens::radius::XS))
                                                    .bg(if a.available() { tint.opacity(0.12) } else { pal.surface_hover })
                                                    .text_color(tint)
                                                    .child(state),
                                            ),
                                    )
                                    .child(small().truncate().child(match (&a.transport, &a.binary) {
                                        (Some(Transport::ClaudeStreamJson { program }), _) => format!("Claude SDK protocol · {}", program.display()),
                                        (Some(Transport::Acp { program, args, .. }), _) => format!("ACP · {} {}", program.display(), args.join(" ")),
                                        (None, Some(b)) => b.display().to_string(),
                                        (None, None) => "Install the CLI to enable".into(),
                                    }))
                                    .when_some(a.note.clone(), |d, n| d.child(small().child(n))),
                            )
                            .child(Switch::new(SharedString::from(format!("agent-on-{}", kind.id()))).checked(!disabled).on_change(cx.listener(move |this, v: &bool, _, cx| {
                                let on = *v;
                                this.update(cx, |s| s.agents.entry(kind).or_default().disabled = !on);
                            }))),
                    )
                    .children(accounts),
            );
        }
        let store = self.store.clone();
        let rescan = Button::new("rescan-agents").small().outline().icon(icon("refresh-cw")).label("Rescan").on_click(move |_, window, cx| {
            store.update(cx, |s, cx| {
                s.dispatch(AppCommand::RescanAgents, window, cx);
            });
        });
        list.child(h_flex().pt(sz(4.)).child(rescan)).into_any_element()
    }
}
