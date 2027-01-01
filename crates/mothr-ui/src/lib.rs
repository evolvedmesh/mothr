//! Mothr's interface components, written once in GPUI and used by the desktop app, the phone
//! app and the web app.
//!
//! - The design system: [`tokens`] (palette, scale, type, motion), [`theme`], [`kit`] (icons,
//!   avatars, status, meters) and [`assets`].
//! - The chat: [`transcript`], [`composer`] and [`question`], with what they are made of
//!   ([`message`], [`diff`], [`commit_ref`], [`options`], [`menus`]).
//! - Chats in a list: [`chats`].
//! - Beside a chat: its [`changes`], [`pr`] (commit, push, pull request), [`worktree`],
//!   [`github`] runs, the [`files`] it made and their public links ([`share`]), a [`terminal`]'s
//!   grid, [`slides`], and account limits ([`usage`]).
//!
//! Nothing here knows which app it is in. A chat component reads and changes chats through a
//! [`host::Host`], which each app implements for its own store, and tells its owner what the
//! user wants opened with an event. Touch screens get larger targets and visible actions where
//! a mouse would hover ([`tokens::touch`]).

pub mod artifact;
pub mod assets;
pub mod changes;
pub mod chats;
pub mod commit_ref;
pub mod composer;
pub mod diff;
pub mod files;
pub mod github;
pub mod host;
pub mod kit;
pub mod lightbox;
pub mod menus;
pub mod message;
pub mod news;
pub mod options;
pub mod pr;
pub mod prompt_editor;
pub mod question;
pub mod share;
pub mod slides;
pub mod terminal;
pub mod theme;
pub mod tokens;
pub mod transcript;
pub mod usage;
#[cfg(any(test, target_family = "wasm", target_os = "android", target_os = "ios"))]
mod web_icons;
pub mod worktree;
