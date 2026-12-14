//! Tools agents can call, organised in groups. The main agent always has
//! the base groups; helpers get a smaller set. Other groups (`env`, `state`,
//! `media`, `skills`) are unlocked by loading a skill that needs them, which
//! keeps the tool list short — tool choice degrades as the list grows,
//! especially on smaller local models.

pub(crate) mod board;
pub(crate) mod refs;
pub use board::render_checklist;
pub(crate) mod delegate;
pub(crate) mod envs;
mod fs;
pub(crate) mod ledger;
mod media;
mod plan;
mod recall;
pub(crate) mod shell;
mod skills;
mod state;

use anyhow::Result;
use async_trait::async_trait;
use kk_core::{AgentInfo, EngineKind, ToolCall};
use serde_json::Value;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

use crate::workspace::Workspace;

#[derive(Clone)]
pub struct ToolCtx {
    pub ws: Arc<Workspace>,
    pub agent: AgentInfo,
    pub cancel: CancellationToken,
    /// The run this tool call belongs to (helpers share their parent's).
    pub ctl: crate::workspace::RunCtl,
    /// Id of the tool call being executed (empty outside a call).
    pub call_id: String,
    /// Set by the harness: this call may not change anything (commands run
    /// confined read-only).
    pub read_only: bool,
}

impl ToolCtx {
    /// Where the complete output of this call is saved when it is too long
    /// for the context (`/outputs/<call>` for the agent).
    pub fn output_path(&self, ext: &str) -> std::path::PathBuf {
        let id: String = self
            .call_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .take(64)
            .collect();
        let id = if id.is_empty() {
            format!("out-{}", kk_core::now().timestamp_millis())
        } else {
            id
        };
        self.ws.outputs_dir().join(format!("{id}.{ext}"))
    }
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    fn group(&self) -> &'static str;
    fn description(&self) -> String;
    fn parameters(&self) -> Value;
    /// Whether the tool changes anything (files, VMs, state, outside
    /// services). Enforced by the harness, not the prompt: reviewers and
    /// plan-first workspaces (before the plan is approved) can't use tools
    /// that change things; their shell commands run confined read-only.
    fn changes_things(&self) -> bool {
        true
    }
    /// Whether the user may edit the arguments on the approval card.
    fn editable(&self) -> bool {
        false
    }
    /// Some(summary) if this call needs the user's approval first.
    async fn approval(&self, _ctx: &ToolCtx, _args: &Value) -> Option<String> {
        None
    }
    /// Whether the tool is usable at all (e.g. media tools need a matching
    /// engine).
    async fn available(&self, _ctx: &ToolCtx) -> bool {
        true
    }
    async fn run(&self, ctx: &ToolCtx, args: Value) -> Result<String>;
}

pub fn all() -> Vec<Arc<dyn Tool>> {
    let mut v: Vec<Arc<dyn Tool>> = Vec::new();
    v.extend(fs::tools());
    v.extend(shell::tools());
    v.extend(board::tools());
    v.extend(skills::tools());
    v.extend(delegate::tools());
    v.extend(envs::tools());
    v.extend(state::tools());
    v.extend(media::tools());
    v.extend(recall::tools());
    v.extend(plan::tools());
    v.extend(ledger::tools());
    v.extend(refs::tools());
    v
}

pub const GROUPS: &[(&str, &str)] = &[
    (
        "fs",
        "Read, write, edit, search, move and delete workspace files",
    ),
    ("shell", "Run shell commands in an environment"),
    ("checklist", "Maintain a step-by-step checklist"),
    (
        "tasks",
        "Workspace task list that persists across conversations",
    ),
    ("core", "Load skills, list engines, recall earlier context"),
    ("delegate", "Hand a task to a fresh-context helper"),
    ("env", "Define, start, stop and rebuild environments"),
    ("state", "Structured world state and dice"),
    ("media", "Text-to-speech and image generation"),
    ("skills", "Save new skills"),
    ("refs", "Read referenced workspaces and ask their agents"),
];

/// Groups the main agent always has.
pub const MAIN_BASE: &[&str] = &[
    "fs",
    "shell",
    "checklist",
    "tasks",
    "core",
    "delegate",
    "refs",
];
/// Groups a helper always has (helpers can't delegate further).
pub const HELPER_BASE: &[&str] = &["fs", "shell", "checklist", "core", "refs"];
/// Tools an independent reviewer may use: look and run, but not change files.
pub const REVIEWER_TOOLS: &[&str] = &[
    "list_files",
    "read_file",
    "search_text",
    "run_command",
    "use_skill",
    "update_checklist",
    "state_get",
    "env_list",
    "recall",
    "ledger_search",
    "ref_info",
    "ref_conversation",
    "ref_search",
];

