//! Updates for the phone app, which isn't in a store: the newest release's APK for this
//! device, found and downloaded (checksum-verified) by the same code the desktop uses
//! (`mothr-update`). The platform hands the file to its installer.

use crate::http::network;
use crate::{Answer, ClientError};
use mothr_update::{Client, android_asset};
use std::path::PathBuf;

/// A newer release with a build for this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppUpdate {
    pub version: String,
    /// The release page (notes).
    pub url: String,
    /// Download size in bytes.
    pub size: u64,
}

fn run<T: Send + 'static, F: Future<Output = anyhow::Result<T>> + Send + 'static>(api: Option<String>, work: impl FnOnce(Client) -> F + Send + 'static) -> Answer<T> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    Answer::run(async move {
        let agent = format!("mothr-android/{}", env!("CARGO_PKG_VERSION"));
        let client = match api.filter(|a| !a.trim().is_empty()) {
            Some(api) => Client::with_api(&agent, api),
            None => Client::new(&agent),
        };
        let done = async { work(client?).await }.await;
        done.map_err(|e| -> ClientError { network(format!("{e:#}")) })
    })
}

/// The newest stable release if it's newer than `current_version` and has an APK for `abi`
/// (`arm64-v8a`, `x86_64`, …). `api` points at another releases API (debug builds only).
pub fn check_app_update(current_version: String, abi: String, api: Option<String>) -> Answer<Option<AppUpdate>> {
    run(api, |client| async move {
        let release = client.latest().await?;
        if !release.is_newer_than(&current_version) {
            return Ok(None);
        }
        Ok(release.asset(&android_asset(&release.version, &abi)).map(|a| AppUpdate { version: release.version.to_string(), url: release.url.clone(), size: a.size }))
    })
}

/// Download the APK of `version` for `abi` to `dest`, keeping it only if it matches the
/// release's checksums.
pub fn download_app_update(version: String, abi: String, dest: PathBuf, api: Option<String>) -> Answer<()> {
    run(api, |client| async move {
        let release = client.latest().await?;
        anyhow::ensure!(release.version.to_string() == version, "Mothr {version} is no longer the newest release");
        client.download_verified(&release, &android_asset(&release.version, &abi), &dest).await
    })
}
