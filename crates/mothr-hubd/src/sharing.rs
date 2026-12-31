//! The public server for shared files: up while something is shared, down otherwise.
//!
//! It lives in the hub so links keep working while the desktop app is closed. It is apart from the
//! phone's server ([`crate::remote`]): neither needs the other, and a link never leads to the
//! control API.

use mothr_core::{ShareSource, SharingPhase, SharingStatus};
use mothr_hub::Hub;
use mothr_remote::ShareServer;
use std::sync::Arc;
use tokio::sync::watch;
use tokio::task::JoinHandle;

pub struct SharingHost {
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl SharingHost {
    pub fn start(hub: Arc<Hub>) -> Self {
        let (stop, stopped) = watch::channel(false);
        Self { stop, task: tokio::spawn(follow(hub, stopped)) }
    }

    pub async fn stop(self) {
        let _ = self.stop.send(true);
        let _ = self.task.await;
    }
}

/// Run the server as the hub asks for it.
async fn follow(hub: Arc<Hub>, mut stopped: watch::Receiver<bool>) {
    let mut demand = hub.share_demand();
    loop {
        let want = demand.borrow_and_update().clone();
        if !want.active {
            hub.set_sharing_status(SharingStatus::default());
            tokio::select! {
                changed = demand.changed() => if changed.is_err() { return },
                _ = stopped.wait_for(|s| *s) => return,
            }
            continue;
        }
        let source: Arc<dyn ShareSource> = hub.clone();
        let programs = tokio::task::spawn_blocking(mothr_remote::detect_tunnels).await.unwrap_or_default();
        let server = match ShareServer::start(source, want.via, programs).await {
            Ok(s) => s,
            Err(e) => {
                hub.set_sharing_status(SharingStatus { phase: SharingPhase::Failed, error: Some(format!("The server for shared files didn't start: {e}")), ..Default::default() });
                tokio::select! {
                    changed = demand.changed() => if changed.is_err() { return },
                    _ = stopped.wait_for(|s| *s) => return,
                }
                continue;
            }
        };
        let mut status = server.subscribe();
        let ended = loop {
            hub.set_sharing_status(status.borrow_and_update().clone());
            tokio::select! {
                // Once nothing more comes (no program to run), wait for the rest.
                Ok(()) = status.changed() => {}
                changed = demand.changed() => {
                    if changed.is_err() {
                        break true;
                    }
                    if *demand.borrow_and_update() != want {
                        demand.mark_changed();
                        break false;
                    }
                }
                _ = stopped.wait_for(|s| *s) => break true,
            }
        };
        server.stop().await;
        if ended {
            return;
        }
    }
}