/// Tools available given the unlocked groups, optionally restricted to names.
pub async fn available(
    ctx: &ToolCtx,
    groups: &std::collections::BTreeSet<String>,
    only: Option<&[&str]>,
) -> Vec<Arc<dyn Tool>> {
    let mut out = Vec::new();
    for t in all() {
        if !groups.contains(t.group()) {
            continue;
        }
        if let Some(only) = only {
            if !only.contains(&t.name()) {
                continue;
            }
        }
        if t.available(ctx).await {
            out.push(t);
        }
    }
    out
}

pub fn specs(tools: &[Arc<dyn Tool>]) -> Vec<kk_llm::ToolSpec> {
    tools
        .iter()
        .map(|t| kk_llm::ToolSpec {
            name: t.name().into(),
            description: t.description(),
            parameters: t.parameters(),
        })
        .collect()
}

/// Tool descriptions for engines in text tool-call mode.
pub fn text_instructions(tools: &[Arc<dyn Tool>]) -> String {
    let mut s = String::from(
        "To call a tool, write a block exactly like this (one block per call, JSON inside):\n<tool_call>\n{\"name\": \"tool_name\", \"arguments\": {\"param\": \"value\"}}\n</tool_call>\nYou may call several tools in one reply. Results come back as `[Tool result: name]` messages. When you need no tool, just answer.\n\nAvailable tools:\n",
    );
    for t in tools {
        s.push_str(&format!(
            "\n### {}\n{}\nParameters (JSON schema): {}\n",
            t.name(),
            t.description(),
            t.parameters()
        ));
    }
    s
}

/// Parse tool arguments, repairing slightly broken JSON from local models.
pub fn parse_args(call: &ToolCall) -> Result<Value, String> {
    let fixed = kk_llm::repair_json(&call.arguments).ok_or_else(|| {
        format!(
            "Could not parse the arguments of `{}` as JSON: {}. Send the call again with valid JSON arguments.",
            call.name,
            kk_llm::truncate(&call.arguments, 300)
        )
    })?;
    let v: Value = serde_json::from_str(&fixed).map_err(|e| e.to_string())?;
    match v {
        Value::Object(_) => Ok(v),
        Value::Null => Ok(Value::Object(Default::default())),
        other => Err(format!(
            "arguments of `{}` must be a JSON object, got {other}",
            call.name
        )),
    }
}

// --------------------------------------------------------------- helpers

pub(crate) fn s<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("missing required string parameter `{key}`"))
}

pub(crate) fn opt_s<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
}

pub(crate) fn opt_u(args: &Value, key: &str) -> Option<u64> {
    args.get(key).and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
    })
}

pub(crate) fn opt_b(args: &Value, key: &str) -> Option<bool> {
    args.get(key)
        .and_then(|v| v.as_bool().or_else(|| v.as_str().map(|s| s == "true")))
}

pub(crate) fn str_list(args: &Value, key: &str) -> Vec<String> {
    match args.get(key) {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        Some(Value::String(s)) => s
            .split(',')
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect(),
        _ => vec![],
    }
}

/// Engines of a kind the workspace may use.
pub(crate) async fn engines_of_kind(ctx: &ToolCtx, kind: EngineKind) -> Vec<kk_core::EngineConfig> {
    let engines = ctx.ws.rt.engines().await;
    let settings = ctx.ws.settings();
    engines
        .engines
        .into_iter()
        .filter(|e| e.kind == kind && settings.engine_allowed(e))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_names_unique_and_grouped() {
        let tools = all();
        let mut names: Vec<&str> = tools.iter().map(|t| t.name()).collect();
        names.sort();
        let n = names.len();
        names.dedup();
        assert_eq!(n, names.len(), "duplicate tool names");
        for t in &tools {
            assert!(
                GROUPS.iter().any(|(g, _)| *g == t.group()),
                "{} has unknown group",
                t.name()
            );
            assert_eq!(t.parameters()["type"], "object", "{}", t.name());
        }
    }

    #[test]
    fn args_parsing() {
        let c = ToolCall {
            id: "1".into(),
            name: "x".into(),
            arguments: "{\"a\": 1,}".into(),
        };
        assert_eq!(parse_args(&c).unwrap()["a"], 1);
        let c = ToolCall {
            id: "1".into(),
            name: "x".into(),
            arguments: "".into(),
        };
        assert!(parse_args(&c).unwrap().is_object());
        let c = ToolCall {
            id: "1".into(),
            name: "x".into(),
            arguments: "[1]".into(),
        };
        assert!(parse_args(&c).is_err());
    }
}
