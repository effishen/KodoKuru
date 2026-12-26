//! Environment management tools.

use anyhow::{Context, Result};
use async_trait::async_trait;
use kk_core::{EnvKind, EnvRecipe, Policy, ToolCall};
use serde_json::{json, Value};
use std::sync::Arc;

use super::{opt_b, opt_s, opt_u, s, Tool, ToolCtx};
use crate::VmAction;

/// Memory kept free for the host and KodoKuru itself.
const HOST_RESERVE_GIB: f64 = 4.0;

#[derive(serde::Deserialize, serde::Serialize, Debug, Clone)]
struct ProposedEnv {
    name: String,
    /// Why this VM, shown to the user.
    purpose: String,
    #[serde(default)]
    image: Option<String>,
    cpus: u32,
    memory: String,
    disk: String,
    #[serde(default)]
    provision: String,
    #[serde(default)]
    local_dirs: Vec<String>,
    #[serde(default = "yes")]
    network: bool,
}

fn yes() -> bool {
    true
}

#[derive(serde::Deserialize, Debug)]
struct Proposal {
    environments: Vec<ProposedEnv>,
    #[serde(default)]
    default: Option<String>,
    #[serde(default)]
    vm_only: Option<bool>,
}

impl ProposedEnv {
    fn recipe(&self) -> EnvRecipe {
        let mut r: EnvRecipe = serde_json::from_value(json!({"name": self.name, "kind": "lima"}))
            .expect("recipe defaults");
        r.description = self.purpose.trim().to_string();
        if let Some(i) = self.image.as_deref().filter(|i| !i.trim().is_empty()) {
            r.image = i.trim().to_string();
        }
        r.cpus = self.cpus;
        r.memory = self.memory.trim().to_string();
        r.disk = self.disk.trim().to_string();
        r.provision = self.provision.clone();
        r.local_dirs = self
            .local_dirs
            .iter()
            .map(|d| d.trim().trim_matches('/').to_string())
            .filter(|d| !d.is_empty())
            .collect();
        r.network = self.network;
        r
    }
}

/// Parse and check a proposal against this machine's resources.
fn check_proposal(ctx: &ToolCtx, a: &Value) -> Result<Proposal> {
    let p: Proposal =
        serde_json::from_value(a.clone()).map_err(|e| anyhow::anyhow!("bad proposal: {e}"))?;
    anyhow::ensure!(!p.environments.is_empty(), "propose at least one VM");
    anyhow::ensure!(
        p.vm_only != Some(false) || !ctx.ws.settings().vm_only,
        "A VM proposal cannot turn off the workspace VM-only setting."
    );
    anyhow::ensure!(
        p.environments.len() <= 4,
        "propose at most 4 VMs; combine roles where you can"
    );
    let max_cpus = ctx.ws.rt.home.machine.max_vm_cpus.max(1);
    let host_mem = kk_env::host_memory_gib();
    let mut total_mem = 0.0;
    let mut names = std::collections::HashSet::new();
    for e in &p.environments {
        anyhow::ensure!(
            names.insert(e.name.clone()),
            "duplicate VM name {:?}",
            e.name
        );
        anyhow::ensure!(
            !e.purpose.trim().is_empty(),
            "say what VM {:?} is for (purpose)",
            e.name
        );
        let r = e.recipe();
        r.validate()?;
        anyhow::ensure!(
            r.cpus <= max_cpus,
            "VM {:?} asks for {} CPUs; this machine allows at most {max_cpus} per VM",
            e.name,
            r.cpus
        );
        let mem = kk_env::parse_gib(&r.memory).with_context(|| {
            format!("VM {:?}: bad memory {:?} (use e.g. 8GiB)", e.name, r.memory)
        })?;
        let disk = kk_env::parse_gib(&r.disk)
            .with_context(|| format!("VM {:?}: bad disk {:?} (use e.g. 40GiB)", e.name, r.disk))?;
        anyhow::ensure!(
            mem >= 1.0,
            "VM {:?}: give it at least 1GiB of memory",
            e.name
        );
        anyhow::ensure!(
            disk >= 10.0,
            "VM {:?}: give it at least 10GiB of disk",
            e.name
        );
        total_mem += mem;
    }
    if host_mem > 0.0 {
        let budget = (host_mem - HOST_RESERVE_GIB).max(1.0);
        anyhow::ensure!(
            total_mem <= budget,
            "these VMs need {total_mem:.0} GiB of memory together; this machine has {host_mem:.0} GiB and keeps \
             {HOST_RESERVE_GIB:.0} GiB for itself, so at most {budget:.0} GiB. Make them smaller or combine them"
        );
    }
    if let Some(d) = &p.default {
        anyhow::ensure!(
            p.environments.iter().any(|e| &e.name == d),
            "default {d:?} is not one of the proposed VMs"
        );
    }
    Ok(p)
}

