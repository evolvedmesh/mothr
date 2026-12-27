//! The command palette (Ctrl+Shift+P): everything Mothr can do, by name. It behaves like VS
//! Code's: the same prefixes in one box, the same matching, order and keys (`search.rs`).
//!
//! What it lists comes from the views themselves: each has a `commands` module next to it that
//! adds what can be done there right now ([`Commands`]). A new button or shortcut in a view is a
//! new command in its module. A window that can show the palette is a [`Host`].

mod history;
mod search;
mod view;

pub use view::Palette;

use crate::store::Store;
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;
use history::History;
use mothr_core::AppCommand;
use std::collections::HashMap;
use std::rc::Rc;
use view::{Close, PaletteEvent};

actions!(
    palette,
    [
        /// Open the command palette.
        ShowCommands
    ]
);

/// What each prefix in the box lists, and what `?` says about it.
pub const PREFIXES: [(&str, &str); 5] = [
    ("", "Go to a Chat"),
    (">", "Show and Run Commands"),
    ("@", "Search Settings"),
    ("#", "Go to a Repo"),
    ("?", "Show What You Can Type Here"),
];

pub type Run = Rc<dyn Fn(&mut Window, &mut App)>;
type MakePick = Rc<dyn Fn(&mut Window, &mut App) -> Pick>;
type Answer = Rc<dyn Fn(String, &mut Window, &mut App)>;
/// Finds what a text asks for.
pub type Search = Rc<dyn Fn(&str, &mut App) -> Commands>;

/// What choosing a command does.
#[derive(Clone)]
pub enum Act {
    Run(Run),
    /// Asks which one, in the same box.
    Pick(MakePick),
    /// Asks for a text, in the same box.
    Ask(Rc<Ask>),
    /// Puts this in the box.
    Type(&'static str),
}

/// A second list, in place of the commands.
pub struct Pick {
    pub placeholder: SharedString,
    pub items: Vec<Command>,
    /// Puts back what moving through the list previewed.
    pub revert: Option<Run>,
}

/// A text the palette asks for.
pub struct Ask {
    /// "Name of the workspace"
    pub prompt: SharedString,
    pub value: String,
    /// Why the text can't be used, if it can't.
    pub check: fn(&str) -> Option<&'static str>,
    pub done: Answer,
}

#[derive(Clone)]
enum Keys {
    /// Whatever is bound to it.
    Action(Rc<dyn Action>),
    /// A shortcut a view handles by itself.
    Stroke(Keystroke),
}

/// One thing to do, or one item of a [`Pick`].
#[derive(Clone)]
pub struct Command {
    id: String,
    category: &'static str,
    title: String,
    aliases: Vec<String>,
    /// Said next to it, quietly.
    detail: String,
    /// More words that describe it, only to find it by.
    about: String,
    icon: Option<&'static str>,
    keys: Option<Keys>,
    /// The value in use now.
    on: bool,
    act: Act,
    /// What Ctrl+Enter does instead: open it beside.
    beside: Option<Run>,
    preview: Option<Run>,
}

impl Command {
    fn new(category: &'static str, title: String, act: Act) -> Self {
        let id = format!("{category}.{title}").to_lowercase().replace([' ', '…'], "");
        Self { id, category, title, aliases: vec![], detail: String::new(), about: String::new(), icon: None, keys: None, on: false, act, beside: None, preview: None }
    }

    /// "Chat: New Chat"
    fn label(&self) -> String {
        if self.category.is_empty() { self.title.clone() } else { format!("{}: {}", self.category, self.title) }
    }

    /// Names it for the history, for a title that changes with what it does ("Pin", "Unpin").
    pub fn id(&mut self, id: impl Into<String>) -> &mut Self {
        self.id = id.into();
        self
    }

    /// Another name it goes by.
    pub fn alias(&mut self, name: impl Into<String>) -> &mut Self {
        self.aliases.push(name.into());
        self
    }

    pub fn detail(&mut self, text: impl Into<String>) -> &mut Self {
        self.detail = text.into();
        self
    }

    pub fn about(&mut self, text: impl Into<String>) -> &mut Self {
        self.about = text.into();
        self
    }

    pub fn icon(&mut self, name: &'static str) -> &mut Self {
        self.icon = Some(name);
        self
    }

