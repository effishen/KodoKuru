//! TLS settings for the engine client. Install the provider before building
//! a client. The selected rustls features prefer X25519MLKEM768 and allow
//! a classical fallback when the server does not support the hybrid group.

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
