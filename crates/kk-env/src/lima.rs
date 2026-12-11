//! Lima VM environments, driven through `limactl`.
//!
//! Portability: everything about a VM lives in the workspace, under
//! `<workspace>/envs/<name>/lima/`, which is used as Lima's `LIMA_HOME`: the
//! instance directory with its disk, and Lima's `_config` (the ssh key the
//! VM trusts). Copying the workspace (or the whole home folder) to another
//! machine moves the VM as it was.
//!
//! Lima keeps unix sockets under `LIMA_HOME`, and socket paths must stay
//! short, so `LIMA_HOME` is a short symlink in the cache pointing at that
//! folder; the link is named after the folder's current path, so a moved
//! workspace gets a fresh link. Lima's image download cache goes to the
//! KodoKuru cache too (`XDG_CACHE_HOME`), so nothing lands in `~/.cache`.
//!
//! On every start the shared folders are re-pointed at the workspace's
//! current location: `files/` at `/workspace` (read-write) and `inputs/` at
//! `/inputs` (read-only).
use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use kk_core::{EnvKind, EnvRecipe};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::{
    host::run_process, host::run_process_with, parse_gib, EnvContext, EnvStatus, Environment,
    ExecOutput, OutputOpts,
};

/// Lima release installed automatically when none is found.
pub const LIMA_VERSION: &str = "2.2.1";

pub struct LimaEnv {
    recipe: EnvRecipe,
    ctx: EnvContext,
    instance: String,
    busy: Mutex<()>,
}

/// Find `limactl`: PATH first, then the managed copy in the cache.
pub fn limactl_path(cache: &Path) -> Option<PathBuf> {
    crate::which("limactl").or_else(|| {
        let p = managed_dir(cache).join("bin").join("limactl");
        crate::is_executable(&p).then_some(p)
    })
}

pub fn managed_dir(cache: &Path) -> PathBuf {
    cache.join("tools").join(format!("lima-{LIMA_VERSION}"))
}

impl LimaEnv {
    pub fn new(recipe: EnvRecipe, ctx: EnvContext) -> Self {
        let short: String = ctx
            .workspace_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(8)
            .collect();
        let instance = format!("kk-{short}-{}", recipe.name.replace('_', "-"));
        Self {
            recipe,
            ctx,
            instance,
            busy: Mutex::new(()),
        }
    }

    fn limactl(&self) -> Result<PathBuf> {
        limactl_path(&self.ctx.cache_dir).context(
            "limactl not found. Run `kodokuru doctor --fix` to install Lima, or install it yourself",
        )
    }

    /// The real directory holding Lima's data for this VM (`LIMA_HOME`).
    fn data_dir(&self) -> PathBuf {
        self.ctx.env_dir.join("lima")
    }

    /// Short `LIMA_HOME` path: a symlink in the cache to [`data_dir`], named
    /// after the data folder's path so each VM (and each location of a moved
    /// workspace) gets its own link.
    fn lima_home(&self) -> Result<PathBuf> {
        use sha2::{Digest, Sha256};
        let data = self.data_dir();
        std::fs::create_dir_all(&data)?;
        let h = hex::encode(Sha256::digest(data.to_string_lossy().as_bytes()));
        let link = self.ctx.cache_dir.join("lh").join(&h[..12]);
        std::fs::create_dir_all(link.parent().unwrap())?;
        match std::fs::read_link(&link) {
            Ok(target) if target == data => {}
            Ok(_) => {
                std::fs::remove_file(&link)?;
                std::os::unix::fs::symlink(&data, &link)?;
            }
            Err(_) => {
                let _ = std::fs::remove_file(&link);
                std::os::unix::fs::symlink(&data, &link)?;
            }
        }
        Ok(link)
    }

    fn cmd(&self) -> Result<Command> {
        let mut c = Command::new(self.limactl()?);
        c.env("LIMA_HOME", self.lima_home()?);
        c.env("LIMA_INSTANCE", &self.instance);
        // Image downloads go to <cache>/lima/download, not ~/.cache/lima.
        c.env("XDG_CACHE_HOME", &self.ctx.cache_dir);
        Ok(c)
    }

    async fn simple(&self, args: &[&str], timeout: Duration) -> Result<ExecOutput> {
        let mut c = self.cmd()?;
        c.args(args);
        run_process(c, timeout, &CancellationToken::new()).await
    }