    /// Shows the shortcut bound to `action`.
    pub fn action(&mut self, action: impl Action) -> &mut Self {
        self.keys = Some(Keys::Action(Rc::new(action)));
        self
    }

    /// Shows a shortcut that is not a key binding ("ctrl-enter"; "secondary" is Ctrl, or ⌘ on macOS).
    pub fn keys(&mut self, stroke: &str) -> &mut Self {
        let os = if cfg!(target_os = "macos") { OperatingSystem::Mac } else { OperatingSystem::Linux };
        self.keys = Keystroke::parse_with_os(stroke, os).ok().map(Keys::Stroke);
        self
    }

    pub fn on(&mut self, on: bool) -> &mut Self {
        self.on = on;
        self
    }

    pub fn beside(&mut self, run: impl Fn(&mut Window, &mut App) + 'static) -> &mut Self {
        self.beside = Some(Rc::new(run));
        self
    }

    /// Shows what choosing it would look like, while it is the one selected.
    pub fn preview(&mut self, run: impl Fn(&mut Window, &mut App) + 'static) -> &mut Self {
        self.preview = Some(Rc::new(run));
        self
    }
}

/// The commands being gathered. Titles are in Title Case, start with a verb, and end in "…" when
/// choosing one asks for something more.
#[derive(Default)]
pub struct Commands(Vec<Command>);

impl Commands {
    fn push(&mut self, command: Command) -> &mut Command {
        self.0.push(command);
        self.0.last_mut().expect("just pushed")
    }

    pub fn add(&mut self, category: &'static str, title: impl Into<String>, run: impl Fn(&mut Window, &mut App) + 'static) -> &mut Command {
        self.push(Command::new(category, title.into(), Act::Run(Rc::new(run))))
    }

    /// Something `view` does. Nothing happens once the view is gone.
    pub fn on<T: 'static>(&mut self, view: &Entity<T>, category: &'static str, title: impl Into<String>, run: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static) -> &mut Command {
        let view = view.downgrade();
        self.add(category, title, move |window, cx| {
            view.update(cx, |v, cx| run(v, window, cx)).ok();
        })
    }

    /// An item of a list `view` offers.
    pub fn item<T: 'static>(&mut self, view: &Entity<T>, title: impl Into<String>, run: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static) -> &mut Command {
        self.on(view, "", title, run)
    }

    /// A command that asks which one. `build` runs when it is chosen.
    pub fn pick(&mut self, category: &'static str, title: impl Into<String>, placeholder: impl Into<SharedString>, build: impl Fn(&mut Commands, &mut Window, &mut App) + 'static) -> &mut Command {
        self.pick_with(category, title, placeholder, build, None)
    }

    /// Like [`Self::pick`], for a list that previews: `revert` puts back what was there.
    pub fn pick_with(
        &mut self,
        category: &'static str,
        title: impl Into<String>,
        placeholder: impl Into<SharedString>,
        build: impl Fn(&mut Commands, &mut Window, &mut App) + 'static,
        revert: Option<Run>,
    ) -> &mut Command {
        let placeholder = placeholder.into();
        let act = Act::Pick(Rc::new(move |window, cx| {
            let mut items = Commands::default();
            build(&mut items, window, cx);
            Pick { placeholder: placeholder.clone(), items: items.0, revert: revert.clone() }
        }));
        self.push(Command::new(category, title.into(), act))
    }

    /// A command that asks for a text, starting from `value`.
    pub fn ask(
        &mut self,
        category: &'static str,
        title: impl Into<String>,
        prompt: impl Into<SharedString>,
        value: impl Into<String>,
        check: fn(&str) -> Option<&'static str>,
        done: impl Fn(String, &mut Window, &mut App) + 'static,
    ) -> &mut Command {
        self.push(Command::new(category, title.into(), Act::Ask(Rc::new(Ask { prompt: prompt.into(), value: value.into(), check, done: Rc::new(done) }))))
    }
}

impl Commands {
    /// Something the hub does.
    pub fn send(&mut self, store: &Entity<Store>, category: &'static str, title: impl Into<String>, command: AppCommand) -> &mut Command {
        let store = store.downgrade();
        self.add(category, title, move |window, cx| {
            store
                .update(cx, |s, cx| {
                    s.dispatch(command.clone(), window, cx);
                })
                .ok();
        })
    }

