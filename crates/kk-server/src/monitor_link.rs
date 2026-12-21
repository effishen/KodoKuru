//! Private telemetry only. No HTTP, web sessions, shell or access to the vault.
//! The remote process initiates all connections. The only request in the
//! reverse direction is one bit: send a fresh set of fixed checks.
use crate::{
    monitor::{now, Db},
    telemetry::{self, Reading},
};
use anyhow::{ensure, Context, Result};
use rustls::{
    pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer, ServerName},
    ClientConfig, RootCertStore, ServerConfig,
};
use sha2::{Digest, Sha256};
use std::{
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};
use tokio_rustls::{TlsAcceptor, TlsConnector};

// Both sides opt in through TLS. An older peer still gets the original
// fixed-size reading, including its four service flags.
const INVENTORY: &[u8] = b"kodokuru-monitor/2";
fn max_packet(inventory: bool) -> usize {
    if inventory {
        16 * 1024
    } else {
        4096
    }
}

pub struct Identity {
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
    roots: RootCertStore,
}

fn private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
    }
}
fn certs(path: &Path) -> Result<Vec<CertificateDer<'static>>> {
    eprintln!("[{}] READ certificate {}", now(), path.display());
    let chain = CertificateDer::pem_file_iter(path)?.collect::<Result<Vec<_>, _>>()?;
    ensure!(!chain.is_empty(), "No certificate in {}", path.display());
    Ok(chain)
}
pub fn identity(cert: &Path, key: &Path, ca: &Path) -> Result<Identity> {
    let mut roots = RootCertStore::empty();
    for c in certs(ca)? {
        roots.add(c)?;
    }
    let chain = certs(cert)?;
    eprintln!(
        "[{}] VERIFY leaf certificate fingerprint {}",
        now(),
        hex::encode(Sha256::digest(&chain[0]))
    );
    eprintln!("[{}] READ private key {}", now(), key.display());
    Ok(Identity {
        chain,
        key: PrivateKeyDer::from_pem_file(key)?,
        roots,
    })
}
fn collector(home: &Path, mid: &str) -> Result<Db> {
    Db::open(home, mid, false)?.context("Enable remote monitoring in Settings first")
}
async fn receive_one(stream: TcpStream, tls: TlsAcceptor, home: &Path, mid: &str) -> Result<()> {
    let mut sock = tls.accept(stream).await?;
    let leaf = sock
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|v| v.first())
        .context("Missing device certificate")?;
    let id = hex::encode(Sha256::digest(leaf));
    let mut db = collector(home, mid)?;
    let machine = db.active(&id)?;
    ensure!(
        !machine.local,
        "A remote machine cannot report for this host"
    );
    let requested = db.requested(&id)?;
    sock.write_u8(u8::from(requested > 0)).await?;
    let extended = sock.get_ref().1.alpn_protocol() == Some(INVENTORY);
    let size = sock.read_u16().await? as usize;
    ensure!(size <= max_packet(extended), "Reading too large");
    if size > 0 {
        let mut bytes = vec![0; size];
        sock.read_exact(&mut bytes).await?;
        let reading: Reading = serde_json::from_slice(&bytes).context("Invalid telemetry")?;
        ensure!(
            extended || reading.inventory.is_none(),
            "Service inventory was not negotiated"
        );
        db.record(&id, &reading, requested)?;
        eprintln!(
            "[{}] STORE samples for {} in {}",
            now(),
            machine.name,
            home.join("machines/monitoring.sqlite3").display()
        );
    }
    sock.write_u8(1).await?;
    sock.shutdown().await?;
    Ok(())
}