/// Propose VMs for this workspace; the user approves (and may edit) them,
/// then KodoKuru creates and starts them.
pub const PROPOSE: &str = "propose_environments";

struct ProposeEnvironments;
#[async_trait]
impl Tool for ProposeEnvironments {
    fn name(&self) -> &'static str {
        "propose_environments"
    }
    fn group(&self) -> &'static str {
        "env"
    }
    fn description(&self) -> String {
        "Propose the VMs this workspace needs (usually during design, before running commands). The user sees each VM with its purpose and size, can edit it, and approves or rejects; approved VMs are created and started (the first time can take several minutes), and from then on commands run only inside them. Each VM is an isolated Ubuntu LTS machine with the workspace files at /workspace and the read-only inputs at /inputs. Keep the number small: one VM unless the work clearly needs separation (e.g. an untrusted-sample VM next to a tooling VM).".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["environments"], "properties": {
            "environments": {"type": "array", "items": {"type": "object", "required": ["name", "purpose", "cpus", "memory", "disk"], "properties": {
                "name": {"type": "string", "description": "short id, e.g. dev or sandbox"},
                "purpose": {"type": "string", "description": "one or two sentences: what runs here and why it's a separate VM"},
                "image": {"type": "string", "description": "Lima template (default template:ubuntu-lts)"},
                "cpus": {"type": "integer"},
                "memory": {"type": "string", "description": "e.g. 8GiB"},
                "disk": {"type": "string", "description": "e.g. 40GiB"},
                "provision": {"type": "string", "description": "bash script run as root on first boot: install everything the work needs"},
                "local_dirs": {"type": "array", "items": {"type": "string"}, "description": "build/dependency folders to keep on the VM disk for speed, e.g. node_modules, target, .venv"},
                "network": {"type": "boolean", "description": "allow outbound traffic after provisioning"}
            }}},
            "default": {"type": "string", "description": "VM commands run in by default (default: the first)"},
            "vm_only": {"type": "boolean", "description": "run commands only inside VMs from now on (default true)"}
        }})
    }
    fn editable(&self) -> bool {
        true
    }
    async fn approval(&self, ctx: &ToolCtx, a: &Value) -> Option<String> {
        // An invalid proposal goes straight back to the agent.
        let p = check_proposal(ctx, a).ok()?;
        if ctx.read_only || ctx.ws.settings().env_policy == Policy::Auto {
            return None;
        }
        let list: Vec<String> = p
            .environments
            .iter()
            .map(|e| format!("{} ({} CPU, {}, {} disk)", e.name, e.cpus, e.memory, e.disk))
            .collect();
        Some(format!(
            "Create {} VM{}: {}",
            list.len(),
            if list.len() == 1 { "" } else { "s" },
            list.join("; ")
        ))
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let p = check_proposal(ctx, &a)?;
        // The exception in execute_tool allows validation only.
        if ctx.read_only {
            anyhow::bail!("The proposal is valid. No VM was created. Submit the proposal again when changes are allowed.");
        }
        let existing = ctx.ws.env_recipes()?;
        let mut out = Vec::new();
        for e in &p.environments {
            let r = e.recipe();
            if existing.iter().any(|x| x.name == r.name) {
                out.push(format!("- `{}`: recipe updated. Existing disks keep their previous setup. Use env_rebuild on this VM to apply the new recipe", r.name));
            }
            ctx.ws.define_env(r).await?;
        }
        let default = p
            .default
            .clone()
            .unwrap_or_else(|| p.environments[0].name.clone());
        let vm_only = p.vm_only.unwrap_or(true);
        ctx.ws.update_manifest(|m| {
            m.settings.default_environment = Some(default.clone());
            m.settings.vm_only = vm_only;
        })?;
        let mut failed = false;
        for e in &p.environments {
            ctx.ws.notice(
                Some(&ctx.agent.id),
                "info",
                format!("Creating and starting VM `{}`…", e.name),
            );
            match ctx.ws.start_env(&e.name).await {
                Ok(()) => out.push(format!(
                    "- `{}`: running ({} CPU, {}, {} disk)",
                    e.name, e.cpus, e.memory, e.disk
                )),
                Err(err) => {
                    failed = true;
                    out.push(format!("- `{}`: FAILED to start: {err:#}", e.name))
                }
            }
        }
        let mut msg = format!(
            "VMs for this workspace:\n{}\n\nDefault for commands: `{default}`.",
            out.join("\n")
        );
        if vm_only {
            msg.push_str(" Commands now run only inside these VMs.");
        }
        msg.push_str(
            " Workspace files are at /workspace and read-only inputs at /inputs inside each VM.",
        );
        if failed {
            msg.push_str(" Some VMs failed; tell the user what failed (the VM check in Settings → About can help diagnose) before going on.");
        }
        Ok(msg)
    }
}

