//! Notifications to browsers that aren't showing the web app: Web Push. A browser that turned them
//! on leaves an address at its maker's push service and a key; what goes there is encrypted for
//! that browser (RFC 8291) and signed by this hub (VAPID, RFC 8292), so the service sees neither
//! the text nor whose it is. The page's service worker (`assets/sw.js`) shows it.
//!
//! No page is needed for that, and no Mothr server: the hub sends by itself while its remote
//! server runs.

use anyhow::{Context as _, anyhow, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use chrono::Utc;
use mothr_core::{AppCommand, Fresh, HubApi, HubEvent, News, NotifyKind, NotifyPrefs, SessionEvent};
use parking_lot::Mutex;
use ring::rand::{SecureRandom as _, SystemRandom};
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair as _};
use ring::{aead, agreement, digest, hkdf};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, watch};

/// Who runs the sender, for a push service that has something to say. Not the user: this goes to
/// other companies.
const CONTACT: &str = "https://github.com/evolvedmesh/mothr";
/// A request reaches the hub as several events.
const SETTLE: Duration = Duration::from_millis(300);
/// A question from longer ago has probably been answered elsewhere.
const KEEP_FOR: Duration = Duration::from_secs(4 * 60 * 60);
/// What every push service takes, minus what encrypting adds.
const MAX_TEXT: usize = 3900;
const MAX_BROWSERS: usize = 32;
const TRIES: u32 = 3;

/// A browser's address and keys, as its `PushSubscription` writes them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Subscription {
    pub endpoint: String,
    pub keys: Keys,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Keys {
    pub p256dh: String,
    pub auth: String,
}

impl Subscription {
    fn check(&self) -> anyhow::Result<()> {
        let url = reqwest::Url::parse(&self.endpoint).context("that isn't a push address")?;
        ensure!(url.scheme() == "https" || (cfg!(test) && url.scheme() == "http"), "a push address starts with https://");
        ensure!(self.endpoint.len() < 2048, "that push address is too long");
        self.keys()?;
        Ok(())
    }

