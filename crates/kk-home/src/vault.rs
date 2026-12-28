//! Password-unlocked secret vault (`vault.json`), modelled on how Proton
//! uses the login password: the password unlocks a key, the key unlocks data.
//!
//! ```text
//! admin password ──Argon2id(salt)──► KEK ──unwraps──► master key ──decrypts──► secrets
//! recovery key   ──Argon2id(salt2)─► KEK2 ──unwraps──┘
//! ```
//!
//! The vault also holds the user accounts. Every user has a password
//! verifier (an Argon2id hash). Admins also have their own wrap of the master
//! key, so an admin's password unlocks KodoKuru after a restart. Members have
//! no wrap: they can log in only while KodoKuru is unlocked, and their
//! password can never decrypt anything.
//!
//! Only wrapped keys, verifiers and ciphertext are stored. Changing a password
//! re-wraps the master key only. Argon2id and XChaCha20-Poly1305 with 256-bit
//! keys are symmetric, so they keep a 128-bit margin against quantum attacks.

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use zeroize::{Zeroize, Zeroizing};

use crate::fsutil::write_atomic_mode;

/// The single password wrap of a version-1 vault (kept for migrated admins
/// until their next login re-wraps the key).
const AAD_PASSWORD: &[u8] = b"kodokuru-vault-v1:password-wrap";
const AAD_RECOVERY: &[u8] = b"kodokuru-vault-v1:recovery-wrap";
const AAD_SECRETS: &[u8] = b"kodokuru-vault-v1:secrets";

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct KdfParams {
    pub m_cost_kib: u32,
    pub t_cost: u32,
    pub p_cost: u32,
}

