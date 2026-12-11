//! Signed release manifests: the binary KodoKuru updates to is authenticated
//! independently of the download location.
//!
//! - A release publishes `release-manifest.json` (version, publish time,
//!   SHA-256 and size of every artifact) and `release-manifest.sig.json`.
//! - The signature file carries **two** signatures over the exact manifest
//!   bytes: Ed25519 and **ML-DSA-65** (FIPS 204), both from AWS-LC. Both must
//!   verify (hybrid): forging an update needs both schemes broken, so it
//!   stays safe against a future quantum computer (ML-DSA) and against a
//!   flaw in the newer scheme (Ed25519).
//! - Trusted public keys are compiled into the binary (`assets/release-keys.json`).
//!   A manifest signed by a trusted key may announce new keys and revoke old
//!   ones (rotation); KodoKuru remembers them in the home folder.
//! - Rollback protection: a manifest older than the running version, or
//!   older than the newest manifest ever accepted, is refused.

use anyhow::{bail, ensure, Context, Result};
use aws_lc_rs::signature::{self, KeyPair, UnparsedPublicKey};
use base64::Engine as _;
use serde::{Deserialize, Serialize};

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Artifact {
    pub name: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    /// Always "kodokuru-release-1".
    pub format: String,
    pub version: String,
    pub published: crate::Timestamp,
    pub artifacts: Vec<Artifact>,
    /// Keys to trust from now on (rotation), and key ids to stop trusting.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub add_keys: Vec<PublicKey>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub revoke_keys: Vec<String>,
}

/// A release-signing public key: both halves of the hybrid.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PublicKey {
    pub id: String,
    /// Raw 32-byte Ed25519 public key, base64.
    pub ed25519: String,
    /// Raw ML-DSA-65 public key, base64.
    pub ml_dsa_65: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Signature {
    pub key_id: String,
    pub ed25519: String,
    pub ml_dsa_65: String,
}

pub const FORMAT: &str = "kodokuru-release-1";

/// Keys built into this binary.
pub fn builtin_keys() -> Vec<PublicKey> {
    serde_json::from_str(include_str!("../../../assets/release-keys.json")).unwrap_or_default()
}

/// Verify `manifest_bytes` against `sig` with any of `trusted` (minus
/// `revoked`). Both signatures must be valid.
pub fn verify(
    manifest_bytes: &[u8],
    sig: &Signature,
    trusted: &[PublicKey],
    revoked: &[String],
) -> Result<Manifest> {
    ensure!(
        !revoked.contains(&sig.key_id),
        "release key {} has been revoked",
        sig.key_id
    );
    let key = trusted
        .iter()
        .find(|k| k.id == sig.key_id)
        .with_context(|| {
            format!(
                "release signed with an unknown key ({}); not trusted",
                sig.key_id
            )
        })?;
    let ed_pub = B64.decode(&key.ed25519)?;
    let pq_pub = B64.decode(&key.ml_dsa_65)?;
    let ed_sig = B64
        .decode(&sig.ed25519)
        .context("bad Ed25519 signature encoding")?;
    let pq_sig = B64
        .decode(&sig.ml_dsa_65)
        .context("bad ML-DSA signature encoding")?;
    UnparsedPublicKey::new(&signature::ED25519, &ed_pub)
        .verify(manifest_bytes, &ed_sig)
        .map_err(|_| anyhow::anyhow!("Ed25519 signature on the release manifest is invalid"))?;
    UnparsedPublicKey::new(&signature::ML_DSA_65, &pq_pub)
        .verify(manifest_bytes, &pq_sig)
        .map_err(|_| anyhow::anyhow!("ML-DSA-65 signature on the release manifest is invalid"))?;
    let m: Manifest =
        serde_json::from_slice(manifest_bytes).context("release manifest is not valid JSON")?;
    ensure!(
        m.format == FORMAT,
        "unknown release manifest format {:?}",
        m.format
    );
    Ok(m)
}

/// Refuse downgrades and replays of older manifests.
pub fn check_not_rollback(
    m: &Manifest,
    running: &str,
    newest_accepted: Option<&str>,
) -> Result<()> {
    if version_lt(&m.version, running) {
        bail!(
            "release {} is older than the running {running}; refusing to downgrade",
            m.version
        );
    }
    if let Some(n) = newest_accepted {
        if version_lt(&m.version, n) {
            bail!("release {} is older than {n}, which was already accepted; refusing (rollback/replay)", m.version);
        }
    }
    Ok(())
}