    fn keys(&self) -> anyhow::Result<(Vec<u8>, Vec<u8>)> {
        let read = |s: &str| B64.decode(s.trim_end_matches('=')).context("a push key can't be read");
        let (key, auth) = (read(&self.keys.p256dh)?, read(&self.keys.auth)?);
        ensure!(key.len() == 65 && key[0] == 4 && auth.len() == 16, "a push key has the wrong size");
        Ok((key, auth))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Browser {
    subscription: Subscription,
    #[serde(default)]
    prefs: NotifyPrefs,
    /// The pairing it came with: a new token ends the pushes too.
    pairing: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// This hub's signing key (PKCS#8). Browsers only take pushes signed by the key they subscribed
    /// with, so it stays.
    key: Option<String>,
    browsers: Vec<Browser>,
}

/// The browsers that want pushes, kept in a file of the hub's.
pub struct Push {
    file: PathBuf,
    saved: Mutex<Saved>,
    http: reqwest::Client,
    random: SystemRandom,
}

fn pairing_of(token: &str) -> String {
    B64.encode(digest::digest(&digest::SHA256, token.as_bytes()))
}

impl Push {
    pub fn open(file: PathBuf) -> Arc<Self> {
        let saved = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                tracing::warn!("{}: {e}", file.display());
                Saved::default()
            }),
            Err(_) => Saved::default(),
        };
        let http = reqwest::Client::builder().timeout(Duration::from_secs(20)).redirect(reqwest::redirect::Policy::none()).build().unwrap_or_default();
        Arc::new(Self { file, saved: Mutex::new(saved), http, random: SystemRandom::new() })
    }

    fn save(&self, saved: &Saved) -> anyhow::Result<()> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        mothr_core::write_private(&self.file, &serde_json::to_vec_pretty(saved)?)
    }

    /// The signing key, made the first time it is needed.
    fn signer(&self) -> anyhow::Result<EcdsaKeyPair> {
        let mut saved = self.saved.lock();
        if saved.key.is_none() {
            let made = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &self.random).map_err(|_| anyhow!("couldn't make a key"))?;
            saved.key = Some(B64.encode(made.as_ref()));
            self.save(&saved)?;
        }
        let key = B64.decode(saved.key.as_deref().unwrap_or_default()).context("the push key can't be read")?;
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &key, &self.random).map_err(|e| anyhow!("the push key can't be used: {e}"))
    }

    /// What a browser subscribes with (`applicationServerKey`).
    pub fn public_key(&self) -> anyhow::Result<String> {
        Ok(B64.encode(self.signer()?.public_key()))
    }

    /// Send to this browser from now on, as `prefs` say.
    pub fn subscribe(&self, subscription: Subscription, prefs: NotifyPrefs, token: &str) -> anyhow::Result<()> {
        subscription.check()?;
        let mut saved = self.saved.lock();
        let browser = Browser { subscription, prefs, pairing: pairing_of(token) };
        if saved.browsers.contains(&browser) {
            return Ok(());
        }
        saved.browsers.retain(|b| b.subscription.endpoint != browser.subscription.endpoint);
        saved.browsers.push(browser);
        let extra = saved.browsers.len().saturating_sub(MAX_BROWSERS);
        saved.browsers.drain(..extra);
        self.save(&saved)
    }

    /// `false`: it wasn't subscribed.
    pub fn unsubscribe(&self, endpoint: &str) -> anyhow::Result<bool> {
        let mut saved = self.saved.lock();
        let before = saved.browsers.len();
        saved.browsers.retain(|b| b.subscription.endpoint != endpoint);
        let gone = saved.browsers.len() != before;
        if gone {
            self.save(&saved)?;
        }
        Ok(gone)
    }

    fn browsers(&self, token: &str) -> Vec<Browser> {
        let pairing = pairing_of(token);
        self.saved.lock().browsers.iter().filter(|b| b.pairing == pairing).cloned().collect()
    }

    /// Someone wants the user's GitHub notifications, which the hub reads only when asked to.
    pub fn wants_inbox(&self, token: &str) -> bool {
        self.browsers(token).iter().any(|b| b.prefs.is_on(NotifyKind::GithubInbox))
    }

    /// Show a notification in this browser now, to see that it works.
    pub async fn test(&self, endpoint: &str, token: &str) -> anyhow::Result<()> {
        let to = self.browsers(token).into_iter().find(|b| b.subscription.endpoint == endpoint).ok_or_else(|| anyhow!("this browser isn't subscribed"))?;
        let text = json!({ "key": "test", "title": "Notifications work", "body": "Mothr tells you here when a chat needs you." }).to_string();
        self.send(&to.subscription, &text, "test", true).await
    }

    /// Encrypt `text` for a browser and hand it to its push service. One that says the browser is
    /// gone ends the subscription.
    async fn send(&self, to: &Subscription, text: &str, topic: &str, urgent: bool) -> anyhow::Result<()> {
        let signed = self.authorization(&to.endpoint)?;
        // A later push about the same thing takes the place of one still waiting for the browser.
        let topic: String = B64.encode(digest::digest(&digest::SHA256, topic.as_bytes())).chars().take(32).collect();
        let mut wait = Duration::from_secs(2);
        for attempt in 1.. {
            let sent = self
                .http
                .post(&to.endpoint)
                .header("authorization", &signed)
                .header("content-encoding", "aes128gcm")
                .header("content-type", "application/octet-stream")
                .header("ttl", KEEP_FOR.as_secs())
                .header("urgency", if urgent { "high" } else { "normal" })
                .header("topic", &topic)
                .body(self.seal(to, text.as_bytes())?)
                .send()
                .await;
            let why = match sent {
                Ok(r) if r.status().is_success() => return Ok(()),
                Ok(r) if matches!(r.status().as_u16(), 404 | 410) => {
                    self.unsubscribe(&to.endpoint)?;
                    anyhow::bail!("the browser turned notifications off");
                }
                Ok(r) if r.status().as_u16() == 429 || r.status().is_server_error() => {
                    let asked = r.headers().get("retry-after").and_then(|v| v.to_str().ok()?.parse().ok()).map(Duration::from_secs);
                    wait = asked.unwrap_or(wait).min(Duration::from_secs(60));
                    format!("the push service answered {}", r.status())
                }
                Ok(r) => anyhow::bail!("the push service answered {}", r.status()),
                // Its address is the browser's secret.
                Err(e) => e.without_url().to_string(),
            };
            ensure!(attempt < TRIES, "{why}");
            tokio::time::sleep(wait).await;
            wait *= 4;
        }
        unreachable!("the last try returns")
    }

    /// The `Authorization` that says this hub sends it.
    fn authorization(&self, endpoint: &str) -> anyhow::Result<String> {
        let signer = self.signer()?;
        let audience = reqwest::Url::parse(endpoint)?.origin().ascii_serialization();
        let part = |v: Value| B64.encode(v.to_string());
        let claims = json!({ "aud": audience, "exp": (Utc::now() + chrono::TimeDelta::hours(12)).timestamp(), "sub": CONTACT });
        let what = format!("{}.{}", part(json!({ "typ": "JWT", "alg": "ES256" })), part(claims));
        let signature = signer.sign(&self.random, what.as_bytes()).map_err(|_| anyhow!("couldn't sign"))?;
        Ok(format!("vapid t={what}.{}, k={}", B64.encode(signature), B64.encode(signer.public_key())))
    }

    fn seal(&self, to: &Subscription, text: &[u8]) -> anyhow::Result<Vec<u8>> {
        let (theirs, auth) = to.keys()?;
        let mut salt = [0u8; 16];
        self.random.fill(&mut salt).map_err(|_| anyhow!("no randomness"))?;
        let mine = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &self.random).map_err(|_| anyhow!("couldn't make a key"))?;
        let public = mine.compute_public_key().map_err(|_| anyhow!("couldn't make a key"))?;
        let their_key = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, &theirs);
        agreement::agree_ephemeral(mine, &their_key, |shared| encrypt(shared, &theirs, public.as_ref(), &auth, &salt, text)).map_err(|_| anyhow!("the browser's key can't be used"))?
    }
}

