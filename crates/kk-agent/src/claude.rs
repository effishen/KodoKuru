//! Claude Code as an agent engine (`backend = "claude_code"`).
//!
//! KodoKuru runs the official, unmodified `claude` program for an agent
//! whose engine is a Claude Code engine. Claude Code runs the agent loop;
//! KodoKuru keeps everything around it:
//!
//! - **Sandbox.** Claude Code runs under bubblewrap with a minimal view of
//!   the machine: system folders read-only, the workspace files at
//!   `/workspace` (read-only for read-only agents), `/inputs` read-only,
//!   `/outputs`, and its own config folder (the sign-in) from the KodoKuru
//!   home. The vault, other workspaces, VM disks and the rest of the home
//!   are not there at all. It has no shell (`--restricted`); commands go
//!   through KodoKuru's `run_command`, in the workspace's VMs.
//! - **Tools and permissions.** KodoKuru's tools reach Claude Code over MCP
//!   ([`crate::mcp`]); its permission gate decides Claude Code's own file
//!   and web tools by KodoKuru's rules (plan first, read-only, approvals).
//! - **Conversation.** Messages are recorded in KodoKuru's event log as
//!   usual and sent to the agent's Claude Code session (`--resume`). The
//!   stream is recorded as assistant and tool events, so the chat,
//!   checkpoints, rewind, the ledger and verification work unchanged.
//! - **Sign-in.** With the user's own Claude subscription (`kodokuru claude
//!   login`, Anthropic's own flow; KodoKuru never reads the credentials),
//!   or with an Anthropic API key from the vault (`api_key`).
//! - **Usage limits.** When the plan's limit is reached the run waits for
//!   the reset time and continues.

use anyhow::{anyhow, Context, Result};
use kk_core::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use crate::agent::{self, exit_paused, Abort, Checker, Gate, Gated, Mode};
use crate::context;
use crate::mcp::{self, McpSession, Registry};
use crate::prompt;
use crate::tools;
use crate::workspace::{RunCtl, Workspace};
use crate::Live;

/// Claude Code's built-in tools KodoKuru enables. No shell: commands go
/// through KodoKuru's `run_command`. No Claude task list or questions:
/// KodoKuru's checklist and chat do that.
pub const TOOLS: &str =
    "Read,Edit,Write,Glob,Grep,NotebookEdit,Task,Skill,ToolSearch,WebSearch,WebFetch";
const READ_ONLY_TOOLS: &str = "Read,Glob,Grep,Task,Skill,ToolSearch,WebSearch,WebFetch";
const MCP_PREFIX: &str = "mcp__kodokuru__";

/// The `claude` program and what the sandbox needs to run it.
#[derive(Debug, Clone)]
pub struct Program {
    /// Resolved path (the same inside the sandbox).
    pub path: PathBuf,
    /// Folders outside the system folders it needs, mounted read-only.
    pub extra_ro: Vec<PathBuf>,
    /// PATH inside the sandbox.
    pub path_env: String,
}

const SYSTEM: &[&str] = &["/usr", "/etc", "/opt", "/nix"];

fn under_system(p: &Path) -> bool {
    SYSTEM.iter().any(|s| p.starts_with(s))
}

pub(crate) fn which(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join(name))
            .find(|p| p.is_file())
    })
}

/// Find `claude`: the engine's `command` if set, else the copy KodoKuru
/// installed in the home (Settings → Engines → Claude Code), else `claude`
/// on PATH. Also the folders it needs (an npm install also needs `node`).
pub fn program(engine: &EngineConfig, home_root: &Path) -> Result<Program> {
    let given = if !engine.command.trim().is_empty() {
        PathBuf::from(engine.command.trim())
    } else if let Some(p) = crate::claude_setup::managed_program(home_root) {
        p
    } else {
        which("claude").context(
            "Claude Code is not installed: install it in Settings → Engines → Claude Code",
        )?
    };
    let path = given
        .canonicalize()
        .with_context(|| format!("Claude Code program {}", given.display()))?;
    let mut extra_ro = Vec::new();
    let mut bin_dirs: Vec<PathBuf> = Vec::new();
    // An npm install is a script inside its package; mount the package.
    let s = path.to_string_lossy();
    let pkg = s
        .find("/node_modules/@anthropic-ai/claude-code/")
        .map(|i| PathBuf::from(&s[..i + "/node_modules/@anthropic-ai/claude-code".len()]));
    let own_dir = pkg
        .clone()
        .unwrap_or_else(|| path.parent().map(Path::to_path_buf).unwrap_or_default());
    if !under_system(&own_dir) {
        extra_ro.push(own_dir);
    }
    let mut head = [0u8; 128];
    let n = std::fs::File::open(&path)
        .and_then(|mut f| std::io::Read::read(&mut f, &mut head))
        .unwrap_or(0);
    if head[..n].starts_with(b"#!")
        && String::from_utf8_lossy(&head[..n])
            .lines()
            .next()
            .unwrap_or("")
            .contains("node")
    {
        let node = which("node")
            .context("Claude Code is a Node.js install but `node` is not on PATH")?
            .canonicalize()?;
        let dir = node.parent().map(Path::to_path_buf).unwrap_or_default();
        if !under_system(&dir) {
            // node's whole prefix (bin/, lib/).
            extra_ro.push(dir.parent().map(Path::to_path_buf).unwrap_or(dir.clone()));
        }
        bin_dirs.push(dir);
    }
    bin_dirs.extend(["/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    let path_env = std::env::join_paths(bin_dirs)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(Program {
        path,
        extra_ro,
        path_env,
    })
}

/// What one Claude Code run can see.
#[derive(Debug, Clone)]
pub struct Sandbox {
    pub files: PathBuf,
    pub inputs: PathBuf,
    pub outputs: PathBuf,
    /// Claude Code's config folder (sign-in, settings), shared by workspaces.
    pub config: PathBuf,
    /// This workspace's Claude Code transcripts (over `<config>/projects`).
    pub projects: PathBuf,
    /// Plugin folder carrying the workspace's skills.
    pub plugin: PathBuf,
    pub skills: PathBuf,
    /// `kodokuru` itself (the MCP bridge) and the socket it relays to.
    pub bridge: PathBuf,
    pub socket: PathBuf,
    pub program: Program,
    pub read_only: bool,
    /// Folders of referenced workspaces, read-only: (folder, path inside).
    pub refs: Vec<(PathBuf, String)>,
}

impl Sandbox {
    /// bubblewrap arguments: an empty root with only what is listed here.
    pub fn bwrap_args(&self) -> Vec<OsString> {
        self.plugin_args(true)
    }

    fn plugin_args(&self, native_skills: bool) -> Vec<OsString> {
        let mut a = sandbox_head(
            &self.program,
            &self.files,
            &self.inputs,
            &self.outputs,
            self.read_only,
            &self.bridge,
            &self.socket,
        );
        let mut push = |xs: &[&dyn AsRef<std::ffi::OsStr>]| {
            a.extend(xs.iter().map(|x| x.as_ref().to_os_string()))
        };
        push(&[&"--bind", &self.config, &"/kk/claude"]);
        push(&[&"--bind", &self.projects, &"/kk/claude/projects"]);
        push(&[&"--ro-bind", &self.plugin, &"/kk/plugin"]);
        if native_skills {
            push(&[&"--ro-bind", &self.skills, &"/kk/plugin/skills"]);
        } else {
            // Do not let native discovery bypass global activation rules.
            push(&[&"--tmpfs", &"/kk/plugin/skills"]);
        }
        for (dir, at) in &self.refs {
            push(&[&"--ro-bind-try", dir, at]);
        }
        a.extend(sandbox_tail());
        a
    }
}

/// The part of an agent program's sandbox every program shares: an empty
/// root, system folders read-only, the program, the workspace's files,
/// inputs and outputs, and KodoKuru's MCP bridge with its socket.
pub(crate) fn sandbox_head(
    program: &Program,
    files: &Path,
    inputs: &Path,
    outputs: &Path,
    read_only: bool,
    bridge: &Path,
    socket: &Path,
) -> Vec<OsString> {
    let mut a = program_sandbox(program);
    let mut push =
        |xs: &[&dyn AsRef<std::ffi::OsStr>]| a.extend(xs.iter().map(|x| x.as_ref().to_os_string()));
    let rw = if read_only { "--ro-bind" } else { "--bind" };
    push(&[&rw, &files, &"/workspace"]);
    push(&[&"--ro-bind", &inputs, &"/inputs"]);
    push(&[&rw, &outputs, &"/outputs"]);
    push(&[&"--ro-bind", &bridge, &"/kk/bin/kodokuru"]);
    push(&[&"--bind", &socket, &"/kk/mcp.sock"]);
    a
}

