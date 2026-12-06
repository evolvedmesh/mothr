//! What the settings show of the phone and web server. The server runs in the background hub
//! (so a paired phone works with the app closed) and follows the remote settings; this only
//! reads how it is doing.

use mothr_client::local::HubClient;
use mothr_core::RemoteState;
pub use mothr_core::RemoteStatus;
pub use mothr_remote::{TunnelAvailability, detect_tunnels, generate_token, qr_matrix};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone)]
pub struct RemoteController {
    state: Arc<Mutex<RemoteState>>,
}

impl RemoteController {
    pub fn new(hub: Arc<HubClient>) -> Self {
        let state: Arc<Mutex<RemoteState>> = Default::default();
        let (shared, link) = (state.clone(), Arc::downgrade(&hub));
        hub.runtime().spawn(async move {
            loop {
                let Some(hub) = link.upgrade() else { return };
                if let Ok(now) = hub.remote_state().await {
                    *shared.lock() = now;
                }
                drop(hub);
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        Self { state }
    }

    pub fn status(&self) -> RemoteStatus {
        self.state.lock().status.clone()
    }

    pub fn pairing_url(&self) -> Option<String> {
        self.state.lock().pairing_url.clone()
    }

    pub fn is_busy(&self) -> bool {
        self.state.lock().busy
    }
}