fn parse_version(v: &str) -> Vec<u64> {
    v.trim_start_matches('v')
        .split(['.', '-', '+'])
        .map_while(|p| p.parse().ok())
        .collect()
}

pub fn version_lt(a: &str, b: &str) -> bool {
    parse_version(a) < parse_version(b)
}

/// The artifact entry for `name`, checked against downloaded bytes.
pub fn check_artifact(m: &Manifest, name: &str, bytes: &[u8]) -> Result<()> {
    use sha2::{Digest, Sha256};
    let a = m
        .artifacts
        .iter()
        .find(|a| a.name == name)
        .with_context(|| format!("the signed manifest has no {name}"))?;
    ensure!(
        a.size == bytes.len() as u64,
        "{name}: size {} does not match the signed manifest ({})",
        bytes.len(),
        a.size
    );
    let got = hex::encode(Sha256::digest(bytes));
    ensure!(
        got.eq_ignore_ascii_case(&a.sha256),
        "{name}: SHA-256 does not match the signed manifest"
    );
    Ok(())
}

// ------------------------------------------------------------- signing side

/// A release-signing key pair (kept offline / in CI secrets).
pub struct SigningKey {
    pub id: String,
    ed25519: signature::Ed25519KeyPair,
    ml_dsa: signature::PqdsaKeyPair,
}

/// Private key file format (`kodokuru release keygen`).
#[derive(Serialize, Deserialize)]
struct PrivateKeyFile {
    id: String,
    /// PKCS#8 v1 DER, base64.
    ed25519_pkcs8: String,
    ml_dsa_65_pkcs8: String,
}

impl SigningKey {
    pub fn generate(id: &str) -> Result<Self> {
        ensure!(crate::valid_ident(id), "key id must be a simple identifier");
        let rng = aws_lc_rs::rand::SystemRandom::new();
        let ed_doc = signature::Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|_| anyhow::anyhow!("Ed25519 keygen failed"))?;
        let ed25519 = signature::Ed25519KeyPair::from_pkcs8(ed_doc.as_ref())
            .map_err(|_| anyhow::anyhow!("Ed25519 key"))?;
        let ml_dsa = signature::PqdsaKeyPair::generate(&signature::ML_DSA_65_SIGNING)
            .map_err(|_| anyhow::anyhow!("ML-DSA keygen failed"))?;
        Ok(Self {
            id: id.into(),
            ed25519,
            ml_dsa,
        })
    }

    pub fn to_private_json(&self) -> Result<String> {
        let ed = self
            .ed25519
            .to_pkcs8v1()
            .map_err(|_| anyhow::anyhow!("Ed25519 export"))?;
        let pq = self
            .ml_dsa
            .to_pkcs8v1()
            .map_err(|_| anyhow::anyhow!("ML-DSA export"))?;
        Ok(serde_json::to_string_pretty(&PrivateKeyFile {
            id: self.id.clone(),
            ed25519_pkcs8: B64.encode(ed.as_ref()),
            ml_dsa_65_pkcs8: B64.encode(pq.as_ref()),
        })?)
    }

    pub fn from_private_json(s: &str) -> Result<Self> {
        let f: PrivateKeyFile =
            serde_json::from_str(s).context("not a KodoKuru release key file")?;
        let ed25519 = signature::Ed25519KeyPair::from_pkcs8(&B64.decode(f.ed25519_pkcs8)?)
            .map_err(|_| anyhow::anyhow!("bad Ed25519 key"))?;
        let ml_dsa = signature::PqdsaKeyPair::from_pkcs8(
            &signature::ML_DSA_65_SIGNING,
            &B64.decode(f.ml_dsa_65_pkcs8)?,
        )
        .map_err(|_| anyhow::anyhow!("bad ML-DSA key"))?;
        Ok(Self {
            id: f.id,
            ed25519,
            ml_dsa,
        })
    }

    pub fn public(&self) -> PublicKey {
        PublicKey {
            id: self.id.clone(),
            ed25519: B64.encode(self.ed25519.public_key().as_ref()),
            ml_dsa_65: B64.encode(self.ml_dsa.public_key().as_ref()),
        }
    }

    pub fn sign(&self, manifest_bytes: &[u8]) -> Result<Signature> {
        let ed = self.ed25519.sign(manifest_bytes);
        let mut pq = vec![0u8; signature::ML_DSA_65_SIGNING.signature_len()];
        let n = self
            .ml_dsa
            .sign(manifest_bytes, &mut pq)
            .map_err(|_| anyhow::anyhow!("ML-DSA signing failed"))?;
        pq.truncate(n);
        Ok(Signature {
            key_id: self.id.clone(),
            ed25519: B64.encode(ed.as_ref()),
            ml_dsa_65: B64.encode(&pq),
        })
    }
}

