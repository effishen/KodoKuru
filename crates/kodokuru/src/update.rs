//! Self-update from GitHub releases. The app folder holds only the binary,
//! so replacing it never touches user data. The previous binary is kept as
//! `kodokuru.prev` for rollback.
//!
//! Release assets: `kodokuru-<arch>-<os>.tar.gz` containing `kodokuru`, plus
//! `release-manifest.json` and `release-manifest.sig.json`. An update is
//! installed only if the manifest carries valid Ed25519 **and** ML-DSA-65
//! signatures from a trusted release key, is not older than what is running
//! or was accepted before, and lists the archive's exact size and SHA-256
//! (see `kk_core::release`). The download location is not trusted.

use anyhow::{bail, Context, Result};
use kk_core::release::{self, PublicKey, Signature};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

/// Trust and rollback state, kept in the home folder.
#[derive(Default, Serialize, Deserialize)]
pub struct UpdateState {
    /// Newest release version ever accepted (rollback protection).
    #[serde(default)]
    pub newest_accepted: Option<String>,
    /// Keys added by signed manifests (rotation).
    #[serde(default)]
    pub added_keys: Vec<PublicKey>,
    #[serde(default)]
    pub revoked_keys: Vec<String>,
}

impl UpdateState {
    fn path(home: &Path) -> std::path::PathBuf {
        home.join("update-state.json")
    }
    pub fn load(home: &Path) -> Self {
        std::fs::read_to_string(Self::path(home))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }
    fn save(&self, home: &Path) -> Result<()> {
        kk_home::write_atomic(
            &Self::path(home),
            serde_json::to_string_pretty(self)?.as_bytes(),
        )
    }
    pub fn trusted(&self) -> Vec<PublicKey> {
        let mut k = release::builtin_keys();
        k.extend(self.added_keys.iter().cloned());
        k
    }
    /// Record an accepted manifest: newest version, key rotation.
    fn accept(&mut self, m: &release::Manifest) {
        if self
            .newest_accepted
            .as_deref()
            .is_none_or(|n| release::version_lt(n, &m.version))
        {
            self.newest_accepted = Some(m.version.clone());
        }
        for k in &m.add_keys {
            if !self.added_keys.iter().any(|x| x.id == k.id) {
                self.added_keys.push(k.clone());
            }
        }
        for r in &m.revoke_keys {
            if !self.revoked_keys.contains(r) {
                self.revoked_keys.push(r.clone());
            }
        }
    }
}

pub enum Outcome {
    Updated(String),
    /// A newer, installable release exists (check only).
    Available(String),
    UpToDate,
    Skipped(String),
}

fn parse_version(v: &str) -> Option<Vec<u64>> {
    let v = v.trim().trim_start_matches('v');
    let core = v.split(['-', '+']).next()?;
    core.split('.').map(|p| p.parse().ok()).collect()
}

pub fn newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

pub fn asset_name() -> String {
    format!(
        "kodokuru-{}-{}.tar.gz",
        std::env::consts::ARCH,
        std::env::consts::OS
    )
}

