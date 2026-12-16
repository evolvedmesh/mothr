//! Finding your other computers without a link.
//!
//! Two ways, both answered by [`Discovery::list`]:
//!
//! - **This network**: a hub whose server is open to the network announces itself over mDNS
//!   (`_mothr._tcp`), with its id, name and whether it shares its screen.
//! - **The tailnet**: Tailscale lists the other devices; the ones online are asked
//!   `GET /api/hello` on Mothr's port. A device signed in to the same account is marked
//!   [`Nearby::same_owner`]: it lets this computer join without asking.
//!
//! Browsing starts the first time someone looks and keeps going; the tailnet is asked again when
//! the list is wanted and the last answer is older than [`TAILNET_EVERY`].

use crate::door::Door;
use crate::tailnet;
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use mothr_core::{Found, Hello, Nearby};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::time::{Duration, Instant};

pub const SERVICE: &str = "_mothr._tcp.local.";
/// Mothr's default port, which every hub on the tailnet is asked on.
const DEFAULT_PORT: u16 = 7878;
const TAILNET_EVERY: Duration = Duration::from_secs(20);
const HELLO_WAIT: Duration = Duration::from_millis(1500);

pub struct Discovery {
    door: Arc<Door>,
    mdns: Mutex<Option<ServiceDaemon>>,
    /// What this hub announced (its full mDNS name).
    announced: Mutex<Option<String>>,
    network: Arc<Mutex<HashMap<String, Nearby>>>,
    tailnet: Arc<Mutex<Vec<Nearby>>>,
    tailnet_at: Mutex<Option<Instant>>,
    browsing: AtomicBool,
    scanning: Arc<AtomicBool>,
    /// The port this hub's server is on, asked on the tailnet too.
    port: AtomicU16,
    http: reqwest::Client,
}

impl Discovery {
    pub fn new(door: Arc<Door>) -> Arc<Self> {
        let http = reqwest::Client::builder().connect_timeout(HELLO_WAIT).timeout(HELLO_WAIT * 2).build().unwrap_or_default();
        Arc::new(Self {
            door,
            mdns: Mutex::new(None),
            announced: Mutex::new(None),
            network: Default::default(),
            tailnet: Default::default(),
            tailnet_at: Mutex::new(None),
            browsing: AtomicBool::new(false),
            scanning: Default::default(),
            port: AtomicU16::new(DEFAULT_PORT),
            http,
        })
    }

    fn daemon(&self) -> Option<ServiceDaemon> {
        let mut mdns = self.mdns.lock();
        if mdns.is_none() {
            match ServiceDaemon::new() {
                Ok(d) => *mdns = Some(d),
                Err(e) => tracing::warn!("nearby: no mDNS: {e}"),
            }
        }
        mdns.clone()
    }

    /// Announce this hub on the network, its server on `port`.
    pub fn announce(&self, port: u16) {
        self.port.store(port, Ordering::Relaxed);
        self.withdraw();
        let Some(daemon) = self.daemon() else { return };
        let hello = self.door.hello();
        let host = format!("{}.local.", host_label(&hello.name, &hello.id));
        let props = [("id", hello.id.as_str()), ("name", hello.name.as_str()), ("v", hello.version.as_str()), ("screen", if hello.screen { "1" } else { "0" })];
        match ServiceInfo::new(SERVICE, &hello.id, &host, "", port, &props[..]).map(ServiceInfo::enable_addr_auto) {
            Ok(info) => {
                let name = info.get_fullname().to_string();
                match daemon.register(info) {
                    Ok(()) => {
                        tracing::info!("nearby: announced as {} on port {port}", hello.name);
                        *self.announced.lock() = Some(name);
                    }
                    Err(e) => tracing::warn!("nearby: couldn't announce: {e}"),
                }
            }
            Err(e) => tracing::warn!("nearby: couldn't announce: {e}"),
        }
    }

    /// Stop announcing (the server closed, or only listens on loopback now).
    pub fn withdraw(&self) {
        if let Some(name) = self.announced.lock().take()
            && let Some(daemon) = self.mdns.lock().as_ref()
        {
            let _ = daemon.unregister(&name);
        }
    }

    /// The hubs found so far (and keep looking). Not this one.
    pub fn list(self: &Arc<Self>) -> Vec<Nearby> {
        self.browse();
        self.scan_tailnet();
        let mut by_id: HashMap<String, Nearby> = HashMap::new();
        // The network first: a stream on it is faster than one over the tailnet.
        for n in self.network.lock().values().chain(self.tailnet.lock().iter()) {
            if n.id == self.door.id() {
                continue;
            }
            match by_id.get_mut(&n.id) {
                Some(have) => have.same_owner |= n.same_owner,
                None => {
                    by_id.insert(n.id.clone(), n.clone());
                }
            }
        }
        let mut list: Vec<Nearby> = by_id.into_values().collect();
        list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
        list
    }

    fn browse(&self) {
        if self.browsing.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(daemon) = self.daemon() else { return };
        let events = match daemon.browse(SERVICE) {
            Ok(rx) => rx,
            Err(e) => {
                tracing::warn!("nearby: can't browse: {e}");
                return;
            }
        };
        let found = self.network.clone();
        let _ = std::thread::Builder::new().name("mothr-nearby".into()).spawn(move || {
            while let Ok(event) = events.recv() {
                match event {
                    ServiceEvent::ServiceResolved(info) => {
                        if let Some(n) = from_service(&info) {
                            found.lock().insert(info.get_fullname().to_string(), n);
                        }
                    }
                    ServiceEvent::ServiceRemoved(_, name) => {
                        found.lock().remove(&name);
                    }
                    _ => {}
                }
            }
        });
    }

