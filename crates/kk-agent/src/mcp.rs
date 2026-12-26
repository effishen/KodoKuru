//! KodoKuru's tools for Claude Code, over MCP.
//!
//! When a workspace agent runs on Claude Code, Claude Code starts
//! `kodokuru mcp-bridge` as a stdio MCP server inside its sandbox. The
//! bridge only relays bytes to this server, on a Unix socket in the home's
//! `run/` folder (mode 0600), after sending the run's one-time token. The
//! token picks the workspace, agent and run it may act for; it is
//! registered for the duration of one Claude Code invocation.
//!
//! Tools run through the same path as for KodoKuru's own loop
//! ([`crate::agent::execute_tool`]): approvals, plan-first and read-only
//! restrictions, VM-only commands and output caps all apply. The
//! `permission` tool is Claude Code's permission gate
//! (`--permission-prompt-tool`): it decides Claude Code's own file and web
//! tools by the same rules.

use anyhow::{Context, Result};
use kk_core::*;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::agent::{self, Abort};
use crate::runtime::Runtime;
use crate::tools::{self, Tool, ToolCtx};
use crate::workspace::{RunCtl, Workspace};

/// MCP server name as Claude Code sees it (tools are `mcp__kodokuru__*`).
pub const SERVER: &str = "kodokuru";
/// The permission gate's tool name.
pub const PERMISSION_TOOL: &str = "permission";
/// KodoKuru tools Claude Code doesn't get, because its own built-in tools do
/// the same inside the sandbox. The shared library needs MCP even with native skills.
const NATIVE: &[&str] = &[
    "list_files",
    "read_file",
    "write_file",
    "edit_file",
    "search_text",
];

/// What one registered agent-program run (Claude Code, Codex) may act for.
pub struct McpSession {
    pub ws: Arc<Workspace>,
    pub agent: AgentInfo,
    pub ctl: RunCtl,
    pub only: Option<&'static [&'static str]>,
    /// Include KodoKuru's file tools (Codex: it gets no shell
    /// and a read-only view of the files, so all reading and changing goes
    /// through KodoKuru). Claude Code uses its own file tools instead.
    pub all_tools: bool,
    pub active: Arc<tokio::sync::RwLock<()>>,
}

#[derive(Default)]
pub struct Registry {
    sessions: Mutex<HashMap<String, Arc<McpSession>>>,
    socket: tokio::sync::OnceCell<PathBuf>,
}

/// Unregisters the session when the Claude Code invocation ends.
pub struct Registration {
    rt: Arc<Runtime>,
    pub token: String,
    pub active: Arc<tokio::sync::RwLock<()>>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.rt.mcp.sessions.lock().unwrap().remove(&self.token);
    }
}

impl Registry {
    pub fn register(rt: &Arc<Runtime>, s: McpSession) -> Registration {
        let token: String = {
            use rand::Rng;
            let b: [u8; 32] = rand::thread_rng().gen();
            b.iter().map(|x| format!("{x:02x}")).collect()
        };
        let active = s.active.clone();
        rt.mcp
            .sessions
            .lock()
            .unwrap()
            .insert(token.clone(), Arc::new(s));
        Registration {
            active,
            rt: rt.clone(),
            token,
        }
    }

    /// The socket path, starting the listener on first use.
    pub async fn socket(rt: &Arc<Runtime>) -> Result<PathBuf> {
        let rt2 = rt.clone();
        rt.mcp
            .socket
            .get_or_try_init(|| async move {
                let path = socket_path(&rt2.home.root);
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                let _ = std::fs::remove_file(&path);
                let listener = tokio::net::UnixListener::bind(&path)
                    .with_context(|| format!("binding {}", path.display()))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
                }
                let rt3 = rt2.clone();
                tokio::spawn(async move {
                    loop {
                        match listener.accept().await {
                            Ok((stream, _)) => {
                                let rt = rt3.clone();
                                tokio::spawn(async move {
                                    if let Err(e) = serve(rt, stream).await {
                                        tracing::debug!("mcp connection ended: {e:#}");
                                    }
                                });
                            }
                            Err(e) => {
                                tracing::warn!("mcp accept: {e}");
                                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                            }
                        }
                    }
                });
                Ok::<_, anyhow::Error>(path)
            })
            .await
            .cloned()
    }
}