    async fn run_logged(
        &self,
        mut c: Command,
        progress: &(dyn Fn(String) + Send + Sync),
        timeout: Duration,
    ) -> Result<()> {
        c.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let mut child = c.spawn().context("start limactl")?;
        let out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let tx2 = tx.clone();
        tokio::spawn(async move {
            let mut l = BufReader::new(out).lines();
            while let Ok(Some(line)) = l.next_line().await {
                let _ = tx.send(line);
            }
        });
        tokio::spawn(async move {
            let mut l = BufReader::new(err).lines();
            while let Ok(Some(line)) = l.next_line().await {
                let _ = tx2.send(line);
            }
        });
        let mut tail: Vec<String> = Vec::new();
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);
        let status = loop {
            tokio::select! {
                Some(line) = rx.recv() => {
                    progress(line.clone());
                    tail.push(line);
                    if tail.len() > 30 { tail.remove(0); }
                }
                s = child.wait() => break s?,
                _ = &mut deadline => {
                    let _ = child.kill().await;
                    bail!("limactl timed out after {}s", timeout.as_secs());
                }
            }
        };
        while let Ok(line) = rx.try_recv() {
            progress(line.clone());
            tail.push(line);
        }
        if !status.success() {
            bail!("limactl failed ({status}):\n{}", tail.join("\n"));
        }
        Ok(())
    }

    async fn instance_status(&self) -> Result<Option<String>> {
        let o = self
            .simple(&["list", "--json"], Duration::from_secs(30))
            .await?;
        if o.exit_code != Some(0) {
            bail!("limactl list failed: {}", o.stderr.trim());
        }
        for line in o.stdout.lines() {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
                if v["name"] == self.instance.as_str() {
                    return Ok(Some(v["status"].as_str().unwrap_or("Unknown").to_string()));
                }
            }
        }
        Ok(None)
    }

    fn mount_expr(&self) -> String {
        let q = |p: &Path| serde_json::to_string(&p.to_string_lossy()).unwrap();
        format!(
            ".mounts = [{{\"location\": {}, \"mountPoint\": \"/workspace\", \"writable\": true}}, \
             {{\"location\": {}, \"mountPoint\": \"/inputs\", \"writable\": false}}]",
            q(&self.ctx.files_dir),
            q(&self.ctx.inputs_dir)
        )
    }

    /// Keep `local_dirs` on the VM's own disk: each becomes a symlink in
    /// `files/` pointing at `/var/lib/kodokuru-local/<dir>` inside the VM.
    /// The link dangles on the host, which is fine: only the VM uses it.
    async fn setup_local_dirs(&self, progress: &(dyn Fn(String) + Send + Sync)) -> Result<()> {
        if self.recipe.local_dirs.is_empty() {
            return Ok(());
        }
        let mut guest = Vec::new();
        for d in &self.recipe.local_dirs {
            let target = PathBuf::from(LOCAL_ROOT).join(d);
            let link = self.ctx.files_dir.join(d);
            match plan_local_dir(&link, &target)? {
                LocalDir::Ready => {}
                LocalDir::Create => {
                    if link.is_dir() {
                        std::fs::remove_dir(&link)?;
                    }
                    if let Some(parent) = link.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::os::unix::fs::symlink(&target, &link)?;
                }
                LocalDir::Skip(why) => {
                    progress(format!(
                        "local_dirs: leaving {d} in the shared folder: {why}"
                    ));
                    continue;
                }
            }
            guest.push(target.to_string_lossy().into_owned());
        }
        if guest.is_empty() {
            return Ok(());
        }
        let quoted: Vec<String> = guest.iter().map(|g| format!("'{g}'")).collect();
        let script = format!(
            "sudo mkdir -p {all} && sudo chown \"$(id -u):$(id -g)\" {all}",
            all = quoted.join(" ")
        );
        let o = self
            .exec(
                &script,
                "",
                Duration::from_secs(60),
                &CancellationToken::new(),
            )
            .await?;
        anyhow::ensure!(
            o.exit_code == Some(0),
            "preparing local_dirs failed:\n{}",
            o.render()
        );
        progress(format!(
            "local_dirs on the VM disk: {}",
            self.recipe.local_dirs.join(", ")
        ));
        Ok(())
    }

    /// Enforce `network = false` (provisioning, which runs during boot, has
    /// already finished). Fails closed: if the rules can't be applied the
    /// VM is not used.
    async fn apply_network_policy(&self, progress: &(dyn Fn(String) + Send + Sync)) -> Result<()> {
        if self.recipe.network {
            return Ok(());
        }
        self.lock_network().await?;
        progress("network isolation on: outgoing connections from the VM are blocked".into());
        Ok(())
    }

    /// Apply the egress lock now (also used by the VM check).
    pub async fn lock_network(&self) -> Result<()> {
        let script = format!(
            "command -v nft >/dev/null || {{ echo 'nft (nftables) is not installed in the VM' >&2; exit 3; }}\n\
             sudo -n nft -f /dev/stdin <<'KKEOF'\n{EGRESS_LOCK}\nKKEOF\n\
             sudo -n nft list chain inet kodokuru output | grep -q 'policy drop'"
        );
        let o = self.raw_exec(&script, Duration::from_secs(60)).await?;
        if o.exit_code != Some(0) {
            bail!(
                "could not enforce network isolation in VM {}, so it will not be used:\n{}",
                self.recipe.name,
                o.render()
            );
        }
        Ok(())
    }

    /// Run a script in the VM as the VM user, unconfined (harness use only).
    async fn raw_exec(&self, script: &str, timeout: Duration) -> Result<ExecOutput> {
        let mut c = self.cmd()?;
        c.args([
            "shell",
            "--workdir",
            "/",
            &self.instance,
            "--",
            "bash",
            "-c",
            script,
        ]);
        run_process(c, timeout, &CancellationToken::new()).await
    }

    /// Whether the egress lock is in place right now.
    pub async fn network_locked(&self) -> bool {
        self.raw_exec(
            "sudo -n nft list chain inet kodokuru output 2>/dev/null | grep -q 'policy drop'",
            Duration::from_secs(30),
        )
        .await
        .map(|o| o.exit_code == Some(0))
        .unwrap_or(false)
    }

    /// Re-point the shared folders at the workspace's current location (it
    /// may have been moved or copied from another machine).
    async fn repoint(&self, progress: &(dyn Fn(String) + Send + Sync)) -> Result<()> {
        let mut c = self.cmd()?;
        c.args(["edit", "--tty=false", "--set"])
            .arg(self.mount_expr())
            .arg(&self.instance);
        self.run_logged(c, progress, Duration::from_secs(120)).await
    }

    async fn create(&self, progress: &(dyn Fn(String) + Send + Sync)) -> Result<()> {
        let cpus = self.recipe.cpus.to_string();
        let mem = parse_gib(&self.recipe.memory).context("bad memory size")?;
        let disk = parse_gib(&self.recipe.disk).context("bad disk size")?;
        let mut c = self.cmd()?;
        c.args(["create", "--tty=false", "--name", &self.instance])
            .arg(format!("--cpus={cpus}"))
            .arg(format!("--memory={mem}"))
            .arg(format!("--disk={disk}"));
        // limactl takes a single --set yq expression; chain edits with `|`.
        let mut expr = format!(
            "{} | .containerd.system = false | .containerd.user = false",
            self.mount_expr()
        );
        if !self.recipe.provision.trim().is_empty() {
            let script = format!(
                "#!/bin/bash\nset -eux -o pipefail\n{}",
                self.recipe.provision
            );
            expr.push_str(&format!(
                " | .provision += [{{\"mode\": \"system\", \"script\": {}}}]",
                serde_json::to_string(&script)?
            ));
        }
        c.arg("--set").arg(expr).arg(&self.recipe.image);
        progress(format!(
            "creating VM {} from {}",
            self.instance, self.recipe.image
        ));
        self.run_logged(c, progress, Duration::from_secs(30 * 60))
            .await
    }
}

