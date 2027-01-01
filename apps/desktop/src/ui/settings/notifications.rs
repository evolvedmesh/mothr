//! Notifications: what this desktop tells the user about.

use super::*;
use gpui_kit::component::{Sizable as _, button::Button};

pub(super) const AWAY_AFTER: [(&str, u32); 4] = [("1 min", 60), ("2 min", 120), ("5 min", 300), ("15 min", 900)];

impl SettingsView {
    pub(super) fn render_notifications(&mut self, s: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let mut page = groups();
        for g in NotifyGroup::ALL {
            let kinds: Vec<AnyElement> = g
                .kinds()
                .map(|kind| {
                    let switch = Switch::new(kind.id()).checked(s.notifications.is_on(kind)).on_change(cx.listener(move |this, on: &bool, _, cx| {
                        let on = *on;
                        this.update(cx, |s| s.notifications.switch(kind, on));
                    }));
                    row(kind.label(), kind.detail(), switch, cx)
                })
                .collect();
            page = page.child(group(g.label(), "", rows(kinds, cx), cx));
        }
        let wait = Switch::new("others-wait").checked(s.others_wait).on_change(cx.listener(|this, on: &bool, _, cx| {
            let on = *on;
            this.update(cx, |s| s.others_wait = on);
        }));
        let mut others = vec![row("Mute them while you use Mothr here", "Your phone won't ring and your browser stays silent while you work in this window. If a chat is still waiting when you leave, they notify you then.", wait, cx)];
        if s.others_wait {
            let pal = tokens::p(cx);
            let mut idle = segment_track(&pal);
            for (label, secs) in AWAY_AFTER {
                idle = idle.child(segment(SharedString::from(format!("away-{secs}")), label, s.away_after_secs == secs, &pal).on_click(cx.listener(move |this, _, _, cx| this.update(cx, |s| s.away_after_secs = secs))));
            }
            others.push(row("Unmute after", "How long you can leave the mouse and keyboard alone before your other devices notify you again. They also do when you lock the screen or switch to another app.", idle, cx));
        }
        page = page.child(group("Phones and browsers", "", rows(others, cx), cx));
        let alerts = self.alerts.clone();
        let show = Button::new("try-notification").small().outline().icon(icon("bell")).label("Send test").on_click(move |_, _, cx| alerts.read(cx).try_out(cx));
        page.child(group("Test", "", rows([row("Send a test notification", "Check that your system lets Mothr show notifications, and see what they look like.", show, cx)], cx), cx)).into_any_element()
    }
}