/// So many bytes out of HKDF.
struct Bytes(usize);

impl hkdf::KeyType for Bytes {
    fn len(&self) -> usize {
        self.0
    }
}

/// RFC 8291 in the one record of RFC 8188 (`aes128gcm`).
fn encrypt(shared: &[u8], theirs: &[u8], mine: &[u8], auth: &[u8], salt: &[u8; 16], text: &[u8]) -> anyhow::Result<Vec<u8>> {
    fn derive<const N: usize>(salt: &[u8], secret: &[u8], info: &[&[u8]]) -> anyhow::Result<[u8; N]> {
        let mut out = [0; N];
        let from = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(secret);
        from.expand(info, Bytes(N)).and_then(|okm| okm.fill(&mut out)).map_err(|_| anyhow!("couldn't derive a key"))?;
        Ok(out)
    }
    let secret: [u8; 32] = derive(auth, shared, &[b"WebPush: info\0", theirs, mine])?;
    let key: [u8; 16] = derive(salt, &secret, &[b"Content-Encoding: aes128gcm\0"])?;
    let nonce: [u8; 12] = derive(salt, &secret, &[b"Content-Encoding: nonce\0"])?;

    let mut body = text.to_vec();
    // The last record, without padding.
    body.push(2);
    let key = aead::UnboundKey::new(&aead::AES_128_GCM, &key).map_err(|_| anyhow!("couldn't encrypt"))?;
    aead::LessSafeKey::new(key).seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::empty(), &mut body).map_err(|_| anyhow!("couldn't encrypt"))?;

    let mut out = Vec::with_capacity(21 + mine.len() + body.len());
    out.extend_from_slice(salt);
    out.extend_from_slice(&4096u32.to_be_bytes());
    out.push(mine.len() as u8);
    out.extend_from_slice(mine);
    out.extend_from_slice(&body);
    Ok(out)
}

/// What the service worker gets. `open` are the requests still waiting, so it can take back the
/// notifications of those that aren't.
fn payload(n: &News, open: &[&str]) -> String {
    let replies: Vec<Value> = n.replies.iter().map(|r| json!({ "label": r.label, "command": r.command })).collect();
    let mut v = json!({
        "key": n.key, "title": n.title, "body": n.body, "context": n.context, "waiting": n.kind.is_waiting(),
        "chat": n.chat, "url": n.url, "link": n.link().map(|(label, _)| label), "replies": replies, "open": open, "at": n.at.timestamp_millis(),
    });
    // What can be missed goes first when it is too much.
    for extra in ["replies", "open", "body"] {
        if v.to_string().len() <= MAX_TEXT {
            break;
        }
        v.as_object_mut().map(|o| o.remove(extra));
    }
    v.to_string()
}

/// Whether it can change what there is to notify about.
fn matters(ev: &HubEvent) -> bool {
    match ev {
        HubEvent::Session { event, .. } => !matches!(event, SessionEvent::AppendText { .. } | SessionEvent::Context { .. }),
        HubEvent::SessionCreated { .. } | HubEvent::SessionMeta { .. } | HubEvent::SessionRemoved { .. } | HubEvent::Alert { .. } | HubEvent::AlertsSeen { .. } | HubEvent::Desk { .. } => true,
        _ => false,
    }
}