/// `run/mcp.sock` in the home, or a short path under the temp folder when
/// that would exceed the Unix socket path limit.
fn socket_path(home: &Path) -> PathBuf {
    let p = home.join("run").join("mcp.sock");
    if p.as_os_str().len() < 100 {
        return p;
    }
    let tag: String = {
        let s = home.to_string_lossy();
        let mut h: u64 = 1469598103934665603;
        for b in s.bytes() {
            h = (h ^ b as u64).wrapping_mul(1099511628211);
        }
        format!("{h:016x}")
    };
    std::env::temp_dir()
        .join(format!("kodokuru-{tag}"))
        .join("mcp.sock")
}

async fn serve(rt: Arc<Runtime>, stream: tokio::net::UnixStream) -> Result<()> {
    let (r, mut w) = stream.into_split();
    let mut lines = BufReader::new(r).lines();
    let first = lines.next_line().await?.context("no token")?;
    let token = serde_json::from_str::<Value>(&first)
        .ok()
        .and_then(|v| v["token"].as_str().map(str::to_string))
        .unwrap_or(first);
    let Some(session) = rt.mcp.sessions.lock().unwrap().get(token.trim()).cloned() else {
        anyhow::bail!("unknown or expired MCP token");
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            if w.write_all(line.as_bytes()).await.is_err()
                || w.write_all(b"\n").await.is_err()
                || w.flush().await.is_err()
            {
                break;
            }
        }
    });
    while let Some(line) = lines.next_line().await? {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if msg.get("id").is_none() || msg.get("method").is_none() {
            continue; // notifications and responses
        }
        let (s, tx) = (session.clone(), tx.clone());
        tokio::spawn(async move {
            let id = msg["id"].clone();
            let reply = match handle(&s, &msg).await {
                Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                Err(e) => {
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": format!("{e:#}")}})
                }
            };
            let _ = tx.send(reply.to_string());
        });
    }
    drop(tx);
    let _ = writer.await;
    Ok(())
}

fn tctx(s: &McpSession) -> ToolCtx {
    ToolCtx {
        ws: s.ws.clone(),
        agent: s.agent.clone(),
        cancel: s.ctl.cancel.clone(),
        ctl: s.ctl.clone(),
        call_id: String::new(),
        read_only: false,
    }
}

/// The KodoKuru tools this agent gets in Claude Code.
pub(crate) async fn tools_for(
    ctx: &ToolCtx,
    only: Option<&'static [&'static str]>,
) -> Vec<Arc<dyn Tool>> {
    tools_for_program(ctx, only, false).await
}

/// The KodoKuru tools an agent program gets (`all`: file tools included).
pub(crate) async fn tools_for_program(
    ctx: &ToolCtx,
    only: Option<&'static [&'static str]>,
    all: bool,
) -> Vec<Arc<dyn Tool>> {
    let groups: BTreeSet<String> = if ctx.agent.is_main() {
        tools::GROUPS.iter().map(|(g, _)| g.to_string()).collect()
    } else {
        let mut g: BTreeSet<String> = tools::HELPER_BASE.iter().map(|s| s.to_string()).collect();
        if let Some(name) = &ctx.agent.skill {
            if let Ok(Some(s)) = ctx.ws.find_skill(name) {
                g.extend(s.tools);
            }
        }
        g
    };
    tools::available(ctx, &groups, only)
        .await
        .into_iter()
        .filter(|t| {
            all || match t.name() {
                "use_skill" => ctx.ws.eval_mode.is_none(),
                name => !NATIVE.contains(&name),
            }
        })
        .collect()
}

