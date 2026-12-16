//! Routes for screen sharing, finding other computers and letting them join.
//!
//! Served on the hub's own endpoint and on its phone server alike, so a desktop on another
//! computer (linked by pairing link, SSH or a join) can ask this one for a stream of its screen.

use crate::admin::{Admin, refuse};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use mothr_core::{Hello, Nearby, ScreenStatus, SessionRequest};
use serde::Deserialize;
use serde_json::json;

/// How sharing is doing here.
pub async fn status(State(a): State<Admin>) -> Json<ScreenStatus> {
    Json(a.remote.screen.status().await)
}

/// A viewer asks for a stream: one is started for it, and it gets where and how to connect.
pub async fn session(State(a): State<Admin>, Json(mut req): Json<SessionRequest>) -> Response {
    req.viewer = if req.viewer.trim().is_empty() { "Another computer".to_string() } else { req.viewer.chars().filter(|c| !c.is_control()).take(64).collect() };
    match a.remote.screen.session(&req).await {
        Ok(grant) => {
            tracing::info!("screen: {} is viewing this screen", req.viewer);
            Json(grant).into_response()
        }
        Err(e) => refuse(StatusCode::CONFLICT, format!("{e:#}")),
    }
}

/// Other computers' hubs found on the network and the tailnet.
pub async fn nearby(State(a): State<Admin>) -> Json<Vec<Nearby>> {
    Json(a.remote.nearby.list())
}

/// Who this hub is (what it tells others), for a desktop joining another computer.
pub async fn identity(State(a): State<Admin>) -> Json<Hello> {
    Json(a.remote.door.hello())
}

#[derive(Deserialize)]
pub struct Answer {
    allow: bool,
}

/// This computer's user lets a computer join, or not.
pub async fn answer_join(State(a): State<Admin>, Path(id): Path<String>, Json(answer): Json<Answer>) -> Response {
    if a.remote.door.answer(&id, answer.allow) {
        Json(json!({ "ok": true })).into_response()
    } else {
        refuse(StatusCode::NOT_FOUND, "that request isn't waiting anymore")
    }
}