#[async_trait]
impl Environment for LimaEnv {
    fn name(&self) -> &str {
        &self.recipe.name
    }
    fn kind(&self) -> EnvKind {
        EnvKind::Lima
    }
    fn recipe(&self) -> &EnvRecipe {
        &self.recipe
    }

    async fn status(&self) -> EnvStatus {
        if self.busy.try_lock().is_err() {
            return EnvStatus::Starting;
        }
        match self.instance_status().await {
            Ok(None) => EnvStatus::Absent,
            Ok(Some(s)) if s == "Running" => EnvStatus::Running,
            Ok(Some(s)) if s == "Stopped" => EnvStatus::Stopped,
            Ok(Some(s)) => EnvStatus::Broken {
                message: format!("Lima reports {s}"),
            },
            Err(e) => EnvStatus::Broken {
                message: format!("{e:#}"),
            },
        }
    }

    async fn start(&self, progress: &(dyn Fn(String) + Send + Sync)) -> Result<()> {
        let _g = self.busy.lock().await;
        match self.instance_status().await? {
            None => self.create(progress).await?,
            Some(s) if s == "Running" => return Ok(()),
            Some(_) => self.repoint(progress).await?,
        }
        let mut c = self.cmd()?;
        c.args(["start", "--tty=false", &self.instance]);
        progress(format!("starting VM {}", self.instance));
        self.run_logged(c, progress, Duration::from_secs(30 * 60))
            .await?;
        self.apply_network_policy(progress).await?;
        self.setup_local_dirs(progress).await
    }

