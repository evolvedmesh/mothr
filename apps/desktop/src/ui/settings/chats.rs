//! Settings → New chats (what they start with) and Chats (what they show, when they alert you).

use super::*;
use crate::ui::options::mode_menu;
use gpui_kit::component::{Sizable as _, button::{Button, ButtonVariants as _}};

impl SettingsView {
    pub(super) fn render_new_chats(&mut self, s: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let available = self.store.read(cx).available_agents();
        let weak = cx.entity().downgrade();

        let mut start = vec![self.toggle(
            "remember-sel",
            "Remember last agent & model",
            "New chats start with what you used last",
            s.remember_last_selection,
            |s, v| s.remember_last_selection = v,
            cx,
        )];
        if !s.remember_last_selection {
            let mut picks = h_flex().gap(sz(8.)).flex_wrap();
            for k in available.iter().copied() {
                let selected = s.default_agent == Some(k);
                picks = picks.child(
                    Button::new(SharedString::from(format!("def-agent-{}", k.id())))
                        .small()
                        .icon(agent_logo(k))
                        .label(k.short_name())
                        .map(|b| if selected { b.primary() } else { b.outline() })
                        .on_click(cx.listener(move |this, _, _, cx| this.update(cx, |s| s.default_agent = Some(k)))),
                );
            }
            start.push(wide_row("Default agent", "", picks, cx));
        }

        let mut modes: Vec<AnyElement> = vec![];
        for k in available.iter().copied() {
            let mode = s.agents.get(&k).and_then(|o| o.default_mode).unwrap_or(s.default_mode).for_agent(k);
            let name = h_flex().gap(sz(10.)).items_center().child(agent_avatar(k, 22.)).child(div().text_size(sz(tokens::text::BASE)).child(k.display_name()));
            let menu = mode_menu(
                SharedString::from(format!("default-mode-{}", k.id())),
                k,
                k.supported_modes(),
                mode,
                None,
                weak.clone(),
                move |this: &mut SettingsView, m, _, cx| this.update(cx, |s| s.agents.entry(k).or_default().default_mode = Some(m)),
            );
            modes.push(row_with(name, menu));
        }
        modes.push(self.toggle(
            "remember-mode",
            "Remember permission mode",
            "Start in the mode you last chose for each agent (not allow-all ones)",
            s.remember_permission_mode,
            |s, v| s.remember_permission_mode = v,
            cx,
        ));

        let mut design: Vec<AnyElement> = vec![];
        for k in available.iter().copied().filter(|k| k.supports_claude_design()) {
            let engine = s.design_engine(k);
            let mut track = segment_track(&pal);
            for e in DesignEngine::ALL {
                track = track.child(
                    segment(SharedString::from(format!("design-engine-{}-{}", k.id(), e.id())), e.label(), engine == e, &pal)
                        .on_click(cx.listener(move |this, _, _, cx| this.update(cx, |s| s.agents.entry(k).or_default().design_engine = Some(e)))),
                );
            }
            design.push(row(format!("Design with {}", k.short_name()), engine.detail(), track, cx));
        }

        groups()
            .child(group("Agent and model", "", rows(start, cx), cx))
            .child(group("Permission mode", "Where new chats start, in each agent’s own modes.", rows(modes, cx), cx))
            .when(!design.is_empty(), |d| d.child(group("Design", "", rows(design, cx), cx)))
            .into_any_element()
    }

    pub(super) fn render_chats(&mut self, s: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let mut detail = segment_track(&pal);
        for d in ChatDetail::ALL {
            detail = detail.child(
                segment(SharedString::from(format!("detail-{}", d.label())), d.label(), s.chat_detail == d, &pal)
                    .on_click(cx.listener(move |this, _, _, cx| this.update(cx, |s| s.chat_detail = d))),
            );
        }
        let detail = row(
            "Chat detail",
            match s.chat_detail {
                ChatDetail::Compact => "Finished tool calls fold into one line; click it to see them",
                ChatDetail::Full => "Every tool call and command on its own line",
            },
            detail,
            cx,
        );
        let thinking = self.toggle("show-thinking", "Show agent reasoning", "The collapsed “Thought” lines in a chat", s.show_thinking, |s, v| s.show_thinking = v, cx);

        let notify = self.toggle("notify-needs", "Notify when a chat needs me", "A question to answer or a tool to approve", s.notify_needs_input, |s, v| s.notify_needs_input = v, cx);
        let mut warn = segment_track(&pal);
        for t in [0.7f32, 0.8, 0.9] {
            warn = warn.child(
                segment(SharedString::from(format!("warn-{t}")), format!("{:.0}%", t * 100.0), (s.warn_threshold - t).abs() < 0.01, &pal)
                    .on_click(cx.listener(move |this, _, _, cx| this.update(cx, |s| s.warn_threshold = t))),
            );
        }
        let warn = row("Warn at limit usage", "How much of an agent’s limit is used before Mothr says so", warn, cx);

        groups()
            .child(group("Transcript", "", rows([detail, thinking], cx), cx))
            .child(group("Alerts", "", rows([notify, warn], cx), cx))
            .into_any_element()
    }
}
