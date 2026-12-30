//! OpenAI's Codex CLI as an agent engine (`backend = "codex"`).
//!
//! The same arrangement as Claude Code ([`crate::claude`]): KodoKuru runs
//! the official, unmodified `codex` program (`codex exec --json`) for an
//! agent whose engine is a Codex engine, and keeps everything around it.
//!
//! - **Sandbox.** bubblewrap, as for Claude Code: system folders read-only,
//!   the workspace's files at `/workspace` **read-only**, `/inputs`
//!   read-only, `/outputs`, and Codex's own folder (the sign-in) from the
//!   KodoKuru home with this workspace's sessions mounted over its
//!   `sessions/`. The vault, other workspaces and the rest of the home are
//!   not there.
//! - **Tools.** Codex's shell is turned off (`features.shell_tool`,
//!   `features.unified_exec`), and the files are read-only to it, so every
//!   read, change and command goes through KodoKuru's tools over MCP: file
//!   tools with checkpoints and plan-first/read-only rules, and commands in
//!   the workspace's VMs. Codex's own approval prompts and sandbox are off
//!   (`--dangerously-bypass-approvals-and-sandbox`): the bubblewrap sandbox
//!   and KodoKuru's tool rules take their place.
//! - **Conversation.** Messages are recorded in KodoKuru's event log as
//!   usual and sent to the agent's Codex session (`codex exec resume`). The
//!   JSON event stream is recorded as assistant and tool events.
//! - **Sign-in.** With the user's own ChatGPT plan (device-code sign-in from
//!   Settings → Engines; KodoKuru never reads the credentials) or with an
//!   OpenAI API key from the vault (`api_key`, passed as `CODEX_API_KEY`).
//! - **Usage limits.** When the plan's limit is reached the run waits for
//!   the reset time Codex reports and continues.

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
use crate::claude::{self, Out, Program};
use crate::context;
use crate::mcp::{self, McpSession, Registry};
use crate::prompt;
use crate::tools;
use crate::workspace::{RunCtl, Workspace};
use crate::Live;

/// Codex's folder in the home (sign-in, settings), so it moves with it.
pub fn config_dir(home_root: &Path) -> PathBuf {
    home_root.join("codex")
}

/// Find `codex`: the engine's `command` if set, else the copy KodoKuru
/// installed, else `codex` on PATH.
pub fn program(engine: &EngineConfig, home_root: &Path) -> Result<Program> {
    let given = if !engine.command.trim().is_empty() {
        PathBuf::from(engine.command.trim())
    } else if let Some(p) = crate::codex_setup::managed_program(home_root) {
        p
    } else {
        claude::which("codex")
            .context("Codex is not installed: install it in Settings → Engines")?
    };
    let path = given
        .canonicalize()
        .with_context(|| format!("Codex program {}", given.display()))?;
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let system = ["/usr", "/etc", "/opt", "/nix"]
        .iter()
        .any(|s| dir.starts_with(s));
    Ok(Program {
        path,
        extra_ro: if system { vec![] } else { vec![dir] },
        path_env: "/usr/local/bin:/usr/bin:/bin".into(),
    })
}

fn proxy_env() -> Vec<(String, String)> {
    [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "NO_PROXY",
        "no_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ]
    .iter()
    .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
    .collect()
}

/// Run `codex` outside the sandbox with KodoKuru's Codex folder and nothing
/// else of KodoKuru's environment (sign-in commands).
pub fn plain_command(home_root: &Path, engine: &EngineConfig) -> Result<std::process::Command> {
    let program = program(engine, home_root)?;
    let config = config_dir(home_root);
    std::fs::create_dir_all(&config)?;
    let mut c = std::process::Command::new(&program.path);
    c.env_clear()
        .env("PATH", &program.path_env)
        .env("HOME", &config)
        .env("CODEX_HOME", &config)
        .env("TZ", "UTC")
        .env("NO_COLOR", "1")
        .env("LANG", "C.UTF-8");
    for (k, v) in proxy_env() {
        c.env(k, v);
    }
    Ok(c)
}

/// Codex's version and sign-in state (`codex login status`). Never includes
/// the account or any token.
pub async fn auth_status(home_root: &Path, engine: &EngineConfig, has_key: bool) -> Result<Value> {
    let mut v: tokio::process::Command = plain_command(home_root, engine)?.into();
    let version = tokio::time::timeout(Duration::from_secs(20), v.arg("--version").output())
        .await
        .ok()
        .and_then(Result::ok)
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .trim_start_matches("codex-cli")
                .trim()
                .to_string()
        })
        .unwrap_or_default();
    if !engine.api_key.is_empty() {
        return Ok(json!({"version": version, "signed_in": has_key, "method": "api_key"}));
    }
    let mut c: tokio::process::Command = plain_command(home_root, engine)?.into();
    let out = tokio::time::timeout(
        Duration::from_secs(20),
        c.args(["login", "status"]).output(),
    )
    .await
    .context("codex login status timed out")??;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let signed_in = out.status.success();
    let method = if !signed_in {
        "none"
    } else if text.contains("ChatGPT") {
        "chatgpt"
    } else if text.contains("API key") {
        "api_key"
    } else {
        "other"
    };
    Ok(json!({"version": version, "signed_in": signed_in, "method": method}))
}