    async fn stop(&self) -> Result<()> {
        let _g = self.busy.lock().await;
        if self.instance_status().await?.as_deref() != Some("Running") {
            return Ok(());
        }
        let o = self
            .simple(&["stop", &self.instance], Duration::from_secs(120))
            .await?;
        if o.exit_code == Some(0) {
            return Ok(());
        }
        // A guest that ignores the shutdown request: power it off.
        let f = self
            .simple(
                &["stop", "--force", &self.instance],
                Duration::from_secs(60),
            )
            .await?;
        if f.exit_code != Some(0) {
            bail!(
                "limactl stop failed: {} / {}",
                o.stderr.trim(),
                f.stderr.trim()
            );
        }
        Ok(())
    }

    async fn destroy(&self) -> Result<()> {
        let _g = self.busy.lock().await;
        let o = self
            .simple(
                &["delete", "--force", &self.instance],
                Duration::from_secs(180),
            )
            .await?;
        if o.exit_code != Some(0)
            && !o.stderr.contains("not found")
            && !o.stderr.contains("not exist")
        {
            bail!("limactl delete failed: {}", o.stderr.trim());
        }
        Ok(())
    }

    async fn exec_with(
        &self,
        command: &str,
        cwd: &str,
        timeout: Duration,
        cancel: &CancellationToken,
        out: &OutputOpts,
    ) -> Result<ExecOutput> {
        if self.instance_status().await?.as_deref() != Some("Running") {
            bail!(
                "environment {:?} is not running; start it with env_start first",
                self.recipe.name
            );
        }
        let cwd = cwd
            .trim()
            .trim_start_matches("/workspace")
            .trim_matches('/');
        anyhow::ensure!(
            !cwd.split('/').any(|c| c == ".."),
            "cwd may not contain '..'"
        );
        let workdir = if cwd.is_empty() {
            "/workspace".to_string()
        } else {
            format!("/workspace/{cwd}")
        };
        let secs = timeout.as_secs().max(1);
        if !self.recipe.network && !self.network_locked().await {
            // The rules vanish when the VM reboots outside KodoKuru: re-apply.
            self.apply_network_policy(&|_| {}).await?;
        }
        let mut c = self.cmd()?;
        c.args(["shell", "--workdir", &workdir, &self.instance, "--"]);
        if out.read_only || !self.recipe.network {
            // Kernel-enforced: no privilege gain (sudo can't lift the network
            // lock or the read-only mounts), and for read-only calls
            // /workspace and /inputs read-only in a private mount namespace.
            let ro: &[&str] = if out.read_only {
                &["/workspace", "/inputs"]
            } else {
                &[]
            };
            c.arg("bash").args(crate::confine::confined_args(
                command, &workdir, ro, secs, None,
            ));
        } else {
            c.args([
                "timeout",
                "--kill-after=5",
                &secs.to_string(),
                "bash",
                "-lc",
                command,
            ]);
        }
        // Outer timeout is a safety net in case the guest hangs.
        run_process_with(c, timeout + Duration::from_secs(15), cancel, out).await
    }
}

/// nftables rules for VMs with `network = false`: nothing leaves the VM
/// except replies on connections that were opened *to* it (KodoKuru's own
/// ssh session) and loopback. Applied at every start, before any command.
pub const EGRESS_LOCK: &str = r#"table inet kodokuru
delete table inet kodokuru
table inet kodokuru {
  chain output {
    type filter hook output priority 0; policy drop;
    oif "lo" accept
    ct state established,related accept
  }
}"#;

