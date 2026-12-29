//! Lima VM environments, driven through `limactl`.
//!
//! Portability: everything about a VM lives in the workspace, under
//! `<workspace>/envs/<name>/lima/`, which is used as Lima's `LIMA_HOME`: the
//! instance directory with its disk, and Lima's `_config` (the ssh key the
//! VM trusts). Copying the workspace (or the whole home folder) to another
//! machine moves the VM as it was.
//!
//! Lima keeps unix sockets in the instance folder, and a socket path must
//! be shorter than 108 characters (104 on macOS). A workspace path is
//! usually too long for this. Lima resolves symlinks in `LIMA_HOME`, so a
//! short link to the data folder does not help. Thus `LIMA_HOME` is a real,
//! short folder in the cache, named after the data folder's current path
//! (a moved workspace gets a new one). In it, `_config` and the instance
//! folder are symlinks to the data folder. Lima uses the short paths for its
//! sockets, and the data stays in the workspace. Lima's image download
//! cache goes to the KodoKuru cache too (`XDG_CACHE_HOME`), so nothing lands
//! in `~/.cache`.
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

    /// The instance folder in the workspace.
    fn instance_dir(&self) -> PathBuf {
        self.data_dir().join(&self.instance)
    }

    fn cache_home(&self) -> PathBuf {
        use sha2::{Digest, Sha256};
        let h = hex::encode(Sha256::digest(self.data_dir().to_string_lossy().as_bytes()));
        self.ctx.cache_dir.join("lh").join(&h[..12])
    }

    /// `LIMA_HOME`: a real, short folder in the cache (see the module notes),
    /// with links to `_config` and to the instance folder in the workspace.
    fn lima_home(&self) -> Result<PathBuf> {
        let data = self.data_dir();
        std::fs::create_dir_all(data.join("_config"))?;
        let home = self.cache_home();
        // Older versions made `LIMA_HOME` itself a link to the data folder.
        // Lima resolves that link, so the socket paths were still too long.
        if is_symlink(&home) {
            std::fs::remove_file(&home)?;
        }
        std::fs::create_dir_all(&home)?;
        link_to(&home.join("_config"), &data.join("_config"))?;
        let inst = self.instance_dir();
        let here = home.join(&self.instance);
        // A real folder here is a `limactl create` that `create` did not
        // move yet: leave it.
        if inst.is_dir() && (is_symlink(&here) || !here.exists()) {
            link_to(&here, &inst)?;
        }
        Ok(home)
    }

    /// Discard only this VM. The caller holds its workspace operation lock.
    /// Do all local checks before stopping a working VM or deleting its disk.
    pub async fn discard_instance(&self, rebuild: bool) -> Result<()> {
        let data = self.data_dir();
        let instance = self.instance_dir();
        let config = data.join("_config");
        for path in [&data, &instance, &config] {
            anyhow::ensure!(
                !path.is_symlink() && (!path.try_exists()? || path.is_dir()),
                "Unexpected file or link in the VM data folder."
            );
        }
        let home = self.cache_home();
        let cached = home.join(&self.instance);
        anyhow::ensure!(
            !home.is_symlink() && !home.parent().is_some_and(|p| p.is_symlink()),
            "Unexpected link in the Lima cache."
        );
        if cached.is_symlink() {
            anyhow::ensure!(std::fs::read_link(&cached)? == instance, "The VM cache points elsewhere.");
        } else if cached.try_exists()? {
            // Recover a create interrupted before the disk reached the workspace.
            anyhow::ensure!(cached.is_dir() && !instance.try_exists()?, "Conflicting VM data in the Lima cache.");
            self.adopt(&self.lima_home()?)?;
        }
        if rebuild {
            self.recipe.validate()?;
            self.limactl()?;
            self.check_socket_path(&home)?;
            anyhow::ensure!(
                !self.recipe.image.trim().is_empty()
                    && !self.recipe.image.starts_with('-')
                    && [&self.recipe.memory, &self.recipe.disk].iter().all(|v| {
                        parse_gib(v).is_some_and(|n| n.is_finite() && n > 0.0)
                    }),
                "Check the saved VM image, memory and disk size before rebuilding."
            );
        }
        // A recipe with no disk can be removed even without limactl.
        if instance.try_exists()? {
            self.stop().await.context("Could not stop the VM")?;
            self.destroy().await.context("Could not delete the VM disk")?;
        }
        if cached.is_symlink() && std::fs::read_link(&cached)? == instance {
            std::fs::remove_file(&cached)?;
        }
        anyhow::ensure!(!instance.try_exists()? && !cached.try_exists()?, "The VM disk is still present.");
        if !rebuild {
            let link = home.join("_config");
            if link.is_symlink() && std::fs::read_link(&link)? == config {
                std::fs::remove_file(&link)?;
            }
            if config.try_exists()? {
                std::fs::remove_dir_all(&config)?;
            }
            // These directories may contain unrelated files. Remove only empty ones.
            let _ = std::fs::remove_dir(home);
            let _ = std::fs::remove_dir(data);
        }
        Ok(())
    }

    /// Move an instance folder that `limactl create` made in the cache into
    /// the workspace, and link it. Returns false when there is none.
    fn adopt(&self, home: &Path) -> Result<bool> {
        let here = home.join(&self.instance);
        if is_symlink(&here) || !here.is_dir() {
            return Ok(false);
        }
        let dest = self.instance_dir();
        if dest.exists() {
            bail!(
                "VM {} has data in two places: {} and {}. Remove the one that you do not need.",
                self.recipe.name,
                here.display(),
                dest.display()
            );
        }
        move_dir(&here, &dest)?;
        link_to(&here, &dest)?;
        Ok(true)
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

    /// The VM's state, read from Lima's files in the same way as
    /// `limactl list`. (`limactl list` skips instance folders that are links.)
    async fn instance_status(&self) -> Result<Option<String>> {
        let dir = self.instance_dir();
        if !dir.join("lima.yaml").is_file() {
            return Ok(None);
        }
        let agent = pid_alive(&dir.join("ha.pid"));
        let vm = DRIVER_PID_FILES.iter().any(|f| pid_alive(&dir.join(f)));
        Ok(Some(
            match (agent, vm) {
                (true, true) => "Running",
                (false, false) => "Stopped",
                (true, false) => "Broken (the host agent runs, but the VM does not)",
                (false, true) => "Broken (the VM runs, but its host agent does not)",
            }
            .to_string(),
        ))
    }

    /// Refuse a VM whose socket path would be too long for Lima, with a
    /// message that says how to fix it.
    fn check_socket_path(&self, home: &Path) -> Result<()> {
        let sock = home.join(&self.instance).join(LONGEST_SOCK);
        let len = sock.as_os_str().len();
        if len < UNIX_PATH_MAX {
            return Ok(());
        }
        let over = len - (UNIX_PATH_MAX - 1);
        let name = &self.recipe.name;
        let fit = name.len().saturating_sub(over);
        let fix = if fit > 0 {
            format!(
                "Use a VM name of {fit} characters or fewer, or a shorter cache folder (--cache)"
            )
        } else {
            "Use a shorter cache folder (--cache)".to_string()
        };
        bail!(
            "The VM name \"{name}\" is too long for this cache folder. Lima needs the socket path {} to be shorter than {UNIX_PATH_MAX} characters, but it is {len}. {fix}.",
            sock.display()
        )
    }

    fn mount_expr(&self) -> String {
        let q = |p: &Path| serde_json::to_string(&p.to_string_lossy()).unwrap();
        let mut refs = String::new();
        for (dir, at) in self.ctx.ref_mounts.read().unwrap().iter() {
            // A referenced workspace that is not there now: no mount.
            if dir.is_dir() {
                refs.push_str(&format!(
                    ", {{\"location\": {}, \"mountPoint\": {}, \"writable\": false}}",
                    q(dir),
                    serde_json::to_string(at).unwrap()
                ));
            }
        }
        format!(
            ".mounts = [{{\"location\": {}, \"mountPoint\": \"/workspace\", \"writable\": true}}, \
             {{\"location\": {}, \"mountPoint\": \"/inputs\", \"writable\": false}}{refs}]",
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

    /// Fixed interactive entry point for the administrator. The caller owns
    /// the VM read lease. Never ask Lima to start an absent or stopped guest.
    async fn session_command(&self) -> Result<Command> {
        anyhow::ensure!(self.instance_status().await?.as_deref() == Some("Running"),
            "Start the VM first.");
        if !self.recipe.network && !self.network_locked().await {
            self.apply_network_policy(&|_| {}).await?;
        }
        let mut cmd = self.cmd()?;
        // Lima requests a guest TTY when stdout is a TTY. Disable the SSH
        // escape key and forwarding even if the service has an agent.
        cmd.env("SSH", "/usr/bin/ssh -e none -oForwardAgent=no -oForwardX11=no")
            .env_remove("SSH_AUTH_SOCK")
            .args(["shell", "--start=false", "--workdir", "/workspace", &self.instance, "--"]);
        if !self.recipe.network {
            cmd.args(["/usr/bin/setpriv", "--no-new-privs", "--"]);
        }
        Ok(cmd)
    }

    pub async fn terminal_command(&self) -> Result<Command> {
        let mut cmd = self.session_command().await?;
        cmd.args(["/usr/bin/env", "HISTFILE=/dev/null", "TERM=xterm-256color",
            "/bin/bash", "--noprofile", "--norc", "-i"]);
        Ok(cmd)
    }

    /// Use pipes for the display. Send all user input over stdin.
    pub async fn screen_command(&self, browser: bool) -> Result<Command> {
        let mut cmd = self.session_command().await?;
        cmd.args([
            "/usr/bin/env", "-u", "BASH_ENV", "/bin/bash", "--noprofile", "--norc", "-c",
            include_str!("../../../assets/run_screen.sh"), "workspace-screen",
            include_str!("../../../assets/workspace_screen.py"),
            if browser { "browser" } else { "desktop" },
        ]);
        Ok(cmd)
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
        let home = self.lima_home()?;
        // A create that finished but was not moved (KodoKuru stopped).
        if self.adopt(&home)? {
            return Ok(());
        }
        self.check_socket_path(&home)?;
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
            .await?;
        // Lima made the instance folder in the cache: move it to the workspace.
        self.adopt(&home)?;
        Ok(())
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
        // Lima removes only the link. Never unlink a disk with a live driver.
        let inst = self.instance_dir();
        anyhow::ensure!(
            !pid_alive(&inst.join("ha.pid"))
                && !DRIVER_PID_FILES.iter().any(|p| pid_alive(&inst.join(p))),
            "Lima still reports a running VM process. The disk was kept."
        );
        if inst.exists() {
            std::fs::remove_dir_all(&inst).with_context(|| format!("remove {}", inst.display()))?;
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

/// Lima's limit for a socket path (`UNIX_PATH_MAX`).
#[cfg(target_os = "macos")]
const UNIX_PATH_MAX: usize = 104;
#[cfg(not(target_os = "macos"))]
const UNIX_PATH_MAX: usize = 108;
/// The longest socket name that Lima makes in an instance folder.
const LONGEST_SOCK: &str = "ssh.sock.1234567890123456";
/// The PID files of the VM drivers that Lima can use.
const DRIVER_PID_FILES: [&str; 3] = ["qemu.pid", "vz.pid", "krunkit.pid"];

fn is_symlink(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// Make `link` a symlink to `target`, replacing a link to somewhere else.
fn link_to(link: &Path, target: &Path) -> Result<()> {
    match std::fs::read_link(link) {
        Ok(t) if t == target => return Ok(()),
        Ok(_) => std::fs::remove_file(link)?,
        Err(_) if std::fs::symlink_metadata(link).is_ok() => {
            bail!(
                "{} is in the way of a link to {}",
                link.display(),
                target.display()
            )
        }
        Err(_) => {}
    }
    std::os::unix::fs::symlink(target, link)
        .with_context(|| format!("link {} to {}", link.display(), target.display()))
}

/// Move a folder, also to another file system (the cache and the home can
/// be on different disks).
fn move_dir(from: &Path, to: &Path) -> Result<()> {
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    copy_tree(from, to).with_context(|| format!("copy {} to {}", from.display(), to.display()))?;
    std::fs::remove_dir_all(from)?;
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let (src, dst) = (e.path(), to.join(e.file_name()));
        let t = e.file_type()?;
        if t.is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(&src)?, &dst)?;
        } else if t.is_dir() {
            copy_tree(&src, &dst)?;
        } else if t.is_file() {
            std::fs::copy(&src, &dst)?;
        }
        // Sockets and other special files are made again by Lima.
    }
    Ok(())
}

/// True when the PID file names a live process that was started after the
/// host last booted (as Lima checks it).
fn pid_alive(path: &Path) -> bool {
    let Ok(s) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(pid) = s.trim().parse::<i32>() else {
        return false;
    };
    if pid <= 0 || written_before_boot(path) {
        return false;
    }
    // SAFETY: signal 0 only checks that the process exists.
    let r = unsafe { libc::kill(pid, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(target_os = "linux")]
fn written_before_boot(path: &Path) -> bool {
    let boot = std::fs::read_to_string("/proc/stat").ok().and_then(|s| {
        s.lines()
            .find_map(|l| l.strip_prefix("btime "))
            .and_then(|v| v.trim().parse::<u64>().ok())
    });
    let written = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    matches!((boot, written), (Some(b), Some(w)) if w < b)
}

#[cfg(not(target_os = "linux"))]
fn written_before_boot(_path: &Path) -> bool {
    false
}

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
            ref_mounts: Default::default(),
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

        // Referenced workspaces are mounted read-only; missing ones are not.
        let tmp = tempfile::tempdir().unwrap();
        e.ctx.ref_mounts.write().unwrap().extend([
            (tmp.path().to_path_buf(), "/refs/re/files".to_string()),
            (
                PathBuf::from("/no/such/folder"),
                "/refs/gone/files".to_string(),
            ),
        ]);
        let m = e.mount_expr();
        assert!(
            m.contains(&format!(
                "{:?}, \"mountPoint\": \"/refs/re/files\", \"writable\": false",
                tmp.path().to_string_lossy()
            )),
            "{m}"
        );
        assert!(!m.contains("/refs/gone"), "{m}");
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
                    ref_mounts: Default::default(),
                },
            )
        };
        let (a, b) = (mk("ws", "dev"), mk("ws", "build"));
        let moved = mk("moved", "dev");
        let ha = a.lima_home().unwrap();
        assert_ne!(
            ha,
            b.lima_home().unwrap(),
            "two VMs in one workspace must not share LIMA_HOME"
        );
        assert_ne!(ha, moved.lima_home().unwrap());
        // LIMA_HOME is a real folder: Lima resolves links in LIMA_HOME.
        assert!(!is_symlink(&ha) && ha.is_dir());
        assert_eq!(
            std::fs::read_link(ha.join("_config")).unwrap(),
            tmp.path().join("ws/envs/dev/lima/_config")
        );
        // Socket paths stay short: <cache>/lh/<12 hex>/<instance>/ha.sock
        assert_eq!(ha.file_name().unwrap().len(), 12);

        // `limactl create` makes the instance folder in LIMA_HOME; it moves
        // to the workspace and a link takes its place.
        std::fs::create_dir(ha.join(&a.instance)).unwrap();
        std::fs::write(ha.join(&a.instance).join("lima.yaml"), "x").unwrap();
        assert!(a.adopt(&ha).unwrap());
        let inst = tmp.path().join("ws/envs/dev/lima").join(&a.instance);
        assert!(inst.join("lima.yaml").is_file());
        assert_eq!(std::fs::read_link(ha.join(&a.instance)).unwrap(), inst);
        assert!(!a.adopt(&ha).unwrap(), "nothing more to move");

        // A workspace copied to a new place gets its own links.
        let copied = mk("copied", "dev");
        std::fs::create_dir_all(copied.instance_dir()).unwrap();
        let hc = copied.lima_home().unwrap();
        assert_eq!(
            std::fs::read_link(hc.join(&copied.instance)).unwrap(),
            copied.instance_dir()
        );

        // The old layout (LIMA_HOME a link to the data folder) is replaced.
        let old = mk("old", "dev");
        let h = old.lima_home().unwrap();
        std::fs::remove_dir_all(&h).unwrap();
        std::os::unix::fs::symlink(old.data_dir(), &h).unwrap();
        std::fs::create_dir_all(old.instance_dir()).unwrap();
        assert_eq!(old.lima_home().unwrap(), h);
        assert!(!is_symlink(&h));
        assert_eq!(
            std::fs::read_link(h.join(&old.instance)).unwrap(),
            old.instance_dir()
        );
    }

    #[test]
    fn long_names_get_a_clear_message() {
        let tmp = tempfile::tempdir().unwrap();
        let recipe: EnvRecipe = serde_json::from_value(
            serde_json::json!({"name": "a-very-long-name-for-a-vm-that-does-forensics", "kind": "lima"}),
        )
        .unwrap();
        let e = LimaEnv::new(
            recipe,
            EnvContext {
                workspace_id: "abcd1234".into(),
                files_dir: tmp.path().join("files"),
                inputs_dir: tmp.path().join("inputs"),
                env_dir: tmp.path().join("envs/x"),
                cache_dir: PathBuf::from(format!("/tmp/{}", "c".repeat(40))),
                ref_mounts: Default::default(),
            },
        );
        let err = e
            .check_socket_path(Path::new(&format!(
                "/tmp/{}/lh/0123456789ab",
                "c".repeat(40)
            )))
            .unwrap_err()
            .to_string();
        assert!(err.contains("Use a VM name of"), "{err}");
        assert!(e.check_socket_path(Path::new("/c/lh/0123456789ab")).is_ok());
    }

    #[test]
    fn status_comes_from_the_pid_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert!(!pid_alive(&dir.join("none.pid")));
        std::fs::write(dir.join("me.pid"), std::process::id().to_string()).unwrap();
        assert!(pid_alive(&dir.join("me.pid")));
        std::fs::write(dir.join("bad.pid"), "nope").unwrap();
        assert!(!pid_alive(&dir.join("bad.pid")));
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
        let w = |rest: &str| {
            root.join(format!(
                "home/someone/.local/share/kodokuru/workspaces/pi-disk-image-recovery/{rest}"
            ))
        };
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
        // A deep workspace path, as in a real home folder: the socket path
        // through it is far over Lima's limit.
        let deep = "home/someone/.local/share/kodokuru/workspaces/pi-disk-image-recovery";
        let mk = |ws: &str| {
            let ws = format!("{deep}/{ws}");
            let recipe: EnvRecipe = serde_json::from_value(serde_json::json!({
                "name": "forensics", "kind": "lima", "image": tmpl.to_string_lossy(), "cpus": 1, "memory": "1GiB", "disk": "2GiB"
            }))
            .unwrap();
            for d in ["files", "inputs"] {
                std::fs::create_dir_all(root.join(&ws).join(d)).unwrap();
            }
            LimaEnv::new(
                recipe,
                EnvContext {
                    workspace_id: "abcd1234".into(),
                    files_dir: root.join(&ws).join("files"),
                    inputs_dir: root.join(&ws).join("inputs"),
                    env_dir: root.join(&ws).join("envs/forensics"),
                    cache_dir: root.join("cache"),
                    ref_mounts: Default::default(),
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
        let inst = w("ws1/envs/forensics/lima").join(&a.instance);
        assert!(
            inst.join("lima.yaml").exists(),
            "instance lives in the workspace"
        );
        assert!(
            w("ws1/envs/forensics/lima/_config/user").exists(),
            "ssh key lives in the workspace"
        );
        let y = std::fs::read_to_string(inst.join("lima.yaml")).unwrap();
        assert!(y.contains(&w("ws1/files").to_string_lossy().to_string()));

        // Move: copy the folder, then open it from the new place.
        let st = std::process::Command::new("cp")
            .arg("-a")
            .arg(w("ws1"))
            .arg(w("ws2"))
            .status()
            .unwrap();
        assert!(st.success());
        std::fs::remove_dir_all(w("ws1")).unwrap();
        let b = mk("ws2");
        assert_eq!(
            b.instance_status().await.unwrap().as_deref(),
            Some("Stopped"),
            "Lima finds the moved VM"
        );
        b.repoint(&log).await.unwrap();
        let inst2 = w("ws2/envs/forensics/lima").join(&b.instance);
        let y2 = std::fs::read_to_string(inst2.join("lima.yaml")).unwrap();
        assert!(
            y2.contains(&w("ws2/files").to_string_lossy().to_string()),
            "{y2}"
        );
        assert!(
            y2.contains(&w("ws2/inputs").to_string_lossy().to_string()),
            "{y2}"
        );
        assert!(!y2.contains("/ws1/"), "no stale paths in lima.yaml");
        b.destroy().await.unwrap();
        assert_eq!(b.instance_status().await.unwrap(), None);
        assert!(!inst2.exists(), "destroy removes the data in the workspace");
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
