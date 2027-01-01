//! The browser as the app's [`Platform`]: storage, the clipboard, files, Back, and web pages in a
//! frame over the app.
//!
//! Everything has to work on a plain `http://` page, where browsers leave out the clipboard and
//! share APIs: those are asked for by name, with a way without them.

use futures::channel::oneshot;
use gpui_kit::{App, ClipboardItem};
use js_sys::{Array, Function, Object, Reflect, Uint8Array};
use mothr_core::NotifyStyle;
use mothr_pocket::platform::{DeviceEvent, File, Insets, Kind, Notifications, Platform, Reply, send};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Document, HtmlElement, HtmlInputElement, HtmlTextAreaElement};

const STATE: &str = "mothr.app";

#[wasm_bindgen(module = "/push.js")]
extern "C" {
    fn push_start(prefs: &str, open: &Closure<dyn FnMut(String)>, change: &Closure<dyn FnMut()>);
    fn push_state() -> String;
    #[wasm_bindgen(catch)]
    async fn push_on(prefs: &str) -> Result<(), JsValue>;
    #[wasm_bindgen(catch)]
    async fn push_off() -> Result<(), JsValue>;
    #[wasm_bindgen(catch)]
    async fn push_prefs(prefs: &str) -> Result<(), JsValue>;
    #[wasm_bindgen(catch)]
    async fn push_test() -> Result<(), JsValue>;
}

/// What to notify about, as the app saved it: the hub decides what it sends this browser.
fn notify_prefs(state: Option<&str>) -> String {
    let saved: Option<serde_json::Value> = state.and_then(|s| serde_json::from_str(s).ok());
    saved.and_then(|s| Some(s.get("notifications")?.to_string())).unwrap_or_else(|| "{}".into())
}

/// Wait for something the user asked for, and say so when it fails.
fn try_to(work: impl Future<Output = Result<(), JsValue>> + 'static) {
    spawn_local(async move {
        if let Err(e) = work.await {
            let why = e.dyn_ref::<js_sys::Error>().map(|e| String::from(e.message())).unwrap_or_else(|| format!("{e:?}"));
            send(DeviceEvent::Failed(format!("Notifications: {why}")));
        }
    });
}

fn open_chat(chat: String) {
    send(DeviceEvent::OpenChat { computer: String::new(), chat });
}

fn notifications() {
    // Opened by a notification (`/?chat=…`), which the address needn't keep saying.
    let query = window().location().search().unwrap_or_default();
    if let Some(chat) = query.split(['?', '&']).find_map(|kv| kv.strip_prefix("chat=")) {
        open_chat(chat.to_string());
        if let Ok(history) = window().history() {
            let _ = history.replace_state_with_url(&JsValue::NULL, "", Some("/"));
        }
    }
    let open = Closure::new(open_chat);
    let change = Closure::new(|| send(DeviceEvent::Notifications));
    push_start(&notify_prefs(saved().as_deref()), &open, &change);
    open.forget();
    change.forget();
}

fn saved() -> Option<String> {
    storage()?.get_item(STATE).ok().flatten()
}

fn window() -> web_sys::Window {
    web_sys::window().expect("the app runs in a page")
}

fn document() -> Document {
    window().document().expect("the page has a document")
}

fn storage() -> Option<web_sys::Storage> {
    // Refused when the user turned storage off.
    window().local_storage().ok().flatten()
}

fn get(of: &JsValue, name: &str) -> Option<JsValue> {
    Reflect::get(of, &name.into()).ok().filter(|v| !v.is_undefined() && !v.is_null())
}

fn matches(query: &str) -> bool {
    window().match_media(query).ok().flatten().is_some_and(|m| m.matches())
}

fn element<T: JsCast>(tag: &str) -> Option<T> {
    document().create_element(tag).ok()?.dyn_into().ok()
}

