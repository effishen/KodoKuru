//! Setting Claude Code up from the web interface: install it into the
//! KodoKuru home, and sign it in.
//!
//! **Install.** Anthropic publishes the native `claude` program for each
//! platform as an npm package (`@anthropic-ai/claude-code-linux-x64`, …).
//! KodoKuru downloads that package from the npm registry over TLS, checks
//! the SHA-512 the registry publishes for it, and unpacks only the program
//! into `<home>/tools/claude-code/<version>/claude` (`current` points to the
//! one in use). No npm or Node.js is needed, and the install moves with the
//! home folder. Nothing is installed until the user asks.
//!
//! **Sign-in.** `claude auth login` prints Anthropic's sign-in link and then
//! reads the code the user gets after approving it. KodoKuru runs that
//! command, shows the link in the browser and passes the pasted code to it.
//! The official program does the sign-in and keeps the credentials in its
//! config folder; KodoKuru never stores or logs the code or any token.

use anyhow::{bail, Context, Result};
use kk_core::*;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const REGISTRY: &str = "https://registry.npmjs.org";

/// Where KodoKuru installs Claude Code.
pub fn tools_dir(home_root: &Path) -> PathBuf {
    home_root.join("tools").join("claude-code")
}

/// The Claude Code program KodoKuru installed, if any.
pub fn managed_program(home_root: &Path) -> Option<PathBuf> {
    let p = tools_dir(home_root).join("current").join("claude");
    p.is_file().then_some(p)
}

/// The npm package with the native program for this machine.
pub fn platform_package() -> Result<String> {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        a => bail!("Claude Code is not published for {a}"),
    };
    anyhow::ensure!(
        std::env::consts::OS == "linux",
        "KodoKuru installs Claude Code on Linux only"
    );
    let musl = std::fs::read_dir("/lib")
        .map(|d| {
            d.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("ld-musl"))
        })
        .unwrap_or(false);
    Ok(format!(
        "@anthropic-ai/claude-code-linux-{arch}{}",
        if musl { "-musl" } else { "" }
    ))
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct InstallJob {
    /// idle | running | done | error
    pub state: String,
    pub message: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub version: Option<String>,
}

/// A sign-in in progress: the `claude auth login` process waiting for the code.
struct Login {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    output: Arc<Mutex<String>>,
    url: String,
}

#[derive(Default)]
pub struct Setup {
    job: Mutex<InstallJob>,
    login: tokio::sync::Mutex<Option<Login>>,
}

/// The latest published version and its download (`channel`: latest or stable).
pub async fn latest(http: &reqwest::Client, channel: &str) -> Result<(String, String, String)> {
    anyhow::ensure!(
        matches!(channel, "latest" | "stable"),
        "channel must be latest or stable"
    );
    let pkg = platform_package()?;
    let url = format!("{REGISTRY}/{}/{channel}", pkg.replacen('/', "%2f", 1));
    let meta: serde_json::Value = http
        .get(&url)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await
        .context("registry answer")?;
    let version = meta["version"]
        .as_str()
        .context("no version in the registry answer")?
        .to_string();
    let tarball = meta["dist"]["tarball"]
        .as_str()
        .context("no tarball")?
        .to_string();
    let integrity = meta["dist"]["integrity"]
        .as_str()
        .context("no integrity hash")?
        .to_string();
    anyhow::ensure!(
        tarball.starts_with(&format!("{REGISTRY}/")),
        "unexpected download location {tarball}"
    );
    anyhow::ensure!(
        integrity.starts_with("sha512-"),
        "unexpected integrity format"
    );
    Ok((version, tarball, integrity))
}

/// The latest published version (for "update available").
pub async fn latest_version(channel: &str) -> Result<String> {
    kk_core::crypto::install();
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()?;
    Ok(latest(&http, channel).await?.0)
}

/// Sign Claude Code out (`claude auth logout`).
pub fn logout(home_root: &Path, engine: &EngineConfig) -> Result<()> {
    let out = crate::claude::plain_command(home_root, engine)?
        .args(["auth", "logout"])
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "sign-out failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(())
}

