//! Mothr's GPUI interface.

pub mod accounts;
pub mod agent_map;
pub mod artifact;
pub mod changes;
pub mod chat;
pub mod clip;
pub mod commit_ref;
pub mod computers;
pub mod design;
pub mod detached;
pub mod diff;
pub mod folder;
pub mod git_graph;
pub mod github;
pub mod pr;
pub mod home;
pub mod hub_gate;
pub mod kit;
pub mod lightbox;
pub mod menus;
pub mod options;
pub mod palette;
pub mod picker;
pub mod projects;
pub mod prompt_editor;
pub mod remote;
pub mod resume;
pub mod settings;
pub mod shell;
pub mod sidebar;
pub mod skills;
pub mod split;
pub mod terminal;
pub mod theme;
pub mod tokens;
pub mod web_pane;
pub mod usage;
pub mod workspace;
pub mod workspaces;
pub mod worktree;

pub fn init(cx: &mut gpui_kit::App) {
    picker::init(cx);
    resume::init(cx);
    split::init(cx);
    git_graph::init(cx);
    projects::init(cx);
    palette::init(cx);
}