    /// A page on the web.
    pub fn link(&mut self, category: &'static str, title: impl Into<String>, url: impl Into<String>) -> &mut Command {
        let url = url.into();
        self.add(category, title, move |_, cx| cx.open_url(&url))
    }

    /// Something to put on the clipboard.
    pub fn copy(&mut self, category: &'static str, title: impl Into<String>, text: impl Into<String>) -> &mut Command {
        let text = text.into();
        self.add(category, title, move |window, cx| super::menus::copy_text(text.clone(), window, cx))
    }

    /// A setting that is on or off. The title says what choosing it does now; it is found by
    /// "enable", "disable" and "toggle" too. `name` reads after "Turn on".
    pub fn toggle(&mut self, id: &'static str, name: &str, on: bool, set: impl Fn(bool, &mut Window, &mut App) + 'static) -> &mut Command {
        let (does, other, also, not) = if on { ("Turn Off", "turn on", "Disable", "enable show") } else { ("Turn On", "turn off", "Enable", "disable hide") };
        self.add("Settings", format!("{does} {name}"), move |window, cx| set(!on, window, cx))
            .id(id)
            .alias(format!("{also} {name}"))
            .alias(format!("Toggle {name}"))
            .about(format!("{other} {not}"))
            .detail(if on { "On" } else { "Off" })
    }

    /// A setting with a few values: it asks which one, starting from the one in use.
    /// `choices` are what to call them, a word about each, and the values.
    pub fn choose<T: Clone + PartialEq + 'static>(&mut self, id: &'static str, title: &str, choices: Vec<(String, String, T)>, current: &T, set: impl Fn(T, &mut Window, &mut App) + 'static) -> &mut Command {
        let (set, current) = (Rc::new(set), current.clone());
        let now = choices.iter().find(|c| c.2 == current).map(|c| c.0.clone()).unwrap_or_default();
        let about = choices.iter().map(|c| c.0.as_str()).collect::<Vec<_>>().join(" ");
        self.pick("Settings", format!("{title}…"), title.to_string(), move |out, _, _| {
            for (name, detail, value) in choices.clone() {
                let (set, on) = (set.clone(), value == current);
                out.add("", name, move |window, cx| set(value.clone(), window, cx)).detail(detail).on(on);
            }
        })
        .id(id)
        .detail(now)
        .about(about)
    }
}

/// For [`Commands::ask`]: any text but an empty one.
pub fn not_empty(text: &str) -> Option<&'static str> {
    text.trim().is_empty().then_some("Type something first")
}

/// For [`Commands::ask`]: any text.
pub fn anything(_: &str) -> Option<&'static str> {
    None
}

/// What the palette lists, gathered as it opens.
#[derive(Default)]
pub struct Sources {
    pub commands: Commands,
    /// Every chat, the most recent first.
    pub chats: Commands,
    pub repos: Option<Search>,
}

/// The palette open in a window.
pub struct Open {
    palette: Entity<Palette>,
    /// Where the keyboard was, to put it back.
    back: Option<FocusHandle>,
    _sub: Subscription,
}

impl Open {
    /// Over the top of the window, in the middle.
    pub fn element(&self) -> AnyElement {
        let top = div().absolute().top(super::tokens::sz(6.)).left_0().w_full().flex().justify_center().child(self.palette.clone());
        deferred(top).with_priority(gpui_kit::base::POPUP_PRIORITY).into_any_element()
    }
}

/// The root view of a window with a palette. It draws [`Open::element`] over itself.
pub trait Host: Sized + 'static {
    fn palette(&mut self) -> &mut Option<Open>;
    fn sources(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Sources;
}

type Show = Rc<dyn Fn(&str, &mut Window, &mut App) -> bool>;

/// The windows that have a palette, and the commands used last.
#[derive(Default)]
struct Palettes {
    windows: HashMap<WindowId, Show>,
    history: Option<History>,
}

impl Global for Palettes {}

