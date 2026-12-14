//! The VM check: prove that VMs work on this machine by booting a throwaway
//! VM and exercising the shared folders, then deleting it. Run from the
//! setup wizard (and Settings → About) so a problem — nested virtualization
//! off, no KVM access, no network for the image — shows up before an agent
//! needs a VM. The downloaded base image stays in the cache, so the first
//! real VM is created faster.

use anyhow::{Context, Result};
use kk_core::EnvRecipe;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

use crate::{doctor, lima, EnvContext, Environment};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
    pub name: String,
    pub ok: bool,
    pub detail: String,
    pub ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmCheck {
    pub ok: bool,
    pub at: kk_core::Timestamp,
    pub steps: Vec<Step>,
    /// One-line outcome for the UI.
    pub summary: String,
    /// Whether `network = false` can be enforced in VMs on this machine
    /// (None = not checked).
    #[serde(default)]
    pub network_isolation: Option<bool>,
}

/// Where the throwaway VM lives while the check runs.
fn scratch(cache: &Path) -> std::path::PathBuf {
    cache.join("vmcheck")
}

/// Image used for the check: the same default as new environments.
pub const CHECK_IMAGE: &str = "template:ubuntu-lts";

pub async fn run(
    cache: &Path,
    progress: &(dyn Fn(String) + Send + Sync),
    cancel: &CancellationToken,
) -> VmCheck {
    let mut steps = Vec::new();
    let ok = run_steps(cache, progress, cancel, &mut steps).await;
    let network_isolation = steps.iter().find(|s| s.name == NET_STEP).map(|s| s.ok);
    let summary = if ok {
        "VMs work on this machine.".to_string()
    } else {
        steps
            .iter()
            .find(|s| !s.ok)
            .map(|s| {
                format!(
                    "{} failed: {}",
                    s.name,
                    s.detail.lines().next().unwrap_or("")
                )
            })
            .unwrap_or_else(|| "VM check failed.".into())
    };
    let summary = match (ok, network_isolation) {
        (true, Some(false)) => "VMs work on this machine, but network isolation (network = false) can't be enforced; see the step.".to_string(),
        _ => summary,
    };
    VmCheck {
        ok,
        at: kk_core::now(),
        steps,
        summary,
        network_isolation,
    }
}

const NET_STEP: &str = "Network isolation";

async fn step<T>(
    steps: &mut Vec<Step>,
    name: &str,
    progress: &(dyn Fn(String) + Send + Sync),
    f: impl std::future::Future<Output = Result<(T, String)>>,
) -> Option<T> {
    progress(format!("▸ {name}"));
    let t = Instant::now();
    let r = f.await;
    let ms = t.elapsed().as_millis() as u64;
    match r {
        Ok((v, detail)) => {
            progress(format!("  ok: {detail}"));
            steps.push(Step {
                name: name.into(),
                ok: true,
                detail,
                ms,
            });
            Some(v)
        }
        Err(e) => {
            let detail = format!("{e:#}");
            progress(format!("  failed: {detail}"));
            steps.push(Step {
                name: name.into(),
                ok: false,
                detail,
                ms,
            });
            None
        }
    }
}

