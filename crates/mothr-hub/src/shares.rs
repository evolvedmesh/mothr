//! Public links: the copies of the files that have one, and what each link allows. Handing them
//! out is `mothr-remote`'s; it reads them through [`ShareSource`] and nothing else.

use super::*;
use base64::Engine as _;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

/// Work a password guess costs (OWASP's figure for PBKDF2 with SHA-256).
const ROUNDS: u32 = if cfg!(test) { 1_000 } else { 600_000 };

/// What the public server should be doing, for whoever runs it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShareDemand {
    /// Something is shared.
    pub active: bool,
    pub via: ShareVia,
    /// Goes up when the user asks to try again.
    pub attempt: u64,
}

/// A salted, slow hash of a link's password.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PasswordHash {
    salt: String,
    hash: String,
    rounds: u32,
}

impl PasswordHash {
    fn new(password: &str) -> Self {
        let salt = secret();
        Self { hash: Self::derive(password, &salt, ROUNDS), salt, rounds: ROUNDS }
    }

    fn derive(password: &str, salt: &str, rounds: u32) -> String {
        let mut out = [0u8; 32];
        pbkdf2::pbkdf2_hmac::<sha2::Sha256>(password.as_bytes(), salt.as_bytes(), rounds, &mut out);
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(out)
    }

    fn matches(&self, password: &str) -> bool {
        let given = Self::derive(password, &self.salt, self.rounds);
        given.len() == self.hash.len() && given.bytes().zip(self.hash.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
    }
}

/// A share as `shares.json` keeps it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Stored {
    #[serde(flatten)]
    share: Share,
    #[serde(default)]
    secret: Option<PasswordHash>,
    /// What a browser that gave the password holds. A new password makes a new one.
    #[serde(default)]
    unlock: Option<String>,
    #[serde(default)]
    view: Option<SharedFile>,
    #[serde(default)]
    files: Vec<SharedFile>,
}

#[derive(Default)]
struct Inner {
    stored: Vec<Stored>,
    preparing: Vec<(SessionId, EntryId)>,
    status: SharingStatus,
    /// Opens were counted since the last save.
    counted: bool,
}

pub(crate) struct ShareStore {
    inner: Mutex<Inner>,
    demand: watch::Sender<ShareDemand>,
}

impl Default for ShareStore {
    fn default() -> Self {
        Self { inner: Default::default(), demand: watch::channel(ShareDemand::default()).0 }
    }
}

/// 192 random bits, safe in an address.
fn secret() -> String {
    let bytes: [u8; 24] = rand::random();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn index_path() -> PathBuf {
    data_dir().join("shares.json")
}

/// Write a file only this user can read.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    std::io::Write::write_all(&mut options.open(&tmp)?, bytes)?;
    std::fs::rename(&tmp, path)
}

fn private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(dir)
}

fn check_password(password: &str) -> anyhow::Result<()> {
    anyhow::ensure!(password.chars().count() >= MIN_SHARE_PASSWORD, "The password needs at least {MIN_SHARE_PASSWORD} characters.");
    // Hashing takes the whole text; a page's form sends no more than this either.
    anyhow::ensure!(password.len() <= 200, "The password is too long.");
    Ok(())
}

/// Copy a file, in every format it is offered in, into a new folder of the share `id`.
fn copy(id: &str, file: &ChatFile) -> anyhow::Result<(Option<SharedFile>, Vec<SharedFile>, PathBuf)> {
    let size = std::fs::metadata(&file.path).map_err(|_| anyhow::anyhow!("the file is gone"))?.len();
    anyhow::ensure!(size <= MAX_ARTIFACT_BYTES, "it is larger than {} MB", MAX_ARTIFACT_BYTES / 1024 / 1024);
    let made = mothr_artifacts::bundle(file.kind, &file.path, &file.title)?;
    let dir = shares_dir().join(id).join(new_entry_id());
    private_dir(&dir)?;
    // The names people download are only told to browsers: a title makes a poor file name.
    let save = |n: usize, part: mothr_artifacts::Part| -> anyhow::Result<SharedFile> {
        let path = dir.join(format!("{n}.bin"));
        write_private(&path, &part.bytes)?;
        Ok(SharedFile { label: part.label, name: part.name, mime: part.mime, path, size: part.bytes.len() as u64 })
    };
    let kept = made.view.map(|v| save(0, v)).transpose().and_then(|view| Ok((view, made.downloads.into_iter().enumerate().map(|(i, d)| save(i + 1, d)).collect::<anyhow::Result<Vec<_>>>()?)));
    match kept {
        Ok((view, files)) => Ok((view, files, dir)),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(e)
        }
    }
}