pub fn init(cx: &mut App) {
    cx.set_global(Palettes::default());
    view::init(cx);
    // Not a listener of the window's root: it works wherever the keyboard is, even nowhere.
    cx.on_action(|_: &ShowCommands, cx| {
        cx.defer(|cx| {
            let known = &cx.global::<Palettes>().windows;
            let window = cx.active_window().filter(|w| known.contains_key(&w.window_id())).or_else(|| match &cx.windows()[..] {
                [only] => Some(*only),
                _ => None,
            });
            if let Some(window) = window {
                let _ = window.update(cx, |_, window, cx| show(">", window, cx));
            }
        })
    });
}

/// Give this window a palette, listing what `host` has.
pub fn register<H: Host>(host: &Entity<H>, window: &Window, cx: &mut App) {
    let host = host.downgrade();
    let show: Show = Rc::new(move |text, window, cx| host.update(cx, |host, cx| open(host, text, window, cx)).is_ok());
    cx.global_mut::<Palettes>().windows.insert(window.window_handle().window_id(), show);
}

/// Open the palette of `window` with `text` in its box: a prefix, and what to search for.
pub fn show(text: &str, window: &mut Window, cx: &mut App) {
    // A dialog waits for its answer first.
    if window.has_active_dialog(cx) {
        return;
    }
    let id = window.window_handle().window_id();
    let Some(show) = cx.global::<Palettes>().windows.get(&id).cloned() else { return };
    if !show(text, window, cx) {
        cx.global_mut::<Palettes>().windows.remove(&id);
    }
}

fn history(cx: &mut App) -> &mut History {
    cx.global_mut::<Palettes>().history.get_or_insert_with(History::load)
}

fn open<H: Host>(host: &mut H, text: &str, window: &mut Window, cx: &mut Context<H>) {
    if let Some(open) = host.palette() {
        let palette = open.palette.clone();
        // Already searching this way: the text stays, selected, to type over or keep.
        if palette.update(cx, |p, cx| p.again(text, window, cx)) {
            return;
        }
        palette.update(cx, |p, cx| p.revert(window, cx));
    }
    let back = match host.palette().take() {
        Some(open) => open.back,
        None => window.focused(cx),
    };
    let sources = host.sources(window, cx);
    let palette = cx.new(|cx| Palette::new(sources, text, window, cx));
    let sub = cx.subscribe_in(&palette, window, |host, _, ev: &PaletteEvent, window, cx| {
        let PaletteEvent::Close(close) = ev;
        let Some(open) = host.palette().take() else { return };
        cx.notify();
        // The keyboard goes back first, so a command acts where it was.
        if !matches!(close, Close::Left)
            && let Some(back) = &open.back
        {
            window.focus(back, cx);
        }
        if let Close::Run(run) = close {
            let run = run.clone();
            window.defer(cx, move |window, cx| run(window, cx));
        }
    });
    palette.update(cx, |p, cx| p.focus(window, cx));
    *host.palette() = Some(Open { palette, back, _sub: sub });
    cx.notify();
}

/// The palette's own commands, and the window's.
pub fn window_commands(out: &mut Commands, window: &Window, cx: &mut App) {
    out.add("", "Go to Chat…", |window, cx| show("", window, cx)).alias("Search Chats").alias("Switch Chat").alias("Open Chat");
    out.add("Settings", "Search Settings…", |window, cx| show("@", window, cx)).alias("Find Setting");
    out.add("", "Go to Repo…", |window, cx| show("#", window, cx)).alias("Open Repository").alias("Open Project");
    out.add("Help", "Show What the Palette Can Search", |window, cx| show("?", window, cx)).alias("Command Palette Help");
    if !history(cx).ids().is_empty() {
        out.add("Help", "Clear Command History", |_, cx| history(cx).clear()).detail("The “recently used” commands");
    }
    let full = window.is_fullscreen();
    out.add("Window", "Clear All Notifications", |window, cx| window.clear_notifications(cx)).alias("Dismiss Notifications");
    out.add("Window", if full { "Leave Full Screen" } else { "Enter Full Screen" }, |window, _| window.toggle_fullscreen()).id("window.fullscreen").alias("Toggle Full Screen");
    out.add("Window", "Minimize", |window, _| window.minimize_window());
    out.add("Window", "Maximize or Restore", |window, _| window.zoom_window()).alias("Zoom Window");
    out.add("Mothr", "Quit", |_, cx| cx.quit()).action(crate::Quit).alias("Exit");
}