/// Build a manifest for `files` (name = file name).
pub fn manifest_for(version: &str, files: &[std::path::PathBuf]) -> Result<Manifest> {
    use sha2::{Digest, Sha256};
    let mut artifacts = Vec::new();
    for f in files {
        let bytes = std::fs::read(f).with_context(|| format!("read {}", f.display()))?;
        artifacts.push(Artifact {
            name: f
                .file_name()
                .context("no file name")?
                .to_string_lossy()
                .into_owned(),
            sha256: hex::encode(Sha256::digest(&bytes)),
            size: bytes.len() as u64,
        });
    }
    Ok(Manifest {
        format: FORMAT.into(),
        version: version.trim_start_matches('v').into(),
        published: crate::now(),
        artifacts,
        add_keys: vec![],
        revoke_keys: vec![],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed(k: &SigningKey, m: &Manifest) -> (Vec<u8>, Signature) {
        let bytes = serde_json::to_vec_pretty(m).unwrap();
        let sig = k.sign(&bytes).unwrap();
        (bytes, sig)
    }

    fn manifest(v: &str) -> Manifest {
        Manifest {
            format: FORMAT.into(),
            version: v.into(),
            published: crate::now(),
            artifacts: vec![Artifact {
                name: "kodokuru-x86_64-linux.tar.gz".into(),
                sha256: hex::encode(sha2::Sha256::digest(b"BIN")),
                size: 3,
            }],
            add_keys: vec![],
            revoke_keys: vec![],
        }
    }
    use sha2::Digest;

    #[test]
    fn hybrid_signatures_verify_and_tampering_fails() {
        let k = SigningKey::generate("rel2026").unwrap();
        let trusted = vec![k.public()];
        let (bytes, sig) = signed(&k, &manifest("0.2.0"));
        let m = verify(&bytes, &sig, &trusted, &[]).unwrap();
        assert_eq!(m.version, "0.2.0");
        check_artifact(&m, "kodokuru-x86_64-linux.tar.gz", b"BIN").unwrap();
        assert!(check_artifact(&m, "kodokuru-x86_64-linux.tar.gz", b"EVIL").is_err());
        // Any change to the manifest breaks it.
        let mut evil = bytes.clone();
        let i = evil.iter().position(|b| *b == b'2').unwrap();
        evil[i] = b'9';
        assert!(verify(&evil, &sig, &trusted, &[]).is_err());
        // Both halves are required: a valid Ed25519 with a bad ML-DSA fails, and vice versa.
        let other = SigningKey::generate("other").unwrap();
        let osig = other.sign(&bytes).unwrap();
        let mixed = Signature {
            key_id: k.id.clone(),
            ed25519: sig.ed25519.clone(),
            ml_dsa_65: osig.ml_dsa_65.clone(),
        };
        assert!(verify(&bytes, &mixed, &trusted, &[])
            .unwrap_err()
            .to_string()
            .contains("ML-DSA"));
        let mixed = Signature {
            key_id: k.id.clone(),
            ed25519: osig.ed25519.clone(),
            ml_dsa_65: sig.ml_dsa_65.clone(),
        };
        assert!(verify(&bytes, &mixed, &trusted, &[])
            .unwrap_err()
            .to_string()
            .contains("Ed25519"));
        // Unknown and revoked keys are refused.
        assert!(verify(&bytes, &osig, &trusted, &[]).is_err());
        assert!(verify(&bytes, &sig, &trusted, &["rel2026".into()]).is_err());
    }

    #[test]
    fn keys_round_trip_and_rollbacks_are_refused() {
        let k = SigningKey::generate("k1").unwrap();
        let k2 = SigningKey::from_private_json(&k.to_private_json().unwrap()).unwrap();
        assert_eq!(k.public(), k2.public());
        let (bytes, sig) = signed(&k2, &manifest("1.0.0"));
        verify(&bytes, &sig, &[k.public()], &[]).unwrap();
        let m = manifest("0.9.0");
        assert!(check_not_rollback(&m, "1.0.0", None).is_err(), "downgrade");
        assert!(
            check_not_rollback(&manifest("1.1.0"), "1.0.0", Some("1.2.0")).is_err(),
            "replay of an older manifest"
        );
        check_not_rollback(&manifest("1.2.0"), "1.0.0", Some("1.2.0")).unwrap();
        assert!(version_lt("0.9.10", "0.10.0") && !version_lt("v1.2.0", "1.2.0"));
    }
}
