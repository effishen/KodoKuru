//! HTTPS for the web UI.
//!
//! - A self-signed certificate per machine, kept in
//!   `home/machines/<id>/tls/` and regenerated when the machine's addresses
//!   change.
//! - TLS 1.3 only, with the post-quantum hybrid key exchange X25519MLKEM768
//!   preferred (see `kk_core::crypto`); clients without ML-KEM fall back to
//!   X25519.
//! - [`KxAcceptor`] records which key exchange each connection negotiated, so
//!   the UI can show whether *this* browser connection is post-quantum.

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::net::IpAddr;
use std::path::{Path, PathBuf};

pub struct CertFiles {
    pub cert: PathBuf,
    pub key: PathBuf,
    pub fingerprint: String,
}

/// The machine's primary LAN address (the one used for outbound traffic).
pub fn primary_ip() -> Option<IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?; // TEST-NET-1: nothing is sent
    s.local_addr().ok().map(|a| a.ip())
}

fn names() -> Vec<String> {
    let mut v = vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        "::1".to_string(),
    ];
    let h = kk_home::hostname();
    if !h.is_empty() && h != "unknown" {
        v.push(h.clone());
        v.push(format!("{h}.local"));
    }
    if let Some(ip) = primary_ip() {
        v.push(ip.to_string());
    }
    v.sort();
    v.dedup();
    v
}

pub fn ensure(dir: &Path) -> Result<CertFiles> {
    std::fs::create_dir_all(dir)?;
    let cert = dir.join("cert.pem");
    let key = dir.join("key.pem");
    let names_file = dir.join("names.txt");
    let want = names().join("\n");
    let current = std::fs::read_to_string(&names_file).unwrap_or_default();
    if !cert.exists() || !key.exists() || current != want {
        let mut params =
            rcgen::CertificateParams::new(want.lines().map(str::to_string).collect::<Vec<_>>())
                .context("certificate parameters")?;
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "KodoKuru");
        params.not_before = rcgen::date_time_ymd(2024, 1, 1);
        params.not_after = rcgen::date_time_ymd(2036, 1, 1);
        let kp = rcgen::KeyPair::generate().context("generate key")?;
        let c = params.self_signed(&kp).context("self-sign")?;
        kk_home::fsutil::write_atomic(&cert, c.pem().as_bytes())?;
        kk_home::fsutil::write_atomic_mode(&key, kp.serialize_pem().as_bytes(), Some(0o600))?;
        kk_home::fsutil::write_atomic(&names_file, want.as_bytes())?;
        tracing::info!("generated a new TLS certificate in {}", dir.display());
    }
    let pem = std::fs::read_to_string(&cert)?;
    let der = pem_to_der(&pem).context("read certificate")?;
    let fp = Sha256::digest(&der);
    let fingerprint = fp
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":");
    Ok(CertFiles {
        cert,
        key,
        fingerprint,
    })
}

fn pem_to_der(pem: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    base64::engine::general_purpose::STANDARD.decode(b64).ok()
}

/// The rustls server configuration: TLS 1.3 only, post-quantum preferred.
pub fn server_config(files: &CertFiles) -> Result<std::sync::Arc<rustls::ServerConfig>> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(&files.cert)
        .context("read certificate")?
        .collect::<Result<_, _>>()
        .context("parse certificate")?;
    let key = PrivateKeyDer::from_pem_file(&files.key).context("read private key")?;
    let mut cfg = rustls::ServerConfig::builder_with_provider(kk_core::crypto::provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .context("TLS 1.3")?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .context("certificate and key")?;
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(std::sync::Arc::new(cfg))
}

/// What a connection negotiated; available to handlers as an extension.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TlsInfo {
    /// Key-exchange group, e.g. `X25519MLKEM768`.
    pub key_exchange: String,
    pub version: String,
    pub post_quantum: bool,
}

/// Wraps the rustls acceptor and attaches [`TlsInfo`] to every request.
#[derive(Clone)]
pub struct KxAcceptor<A> {
    pub inner: A,
}

impl<A, I, S, St> axum_server::accept::Accept<I, S> for KxAcceptor<A>
where
    A: axum_server::accept::Accept<I, S, Stream = tokio_rustls::server::TlsStream<St>>,
    A::Future: Send + 'static,
    A::Service: Send + 'static,
    St: Send + 'static,
{
    type Stream = tokio_rustls::server::TlsStream<St>;
    type Service = axum::middleware::AddExtension<A::Service, TlsInfo>;
    type Future =
        futures::future::BoxFuture<'static, std::io::Result<(Self::Stream, Self::Service)>>;

    fn accept(&self, stream: I, service: S) -> Self::Future {
        use tower_layer::Layer;
        let fut = self.inner.accept(stream, service);
        Box::pin(async move {
            let (s, svc) = fut.await?;
            let info = info_of(s.get_ref().1);
            Ok((s, axum::Extension(info).layer(svc)))
        })
    }
}

pub fn info_of(conn: &rustls::ServerConnection) -> TlsInfo {
    let key_exchange = conn
        .negotiated_key_exchange_group()
        .map(|g| format!("{:?}", g.name()))
        .unwrap_or_default();
    let version = conn
        .protocol_version()
        .map(|v| format!("{v:?}"))
        .unwrap_or_default();
    TlsInfo {
        post_quantum: kk_core::crypto::is_post_quantum(&key_exchange),
        key_exchange,
        version,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Handshake a client (with the given key-exchange groups) against the
    /// real server config over an in-memory pipe; return what the server saw.
    async fn handshake(
        groups: Option<&[&'static dyn rustls::crypto::SupportedKxGroup]>,
    ) -> TlsInfo {
        let dir = tempfile::tempdir().unwrap();
        let files = ensure(dir.path()).unwrap();
        let server = tokio_rustls::TlsAcceptor::from(server_config(&files).unwrap());
        let mut roots = rustls::RootCertStore::empty();
        use rustls::pki_types::pem::PemObject;
        for c in rustls::pki_types::CertificateDer::pem_file_iter(&files.cert).unwrap() {
            roots.add(c.unwrap()).unwrap();
        }
        let mut provider = rustls::crypto::aws_lc_rs::default_provider();
        if let Some(g) = groups {
            provider.kx_groups = g.to_vec();
        }
        let client_cfg = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let client = tokio_rustls::TlsConnector::from(Arc::new(client_cfg));
        let (a, b) = tokio::io::duplex(64 * 1024);
        let srv = tokio::spawn(async move {
            let mut s = server.accept(b).await.unwrap();
            let info = info_of(s.get_ref().1);
            let mut buf = [0u8; 5];
            s.read_exact(&mut buf).await.unwrap();
            info
        });
        let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
        let mut c = client.connect(name, a).await.unwrap();
        c.write_all(b"hello").await.unwrap();
        c.flush().await.unwrap();
        srv.await.unwrap()
    }

    #[tokio::test]
    async fn browsers_with_ml_kem_get_post_quantum_tls13() {
        let info = handshake(None).await;
        assert_eq!(info.key_exchange, "X25519MLKEM768");
        assert_eq!(info.version, "TLSv1_3");
        assert!(info.post_quantum);
    }

    #[tokio::test]
    async fn older_clients_fall_back_to_x25519_and_are_flagged() {
        let info = handshake(Some(&[rustls::crypto::aws_lc_rs::kx_group::X25519])).await;
        assert_eq!(info.key_exchange, "X25519");
        assert!(!info.post_quantum);
    }
}