/// Where `local_dirs` live inside the VM.
pub const LOCAL_ROOT: &str = "/var/lib/kodokuru-local";

#[derive(Debug, PartialEq)]
enum LocalDir {
    /// Already a symlink to the right place.
    Ready,
    /// Missing or an empty folder: replace with the symlink.
    Create,
    /// Has real content (or is something else); leave it alone.
    Skip(String),
}

fn plan_local_dir(link: &Path, target: &Path) -> Result<LocalDir> {
    match std::fs::symlink_metadata(link) {
        Err(_) => Ok(LocalDir::Create),
        Ok(m) if m.file_type().is_symlink() => {
            if std::fs::read_link(link)? == target {
                Ok(LocalDir::Ready)
            } else {
                Ok(LocalDir::Skip("it is a symlink to somewhere else".into()))
            }
        }
        Ok(m) if m.is_dir() => {
            if std::fs::read_dir(link)?.next().is_none() {
                Ok(LocalDir::Create)
            } else {
                Ok(LocalDir::Skip(
                    "it already has files (delete it to move it onto the VM disk)".into(),
                ))
            }
        }
        Ok(_) => Ok(LocalDir::Skip("it is a file".into())),
    }
}

/// Download and install the pinned Lima release into the cache, verifying
/// the official SHA256SUMS. Returns the install directory.
pub async fn install_managed(
    cache: &Path,
    progress: &(dyn Fn(String) + Send + Sync),
) -> Result<PathBuf> {
    use sha2::{Digest, Sha256};
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        a => bail!("no Lima build for architecture {a}"),
    };
    let os = match std::env::consts::OS {
        "linux" => "Linux",
        "macos" => "Darwin",
        o => bail!("no Lima build for {o}"),
    };
    let asset = format!("lima-{LIMA_VERSION}-{os}-{arch}.tar.gz");
    let base = format!("https://github.com/lima-vm/lima/releases/download/v{LIMA_VERSION}");
    kk_core::crypto::install();
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(600))
        .build()?;
    progress(format!("downloading {base}/SHA256SUMS"));
    let sums = http
        .get(format!("{base}/SHA256SUMS"))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let expected = sums
        .lines()
        .find_map(|l| {
            let mut it = l.split_whitespace();
            let h = it.next()?;
            let name = it.next()?.trim_start_matches('*');
            (name == asset).then(|| h.to_string())
        })
        .with_context(|| format!("{asset} not listed in SHA256SUMS"))?;
    progress(format!("downloading {asset}"));
    let bytes = http
        .get(format!("{base}/{asset}"))
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    let got = hex::encode(Sha256::digest(&bytes));
    if got != expected {
        bail!("checksum mismatch for {asset}: expected {expected}, got {got}");
    }
    let dest = managed_dir(cache);
    let staging = dest.with_extension("staging");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let gz = flate2::read::GzDecoder::new(&bytes[..]);
    tar::Archive::new(gz)
        .unpack(&staging)
        .context("unpack Lima")?;
    anyhow::ensure!(
        staging.join("bin/limactl").exists(),
        "archive has no bin/limactl"
    );
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&staging, &dest)?;
    progress(format!(
        "installed Lima {LIMA_VERSION} into {}",
        dest.display()
    ));
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_names_and_mounts() {
        let recipe: EnvRecipe =
            serde_json::from_value(serde_json::json!({"name": "dev_1", "kind": "lima"})).unwrap();
        let ctx = EnvContext {
            workspace_id: "1234abcd-5678".into(),
            files_dir: "/data/ws/files".into(),
            inputs_dir: "/data/ws/inputs".into(),
            env_dir: "/data/ws/envs/dev_1".into(),
            cache_dir: "/tmp/c".into(),
        };
        let e = LimaEnv::new(recipe, ctx);
        assert_eq!(e.instance, "kk-1234abcd-dev-1");
        let m = e.mount_expr();
        assert!(
            m.contains("\"/data/ws/files\", \"mountPoint\": \"/workspace\", \"writable\": true"),
            "{m}"
        );
        assert!(
            m.contains("\"/data/ws/inputs\", \"mountPoint\": \"/inputs\", \"writable\": false"),
            "{m}"
        );
        assert_eq!(e.data_dir(), PathBuf::from("/data/ws/envs/dev_1/lima"));
    }

    #[test]
    fn lima_home_links_per_vm_and_location() {
        let tmp = tempfile::tempdir().unwrap();
        let mk = |ws: &str, env: &str| {
            let recipe: EnvRecipe =
                serde_json::from_value(serde_json::json!({"name": env, "kind": "lima"})).unwrap();
            LimaEnv::new(
                recipe,
                EnvContext {
                    workspace_id: "samews00".into(),
                    files_dir: tmp.path().join(ws).join("files"),
                    inputs_dir: tmp.path().join(ws).join("inputs"),
                    env_dir: tmp.path().join(ws).join("envs").join(env),
                    cache_dir: tmp.path().join("cache"),
                },
            )
        };
        let a = mk("ws", "dev").lima_home().unwrap();
        let b = mk("ws", "build").lima_home().unwrap();
        let moved = mk("moved", "dev").lima_home().unwrap();
        assert_ne!(a, b, "two VMs in one workspace must not share LIMA_HOME");
        assert_ne!(a, moved);
        assert_eq!(
            std::fs::read_link(&a).unwrap(),
            tmp.path().join("ws/envs/dev/lima")
        );
        assert_eq!(
            std::fs::read_link(&moved).unwrap(),
            tmp.path().join("moved/envs/dev/lima")
        );
        // Socket paths stay short: <cache>/lh/<12 hex>/<instance>/ha.sock
        assert_eq!(a.file_name().unwrap().len(), 12);
    }

    #[test]
    fn local_dir_planning() {
        let tmp = tempfile::tempdir().unwrap();
        let target = PathBuf::from("/var/lib/kodokuru-local/node_modules");
        let link = tmp.path().join("node_modules");
        assert_eq!(plan_local_dir(&link, &target).unwrap(), LocalDir::Create);
        std::fs::create_dir(&link).unwrap();
        assert_eq!(plan_local_dir(&link, &target).unwrap(), LocalDir::Create);
        std::fs::write(link.join("x"), "1").unwrap();
        assert!(matches!(
            plan_local_dir(&link, &target).unwrap(),
            LocalDir::Skip(_)
        ));
        let l2 = tmp.path().join("target");
        std::os::unix::fs::symlink(&target, &l2).unwrap();
        assert_eq!(plan_local_dir(&l2, &target).unwrap(), LocalDir::Ready);
    }

    /// Real limactl, no boot: define a VM in one workspace, copy the
    /// workspace elsewhere, and check Lima finds it there and the shared
    /// folders follow. Run as a non-root user with limactl on PATH:
    /// `cargo test -p kk-env -- --ignored real_limactl`
    #[tokio::test]
    #[ignore]
    async fn real_limactl_survives_a_move() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let disk = root.join("dummy.qcow2");
        let ok = std::process::Command::new("qemu-img")
            .args(["create", "-f", "qcow2"])
            .arg(&disk)
            .arg("1G")
            .status()
            .unwrap();
        assert!(ok.success());
        let tmpl = root.join("t.yaml");
        std::fs::write(
            &tmpl,
            format!(
                "images:\n- location: {}\n  arch: x86_64\nvmType: qemu\n",
                disk.display()
            ),
        )
        .unwrap();
        let mk = |ws: &str| {
            let recipe: EnvRecipe = serde_json::from_value(serde_json::json!({
                "name": "dev", "kind": "lima", "image": tmpl.to_string_lossy(), "cpus": 1, "memory": "1GiB", "disk": "2GiB"
            }))
            .unwrap();
            for d in ["files", "inputs"] {
                std::fs::create_dir_all(root.join(ws).join(d)).unwrap();
            }
            LimaEnv::new(
                recipe,
                EnvContext {
                    workspace_id: "abcd1234".into(),
                    files_dir: root.join(ws).join("files"),
                    inputs_dir: root.join(ws).join("inputs"),
                    env_dir: root.join(ws).join("envs/dev"),
                    cache_dir: root.join("cache"),
                },
            )
        };
        let log = |l: String| eprintln!("  | {l}");
        let a = mk("ws1");
        a.create(&log).await.unwrap();
        assert_eq!(
            a.instance_status().await.unwrap().as_deref(),
            Some("Stopped")
        );
        let inst = root.join("ws1/envs/dev/lima").join(&a.instance);
        assert!(
            inst.join("lima.yaml").exists(),
            "instance lives in the workspace"
        );
        assert!(
            root.join("ws1/envs/dev/lima/_config/user").exists(),
            "ssh key lives in the workspace"
        );
        let y = std::fs::read_to_string(inst.join("lima.yaml")).unwrap();
        assert!(y.contains(&root.join("ws1/files").to_string_lossy().to_string()));

        // Move: copy the folder, then open it from the new place.
        let st = std::process::Command::new("cp")
            .arg("-a")
            .arg(root.join("ws1"))
            .arg(root.join("ws2"))
            .status()
            .unwrap();
        assert!(st.success());
        std::fs::remove_dir_all(root.join("ws1")).unwrap();
        let b = mk("ws2");
        assert_eq!(
            b.instance_status().await.unwrap().as_deref(),
            Some("Stopped"),
            "Lima finds the moved VM"
        );
        b.repoint(&log).await.unwrap();
        let inst2 = root.join("ws2/envs/dev/lima").join(&b.instance);
        let y2 = std::fs::read_to_string(inst2.join("lima.yaml")).unwrap();
        assert!(
            y2.contains(&root.join("ws2/files").to_string_lossy().to_string()),
            "{y2}"
        );
        assert!(
            y2.contains(&root.join("ws2/inputs").to_string_lossy().to_string()),
            "{y2}"
        );
        assert!(!y2.contains("/ws1/"), "no stale paths in lima.yaml");
        b.destroy().await.unwrap();
        assert_eq!(b.instance_status().await.unwrap(), None);
    }

    /// The rules really work: two network namespaces joined by a veth pair
    /// stand in for the VM and the outside. Before the lock the "VM" can
    /// reach out; after it, it can't — but a connection made *to* it (like
    /// KodoKuru's ssh) still works. Needs root, nft, ip and python3.
    #[test]
    fn egress_lock_blocks_outgoing_but_not_incoming() {
        let root = unsafe { libc::geteuid() } == 0;
        let have = |c: &str| {
            std::process::Command::new("sh")
                .args(["-c", &format!("command -v {c}")])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        };
        if !(root && have("nft") && have("ip") && have("python3")) {
            eprintln!("skipped: needs root, nft, ip and python3");
            return;
        }
        let id = std::process::id();
        let (vm, out) = (format!("kkvm{id}"), format!("kkout{id}"));
        let script = format!(
            r#"set -u
cleanup() {{ kill $S1 $S2 2>/dev/null; ip netns del {vm} 2>/dev/null; ip netns del {out} 2>/dev/null; }}
trap cleanup EXIT
ip netns add {vm}; ip netns add {out}
ip link add v{id}a type veth peer name v{id}b
ip link set v{id}a netns {vm}; ip link set v{id}b netns {out}
ip -n {vm} addr add 10.231.0.1/24 dev v{id}a; ip -n {vm} link set v{id}a up; ip -n {vm} link set lo up
ip -n {out} addr add 10.231.0.2/24 dev v{id}b; ip -n {out} link set v{id}b up; ip -n {out} link set lo up
ip netns exec {out} python3 -m http.server 8081 --bind 10.231.0.2 >/dev/null 2>&1 & S1=$!
ip netns exec {vm} python3 -m http.server 8082 --bind 10.231.0.1 >/dev/null 2>&1 & S2=$!
sleep 1
probe() {{ ip netns exec "$1" python3 -c "import urllib.request,sys; urllib.request.urlopen('http://$2', timeout=2); print('OK')" 2>/dev/null || echo FAIL; }}
echo "before-out: $(probe {vm} 10.231.0.2:8081)"
ip netns exec {vm} nft -f - <<'KKEOF'
{lock}
KKEOF
echo "after-out: $(probe {vm} 10.231.0.2:8081)"
echo "after-in: $(probe {out} 10.231.0.1:8082)"
ip netns exec {vm} nft -f - <<'KKEOF'
{lock}
KKEOF
echo "chains: $(ip netns exec {vm} nft list ruleset | grep -c 'chain output')"
"#,
            lock = EGRESS_LOCK
        );
        let o = std::process::Command::new("bash")
            .args(["-c", &script])
            .output()
            .unwrap();
        let text =
            String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
        assert!(
            text.contains("before-out: OK"),
            "setup works without the lock: {text}"
        );
        assert!(text.contains("after-out: FAIL"), "outgoing blocked: {text}");
        assert!(
            text.contains("after-in: OK"),
            "incoming (like ssh) still answered: {text}"
        );
        assert!(
            text.contains("chains: 1"),
            "re-applying is idempotent: {text}"
        );
    }
}