fn on<E: JsCast + 'static>(target: &web_sys::EventTarget, name: &str, hear: impl FnMut(E) + 'static) {
    let mut hear = hear;
    let f = Closure::<dyn FnMut(JsValue)>::new(move |e: JsValue| hear(e.unchecked_into()));
    if let Err(e) = target.add_event_listener_with_callback(name, f.as_ref().unchecked_ref()) {
        tracing::warn!("can't listen for {name}: {e:?}");
    }
    // The page keeps it for as long as it is open.
    f.forget();
}

/// Our own entry in the browser's history, there while Back has somewhere to go in the app.
#[derive(Default)]
struct Back {
    pushed: Cell<bool>,
    /// We took the entry off ourselves: the browser's news of it isn't the user's Back.
    ours: Cell<bool>,
}

thread_local! {
    static BACK: Back = Back::default();
}

/// Tell the app about the page from here on.
pub fn listen() {
    let w = window();
    on(&w, "popstate", |_: web_sys::Event| {
        BACK.with(|b| {
            b.pushed.set(false);
            if !b.ours.take() {
                send(DeviceEvent::Back);
            }
        });
    });
    notifications();
    insets();
    on(&w, "resize", |_: web_sys::Event| insets());
    on(&document(), "visibilitychange", |_: web_sys::Event| {
        // Browsers let a page in the background go stale, so look again when it is back. It isn't
        // told when it leaves: a tab may stay open beside others and keep up.
        if !document().hidden() {
            send(DeviceEvent::Resumed);
        }
    });
    on(&w, "focus", |_: web_sys::Event| send(DeviceEvent::Watched));
}

/// How far the notch and the home bar reach in, which only CSS knows.
fn insets() {
    let Some(probe) = element::<HtmlElement>("div") else { return };
    let css = "position:fixed;visibility:hidden;width:0;height:0;padding:env(safe-area-inset-top,0px) env(safe-area-inset-right,0px) env(safe-area-inset-bottom,0px) env(safe-area-inset-left,0px)";
    let _ = probe.set_attribute("style", css);
    let Some(body) = document().body() else { return };
    let _ = body.append_child(&probe);
    if let Ok(Some(style)) = window().get_computed_style(&probe) {
        let edge = |name: &str| style.get_property_value(&format!("padding-{name}")).ok().and_then(|v| v.trim_end_matches("px").parse().ok()).unwrap_or(0.);
        send(DeviceEvent::Insets(Insets { top: edge("top"), right: edge("right"), bottom: edge("bottom"), left: edge("left"), keyboard: 0. }));
    }
    probe.remove();
}

fn blob_url(file: &File) -> Option<String> {
    let parts = Array::of1(&Uint8Array::from(file.bytes.as_slice()));
    let options = web_sys::BlobPropertyBag::new();
    options.set_type(&file.mime);
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options).ok()?;
    web_sys::Url::create_object_url_with_blob(&blob).ok()
}

/// Copying the old way, for pages without `navigator.clipboard`: a hidden text field, selected.
fn copy_by_hand(text: &str) -> bool {
    let copy = || -> Option<bool> {
        let doc = document();
        let before = doc.active_element();
        let area: HtmlTextAreaElement = element("textarea")?;
        area.set_value(text);
        area.set_attribute("style", "position:fixed;top:0;left:0;opacity:0").ok()?;
        doc.body()?.append_child(&area).ok()?;
        area.select();
        let command: Function = get(&doc, "execCommand")?.dyn_into().ok()?;
        let done = command.call1(&doc, &"copy".into()).ok()?.as_bool();
        area.remove();
        // The keyboard goes back to whoever had it.
        if let Some(e) = before.and_then(|e| e.dyn_into::<HtmlElement>().ok()) {
            let _ = e.focus();
        }
        done
    };
    copy().unwrap_or(false)
}

#[derive(Default)]
pub struct Browser {
    waiting: Cell<usize>,
}

impl Platform for Browser {
    fn kind(&self) -> Kind {
        Kind::Web
    }