/// Send what is new on the hub until the server stops.
pub(crate) async fn run(push: Arc<Push>, hub: Arc<dyn HubApi>, token: Arc<str>, mut shutdown: watch::Receiver<bool>) {
    let mut events = hub.subscribe();
    let mut fresh = Fresh::default();
    fresh.look(hub.news(), Utc::now(), Default::default());
    if push.wants_inbox(&token) {
        let _ = hub.dispatch(AppCommand::WatchGithubInbox);
    }
    let mut look_at: Option<tokio::time::Instant> = None;
    loop {
        let wait = async {
            match look_at {
                Some(t) => tokio::time::sleep_until(t).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = crate::stopped(&mut shutdown) => return,
            ev = events.recv() => {
                match ev {
                    Ok(ev) if !matters(&ev) => {}
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {
                        let soon = tokio::time::Instant::now() + SETTLE;
                        look_at = Some(look_at.map_or(soon, |t| t.min(soon)));
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
            _ = wait => {
                let news = hub.news();
                let open: Vec<String> = news.iter().filter(|n| n.kind.is_waiting()).map(|n| n.key.clone()).collect();
                let changed = fresh.look(news, Utc::now(), hub.desk());
                look_at = changed.again.map(|a| tokio::time::Instant::now() + a);
                let browsers = if changed.new.is_empty() { vec![] } else { push.browsers(&token) };
                for n in &changed.new {
                    let text = payload(n, &open.iter().rev().take(20).map(String::as_str).collect::<Vec<_>>());
                    for b in browsers.iter().filter(|b| b.prefs.is_on(n.kind)) {
                        let (push, to, text, topic, urgent) = (push.clone(), b.subscription.clone(), text.clone(), n.key.clone(), n.kind.is_waiting());
                        tokio::spawn(async move {
                            if let Err(e) = push.send(&to, &text, &topic, urgent).await {
                                tracing::warn!("a push to a browser didn't go out: {e:#}");
                            }
                        });
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, StatusCode};
    use mothr_core::{AgentKind, Alert, HubSnapshot, PermissionMode, ProjectHit, SessionId, SessionKind, SessionMeta, SessionState, SessionStatus};

    fn b64(s: &str) -> Vec<u8> {
        B64.decode(s).unwrap()
    }

    const THEIRS: &str = "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
    const AUTH: &str = "BTBZMqHH6r4Tts7J_aSIgg";

    /// The example of RFC 8291, appendix A.
    #[test]
    fn encrypts_as_the_standard_does() {
        let mine = b64("BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8");
        let salt: [u8; 16] = b64("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap();
        let shared = b64("kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs");
        let out = encrypt(&shared, &b64(THEIRS), &mine, &b64(AUTH), &salt, b"When I grow up, I want to be a watermelon").unwrap();
        assert_eq!(
            B64.encode(out),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
    }

    fn folder() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mothr-push-{}", crate::generate_token()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn browser(endpoint: &str) -> Subscription {
        Subscription { endpoint: endpoint.into(), keys: Keys { p256dh: THEIRS.into(), auth: AUTH.into() } }
    }

    #[test]
    fn browsers_are_remembered_until_the_pairing_changes() {
        let file = folder().join("push.json");
        let push = Push::open(file.clone());
        let key = push.public_key().unwrap();
        push.subscribe(browser("https://push.example/a"), NotifyPrefs::default(), "one").unwrap();
        push.subscribe(browser("https://push.example/a"), NotifyPrefs::default(), "one").unwrap();
        assert!(push.subscribe(browser("ftp://push.example/a"), NotifyPrefs::default(), "one").is_err());
        let short = Subscription { keys: Keys { p256dh: "AAAA".into(), auth: AUTH.into() }, ..browser("https://push.example/b") };
        assert!(push.subscribe(short, NotifyPrefs::default(), "one").is_err());

        let again = Push::open(file.clone());
        assert_eq!((again.public_key().unwrap(), again.browsers("one").len(), again.browsers("two").len()), (key, 1, 0));
        assert!(again.unsubscribe("https://push.example/a").unwrap());
        assert!(!again.unsubscribe("https://push.example/a").unwrap());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o077, 0);
        }
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_long_question_loses_its_buttons_before_its_text() {
        let mut n = News::from(&Alert { id: "a".into(), kind: NotifyKind::Question, title: "Q".into(), text: "b".repeat(1000), context: String::new(), chat: None, url: None, at: Utc::now(), seen: false });
        let command = mothr_core::SessionCommand::AnswerQuestion { entry_id: "q".into(), answers: vec![vec!["x".repeat(4000)]] };
        n.replies = vec![mothr_core::QuickReply { label: "x".into(), allow: false, command }];
        let v: Value = serde_json::from_str(&payload(&n, &["a"])).unwrap();
        assert!(v.get("replies").is_none() && v["body"].as_str().unwrap().len() == 1000 && v["open"][0] == "a");
    }

    struct Hub {
        tx: broadcast::Sender<HubEvent>,
        sessions: Mutex<Vec<SessionState>>,
        asked: Mutex<Vec<AppCommand>>,
    }

    impl Hub {
        fn change(&self, f: impl FnOnce(&mut SessionState)) {
            let mut s = self.sessions.lock();
            f(&mut s[0]);
            let _ = self.tx.send(HubEvent::SessionMeta { meta: s[0].meta.clone() });
        }
    }

    impl HubApi for Hub {
        fn snapshot(&self) -> HubSnapshot {
            HubSnapshot { sessions: self.sessions.lock().clone(), ..Default::default() }
        }
        fn session(&self, _: SessionId) -> Option<SessionState> {
            None
        }
        fn subscribe(&self) -> broadcast::Receiver<HubEvent> {
            self.tx.subscribe()
        }
        fn dispatch(&self, command: AppCommand) -> anyhow::Result<Option<SessionId>> {
            self.asked.lock().push(command);
            Ok(None)
        }
        fn search_projects(&self, _: &str, _: usize) -> Vec<ProjectHit> {
            vec![]
        }
    }

    #[tokio::test]
    async fn new_requests_go_to_the_browsers_that_want_them() {
        // A push service: what it got, and "gone" for one of the browsers.
        let (got_tx, mut got) = tokio::sync::mpsc::unbounded_channel::<(String, HeaderMap, usize)>();
        let app = axum::Router::new().route(
            "/{who}",
            axum::routing::post(move |axum::extract::Path(who): axum::extract::Path<String>, headers: HeaderMap, body: axum::body::Bytes| {
                let _ = got_tx.send((who.clone(), headers, body.len()));
                async move { if who == "gone" { StatusCode::GONE } else { StatusCode::CREATED } }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });

        let dir = folder();
        let push = Push::open(dir.join("push.json"));
        let mut quiet = NotifyPrefs::default();
        quiet.switch(NotifyKind::Question, false);
        quiet.switch(NotifyKind::Finished, true);
        quiet.switch(NotifyKind::GithubInbox, true);
        for (who, prefs, token) in [("asks", NotifyPrefs::default(), "one"), ("gone", NotifyPrefs::default(), "one"), ("quiet", quiet, "one"), ("other", NotifyPrefs::default(), "two")] {
            push.subscribe(browser(&format!("{base}/{who}")), prefs, token).unwrap();
        }

        let question = |id: &str| mothr_core::Entry::Question(mothr_core::QuestionRequest { id: id.into(), questions: vec![], answers: None });
        let mut state = SessionState::new(SessionMeta::new(AgentKind::Codex, SessionKind::Chat, "/tmp/x".into(), PermissionMode::Ask));
        state.meta.status = SessionStatus::NeedsInput;
        state.entries.push(question("old"));
        let hub = Arc::new(Hub { tx: broadcast::channel(64).0, sessions: Mutex::new(vec![state]), asked: Mutex::default() });
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(run(push.clone(), hub.clone(), "one".into(), stopped));
        // The loop listens once it has asked for the inbox.
        while hub.asked.lock().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(*hub.asked.lock(), [AppCommand::WatchGithubInbox]);

        hub.change(|s| s.entries.push(question("new")));
        let mut who = vec![];
        for _ in 0..2 {
            let (name, headers, len) = tokio::time::timeout(Duration::from_secs(5), got.recv()).await.unwrap().unwrap();
            assert_eq!((headers["urgency"].to_str().unwrap(), headers["content-encoding"].to_str().unwrap()), ("high", "aes128gcm"));
            assert!(headers["authorization"].to_str().unwrap().starts_with("vapid t=ey") && headers["topic"].len() == 32 && len > 100);
            who.push(name);
        }
        who.sort();
        assert_eq!(who, ["asks", "gone"]);

        hub.change(|s| (s.meta.status, s.meta.unread) = (SessionStatus::Idle, true));
        let (name, headers, _) = tokio::time::timeout(Duration::from_secs(5), got.recv()).await.unwrap().unwrap();
        assert_eq!((name.as_str(), headers["urgency"].to_str().unwrap()), ("quiet", "normal"));
        assert_eq!(push.browsers("one").len(), 2, "the one that is gone is forgotten");
        stop.send(true).unwrap();
        task.await.unwrap();
        assert!(got.try_recv().is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