/// System and program mounts only. No project data or MCP bridge.
pub(crate) fn program_sandbox(program: &Program) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::new();
    let mut push =
        |xs: &[&dyn AsRef<std::ffi::OsStr>]| a.extend(xs.iter().map(|x| x.as_ref().to_os_string()));
    push(&[&"--tmpfs", &"/"]);
    for d in [
        "/usr", "/etc", "/opt", "/nix", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32",
    ] {
        let p = Path::new(d);
        match std::fs::symlink_metadata(p) {
            Ok(m) if m.file_type().is_symlink() => {
                if let Ok(t) = std::fs::read_link(p) {
                    push(&[&"--symlink", &t, &d]);
                }
            }
            Ok(m) if m.is_dir() => push(&[&"--ro-bind", &d, &d]),
            _ => {}
        }
    }
    // DNS on systemd-resolved systems (/etc/resolv.conf points here).
    push(&[
        &"--ro-bind-try",
        &"/run/systemd/resolve",
        &"/run/systemd/resolve",
    ]);
    push(&[
        &"--proc",
        &"/proc",
        &"--dev",
        &"/dev",
        &"--tmpfs",
        &"/tmp",
        &"--dir",
        &"/kk/home",
    ]);
    for d in &program.extra_ro {
        push(&[&"--ro-bind", d, d]);
    }
    a
}

/// Namespaces, no capabilities, and the working folder.
pub(crate) fn sandbox_tail() -> Vec<OsString> {
    [
        "--unshare-pid",
        "--unshare-ipc",
        "--unshare-uts",
        "--unshare-cgroup-try",
        "--cap-drop",
        "ALL",
        "--die-with-parent",
        "--new-session",
        "--chdir",
        "/workspace",
    ]
    .iter()
    .map(OsString::from)
    .collect()
}

/// Environment for Claude Code inside the sandbox: nothing inherited from
/// KodoKuru except proxy settings.
pub fn child_env(
    engine: &EngineConfig,
    program: &Program,
    key: Option<&str>,
) -> Vec<(String, String)> {
    let mut env = vec![
        ("PATH".to_string(), program.path_env.clone()),
        ("HOME".into(), "/kk/home".into()),
        ("LANG".into(), "C.UTF-8".into()),
        ("TERM".into(), "dumb".into()),
        ("CLAUDE_CONFIG_DIR".into(), "/kk/claude".into()),
        // The install folder is read-only in the sandbox; update outside.
        ("DISABLE_AUTOUPDATER".into(), "1".into()),
        // No telemetry or other non-essential traffic.
        (
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(),
            "1".into(),
        ),
        // KodoKuru tools can wait for approvals or long VM commands.
        ("MCP_TOOL_TIMEOUT".into(), "86400000".into()),
        ("MCP_TIMEOUT".into(), "60000".into()),
    ];
    if let Some(k) = key {
        env.push(("ANTHROPIC_API_KEY".into(), k.to_string()));
    }
    if !engine.base_url.trim().is_empty() {
        env.push((
            "ANTHROPIC_BASE_URL".into(),
            engine.base_url.trim().to_string(),
        ));
    }
    for k in [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "NO_PROXY",
        "no_proxy",
        "SSL_CERT_FILE",
        "NODE_EXTRA_CA_CERTS",
    ] {
        if let Ok(v) = std::env::var(k) {
            env.push((k.to_string(), v));
        }
    }
    env
}

/// Claude Code's own command line.
pub fn claude_args(
    engine: &EngineConfig,
    read_only: bool,
    session: &SessionArg,
    system_append: &str,
    token: &str,
) -> Vec<String> {
    let mcp_config = json!({"mcpServers": {mcp::SERVER: {
        "type": "stdio",
        "command": "/kk/bin/kodokuru",
        "args": ["mcp-bridge", "/kk/mcp.sock"],
        "env": {"KODOKURU_MCP_TOKEN": token},
    }}});
    // Commits and PRs are the user's: no AI attribution lines.
    let settings = json!({"attribution": {"commit": "", "pr": ""}, "includeCoAuthoredBy": false});
    let mut a: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--restricted",
        "--strict-mcp-config",
    ]
    .map(String::from)
    .to_vec();
    a.extend(["--mcp-config".into(), mcp_config.to_string()]);
    a.extend([
        "--permission-prompt-tool".into(),
        format!("{MCP_PREFIX}{}", mcp::PERMISSION_TOOL),
    ]);
    a.extend([
        "--tools".into(),
        if read_only { READ_ONLY_TOOLS } else { TOOLS }.into(),
    ]);
    a.extend(["--allowedTools".into(), format!("mcp__{}", mcp::SERVER)]);
    if read_only {
        a.extend(["--disallowedTools".into(), "Edit,Write,NotebookEdit".into()]);
    }
    a.extend([
        "--add-dir".into(),
        "/inputs".into(),
        "--add-dir".into(),
        "/outputs".into(),
    ]);
    a.extend(["--plugin-dir".into(), "/kk/plugin".into()]);
    a.extend(["--settings".into(), settings.to_string()]);
    a.extend(["--append-system-prompt".into(), system_append.to_string()]);
    if !engine.model.trim().is_empty() {
        a.extend(["--model".into(), engine.model.trim().to_string()]);
    }
    if let Some(e) = &engine.reasoning_effort {
        a.extend(["--effort".into(), e.clone()]);
    }
    match session {
        SessionArg::Resume(id) => a.extend(["--resume".into(), id.clone()]),
        SessionArg::New(id) => a.extend(["--session-id".into(), id.clone()]),
    }
    a
}

pub enum SessionArg {
    Resume(String),
    New(String),
}

// ------------------------------------------------------------ stream parsing

/// What the Claude Code stream means for KodoKuru.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    Assistant {
        content: String,
        reasoning: Option<String>,
        calls: Vec<ToolCall>,
        usage: Option<Usage>,
    },
    ToolResult {
        call_id: String,
        name: String,
        output: String,
        is_error: bool,
    },
    Delta {
        text: Option<String>,
        reasoning: Option<String>,
    },
    Generating,
    Notice {
        level: &'static str,
        text: String,
    },
    Waiting(String),
    Running,
}

// Anthropic reports fresh input, cache reads and cache writes separately.
// The message and the final run summary use the same convention. Only the
// latter goes into the call ledger, once per invocation.
pub(crate) fn claude_usage(u: &Value, scope: UsageScope) -> Usage {
    let count = |field: &str| u[field].as_u64().and_then(|n| u32::try_from(n).ok());
    let cache = |field: &str| {
        if u[field].is_null() { Some(0) } else { count(field) }
    };
    let input = count("input_tokens")
        .and_then(|n| n.checked_add(cache("cache_read_input_tokens")?))
        .and_then(|n| n.checked_add(cache("cache_creation_input_tokens")?));
    Usage {
        scope: Some(scope),
        prompt_tokens: input.unwrap_or_default(),
        completion_tokens: count("output_tokens").unwrap_or_default(),
        cached_input_tokens: input.and(count("cache_read_input_tokens")),
        cache_creation_input_tokens: input.and(count("cache_creation_input_tokens")),
        ..Default::default()
    }
}

#[derive(Default)]
struct Pending {
    id: String,
    content: Vec<String>,
    reasoning: Vec<String>,
    calls: Vec<ToolCall>,
    usage: Option<Usage>,
}

/// Parses `--output-format stream-json` lines.
#[derive(Default)]
pub struct Stream {
    pub session_id: Option<String>,
    pub model: Option<String>,
    pub mcp_connected: Option<bool>,
    pub tools: usize,
    pub result: Option<Value>,
    /// A rate limit rejected the request: the reset time if known.
    pub limit_rejected: Option<Option<i64>>,
    pub errors: Vec<String>,
    pub used_tools: bool,
    pending: Option<Pending>,
    names: HashMap<String, String>,
    warned: bool,
    retrying: bool,
}

pub fn display_name(name: &str) -> String {
    name.strip_prefix(MCP_PREFIX).unwrap_or(name).to_string()
}