    fn touch(&self) -> bool {
        matches("(pointer: coarse)")
    }

    fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").into()
    }

    /// As the service worker sees it: what isn't watched is notified about.
    fn watched(&self) -> bool {
        !document().hidden() && document().has_focus().unwrap_or(true)
    }

    fn load(&self) -> Option<String> {
        saved()
    }

    fn save(&self, state: &str) {
        let prefs = notify_prefs(Some(state));
        if prefs != notify_prefs(saved().as_deref()) {
            try_to(async move { push_prefs(&prefs).await });
        }
        if let Some(Err(e)) = storage().map(|s| s.set_item(STATE, state)) {
            tracing::warn!("couldn't save the settings: {e:?}");
        }
    }

    fn copy(&self, text: &str, cx: &mut App) {
        // What a paste inside the app reads.
        cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
        if get(&window().navigator(), "clipboard").is_some() {
            let done = window().navigator().clipboard().write_text(text);
            let text = text.to_string();
            spawn_local(async move {
                if JsFuture::from(done).await.is_err() {
                    copy_by_hand(&text);
                }
            });
        } else {
            copy_by_hand(text);
        }
    }

    fn open_url(&self, url: &str, _: &mut App) {
        let _ = window().open_with_url_and_target_and_features(url, "_blank", "noopener,noreferrer");
    }

    fn share_text(&self, text: &str) {
        let nav = window().navigator();
        if let Some(share) = get(&nav, "share").and_then(|f| f.dyn_into::<Function>().ok()) {
            let what = Object::new();
            let _ = Reflect::set(&what, &"text".into(), &text.into());
            if share.call1(&nav, &what).is_ok() {
                return;
            }
        }
        copy_by_hand(text);
    }

    fn share_file(&self, file: File) {
        let nav = window().navigator();
        let shared = || -> Option<()> {
            let options = web_sys::FilePropertyBag::new();
            options.set_type(&file.mime);
            let it = web_sys::File::new_with_u8_array_sequence_and_options(&Array::of1(&Uint8Array::from(file.bytes.as_slice())), &file.name, &options).ok()?;
            let what = Object::new();
            Reflect::set(&what, &"files".into(), &Array::of1(&it)).ok()?;
            let can: Function = get(&nav, "canShare")?.dyn_into().ok()?;
            can.call1(&nav, &what).ok()?.as_bool().filter(|can| *can)?;
            let share: Function = get(&nav, "share")?.dyn_into().ok()?;
            share.call1(&nav, &what).ok().map(|_| ())
        };
        if shared().is_none() {
            self.save_file(file);
        }
    }

    fn save_file(&self, file: File) {
        let Some(url) = blob_url(&file) else { return };
        if let Some(a) = element::<web_sys::HtmlAnchorElement>("a") {
            a.set_href(&url);
            a.set_download(&file.name);
            a.click();
        }
        // The download has started by then.
        let done = Closure::once_into_js(move || {
            let _ = web_sys::Url::revoke_object_url(&url);
        });
        let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(done.unchecked_ref(), 30_000);
    }

    fn show_page(&self, title: &str, file: File) {
        // Only what has no address of its own comes here: see `show_served`.
        if let Some(url) = blob_url(&file) {
            frame(title, &url);
        }
    }

    fn show_served(&self, title: &str, route: &str) -> bool {
        // The hub sends it with a policy of its own that keeps its scripts away from this page.
        frame(title, route);
        true
    }

    fn scan_code(&self) -> Option<Reply<String>> {
        None
    }

    fn pick_files(&self, images_only: bool) -> Reply<Vec<File>> {
        let (tx, rx) = oneshot::channel();
        let Some(input) = element::<HtmlInputElement>("input") else { return rx };
        input.set_type("file");
        input.set_multiple(true);
        if images_only {
            input.set_accept("image/*");
        }
        let _ = input.set_attribute("style", "display:none");
        // Safari forgets an input that isn't in the page.
        if let Some(body) = document().body() {
            let _ = body.append_child(&input);
        }
        let tx = Rc::new(RefCell::new(Some(tx)));
        let (picked, tx2, gone) = (input.clone(), tx.clone(), input.clone());
        on(&input, "change", move |_: web_sys::Event| {
            let (Some(tx), Some(list)) = (tx.borrow_mut().take(), picked.files()) else { return };
            picked.remove();
            spawn_local(async move {
                let mut files = vec![];
                for f in (0..list.length()).filter_map(|i| list.get(i)) {
                    match JsFuture::from(f.array_buffer()).await {
                        Ok(bytes) => files.push(File { name: f.name(), mime: f.type_(), bytes: Uint8Array::new(&bytes).to_vec() }),
                        Err(e) => tracing::warn!("couldn't read {}: {e:?}", f.name()),
                    }
                }
                let _ = tx.send(files);
            });
        });
        on(&input, "cancel", move |_: web_sys::Event| {
            tx2.borrow_mut().take();
            gone.remove();
        });
        input.click();
        rx
    }

    fn can_go_back(&self, on: bool) {
        BACK.with(|b| {
            let Ok(history) = window().history() else { return };
            if on && !b.pushed.get() {
                b.pushed.set(history.push_state_with_url(&JsValue::NULL, "", None).is_ok());
            } else if !on && b.pushed.get() && !b.ours.get() {
                b.ours.set(true);
                let _ = history.back();
            }
        });
    }

    fn notifications(&self) -> Notifications {
        match push_state().as_str() {
            "on" => Notifications::On,
            "off" => Notifications::Off,
            "blocked" => Notifications::Blocked,
            "insecure" => Notifications::Unavailable(
                "Browsers only show notifications for pages opened over https, and this one isn't. Open Mothr through a Dev Tunnel (on your computer: Settings → Remote), or use the phone app.",
            ),
            "install" => Notifications::Unavailable("On an iPhone or iPad, add Mothr to your home screen first (Share → Add to Home Screen) and open it from there."),
            _ => Notifications::Unavailable("This browser doesn't support notifications from web pages."),
        }
    }

    fn ask_notifications(&self) {
        let prefs = notify_prefs(saved().as_deref());
        try_to(async move { push_on(&prefs).await });
    }

    fn stop_notifications(&self) {
        try_to(push_off());
    }

    fn try_notification(&self, _: NotifyStyle) {
        try_to(push_test());
    }

    fn waiting(&self, chats: usize) {
        if self.waiting.replace(chats) != chats {
            document().set_title(&if chats > 0 { format!("({chats}) Mothr") } else { "Mothr".into() });
        }
    }
}