pub fn tools() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(ProposeEnvironments),
        Arc::new(EnvList),
        Arc::new(EnvStart),
        Arc::new(EnvStop),
        Arc::new(EnvDefine),
        Arc::new(VmAction::Rebuild),
        Arc::new(VmAction::Remove),
    ]
}

struct EnvList;
#[async_trait]
impl Tool for EnvList {
    fn name(&self) -> &'static str {
        "env_list"
    }
    fn changes_things(&self) -> bool {
        false
    }
    fn group(&self) -> &'static str {
        "env"
    }
    fn description(&self) -> String {
        "List this workspace's environments with their recipe and current status.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }
    async fn run(&self, ctx: &ToolCtx, _a: Value) -> Result<String> {
        let st = ctx.ws.env_statuses().await;
        if st.is_empty() {
            return Ok("No environments defined. Use env_define to create one.".into());
        }
        Ok(st
            .iter()
            .map(|(r, s)| {
                format!(
                    "- {} kind={:?} status={} cpus={} memory={} disk={} local_dirs=[{}] — {}",
                    r.name,
                    r.kind,
                    serde_json::to_value(s)
                        .ok()
                        .and_then(|v| v["state"].as_str().map(str::to_string))
                        .unwrap_or_default(),
                    r.cpus,
                    r.memory,
                    r.disk,
                    r.local_dirs.join(", "),
                    r.description
                )
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

struct EnvStart;
#[async_trait]
impl Tool for EnvStart {
    fn name(&self) -> &'static str {
        "env_start"
    }
    fn group(&self) -> &'static str {
        "env"
    }
    fn description(&self) -> String {
        "Start an environment (creating the VM from its recipe the first time, which can take several minutes).".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["name"], "properties": {"name": {"type": "string"}}})
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let name = s(&a, "name")?;
        ctx.ws.start_env(name).await?;
        Ok(format!("Environment {name} is running."))
    }
}

struct EnvStop;
#[async_trait]
impl Tool for EnvStop {
    fn name(&self) -> &'static str {
        "env_stop"
    }
    fn group(&self) -> &'static str {
        "env"
    }
    fn description(&self) -> String {
        "Stop a running environment.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["name"], "properties": {"name": {"type": "string"}}})
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let name = s(&a, "name")?;
        ctx.ws.stop_env(name).await?;
        Ok(format!("Environment {name} stopped."))
    }
}

#[async_trait]
impl Tool for VmAction {
    fn name(&self) -> &'static str {
        match self {
            Self::Rebuild => "env_rebuild",
            Self::Remove => "env_remove",
        }
    }

    fn group(&self) -> &'static str {
        "env"
    }

    fn description(&self) -> String {
        match self {
            Self::Rebuild => "Ask to replace this workspace VM's disk and start it from the latest saved recipe. Use after env_define to apply provisioning changes. Waits for the VM to start.",
            Self::Remove => "Ask to permanently remove a named VM, its disk and its saved recipe from this workspace. To apply recipe changes use env_rebuild instead.",
        }.into()
    }

    fn parameters(&self) -> Value {
        json!({"type": "object", "additionalProperties": false, "required": ["name"],
            "properties": {"name": {"type": "string", "description": "Exact VM name from env_list"}}})
    }

    async fn run(&self, ctx: &ToolCtx, args: Value) -> Result<String> {
        let w = &ctx.ws;
        let name = s(&args, "name")?;
        anyhow::ensure!(args.as_object().is_some_and(|a| a.len() == 1), "Specify only the VM name.");
        anyhow::ensure!(
            !ctx.read_only && w.restriction(&ctx.agent)?.is_none()
                && w.eval_mode.is_none() && !w.monitors(),
            "VM changes are unavailable in this run."
        );
        let (r, revision) = w.review_vm(name).await?;
        let action = match self {
            Self::Rebuild => format!(
                "Rebuild VM “{name}” from its saved recipe and start it now? {} CPU, {} memory, {} disk. Network after setup is {}.",
                r.cpus, r.memory, r.disk, if r.network { "on" } else { "off" }
            ),
            Self::Remove => format!("Remove VM “{name}” and its saved recipe permanently?"),
        };
        let summary = format!(
            "{action} This stops the VM and deletes its disk, including installed software and VM-local folders. Shared workspace files and inputs stay."
        );
        // Never rely on the automatic creation policy for disk deletion.
        // Only show the VM name and folder list, never the provision script.
        let call = ToolCall {
            id: ctx.call_id.clone(),
            name: self.name().into(),
            arguments: json!({"name": name, "local_dirs": r.local_dirs}).to_string(),
        };
        let decision = w.request_approval(&ctx.agent.id, &call, summary, false, &ctx.cancel).await?;
        anyhow::ensure!(decision.approved, "VM change declined. Do not retry. {}", decision.note.trim());
        anyhow::ensure!(
            !ctx.cancel.is_cancelled() && w.restriction(&ctx.agent)?.is_none(),
            "Permission changed. Request a new review."
        );
        w.begin_vm_change(name, *self, &revision).await?.await??;
        Ok(match self {
            Self::Rebuild => format!("VM `{name}` was rebuilt and is running. Verify the requested dependencies with run_command in this VM."),
            Self::Remove => format!("VM `{name}`, its disk and recipe were removed. Shared workspace files and inputs were kept."),
        })
    }
}