fn result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|b| match b["type"].as_str() {
                Some("text") => b["text"].as_str().unwrap_or("").to_string(),
                Some("image") => "[image]".to_string(),
                _ => b.to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

impl Stream {
    fn flush(&mut self, out: &mut Vec<Out>) {
        if let Some(p) = self.pending.take() {
            let reasoning = p.reasoning.join("\n\n");
            out.push(Out::Assistant {
                content: p.content.join("\n\n"),
                reasoning: (!reasoning.trim().is_empty()).then_some(reasoning),
                calls: p.calls,
                usage: p.usage,
            });
        }
    }

    pub fn feed(&mut self, line: &str) -> Vec<Out> {
        let mut out = Vec::new();
        let Ok(m) = serde_json::from_str::<Value>(line) else {
            return out;
        };
        // Messages of Claude Code's own subagents are reported through the
        // Task tool's result; only the main conversation is recorded.
        let top = m["parent_tool_use_id"].is_null();
        if self.retrying && matches!(m["type"].as_str(), Some("stream_event") | Some("assistant")) {
            self.retrying = false;
            out.push(Out::Running);
        }
        match (m["type"].as_str().unwrap_or(""), m["subtype"].as_str().unwrap_or("")) {
            ("system", "init") => {
                self.session_id = m["session_id"].as_str().map(str::to_string);
                self.model = m["model"].as_str().map(str::to_string);
                self.tools = m["tools"].as_array().map(|t| t.len()).unwrap_or(0);
                self.mcp_connected = Some(
                    m["mcp_servers"]
                        .as_array()
                        .map(|s| s.iter().any(|x| x["name"] == mcp::SERVER && x["status"] == "connected"))
                        .unwrap_or(false),
                );
            }
            ("system", "api_retry") => {
                self.retrying = true;
                out.push(Out::Waiting(format!(
                    "Claude API: {} (retry {} of {})",
                    m["error"].as_str().unwrap_or("error"),
                    m["attempt"].as_u64().unwrap_or(0),
                    m["max_retries"].as_u64().unwrap_or(0)
                )));
            }
            ("system", "compact_boundary") => out.push(Out::Notice {
                level: "info",
                text: "Claude Code compacted its conversation to fit its context (its own context management).".into(),
            }),
            ("rate_limit_event", _) => {
                let info = &m["rate_limit_info"];
                let resets = info["resetsAt"].as_i64();
                let kind = info["rateLimitType"].as_str().unwrap_or("usage").replace('_', "-");
                match info["status"].as_str() {
                    Some("rejected") => self.limit_rejected = Some(resets),
                    Some("allowed_warning") if !self.warned => {
                        self.warned = true;
                        let used = info["utilization"].as_f64().map(|u| format!("{:.0}% of ", if u <= 1.0 { u * 100.0 } else { u })).unwrap_or_default();
                        let when = resets.and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|t| format!(" (resets {} UTC)", t.format("%a %H:%M"))).unwrap_or_default();
                        out.push(Out::Notice { level: "warn", text: format!("Claude usage: {used}the {kind} limit used{when}.") });
                    }
                    _ => {}
                }
            }
            ("stream_event", _) if top => {
                let ev = &m["event"];
                match ev["type"].as_str() {
                    Some("message_start") => out.push(Out::Generating),
                    Some("message_delta") => {
                        // The final count includes all previous output for
                        // this message. The assistant block may have arrived
                        // with only the provisional count from message_start.
                        let n = ev["usage"]["output_tokens"].as_u64()
                            .and_then(|n| u32::try_from(n).ok());
                        if let (Some(p), Some(n)) = (self.pending.as_mut(), n) {
                            let usage = p.usage.get_or_insert_with(|| {
                                claude_usage(&ev["usage"], UsageScope::Request)
                            });
                            usage.completion_tokens = n;
                        }
                    }
                    Some("message_stop") => self.flush(&mut out),
                    Some("content_block_delta") => match ev["delta"]["type"].as_str() {
                        Some("text_delta") => out.push(Out::Delta { text: ev["delta"]["text"].as_str().map(str::to_string), reasoning: None }),
                        Some("thinking_delta") => out.push(Out::Delta { text: None, reasoning: ev["delta"]["thinking"].as_str().map(str::to_string) }),
                        _ => {}
                    },
                    _ => {}
                }
            }
            ("assistant", _) if top => {
                if let Some(e) = m["error"].as_str() {
                    self.errors.push(e.to_string());
                }
                let msg = &m["message"];
                let id = msg["id"].as_str().unwrap_or("").to_string();
                if self.pending.as_ref().is_some_and(|p| p.id != id) {
                    self.flush(&mut out);
                }
                let p = self.pending.get_or_insert_with(|| Pending { id: id.clone(), ..Default::default() });
                for b in msg["content"].as_array().into_iter().flatten() {
                    match b["type"].as_str() {
                        Some("text") => p.content.push(b["text"].as_str().unwrap_or("").to_string()),
                        Some("thinking") => p.reasoning.push(b["thinking"].as_str().unwrap_or("").to_string()),
                        Some("tool_use") => {
                            let tid = b["id"].as_str().unwrap_or("").to_string();
                            let name = display_name(b["name"].as_str().unwrap_or(""));
                            self.names.insert(tid.clone(), name.clone());
                            self.used_tools = true;
                            p.calls.push(ToolCall { id: tid, name, arguments: b["input"].to_string() });
                        }
                        _ => {}
                    }
                }
                let u = &msg["usage"];
                if u.is_object() {
                    p.usage = Some(claude_usage(u, UsageScope::Request));
                }
                // A tool call can start running before the message ends:
                // record it (with the text before it) right away, so the
                // log shows the call before anything it causes.
                if !p.calls.is_empty() {
                    // Tool blocks are published before the message finishes.
                    // Their provisional output is not a final token count.
                    if let Some(usage) = &mut p.usage {
                        usage.completion_tokens = 0;
                    }
                    self.flush(&mut out);
                }
            }
            ("user", _) if top => {
                let content = &m["message"]["content"];
                let results: Vec<&Value> = content.as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result").collect();
                if !results.is_empty() {
                    self.flush(&mut out);
                }
                for b in results {
                    let call_id = b["tool_use_id"].as_str().unwrap_or("").to_string();
                    out.push(Out::ToolResult {
                        name: self.names.get(&call_id).cloned().unwrap_or_default(),
                        call_id,
                        output: result_text(&b["content"]),
                        is_error: b["is_error"].as_bool().unwrap_or(false),
                    });
                }
            }
            ("result", _) => {
                self.flush(&mut out);
                if self.session_id.is_none() {
                    self.session_id = m["session_id"].as_str().map(str::to_string);
                }
                for e in m["errors"].as_array().into_iter().flatten() {
                    if let Some(e) = e.as_str() {
                        self.errors.push(e.to_string());
                    }
                }
                self.result = Some(m);
            }
            _ => {}
        }
        out
    }

    pub fn finish(&mut self) -> Vec<Out> {
        let mut out = Vec::new();
        self.flush(&mut out);
        out
    }

    /// How the invocation ended.
    pub fn end(&self, exit_ok: bool, stderr: &str) -> End {
        let text = self
            .result
            .as_ref()
            .and_then(|r| r["result"].as_str())
            .unwrap_or("")
            .to_string();
        let is_error = self
            .result
            .as_ref()
            .map(|r| r["is_error"].as_bool().unwrap_or(false) || r["subtype"] != "success")
            .unwrap_or(true);
        let all = format!("{} {} {}", text, self.errors.join(" "), stderr).to_lowercase();
        // A usage limit: from the rate-limit event, or the classic message
        // "Claude AI usage limit reached|<epoch>".
        if let Some(resets) = self.limit_rejected {
            if is_error || self.errors.iter().any(|e| e == "rate_limit") {
                return End::UsageLimit(resets);
            }
        }
        if is_error {
            if let Some(i) = text.find("usage limit reached|") {
                return End::UsageLimit(
                    text[i + "usage limit reached|".len()..].trim().parse().ok(),
                );
            }
            if all.contains("usage limit")
                || all.contains("hit your limit")
                || self.errors.iter().any(|e| e == "rate_limit")
            {
                return End::UsageLimit(None);
            }
            if self
                .errors
                .iter()
                .any(|e| e == "authentication_failed" || e == "oauth_org_not_allowed")
                || all.contains("not logged in")
                || all.contains("/login")
                || all.contains("invalid api key")
            {
                return End::Auth(if text.is_empty() {
                    kk_llm::truncate(stderr.trim(), 300)
                } else {
                    text
                });
            }
            let why = if !text.trim().is_empty() {
                text
            } else if !self.errors.is_empty() {
                self.errors.join("; ")
            } else if !stderr.trim().is_empty() {
                kk_llm::truncate(stderr.trim(), 600)
            } else if exit_ok {
                "Claude Code ended without a result".into()
            } else {
                "Claude Code exited with an error and no output".into()
            };
            return End::Failed(why);
        }
        End::Done(text)
    }
}