/// A page over the whole app, with its name and a way back. Escape works too while the app has the
/// keyboard.
fn frame(title: &str, url: &str) {
    let show = || -> Option<()> {
        let doc = document();
        let cover: HtmlElement = element("div")?;
        cover.set_class_name("page");
        let bar: HtmlElement = element("div")?;
        let name: HtmlElement = element("span")?;
        name.set_text_content(Some(title));
        let close: HtmlElement = element("button")?;
        close.set_text_content(Some("Close"));
        let page: web_sys::HtmlIFrameElement = element("iframe")?;
        page.set_attribute("referrerpolicy", "no-referrer").ok()?;
        page.set_src(url);
        bar.append_child(&name).ok()?;
        bar.append_child(&close).ok()?;
        cover.append_child(&bar).ok()?;
        cover.append_child(&page).ok()?;
        doc.body()?.append_child(&cover).ok()?;
        let gone = cover.clone();
        on(&close, "click", move |_: web_sys::Event| gone.remove());
        let gone = cover.clone();
        on(&cover, "keydown", move |e: web_sys::KeyboardEvent| {
            if e.key() == "Escape" {
                gone.remove();
            }
        });
        let _ = close.focus();
        Some(())
    };
    if show().is_none() {
        tracing::warn!("couldn't show {title}");
    }
}
