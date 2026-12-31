//! Mothr's GPUI interface. What the phone app and the web app show too comes from `mothr-ui`.

pub use mothr_ui::{changes, commit_ref, diff, github, kit, lightbox, menus, options, pr, prompt_editor, tokens, usage, worktree};

pub mod accounts;
pub mod agent_map;
pub mod artifact;
pub mod chat;
pub mod clip;
pub mod commands;
pub mod computers;
pub mod design;
pub mod detached;
pub mod folder;
pub mod git_graph;
pub mod home;
pub mod host;
pub mod hub_gate;
pub mod palette;
pub mod panes;
pub mod picker;
pub mod projects;
pub mod remote;
pub mod resume;
pub mod settings;
pub mod shell;
pub mod sidebar;
pub mod skills;
pub mod split;
pub mod terminal;
pub mod theme;
pub mod web_pane;
pub mod workspace;
pub mod workspaces;

pub fn init(cx: &mut gpui_kit::App) {
    picker::init(cx);
    resume::init(cx);
    split::init(cx);
    git_graph::init(cx);
    projects::init(cx);
    palette::init(cx);
}
