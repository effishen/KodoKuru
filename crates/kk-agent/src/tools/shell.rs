//! `run_command`: shell commands in one of the workspace environments.

use anyhow::{bail, Result};
use async_trait::async_trait;
use kk_core::{EnvKind, Policy};
use kk_env::EnvStatus;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

use super::{opt_s, opt_u, s, Tool, ToolCtx};

pub fn tools() -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(RunCommand)]
}

/// Which environment a command runs in: explicit, workspace
/// default, or the only one that can run commands.
pub(crate) fn pick_env(ctx: &ToolCtx, explicit: Option<&str>) -> Result<String> {
    let recipes = ctx.ws.env_recipes()?;
    let vm_only = ctx.ws.settings().vm_only;
    let usable = |k: EnvKind| {
        if vm_only {
            k == EnvKind::Lima
        } else {
            k != EnvKind::None
        }
    };
    let runnable: Vec<_> = recipes.iter().filter(|r| usable(r.kind)).collect();
    if vm_only && runnable.is_empty() {
        bail!(
            "this workspace runs commands only inside its VMs, and it has none yet. Load the `environments` skill and \
             propose the VMs this work needs with propose_environments; the user approves them"
        );
    }
    let wanted = explicit
        .map(str::to_string)
        .or_else(|| ctx.ws.settings().default_environment.clone());
    if let Some(w) = wanted {
        if let Some(r) = recipes.iter().find(|r| r.name == w) {
            if usable(r.kind) {
                return Ok(w);
            }
            if explicit.is_some() {
                bail!(
                    "this workspace runs commands only inside its VMs; `{w}` is not a VM. Use one of: {}",
                    runnable.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ")
                );
            }
        }
        if explicit.is_some() {
            bail!(
                "no environment {w:?}; available: {}",
                recipes
                    .iter()
                    .map(|r| r.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    match runnable.as_slice() {
        [one] => Ok(one.name.clone()),
        [] => bail!("this workspace has no environment that can run commands; load the `environments` skill and propose one with propose_environments"),
        many => bail!(
            "several environments exist ({}); pass `environment`",
            many.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ")
        ),
    }
}

pub const RUN_COMMAND: &str = "run_command";

struct RunCommand;
#[async_trait]
impl Tool for RunCommand {
    fn name(&self) -> &'static str {
        "run_command"
    }
    fn group(&self) -> &'static str {
        "shell"
    }
    fn description(&self) -> String {
        "Run a bash command in an environment (VM or host) with the workspace files as the working directory. Returns exit code, stdout and stderr (long output is shortened in the middle). Non-interactive: never wait for input. For long-running servers, start them in the background with nohup and log to a file.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["command"], "properties": {
            "command": {"type": "string"},
            "environment": {"type": "string", "description": "Environment name (default: the workspace's)"},
            "cwd": {"type": "string", "description": "Working directory relative to the workspace files"},
            "timeout_secs": {"type": "integer", "description": "Default 120, max 3600"}
        }})
    }
    async fn approval(&self, ctx: &ToolCtx, a: &Value) -> Option<String> {
        let env = pick_env(ctx, opt_s(a, "environment")).unwrap_or_else(|_| "?".into());
        let host = ctx.ws.env_recipes().ok().is_some_and(|recipes| {
            recipes.iter().any(|r| r.name == env && r.kind == EnvKind::Host)
        });
        if host || ctx.ws.settings().command_policy == Policy::Ask {
            return Some(format!(
                "Run in `{env}`: {}",
                a.get("command").and_then(|c| c.as_str()).unwrap_or("")
            ));
        }
        None
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let command = s(&a, "command")?;
        let name = pick_env(ctx, opt_s(&a, "environment"))?;
        // A rebuild or removal cannot take the disk while the command is in flight.
        anyhow::ensure!(!ctx.ws.screen.manual(&name),
            "The user controls this display. Wait for them to give control back or close it.");
        let _lease = ctx.ws.use_env(&name)?;
        let env = ctx.ws.env(&name).await?;
        match env.status().await {
            EnvStatus::Absent if ctx.read_only => {
                bail!("Creating a VM requires permission to make changes.")
            }
            EnvStatus::Absent | EnvStatus::Stopped => {
                ctx.ws.notice(
                    Some(&ctx.agent.id),
                    "info",
                    format!("Starting environment `{name}`…"),
                );
                ctx.ws.start_env(&name).await?;
            }
            EnvStatus::Broken { message } => bail!("environment {name} is broken: {message}"),
            _ => {}
        }
        let timeout = Duration::from_secs(opt_u(&a, "timeout_secs").unwrap_or(120).clamp(1, 3600));
        // Output limits follow the workspace setting; anything longer is
        // saved whole under /outputs for paging.
        let limit = ctx.ws.settings().tool_output_limit.max(4000) as usize;
        let opts = kk_env::OutputOpts {
            max_stdout: limit * 2 / 3,
            max_stderr: limit / 3,
            save_to: Some(ctx.output_path("log")),
            read_only: ctx.read_only,
        };
        let out = env
            .exec_with(
                command,
                opt_s(&a, "cwd").unwrap_or(""),
                timeout,
                &ctx.cancel,
                &opts,
            )
            .await?;
        let mut text = out.render();
        for (label, p, n) in [
            ("stdout", &out.full_stdout, out.stdout_bytes),
            ("stderr", &out.full_stderr, out.stderr_bytes),
        ] {
            if let Some(p) = p {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let note = if n > kk_env::SAVE_CAP {
                    format!(" (first {} MiB of {n} bytes)", kk_env::SAVE_CAP >> 20)
                } else {
                    String::new()
                };
                text.push_str(&format!(
                    "\n[KodoKuru] Full {label}{note} saved: read_file path=/outputs/{name}"
                ));
            }
        }
        ctx.ws.prune_outputs();
        Ok(text)
    }
}