    fn scan_tailnet(self: &Arc<Self>) {
        let due = self.tailnet_at.lock().is_none_or(|at| at.elapsed() > TAILNET_EVERY);
        if !due || self.scanning.swap(true, Ordering::SeqCst) {
            return;
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            self.scanning.store(false, Ordering::SeqCst);
            return;
        };
        let this = self.clone();
        rt.spawn(async move {
            let found = this.ask_tailnet().await;
            *this.tailnet.lock() = found;
            *this.tailnet_at.lock() = Some(Instant::now());
            this.scanning.store(false, Ordering::SeqCst);
        });
    }

    async fn ask_tailnet(&self) -> Vec<Nearby> {
        let Some(peers) = tailnet::peers().await else { return vec![] };
        let mut ports = vec![DEFAULT_PORT];
        let own = self.port.load(Ordering::Relaxed);
        if own != DEFAULT_PORT && own != 0 {
            ports.push(own);
        }
        let mut asks = vec![];
        for p in peers.iter().filter(|p| p.online).take(64) {
            if let Some(ip) = p.ips.iter().find(|ip| ip.is_ipv4()).or(p.ips.first()).copied() {
                asks.extend(ports.iter().map(|port| (p, ip, *port)));
            }
        }
        let answers = futures::future::join_all(asks.into_iter().map(|(peer, ip, port)| async move {
            let url = base_url(ip, port);
            let hello: Hello = self.http.get(format!("{url}api/hello")).send().await.ok()?.json().await.ok()?;
            (hello.app == "mothr").then(|| Nearby { id: hello.id, name: if hello.name.is_empty() { peer.name.clone() } else { hello.name }, url, found: Found::Tailnet, version: hello.version, screen: hello.screen, same_owner: peer.same_owner })
        }))
        .await;
        answers.into_iter().flatten().collect()
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        self.withdraw();
        if let Some(daemon) = self.mdns.lock().take() {
            let _ = daemon.shutdown();
        }
    }
}

/// A hub's announcement as a [`Nearby`].
fn from_service(info: &ServiceInfo) -> Option<Nearby> {
    let id = info.get_property_val_str("id")?.to_string();
    let ip = pick_address(info.get_addresses().iter().copied())?;
    Some(Nearby {
        id,
        name: info.get_property_val_str("name").unwrap_or("Mothr").to_string(),
        url: base_url(ip, info.get_port()),
        found: Found::Network,
        version: info.get_property_val_str("v").unwrap_or_default().to_string(),
        screen: info.get_property_val_str("screen") == Some("1"),
        same_owner: false,
    })
}

/// The address to use from what a hub announced: IPv4 first, never loopback or link-local v6.
fn pick_address(ips: impl Iterator<Item = IpAddr>) -> Option<IpAddr> {
    let usable: Vec<IpAddr> = ips
        .filter(|ip| !ip.is_loopback())
        .filter(|ip| match ip {
            IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) != 0xfe80,
            IpAddr::V4(_) => true,
        })
        .collect();
    usable.iter().find(|ip| ip.is_ipv4()).or(usable.first()).copied()
}

fn base_url(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V4(v4) => format!("http://{v4}:{port}/"),
        IpAddr::V6(v6) => format!("http://[{v6}]:{port}/"),
    }
}

/// A DNS label for the announcement's host: the computer's name, or its id.
fn host_label(name: &str, id: &str) -> String {
    let label: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let label = label.trim_matches('-');
    if label.is_empty() { format!("mothr-{}", &id[..id.len().min(8)]) } else { format!("{label}-mothr") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_prefer_ipv4_and_skip_local_ones() {
        let ips = ["fe80::1", "127.0.0.1", "fd00::5", "192.168.1.4"].map(|s| s.parse::<IpAddr>().unwrap());
        assert_eq!(pick_address(ips.into_iter()), Some("192.168.1.4".parse().unwrap()));
        let v6 = ["fe80::1", "fd00::5"].map(|s| s.parse::<IpAddr>().unwrap());
        assert_eq!(pick_address(v6.into_iter()), Some("fd00::5".parse().unwrap()));
        assert_eq!(base_url("fd00::5".parse().unwrap(), 7878), "http://[fd00::5]:7878/");
    }

    #[test]
    fn host_labels_are_dns_safe() {
        assert_eq!(host_label("Sam's Desk", "abc"), "sam-s-desk-mothr");
        assert_eq!(host_label("…", "0123456789"), "mothr-01234567");
    }

    #[test]
    fn announcements_are_read_back() {
        let props = [("id", "hub-1"), ("name", "desk"), ("v", "0.6.0"), ("screen", "1")];
        let info = ServiceInfo::new(SERVICE, "hub-1", "desk-mothr.local.", "192.168.1.9", 7878, &props[..]).unwrap();
        let n = from_service(&info).unwrap();
        assert_eq!((n.id.as_str(), n.name.as_str(), n.url.as_str(), n.screen, n.found), ("hub-1", "desk", "http://192.168.1.9:7878/", true, Found::Network));
    }
}
