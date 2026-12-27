//! What differs between a program and a page in a browser: running a task, waiting, and the
//! WebSocket. Requests don't: `reqwest` is `fetch` in a browser.

#[cfg(not(target_family = "wasm"))]
mod native;
#[cfg(target_family = "wasm")]
mod web;

#[cfg(not(target_family = "wasm"))]
pub(crate) use native::*;
#[cfg(target_family = "wasm")]
pub(crate) use web::*;

/// What arrived on a [`Link`].
pub(crate) enum Incoming {
    Message(Text),
    /// The connection is gone, and why.
    Closed(String),
}

/// Why a [`Link`] couldn't be opened.
pub(crate) enum OpenError {
    /// The token was refused.
    Unauthorized,
    Unreachable,
    Other(String),
}