struct EnvDefine;
#[async_trait]
impl Tool for EnvDefine {
    fn name(&self) -> &'static str {
        "env_define"
    }
    fn group(&self) -> &'static str {
        "env"
    }
    fn description(&self) -> String {
        "Create or change an environment recipe. kind=lima is an isolated Linux VM (Ubuntu by default) built from the recipe, with the workspace files at /workspace. Put every package the work needs in `provision` so the VM can be rebuilt anywhere. Use env_rebuild with the same name to apply changes to an existing VM.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["name", "kind"], "properties": {
            "name": {"type": "string"},
            "kind": {"type": "string", "enum": ["lima", "host", "none"]},
            "description": {"type": "string"},
            "image": {"type": "string", "description": "Lima template, default template:ubuntu-lts"},
            "cpus": {"type": "integer"},
            "memory": {"type": "string", "description": "e.g. 4GiB"},
            "disk": {"type": "string", "description": "e.g. 40GiB"},
            "provision": {"type": "string", "description": "bash script run as root on first boot"},
            "network": {"type": "boolean", "description": "allow outbound traffic after provisioning"},
            "local_dirs": {"type": "array", "items": {"type": "string"}, "description": "build/dependency folders (relative, e.g. node_modules, target) to keep on the VM disk for speed"}
        }})
    }
    async fn approval(&self, ctx: &ToolCtx, a: &Value) -> Option<String> {
        let kind = a.get("kind").and_then(|v| v.as_str()).unwrap_or("");
        if kind == "host" && ctx.ws.settings().vm_only {
            return None; // refused in run()
        }
        // Host environments are unisolated: always ask.
        if kind == "host" || ctx.ws.settings().env_policy == Policy::Ask {
            return Some(format!(
                "Define {kind} environment `{}`",
                a.get("name").and_then(|v| v.as_str()).unwrap_or("?")
            ));
        }
        None
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let name = s(&a, "name")?;
        let mut r: EnvRecipe = ctx
            .ws
            .env_recipes()?
            .into_iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| {
                serde_json::from_value(json!({"name": name})).expect("recipe defaults")
            });
        r.kind = match s(&a, "kind")? {
            "lima" => EnvKind::Lima,
            "host" => EnvKind::Host,
            _ => EnvKind::None,
        };
        anyhow::ensure!(
            !(r.kind == EnvKind::Host && ctx.ws.settings().vm_only),
            "this workspace runs commands only inside VMs; host environments are not allowed"
        );
        if let Some(v) = opt_s(&a, "description") {
            r.description = v.into();
        }
        if let Some(v) = opt_s(&a, "image") {
            r.image = v.into();
        }
        if let Some(v) = opt_u(&a, "cpus") {
            let max = ctx.ws.rt.home.machine.max_vm_cpus.max(1) as u64;
            r.cpus = v.clamp(1, max) as u32;
        }
        if let Some(v) = opt_s(&a, "memory") {
            r.memory = v.into();
        }
        if let Some(v) = opt_s(&a, "disk") {
            r.disk = v.into();
        }
        if let Some(v) = opt_s(&a, "provision") {
            r.provision = v.into();
        }
        if let Some(v) = opt_b(&a, "network") {
            r.network = v;
        }
        if let Some(v) = a.get("local_dirs").and_then(|v| v.as_array()) {
            r.local_dirs = v
                .iter()
                .filter_map(|x| x.as_str().map(|s| s.trim().trim_matches('/').to_string()))
                .collect();
        }
        r.validate()?;
        ctx.ws.define_env(r.clone()).await?;
        Ok(if r.kind == EnvKind::Lima {
            format!("Saved VM recipe `{name}`. Use env_start for the first build. An existing VM keeps its disk and installed packages until you call env_rebuild with this name.")
        } else {
            format!("Environment `{name}` saved ({:?}).", r.kind)
        })
    }
}
