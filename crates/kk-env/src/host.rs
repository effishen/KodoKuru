//! `host` environment: commands run on the KodoKuru machine inside the
//! workspace files folder. There is no isolation — use for trusted work or
//! testing only. Also provides the process runner the Lima backend reuses.

use anyhow::{Context, Result};
use async_trait::async_trait;
use kk_core::{EnvKind, EnvRecipe};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::{Capture, EnvStatus, Environment, ExecOutput, OutputOpts};

pub struct HostEnv {
    recipe: EnvRecipe,
    files_dir: PathBuf,
}

impl HostEnv {
    pub fn new(recipe: EnvRecipe, files_dir: PathBuf) -> Self {
        Self { recipe, files_dir }
    }
}

/// Run a command in its own process group; kill the whole group on timeout
/// or cancellation so background children don't linger.
pub async fn run_process(
    cmd: Command,
    timeout: Duration,
    cancel: &CancellationToken,
) -> Result<ExecOutput> {
    run_process_with(cmd, timeout, cancel, &OutputOpts::default()).await
}

/// [`run_process`] with output limits; output is read in chunks so memory
/// stays bounded however much a command prints.
pub async fn run_process_with(
    mut cmd: Command,
    timeout: Duration,
    cancel: &CancellationToken,
    opts: &OutputOpts,
) -> Result<ExecOutput> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let started = Instant::now();
    let mut child = cmd.spawn().context("failed to start process")?;
    let pid = child.id();
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let save = |ext: &str| opts.save_to.as_ref().map(|p| p.with_extension(ext));
    let mut cap_out = Capture::new(opts.max_stdout, save("stdout.txt"));
    let mut cap_err = Capture::new(opts.max_stderr, save("stderr.txt"));
    let read_out = tokio::spawn(async move {
        let mut b = vec![0u8; 64 * 1024];
        while let Ok(n) = out.read(&mut b).await {
            if n == 0 {
                break;
            }
            cap_out.push(&b[..n]);
        }
        cap_out
    });
    let read_err = tokio::spawn(async move {
        let mut b = vec![0u8; 64 * 1024];
        while let Ok(n) = err.read(&mut b).await {
            if n == 0 {
                break;
            }
            cap_err.push(&b[..n]);
        }
        cap_err
    });
    let kill_group = |pid: Option<u32>| {
        if let Some(p) = pid {
            unsafe {
                libc::kill(-(p as i32), libc::SIGKILL);
            }
        }
    };
    let (status, timed_out) = tokio::select! {
        s = child.wait() => (s.ok(), false),
        _ = tokio::time::sleep(timeout) => { kill_group(pid); (child.wait().await.ok(), true) }
        _ = cancel.cancelled() => { kill_group(pid); (child.wait().await.ok(), true) }
    };
    // Background children may keep pipes open; don't wait forever for EOF.
    let grace = Duration::from_secs(2);
    let fin = |c: Option<Capture>| c.map(Capture::finish).unwrap_or_default();
    let (stdout, stdout_bytes, full_stdout) = fin(tokio::time::timeout(grace, read_out)
        .await
        .ok()
        .and_then(|r| r.ok()));
    let (stderr, stderr_bytes, full_stderr) = fin(tokio::time::timeout(grace, read_err)
        .await
        .ok()
        .and_then(|r| r.ok()));
    Ok(ExecOutput {
        exit_code: status.and_then(|s| s.code()),
        stdout,
        stderr,
        timed_out,
        duration_ms: started.elapsed().as_millis() as u64,
        stdout_bytes,
        stderr_bytes,
        full_stdout,
        full_stderr,
    })
}

#[async_trait]
impl Environment for HostEnv {
    fn name(&self) -> &str {
        &self.recipe.name
    }
    fn kind(&self) -> EnvKind {
        EnvKind::Host
    }
    fn recipe(&self) -> &EnvRecipe {
        &self.recipe
    }
    async fn status(&self) -> EnvStatus {
        EnvStatus::Ready
    }
    async fn start(&self, _: &(dyn Fn(String) + Send + Sync)) -> Result<()> {
        Ok(())
    }
    async fn stop(&self) -> Result<()> {
        Ok(())
    }
    async fn destroy(&self) -> Result<()> {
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
        anyhow::ensure!(
            !out.read_only,
            "read-only commands need a VM: commands on the KodoKuru machine itself can't be confined"
        );
        let dir = kk_store_resolve(&self.files_dir, cwd)?;
        std::fs::create_dir_all(&dir)?;
        let mut cmd = Command::new("bash");
        cmd.arg("-c")
            .arg(command)
            .current_dir(&dir)
            .env("WORKSPACE", &self.files_dir);
        run_process_with(cmd, timeout, cancel, out).await
    }
}

/// Minimal containment check for the working directory (the full sandbox
/// lives in kk-store; kept local to avoid a dependency cycle).
fn kk_store_resolve(root: &std::path::Path, rel: &str) -> Result<PathBuf> {
    let rel = rel
        .trim()
        .trim_start_matches("/workspace")
        .trim_start_matches('/');
    let p = root.join(rel);
    let canon_root = root.canonicalize()?;
    let mut probe = p.clone();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    let real = probe.canonicalize()?;
    anyhow::ensure!(
        real.starts_with(&canon_root),
        "working directory {rel:?} is outside the workspace"
    );
    anyhow::ensure!(
        !rel.split('/').any(|c| c == ".."),
        "working directory may not contain '..'"
    );
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(dir: &std::path::Path) -> HostEnv {
        let recipe: EnvRecipe = toml_recipe();
        HostEnv::new(recipe, dir.to_path_buf())
    }

    fn toml_recipe() -> EnvRecipe {
        serde_json::from_value(serde_json::json!({"name": "host", "kind": "host"})).unwrap()
    }

    #[tokio::test]
    async fn runs_and_times_out() {
        let d = tempfile::tempdir().unwrap();
        let e = env(d.path());
        let c = CancellationToken::new();
        let o = e
            .exec(
                "echo hi; echo err >&2; exit 3",
                "",
                Duration::from_secs(10),
                &c,
            )
            .await
            .unwrap();
        assert_eq!(o.exit_code, Some(3));
        assert_eq!(o.stdout.trim(), "hi");
        assert_eq!(o.stderr.trim(), "err");
        let o = e
            .exec("sleep 30 & sleep 30", "", Duration::from_millis(300), &c)
            .await
            .unwrap();
        assert!(o.timed_out);
        assert!(o.duration_ms < 5000);
        assert!(e
            .exec("true", "../", Duration::from_secs(5), &c)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn host_refuses_read_only_commands() {
        let tmp = tempfile::tempdir().unwrap();
        let r: EnvRecipe =
            serde_json::from_value(serde_json::json!({"name": "h", "kind": "host"})).unwrap();
        let env = HostEnv::new(r, tmp.path().to_path_buf());
        let opts = OutputOpts {
            read_only: true,
            ..Default::default()
        };
        let e = env
            .exec_with(
                "touch x",
                "",
                Duration::from_secs(5),
                &CancellationToken::new(),
                &opts,
            )
            .await
            .unwrap_err();
        assert!(e.to_string().contains("need a VM"), "{e}");
        assert!(!tmp.path().join("x").exists());
    }
}