#[derive(Debug, PartialEq)]
pub enum End {
    Done(String),
    /// Usage limit reached; reset time (unix seconds) if known.
    UsageLimit(Option<i64>),
    Auth(String),
    Failed(String),
}

// ------------------------------------------------------------------ running

/// The system prompt KodoKuru appends to Claude Code's own.
fn system_append(
    ws: &Workspace,
    agent: &AgentInfo,
    helper_engine: Option<&EngineConfig>,
    read_only: bool,
    only: Option<&[&str]>,
) -> String {
    let settings = ws.settings();
    let commands = crate::prompt::program_eval_context(ws, agent).unwrap_or_else(|| "You have no local shell. Run commands with KodoKuru's `run_command` tool: they run inside this workspace's VMs. If the work needs a VM that doesn't exist yet, propose one with `propose_environments`. Some actions require user approval.".into());
    let mut s = format!(
        "## KodoKuru\n\
         You are {} in KodoKuru, a self-hosted system of isolated project workspaces; this is workspace \"{}\".\n\
         - Files: the workspace files are at /workspace (the same path inside the workspace's VMs). /inputs holds read-only material from the user. /outputs holds saved long outputs.\n\
         - {commands}\n\
         - Keep a step-by-step checklist with KodoKuru's `update_checklist` (the user sees it, and KodoKuru reminds you of open items). Record lasting requirements, constraints, decisions, known failures and regression tests with `ledger_record`; search them with `ledger_search`.\n\
         - Messages starting with [KodoKuru] come from the harness (completion checks, independent reviews, reminders), not from the user.\n\
         - Git: commit as the user. Never add AI attribution (no Co-Authored-By or \"Generated with\" lines) to commits, PRs or files.\n",
        if agent.is_main() { "the workspace's agent" } else { "a helper" },
        ws.name()
    );
    if agent.is_main() {
        match helper_engine {
            Some(h) if h.backend != EngineBackend::ClaudeCode => s.push_str(&format!(
                "- Orchestrate: hand self-contained subtasks to helpers with `delegate` (they start with a fresh context, run on the engine `{}`{}, can use KodoKuru's tools and report back). Use them for parallel, repetitive or context-heavy work, give each a complete brief, and check what they report before relying on it. Set read_only for investigation-only helpers; they run in parallel. Your own Task subagents also work, but they use the user's Claude quota.\n",
                h.id,
                if h.notes.trim().is_empty() { String::new() } else { format!(": {}", h.notes.trim()) }
            )),
            _ => s.push_str("- `delegate` starts a fresh-context helper for a self-contained subtask; check what it reports.\n"),
        }
    }
    if read_only {
        s.push_str("- You are read-only here: KodoKuru does not let you change files, and your commands run read-only.\n");
    }
    if ws.eval_mode.is_none() {
        let catalog = ws.skills().unwrap_or_default();
        // With no activation rules, Claude uses its native plugin for this catalog.
        if !ws.rt.rules().modes.is_empty() && only.is_none_or(|tools| tools.contains(&"use_skill"))
        {
            for skill in &catalog {
                s.push_str(&format!(
                    "- Load with use_skill: {} — {}\n",
                    skill.name, skill.description
                ));
            }
        }
        crate::prompt::append_workspace_guidance(&mut s, ws, agent, only, &catalog, &[]);
    }
    s.push_str(&crate::prompt::setting_rules(&settings));
    if !settings.prompt_extra.trim().is_empty() {
        s.push_str(&format!(
            "\n## Workspace instructions\n{}\n",
            settings.prompt_extra.trim()
        ));
    }
    s
}

/// Current context the agent needs each turn (the system prompt is fixed
/// for a Claude Code session).
pub(crate) fn context_block(ws: &Workspace, agent: &AgentInfo) -> String {
    let mut s = String::from("[KodoKuru context — current; replaces earlier copies]\n");
    s.push_str(crate::refs::prompt_section(ws).trim_start());
    match ws.restriction(agent) {
        Ok(Some(why)) => s.push_str(&format!(
            "Permissions: you may only investigate {why}; changes are blocked until then.\n"
        )),
        Ok(None) => {}
        Err(_) => {}
    }
    let ledger = crate::prompt::ledger_summary(&ws.store().ledger().unwrap_or_default());
    if !ledger.is_empty() {
        s.push_str("Active ledger:\n");
        s.push_str(&ledger);
    }
    if let Ok(items) = ws.store().checklist(&agent.id) {
        if !items.is_empty() {
            s.push_str(&format!(
                "Checklist:\n{}\n",
                tools::render_checklist(&items)
            ));
        }
    }
    s
}

/// The latest external session of this agent on this engine, if it can
/// still be continued (a conversation rewind after it started means it
/// remembers things the agent should no longer see).
pub(crate) fn current_session(
    ws: &Workspace,
    agent_id: &str,
    engine_id: &str,
) -> Result<(Option<String>, i64)> {
    let (session, upto, _) = session_state(ws, agent_id, engine_id)?;
    Ok((session, upto))
}

pub(crate) fn session_state(
    ws: &Workspace,
    agent_id: &str,
    engine_id: &str,
) -> Result<(Option<String>, i64, Option<SessionTotals>)> {
    let events = ws.store().agent_events(agent_id, 0)?;
    let mut latest: Option<(String, i64)> = None;
    let mut baseline = None;
    let mut started: HashMap<String, i64> = HashMap::new();
    for e in &events {
        if let EventKind::ExternalSession {
            engine,
            session_id,
            upto,
        } = &e.kind
        {
            if engine == engine_id {
                started.entry(session_id.clone()).or_insert(e.seq);
                latest = Some((session_id.clone(), *upto));
                // An interrupted invocation must break the chain even if it
                // never emitted its own LlmCall.
                baseline = None;
            }
        } else if let EventKind::LlmCall { engine, outcome, session_totals, .. } = &e.kind {
            if engine == engine_id {
                baseline = if outcome == "complete" { *session_totals } else { None };
            }
        }
    }
    let Some((sid, upto)) = latest else {
        return Ok((None, 0, None));
    };
    let start = started[&sid];
    let rewound = ws
        .store()
        .rewound_ranges()?
        .iter()
        .any(|(_, at)| *at > start);
    Ok(if rewound {
        (None, 0, None)
    } else {
        (Some(sid), upto, baseline)
    })
}

struct Invocation {
    redirected: bool,
    seen_through: i64,
    end: End,
    used_tools: bool,
}