impl Setup {
    pub fn job(&self) -> InstallJob {
        let j = self.job.lock().unwrap().clone();
        if j.state.is_empty() {
            InstallJob {
                state: "idle".into(),
                ..j
            }
        } else {
            j
        }
    }

    fn set(&self, f: impl FnOnce(&mut InstallJob)) {
        f(&mut self.job.lock().unwrap());
    }

    /// Start installing (or updating) in the background.
    pub fn start_install(self: &Arc<Self>, home_root: PathBuf, channel: String) -> Result<()> {
        {
            let mut j = self.job.lock().unwrap();
            anyhow::ensure!(j.state != "running", "an install is already running");
            *j = InstallJob {
                state: "running".into(),
                message: "looking up the latest version".into(),
                ..Default::default()
            };
        }
        let me = self.clone();
        tokio::spawn(async move {
            match me.install(&home_root, &channel).await {
                Ok(v) => me.set(|j| {
                    j.state = "done".into();
                    j.message = format!("Claude Code {v} installed");
                    j.version = Some(v);
                }),
                Err(e) => me.set(|j| {
                    j.state = "error".into();
                    j.message = format!("{e:#}");
                }),
            }
        });
        Ok(())
    }

    async fn install(&self, home_root: &Path, channel: &str) -> Result<String> {
        use base64::Engine;
        use futures::StreamExt;
        use sha2::{Digest, Sha512};
        kk_core::crypto::install();
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(1800))
            .build()?;
        let (version, tarball, integrity) = latest(&http, channel).await?;
        anyhow::ensure!(valid_ident(&version), "unexpected version {version}");
        let expected = base64::engine::general_purpose::STANDARD
            .decode(&integrity["sha512-".len()..])
            .context("integrity hash")?;
        let dir = tools_dir(home_root);
        std::fs::create_dir_all(&dir)?;
        if managed_program(home_root)
            .is_some_and(|_| installed_version(home_root).as_deref() == Some(version.as_str()))
        {
            return Ok(version);
        }
        self.set(|j| j.message = format!("downloading Claude Code {version}"));
        let resp = http.get(&tarball).send().await?.error_for_status()?;
        let total = resp.content_length().unwrap_or(0);
        self.set(|j| j.total_bytes = total);
        let tmp = dir.join(".download.tgz");
        let mut file = tokio::fs::File::create(&tmp).await?;
        let mut hasher = Sha512::new();
        let mut done = 0u64;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.context("download interrupted")?;
            hasher.update(&chunk);
            file.write_all(&chunk).await?;
            done += chunk.len() as u64;
            self.set(|j| j.done_bytes = done);
        }
        file.flush().await?;
        drop(file);
        if hasher.finalize().as_slice() != expected.as_slice() {
            let _ = std::fs::remove_file(&tmp);
            bail!("the download does not match the checksum the npm registry publishes; nothing was installed");
        }
        self.set(|j| j.message = "verified; unpacking".into());
        let dest = dir.join(&version);
        let staging = dir.join(format!(".{version}.staging"));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging)?;
        let tmp2 = tmp.clone();
        let staging2 = staging.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let f = std::fs::File::open(&tmp2)?;
            let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(f));
            let mut found = false;
            for entry in ar.entries()? {
                let mut entry = entry?;
                if entry.path()?.as_ref() == Path::new("package/claude") {
                    let out = staging2.join("claude");
                    entry.unpack(&out)?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o755))?;
                    }
                    found = true;
                }
            }
            anyhow::ensure!(found, "the package has no claude program");
            Ok(())
        })
        .await??;
        let _ = std::fs::remove_file(&tmp);
        // It must run and report the version it claims to be.
        let out = tokio::process::Command::new(staging.join("claude"))
            .arg("--version")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .output()
            .await?;
        let reported = String::from_utf8_lossy(&out.stdout);
        anyhow::ensure!(
            reported.contains(&version),
            "the installed program reports {:?}, expected {version}",
            reported.trim()
        );
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::rename(&staging, &dest)?;
        // Switch `current` atomically, keep the previous version for now.
        let link = dir.join("current");
        let tmp_link = dir.join(".current.tmp");
        let _ = std::fs::remove_file(&tmp_link);
        std::os::unix::fs::symlink(&version, &tmp_link)?;
        let previous = std::fs::read_link(&link).ok();
        std::fs::rename(&tmp_link, &link)?;
        for e in std::fs::read_dir(&dir)?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let keep = name == version
                || name == "current"
                || previous
                    .as_ref()
                    .is_some_and(|p| p.as_os_str() == name.as_str());
            if !keep && e.path().is_dir() {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        Ok(version)
    }

    /// Start `claude auth login` and return Anthropic's sign-in link.
    pub async fn start_login(
        &self,
        home_root: &Path,
        engine: &EngineConfig,
        console: bool,
    ) -> Result<String> {
        let mut slot = self.login.lock().await;
        if let Some(mut old) = slot.take() {
            let _ = old.child.kill().await;
        }
        let mut cmd: tokio::process::Command =
            crate::claude::plain_command(home_root, engine)?.into();
        cmd.args([
            "auth",
            "login",
            if console { "--console" } else { "--claudeai" },
        ])
        .env("BROWSER", "true") // no browser on this machine: just print the link
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
        let mut child = cmd.spawn().context("starting `claude auth login`")?;
        let stdin = child.stdin.take().context("stdin")?;
        let output = Arc::new(Mutex::new(String::new()));
        for mut r in [
            Box::new(child.stdout.take().context("stdout")?)
                as Box<dyn tokio::io::AsyncRead + Unpin + Send>,
            Box::new(child.stderr.take().context("stderr")?),
        ] {
            let out = output.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                while let Ok(n) = r.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    out.lock()
                        .unwrap()
                        .push_str(&String::from_utf8_lossy(&buf[..n]));
                }
            });
        }
        let mut url = None;
        for _ in 0..300 {
            if let Some(u) = find_url(&output.lock().unwrap()) {
                url = Some(u);
                break;
            }
            if let Ok(Some(status)) = child.try_wait() {
                bail!(
                    "`claude auth login` ended ({status}): {}",
                    clean(&output.lock().unwrap())
                );
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let Some(url) = url else {
            let _ = child.kill().await;
            bail!(
                "Claude Code did not show a sign-in link: {}",
                clean(&output.lock().unwrap())
            );
        };
        *slot = Some(Login {
            child,
            stdin,
            output,
            url: url.clone(),
        });
        Ok(url)
    }

    /// The link of the sign-in waiting for its code, if any.
    pub async fn pending_login(&self) -> Option<String> {
        self.login.lock().await.as_ref().map(|l| l.url.clone())
    }

    /// Pass the code to `claude auth login` and report how it ended.
    pub async fn finish_login(&self, code: &str) -> Result<String> {
        let code = code.trim();
        anyhow::ensure!(
            !code.is_empty() && code.len() < 4096 && !code.contains(['\n', '\r']),
            "paste the code from the sign-in page (one line)"
        );
        let mut login = self
            .login
            .lock()
            .await
            .take()
            .context("no sign-in is in progress; start again")?;
        let before = login.output.lock().unwrap().len();
        login.stdin.write_all(code.as_bytes()).await?;
        login.stdin.write_all(b"\n").await?;
        login.stdin.flush().await?;
        let status = tokio::time::timeout(Duration::from_secs(90), login.child.wait()).await;
        // Let the readers catch the last output.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let after = login.output.lock().unwrap()[before..].to_string();
        match status {
            Ok(Ok(s)) if s.success() => Ok(clean(&after)),
            Ok(Ok(_)) => bail!("sign-in failed: {}", clean(&after)),
            Ok(Err(e)) => bail!("sign-in failed: {e}"),
            Err(_) => {
                let _ = login.child.kill().await;
                bail!(
                    "sign-in did not finish within 90 seconds: {}",
                    clean(&after)
                )
            }
        }
    }

    pub async fn cancel_login(&self) {
        if let Some(mut l) = self.login.lock().await.take() {
            let _ = l.child.kill().await;
        }
    }
}