impl KdfParams {
    /// 64 MiB, 3 passes: a few hundred ms on a desktop CPU.
    pub const DEFAULT: KdfParams = KdfParams {
        m_cost_kib: 64 * 1024,
        t_cost: 3,
        p_cost: 1,
    };
    /// Cheap parameters for tests only.
    pub const TEST: KdfParams = KdfParams {
        m_cost_kib: 256,
        t_cost: 1,
        p_cost: 1,
    };
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Sealed {
    nonce: String,
    ct: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Wrap {
    salt: String,
    kdf: KdfParams,
    sealed: Sealed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Sees and manages everything; the password unlocks KodoKuru.
    Admin,
    /// Sees only their own workspaces.
    Member,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Verifier {
    salt: String,
    kdf: KdfParams,
    hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct UserRecord {
    id: String,
    name: String,
    role: Role,
    created_at: kk_core::Timestamp,
    /// Password hash. Missing only for an admin migrated from a version-1
    /// vault, until their first login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    verifier: Option<Verifier>,
    /// Admins: the master key wrapped with their password. A member who was
    /// made admin gets it at their next login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<Wrap>,
    /// `key` was made by a version-1 vault (different associated data).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    legacy_key: bool,
}

/// What the rest of KodoKuru may know about a user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserInfo {
    pub id: String,
    pub name: String,
    pub role: Role,
    pub created_at: kk_core::Timestamp,
    /// Whether this user's password can unlock KodoKuru after a restart.
    pub can_unlock: bool,
}

impl UserInfo {
    pub fn is_admin(&self) -> bool {
        self.role == Role::Admin
    }
}

impl UserRecord {
    fn info(&self) -> UserInfo {
        UserInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            role: self.role,
            created_at: self.created_at,
            can_unlock: self.role == Role::Admin && self.key.is_some(),
        }
    }
    fn key_aad(&self) -> Vec<u8> {
        if self.legacy_key {
            AAD_PASSWORD.to_vec()
        } else {
            user_key_aad(&self.id)
        }
    }
}

fn user_key_aad(id: &str) -> Vec<u8> {
    format!("kodokuru-vault-v2:user-key:{id}").into_bytes()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VaultFile {
    version: u32,
    users: Vec<UserRecord>,
    recovery: Wrap,
    secrets: Sealed,
    updated_at: kk_core::Timestamp,
}

/// Version 1: a single password.
#[derive(Deserialize)]
struct VaultFileV1 {
    password: Wrap,
    recovery: Wrap,
    secrets: Sealed,
    updated_at: kk_core::Timestamp,
}

// A reserved record in the existing encrypted map. It cannot be addressed
// by an engine's secret: reference or by the general secrets API.
const GITHUB: &str = "@github/connections-v1";
const SSH: &str = "@ssh/machines-v1";

/// Internal vault record only. Never serialize this to a response or event.
#[derive(Clone, Serialize, Deserialize)]
pub struct GitHubLink {
    pub revision: String,
    pub workspace: String,
    pub created: kk_core::Timestamp,
    pub owner: String,
    pub admin: String,
    pub machine: String,
    pub repository: String,
    pub repo_id: u64,
    pub private: bool,
    pub account: String,
    #[serde(default)]
    pub installation: u64,
    // Read old per-workspace records, but only persist credentials on the account.
    #[serde(default, skip_serializing)]
    pub token: String,
    pub write: bool,
    pub merge: bool,
}

impl Drop for GitHubLink {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

/// One host credential. Connecting never creates a workspace grant.
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct GitHubAccount {
    pub revision: String,
    pub admin: String,
    pub machine: String,
    pub account: String,
    pub user_id: u64,
    pub client_id: String,
    pub token: String,
    pub refresh_token: String,
    pub expires_at: i64,
    pub grants: Vec<GitHubLink>,
}

impl GitHubAccount {
    pub fn touch(&mut self) {
        self.revision = format!("{:032x}", rand::random::<u128>());
    }
}

impl Drop for GitHubAccount {
    fn drop(&mut self) {
        self.token.zeroize();
        self.refresh_token.zeroize();
    }
}

/// An unlocked vault. Holds the master key in memory until dropped.
pub struct UnlockedVault {
    path: PathBuf,
    master: Zeroizing<[u8; 32]>,
    secrets: BTreeMap<String, String>,
    file: VaultFile,
}

impl std::fmt::Debug for UnlockedVault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnlockedVault")
            .field("path", &self.path)
            .field("secrets", &self.secrets.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Drop for UnlockedVault {
    fn drop(&mut self) {
        for v in self.secrets.values_mut() {
            v.zeroize();
        }
    }
}

fn derive_kek(secret: &[u8], salt: &[u8], p: KdfParams) -> Result<Zeroizing<[u8; 32]>> {
    let params = argon2::Params::new(p.m_cost_kib, p.t_cost, p.p_cost, Some(32))
        .map_err(|e| anyhow!("argon2 params: {e}"))?;
    let argon = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut out = Zeroizing::new([0u8; 32]);
    argon
        .hash_password_into(secret, salt, out.as_mut())
        .map_err(|e| anyhow!("argon2: {e}"))?;
    Ok(out)
}

fn seal(key: &[u8; 32], plaintext: &[u8], aad: &[u8]) -> Result<Sealed> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut nonce = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut nonce);
    let ct = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| anyhow!("encryption failed"))?;
    Ok(Sealed {
        nonce: B64.encode(nonce),
        ct: B64.encode(ct),
    })
}

fn open(key: &[u8; 32], s: &Sealed, aad: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let nonce = B64.decode(&s.nonce).ok()?;
    if nonce.len() != 24 {
        return None;
    }
    let ct = B64.decode(&s.ct).ok()?;
    cipher
        .decrypt(XNonce::from_slice(&nonce), Payload { msg: &ct, aad })
        .ok()
        .map(Zeroizing::new)
}

fn make_wrap(secret: &[u8], master: &[u8; 32], aad: &[u8], kdf: KdfParams) -> Result<Wrap> {
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let kek = derive_kek(secret, &salt, kdf)?;
    Ok(Wrap {
        salt: B64.encode(salt),
        kdf,
        sealed: seal(&kek, master, aad)?,
    })
}

fn unwrap_master(secret: &[u8], w: &Wrap, aad: &[u8]) -> Result<Option<Zeroizing<[u8; 32]>>> {
    let salt = B64.decode(&w.salt).context("corrupt vault salt")?;
    let kek = derive_kek(secret, &salt, w.kdf)?;
    let Some(plain) = open(&kek, &w.sealed, aad) else {
        return Ok(None);
    };
    if plain.len() != 32 {
        bail!("corrupt vault: master key has wrong length");
    }
    let mut m = Zeroizing::new([0u8; 32]);
    m.copy_from_slice(&plain);
    Ok(Some(m))
}

fn make_verifier(password: &str, kdf: KdfParams) -> Result<Verifier> {
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let h = derive_kek(password.as_bytes(), &salt, kdf)?;
    Ok(Verifier {
        salt: B64.encode(salt),
        kdf,
        hash: B64.encode(h.as_ref()),
    })
}

fn check_verifier(password: &str, v: &Verifier) -> Result<bool> {
    let salt = B64.decode(&v.salt).context("corrupt verifier salt")?;
    let want = B64.decode(&v.hash).context("corrupt verifier")?;
    let got = derive_kek(password.as_bytes(), &salt, v.kdf)?;
    Ok(want.len() == 32
        && want
            .iter()
            .zip(got.iter())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0)
}

fn new_user_id() -> String {
    let mut b = [0u8; 6];
    rand::thread_rng().fill_bytes(&mut b);
    format!("u-{}", hex::encode(b))
}

/// User names: 1–32 of a-z, 0-9, `.`, `_`, `-`, starting with a letter or
/// digit. Compared case-insensitively.
pub fn validate_user_name(name: &str) -> Result<String> {
    let n = name.trim().to_ascii_lowercase();
    let ok = !n.is_empty()
        && n.len() <= 32
        && n.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !ok {
        bail!(
            "user names use 1–32 letters, digits, '.', '_' or '-', starting with a letter or digit"
        );
    }
    Ok(n)
}

/// Human-friendly recovery key: 260 random bits (52 base32 characters in 13
/// groups of 4). 256+ bits keeps a 128-bit margin even against a quantum
/// computer running Grover's search.
fn new_recovery_key() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    // 32 symbols: `byte % 32` is unbiased.
    let mut bytes = [0u8; 52];
    rand::thread_rng().fill_bytes(&mut bytes);
    let chars: Vec<char> = bytes
        .iter()
        .map(|b| ALPHABET[(*b as usize) % 32] as char)
        .collect();
    chars
        .chunks(4)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("-")
}

fn normalize_recovery(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

pub fn exists(path: &Path) -> bool {
    path.is_file()
}

fn load(path: &Path) -> Result<VaultFile> {
    let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let v: serde_json::Value = serde_json::from_str(&text).context("parse vault")?;
    match v.get("version").and_then(|x| x.as_u64()) {
        Some(2) => serde_json::from_value(v).context("parse vault"),
        Some(1) => {
            // One password becomes one admin called "admin". Saved right away
            // so the new user id is stable.
            let old: VaultFileV1 = serde_json::from_value(v).context("parse vault")?;
            let f = VaultFile {
                version: 2,
                users: vec![UserRecord {
                    id: new_user_id(),
                    name: "admin".into(),
                    role: Role::Admin,
                    created_at: old.updated_at,
                    verifier: None,
                    key: Some(old.password),
                    legacy_key: true,
                }],
                recovery: old.recovery,
                secrets: old.secrets,
                updated_at: old.updated_at,
            };
            write_atomic_mode(path, &serde_json::to_vec_pretty(&f)?, Some(0o600))?;
            Ok(f)
        }
        other => bail!("unsupported vault version {other:?}"),
    }
}

/// The user accounts, readable without unlocking (names and roles aren't
/// secret).
pub fn users(path: &Path) -> Result<Vec<UserInfo>> {
    Ok(load(path)?.users.iter().map(UserRecord::info).collect())
}

#[derive(Debug)]
pub enum UnlockError {
    WrongCredentials,
    /// Right password, but this user can't unlock (a member, or an admin
    /// whose key is created at their next login while unlocked).
    CannotUnlock,
    Other(anyhow::Error),
}

impl std::fmt::Display for UnlockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UnlockError::WrongCredentials => write!(f, "wrong name, password or recovery key"),
            UnlockError::CannotUnlock => write!(
                f,
                "KodoKuru is locked after a restart: an admin needs to log in first"
            ),
            UnlockError::Other(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for UnlockError {}

impl From<anyhow::Error> for UnlockError {
    fn from(e: anyhow::Error) -> Self {
        UnlockError::Other(e)
    }
}

impl UnlockedVault {
    /// Create a new vault with its first admin. Returns the unlocked vault
    /// and the recovery key, which must be shown to the user exactly once.
    pub fn create(
        path: &Path,
        admin_name: &str,
        password: &str,
        kdf: KdfParams,
    ) -> Result<(Self, String)> {
        if exists(path) {
            bail!("vault already exists at {}", path.display());
        }
        let name = validate_user_name(admin_name)?;
        validate_password(password)?;
        let mut master = Zeroizing::new([0u8; 32]);
        rand::thread_rng().fill_bytes(master.as_mut());
        let recovery = new_recovery_key();
        let id = new_user_id();
        let admin = UserRecord {
            key: Some(make_wrap(
                password.as_bytes(),
                &master,
                &user_key_aad(&id),
                kdf,
            )?),
            verifier: Some(make_verifier(password, kdf)?),
            id,
            name,
            role: Role::Admin,
            created_at: kk_core::now(),
            legacy_key: false,
        };
        let file = VaultFile {
            version: 2,
            users: vec![admin],
            recovery: make_wrap(
                normalize_recovery(&recovery).as_bytes(),
                &master,
                AAD_RECOVERY,
                kdf,
            )?,
            secrets: seal(&master, b"{}", AAD_SECRETS)?,
            updated_at: kk_core::now(),
        };
        let v = UnlockedVault {
            path: path.to_path_buf(),
            master,
            secrets: BTreeMap::new(),
            file,
        };
        v.persist()?;
        Ok((v, recovery))
    }

    /// Unlock with an admin's name and password; returns the user too.
    pub fn unlock_login(
        path: &Path,
        name: &str,
        password: &str,
    ) -> Result<(Self, UserInfo), UnlockError> {
        let file = load(path)?;
        let Some(u) = find(&file.users, name) else {
            return Err(UnlockError::WrongCredentials);
        };
        let u = u.clone();
        match &u.key {
            Some(w) => {
                let master = unwrap_master(password.as_bytes(), w, &u.key_aad())?
                    .ok_or(UnlockError::WrongCredentials)?;
                let mut v = Self::finish(path, master, file)?;
                // Fill in what a migrated admin lacks, now that we have the password.
                v.complete_user(&u.id, password)?;
                let info = v.user(&u.id).expect("user exists");
                Ok((v, info))
            }
            None => match &u.verifier {
                Some(ver) if check_verifier(password, ver)? => Err(UnlockError::CannotUnlock),
                _ => Err(UnlockError::WrongCredentials),
            },
        }
    }

    pub fn unlock_recovery(path: &Path, recovery_key: &str) -> Result<Self, UnlockError> {
        let file = load(path)?;
        let norm = normalize_recovery(recovery_key);
        let master = unwrap_master(norm.as_bytes(), &file.recovery, AAD_RECOVERY)?
            .ok_or(UnlockError::WrongCredentials)?;
        Ok(Self::finish(path, master, file)?)
    }

    fn finish(path: &Path, master: Zeroizing<[u8; 32]>, file: VaultFile) -> Result<Self> {
        let plain = open(&master, &file.secrets, AAD_SECRETS)
            .context("vault secrets do not decrypt (corrupt?)")?;
        let secrets: BTreeMap<String, String> =
            serde_json::from_slice(&plain).context("parse secrets")?;
        Ok(UnlockedVault {
            path: path.to_path_buf(),
            master,
            secrets,
            file,
        })
    }

    // ------------------------------------------------------------ users

    pub fn users(&self) -> Vec<UserInfo> {
        self.file.users.iter().map(UserRecord::info).collect()
    }

    pub fn user(&self, id: &str) -> Option<UserInfo> {
        self.file
            .users
            .iter()
            .find(|u| u.id == id)
            .map(UserRecord::info)
    }

    fn kdf(&self) -> KdfParams {
        self.file.recovery.kdf
    }

    /// Check a login while unlocked. Also completes the account: a verifier
    /// for a migrated admin, a key wrap for a member who was made admin.
    pub fn login(&mut self, name: &str, password: &str) -> Result<Option<UserInfo>> {
        let Some(u) = find(&self.file.users, name).cloned() else {
            return Ok(None);
        };
        let ok = match (&u.verifier, &u.key) {
            (Some(v), _) => check_verifier(password, v)?,
            (None, Some(w)) => unwrap_master(password.as_bytes(), w, &u.key_aad())?
                .is_some_and(|m| m.as_ref() == self.master.as_ref()),
            (None, None) => false,
        };
        if !ok {
            return Ok(None);
        }
        self.complete_user(&u.id, password)?;
        Ok(self.user(&u.id))
    }

    /// Check a user's own password (for changing it, or rotating the
    /// recovery key).
    pub fn verify(&self, id: &str, password: &str) -> Result<bool> {
        let Some(u) = self.file.users.iter().find(|u| u.id == id) else {
            return Ok(false);
        };
        match (&u.verifier, &u.key) {
            (Some(v), _) => check_verifier(password, v),
            (None, Some(w)) => Ok(unwrap_master(password.as_bytes(), w, &u.key_aad())?
                .is_some_and(|m| m.as_ref() == self.master.as_ref())),
            (None, None) => Ok(false),
        }
    }

    fn complete_user(&mut self, id: &str, password: &str) -> Result<()> {
        let kdf = self.kdf();
        let master = *self.master;
        let u = self
            .file
            .users
            .iter_mut()
            .find(|u| u.id == id)
            .context("no such user")?;
        let mut changed = false;
        if u.verifier.is_none() {
            u.verifier = Some(make_verifier(password, kdf)?);
            changed = true;
        }
        if u.role == Role::Admin && (u.key.is_none() || u.legacy_key) {
            u.key = Some(make_wrap(
                password.as_bytes(),
                &master,
                &user_key_aad(&u.id),
                kdf,
            )?);
            u.legacy_key = false;
            changed = true;
        }
        if changed {
            self.persist()?;
        }
        Ok(())
    }

    pub fn add_user(&mut self, name: &str, role: Role, password: &str) -> Result<UserInfo> {
        let name = validate_user_name(name)?;
        validate_password(password)?;
        if find(&self.file.users, &name).is_some() {
            bail!("there is already a user called {name}");
        }
        let kdf = self.kdf();
        let id = new_user_id();
        let key = match role {
            Role::Admin => Some(make_wrap(
                password.as_bytes(),
                &self.master,
                &user_key_aad(&id),
                kdf,
            )?),
            Role::Member => None,
        };
        self.file.users.push(UserRecord {
            verifier: Some(make_verifier(password, kdf)?),
            key,
            id: id.clone(),
            name,
            role,
            created_at: kk_core::now(),
            legacy_key: false,
        });
        self.persist()?;
        Ok(self.user(&id).expect("just added"))
    }

    /// Set a user's password (their own change, an admin's reset, or
    /// recovery).
    pub fn set_password(&mut self, id: &str, password: &str) -> Result<()> {
        validate_password(password)?;
        let kdf = self.kdf();
        let master = *self.master;
        let u = self
            .file
            .users
            .iter_mut()
            .find(|u| u.id == id)
            .context("no such user")?;
        u.verifier = Some(make_verifier(password, kdf)?);
        if u.role == Role::Admin {
            u.key = Some(make_wrap(
                password.as_bytes(),
                &master,
                &user_key_aad(id),
                kdf,
            )?);
            u.legacy_key = false;
        }
        self.persist()
    }

    /// Change a user's name or role. Making someone a member drops
    /// their key wrap at once; making someone an admin gives them one at
    /// their next login (it needs their password).
    pub fn update_user(
        &mut self,
        id: &str,
        name: Option<&str>,
        role: Option<Role>,
    ) -> Result<UserInfo> {
        let new_name = name.map(validate_user_name).transpose()?;
        if let Some(n) = &new_name {
            if find(&self.file.users, n).is_some_and(|u| u.id != id) {
                bail!("there is already a user called {n}");
            }
        }
        let mut users = self.file.users.clone();
        let u = users
            .iter_mut()
            .find(|u| u.id == id)
            .context("no such user")?;
        if let Some(n) = new_name {
            u.name = n;
        }
        if let Some(r) = role {
            u.role = r;
            if r == Role::Member {
                u.key = None;
                u.legacy_key = false;
            }
        }
        check_admins(&users)?;
        self.save_accounts(users, (role == Some(Role::Member)).then_some(id))?;
        Ok(self.user(id).expect("exists"))
    }

    pub fn remove_user(&mut self, id: &str) -> Result<()> {
        let users: Vec<UserRecord> = self
            .file
            .users
            .iter()
            .filter(|u| u.id != id)
            .cloned()
            .collect();
        if users.len() == self.file.users.len() {
            bail!("no such user");
        }
        check_admins(&users)?;
        self.save_accounts(users, Some(id))
    }

    // Revoke grants in the same atomic vault update as the role change.
    fn save_accounts(&mut self, users: Vec<UserRecord>, revoke: Option<&str>) -> Result<()> {
        let mut accounts = self.github_accounts()?;
        let before = accounts.len();
        accounts.retain(|a| Some(a.admin.as_str()) != revoke);
        let mut changed = accounts.len() != before;
        for a in &mut accounts {
            let count = a.grants.len();
            a.grants.retain(|g| Some(g.owner.as_str()) != revoke && Some(g.admin.as_str()) != revoke);
            if a.grants.len() != count {
                a.touch();
                changed = true;
            }
        }
        let previous = std::mem::replace(&mut self.file.users, users);
        let result = if changed { self.save_github_accounts(&accounts) } else { self.persist() };
        if result.is_err() {
            self.file.users = previous;
        }
        result
    }

    /// Replace the recovery key; returns the new one.
    pub fn rotate_recovery(&mut self) -> Result<String> {
        let key = new_recovery_key();
        let kdf = self.file.recovery.kdf;
        self.file.recovery = make_wrap(
            normalize_recovery(&key).as_bytes(),
            &self.master,
            AAD_RECOVERY,
            kdf,
        )?;
        self.persist()?;
        Ok(key)
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        if matches!(name, GITHUB | SSH) {
            return None;
        }
        self.secrets.get(name).map(String::as_str)
    }

    pub fn names(&self) -> Vec<String> {
        self.secrets.keys().filter(|k| !matches!(k.as_str(), GITHUB | SSH)).cloned().collect()
    }

    pub fn github_accounts(&self) -> Result<Vec<GitHubAccount>> {
        let Some(data) = self.secrets.get(GITHUB) else { return Ok(Vec::new()) };
        if let Ok(accounts) = serde_json::from_str::<Vec<GitHubAccount>>(data) {
            return Ok(accounts);
        }
        // Upgrade on the next successful write. Never combine credentials on
        // login name alone. Tokens for the same user can have different scope.
        let links: Vec<GitHubLink> = serde_json::from_str(data).context("Cannot read GitHub connections")?;
        let mut accounts: Vec<GitHubAccount> = Vec::new();
        for mut g in links {
            if let Some(a) = accounts.iter_mut().find(|a| a.admin == g.admin && a.machine == g.machine
                && a.account == g.account && a.token == g.token)
            {
                g.token.zeroize();
                a.grants.push(g);
            } else {
                let mut a = GitHubAccount::default();
                a.revision = g.revision.clone();
                a.admin = g.admin.clone();
                a.machine = g.machine.clone();
                a.account = g.account.clone();
                a.token = std::mem::take(&mut g.token);
                a.grants.push(g);
                accounts.push(a);
            }
        }
        Ok(accounts)
    }

    /// Make the change durable or restore the old grants in memory.
    pub fn save_github_accounts(&mut self, accounts: &[GitHubAccount]) -> Result<()> {
        let value = serde_json::to_string(accounts)?;
        self.save_reserved(GITHUB, value)
    }

    /// Private SSH data is never an engine secret or a general API key.
    pub fn ssh_data(&self) -> &str {
        self.secrets.get(SSH).map(String::as_str).unwrap_or("[]")
    }

    pub fn save_ssh_data(&mut self, data: String) -> Result<()> {
        self.save_reserved(SSH, data)
    }

    fn save_reserved(&mut self, name: &str, value: String) -> Result<()> {
        let old = self.secrets.insert(name.into(), value);
        if let Err(error) = self.persist() {
            if let Some(mut rejected) = self.secrets.remove(name) {
                rejected.zeroize();
            }
            if let Some(previous) = old {
                self.secrets.insert(name.into(), previous);
            }
            return Err(error);
        }
        if let Some(mut previous) = old {
            previous.zeroize();
        }
        Ok(())
    }

    pub fn set(&mut self, name: &str, value: &str) -> Result<()> {
        anyhow::ensure!(kk_core::valid_ident(name), "invalid secret name {name:?}");
        self.secrets.insert(name.to_string(), value.to_string());
        self.persist()
    }

    pub fn remove(&mut self, name: &str) -> Result<bool> {
        anyhow::ensure!(name != SSH, "Use Remote machines to remove an SSH connection.");
        anyhow::ensure!(name != GITHUB, "Use Settings → GitHub to disconnect a repository.");
        let had = self.secrets.remove(name).is_some();
        if had {
            self.persist()?;
        }
        Ok(had)
    }

    fn persist(&self) -> Result<()> {
        let mut file = self.file.clone();
        let plain = Zeroizing::new(serde_json::to_vec(&self.secrets)?);
        file.secrets = seal(&self.master, &plain, AAD_SECRETS)?;
        file.updated_at = kk_core::now();
        let text = serde_json::to_vec_pretty(&file)?;
        write_atomic_mode(&self.path, &text, Some(0o600))
    }
}

fn find<'a>(users: &'a [UserRecord], name: &str) -> Option<&'a UserRecord> {
    let n = name.trim().to_ascii_lowercase();
    users.iter().find(|u| u.name == n)
}

/// Someone must always be able to unlock KodoKuru after a restart.
fn check_admins(users: &[UserRecord]) -> Result<()> {
    if !users
        .iter()
        .any(|u| u.role == Role::Admin && u.key.is_some())
    {
        bail!("KodoKuru needs at least one admin who can unlock it (an admin who has logged in since becoming admin)");
    }
    Ok(())
}

pub fn validate_password(pw: &str) -> Result<()> {
    if pw.chars().count() < 8 {
        bail!("password must be at least 8 characters");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: KdfParams = KdfParams::TEST;

    #[test]
    fn create_unlock_change_recover() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("vault.json");
        let (mut v, recovery) = UnlockedVault::create(&p, "Ada", "correct horse", K).unwrap();
        v.set("omlx", "sk-local-123").unwrap();
        let ada = v.users()[0].clone();
        assert_eq!(ada.name, "ada");
        assert!(ada.is_admin() && ada.can_unlock);
        drop(v);

        assert!(matches!(
            UnlockedVault::unlock_login(&p, "ada", "wrong password"),
            Err(UnlockError::WrongCredentials)
        ));
        assert!(matches!(
            UnlockedVault::unlock_login(&p, "nobody", "correct horse"),
            Err(UnlockError::WrongCredentials)
        ));
        let (mut v, who) = UnlockedVault::unlock_login(&p, " ADA ", "correct horse").unwrap();
        assert_eq!(who.id, ada.id);
        assert_eq!(v.get("omlx"), Some("sk-local-123"));
        assert!(v.verify(&ada.id, "correct horse").unwrap());
        assert!(!v.verify(&ada.id, "nope nope").unwrap());

        v.set_password(&ada.id, "new password!").unwrap();
        drop(v);
        assert!(UnlockedVault::unlock_login(&p, "ada", "correct horse").is_err());
        let (v, _) = UnlockedVault::unlock_login(&p, "ada", "new password!").unwrap();
        assert_eq!(v.get("omlx"), Some("sk-local-123"));
        drop(v);

        // Recovery key works, with sloppy formatting.
        let sloppy = recovery.to_lowercase().replace('-', " ");
        let v = UnlockedVault::unlock_recovery(&p, &sloppy).unwrap();
        assert_eq!(v.get("omlx"), Some("sk-local-123"));
    }

    #[test]
    fn members_log_in_but_cannot_unlock() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("vault.json");
        let (mut v, _) = UnlockedVault::create(&p, "admin", "admin-pass", K).unwrap();
        let bob = v.add_user("bob", Role::Member, "bob-pass-1").unwrap();
        assert!(!bob.can_unlock);
        assert!(
            v.add_user("BOB", Role::Member, "whatever1").is_err(),
            "names are unique, case-insensitively"
        );
        assert!(v.add_user("bad name", Role::Member, "whatever1").is_err());
        // While unlocked, members log in.
        assert_eq!(
            v.login("bob", "bob-pass-1").unwrap().map(|u| u.id),
            Some(bob.id.clone())
        );
        assert!(v.login("bob", "wrong-pass").unwrap().is_none());
        drop(v);
        // While locked, a member's right password says "an admin must log in".
        assert!(matches!(
            UnlockedVault::unlock_login(&p, "bob", "bob-pass-1"),
            Err(UnlockError::CannotUnlock)
        ));
        assert!(matches!(
            UnlockedVault::unlock_login(&p, "bob", "wrong-pass"),
            Err(UnlockError::WrongCredentials)
        ));
        // The file has no key wrap for bob at all.
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        let rec = raw["users"]
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["name"] == "bob")
            .unwrap();
        assert!(rec.get("key").is_none());
        assert_eq!(users(&p).unwrap().len(), 2);
    }

    #[test]
    fn promote_demote_and_last_admin() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("vault.json");
        let (mut v, _) = UnlockedVault::create(&p, "admin", "admin-pass", K).unwrap();
        let admin = v.users()[0].id.clone();
        let bob = v.add_user("bob", Role::Member, "bob-pass-1").unwrap().id;
        // The only admin can't be removed or demoted.
        assert!(v.remove_user(&admin).is_err());
        assert!(v.update_user(&admin, None, Some(Role::Member)).is_err());
        // Promoting bob: admin now, but no key until he logs in.
        let b = v.update_user(&bob, None, Some(Role::Admin)).unwrap();
        assert!(b.is_admin() && !b.can_unlock);
        assert!(
            v.update_user(&admin, None, Some(Role::Member)).is_err(),
            "bob can't unlock yet"
        );
        assert!(v.login("bob", "bob-pass-1").unwrap().unwrap().can_unlock);
        drop(v);
        let (mut v, who) = UnlockedVault::unlock_login(&p, "bob", "bob-pass-1").unwrap();
        assert_eq!(who.id, bob);
        // Now the first admin can be demoted: their key wrap is dropped.
        let a = v.update_user(&admin, None, Some(Role::Member)).unwrap();
        assert!(!a.can_unlock && !a.is_admin());
        drop(v);
        assert!(matches!(
            UnlockedVault::unlock_login(&p, "admin", "admin-pass"),
            Err(UnlockError::CannotUnlock)
        ));
        let (mut v, _) = UnlockedVault::unlock_login(&p, "bob", "bob-pass-1").unwrap();
        v.remove_user(&admin).unwrap();
        assert_eq!(v.users().len(), 1);
        v.update_user(&bob, Some("robert"), None).unwrap();
        assert!(v.login("robert", "bob-pass-1").unwrap().is_some());
    }

    #[test]
    fn migrates_a_version_1_vault() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("vault.json");
        // Build a version-1 file by hand.
        let mut master = Zeroizing::new([0u8; 32]);
        rand::thread_rng().fill_bytes(master.as_mut());
        let mut secrets = BTreeMap::new();
        secrets.insert("k".to_string(), "v1-secret".to_string());
        let v1 = serde_json::json!({
            "version": 1,
            "password": make_wrap(b"old password", &master, AAD_PASSWORD, K).unwrap(),
            "recovery": make_wrap(b"RECOVERY", &master, AAD_RECOVERY, K).unwrap(),
            "secrets": seal(&master, &serde_json::to_vec(&secrets).unwrap(), AAD_SECRETS).unwrap(),
            "updated_at": kk_core::now(),
        });
        std::fs::write(&p, serde_json::to_vec(&v1).unwrap()).unwrap();
        let before = users(&p).unwrap();
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].name, "admin");
        assert_eq!(
            users(&p).unwrap()[0].id,
            before[0].id,
            "migration is saved, so the id is stable"
        );
        let (v, who) = UnlockedVault::unlock_login(&p, "admin", "old password").unwrap();
        assert_eq!(who.id, before[0].id);
        assert_eq!(v.get("k"), Some("v1-secret"));
        drop(v);
        // The first login re-wrapped the key with version-2 associated data.
        let raw = std::fs::read_to_string(&p).unwrap();
        assert!(!raw.contains("legacy_key"));
        let (_v, _) = UnlockedVault::unlock_login(&p, "admin", "old password").unwrap();
        assert!(UnlockedVault::unlock_recovery(&p, "recovery").is_ok());
    }

    #[test]
    fn file_contains_no_plaintext() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("vault.json");
        let (mut v, _) = UnlockedVault::create(&p, "admin", "password123", K).unwrap();
        v.set("key", "super-secret-value").unwrap();
        v.add_user("carol", Role::Member, "carol-password").unwrap();
        let raw = std::fs::read_to_string(&p).unwrap();
        assert!(!raw.contains("super-secret-value"));
        assert!(!raw.contains("password123"));
        assert!(!raw.contains("carol-password"));
    }

    #[test]
    fn short_password_rejected() {
        let dir = tempfile::tempdir().unwrap();
        assert!(UnlockedVault::create(&dir.path().join("v.json"), "admin", "short", K).is_err());
    }
}