/// Look for a newer release; with `install`, also verify and install it.
/// Installing is always a deliberate step (`kodokuru update`, or answering
/// yes at start); a plain start only checks.
pub async fn check_and_install(
    home: &Path,
    repo: &str,
    force: bool,
    install: bool,
) -> Result<Outcome> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let exe_s = exe.to_string_lossy();
    let source_build = exe_s.contains("/target/debug/") || exe_s.contains("/target/release/");
    // In a source checkout run through kodokuru.sh, git pull is the update.
    if source_build && (!force || std::env::var_os("KODOKURU_LAUNCHER").is_some()) {
        let why = if std::env::var_os("KODOKURU_LAUNCHER").is_some() {
            "source checkout: kodokuru.sh checks for updates with git and asks before pulling"
        } else {
            "running from a source build (use ./kodokuru.sh, or git pull && cargo build)"
        };
        return Ok(Outcome::Skipped(why.into()));
    }
    let http = reqwest::Client::builder()
        .user_agent(format!("kodokuru/{}", kk_core::VERSION))
        .timeout(Duration::from_secs(20))
        .build()?;
    let resp = http
        .get(format!(
            "https://api.github.com/repos/{repo}/releases/latest"
        ))
        .send()
        .await?;
    if resp.status().as_u16() == 404 {
        return Ok(Outcome::Skipped("no published releases yet".into()));
    }
    let rel: serde_json::Value = resp.error_for_status()?.json().await?;
    let tag = rel["tag_name"].as_str().unwrap_or_default().to_string();
    if !newer(&tag, kk_core::VERSION) {
        return Ok(Outcome::UpToDate);
    }
    let name = asset_name();
    let find = |n: &str| {
        rel["assets"]
            .as_array()
            .and_then(|a| a.iter().find(|x| x["name"] == n))
            .and_then(|x| x["browser_download_url"].as_str().map(str::to_string))
    };
    let Some(url) = find(&name) else {
        return Ok(Outcome::Skipped(format!("release {tag} has no {name}")));
    };
    let mut state = UpdateState::load(home);
    let trusted = state.trusted();
    if trusted.is_empty() {
        return Ok(Outcome::Skipped(
            "this build trusts no release-signing keys, so it never installs downloaded binaries; update with git (kodokuru.sh)".into(),
        ));
    }
    let (Some(man_url), Some(sig_url)) = (
        find("release-manifest.json"),
        find("release-manifest.sig.json"),
    ) else {
        bail!("release {tag} is not signed (no release-manifest.json / .sig.json); refusing to install it");
    };
    if !install {
        return Ok(Outcome::Available(tag));
    }
    let dl = reqwest::Client::builder()
        .user_agent("kodokuru")
        .timeout(Duration::from_secs(600))
        .build()?;
    let man_bytes = dl
        .get(man_url)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    let sig: Signature = dl
        .get(sig_url)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let manifest = release::verify(&man_bytes, &sig, &trusted, &state.revoked_keys)
        .context("release signature check failed")?;
    release::check_not_rollback(
        &manifest,
        kk_core::VERSION,
        state.newest_accepted.as_deref(),
    )?;
    let bytes = dl
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    release::check_artifact(&manifest, &name, &bytes)?;
    state.accept(&manifest);
    state.save(home)?;
    let dir = exe.parent().context("binary has no folder")?;
    let staged = dir.join(".kodokuru.new");
    {
        let gz = flate2::read::GzDecoder::new(&bytes[..]);
        let mut ar = tar::Archive::new(gz);
        let mut found = false;
        for entry in ar.entries()? {
            let mut e = entry?;
            if e.path()?.file_name().is_some_and(|n| n == "kodokuru") {
                e.unpack(&staged).with_context(|| {
                    format!("cannot write into {} (is it writable?)", dir.display())
                })?;
                found = true;
                break;
            }
        }
        if !found {
            bail!("archive does not contain a kodokuru binary");
        }
    }
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    let prev = dir.join("kodokuru.prev");
    let _ = std::fs::remove_file(&prev);
    std::fs::hard_link(&exe, &prev).or_else(|_| std::fs::copy(&exe, &prev).map(|_| ()))?;
    std::fs::rename(&staged, &exe)?;
    Ok(Outcome::Updated(tag))
}

/// Replace this process with the (new) binary, same arguments.
pub fn reexec() -> Result<()> {
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let err = std::process::Command::new(exe)
        .args(args)
        .env("KODOKURU_UPDATED", "1")
        .exec();
    Err(err.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(newer("v0.2.0", "0.1.9"));
        assert!(newer("0.10.0", "0.9.0"));
        assert!(!newer("v0.1.0", "0.1.0"));
        assert!(!newer("garbage", "0.1.0"));
        assert!(newer("1.0.0-rc1", "0.9.9"));
    }
}