pub async fn receive(
    home: PathBuf,
    mid: String,
    addr: SocketAddr,
    identity: Identity,
) -> Result<()> {
    ensure!(
        private(addr.ip()) && addr.port() > 0,
        "Use a private or loopback IP and port"
    );
    ensure!(
        collector(&home, &mid)?.switches()?.remote,
        "Remote monitoring is off"
    );
    let verify = rustls::server::WebPkiClientVerifier::builder(Arc::new(identity.roots)).build()?;
    let mut cfg = ServerConfig::builder_with_provider(kk_core::crypto::provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(verify)
        .with_single_cert(identity.chain, identity.key)?;
    cfg.alpn_protocols = vec![INVENTORY.to_vec()];
    cfg.send_tls13_tickets = 0;
    let tls = TlsAcceptor::from(Arc::new(cfg));
    let listener = TcpListener::bind(addr).await?;
    eprintln!("[{}] LISTEN for authenticated reports on {addr}", now());
    let limit = Arc::new(tokio::sync::Semaphore::new(16));
    loop {
        let (socket, peer) = tokio::select! {
            accepted=listener.accept()=>accepted?,
            _=sleep(Duration::from_secs(5))=>{
                if !collector(&home,&mid)?.switches()?.remote {break;}
                continue
            }
        };
        if !collector(&home, &mid)?.switches()?.remote {
            break;
        }
        if !private(peer.ip()) {
            continue;
        }
        let Ok(permit) = limit.clone().try_acquire_owned() else {
            continue;
        };
        let (tls, home, mid) = (tls.clone(), home.clone(), mid.clone());
        tokio::spawn(async move {
            let _permit = permit;
            match timeout(
                Duration::from_secs(15),
                receive_one(socket, tls, &home, &mid),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(e)) => eprintln!("[{}] REJECT report: {e}", now()),
                Err(_) => eprintln!("[{}] TIMEOUT receiving report", now()),
            }
        });
    }
    eprintln!("[{}] STOP remote monitoring is off", now());
    Ok(())
}

async fn send_one(tls: &TlsConnector, addr: SocketAddr, due: bool) -> Result<bool> {
    let mut sock = tls
        .connect(
            ServerName::IpAddress(addr.ip().into()),
            TcpStream::connect(addr).await?,
        )
        .await?;
    let request = sock.read_u8().await?;
    ensure!(request <= 1, "Invalid monitoring request");
    let send = due || request == 1;
    if send {
        let extended = sock.get_ref().1.alpn_protocol() == Some(INVENTORY);
        let mut reading = telemetry::sample().await?;
        if !extended {
            reading.inventory = None;
        }
        let bytes = serde_json::to_vec(&reading)?;
        ensure!(bytes.len() <= max_packet(extended), "Reading too large");
        sock.write_u16(bytes.len() as u16).await?;
        sock.write_all(&bytes).await?;
    } else {
        sock.write_u16(0).await?;
    }
    ensure!(sock.read_u8().await? == 1, "Report was not accepted");
    Ok(send)
}
pub async fn send(addr: SocketAddr, identity: Identity, once: bool) -> Result<()> {
    ensure!(
        private(addr.ip()) && addr.port() > 0,
        "Use a private or loopback IP and port"
    );
    let mut cfg = ClientConfig::builder_with_provider(kk_core::crypto::provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_root_certificates(identity.roots)
        .with_client_auth_cert(identity.chain, identity.key)?;
    cfg.alpn_protocols = vec![INVENTORY.to_vec()];
    let tls = TlsConnector::from(Arc::new(cfg));
    let mut last = None;
    loop {
        let due = last.is_none_or(|at: std::time::Instant| at.elapsed() >= Duration::from_secs(60));
        eprintln!("[{}] CONNECT to monitoring receiver {addr}", now());
        let result = timeout(Duration::from_secs(15), send_one(&tls, addr, due))
            .await
            .map_err(anyhow::Error::from)
            .and_then(|v| v);
        match result {
            Ok(true) => {
                last = Some(std::time::Instant::now());
                eprintln!("[{}] VERIFY receiver acknowledged report", now());
            }
            Ok(false) => {}
            Err(e) if once => return Err(e),
            Err(e) => eprintln!("[{}] FAILED monitoring connection to {addr}: {e}", now()),
        }
        if once {
            return Ok(());
        }
        sleep(Duration::from_secs(15)).await;
    }
}
