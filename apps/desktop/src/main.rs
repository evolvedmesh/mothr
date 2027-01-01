//! Mothr — a native manager for coding-agent chats.

// A GUI app on Windows: no console window behind it. Debug builds keep the console for logs.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod alerts;
mod presence;
mod computers;
mod hub_link;
mod remote;
mod repo;
mod screen;
mod store;
mod terminal_link;
mod system_notes;
mod ui;
mod update;
mod webview;

use gpui_kit::component::TitleBar;
use gpui_kit::*;
use mothr_core::Settings;

actions!(
    mothr,
    [NewChat, NewDesign, NewGeneralChat, ResumeChat, ToggleTerminal, OpenProjectPalette, OpenProjects, OpenWorkspaces, NextWorkspace, PrevWorkspace, ToggleSidebar, OpenSettings, FocusComposer, GoBack, GoForward, SplitChat, ClosePane, DetachChat, NextPane, PrevPane, Quit]
);

/// Switch to the workspace at this position (0-based), like a browser's tab shortcuts.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = mothr, no_json)]
pub struct SwitchWorkspace(pub usize);

#[cfg(target_os = "macos")]
macro_rules! k {
    ($k:literal) => {
        concat!("cmd-", $k)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! k {
    ($k:literal) => {
        concat!("ctrl-", $k)
    };
}

fn main() {
    // Screen sharing's own processes (see `screen.rs` and `mothr_screen::host`): another
    // computer's screen in a window, one stream of this screen (the hub starts it), or asking
    // the desktop portal once. They log to stderr and never start the app.
    if let Some(arg) = std::env::args().nth(1)
        && [mothr_screen::VIEW_ARG, mothr_screen::SERVE_ARG, mothr_screen::PREPARE_ARG].contains(&arg.as_str())
    {
        let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "mothr=info,warn".into());
        tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(std::io::stderr).init();
        if let Err(e) = screen::run_helper(&arg) {
            eprintln!("{e:#}");
            std::process::exit(1);
        }
        return;
    }
    update::wait_for_previous();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "mothr=info,warn".into()),
        )
        .init();

    mothr_core::config::migrate_legacy_dirs();

    // Agents, networking and file IO run on tokio; GPUI owns the main thread.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .thread_name("mothr-rt")
        .enable_all()
        .build()
        .expect("tokio runtime");
    let rt_handle = runtime.handle().clone();
    // The chats live in the background hub, which this finds or starts. If that fails the
    // window says so, and offers to try again.
    let options = hub_link::options();
    let linked = runtime.block_on(hub_link::connect(rt_handle.clone(), options.clone(), false));
    // The hub's settings are the ones that count; the file is what's left when there is no hub.
    let settings = linked.as_ref().map(|l| l.hub.settings()).unwrap_or_else(|_| Settings::load());

    gpui_kit::application()
        .with_assets(mothr_ui::assets::Assets)
        .run(move |cx| {
            // Windows shows no notifications of an app without one.
            cx.set_app_identity("dev.mothr.Mothr", "Mothr");
            gpui_kit::init(cx);
            cx.bind_keys([
                KeyBinding::new(k!("n"), NewChat, None),
                KeyBinding::new(k!("shift-n"), NewDesign, None),
                KeyBinding::new(k!("shift-g"), NewGeneralChat, None),
                KeyBinding::new(k!("shift-r"), ResumeChat, None),
                // The terminal, as in VS Code: Ctrl+` (Ctrl+~ too).
                KeyBinding::new("ctrl-`", ToggleTerminal, None),
                KeyBinding::new("ctrl-~", ToggleTerminal, None),
                KeyBinding::new("ctrl-shift-`", ToggleTerminal, None),
                // The command palette, as in VS Code.
                KeyBinding::new("f1", ui::palette::ShowCommands, None),
                KeyBinding::new(k!("shift-p"), ui::palette::ShowCommands, None),
                // The last binding of an action is the one shown for it.
                KeyBinding::new(k!("k"), OpenProjectPalette, None),
                KeyBinding::new(k!("p"), OpenProjectPalette, None),
                KeyBinding::new(k!("shift-o"), OpenProjects, None),
                KeyBinding::new(k!("b"), ToggleSidebar, None),
                KeyBinding::new(k!(","), OpenSettings, None),
                KeyBinding::new(k!("l"), FocusComposer, None),
                KeyBinding::new(k!("q"), Quit, None),
                // Workspaces: step through them, or jump straight to one by its number.
                KeyBinding::new(k!("alt-right"), NextWorkspace, None),
                KeyBinding::new(k!("alt-left"), PrevWorkspace, None),
                KeyBinding::new(k!("shift-w"), OpenWorkspaces, None),
                KeyBinding::new(k!("1"), SwitchWorkspace(0), None),
                KeyBinding::new(k!("2"), SwitchWorkspace(1), None),
                KeyBinding::new(k!("3"), SwitchWorkspace(2), None),
                KeyBinding::new(k!("4"), SwitchWorkspace(3), None),
                KeyBinding::new(k!("5"), SwitchWorkspace(4), None),
                KeyBinding::new(k!("6"), SwitchWorkspace(5), None),
                KeyBinding::new(k!("7"), SwitchWorkspace(6), None),
                KeyBinding::new(k!("8"), SwitchWorkspace(7), None),
                KeyBinding::new(k!("9"), SwitchWorkspace(8), None),
                KeyBinding::new(k!("0"), SwitchWorkspace(9), None),
                // Chats side by side: open one beside, close a pane, move a chat to its own
                // window, and step through the panes with Ctrl+] / Ctrl+[ (⌘⌥] / ⌘⌥[ on macOS,
                // where ⌘] / ⌘[ are forward and back).
                KeyBinding::new(k!("\\"), SplitChat, None),
                KeyBinding::new(k!("alt-w"), ClosePane, None),
                KeyBinding::new(k!("alt-o"), DetachChat, None),
                #[cfg(target_os = "macos")]
                KeyBinding::new("cmd-alt-]", NextPane, None),
                #[cfg(target_os = "macos")]
                KeyBinding::new("cmd-alt-[", PrevPane, None),
                #[cfg(not(target_os = "macos"))]
                KeyBinding::new("ctrl-]", NextPane, None),
                #[cfg(not(target_os = "macos"))]
                KeyBinding::new("ctrl-[", PrevPane, None),
                // Back/forward through the places visited (the mouse's side buttons do the same).
                #[cfg(target_os = "macos")]
                KeyBinding::new("cmd-[", GoBack, None),
                #[cfg(target_os = "macos")]
                KeyBinding::new("cmd-]", GoForward, None),
                #[cfg(not(target_os = "macos"))]
                KeyBinding::new("alt-left", GoBack, None),
                #[cfg(not(target_os = "macos"))]
                KeyBinding::new("alt-right", GoForward, None),
            ]);
            cx.on_action(|_: &Quit, cx| cx.quit());

            ui::tokens::set_scale(settings.ui_scale);
            ui::tokens::set_appearance(settings.appearance.clone());
            ui::theme::load_fonts(cx);
            ui::theme::apply_mode(ui::theme::resolve(settings.theme, None), None, cx);
            ui::init(cx);

            match linked {
                Ok(linked) => open_workspace(cx, rt_handle.clone(), linked),
                Err(e) => open_gate(cx, rt_handle.clone(), options, e),
            }
            cx.activate(true);
        });
    drop(runtime);
}

