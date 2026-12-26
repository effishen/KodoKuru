//! Setting Codex up from the web interface: install it into the KodoKuru
//! home, and sign it in with ChatGPT.
//!
//! **Install.** OpenAI publishes the native `codex` program for each
//! platform in the npm package `@openai/codex`, under the version
//! `<version>-linux-x64` (or `-linux-arm64`). KodoKuru downloads that package
//! from the npm registry over TLS, checks the SHA-512 the registry publishes
//! for it, and installs the CLI and its matching Code Mode host together in
//! `<home>/tools/codex/<version>/`. The `current` link selects that directory.
//! No npm or Node.js is needed, and the install moves with the home folder.
//!
//! **Sign-in.** `codex login --device-auth` prints a link and a one-time
//! code; the user opens the link on any device, signs in to ChatGPT and
//! enters the code, and the program finishes by itself. KodoKuru shows the
//! link and code in the browser and waits. The credentials stay in Codex's
//! own folder (`<home>/codex`); KodoKuru never reads them.

use anyhow::{bail, Context, Result};
use kk_core::*;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const REGISTRY: &str = "https://registry.npmjs.org";
const PACKAGE: &str = "@openai/codex";
const HOST: &str = "codex-code-mode-host";

/// Where KodoKuru installs Codex.
pub fn tools_dir(home_root: &Path) -> PathBuf {
    home_root.join("tools").join("codex")
}

/// The Codex program KodoKuru installed, if any.
pub fn managed_program(home_root: &Path) -> Option<PathBuf> {
    let p = tools_dir(home_root).join("current").join("codex");
    p.is_file().then_some(p)
}

/// The program path has already been resolved by codex::program. Do not
/// infer the layout of a custom command or a system npm wrapper.
pub fn is_managed(home_root: &Path, program: &Path) -> bool {
    managed_program(home_root)
        .and_then(|p| p.canonicalize().ok())
        .as_deref()
        == Some(program)
}

pub fn has_code_mode_host(program: &Path) -> bool {
    executable(&program.with_file_name(HOST))
}

fn executable(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|meta| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            meta.is_file() && meta.len() > 0 && meta.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        meta.is_file()
    })
}

/// The version suffix and the program's path inside the package.
fn platform() -> Result<(&'static str, &'static str)> {
    anyhow::ensure!(
        std::env::consts::OS == "linux",
        "KodoKuru installs Codex on Linux only"
    );
    match std::env::consts::ARCH {
        "x86_64" => Ok((
            "linux-x64",
            "package/vendor/x86_64-unknown-linux-musl/bin/codex",
        )),
        "aarch64" => Ok((
            "linux-arm64",
            "package/vendor/aarch64-unknown-linux-musl/bin/codex",
        )),
        a => bail!("Codex is not published for {a}"),
    }
}

/// The latest version, its platform download and the download's hash.
pub async fn latest(http: &reqwest::Client) -> Result<(String, String, String)> {
    let pkg = PACKAGE.replacen('/', "%2f", 1);
    let meta: serde_json::Value = http
        .get(format!("{REGISTRY}/{pkg}/latest"))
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
    let (tarball, integrity) = package_for(http, &version).await?;
    Ok((version, tarball, integrity))
}

fn valid_version(version: &str) -> bool {
    valid_ident(version) && version.starts_with(|c: char| c.is_ascii_digit())
}