impl Hub {
    pub(crate) fn load_shares(&self) {
        let stored: Vec<Stored> = match std::fs::read(index_path()) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                tracing::warn!("shares.json can't be read, so nothing is shared: {e}");
                vec![]
            }),
            Err(_) => vec![],
        };
        // Copies of links that are no longer known.
        if let Ok(dirs) = std::fs::read_dir(shares_dir()) {
            for d in dirs.flatten().filter(|d| !stored.iter().any(|s| d.file_name() == s.share.id.as_str())) {
                let _ = std::fs::remove_dir_all(d.path());
            }
        }
        self.shares.inner.lock().stored = stored;
        self.end_shares(|s| s.expired(Utc::now()));
        self.want_sharing(false);
    }

    /// The files with a public link, and whether the links work now.
    pub fn shares(&self) -> Shares {
        let inner = self.shares.inner.lock();
        let mut list: Vec<Share> = inner.stored.iter().map(|s| s.share.clone()).collect();
        list.sort_by_key(|s| std::cmp::Reverse(s.created_at));
        Shares { list, preparing: inner.preparing.clone(), status: inner.status.clone(), expiry: self.settings.read().sharing.expiry }
    }

    /// What the public server should be doing, and every change of it.
    pub fn share_demand(&self) -> watch::Receiver<ShareDemand> {
        self.shares.demand.subscribe()
    }

    /// How the public server is doing.
    pub fn set_sharing_status(&self, status: SharingStatus) {
        {
            let mut inner = self.shares.inner.lock();
            if inner.status == status {
                return;
            }
            inner.status = status;
        }
        self.broadcast_shares();
    }

    pub(crate) fn broadcast_shares(&self) {
        self.broadcast(HubEvent::Shares { shares: self.shares() });
    }

    /// Tell whoever runs the public server when what it should do changed.
    pub(crate) fn want_sharing(&self, again: bool) {
        let active = !self.shares.inner.lock().stored.is_empty();
        let via = self.settings.read().sharing.via;
        self.shares.demand.send_if_modified(|d| {
            let next = ShareDemand { active, via, attempt: d.attempt + again as u64 };
            let changed = *d != next;
            *d = next;
            changed
        });
    }

    fn save_shares(&self) {
        let bytes = {
            let mut inner = self.shares.inner.lock();
            inner.counted = false;
            serde_json::to_vec_pretty(&inner.stored)
        };
        let saved = bytes.map_err(std::io::Error::other).and_then(|b| {
            private_dir(&data_dir())?;
            write_private(&index_path(), &b)
        });
        if let Err(e) = saved {
            tracing::warn!("saving shares.json: {e}");
        }
    }

    /// Give a file a link, or make the copy behind the one it has anew. The copy is made in the
    /// background; views hear when it is there.
    pub(crate) fn share_file(&self, id: SessionId, entry: EntryId, expiry: Option<ShareExpiry>, password: Option<String>, downloads: bool) -> anyhow::Result<()> {
        let password = password.filter(|p| !p.is_empty());
        if let Some(p) = &password {
            check_password(p)?;
        }
        let file = self.state.read().session(id).and_then(|s| s.file(&entry)).ok_or_else(|| anyhow::anyhow!("That file isn't in the chat."))?;
        anyhow::ensure!(!file.is_link(), "A page on the web has an address of its own: copy that.");
        {
            let mut inner = self.shares.inner.lock();
            anyhow::ensure!(!inner.preparing.iter().any(|(s, e)| *s == id && *e == entry), "“{}” is already being shared.", file.title);
            inner.preparing.push((id, entry.clone()));
        }
        self.broadcast_shares();
        let expiry = expiry.unwrap_or(self.settings.read().sharing.expiry);
        let Some(hub) = self.me.upgrade() else { return Ok(()) };
        self.rt.spawn_blocking(move || {
            let made = hub.make_share(&file, expiry, password, downloads);
            hub.shares.inner.lock().preparing.retain(|(s, e)| !(*s == id && *e == entry));
            // Deleted while the copy was being made.
            if hub.state.read().session(id).is_none() {
                hub.end_shares(|s| s.session == id);
            }
            if let Err(e) = made {
                hub.broadcast(HubEvent::Toast { level: NoticeLevel::Error, text: format!("Couldn't share “{}”: {e:#}", file.title) });
            }
            hub.broadcast_shares();
            hub.want_sharing(false);
        });
        Ok(())
    }

    fn make_share(&self, file: &ChatFile, expiry: ShareExpiry, password: Option<String>, downloads: bool) -> anyhow::Result<()> {
        // What the agent wrote may have become a link to something else since.
        let real = std::fs::canonicalize(&file.path).map_err(|_| anyhow::anyhow!("the file is gone"))?;
        anyhow::ensure!(showable(&real), "it isn't a document, page, picture or office file");
        let known = self.shares.inner.lock().stored.iter().find(|s| s.share.is_of(file.session, &file.entry)).map(|s| s.share.id.clone());
        let id = known.clone().unwrap_or_else(new_entry_id);
        // From before the copy is made: a change while it is made counts as one after it.
        let now = Utc::now();
        let (view, files, dir) = copy(&id, file)?;
        let secret_hash = password.as_deref().filter(|_| known.is_none()).map(PasswordHash::new);
        let stale = {
            let mut inner = self.shares.inner.lock();
            match inner.stored.iter_mut().find(|s| s.share.id == id) {
                Some(s) => {
                    (s.share.title, s.share.kind, s.share.updated_at) = (file.title.clone(), file.kind, now);
                    let stale = s.view.iter().chain(&s.files).next().and_then(|f| f.path.parent().map(Path::to_path_buf));
                    (s.view, s.files) = (view, files);
                    stale
                }
                // Stopped while the new copy was being made.
                None if known.is_some() => Some(dir),
                None => {
                    let share = Share {
                        id,
                        session: file.session,
                        entry: file.entry.clone(),
                        title: file.title.clone(),
                        kind: file.kind,
                        path: file.path.clone(),
                        token: secret(),
                        created_at: now,
                        updated_at: now,
                        expires_at: expiry.from(now),
                        password: secret_hash.is_some(),
                        downloads,
                        opens: 0,
                        last_opened: None,
                    };
                    let unlock = secret_hash.is_some().then(secret);
                    inner.stored.push(Stored { share, secret: secret_hash, unlock, view, files });
                    None
                }
            }
        };
        if let Some(dir) = stale {
            let _ = std::fs::remove_dir_all(dir);
        }
        self.save_shares();
        Ok(())
    }

    pub(crate) fn change_share(&self, id: &str, expiry: Option<ShareExpiry>, password: Option<String>, downloads: Option<bool>) -> anyhow::Result<()> {
        anyhow::ensure!(self.shares.inner.lock().stored.iter().any(|s| s.share.id == id), "That link has ended.");
        let Some(p) = password else {
            return self.set_share(id, expiry, None, downloads);
        };
        if p.is_empty() {
            return self.set_share(id, expiry, Some(None), downloads);
        }
        check_password(&p)?;
        // Hashing takes a moment on purpose; whoever asked doesn't wait for it.
        let (Some(hub), id) = (self.me.upgrade(), id.to_string()) else { return Ok(()) };
        self.rt.spawn_blocking(move || {
            if let Err(e) = hub.set_share(&id, expiry, Some(Some(PasswordHash::new(&p))), downloads) {
                hub.broadcast(HubEvent::Toast { level: NoticeLevel::Error, text: e.to_string() });
            }
        });
        Ok(())
    }

    fn set_share(&self, id: &str, expiry: Option<ShareExpiry>, secret_hash: Option<Option<PasswordHash>>, downloads: Option<bool>) -> anyhow::Result<()> {
        {
            let mut inner = self.shares.inner.lock();
            let s = inner.stored.iter_mut().find(|s| s.share.id == id).ok_or_else(|| anyhow::anyhow!("That link has ended."))?;
            if let Some(expiry) = expiry {
                s.share.expires_at = expiry.from(Utc::now());
            }
            if let Some(hash) = secret_hash {
                // Browsers that knew the old one have to ask again.
                s.unlock = hash.is_some().then(secret);
                s.share.password = hash.is_some();
                s.secret = hash;
            }
            if let Some(on) = downloads {
                s.share.downloads = on;
            }
        }
        self.save_shares();
        self.broadcast_shares();
        Ok(())
    }

    /// End the links `which` picks: they stop working at once and their copies are deleted.
    pub(crate) fn end_shares(&self, which: impl Fn(&Share) -> bool) -> usize {
        let ended: Vec<Stored> = {
            let mut inner = self.shares.inner.lock();
            let (ended, kept) = std::mem::take(&mut inner.stored).into_iter().partition(|s| which(&s.share));
            inner.stored = kept;
            ended
        };
        if ended.is_empty() {
            return 0;
        }
        self.save_shares();
        for s in &ended {
            let _ = std::fs::remove_dir_all(shares_dir().join(&s.share.id));
        }
        self.broadcast_shares();
        self.want_sharing(false);
        ended.len()
    }

    /// End links whose time is up, and save and show how often links were opened.
    pub(crate) fn tend_shares(&self) {
        let now = Utc::now();
        self.end_shares(|s| s.expired(now));
        if self.shares.inner.lock().counted {
            self.save_shares();
            self.broadcast_shares();
        }
    }
}

