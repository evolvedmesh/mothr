//! Shared domain model for Mothr.

pub mod agent;
pub mod artifact;
pub mod config;
pub mod diff;
pub mod draft;
pub mod files;
pub mod github;
pub mod hub;
pub mod pr;
pub mod process;
pub mod session;
pub mod skill;
pub mod slides;
pub mod steps;
pub mod terminal;
pub mod usage;
pub mod workspace;
pub mod worktree;

pub use agent::*;
pub use artifact::*;
pub use config::*;
pub use diff::*;
pub use draft::*;
pub use files::*;
pub use github::*;
pub use hub::*;
pub use pr::*;
pub use session::*;
pub use skill::*;
pub use slides::*;
pub use steps::*;
pub use terminal::*;
pub use usage::*;
pub use workspace::*;
pub use worktree::*;
