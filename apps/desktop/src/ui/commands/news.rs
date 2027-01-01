//! The notifications, for the command palette: each opens what it is about.

use crate::store::Store;
use crate::ui::kit::relative_time;
use crate::ui::palette::Commands;
use gpui_kit::*;
use mothr_core::*;
use mothr_ui::news;
use std::rc::Rc;

type OpenChat = Rc<dyn Fn(SessionId, &mut Window, &mut App)>;

/// `chat` is the one on screen, and `open` shows one.
pub fn commands(store: &Entity<Store>, chat: Option<SessionId>, open: impl Fn(SessionId, &mut Window, &mut App) + 'static, out: &mut Commands, cx: &App) {
    let host = crate::ui::host::host(store);
    let open: OpenChat = Rc::new(open);
    list("Show Notifications…", None, store, &open, out, cx).alias("Inbox").alias("Alerts").icon("bell");
    if let Some(id) = chat.filter(|id| !news::alerts(&host, Some(*id), cx).is_empty()) {
        list("Show This Chat's Notifications…", Some(id), store, &open, out, cx).icon("bell");
    }
    let new = news::count(&host, None, cx).new;
    if new > 0 {
        out.add("View", "Mark All Notifications Read", move |window, cx| news::see_all(&host, None, window, cx)).detail(format!("{new} new")).icon("check-check");
    }
}

fn list<'a>(title: &'static str, chat: Option<SessionId>, store: &Entity<Store>, open: &OpenChat, out: &'a mut Commands, cx: &App) -> &'a mut crate::ui::palette::Command {
    let (host, open) = (crate::ui::host::host(store), open.clone());
    let new = news::count(&host, chat, cx).new;
    let it = out.pick("View", title, "Notifications, the newest first", move |out, _, cx| {
        let waiting = host.attention(cx).into_iter().filter(|a| a.kind.is_waiting() && chat.is_none_or(|c| c == a.chat));
        for a in waiting.collect::<Vec<_>>() {
            let (open, id) = (open.clone(), a.chat);
            out.add("", a.title.clone(), move |window, cx| open(id, window, cx)).detail(join_context(&[&a.project, &a.chat_title])).icon(news::kind_icon(a.kind));
        }
        for a in news::alerts(&host, chat, cx) {
            let (host, open, page, id) = (host.clone(), open.clone(), a.page().map(String::from), a.chat);
            let (key, seen) = (a.id.clone(), a.seen);
            out.add("", a.title.clone(), move |window, cx| {
                if !seen {
                    host.dispatch(AppCommand::SeeAlerts { ids: vec![key.clone()] }, window, cx);
                }
                match (&page, id) {
                    (Some(url), _) => cx.open_url(url),
                    (None, Some(id)) => open(id, window, cx),
                    (None, None) => {}
                }
            })
            .id(format!("news.{}", a.id))
            .detail(join_context(&[if a.seen { "" } else { "New" }, &a.context, &relative_time(a.at)]))
            .icon(news::kind_icon(a.kind));
        }
    });
    if new > 0 { it.detail(format!("{new} new")) } else { it }
}