impl ShareSource for Hub {
    fn page(&self, token: &str) -> Option<SharedPage> {
        let inner = self.shares.inner.lock();
        let now = Utc::now();
        // Every one is compared in full: how long it takes says nothing about a near miss.
        let mut found = None;
        for s in &inner.stored {
            let same = s.share.token.len() == token.len() && s.share.token.bytes().zip(token.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0;
            if same && !s.share.expired(now) {
                found = Some(s);
            }
        }
        let s = found?;
        Some(SharedPage {
            id: s.share.id.clone(),
            title: s.share.title.clone(),
            kind: s.share.kind,
            view: s.view.clone(),
            // A file browsers can't show is there to be downloaded, whatever was chosen.
            downloads: if s.share.downloads || s.view.is_none() { s.files.clone() } else { vec![] },
            unlock: s.unlock.clone(),
            updated_at: s.share.updated_at,
        })
    }

    fn check_password(&self, id: &str, password: &str) -> bool {
        let hash = self.shares.inner.lock().stored.iter().find(|s| s.share.id == id).and_then(|s| s.secret.clone());
        hash.is_some_and(|h| h.matches(password))
    }

    fn opened(&self, id: &str) {
        let mut inner = self.shares.inner.lock();
        if let Some(s) = inner.stored.iter_mut().find(|s| s.share.id == id) {
            s.share.opens += 1;
            s.share.last_opened = Some(Utc::now());
            inner.counted = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_are_salted_and_checked() {
        let (a, b) = (PasswordHash::new("open sesame"), PasswordHash::new("open sesame"));
        assert_ne!(a.hash, b.hash);
        assert!(a.matches("open sesame") && b.matches("open sesame"));
        assert!(!a.matches("open sesam") && !a.matches(""));
        assert!(!serde_json::to_string(&a).unwrap().contains("sesame"));
    }

    #[test]
    fn secrets_are_long_and_fit_an_address() {
        let s = secret();
        assert_eq!(s.len(), 32);
        assert_ne!(s, secret());
        assert!(s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }
}