/// The version of the program `current` points to.
pub fn installed_version(home_root: &Path) -> Option<String> {
    let link = std::fs::read_link(tools_dir(home_root).join("current")).ok()?;
    Some(link.to_string_lossy().into_owned())
}

fn find_url(text: &str) -> Option<String> {
    text.split_whitespace()
        .find(|w| w.starts_with("https://") && w.contains("oauth"))
        .map(|w| w.trim_end_matches(['.', ',', ')']).to_string())
}

/// Output for the UI: printable text only, without links (the code is
/// never echoed by `claude`, and nothing here is logged).
fn clean(s: &str) -> String {
    let t: String = s
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect();
    let lines: Vec<&str> = t
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.contains("https://") && !l.starts_with("Paste code"))
        .collect();
    kk_llm::truncate(&lines.join(" "), 400)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_link_and_messages() {
        let out = "Opening browser to sign in…\nIf the browser didn't open, visit:\nhttps://claude.ai/oauth/authorize?code=true&client_id=x\nPaste code here if prompted > ";
        assert_eq!(
            find_url(out).as_deref(),
            Some("https://claude.ai/oauth/authorize?code=true&client_id=x")
        );
        assert_eq!(find_url("Opening browser"), None);
        assert_eq!(
            clean("Paste code here if prompted > \nLogin successful.\n"),
            "Login successful."
        );
        assert_eq!(
            clean("Couldn't log in: getaddrinfo ENOTFOUND platform.claude.com\n"),
            "Couldn't log in: getaddrinfo ENOTFOUND platform.claude.com"
        );
    }

    /// Downloads ~100 MB from the npm registry: run with `--ignored`.
    #[tokio::test]
    #[ignore]
    async fn installs_the_real_package_verified() {
        let d = tempfile::tempdir().unwrap();
        let s = Arc::new(Setup::default());
        s.start_install(d.path().to_path_buf(), "latest".into())
            .unwrap();
        assert!(
            s.start_install(d.path().to_path_buf(), "latest".into())
                .is_err(),
            "one install at a time"
        );
        for _ in 0..1800 {
            if s.job().state != "running" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let j = s.job();
        assert_eq!(j.state, "done", "{}", j.message);
        assert!(j.total_bytes > 0 && j.done_bytes == j.total_bytes);
        let p = managed_program(d.path()).expect("installed");
        assert_eq!(installed_version(d.path()), j.version);
        let out = std::process::Command::new(&p)
            .arg("--version")
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).contains(j.version.as_deref().unwrap()));
        // A second install of the same version is a no-op.
        s.start_install(d.path().to_path_buf(), "latest".into())
            .unwrap();
        for _ in 0..100 {
            if s.job().state != "running" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(s.job().state, "done");
    }

    /// The real `claude auth login`, in a throwaway home, with a made-up
    /// code: the link comes back, the code is passed on, and the failure is
    /// reported without echoing the code. (Nothing can actually sign in.)
    #[tokio::test]
    async fn browser_sign_in_relays_link_and_code() {
        let Some(_) = std::env::var_os("PATH")
            .filter(|p| std::env::split_paths(p).any(|d| d.join("claude").is_file()))
        else {
            eprintln!("skipped: no claude on PATH");
            return;
        };
        let d = tempfile::tempdir().unwrap();
        let engine: EngineConfig =
            toml::from_str("id = \"claude\"\nbackend = \"claude_code\"").unwrap();
        let s = Setup::default();
        let url = s.start_login(d.path(), &engine, false).await.unwrap();
        assert!(
            url.starts_with("https://") && url.contains("oauth"),
            "{url}"
        );
        assert_eq!(s.pending_login().await.as_deref(), Some(url.as_str()));
        assert!(
            s.finish_login("two\nlines").await.is_err(),
            "codes are one line"
        );
        // The bad input didn't consume the session.
        let s2 = Setup::default();
        let url2 = s2.start_login(d.path(), &engine, false).await.unwrap();
        let err = s2
            .finish_login("MADE-UP-CODE-42")
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("sign-in failed") || err.contains("did not finish"),
            "{err}"
        );
        assert!(
            !err.contains("MADE-UP-CODE-42"),
            "the code is not echoed: {err}"
        );
        assert!(!err.contains(&url2), "no link in messages");
        assert!(s2.pending_login().await.is_none());
        assert!(!d
            .path()
            .join("claude-code")
            .join(".credentials.json")
            .exists());
    }

    #[test]
    fn platform_package_names() {
        let p = platform_package().unwrap();
        assert!(p.starts_with("@anthropic-ai/claude-code-linux-"), "{p}");
    }
}