/// Run Claude Code once: send the agent's new messages (or `extra`), record
/// what happens, and report how it ended.
async fn invoke(
    ws: &Arc<Workspace>,
    agent: &AgentInfo,
    engine: &EngineConfig,
    ctl: &RunCtl,
    only: Option<&'static [&'static str]>,
    extra: Option<&str>,
    purpose: &str,
) -> Result<Invocation, Abort> {
    let rt = &ws.rt;
    let record = extra.is_none();
    let read_only = agent.read_only;
    let (session, upto) = current_session(ws, &agent.id, &engine.id)?;

    // What to send.
    let hist = context::load(ws.store(), &agent.id)?;
    let agents = ws.agents()?;
    let pending: Vec<&Event> = hist
        .events
        .iter()
        .filter(|e| e.seq > upto && matches!(e.kind, EventKind::Message { .. }))
        .collect();
    let mut prompt = String::new();
    if session.is_none() {
        // A new Claude Code session: bring it up to date with what came
        // before in this workspace (earlier engine, or before a rewind).
        let first = pending.first().map(|e| e.seq).unwrap_or(i64::MAX);
        let earlier: Vec<Event> = hist
            .events
            .iter()
            .filter(|e| e.seq < first)
            .cloned()
            .collect();
        if !earlier.is_empty() || hist.summary.is_some() {
            let mut h = String::new();
            if let Some(s) = &hist.summary {
                h.push_str(&format!("Summary of the earliest part:\n{s}\n\n"));
            }
            h.push_str(&context::render_plain(&earlier, &agents, 2000));
            let tail = if h.len() > 60_000 {
                let mut at = h.len() - 60_000;
                while !h.is_char_boundary(at) {
                    at += 1;
                }
                format!("…(earlier part omitted)…\n{}", &h[at..])
            } else {
                h
            };
            prompt.push_str(&format!("[KodoKuru] The conversation so far in this workspace (for context; it happened before this session):\n{tail}\n\n"));
        }
    }
    prompt.push_str(&context_block(ws, agent));
    prompt.push('\n');
    match extra {
        Some(x) => prompt.push_str(x),
        None if pending.is_empty() => prompt.push_str("[KodoKuru] Continue where you left off."),
        None => {
            for e in &pending {
                if let EventKind::Message { from, text, .. } = &e.kind {
                    match from {
                        Sender::User => prompt.push_str(text),
                        Sender::Harness => prompt.push_str(&format!("[KodoKuru] {text}")),
                        Sender::Agent { id } => {
                            let name = agents
                                .iter()
                                .find(|a| &a.id == id)
                                .map(|a| a.name.clone())
                                .unwrap_or_else(|| id.clone());
                            prompt.push_str(&format!("[Message from {name}]\n{text}"))
                        }
                        Sender::Workspace { name, answer, .. } => {
                            prompt.push_str(&crate::refs::render_message(name, *answer, text))
                        }
                    }
                    prompt.push_str("\n\n");
                }
            }
        }
    }
    // A self-check sends only the control prompt. Do not mark new user
    // messages as seen until a normal turn actually sends them.
    let new_upto = if record {
        pending.last().map(|e| e.seq).unwrap_or(upto)
    } else {
        upto
    };

    // Sandbox.
    let program = program(engine, &rt.home.root).map_err(Abort::Fail)?;
    if which("bwrap").is_none() {
        return Err(Abort::Fail(anyhow!(
            "bubblewrap (bwrap) is required to run Claude Code in a sandbox; install it (`sudo apt install bubblewrap`, or `kodokuru doctor --fix`)"
        )));
    }
    let config = config_dir(&rt.home.root);
    let projects = ws.root().join("claude").join("projects");
    let plugin = ws.root().join("claude").join("plugin");
    let skills = ws.skills_dir();
    for d in [
        &config,
        &config.join("projects"),
        &projects,
        &plugin.join(".claude-plugin"),
        &plugin.join("skills"),
        &skills,
        &ws.outputs_dir(),
        &ws.inputs_dir(),
        &ws.files_dir(),
    ] {
        std::fs::create_dir_all(d).map_err(|e| Abort::Fail(anyhow!("{}: {e}", d.display())))?;
    }
    let manifest = plugin.join(".claude-plugin").join("plugin.json");
    if !manifest.exists() {
        std::fs::write(&manifest, json!({"name": "workspace", "version": "1.0.0", "description": "This KodoKuru workspace's skills"}).to_string())
            .map_err(|e| Abort::Fail(e.into()))?;
    }
    let socket = Registry::socket(rt).await.map_err(Abort::Fail)?;
    let bridge = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|e| Abort::Fail(e.into()))?;
    let bridge = std::env::var_os("KODOKURU_BRIDGE")
        .map(PathBuf::from)
        .unwrap_or(bridge);
    let sandbox = Sandbox {
        files: ws.files_dir(),
        inputs: ws.inputs_dir(),
        outputs: ws.outputs_dir(),
        config,
        projects,
        plugin,
        skills,
        bridge,
        socket,
        program: program.clone(),
        read_only,
        refs: ws
            .linked()
            .iter()
            .flat_map(|l| l.roots().map(|(at, dir)| (dir, at)))
            .collect(),
    };
    let key = rt.resolve_key(&engine.api_key).await.map_err(Abort::Fail)?;
    let settings = ws.settings();
    let helper_engine = if agent.is_main() {
        rt_helper(ws, &settings).await
    } else {
        None
    };
    let session_arg = match &session {
        Some(s) => SessionArg::Resume(s.clone()),
        None => SessionArg::New(uuid_v4()),
    };
    let prompt_ctl = ctl.for_prompt(agent, new_upto);
    let registration = Registry::register(
        rt,
        McpSession {
            active: Default::default(),
            ws: ws.clone(),
            agent: agent.clone(),
            ctl: prompt_ctl.clone(),
            only,
            all_tools: false,
        },
    );
    let args = claude_args(
        engine,
        read_only,
        &session_arg,
        &system_append(ws, agent, helper_engine.as_ref(), read_only, only),
        &registration.token,
    );

    let mut cmd = tokio::process::Command::new("bwrap");
    if ws.eval_mode.is_some() || rt.rules().modes.is_empty() {
        cmd.args(sandbox.bwrap_args());
    } else {
        cmd.args(sandbox.plugin_args(false));
    }
    cmd.arg("--").arg(&program.path).args(&args);
    cmd.env_clear();
    for (k, v) in child_env(engine, &program, key.as_deref()) {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let started = std::time::Instant::now();
    let _activity = rt.engine_activity(&engine.id);
    let mut child = cmd
        .spawn()
        .map_err(|e| Abort::Fail(anyhow!("starting Claude Code: {e}")))?;
    {
        let mut stdin = child.stdin.take().context("stdin").map_err(Abort::Fail)?;
        stdin
            .write_all(prompt.as_bytes())
            .await
            .map_err(|e| Abort::Fail(e.into()))?;
        drop(stdin);
    }
    let stderr = child.stderr.take().context("stderr").map_err(Abort::Fail)?;
    let err_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stderr.take(256 * 1024).read_to_end(&mut buf).await;
        String::from_utf8_lossy(&buf).into_owned()
    });
    let mut lines =
        BufReader::new(child.stdout.take().context("stdout").map_err(Abort::Fail)?).lines();
    let mut stream = Stream::default();
    let wid = ws.id().to_string();
    ws.set_run_state(&agent.id, RunState::Running);
    rt.publish(
        Some(&wid),
        Live::Phase {
            agent_id: agent.id.clone(),
            phase: "waiting".into(),
        },
    );
    let mut first_token_ms = None;
    // These CLIs read stdin once. Resume with the new prompt at the next
    // safe boundary, without cancelling an operation that already started.
    let mut active_calls = std::collections::HashSet::new();
    let mut redirected = false;
    let mut session_recorded = false;
    let mut cancelled = false;
    loop {
        let line = tokio::select! {
            biased;
            _ = ctl.cancel.cancelled() => { cancelled = true; break; }
            _ = prompt_ctl.corrected(), if active_calls.is_empty() => {
                redirected = true;
                break;
            }
            l = lines.next_line() => l,
        };
        let Ok(Some(line)) = line else { break };
        for o in stream.feed(&line) {
            match &o {
                Out::Assistant { calls, .. } => {
                    active_calls.extend(calls.iter().map(|c| c.id.clone()))
                }
                Out::ToolResult { call_id, .. } => {
                    active_calls.remove(call_id);
                }
                _ => {}
            }
            match o {
                Out::Generating => {
                    rt.publish(
                        Some(&wid),
                        Live::Phase {
                            agent_id: agent.id.clone(),
                            phase: "generating".into(),
                        },
                    );
                }
                Out::Delta { text, reasoning } => {
                    if text.iter().chain(reasoning.iter()).any(|part| !part.is_empty()) {
                        first_token_ms.get_or_insert(started.elapsed().as_millis() as u64);
                    }
                    if record {
                        rt.publish(
                            Some(&wid),
                            Live::Delta {
                                agent_id: agent.id.clone(),
                                text,
                                reasoning,
                            },
                        );
                    }
                }
                Out::Assistant {
                    content,
                    reasoning,
                    calls,
                    usage,
                } => {
                    if record {
                        ws.emit(
                            Some(&agent.id),
                            EventKind::Assistant {
                                content,
                                reasoning,
                                tool_calls: calls,
                                usage,
                                engine: engine.id.clone(),
                                finish_reason: None,
                                cut_off: None,
                            },
                        )?;
                    }
                }
                Out::ToolResult {
                    call_id,
                    name,
                    output,
                    is_error,
                } => {
                    if record {
                        ws.emit(
                            Some(&agent.id),
                            EventKind::ToolResult {
                                call_id,
                                name,
                                output,
                                is_error,
                            },
                        )?;
                    }
                }
                Out::Notice { level, text } => ws.notice(Some(&agent.id), level, text),
                Out::Waiting(reason) => ws.set_run_state(
                    &agent.id,
                    RunState::WaitingEngine {
                        engine: engine.id.clone(),
                        reason,
                        queued: false,
                    },
                ),
                Out::Running => ws.set_run_state(&agent.id, RunState::Running),
            }
        }
        if !session_recorded {
            if let Some(sid) = &stream.session_id {
                if stream.mcp_connected == Some(false) {
                    ws.notice(Some(&agent.id), "warn", "Claude Code could not connect to KodoKuru's tools (MCP); it can only read and edit files this time.");
                }
                // The prompt is now part of the Claude Code session.
                ws.emit(
                    Some(&agent.id),
                    EventKind::ExternalSession {
                        engine: engine.id.clone(),
                        session_id: sid.clone(),
                        upto: new_upto,
                    },
                )?;
                session_recorded = true;
            }
        }
    }
    if cancelled || redirected {
        let _ = child.start_kill();
    }
    let status = tokio::time::timeout(Duration::from_secs(20), child.wait()).await;
    if status.is_err() {
        let _ = child.start_kill();
    }
    let exit_ok = matches!(status, Ok(Ok(s)) if s.success());
    let stderr = err_task.await.unwrap_or_default();
    for o in stream.finish().into_iter().filter(|_| !redirected) {
        if let (
            true,
            Out::Assistant {
                content,
                reasoning,
                calls,
                usage,
            },
        ) = (record, o)
        {
            ws.emit(
                Some(&agent.id),
                EventKind::Assistant {
                    content,
                    reasoning,
                    tool_calls: calls,
                    usage,
                    engine: engine.id.clone(),
                    finish_reason: None,
                    cut_off: None,
                },
            )?;
        }
    }
    if redirected {
        // The bridge can start a tool before the CLI prints its ID.
        // Wait for the result before starting the next invocation.
        drop(registration.active.write().await);
    }
    drop(registration);
    let end = if cancelled || redirected {
        End::Failed("cancelled".into())
    } else {
        stream.end(exit_ok, &stderr)
    };
    record_call(
        ws,
        &agent.id,
        engine,
        &stream,
        &end,
        purpose,
        started,
        first_token_ms,
        cancelled || redirected,
    );
    if cancelled || (redirected && !agent.is_main()) {
        return agent::exit_cancelled();
    }
    if redirected {
        return Ok(Invocation {
            seen_through: new_upto,
            end,
            used_tools: stream.used_tools,
            redirected,
        });
    }
    if !matches!(end, End::Done(_)) && !stderr.trim().is_empty() {
        tracing::warn!(
            "claude code stderr: {}",
            kk_llm::truncate(stderr.trim(), 2000)
        );
    }
    Ok(Invocation {
        redirected,
        seen_through: new_upto,
        end,
        used_tools: stream.used_tools,
    })
}

