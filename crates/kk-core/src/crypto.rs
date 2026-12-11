//! Process-wide TLS crypto. KodoKuru's rule is post-quantum protection
//! wherever possible, so every TLS connection — the web UI server and all
//! outbound HTTPS (engines, GitHub releases, Lima downloads) — uses rustls
//! with the aws-lc-rs backend, which offers the hybrid key exchange
//! **X25519MLKEM768** (classical X25519 + ML-KEM-768, FIPS 203) first and
//! falls back to X25519 only for peers that don't support it.
//!
//! Hybrid key exchange protects recorded traffic from being decrypted later
//! by a quantum computer ("harvest now, decrypt later"). Certificate
//! signatures stay classical (ECDSA): browsers don't accept post-quantum
//! certificates yet, and signatures only matter at connection time.

use std::sync::{Arc, Once};

/// The post-quantum-preferring provider (X25519MLKEM768 first).
pub fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

/// Install [`provider`] as the process default. Idempotent; call before
/// building any HTTPS client or server.
pub fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}

/// Name of the post-quantum hybrid group, as reported by rustls.
pub const PQ_GROUP: &str = "X25519MLKEM768";

/// Whether a negotiated key-exchange group name is post-quantum.
pub fn is_post_quantum(group: &str) -> bool {
    group.contains("MLKEM")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_ml_kem_hybrid() {
        let p = provider();
        let first = format!("{:?}", p.kx_groups[0].name());
        assert_eq!(first, PQ_GROUP, "post-quantum hybrid must be offered first");
        assert!(
            p.kx_groups
                .iter()
                .any(|g| format!("{:?}", g.name()) == "X25519"),
            "classical fallback kept"
        );
        install();
        install();
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
    }
}
