//! Requests to the hub's HTTP API.

use crate::net::{self, Job};
use crate::{ClientError, Pairing};
use futures::channel::oneshot;
use reqwest::{Method, Response, StatusCode, Url};
use serde::de::DeserializeOwned;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

/// How long a request may take, unless it moves a file or has an agent start.
pub(crate) const SOON: Duration = Duration::from_secs(20);

pub(crate) type Query = Vec<(&'static str, String)>;

/// A reply on its way. The request is already running, and dropping this lets it finish unseen.
/// Any executor can wait for it, from any thread.
#[must_use = "a refused request is only told about here"]
pub struct Answer<T>(oneshot::Receiver<Result<T, ClientError>>);

impl<T> Future for Answer<T> {
    type Output = Result<T, ClientError>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(cx).map(|r| r.unwrap_or_else(|_| Err(network("The connection to Mothr was lost"))))
    }
}

impl<T: Send + 'static> Answer<T> {
    pub(crate) fn run(work: impl Future<Output = Result<T, ClientError>> + Job + 'static) -> Self {
        let (tx, rx) = oneshot::channel();
        net::spawn(async move {
            let _ = tx.send(work.await);
        });
        Self(rx)
    }

    pub(crate) fn ready(result: Result<T, ClientError>) -> Self {
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(result);
        Self(rx)
    }
}

pub(crate) enum Body {
    None,
    Json(serde_json::Value),
    Bytes(Vec<u8>),
}

/// Where a hub's API is, and the token it takes.
#[derive(Clone)]
pub(crate) struct Http {
    client: reqwest::Client,
    base: String,
    token: String,
}

impl Http {
    pub fn new(pairing: &Pairing) -> Result<Self, ClientError> {
        let builder = reqwest::Client::builder();
        #[cfg(not(target_family = "wasm"))]
        let builder = {
            let _ = rustls::crypto::ring::default_provider().install_default();
            builder.connect_timeout(Duration::from_secs(8))
        };
        let client = builder.build().map_err(describe)?;
        Ok(Self { client, base: pairing.base.clone(), token: pairing.token.clone() })
    }

    /// Send a request. What the hub refused comes back as an error, with its reason.
    pub async fn send(&self, method: Method, route: &str, query: &[(&'static str, String)], body: Body, limit: Duration) -> Result<Response, ClientError> {
        let res = self.send_raw(method, route, query, body, limit).await?;
        let status = res.status();
        if status.is_success() {
            return Ok(res);
        }
        if status == StatusCode::UNAUTHORIZED {
            return Err(ClientError::Unauthorized);
        }
        #[derive(serde::Deserialize)]
        struct Refusal {
            error: String,
        }
        match res.json::<Refusal>().await {
            Ok(r) => Err(ClientError::Rejected { reason: r.error }),
            // Not the hub talking, but a tunnel in front of it.
            Err(_) if status.is_server_error() => Err(network(format!("Can't reach Mothr ({status})"))),
            Err(_) => Err(ClientError::Rejected { reason: format!("Mothr refused that ({status})") }),
        }
    }

    async fn send_raw(&self, method: Method, route: &str, query: &[(&'static str, String)], body: Body, limit: Duration) -> Result<Response, ClientError> {
        let mut url = Url::parse(&format!("{}{route}", self.base)).map_err(|e| ClientError::Invalid { reason: e.to_string() })?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let mut req = self.client.request(method, url).timeout(limit);
        if !self.token.is_empty() {
            req = req.bearer_auth(&self.token);
        }
        req = match body {
            Body::None => req,
            Body::Json(v) => req.json(&v),
            Body::Bytes(b) => req.body(b),
        };
        req.send().await.map_err(describe)
    }

    pub async fn json<T: DeserializeOwned>(&self, method: Method, route: &str, query: &[(&'static str, String)], body: Body, limit: Duration) -> Result<T, ClientError> {
        self.send(method, route, query, body, limit).await?.json().await.map_err(describe)
    }
}

/// A route from its parts, each escaped: an entry's id can hold anything.
pub(crate) fn route(parts: &[&str]) -> String {
    let mut url = Url::parse("http://hub/").expect("an address");
    if let Ok(mut path) = url.path_segments_mut() {
        path.pop_if_empty().extend(parts);
    }
    url.path().to_string()
}

pub(crate) fn network(reason: impl Into<String>) -> ClientError {
    ClientError::Network { reason: reason.into() }
}

pub(crate) fn describe(e: reqwest::Error) -> ClientError {
    // A page isn't told why a request failed, but not reaching the hub is all it can be.
    #[cfg(target_family = "wasm")]
    let unreachable = e.is_request();
    #[cfg(not(target_family = "wasm"))]
    let unreachable = e.is_connect();
    network(if e.is_timeout() {
        "Mothr didn't answer in time".to_string()
    } else if unreachable {
        "Can't reach Mothr. Is the desktop app running with Remote on?".to_string()
    } else {
        e.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_escaped_in_routes() {
        assert_eq!(route(&["api", "sessions", "1-2", "artifacts", "a/b?c d"]), "/api/sessions/1-2/artifacts/a%2Fb%3Fc%20d");
    }
}