/// TOML for a string value in a `-c key=value` override.
fn toml_str(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

/// Codex's command line (after the program).
pub fn codex_args(
    engine: &EngineConfig,
    session: Option<&str>,
    token: &str,
    instructions: &str,
    direct_tools: bool,
) -> Vec<String> {
    let mut a: Vec<String> = [
        "exec",
        "--json",
        "--skip-git-repo-check",
        "--dangerously-bypass-approvals-and-sandbox",
        "-C",
        "/workspace",
    ]
    .map(String::from)
    .to_vec();
    let mut c = |kv: String| {
        a.push("-c".into());
        a.push(kv);
    };
    // No shell: commands go through KodoKuru, in the workspace's VMs.
    c("features.shell_tool=false".into());
    c("features.unified_exec=false".into());
    // A one-file install cannot start Code Mode. In code-mode-only
    // sessions even read_file would fail before reaching our MCP server.
    if direct_tools {
        c("features.code_mode=false".into());
        c("features.code_mode_only=false".into());
    }
    c("check_for_update_on_startup=false".into());
    c("cli_auth_credentials_store=\"file\"".into());
    c("model_reasoning_summary=\"auto\"".into());
    c(format!("developer_instructions={}", toml_str(instructions)));
    c(format!(
        "mcp_servers.{}.command=\"/kk/bin/kodokuru\"",
        mcp::SERVER
    ));
    c(format!(
        "mcp_servers.{}.args=[\"mcp-bridge\", \"/kk/mcp.sock\"]",
        mcp::SERVER
    ));
    c(format!(
        "mcp_servers.{}.env={{ KODOKURU_MCP_TOKEN = {} }}",
        mcp::SERVER,
        toml_str(token)
    ));
    c(format!("mcp_servers.{}.required=true", mcp::SERVER));
    c(format!(
        "mcp_servers.{}.startup_timeout_sec=60",
        mcp::SERVER
    ));
    // Tools can wait for approvals or long VM commands.
    c(format!(
        "mcp_servers.{}.tool_timeout_sec=86400",
        mcp::SERVER
    ));
    if let Some(e) = &engine.reasoning_effort {
        c(format!("model_reasoning_effort={}", toml_str(e)));
    }
    if !engine.model.trim().is_empty() {
        a.extend(["-m".into(), engine.model.trim().to_string()]);
    }
    if let Some(sid) = session {
        a.extend(["resume".into(), sid.to_string()]);
    }
    // The prompt comes on stdin.
    a.push("-".into());
    a
}

/// Environment inside the sandbox: nothing inherited from KodoKuru except
/// proxy settings. UTC, so reset times read back unambiguously.
pub fn child_env(program: &Program, key: Option<&str>) -> Vec<(String, String)> {
    let mut env = vec![
        ("PATH".to_string(), program.path_env.clone()),
        ("HOME".into(), "/kk/home".into()),
        ("CODEX_HOME".into(), "/kk/codex".into()),
        ("LANG".into(), "C.UTF-8".into()),
        ("TERM".into(), "dumb".into()),
        ("NO_COLOR".into(), "1".into()),
        ("TZ".into(), "UTC".into()),
    ];
    if let Some(k) = key {
        env.push(("CODEX_API_KEY".into(), k.to_string()));
    }
    env.extend(proxy_env());
    env
}

/// bubblewrap arguments for one Codex run.
#[allow(clippy::too_many_arguments)]
pub fn bwrap_args(
    program: &Program,
    files: &Path,
    inputs: &Path,
    outputs: &Path,
    bridge: &Path,
    socket: &Path,
    config: &Path,
    sessions: &Path,
) -> Vec<OsString> {
    // The files are always read-only to Codex: it changes them only through
    // KodoKuru's tools, which apply checkpoints, plan-first and read-only.
    let mut a = claude::sandbox_head(program, files, inputs, outputs, true, bridge, socket);
    for (flag, src, dst) in [
        ("--bind", config, "/kk/codex"),
        ("--bind", sessions, "/kk/codex/sessions"),
    ] {
        a.extend([
            OsString::from(flag),
            src.as_os_str().to_os_string(),
            OsString::from(dst),
        ]);
    }
    a.extend(claude::sandbox_tail());
    a
}

// ------------------------------------------------------------ stream parsing

#[derive(Default)]
struct Pending {
    content: Vec<String>,
    reasoning: Vec<String>,
}

/// Parses `codex exec --json` lines.
#[derive(Default)]
pub struct Stream {
    pub session_id: Option<String>,
    pub usage: Option<Usage>,
    pub last_message: Option<String>,
    pub completed: bool,
    pub errors: Vec<String>,
    pub used_tools: bool,
    pub started_output: bool,
    final_reply_only: bool,
    resumed: Option<String>,
    cumulative: bool,
    baseline: Option<SessionTotals>,
    totals: Option<SessionTotals>,
    pending: Pending,
    /// Tool items already recorded as calls.
    called: HashMap<String, String>,
}

fn mcp_result_text(item: &Value) -> String {
    if let Some(e) = item["error"]["message"].as_str() {
        return e.to_string();
    }
    let r = &item["result"];
    let mut parts: Vec<String> = r["content"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| match b["type"].as_str() {
            Some("text") => b["text"].as_str().unwrap_or("").to_string(),
            Some("image") => "[image]".to_string(),
            _ => b.to_string(),
        })
        .collect();
    if parts.is_empty() && !r["structured_content"].is_null() {
        parts.push(r["structured_content"].to_string());
    }
    parts.join("\n")
}

// codex exec starts with a zero baseline even on resume. Only interpret
// reports as cumulative for managed versions with that verified behavior.
// Other CLIs can report per-turn usage under the very same JSON field.
fn cumulative_reports(root: &Path, program: &Path) -> bool {
    crate::codex_setup::is_managed(root, program)
        && matches!(
            program.parent().and_then(Path::file_name).and_then(|v| v.to_str()),
            Some("0.175.0" | "0.176.0" | "0.177.0" | "0.178.0" | "0.179.0" | "0.180.0")
        )
}

fn session_delta(now: SessionTotals, before: SessionTotals) -> Option<SessionTotals> {
    let input = now.input.checked_sub(before.input)?;
    let output = now.output.checked_sub(before.output)?;
    let cached = match (now.cached, before.cached) {
        (Some(a), Some(b)) => Some(a.checked_sub(b)?),
        _ => None,
    };
    if input == 0 || output == 0 || cached.is_some_and(|n| n > input) {
        return None;
    }
    Some(SessionTotals { input, cached, output })
}

impl Stream {
    fn turn_usage(&mut self, u: &Value) -> Usage {
        let input = u["input_tokens"].as_u64();
        let output = u["output_tokens"].as_u64();
        let cached = u["cached_input_tokens"].as_u64();
        let same_thread = self.session_id.as_ref().is_some_and(|sid| {
            !sid.is_empty() && self.resumed.as_ref().is_none_or(|expected| expected == sid)
        });
        self.totals = match (input, output) {
            (Some(i), Some(o)) if self.cumulative && same_thread && i > 0 && o > 0
                && cached.is_none_or(|n| n <= i) =>
            {
                Some(SessionTotals { input: i, cached, output: o })
            }
            _ => None,
        };
        let (scope, counts) = if self.resumed.is_none() {
            (UsageScope::Turn, (input, cached, output))
        } else if let Some(delta) = self.totals.zip(self.baseline)
            .and_then(|(now, old)| session_delta(now, old))
        {
            (UsageScope::Turn, (Some(delta.input), delta.cached, Some(delta.output)))
        } else {
            // The inspector can read validated session totals separately.
            // No additive fields may contain a resumed session report.
            (UsageScope::Session, (None, None, None))
        };
        let narrow = |n: u64| u32::try_from(n).ok();
        let prompt = counts.0.and_then(narrow);
        Usage {
            scope: Some(scope),
            prompt_tokens: prompt.unwrap_or_default(),
            cached_input_tokens: counts.1.and_then(narrow)
                .filter(|c| prompt.is_some_and(|p| *c <= p)),
            completion_tokens: counts.2.and_then(narrow).unwrap_or_default(),
            ..Default::default()
        }
    }

    /// Evals grade a single answer. Normal chats keep all progress messages.
    pub fn for_eval() -> Self {
        Self {
            final_reply_only: true,
            ..Self::default()
        }
    }

    fn flush_with(&mut self, out: &mut Vec<Out>, calls: Vec<ToolCall>, usage: Option<Usage>) {
        let p = std::mem::take(&mut self.pending);
        if p.content.is_empty() && p.reasoning.is_empty() && calls.is_empty() && usage.is_none() {
            return;
        }
        let reasoning = p.reasoning.join("\n\n");
        out.push(Out::Assistant {
            content: p.content.join("\n\n"),
            reasoning: (!reasoning.trim().is_empty()).then_some(reasoning),
            calls,
            usage,
        });
    }

    /// Record a tool item as a call (once), with any text before it.
    fn call(&mut self, out: &mut Vec<Out>, id: &str, name: String, args: Value) {
        if self.called.contains_key(id) {
            return;
        }
        self.called.insert(id.to_string(), name.clone());
        self.used_tools = true;
        self.flush_with(
            out,
            vec![ToolCall {
                id: id.to_string(),
                name,
                arguments: args.to_string(),
            }],
            None,
        );
    }

    fn result(
        &mut self,
        out: &mut Vec<Out>,
        id: &str,
        name: String,
        args: Value,
        output: String,
        is_error: bool,
    ) {
        self.call(out, id, name.clone(), args);
        out.push(Out::ToolResult {
            call_id: id.to_string(),
            name,
            output,
            is_error,
        });
    }

    /// A tool item's name and arguments as KodoKuru shows them.
    fn tool_of(item: &Value) -> Option<(String, Value)> {
        match item["type"].as_str()? {
            "mcp_tool_call" => {
                let server = item["server"].as_str().unwrap_or("");
                let tool = item["tool"].as_str().unwrap_or("").to_string();
                let name = if server == mcp::SERVER {
                    tool
                } else {
                    format!("{server}.{tool}")
                };
                Some((name, item["arguments"].clone()))
            }
            "command_execution" => Some(("shell".into(), json!({"command": item["command"]}))),
            "file_change" => Some(("apply_patch".into(), json!({"changes": item["changes"]}))),
            "web_search" => Some(("web_search".into(), json!({"query": item["query"]}))),
            "todo_list" => Some(("update_plan".into(), json!({"items": item["items"]}))),
            "collab_tool_call" => Some((
                format!("codex.{}", item["tool"].as_str().unwrap_or("agent")),
                json!({"prompt": item["prompt"]}),
            )),
            _ => None,
        }
    }

    pub fn feed(&mut self, line: &str) -> Vec<Out> {
        let mut out = Vec::new();
        let Ok(m) = serde_json::from_str::<Value>(line) else {
            return out;
        };
        let ty = m["type"].as_str().unwrap_or("");
        if ty.starts_with("item.") && !self.started_output {
            self.started_output = true;
            out.push(Out::Generating);
        }
        match ty {
            "thread.started" => self.session_id = m["thread_id"].as_str().map(str::to_string),
            "item.started" | "item.updated" => {
                let item = &m["item"];
                let id = item["id"].as_str().unwrap_or("").to_string();
                // Calls show as soon as they start; plans when complete.
                if item["type"] != "todo_list" {
                    if let Some((name, args)) = Self::tool_of(item) {
                        self.call(&mut out, &id, name, args);
                    }
                }
            }
            "item.completed" => {
                let item = &m["item"];
                let id = item["id"].as_str().unwrap_or("").to_string();
                match item["type"].as_str().unwrap_or("") {
                    "agent_message" => {
                        if self.final_reply_only {
                            if item["phase"] == "commentary" {
                                return out;
                            }
                            // Older CLIs omit the phase. Each completed item is a
                            // whole message, not a delta. Match the final answer
                            // used by end(), without splitting the text itself.
                            self.pending.content.clear();
                        }
                        let t = item["text"].as_str().unwrap_or("").to_string();
                        self.last_message = Some(t.clone());
                        self.pending.content.push(t);
                    }
                    "reasoning" => self
                        .pending
                        .reasoning
                        .push(item["text"].as_str().unwrap_or("").to_string()),
                    "error" => out.push(Out::Notice {
                        level: "warn",
                        text: format!("Codex: {}", item["message"].as_str().unwrap_or("error")),
                    }),
                    "mcp_tool_call" => {
                        let (name, args) = Self::tool_of(item).unwrap_or_default();
                        let failed = item["status"] == "failed" || !item["error"].is_null();
                        let text = mcp_result_text(item);
                        let is_error = failed
                            || item["result"]["isError"] == true
                            || item["result"]["is_error"] == true;
                        self.result(&mut out, &id, name, args, text, is_error);
                    }
                    "command_execution" => {
                        let (name, args) = Self::tool_of(item).unwrap_or_default();
                        let code = item["exit_code"].as_i64();
                        let text = format!(
                            "{}{}",
                            item["aggregated_output"].as_str().unwrap_or(""),
                            code.map(|c| format!("\n[exit {c}]")).unwrap_or_default()
                        );
                        self.result(
                            &mut out,
                            &id,
                            name,
                            args,
                            text,
                            item["status"] != "completed" || code.is_some_and(|c| c != 0),
                        );
                    }
                    "file_change" => {
                        let (name, args) = Self::tool_of(item).unwrap_or_default();
                        let ok = item["status"] == "completed";
                        let files: Vec<String> = item["changes"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|c| {
                                format!(
                                    "{} {}",
                                    c["kind"].as_str().unwrap_or(""),
                                    c["path"].as_str().unwrap_or("")
                                )
                            })
                            .collect();
                        let text = if ok {
                            format!("changed: {}", files.join(", "))
                        } else {
                            format!("not applied: {}", files.join(", "))
                        };
                        self.result(&mut out, &id, name, args, text, !ok);
                    }
                    "web_search" => {
                        let (name, args) = Self::tool_of(item).unwrap_or_default();
                        let n = item["results"].as_array().map(|r| r.len());
                        self.result(
                            &mut out,
                            &id,
                            name,
                            args,
                            n.map(|n| format!("{n} results"))
                                .unwrap_or_else(|| "searched".into()),
                            false,
                        );
                    }
                    "todo_list" => {
                        let (name, args) = Self::tool_of(item).unwrap_or_default();
                        let text = item["items"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|t| {
                                format!(
                                    "[{}] {}",
                                    if t["completed"] == true { "x" } else { " " },
                                    t["text"].as_str().unwrap_or("")
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        self.result(&mut out, &id, name, args, text, false);
                    }
                    "collab_tool_call" => {
                        let (name, args) = Self::tool_of(item).unwrap_or_default();
                        self.result(
                            &mut out,
                            &id,
                            name,
                            args,
                            item["status"].as_str().unwrap_or("").to_string(),
                            item["status"] == "failed",
                        );
                    }
                    _ => {}
                }
            }
            "turn.completed" => {
                if self.completed {
                    return out;
                }
                let usage = self.turn_usage(&m["usage"]);
                self.usage = Some(usage.clone());
                self.completed = true;
                self.flush_with(&mut out, vec![], Some(usage));
            }
            "turn.failed" => {
                self.errors.push(
                    m["error"]["message"]
                        .as_str()
                        .unwrap_or("the turn failed")
                        .to_string(),
                );
                self.flush_with(&mut out, vec![], None);
            }
            "error" => self
                .errors
                .push(m["message"].as_str().unwrap_or("error").to_string()),
            _ => {}
        }
        out
    }

    pub fn finish(&mut self) -> Vec<Out> {
        let mut out = Vec::new();
        self.flush_with(&mut out, vec![], None);
        out
    }

    /// How the invocation ended.
    pub fn end(&self, exit_ok: bool, stderr: &str) -> claude::End {
        use claude::End;
        let errors = self.errors.join(" ");
        let all = format!("{errors} {stderr}");
        let low = all.to_lowercase();
        if low.contains("usage limit") {
            return End::UsageLimit(reset_time(&all, chrono::Utc::now()));
        }
        if low.contains("not logged in")
            || low.contains("401 unauthorized")
            || low.contains("please log in")
            || low.contains("refresh token")
            || low.contains("codex login")
        {
            return End::Auth(kk_llm::truncate(all.trim(), 300));
        }
        if self.completed && self.errors.is_empty() {
            return End::Done(self.last_message.clone().unwrap_or_default());
        }
        End::Failed(if !errors.trim().is_empty() {
            kk_llm::truncate(&errors, 600)
        } else if !stderr.trim().is_empty() {
            kk_llm::truncate(stderr.trim(), 600)
        } else if exit_ok {
            "Codex ended without finishing its turn".into()
        } else {
            "Codex exited with an error and no output".into()
        })
    }
}

/// The reset time in Codex's usage-limit message ("Try again at 3:45 PM."
/// or "… at Dec 12th, 2026 3:45 PM."), read as UTC (Codex runs with TZ=UTC).
fn reset_time(text: &str, now: chrono::DateTime<chrono::Utc>) -> Option<i64> {
    use chrono::{NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
    let low = text.to_lowercase();
    let i = low.find("try again at ")? + "try again at ".len();
    let rest = &text[i..];
    let s = rest.split(['.', '\n']).next()?.trim();
    // Without the day's suffix ("12th" → "12").
    let cleaned: String = s
        .split(' ')
        .map(|w| {
            let t = w.trim_end_matches(',');
            let digits = t.trim_end_matches(|c: char| c.is_ascii_alphabetic());
            if !digits.is_empty()
                && digits.chars().all(|c| c.is_ascii_digit())
                && t.len() > digits.len()
                && ["st", "nd", "rd", "th"].contains(&&t[digits.len()..])
            {
                format!("{digits}{}", if w.ends_with(',') { "," } else { "" })
            } else {
                w.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    if let Ok(t) = NaiveTime::parse_from_str(&cleaned, "%I:%M %p") {
        let today = now.date_naive();
        let mut at = chrono::Utc.from_utc_datetime(&today.and_time(t));
        if at < now - chrono::Duration::minutes(5) {
            at += chrono::Duration::days(1);
        }
        return Some(at.timestamp());
    }
    NaiveDateTime::parse_from_str(&cleaned, "%b %d, %Y %I:%M %p")
        .ok()
        .or_else(|| {
            NaiveDate::parse_from_str(&cleaned, "%b %d, %Y")
                .ok()
                .and_then(|d| d.and_hms_opt(0, 0, 0))
        })
        .map(|d| chrono::Utc.from_utc_datetime(&d).timestamp())
}

// ------------------------------------------------------------------ running

/// Instructions KodoKuru gives Codex (its developer instructions).
fn instructions(
    ws: &Workspace,
    agent: &AgentInfo,
    helper_engine: Option<&EngineConfig>,
    read_only: bool,
    only: Option<&[&str]>,
) -> String {
    let settings = ws.settings();
    let commands = crate::prompt::program_eval_context(ws, agent).map(|rules| format!("Use KodoKuru's MCP tool `read_file` to inspect the requested files before you answer. Use `write_file` or `edit_file` when the task requires changes. Your own patch tool cannot write. {rules}")).unwrap_or_else(|| "Your tools are KodoKuru's (the `kodokuru` MCP server). You have no local shell and the files are read-only to your own patch tool: read files with `read_file`, `list_files` and `search_text`, change them with `write_file` and `edit_file`, and run commands with `run_command` (they run inside this workspace's VMs). If the work needs a VM that doesn't exist yet, propose one with `propose_environments`. Some actions require user approval.".into());
    let mut s = format!(
        "## KodoKuru\n\
         You are {} in KodoKuru, a self-hosted system of isolated project workspaces; this is workspace \"{}\".\n\
         - {commands}\n\
         - Files: the workspace files are at /workspace (the same path inside the VMs). /inputs holds read-only material from the user. /outputs holds saved long outputs.\n\
         - Keep a step-by-step checklist with KodoKuru's `update_checklist` (the user sees it, and KodoKuru reminds you of open items). Record lasting requirements, constraints, decisions, known failures and regression tests with `ledger_record`; search them with `ledger_search`. Load a skill's instructions with `use_skill` when one fits.\n\
         - Messages starting with [KodoKuru] come from the harness (completion checks, independent reviews, reminders), not from the user.\n\
         - Git: commit as the user. Never add AI attribution (no Co-Authored-By or \"Generated with\" lines) to commits, PRs or files.\n",
        if agent.is_main() { "the workspace's agent" } else { "a helper" },
        ws.name()
    );
    if agent.is_main() {
        match helper_engine {
            Some(h) if !h.backend.is_agent_program() => s.push_str(&format!(
                "- Orchestrate: hand self-contained subtasks to helpers with `delegate` (they start with a fresh context, run on the engine `{}`{}, can use KodoKuru's tools and report back). Use them for parallel, repetitive or context-heavy work, give each a complete brief, and check what they report before relying on it.\n",
                h.id,
                if h.notes.trim().is_empty() { String::new() } else { format!(": {}", h.notes.trim()) }
            )),
            _ => s.push_str("- `delegate` starts a fresh-context helper for a self-contained subtask; check what it reports.\n"),
        }
    }
    if !read_only && ws.settings().require_checklist {
        s.push_str("- Before the first write, call the kodokuru MCP tool `update_checklist` with one item marked `in_progress`. Wait for it to succeed. Your built-in `update_plan` cannot unlock writes. Create requested files with the kodokuru MCP tool `write_file` using workspace-relative paths. Check its result and verify the saved file with `read_file` before you mark the step complete.\n");
    }
    if read_only {
        s.push_str("- You are read-only here: KodoKuru does not let you change files, and your commands run read-only.\n");
    }
    if ws.eval_mode.is_none() {
        let catalog = ws.skills().unwrap_or_default();
        if only.is_none_or(|tools| tools.contains(&"use_skill")) {
            for skill in &catalog {
                s.push_str(&format!("- Skill {}: {}\n", skill.name, skill.description));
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

struct Invocation {
    redirected: bool,
    seen_through: i64,
    end: claude::End,
    used_tools: bool,
}

/// Run Codex once: send the agent's new messages (or `extra`), record what
/// happens, and report how it ended.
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
    let (session, upto, baseline) = claude::session_state(ws, &agent.id, &engine.id)?;

    let hist = context::load(ws.store(), &agent.id)?;
    // A local engine can complete a request while the plan is low. Do
    // not replay those user messages as new work when Codex returns.
    let (session, upto) = hist
        .events
        .iter()
        .rev()
        .find_map(|e| match &e.kind {
            EventKind::Assistant {
                engine: source,
                tool_calls,
                cut_off: None,
                ..
            } if source != &engine.id && e.seq > upto && tool_calls.is_empty() => {
                Some((None, e.seq))
            }
            _ => None,
        })
        .unwrap_or((session, upto));
    let agents = ws.agents()?;
    let pending: Vec<&Event> = hist
        .events
        .iter()
        .filter(|e| e.seq > upto && matches!(e.kind, EventKind::Message { .. }))
        .collect();
    let mut prompt = String::new();
    if session.is_none() {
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
    prompt.push_str(&claude::context_block(ws, agent));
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

    let program = program(engine, &rt.home.root).map_err(Abort::Fail)?;
    if claude::which("bwrap").is_none() {
        return Err(Abort::Fail(anyhow!(
            "bubblewrap (bwrap) is required to run Codex in a sandbox; install it (`sudo apt install bubblewrap`, or `kodokuru doctor --fix`)"
        )));
    }
    let config = config_dir(&rt.home.root);
    let sessions = ws.root().join("codex").join("sessions");
    for d in [
        &config,
        &config.join("sessions"),
        &sessions,
        &ws.outputs_dir(),
        &ws.inputs_dir(),
        &ws.files_dir(),
    ] {
        std::fs::create_dir_all(d).map_err(|e| Abort::Fail(anyhow!("{}: {e}", d.display())))?;
    }
    let socket = Registry::socket(rt).await.map_err(Abort::Fail)?;
    let bridge = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|e| Abort::Fail(e.into()))?;
    let bridge = std::env::var_os("KODOKURU_BRIDGE")
        .map(PathBuf::from)
        .unwrap_or(bridge);
    let key = rt.resolve_key(&engine.api_key).await.map_err(Abort::Fail)?;
    let settings = ws.settings();
    let helper_engine = if agent.is_main() {
        claude::rt_helper(ws, &settings).await
    } else {
        None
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
            all_tools: true,
        },
    );
    let args = codex_args(
        engine,
        session.as_deref(),
        &registration.token,
        &instructions(ws, agent, helper_engine.as_ref(), agent.read_only, only),
        crate::codex_setup::is_managed(&rt.home.root, &program.path)
            && !crate::codex_setup::has_code_mode_host(&program.path),
    );

    let mut cmd = tokio::process::Command::new("bwrap");
    cmd.args(bwrap_args(
        &program,
        &ws.files_dir(),
        &ws.inputs_dir(),
        &ws.outputs_dir(),
        &bridge,
        &socket,
        &config,
        &sessions,
    ));
    cmd.arg("--").arg(&program.path).args(&args);
    cmd.env_clear();
    for (k, v) in child_env(&program, key.as_deref()) {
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
        .map_err(|e| Abort::Fail(anyhow!("starting Codex: {e}")))?;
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
    let mut stream = if ws.eval_mode.is_some() {
        Stream::for_eval()
    } else {
        Stream::default()
    };
    stream.cumulative = cumulative_reports(&rt.home.root, &program.path);
    stream.resumed = session;
    stream.baseline = baseline;
    let wid = ws.id().to_string();
    ws.set_run_state(&agent.id, RunState::Running);
    rt.publish(
        Some(&wid),
        Live::Phase {
            agent_id: agent.id.clone(),
            phase: "waiting".into(),
        },
    );
    // These CLIs read stdin once. Resume with the new prompt at the next
    // safe boundary, without cancelling an operation that already started.
    let mut active_calls = std::collections::HashSet::new();
    let mut redirected = false;
    let mut session_recorded = false;
    let mut cancelled = false;
    let emit = |o: Out| -> Result<(), Abort> {
        match o {
            Out::Generating => {
                // A completed item can be the entire response, not the first token.
                rt.publish(
                    Some(&wid),
                    Live::Phase {
                        agent_id: agent.id.clone(),
                        phase: "generating".into(),
                    },
                );
            }
            Out::Assistant {
                content,
                reasoning,
                calls,
                mut usage,
            } => {
                if record {
                    if let Some(u) = usage.as_mut() {
                        u.elapsed_ms = started.elapsed().as_millis() as u64;
                    }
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
            Out::Delta { text, reasoning } => {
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
        }
        Ok(())
    };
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
            emit(o)?;
        }
        if !session_recorded {
            if let Some(sid) = &stream.session_id {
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
        emit(o)?;
    }
    if redirected {
        // The bridge can start a tool before the CLI prints its ID.
        // Wait for the result before starting the next invocation.
        drop(registration.active.write().await);
    }
    drop(registration);
    let end = if cancelled || redirected {
        claude::End::Failed("cancelled".into())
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
    if !matches!(end, claude::End::Done(_)) && !stderr.trim().is_empty() {
        tracing::warn!("codex stderr: {}", kk_llm::truncate(stderr.trim(), 2000));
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
    end: &claude::End,
    purpose: &str,
    started: std::time::Instant,
    cancelled: bool,
) {
    use claude::End;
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
    let turn = s.usage.as_ref().filter(|u| u.scope == Some(UsageScope::Turn));
    let known = |n: u32| (n > 0).then_some(n);
    let _ = ws.emit(
        Some(agent_id),
        EventKind::LlmCall {
            purpose: purpose.into(),
            engine: engine.id.clone(),
            model: if engine.model.is_empty() {
                "codex default".into()
            } else {
                engine.model.clone()
            },
            max_tokens: None,
            temperature: None,
            reasoning_effort: engine.reasoning_effort.clone(),
            extra_fields: vec![],
            messages: 0,
            tools: 0,
            prompt_chars: 0,
            est_prompt_tokens: 0,
            context_window: 0,
            usage_scope: s.usage.as_ref().and_then(|u| u.scope),
            session_totals: s.totals,
            cached_input_tokens: turn.and_then(|u| u.cached_input_tokens),
            prompt_tokens: turn.and_then(|u| known(u.prompt_tokens)),
            completion_tokens: turn.and_then(|u| known(u.completion_tokens)),
            finish_reason: None,
            outcome: outcome.into(),
            first_token_ms: None,
            elapsed_ms: started.elapsed().as_millis() as u64,
            error,
            request_file: None,
        },
    );
}

/// Codex's own completion check, as a turn in its session.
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
        claude::End::Done(t) => t,
        _ => String::new(),
    })
}

/// The agent loop for an agent on a Codex engine.
pub(crate) async fn run_turns(
    ws: &Arc<Workspace>,
    agent: &AgentInfo,
    ctl: &RunCtl,
    mode: Mode,
    engine: &EngineConfig,
) -> Result<String, Abort> {
    use claude::End;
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
                match agent::gate_final(
                    ws,
                    agent,
                    ctl,
                    mode,
                    &mut gate,
                    &text,
                    did_work,
                    Checker::Program { engine },
                )
                .await?
                {
                    Gated::Accept => return Ok(text),
                    Gated::Again => continue,
                }
            }
            End::UsageLimit(resets) => {
                claude::wait_for_limit(ws, &agent.id, engine, ctl, resets, "ChatGPT").await?
            }
            End::Auth(msg) => {
                return exit_paused(format!(
                "Codex is not signed in for engine `{}` ({}); sign in under Settings → Engines{}",
                engine.id,
                kk_llm::truncate(&msg, 200),
                if engine.api_key.is_empty() {
                    ""
                } else {
                    ", or check the API key"
                }
            ))
            }
            End::Failed(msg) => {
                failures += 1;
                if failures >= 2 {
                    return exit_paused(format!(
                        "Codex failed twice: {}",
                        kk_llm::truncate(&msg, 400)
                    ));
                }
                ws.notice(
                    Some(&agent.id),
                    "warn",
                    format!(
                        "Codex failed ({}); retrying once.",
                        kk_llm::truncate(&msg, 300)
                    ),
                );
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                    _ = ctl.cancel.cancelled() => return agent::exit_cancelled(),
                }
            }
        }
    }
}

/// What the Inference panel shows for an agent on Codex.
pub async fn inspect(
    ws: &Arc<Workspace>,
    agent: &AgentInfo,
    engine: &EngineConfig,
) -> Result<Value> {
    let settings = ws.settings();
    let helper_engine = claude::rt_helper(ws, &settings).await;
    let ctx = tools::ToolCtx {
        ws: ws.clone(),
        agent: agent.clone(),
        cancel: Default::default(),
        ctl: RunCtl::detached(),
        call_id: String::new(),
        read_only: false,
    };
    let mcp_tools = mcp::tools_for_program(&ctx, None, true).await;
    let (session, upto) = claude::current_session(ws, &agent.id, &engine.id)?;
    let mut eng = serde_json::to_value(engine)?;
    eng["api_key"] = json!(if engine.api_key.is_empty() {
        "none (ChatGPT sign-in)"
    } else {
        "configured (OpenAI API key)"
    });
    Ok(json!({
        "backend": "codex",
        "agent": agent.name,
        "engine": eng,
        "program": program(engine, &ws.rt.home.root).map(|p| p.path.display().to_string()).unwrap_or_else(|e| format!("not found: {e:#}")),
        "session": session,
        "session_upto": upto,
        "helper_engine": helper_engine.map(|e| e.id),
        "restriction": ws.restriction(agent)?,
        "system_prompt": instructions(ws, agent, None, agent.read_only, None),
        "context_block": claude::context_block(ws, agent),
        "sandbox": [
            "/ — empty; system folders (/usr, /etc, /opt, /lib…) read-only",
            "/workspace — this workspace's files, read-only to Codex (changes go through KodoKuru's file tools)",
            "/inputs — read-only",
            "/outputs — saved long outputs",
            "/kk/codex — Codex's sign-in and settings (KodoKuru home: codex/), with this workspace's sessions",
            "network — shared with the host (Codex must reach OpenAI); no shell, so commands run only via run_command in the workspace's VMs",
        ],
        "tools": mcp_tools.iter().map(|t| json!({"name": t.name(), "description": t.description(), "parameters": t.parameters()})).collect::<Vec<_>>(),
        "settings": settings,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use claude::End;

    fn feed(s: &mut Stream, lines: &[Value]) -> Vec<Out> {
        lines.iter().flat_map(|l| s.feed(&l.to_string())).collect()
    }

    #[test]
    fn stream_becomes_kodokuru_events() {
        let mut s = Stream::default();
        let out = feed(
            &mut s,
            &[
                json!({"type": "thread.started", "thread_id": "T1"}),
                json!({"type": "turn.started"}),
                json!({"type": "item.completed", "item": {"id": "i0", "type": "reasoning", "text": "Look at the file first."}}),
                json!({"type": "item.started", "item": {"id": "i1", "type": "mcp_tool_call", "server": "kodokuru", "tool": "read_file", "arguments": {"path": "a.py"}, "result": null, "error": null, "status": "in_progress"}}),
                json!({"type": "item.completed", "item": {"id": "i1", "type": "mcp_tool_call", "server": "kodokuru", "tool": "read_file", "arguments": {"path": "a.py"}, "result": {"content": [{"type": "text", "text": "1 print('hi')"}], "structured_content": null}, "error": null, "status": "completed"}}),
                json!({"type": "item.completed", "item": {"id": "i2", "type": "file_change", "changes": [{"path": "a.py", "kind": "update"}], "status": "failed"}}),
                json!({"type": "item.completed", "item": {"id": "i3", "type": "agent_message", "text": "Done."}}),
                json!({"type": "turn.completed", "usage": {"input_tokens": 1200, "cached_input_tokens": 800, "output_tokens": 90, "reasoning_output_tokens": 40}}),
            ],
        );
        assert_eq!(s.session_id.as_deref(), Some("T1"));
        assert_eq!(out[0], Out::Generating);
        // The reasoning goes with the first call.
        match &out[1] {
            Out::Assistant {
                reasoning, calls, ..
            } => {
                assert_eq!(reasoning.as_deref(), Some("Look at the file first."));
                assert_eq!(calls[0].name, "read_file");
                assert_eq!(calls[0].id, "i1");
            }
            o => panic!("{o:?}"),
        }
        assert_eq!(
            out[2],
            Out::ToolResult {
                call_id: "i1".into(),
                name: "read_file".into(),
                output: "1 print('hi')".into(),
                is_error: false
            }
        );
        // A patch Codex tried (and couldn't apply: the files are read-only).
        assert!(matches!(&out[3], Out::Assistant { calls, .. } if calls[0].name == "apply_patch"));
        assert!(matches!(&out[4], Out::ToolResult { is_error: true, .. }));
        match &out[5] {
            Out::Assistant {
                content,
                usage,
                calls,
                ..
            } => {
                assert_eq!(content, "Done.");
                assert!(calls.is_empty());
                assert_eq!(
                    usage
                        .as_ref()
                        .map(|u| (u.prompt_tokens, u.completion_tokens)),
                    Some((1200, 90))
                );
            }
            o => panic!("{o:?}"),
        }
        assert!(s.used_tools);
        assert_eq!(s.end(true, ""), End::Done("Done.".into()));
    }

    #[test]
    fn usage_limits_and_sign_in() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-11T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let today = "You’ve hit your usage limit. Upgrade to Pro (https://chatgpt.com/explore/pro), visit https://chatgpt.com/settings/usage to purchase more credits or try again at 3:45 PM.";
        assert_eq!(
            reset_time(today, now),
            Some(
                chrono::DateTime::parse_from_rfc3339("2026-12-11T15:45:00Z")
                    .unwrap()
                    .timestamp()
            )
        );
        let later = "You’ve hit your usage limit. Try again at Dec 13th, 2026 9:05 AM.";
        assert_eq!(
            reset_time(later, now),
            Some(
                chrono::DateTime::parse_from_rfc3339("2026-12-13T09:05:00Z")
                    .unwrap()
                    .timestamp()
            )
        );
        assert_eq!(
            reset_time("You’ve hit your usage limit. Try again later.", now),
            None
        );

        let mut s = Stream::default();
        feed(
            &mut s,
            &[json!({"type": "turn.failed", "error": {"message": later}})],
        );
        assert!(matches!(s.end(false, ""), End::UsageLimit(Some(_))));
        let mut s = Stream::default();
        feed(
            &mut s,
            &[
                json!({"type": "error", "message": "unexpected status 401 Unauthorized: Please log in again"}),
            ],
        );
        assert!(matches!(s.end(false, ""), End::Auth(_)));
        let mut s = Stream::default();
        feed(
            &mut s,
            &[json!({"type": "error", "message": "stream disconnected"})],
        );
        assert!(matches!(s.end(false, ""), End::Failed(_)));
    }

    #[test]
    fn command_line() {
        let e: EngineConfig = toml::from_str("id = \"gpt\"\nbackend = \"codex\"\nmodel = \"gpt-5-codex\"\nreasoning_effort = \"high\"").unwrap();
        let a = codex_args(
            &e,
            Some("T1"),
            "tok\"en",
            "Be \"careful\".\nLine two.",
            true,
        );
        let s = a.join(" ");
        assert!(s.starts_with("exec --json --skip-git-repo-check --dangerously-bypass-approvals-and-sandbox -C /workspace"));
        assert!(a.contains(&"features.shell_tool=false".to_string()));
        assert!(a.contains(&"model_reasoning_effort=\"high\"".to_string()));
        // Values are proper TOML strings.
        let dev = a
            .iter()
            .find(|x| x.starts_with("developer_instructions="))
            .unwrap();
        let parsed: toml::Table = toml::from_str(dev).unwrap();
        assert_eq!(
            parsed["developer_instructions"].as_str(),
            Some("Be \"careful\".\nLine two.")
        );
        let env = a.iter().find(|x| x.contains(".env=")).unwrap();
        let parsed: toml::Table =
            toml::from_str(&env.replacen("mcp_servers.kodokuru.env", "env", 1)).unwrap();
        assert_eq!(
            parsed["env"]["KODOKURU_MCP_TOKEN"].as_str(),
            Some("tok\"en")
        );
        // Options come before `resume`, then the session and `-` (stdin).
        let tail: Vec<&str> = a.iter().rev().take(3).map(String::as_str).collect();
        assert_eq!(tail, vec!["-", "T1", "resume"]);
        let i = a.iter().position(|x| x == "-m").unwrap();
        assert!(i < a.len() - 3);
        let fresh = codex_args(&e, None, "t", "x", false);
        assert_eq!(fresh.last().map(String::as_str), Some("-"));
        assert!(!fresh.contains(&"resume".to_string()));
    }

    #[test]
    fn sandbox_keeps_files_read_only() {
        let p = Program {
            path: "/opt/codex/codex".into(),
            extra_ro: vec![],
            path_env: String::new(),
        };
        let a: Vec<String> = bwrap_args(
            &p,
            Path::new("/h/ws/files"),
            Path::new("/h/ws/inputs"),
            Path::new("/h/ws/outputs"),
            Path::new("/b/kodokuru"),
            Path::new("/h/run/mcp.sock"),
            Path::new("/h/codex"),
            Path::new("/h/ws/codex/sessions"),
        )
        .iter()
        .map(|x| x.to_string_lossy().into_owned())
        .collect();
        let has = |flag: &str, src: &str, dst: &str| {
            a.windows(3)
                .any(|w| w[0] == flag && w[1] == src && w[2] == dst)
        };
        assert!(has("--ro-bind", "/h/ws/files", "/workspace"));
        assert!(has("--bind", "/h/codex", "/kk/codex"));
        assert!(has("--bind", "/h/ws/codex/sessions", "/kk/codex/sessions"));
        assert!(!a.iter().any(|x| x.contains("vault")));
    }
}