/// Repair resolves the installed version directly, even after a newer release.
async fn package_for(http: &reqwest::Client, version: &str) -> Result<(String, String)> {
    anyhow::ensure!(valid_version(version), "Invalid Codex version.");
    let (suffix, _) = platform()?;
    let pkg = PACKAGE.replacen('/', "%2f", 1);
    let meta: serde_json::Value = http
        .get(format!("{REGISTRY}/{pkg}/{version}-{suffix}"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await
        .context("registry answer")?;
    let expected = format!("{version}-{suffix}");
    anyhow::ensure!(
        meta["name"].as_str() == Some(PACKAGE)
            && meta["version"].as_str() == Some(expected.as_str()),
        "The Codex package does not match this version and platform."
    );
    let tarball = meta["dist"]["tarball"]
        .as_str()
        .context("no tarball")?
        .to_string();
    let integrity = meta["dist"]["integrity"]
        .as_str()
        .context("no integrity hash")?
        .to_string();
    anyhow::ensure!(
        tarball.starts_with(&format!("{REGISTRY}/{PACKAGE}/-/")),
        "unexpected download location {tarball}"
    );
    anyhow::ensure!(
        integrity.starts_with("sha512-"),
        "unexpected integrity format"
    );
    Ok((tarball, integrity))
}

pub async fn latest_version() -> Result<String> {
    kk_core::crypto::install();
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()?;
    Ok(latest(&http).await?.0)
}

/// The version of the program `current` points to.
pub fn installed_version(home_root: &Path) -> Option<String> {
    let link = std::fs::read_link(tools_dir(home_root).join("current")).ok()?;
    Some(link.to_string_lossy().into_owned())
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

/// A device-code sign-in in progress.
#[derive(Debug, Clone, Serialize, Default)]
pub struct LoginState {
    /// idle | waiting | done | error
    pub state: String,
    pub url: Option<String>,
    pub code: Option<String>,
    pub message: String,
}

#[derive(Default)]
pub struct Setup {
    job: Mutex<InstallJob>,
    login: Mutex<LoginState>,
    login_child: tokio::sync::Mutex<Option<tokio::process::Child>>,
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

    pub fn login_state(&self) -> LoginState {
        let l = self.login.lock().unwrap().clone();
        if l.state.is_empty() {
            LoginState {
                state: "idle".into(),
                ..l
            }
        } else {
            l
        }
    }

    fn set(&self, f: impl FnOnce(&mut InstallJob)) {
        f(&mut self.job.lock().unwrap());
    }

    pub fn start_install(self: &Arc<Self>, home_root: PathBuf) -> Result<()> {
        self.start_job(home_root, None)
    }

    pub fn start_repair(self: &Arc<Self>, home_root: PathBuf) -> Result<()> {
        let version = installed_version(&home_root)
            .filter(|v| valid_version(v))
            .context("No managed Codex version to repair. Use Install Codex.")?;
        self.start_job(home_root, Some(version))
    }

    fn start_job(self: &Arc<Self>, home_root: PathBuf, repair: Option<String>) -> Result<()> {
        {
            let mut j = self.job.lock().unwrap();
            anyhow::ensure!(j.state != "running", "an install is already running");
            *j = InstallJob {
                state: "running".into(),
                message: match &repair {
                    Some(v) => format!("Checking the package for Codex {v}"),
                    None => "Checking the latest Codex version".into(),
                },
                ..Default::default()
            };
        }
        let me = self.clone();
        tokio::spawn(async move {
            match me.install(&home_root, repair.as_deref()).await {
                Ok(v) => me.set(|j| {
                    j.state = "done".into();
                    j.message = if repair.is_some() {
                        format!("Repaired Codex {v} and its Code Mode helper.")
                    } else {
                        format!("Codex {v} and its Code Mode helper are ready.")
                    };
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

    async fn install(&self, home_root: &Path, repair: Option<&str>) -> Result<String> {
        use base64::Engine;
        use futures::StreamExt;
        use sha2::{Digest, Sha512};
        kk_core::crypto::install();
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(3600))
            .build()?;
        let (version, tarball, integrity) = match repair {
            Some(v) => {
                let (url, hash) = package_for(&http, v).await?;
                (v.to_string(), url, hash)
            }
            None => latest(&http).await?,
        };
        let (_, inner) = platform()?;
        let expected = base64::engine::general_purpose::STANDARD
            .decode(&integrity["sha512-".len()..])
            .context("integrity hash")?;
        anyhow::ensure!(expected.len() == 64, "Invalid package checksum.");
        let dir = tools_dir(home_root);
        std::fs::create_dir_all(&dir)?;
        let program = dir.join(&version).join("codex");
        if repair.is_none()
            && installed_version(home_root).as_deref() == Some(version.as_str())
            && executable(&program)
            && has_code_mode_host(&program)
        {
            return Ok(version);
        }
        self.set(|j| j.message = format!("Downloading Codex {version} and its Code Mode helper"));
        let resp = http.get(&tarball).send().await?.error_for_status()?;
        let total = resp.content_length().unwrap_or(0);
        self.set(|j| j.total_bytes = total);
        let tmp = dir.join(".download.tgz");
        let _ = std::fs::remove_file(&tmp);
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .await?;
        // Drop the incomplete archive on download, disk or checksum errors too.
        struct Download(PathBuf);
        impl Drop for Download {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _download = Download(tmp.clone());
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
            bail!("The package checksum does not match the registry. Nothing was installed.");
        }
        self.set(|j| j.message = "Checking Codex and its Code Mode helper".into());
        let staging = dir.join(format!(".{version}.staging"));
        let result = install_pair(&dir, &tmp, &staging, inner, &version).await;
        discard_pair(&staging);
        result?;
        Ok(version)
    }

    /// Start `codex login --device-auth`; returns once the link and code
    /// are known. The sign-in then finishes (or fails) in the background.
    pub async fn start_login(
        self: &Arc<Self>,
        home_root: &Path,
        engine: &EngineConfig,
    ) -> Result<LoginState> {
        self.cancel_login().await;
        let mut cmd: tokio::process::Command =
            crate::codex::plain_command(home_root, engine)?.into();
        cmd.args(["login", "--device-auth"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().context("starting `codex login`")?;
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
        // Wait for the link and code.
        let mut found = None;
        for _ in 0..300 {
            let text = strip_ansi(&output.lock().unwrap());
            if text.contains("falling back to browser login") {
                let _ = child.kill().await;
                bail!("device-code sign-in is turned off for this ChatGPT account: turn on \"device code authorization\" in ChatGPT → Settings → Security (or your workspace's permissions), then try again");
            }
            if let Some(f) = parse_device_prompt(&text) {
                found = Some(f);
                break;
            }
            if let Ok(Some(status)) = child.try_wait() {
                bail!("`codex login` ended ({status}): {}", clean(&text));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let Some((url, code)) = found else {
            let _ = child.kill().await;
            bail!(
                "Codex did not show a sign-in code: {}",
                clean(&strip_ansi(&output.lock().unwrap()))
            );
        };
        let state = LoginState {
            state: "waiting".into(),
            url: Some(url),
            code: Some(code),
            message: String::new(),
        };
        *self.login.lock().unwrap() = state.clone();
        *self.login_child.lock().await = Some(child);
        // Finish in the background: the program exits when the user has
        // entered the code (or the code expired after 15 minutes).
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(500)).await;
                let mut g = me.login_child.lock().await;
                let Some(c) = g.as_mut() else { return };
                match c.try_wait() {
                    Ok(None) => continue,
                    Ok(Some(status)) => {
                        g.take();
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        let text = strip_ansi(&output.lock().unwrap());
                        let mut l = me.login.lock().unwrap();
                        if status.success() {
                            *l = LoginState {
                                state: "done".into(),
                                message: "Signed in with ChatGPT.".into(),
                                ..Default::default()
                            };
                        } else {
                            *l = LoginState {
                                state: "error".into(),
                                message: format!("sign-in failed: {}", clean(&text)),
                                ..Default::default()
                            };
                        }
                        return;
                    }
                    Err(e) => {
                        g.take();
                        *me.login.lock().unwrap() = LoginState {
                            state: "error".into(),
                            message: format!("sign-in failed: {e}"),
                            ..Default::default()
                        };
                        return;
                    }
                }
            }
        });
        Ok(state)
    }

    pub async fn cancel_login(&self) {
        if let Some(mut c) = self.login_child.lock().await.take() {
            let _ = c.kill().await;
        }
        *self.login.lock().unwrap() = LoginState::default();
    }
}

/// Extract the two regular files from the verified platform package. Never
/// apply archive paths, links, ownership or permission bits to the data home.
fn unpack_pair(archive: &Path, staging: &Path, inner: &str) -> Result<()> {
    let cli = Path::new(inner);
    let host = cli.with_file_name(HOST);
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(std::fs::File::open(archive)?));
    for entry in ar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        let name = if path.as_ref() == cli {
            "codex"
        } else if path.as_ref() == host.as_path() {
            HOST
        } else {
            continue;
        };
        anyhow::ensure!(entry.header().entry_type().is_file(), "Invalid file for {name}.");
        let mut file = std::fs::File::create_new(staging.join(name))?;
        std::io::copy(&mut entry, &mut file)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o755))?;
        }
    }
    anyhow::ensure!(executable(&staging.join("codex")), "The package has no Codex program.");
    anyhow::ensure!(
        has_code_mode_host(&staging.join("codex")),
        "This package has no Code Mode helper. Use Update to get a complete version."
    );
    Ok(())
}

async fn check_program(path: PathBuf, arg: &str) -> Result<String> {
    let out = tokio::time::timeout(
        Duration::from_secs(15),
        tokio::process::Command::new(path)
            .arg(arg)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await??;
    anyhow::ensure!(out.status.success(), "The program did not start correctly.");
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A repair must never remove the working version first. Exchange the two
/// directories in one filesystem operation. The old pair ends up in staging.
#[cfg(target_os = "linux")]
fn exchange_pair(staging: &Path, dest: &Path) -> Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let a = CString::new(staging.as_os_str().as_bytes())?;
    let b = CString::new(dest.as_os_str().as_bytes())?;
    // SAFETY: both paths are nul-terminated and stay alive for the syscall.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn exchange_pair(_: &Path, _: &Path) -> Result<()> {
    bail!("KodoKuru repairs Codex on Linux only.")
}

// A version directory belongs to the installer only if it contains
// nothing except the two expected program files (or a partial pair).
fn managed_folder(folder: &Path) -> bool {
    folder.symlink_metadata().is_ok_and(|m| m.is_dir())
        && std::fs::read_dir(folder).is_ok_and(|mut entries| {
            entries.all(|e| e.is_ok_and(|e| {
                (e.file_name() == "codex" || e.file_name() == HOST)
                    && e.file_type().is_ok_and(|kind| kind.is_file())
            }))
        })
}

fn discard_pair(folder: &Path) {
    if managed_folder(folder) {
        let _ = std::fs::remove_file(folder.join("codex"));
        let _ = std::fs::remove_file(folder.join(HOST));
        let _ = std::fs::remove_dir(folder);
    }
}

async fn install_pair(
    dir: &Path,
    archive: &Path,
    staging: &Path,
    inner: &'static str,
    version: &str,
) -> Result<()> {
    discard_pair(staging);
    std::fs::create_dir(staging)?;
    let (src, stage) = (archive.to_owned(), staging.to_owned());
    tokio::task::spawn_blocking(move || unpack_pair(&src, &stage, inner)).await??;

    let reported = check_program(staging.join("codex"), "--version")
        .await
        .context("Codex failed its startup check")?;
    anyhow::ensure!(
        reported.split_whitespace().last() == Some(version),
        "The program does not report Codex {version}."
    );
    // The host supports --help but does not implement --version.
    let help = check_program(staging.join(HOST), "--help")
        .await
        .context("The Code Mode helper failed its startup check")?;
    anyhow::ensure!(help.contains(HOST), "The Code Mode helper did not identify itself.");

    let dest = dir.join(version);
    let link = dir.join("current");
    let previous = std::fs::read_link(&link).ok();
    match dest.symlink_metadata() {
        Ok(_) => {
            anyhow::ensure!(
                managed_folder(&dest),
                "The Codex folder contains unexpected files or links. Check it before you retry."
            );
            exchange_pair(staging, &dest).context("Cannot replace this Codex version safely")?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::rename(staging, &dest)?,
        Err(e) => return Err(e.into()),
    }
    if previous.as_deref() == Some(Path::new(version)) {
        return Ok(());
    }
    let tmp_link = dir.join(".current.tmp");
    let _ = std::fs::remove_file(&tmp_link);
    std::os::unix::fs::symlink(version, &tmp_link)?;
    std::fs::rename(&tmp_link, &link)?;
    // Keep the previous release and leave unrelated folders alone.
    for e in std::fs::read_dir(dir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if valid_version(&name)
            && name != version
            && previous.as_deref() != Some(Path::new(&name))
            && e.file_type().is_ok_and(|t| t.is_dir())
            && e.path().join("codex").is_file()
        {
            discard_pair(&e.path());
        }
    }
    Ok(())
}

/// Sign Codex out (`codex logout`).
pub fn logout(home_root: &Path, engine: &EngineConfig) -> Result<()> {
    let out = crate::codex::plain_command(home_root, engine)?
        .arg("logout")
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "sign-out failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(())
}

pub(crate) fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// The link and one-time code from `codex login --device-auth`.
fn parse_device_prompt(text: &str) -> Option<(String, String)> {
    let url = text
        .split_whitespace()
        .find(|w| w.starts_with("https://") && w.contains("/device"))
        .map(|w| w.trim_end_matches(['.', ',', ')']).to_string())?;
    let mut lines = text
        .lines()
        .map(str::trim)
        .skip_while(|l| !l.contains("one-time code"));
    lines.next()?;
    let code = lines.find(|l| !l.is_empty())?.to_string();
    let ok = code.len() <= 20 && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    ok.then_some((url, code))
}

fn clean(s: &str) -> String {
    let t: String = s
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect();
    let lines: Vec<&str> = t.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    kk_llm::truncate(&lines.join(" "), 400)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_device_code_prompt() {
        // As `codex login --device-auth` prints it (colours included).
        let out = "Welcome to Codex [v\u{1b}[90m0.177.1\u{1b}[0m]\n\u{1b}[90mOpenAI's command-line coding agent\u{1b}[0m\n\nFollow these steps to sign in with ChatGPT using device code authorization:\n\n1. Open this link in your browser and sign in to your account\n   \u{1b}[94mhttps://auth.openai.com/codex/device\u{1b}[0m\n\n2. Enter this one-time code \u{1b}[90m(expires in 15 minutes)\u{1b}[0m\n   \u{1b}[94mABCD-1234\u{1b}[0m\n\n\u{1b}[90mDevice codes are a common phishing target. Never share this code.\u{1b}[0m\n";
        let (url, code) = parse_device_prompt(&strip_ansi(out)).unwrap();
        assert_eq!(url, "https://auth.openai.com/codex/device");
        assert_eq!(code, "ABCD-1234");
        assert!(parse_device_prompt("Starting…").is_none());
    }
}