fn window_options(cx: &mut App) -> WindowOptions {
    let mut size = size(px(1360.), px(880.));
    if let Some(d) = cx.primary_display() {
        size.width = size.width.min(d.bounds().size.width * 0.9);
        size.height = size.height.min(d.bounds().size.height * 0.9);
    }
    let bounds = Bounds::centered(None, size, cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(gpui_kit::size(px(760.), px(520.))),
        app_id: Some("dev.mothr.Mothr".into()),
        #[cfg(target_os = "linux")]
        window_decorations: Some(WindowDecorations::Client),
        ..TitleBar::window_options()
    }
}

/// The app, once the hub is there.
fn open_workspace(cx: &mut App, rt: tokio::runtime::Handle, linked: hub_link::Linked) {
    let hub = linked.hub.clone();
    // Quitting from a terminal (Ctrl+C) or being asked to by the system leaves the hub as the
    // setting says, as quitting does.
    {
        let hub = hub.clone();
        rt.spawn(async move {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{SignalKind, signal};
                let (Ok(mut term), Ok(mut int)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) else { return };
                tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
            }
            #[cfg(not(unix))]
            let _ = tokio::signal::ctrl_c().await;
            let _ = tokio::task::spawn_blocking(move || hub.quit(hub.settings().keep_chats_running)).await;
            std::process::exit(0);
        });
    }
    let updater = cx.new(|cx| update::Updater::new(rt.clone(), hub.clone(), cx));
    let options = window_options(cx);
    gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title("Mothr");
        cx.new(|cx| ui::shell::Shell::new(rt, linked, updater, window, cx))
    })
    .expect("failed to open the Mothr window");
}

/// A window that says why there is no hub, and opens the app once there is one.
fn open_gate(cx: &mut App, rt: tokio::runtime::Handle, options: mothr_client::local::Options, error: mothr_client::local::StartError) {
    let window_options = window_options(cx);
    gpui_kit::open_window(window_options, cx, move |window, cx| {
        window.set_window_title("Mothr");
        let gate = cx.new(|_| ui::hub_gate::HubGate::new(error, options, rt.clone()));
        window
            .subscribe(&gate, cx, move |_, event: &ui::hub_gate::GateEvent, window, cx| {
                let ui::hub_gate::GateEvent::Connected(linked) = event;
                if let Some(linked) = linked.lock().take() {
                    open_workspace(cx, rt.clone(), linked);
                    window.remove_window();
                }
            })
            .detach();
        gate
    })
    .expect("failed to open the Mothr window");
}