async fn handle(s: &McpSession, msg: &Value) -> Result<Value> {
    let params = &msg["params"];
    match msg["method"].as_str().unwrap_or("") {
        "initialize" => Ok(json!({
            "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": SERVER, "version": env!("CARGO_PKG_VERSION")},
            "instructions": "KodoKuru workspace tools: commands run in the workspace's VMs; delegate hands work to helpers; the ledger and checklist are shared with the user.",
        })),
        "ping" => Ok(json!({})),
        "tools/list" => {
            let ctx = tctx(s);
            let mut list: Vec<Value> = tools_for_program(&ctx, s.only, s.all_tools)
                .await
                .iter()
                .map(|t| json!({"name": t.name(), "description": t.description(), "inputSchema": t.parameters()}))
                .collect();
            // The permission gate is Claude Code's (--permission-prompt-tool).
            if !s.all_tools {
                list.push(json!({
                "name": PERMISSION_TOOL,
                "description": "Internal: KodoKuru's permission gate for Claude Code's built-in tools. Not for direct use.",
                "inputSchema": {"type": "object", "properties": {"tool_name": {"type": "string"}, "input": {"type": "object"}, "tool_use_id": {"type": "string"}}, "required": ["tool_name"]},
            }));
            }
            Ok(json!({"tools": list}))
        }
        "tools/call" => {
            let _active = s.active.read().await;
            let name = params["name"].as_str().unwrap_or("").to_string();
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if name == PERMISSION_TOOL {
                let decision = permission(s, &args).await;
                return Ok(json!({"content": [{"type": "text", "text": decision.to_string()}]}));
            }
            let ctx = tctx(s);
            let tools = tools_for_program(&ctx, s.only, s.all_tools).await;
            let call = ToolCall {
                id: format!("mcp-{}", short_id("c")),
                name: name.clone(),
                arguments: args.to_string(),
            };
            let (text, is_error) = match agent::execute_tool(&s.ws, &ctx, &tools, &call).await {
                Ok(r) => r,
                Err(Abort::Exit(_)) => ("The run was stopped.".to_string(), true),
                Err(Abort::Fail(e)) => (format!("Error: {e:#}"), true),
            };
            Ok(json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
        }
        "resources/list" => Ok(json!({"resources": []})),
        "prompts/list" => Ok(json!({"prompts": []})),
        other => anyhow::bail!("method not supported: {other}"),
    }
}

/// Paths Claude Code's own file tools may change.
fn writable_path(p: &str) -> bool {
    let p = Path::new(p);
    if p.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    p.starts_with("/workspace") || p.starts_with("/outputs")
}

/// Claude Code's permission gate: the same rules as KodoKuru's own tools.
async fn permission(s: &McpSession, args: &Value) -> Value {
    let tool = args["tool_name"].as_str().unwrap_or("");
    let input = args.get("input").cloned().unwrap_or_else(|| json!({}));
    let allow = || json!({"behavior": "allow", "updatedInput": input.clone()});
    let deny = |m: String| json!({"behavior": "deny", "message": m});
    if s.ctl.stale() {
        return deny("Superseded by a new user message.".into());
    }
    let restriction = match s.ws.restriction(&s.agent) {
        Ok(r) => r,
        Err(e) => return deny(format!("KodoKuru could not check permissions: {e:#}")),
    };
    match tool {
        "Read" | "Glob" | "Grep" | "LS" | "ToolSearch" | "Skill" | "WebSearch" | "Task"
        | "Agent" => allow(),
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => {
            if let Some(why) = restriction {
                return deny(format!("Changing files is not allowed {why}."));
            }
            let path = input["file_path"]
                .as_str()
                .or(input["notebook_path"].as_str())
                .unwrap_or("");
            if !writable_path(path) {
                return deny(format!("KodoKuru only allows changes under /workspace and /outputs (not `{path}`); /inputs is read-only."));
            }
            allow()
        }
        "WebFetch" => {
            if s.ws.settings().command_policy == Policy::Auto {
                return allow();
            }
            let url = input["url"].as_str().unwrap_or("").to_string();
            let call = ToolCall {
                id: format!("mcp-{}", short_id("c")),
                name: "WebFetch".into(),
                arguments: input.to_string(),
            };
            match s
                .ws
                .request_approval(
                    &s.agent.id,
                    &call,
                    format!("Fetch a web page: {url}"),
                    false,
                    &s.ctl,
                )
                .await
            {
                Ok(a) if a.approved => allow(),
                Ok(a) => deny(format!(
                    "The user declined fetching {url}.{}",
                    if a.note.is_empty() {
                        String::new()
                    } else {
                        format!(" Note: {}", a.note)
                    }
                )),
                Err(_) => deny("The run was stopped.".into()),
            }
        }
        t if t.starts_with(&format!("mcp__{SERVER}__")) => allow(), // checked when the tool runs
        other => deny(format!("`{other}` is not available in KodoKuru.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writable_paths() {
        assert!(writable_path("/workspace/src/main.rs"));
        assert!(writable_path("/outputs/x.txt"));
        assert!(!writable_path("/inputs/data.txt"));
        assert!(!writable_path("/workspace/../etc/passwd"));
        assert!(!writable_path("/etc/passwd"));
        assert!(!writable_path(""));
    }

    #[test]
    fn long_homes_get_a_short_socket() {
        let short = socket_path(Path::new("/home/u/.local/share/kodokuru"));
        assert!(short.ends_with("run/mcp.sock"));
        let long = socket_path(&PathBuf::from(format!("/tmp/{}", "x".repeat(120))));
        assert!(long.as_os_str().len() < 100, "{}", long.display());
    }
}