#[allow(clippy::too_many_arguments)]
fn record_call(
    ws: &Workspace,
    agent_id: &str,
    engine: &EngineConfig,
    s: &Stream,
    end: &End,
    purpose: &str,
    started: std::time::Instant,
    first_token_ms: Option<u64>,
    cancelled: bool,
) {
    let r = s.result.clone().unwrap_or(Value::Null);
    let usage = claude_usage(&r["usage"], UsageScope::Turn);
    let known = |v: u32| (v > 0).then_some(v);
    let (outcome, error) = match end {
        _ if cancelled => ("cancelled", None),
        End::Done(_) => ("complete", None),
        End::UsageLimit(_) => ("usage_limit", None),
        End::Auth(m) => (
            "error",
            Some(format!("sign-in: {}", kk_llm::truncate(m, 200))),
        ),
        End::Failed(m) => ("error", Some(kk_llm::truncate(m, 300))),
    };
    let _ = ws.emit(
        Some(agent_id),
        EventKind::LlmCall {
            purpose: purpose.into(),
            engine: engine.id.clone(),
            model: s.model.clone().unwrap_or_else(|| engine.model.clone()),
            max_tokens: None,
            temperature: None,
            reasoning_effort: engine.reasoning_effort.clone(),
            extra_fields: vec![],
            messages: r["num_turns"].as_u64().unwrap_or(0) as u32,
            tools: s.tools as u32,
            prompt_chars: 0,
            est_prompt_tokens: 0,
            context_window: 0,
            usage_scope: usage.scope,
            session_totals: None,
            cached_input_tokens: usage.cached_input_tokens,
            prompt_tokens: known(usage.prompt_tokens),
            completion_tokens: known(usage.completion_tokens),
            finish_reason: r["stop_reason"].as_str().map(str::to_string),
            outcome: outcome.into(),
            first_token_ms: r["ttft_ms"].as_u64().or(first_token_ms),
            elapsed_ms: started.elapsed().as_millis() as u64,
            error,
            request_file: None,
        },
    );
}

pub(crate) fn uuid_v4() -> String {
    use rand::Rng;
    let mut b: [u8; 16] = rand::thread_rng().gen();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// Wait for a usage limit to reset (cancellable). Err = pause instead.
async fn wait_for_reset(
    ws: &Workspace,
    agent_id: &str,
    engine: &EngineConfig,
    ctl: &RunCtl,
    resets: Option<i64>,
) -> Result<(), Abort> {
    wait_for_limit(ws, agent_id, engine, ctl, resets, "Claude").await
}

/// Wait for a plan's usage limit to reset (cancellable). Err = pause instead.
pub(crate) async fn wait_for_limit(
    ws: &Workspace,
    agent_id: &str,
    engine: &EngineConfig,
    ctl: &RunCtl,
    resets: Option<i64>,
    plan: &str,
) -> Result<(), Abort> {
    let now = chrono::Utc::now().timestamp();
    let Some(at) = resets.filter(|t| *t > now - 3600) else {
        return exit_paused(format!("the {plan} usage limit of engine `{}` was reached and no reset time was given; send a message to try again later", engine.id));
    };
    let secs = (at - now).max(0) as u64 + 60;
    let limit = ws.settings().engine_wait_minutes;
    if limit > 0 && secs > limit as u64 * 60 {
        return exit_paused(format!(
            "the {plan} usage limit was reached; it resets at {} UTC, later than this workspace waits ({limit} min)",
            chrono::DateTime::from_timestamp(at, 0).map(|t| t.format("%a %H:%M").to_string()).unwrap_or_default()
        ));
    }
    let when = chrono::DateTime::from_timestamp(at + 60, 0)
        .map(|t| t.format("%a %H:%M UTC").to_string())
        .unwrap_or_default();
    ws.notice(
        Some(agent_id),
        "warn",
        format!("{plan} usage limit reached; continuing automatically at {when}."),
    );
    ws.set_run_state(
        agent_id,
        RunState::WaitingEngine {
            engine: engine.id.clone(),
            reason: format!("{plan} usage limit reached; continuing at {when}"),
            queued: false,
        },
    );
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_secs(secs)) => Ok(()),
        _ = ctl.cancel.cancelled() => agent::exit_cancelled(),
    }
}

/// Claude Code's own completion check, as a turn in its session.
pub(crate) async fn self_check(
    ws: &Arc<Workspace>,
    agent: &AgentInfo,
    engine: &EngineConfig,
    ctl: &RunCtl,
) -> Result<String, Abort> {
    let inv = invoke(
        ws,
        agent,
        engine,
        ctl,
        None,
        Some(prompt::COMPLETION_CHECK),
        "self_check",
    )
    .await?;
    Ok(match inv.end {
        End::Done(t) => t,
        _ => String::new(),
    })
}

/// The agent loop for an agent on a Claude Code engine.
pub(crate) async fn run_turns(
    ws: &Arc<Workspace>,
    agent: &AgentInfo,
    ctl: &RunCtl,
    mode: Mode,
    engine: &EngineConfig,
) -> Result<String, Abort> {
    let only = match mode {
        Mode::Helper { only } => only,
        Mode::Main { .. } => None,
    };
    let mut gate = Gate::default();
    let mut did_work = false;
    let mut failures = 0u32;
    loop {
        if ctl.cancel.is_cancelled() {
            return agent::exit_cancelled();
        }
        let inv = invoke(ws, agent, engine, ctl, only, None, "turn").await?;
        gate.seen_through = inv.seen_through;
        did_work |= inv.used_tools;
        if inv.redirected {
            gate = Gate::default();
            failures = 0;
            continue;
        }
        let turn = ctl.for_prompt(agent, gate.seen_through);
        let ctl = &turn;
        match inv.end {
            End::Done(text) => {
                failures = 0;
                match agent::gate_final(ws, agent, ctl, mode, &mut gate, &text, did_work, Checker::Program { engine }).await? {
                    Gated::Accept => return Ok(text),
                    Gated::Again => continue,
                }
            }
            End::UsageLimit(resets) => wait_for_reset(ws, &agent.id, engine, ctl, resets).await?,
            End::Auth(msg) => {
                return exit_paused(format!(
                    "Claude Code is not signed in for engine `{}` ({}); sign in under Settings → Engines → Claude Code{}",
                    engine.id,
                    kk_llm::truncate(&msg, 200),
                    if engine.api_key.is_empty() { "" } else { ", or check the API key" }
                ))
            }
            End::Failed(msg) => {
                failures += 1;
                if failures >= 2 {
                    return exit_paused(format!("Claude Code failed twice: {}", kk_llm::truncate(&msg, 400)));
                }
                ws.notice(Some(&agent.id), "warn", format!("Claude Code failed ({}); retrying once.", kk_llm::truncate(&msg, 300)));
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                    _ = ctl.cancel.cancelled() => return agent::exit_cancelled(),
                }
            }
        }
    }
}

