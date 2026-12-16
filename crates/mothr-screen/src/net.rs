//! QUIC between viewer and host.
//!
//! The host makes a fresh self-signed certificate for each stream; its hub hands the viewer the
//! certificate's SHA-256 over Mothr's own authenticated link, with the one-time token, and the
//! viewer accepts that certificate and no other. Nothing is trusted because of where it comes
//! from on the network.

use anyhow::{Context as _, bail};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use sha2::{Digest as _, Sha256};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use crate::proto::ALPN;

/// A host's certificate for one stream.
pub struct Identity {
    cert: CertificateDer<'static>,
    key: PrivatePkcs8KeyDer<'static>,
    /// SHA-256 of the certificate, hex.
    pub fingerprint: String,
}

impl Identity {
    pub fn new() -> anyhow::Result<Self> {
        let made = rcgen::generate_simple_self_signed(vec!["mothr-screen".to_string()])?;
        let cert = made.cert.der().clone();
        let key = PrivatePkcs8KeyDer::from(made.signing_key.serialize_der());
        Ok(Self { fingerprint: fingerprint(&cert), cert, key })
    }
}

fn fingerprint(cert: &CertificateDer<'_>) -> String {
    hex::encode(Sha256::digest(cert.as_ref()))
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn transport() -> Arc<quinn::TransportConfig> {
    let mut t = quinn::TransportConfig::default();
    t.keep_alive_interval(Some(Duration::from_secs(2)));
    t.max_idle_timeout(Some(Duration::from_secs(10).try_into().expect("a small timeout")));
    // Room for a keyframe or two in flight.
    t.stream_receive_window((16u32 << 20).into());
    t.receive_window((32u32 << 20).into());
    t.send_window(8 << 20);
    t.max_concurrent_uni_streams(4u32.into());
    t.max_concurrent_bidi_streams(2u32.into());
    Arc::new(t)
}

/// The host's endpoint, on every IPv4 address (LAN and tailnet), on a port the system picks.
pub fn server(id: &Identity) -> anyhow::Result<quinn::Endpoint> {
    let mut tls = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![id.cert.clone()], PrivateKeyDer::Pkcs8(id.key.clone_key()))?;
    tls.alpn_protocols = vec![ALPN.to_vec()];
    tls.max_early_data_size = 0;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls)?));
    config.transport_config(transport());
    let bind = std::env::var("MOTHR_SCREEN_BIND").ok().and_then(|b| b.parse().ok()).unwrap_or(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)));
    Ok(quinn::Endpoint::server(config, bind)?)
}

/// Connect to a host at `host`:`port`, accepting only the certificate with `fingerprint`.
pub async fn connect(host: &str, port: u16, fingerprint: &str) -> anyhow::Result<quinn::Connection> {
    let mut addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port)).await.with_context(|| format!("couldn't find {host}"))?.collect();
    // The host listens on IPv4.
    addrs.sort_by_key(|a| !a.is_ipv4());
    let addr = *addrs.first().with_context(|| format!("{host} has no address"))?;
    let mut tls = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned { fingerprint: fingerprint.to_ascii_lowercase(), provider: provider() }))
        .with_no_client_auth();
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let mut config = quinn::ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls)?));
    config.transport_config(transport());
    let bind: SocketAddr = if addr.is_ipv4() { (Ipv4Addr::UNSPECIFIED, 0).into() } else { (Ipv6Addr::UNSPECIFIED, 0).into() };
    let mut endpoint = quinn::Endpoint::client(bind)?;
    endpoint.set_default_client_config(config);
    let connecting = endpoint.connect(addr, "mothr-screen")?;
    match tokio::time::timeout(Duration::from_secs(10), connecting).await {
        Ok(conn) => Ok(conn.with_context(|| format!("couldn't connect to {host}:{port}"))?),
        Err(_) => bail!("{host} didn't answer on UDP port {port} (a firewall?)"),
    }
}

/// Accepts the one certificate it was told about.
#[derive(Debug)]
struct Pinned {
    fingerprint: String,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, end_entity: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        let got = fingerprint(end_entity);
        // Not secret, so a plain comparison will do.
        if got == self.fingerprint {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("not the screen Mothr asked for (certificate mismatch)".into()))
        }
    }

    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pair(fp: impl FnOnce(&Identity) -> String) -> anyhow::Result<()> {
        let id = Identity::new()?;
        let expected = fp(&id);
        let endpoint = server(&id)?;
        let port = endpoint.local_addr()?.port();
        let accept = tokio::spawn(async move {
            let Some(incoming) = endpoint.accept().await else { return };
            let Ok(conn) = incoming.await else { return };
            let Ok((mut send, mut recv)) = conn.accept_bi().await else { return };
            let mut b = [0u8; 1];
            if recv.read_exact(&mut b).await.is_ok() {
                let _ = send.write_all(b"y").await;
                let _ = send.finish();
            }
            conn.closed().await;
        });
        let conn = connect("127.0.0.1", port, &expected).await?;
        let (mut send, mut recv) = conn.open_bi().await?;
        send.write_all(b"x").await?;
        let mut b = [0u8; 1];
        recv.read_exact(&mut b).await?;
        assert_eq!(&b, b"y");
        accept.abort();
        Ok(())
    }

    #[tokio::test]
    async fn the_pinned_certificate_connects() {
        pair(|id| id.fingerprint.clone()).await.unwrap();
    }

    #[tokio::test]
    async fn another_certificate_does_not() {
        let err = pair(|_| "00".repeat(32)).await.unwrap_err();
        assert!(format!("{err:#}").contains("certificate"), "{err:#}");
    }
}
