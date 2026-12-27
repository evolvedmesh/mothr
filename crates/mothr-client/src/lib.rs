//! Client for a running Mothr hub.
//!
//! [`Client`] is the phone and web app's (`mothr-pocket`): paired by a link, it runs the exact
//! same session model and reducer ([`mothr_core::SessionState::apply`]) as every other view. The
//! hub's remote server (`mothr-remote`) streams a snapshot plus [`mothr_core::HubEvent`]s over a
//! WebSocket into a [`Store`]; commands and everything else go over HTTP. It builds for phones,
//! computers and `wasm32-unknown-unknown`, where the browser does the networking, and needs no
//! async runtime of the app's: every call answers with a plain future.
//!
//! [`local`] and [`ssh`] are the desktop app's link to its hubs, and [`update`] is how the phone
//! app updates itself. Neither exists in a browser.

mod attention;
mod changes;
mod client;
mod http;
pub mod model;
mod net;
pub mod pages;
mod pairing;

#[cfg(not(target_family = "wasm"))]
pub mod local;
#[cfg(not(target_family = "wasm"))]
mod socket;
#[cfg(not(target_family = "wasm"))]
pub mod ssh;
#[cfg(not(target_family = "wasm"))]
pub mod update;

pub use attention::{Attention, AttentionKind, QuickReply};
pub use changes::{Change, SessionChange};
pub use client::{Client, ConnectionInfo, ConnectionState, Download, ask_to_join, hello, join_status};
pub use http::Answer;
pub use model::{ChatGroup, ChatGroupKind, PrDraftText, Store, Toast, desktop_path, headline, relative_time, stored_image};
pub use pairing::Pairing;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClientError {
    /// The pairing link can't be used.
    #[error("{reason}")]
    InvalidLink { reason: String },
    /// The desktop couldn't be reached.
    #[error("{reason}")]
    Network { reason: String },
    /// The desktop refused the command (e.g. the agent isn't installed).
    #[error("{reason}")]
    Rejected { reason: String },
    /// The pairing token was rejected.
    #[cfg_attr(not(target_family = "wasm"), error("This phone isn't paired anymore. Pair again from Mothr → Settings → Remote."))]
    #[cfg_attr(target_family = "wasm", error("This browser isn't paired anymore. Pair again from Mothr → Settings → Remote."))]
    Unauthorized,
    /// A bad argument from the app (an address that isn't one …).
    #[error("{reason}")]
    Invalid { reason: String },
}