/// What the Inference panel shows for an agent on Claude Code.
pub async fn inspect(
    ws: &Arc<Workspace>,
    agent: &AgentInfo,
    engine: &EngineConfig,
) -> Result<Value> {
    let settings = ws.settings();
    let helper_engine = rt_helper(ws, &settings).await;
    let ctx = tools::ToolCtx {
        ws: ws.clone(),
        agent: agent.clone(),
        cancel: Default::default(),
        ctl: RunCtl::detached(),
        call_id: String::new(),
        read_only: false,
    };
    let mcp_tools = mcp::tools_for(&ctx, None).await;
    let (session, upto) = current_session(ws, &agent.id, &engine.id)?;
    let mut eng = serde_json::to_value(engine)?;
    eng["api_key"] = json!(if engine.api_key.is_empty() {
        "none (Claude subscription sign-in)"
    } else {
        "configured (Anthropic API key)"
    });
    Ok(json!({
        "backend": "claude_code",
        "agent": agent.name,
        "engine": eng,
        "program": program(engine, &ws.rt.home.root).map(|p| p.path.display().to_string()).unwrap_or_else(|e| format!("not found: {e:#}")),
        "session": session,
        "session_upto": upto,
        "helper_engine": helper_engine.map(|e| e.id),
        "restriction": ws.restriction(agent)?,
        "system_prompt": system_append(ws, agent, None, agent.read_only, None),
        "context_block": context_block(ws, agent),
        "claude_tools": TOOLS.split(',').collect::<Vec<_>>(),
        "sandbox": [
            "/ — empty; system folders (/usr, /etc, /opt, /lib…) read-only",
            "/workspace — this workspace's files (read-write)",
            "/inputs — read-only",
            "/outputs — saved long outputs",
            "/kk/claude — Claude Code's sign-in and settings (KodoKuru home: claude-code/)",
            "network — shared with the host (Claude Code must reach Anthropic); no shell, so commands run only via run_command in the workspace's VMs",
        ],
        "tools": mcp_tools.iter().map(|t| json!({"name": t.name(), "description": t.description(), "parameters": t.parameters()})).collect::<Vec<_>>(),
        "settings": settings,
    }))
}

pub(crate) async fn rt_helper(
    ws: &Workspace,
    settings: &WorkspaceSettings,
) -> Option<EngineConfig> {
    settings.helper_engine.as_ref()?;
    ws.rt
        .chat_engine(settings, settings.helper_engine.as_deref())
        .await
        .ok()
}

/// Claude Code's config folder (its sign-in and settings) in the home, so
/// it moves with the home folder.
pub fn config_dir(home_root: &Path) -> PathBuf {
    home_root.join("claude-code")
}

/// Run `claude` outside the sandbox with KodoKuru's Claude Code config
/// folder and nothing else of KodoKuru's environment (sign-in commands).
pub fn plain_command(home_root: &Path, engine: &EngineConfig) -> Result<std::process::Command> {
    let program = program(engine, home_root)?;
    let config = config_dir(home_root);
    std::fs::create_dir_all(&config)?;
    let mut c = std::process::Command::new(&program.path);
    c.env_clear()
        .env("PATH", &program.path_env)
        .env("HOME", &config)
        .env("CLAUDE_CONFIG_DIR", &config)
        .env("DISABLE_AUTOUPDATER", "1");
    for k in [
        "TERM",
        "LANG",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "NO_PROXY",
        "no_proxy",
        "SSL_CERT_FILE",
        "NODE_EXTRA_CA_CERTS",
        "DISPLAY",
        "BROWSER",
    ] {
        if let Ok(v) = std::env::var(k) {
            c.env(k, v);
        }
    }
    Ok(c)
}

