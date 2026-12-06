//! What the window shows when the background hub can't be used: it wouldn't start, or it has
//! chats running and a version this one can't talk to (so it needs a restart, which stops them,
//! and that is the user's call).

use super::tokens::{self, sz};
use crate::hub_link::{self, Linked};
use gpui_kit::component::{
    Disableable as _, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::*;
use mothr_client::local::{Options, StartError};
use parking_lot::Mutex;
use std::sync::Arc;

pub enum GateEvent {
    /// The hub is there now (taken out of the cell by whoever opens the app with it).
    Connected(Arc<Mutex<Option<Linked>>>),
}

impl EventEmitter<GateEvent> for HubGate {}

pub struct HubGate {
    error: StartError,
    options: Options,
    rt: tokio::runtime::Handle,
    busy: bool,
    _task: Option<Task<()>>,
}

impl HubGate {
    pub fn new(error: StartError, options: Options, rt: tokio::runtime::Handle) -> Self {
        Self { error, options, rt, busy: false, _task: None }
    }

    /// Try again; `replace` stops a hub that has chats running.
    fn connect(&mut self, replace: bool, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        let job = self.rt.spawn(hub_link::connect(self.rt.clone(), self.options.clone(), replace));
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(linked)) => cx.emit(GateEvent::Connected(Arc::new(Mutex::new(Some(linked))))),
                    Ok(Err(e)) => this.error = e,
                    Err(e) => this.error = StartError::Failed(e.to_string()),
                }
                cx.notify();
            });
        }));
    }
}

impl Render for HubGate {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = tokens::p(cx);
        let (title, detail) = match &self.error {
            StartError::NeedsRestart(info) => (
                "The background hub needs a restart".to_string(),
                format!(
                    "Mothr {} is running in the background with {} working. This version can't talk to it. Restarting it stops those chats; they can be resumed.",
                    info.version,
                    if info.live_chats == 1 { "1 chat".to_string() } else { format!("{} chats", info.live_chats) }
                ),
            ),
            StartError::Failed(e) => ("Mothr can't reach its background hub".to_string(), format!("{e}.")),
        };
        let restart = matches!(self.error, StartError::NeedsRestart(_));
        v_flex()
            .size_full()
            .bg(pal.bg)
            .text_color(pal.text)
            .child(TitleBar::new())
            .child(
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(sz(14.))
                    .px(sz(32.))
                    .child(div().text_size(sz(tokens::text::LG)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().max_w(sz(520.)).text_center().text_size(sz(tokens::text::BASE)).text_color(pal.text_muted).child(detail))
                    .child(
                        h_flex()
                            .gap(sz(8.))
                            .child(if restart {
                                Button::new("hub-restart").primary().label("Restart the hub").disabled(self.busy).on_click(cx.listener(|this, _, _, cx| this.connect(true, cx)))
                            } else {
                                Button::new("hub-retry").primary().label("Try again").disabled(self.busy).on_click(cx.listener(|this, _, _, cx| this.connect(false, cx)))
                            })
                            .child(Button::new("hub-quit").label("Quit").on_click(|_, _, cx| cx.quit()))
                            .into_any_element(),
                    ),
            )
    }
}