async fn run_steps(
    cache: &Path,
    progress: &(dyn Fn(String) + Send + Sync),
    cancel: &CancellationToken,
    steps: &mut Vec<Step>,
) -> bool {
    // 1. Prerequisites.
    let ok = step(steps, "Prerequisites", progress, async {
        let r = doctor::check(cache);
        let missing: Vec<String> = r
            .checks
            .iter()
            .filter(|c| !c.ok && c.name != "lima")
            .map(|c| {
                format!(
                    "{}: {}{}",
                    c.name,
                    c.detail,
                    c.hint
                        .as_ref()
                        .map(|h| format!(" ({h})"))
                        .unwrap_or_default()
                )
            })
            .collect();
        anyhow::ensure!(missing.is_empty(), "{}", missing.join("\n"));
        Ok(((), "KVM, QEMU and tools present".to_string()))
    })
    .await;
    if ok.is_none() {
        return false;
    }

    // 2. Lima.
    let ok = step(steps, "Lima", progress, async {
        if let Some(p) = lima::limactl_path(cache) {
            return Ok(((), format!("found {}", p.display())));
        }
        let dir = lima::install_managed(cache, progress).await?;
        Ok(((), format!("installed into {}", dir.display())))
    })
    .await;
    if ok.is_none() {
        return false;
    }

    // 3. Boot a throwaway VM in the cache.
    let dir = scratch(cache);
    let _ = std::fs::remove_dir_all(&dir);
    let ctx = EnvContext {
        workspace_id: "vmcheck0".into(),
        files_dir: dir.join("files"),
        inputs_dir: dir.join("inputs"),
        env_dir: dir.join("envs").join("check"),
        cache_dir: cache.to_path_buf(),
        ref_mounts: Default::default(),
    };
    let prepared = (|| -> Result<()> {
        for d in [&ctx.files_dir, &ctx.inputs_dir, &ctx.env_dir] {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(ctx.inputs_dir.join("hello.txt"), "from the host\n")?;
        Ok(())
    })();
    if let Err(e) = prepared {
        steps.push(Step {
            name: "Boot a test VM".into(),
            ok: false,
            detail: format!("{e:#}"),
            ms: 0,
        });
        return false;
    }
    let recipe: EnvRecipe = serde_json::from_value(serde_json::json!({
        "name": "check", "kind": "lima", "image": CHECK_IMAGE, "cpus": 1, "memory": "2GiB", "disk": "10GiB",
        "description": "throwaway VM for the VM check"
    }))
    .expect("recipe");
    let env = std::sync::Arc::new(lima::LimaEnv::new(recipe, ctx.clone()));
    let booted = step(steps, "Boot a test VM", progress, async {
        let t = Instant::now();
        tokio::select! {
            r = env.start(progress) => r?,
            _ = cancel.cancelled() => anyhow::bail!("cancelled"),
        }
        Ok((
            (),
            format!(
                "{CHECK_IMAGE} booted in {}s (first time includes downloading the image)",
                t.elapsed().as_secs()
            ),
        ))
    })
    .await
    .is_some();

    // 4. Shared folders: read-write /workspace, read-only /inputs.
    let mut ok = booted;
    if booted {
        ok = step(steps, "Shared folders", progress, async {
            let script = "uname -sr; echo from-the-vm > /workspace/vm.txt; cat /inputs/hello.txt; \
                          if touch /inputs/nope 2>/dev/null; then echo INPUTS-WRITABLE; else echo inputs-read-only; fi";
            let o = env.exec(script, "", Duration::from_secs(60), cancel).await?;
            anyhow::ensure!(o.exit_code == Some(0), "command failed in the VM:\n{}", o.render());
            let host_sees = std::fs::read_to_string(ctx.files_dir.join("vm.txt")).context("file written in the VM is not on the host")?;
            anyhow::ensure!(host_sees.trim() == "from-the-vm", "host sees {host_sees:?}");
            anyhow::ensure!(o.stdout.contains("from the host"), "the VM cannot read /inputs:\n{}", o.render());
            anyhow::ensure!(!o.stdout.contains("INPUTS-WRITABLE"), "/inputs is writable in the VM");
            let kernel = o.stdout.lines().next().unwrap_or("").to_string();
            Ok(((), format!("{kernel}; /workspace read-write, /inputs read-only")))
        })
        .await
        .is_some();
    }

    // 5. Network isolation, as used for `network = false` VMs: after the
    //    lock, outgoing connections fail and commands can't use sudo.
    //    (Reported separately: VMs work without it.)
    if ok {
        let _ = step(steps, NET_STEP, progress, async {
            env.lock_network().await?;
            let probe = "if timeout 5 bash -c 'exec 3<>/dev/tcp/1.1.1.1/443' 2>/dev/null; then echo EGRESS-OPEN; else echo egress-blocked; fi; \
                         if sudo -n true 2>/dev/null; then echo SUDO-WORKS; else echo no-sudo; fi";
            let mut r = env.recipe().clone();
            r.network = false;
            let locked = lima::LimaEnv::new(r, ctx.clone());
            let o = locked.exec(probe, "", Duration::from_secs(60), cancel).await?;
            anyhow::ensure!(o.stdout.contains("egress-blocked"), "outgoing connections still work after the lock:\n{}", o.render());
            anyhow::ensure!(o.stdout.contains("no-sudo"), "commands could still use sudo (the lock could be lifted):\n{}", o.render());
            Ok(((), "outgoing connections blocked; commands cannot gain privileges".to_string()))
        })
        .await;
    }

    // 6. Clean up whatever happened.
    let cleaned = step(steps, "Clean up", progress, async {
        env.destroy().await?;
        std::fs::remove_dir_all(&dir).ok();
        Ok((
            (),
            "test VM deleted; the base image stays in the cache".to_string(),
        ))
    })
    .await
    .is_some();
    ok && cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stops_at_missing_prerequisites() {
        // The test machine has no /dev/kvm (or limactl refuses root), so the
        // check must stop early with a useful message instead of trying to boot.
        if std::path::Path::new("/dev/kvm").exists() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let lines = std::sync::Mutex::new(Vec::new());
        let r = run(
            tmp.path(),
            &|l| lines.lock().unwrap().push(l),
            &CancellationToken::new(),
        )
        .await;
        assert!(!r.ok);
        assert_eq!(r.steps.len(), 1);
        assert!(
            r.summary.starts_with("Prerequisites failed"),
            "{}",
            r.summary
        );
        assert!(
            r.steps[0].detail.contains("KVM") || r.steps[0].detail.contains("kvm"),
            "{}",
            r.steps[0].detail
        );
        assert!(lines
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("Prerequisites")));
    }
}