/// Sign-in status of Claude Code (`claude auth status --json`), using
/// KodoKuru's Claude Code config folder. Never includes the account's
/// email or any token.
pub async fn auth_status(home_root: &Path, engine: &EngineConfig, has_key: bool) -> Result<Value> {
    let program = program(engine, home_root)?;
    let config = config_dir(home_root);
    std::fs::create_dir_all(&config)?;
    let version = tokio::process::Command::new(&program.path)
        .arg("--version")
        .env_clear()
        .env("PATH", &program.path_env)
        .env("HOME", &config)
        .env("CLAUDE_CONFIG_DIR", &config)
        .output()
        .await
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if !engine.api_key.is_empty() {
        return Ok(json!({"version": version, "signed_in": has_key, "method": "api_key"}));
    }
    let out = tokio::time::timeout(
        Duration::from_secs(20),
        tokio::process::Command::new(&program.path)
            .args(["auth", "status", "--json"])
            .env_clear()
            .env("PATH", &program.path_env)
            .env("HOME", &config)
            .env("CLAUDE_CONFIG_DIR", &config)
            .output(),
    )
    .await
    .context("claude auth status timed out")??;
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    let signed_in = v["loggedIn"].as_bool().unwrap_or(false);
    // Only what the UI needs: never the account's email or tokens.
    Ok(json!({
        "version": version,
        "signed_in": signed_in,
        "method": v["authMethod"].as_str().unwrap_or(if signed_in { "subscription" } else { "none" }),
        "plan": v["subscriptionType"].as_str(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(s: &mut Stream, lines: &[Value]) -> Vec<Out> {
        lines.iter().flat_map(|l| s.feed(&l.to_string())).collect()
    }

    #[test]
    fn stream_becomes_kodokuru_events() {
        let mut s = Stream::default();
        let out = feed(
            &mut s,
            &[
                json!({"type": "system", "subtype": "init", "session_id": "S1", "model": "m", "tools": ["Read", "Write"], "mcp_servers": [{"name": "kodokuru", "status": "connected"}]}),
                json!({"type": "stream_event", "parent_tool_use_id": null, "event": {"type": "message_start"}}),
                json!({"type": "stream_event", "parent_tool_use_id": null, "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "Work"}}}),
                // One message arrives as several assistant events (one per block).
                json!({"type": "assistant", "parent_tool_use_id": null, "message": {"id": "m1", "content": [{"type": "thinking", "thinking": "plan"}]}}),
                json!({"type": "assistant", "parent_tool_use_id": null, "message": {"id": "m1", "content": [{"type": "text", "text": "Working."}]}}),
                json!({"type": "assistant", "parent_tool_use_id": null, "message": {"id": "m1", "content": [{"type": "tool_use", "id": "t1", "name": "mcp__kodokuru__run_command", "input": {"command": "ls"}}], "usage": {"input_tokens": 10, "cache_read_input_tokens": 90, "output_tokens": 5}}}),
                json!({"type": "assistant", "parent_tool_use_id": null, "message": {"id": "m1", "content": [{"type": "tool_use", "id": "t2", "name": "Write", "input": {"file_path": "/workspace/a"}}]}}),
                // A subagent's message is not part of the main conversation.
                json!({"type": "assistant", "parent_tool_use_id": "t9", "message": {"id": "sub", "content": [{"type": "text", "text": "subagent"}]}}),
                json!({"type": "user", "parent_tool_use_id": null, "message": {"content": [
                    {"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": "a b"}]},
                    {"type": "tool_result", "tool_use_id": "t2", "content": "denied", "is_error": true}]}}),
                json!({"type": "assistant", "parent_tool_use_id": null, "message": {"id": "m2", "content": [{"type": "text", "text": "Done."}]}}),
                json!({"type": "result", "subtype": "success", "is_error": false, "result": "Done.", "session_id": "S1", "usage": {"input_tokens": 1, "output_tokens": 2}}),
            ],
        );
        assert_eq!(s.session_id.as_deref(), Some("S1"));
        assert_eq!(s.mcp_connected, Some(true));
        assert!(out.contains(&Out::Generating));
        // Each tool call is recorded as soon as it arrives (with the text
        // before it); the final text is its own event.
        let asst: Vec<&Out> = out
            .iter()
            .filter(|o| matches!(o, Out::Assistant { .. }))
            .collect();
        assert_eq!(asst.len(), 3, "{out:?}");
        let Out::Assistant {
            content,
            reasoning,
            calls,
            usage,
        } = asst[0]
        else {
            unreachable!()
        };
        assert_eq!(content, "Working.");
        assert_eq!(reasoning.as_deref(), Some("plan"));
        assert_eq!(
            calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["run_command"]
        );
        assert_eq!(usage.as_ref().unwrap().prompt_tokens, 100);
        assert!(
            matches!(asst[1], Out::Assistant { calls, content, .. } if calls[0].name == "Write" && content.is_empty())
        );
        assert!(
            matches!(asst[2], Out::Assistant { calls, content, .. } if calls.is_empty() && content == "Done.")
        );
        assert!(out.contains(&Out::ToolResult {
            call_id: "t1".into(),
            name: "run_command".into(),
            output: "a b".into(),
            is_error: false
        }));
        assert!(out.contains(&Out::ToolResult {
            call_id: "t2".into(),
            name: "Write".into(),
            output: "denied".into(),
            is_error: true
        }));
        assert!(!format!("{out:?}").contains("subagent"));
        // The assistant event comes before its tool results.
        let pos = |f: &dyn Fn(&Out) -> bool| out.iter().position(f).unwrap();
        assert!(
            pos(&|o| matches!(o, Out::Assistant { .. }))
                < pos(&|o| matches!(o, Out::ToolResult { .. }))
        );
        assert_eq!(s.end(true, ""), End::Done("Done.".into()));
        assert!(s.used_tools);
    }

    #[test]
    fn usage_limits_auth_and_failures_are_told_apart() {
        let mut s = Stream::default();
        feed(
            &mut s,
            &[
                json!({"type": "rate_limit_event", "rate_limit_info": {"status": "rejected", "resetsAt": 1900000000, "rateLimitType": "five_hour"}}),
                json!({"type": "assistant", "parent_tool_use_id": null, "error": "rate_limit", "message": {"id": "x", "content": [{"type": "text", "text": "limit"}]}}),
                json!({"type": "result", "subtype": "success", "is_error": true, "result": "You've hit your limit"}),
            ],
        );
        assert_eq!(s.end(false, ""), End::UsageLimit(Some(1900000000)));

        let mut s = Stream::default();
        feed(
            &mut s,
            &[
                json!({"type": "result", "subtype": "success", "is_error": true, "result": "Claude AI usage limit reached|1900000123"}),
            ],
        );
        assert_eq!(s.end(false, ""), End::UsageLimit(Some(1900000123)));

        let mut s = Stream::default();
        feed(
            &mut s,
            &[
                json!({"type": "result", "subtype": "success", "is_error": true, "result": "Not logged in · Please run /login"}),
            ],
        );
        assert!(matches!(s.end(false, ""), End::Auth(_)));

        let mut s = Stream::default();
        assert_eq!(s.end(false, "boom"), End::Failed("boom".into()));
        feed(
            &mut s,
            &[
                json!({"type": "result", "subtype": "error_during_execution", "is_error": true, "errors": ["tool crashed"]}),
            ],
        );
        assert_eq!(s.end(false, ""), End::Failed("tool crashed".into()));

        // A warning is a notice, once.
        let mut s = Stream::default();
        let w = json!({"type": "rate_limit_event", "rate_limit_info": {"status": "allowed_warning", "utilization": 0.82, "rateLimitType": "five_hour", "resetsAt": 1900000000}});
        let out = feed(&mut s, &[w.clone(), w]);
        assert_eq!(out.len(), 1);
        assert!(
            matches!(&out[0], Out::Notice { text, .. } if text.contains("82%") && text.contains("five-hour"))
        );
        assert_eq!(
            s.end(true, ""),
            End::Failed("Claude Code ended without a result".into())
        );
    }

    #[test]
    fn api_retries_show_as_waiting() {
        let mut s = Stream::default();
        let out = feed(
            &mut s,
            &[
                json!({"type": "system", "subtype": "api_retry", "attempt": 1, "max_retries": 10, "error": "overloaded"}),
                json!({"type": "stream_event", "parent_tool_use_id": null, "event": {"type": "message_start"}}),
            ],
        );
        assert!(matches!(&out[0], Out::Waiting(r) if r.contains("overloaded")));
        assert_eq!(out[1], Out::Running);
    }

    #[test]
    fn command_line_is_locked_down() {
        let e: EngineConfig = toml::from_str("id = \"claude\"\nbackend = \"claude_code\"\nmodel = \"opus\"\nreasoning_effort = \"high\"").unwrap();
        let a = claude_args(&e, false, &SessionArg::Resume("S".into()), "x", "T");
        let has = |k: &str, v: &str| a.windows(2).any(|w| w[0] == k && w[1] == v);
        assert!(
            a.contains(&"--restricted".to_string())
                && a.contains(&"--strict-mcp-config".to_string())
        );
        assert!(has("--tools", TOOLS) && !TOOLS.contains("Bash"));
        assert!(has("--permission-prompt-tool", "mcp__kodokuru__permission"));
        assert!(has("--resume", "S") && has("--model", "opus") && has("--effort", "high"));
        let s = a.iter().position(|x| x == "--settings").unwrap();
        assert!(
            a[s + 1].contains("\"commit\":\"\""),
            "no AI attribution in commits"
        );
        let ro = claude_args(&e, true, &SessionArg::New("N".into()), "x", "T");
        assert!(ro
            .windows(2)
            .any(|w| w[0] == "--tools" && w[1] == READ_ONLY_TOOLS));
        assert!(ro
            .windows(2)
            .any(|w| w[0] == "--disallowedTools" && w[1].contains("Write")));
        assert!(ro.windows(2).any(|w| w[0] == "--session-id" && w[1] == "N"));
    }

    #[test]
    fn engine_validation() {
        let ok: EngineConfig = toml::from_str("id = \"c\"\nbackend = \"claude_code\"").unwrap();
        ok.validate().unwrap();
        let t: EngineConfig =
            toml::from_str("id = \"c\"\nbackend = \"claude_code\"\ntemperature = 0.5").unwrap();
        assert!(
            t.validate().is_err(),
            "sampling settings are refused, not ignored"
        );
        let e: EngineConfig =
            toml::from_str("id = \"c\"\nbackend = \"claude_code\"\nreasoning_effort = \"huge\"")
                .unwrap();
        assert!(e.validate().is_err());
        let u: EngineConfig = toml::from_str(
            "id = \"c\"\nbackend = \"claude_code\"\nbase_url = \"http://10.0.0.5:8080\"",
        )
        .unwrap();
        assert!(u.validate().is_err(), "plain http only to a local gateway");
    }

    #[test]
    fn sandbox_shows_only_the_workspace() {
        let p = Program {
            path: "/opt/x/claude".into(),
            extra_ro: vec!["/home/u/.local/share/claude".into()],
            path_env: "/usr/bin".into(),
        };
        let s = Sandbox {
            files: "/h/ws/files".into(),
            inputs: "/h/ws/inputs".into(),
            outputs: "/h/ws/outputs".into(),
            config: "/h/claude-code".into(),
            projects: "/h/ws/claude/projects".into(),
            plugin: "/h/ws/claude/plugin".into(),
            skills: "/h/ws/skills".into(),
            bridge: "/usr/bin/kodokuru".into(),
            socket: "/h/run/mcp.sock".into(),
            program: p,
            read_only: true,
            refs: vec![("/h/re/files".into(), "/refs/re/files".into())],
        };
        let a: Vec<String> = s
            .bwrap_args()
            .iter()
            .map(|x| x.to_string_lossy().into_owned())
            .collect();
        let has3 = |k: &str, from: &str, to: &str| {
            a.windows(3)
                .any(|w| w[0] == k && w[1] == from && w[2] == to)
        };
        assert_eq!(&a[..2], ["--tmpfs", "/"], "empty root");
        assert!(
            has3("--ro-bind", "/h/ws/files", "/workspace"),
            "read-only agent: read-only workspace"
        );
        assert!(has3("--ro-bind", "/h/ws/inputs", "/inputs"));
        assert!(has3(
            "--ro-bind",
            "/home/u/.local/share/claude",
            "/home/u/.local/share/claude"
        ));
        assert!(has3("--bind", "/h/claude-code", "/kk/claude"));
        assert!(
            !a.iter()
                .any(|x| x == "/h" || x == "/home" || x.starts_with("/h/vault")),
            "nothing else of the home"
        );
        assert!(
            a.contains(&"--die-with-parent".to_string())
                && a.contains(&"--unshare-pid".to_string())
        );
    }
}
