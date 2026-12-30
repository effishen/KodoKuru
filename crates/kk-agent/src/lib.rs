//! The KodoKuru agent runtime: one agent per workspace with skills loaded on
//! demand, fresh-context helpers for delegated tasks, tools, and the loop.

pub mod agent;
pub mod catalog;
pub mod claude;
pub mod claude_setup;
pub mod codex;
pub mod codex_setup;
pub mod context;
pub mod evals;
pub mod github;
pub mod mcp;
pub mod prompt;
pub mod refs;
pub mod remote;
pub mod runtime;
pub mod screen;
pub mod skill_transfer;
pub mod skills;
pub mod timing;
pub mod tools;
pub mod usage;
pub mod workspace;

pub use runtime::{EngineHealth, Runtime};
pub use workspace::{VmAction, Workspace};

use kk_core::Event;
use serde::Serialize;

/// One stateless KuruCho turn. The CLI gets only its sign-in and the prompt
/// on stdin. No workspace, bridge, MCP registration, plugins or saved session.
pub async fn coordinator_turn(
    home: &std::path::Path,
    engine: &kk_core::EngineConfig,
    key: Option<&str>,
    instructions: &str,
    prompt: &str,
) -> anyhow::Result<(String, kk_llm::Usage)> {
    use anyhow::{bail, ensure, Context};
    use kk_core::EngineBackend;
    use std::process::Stdio;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let is_codex = engine.backend == EngineBackend::Codex;
    let (program, config, mount, login) = match engine.backend {
        EngineBackend::Codex => (
            codex::program(engine, home),
            codex::config_dir(home),
            "/kk/codex",
            &["auth.json"][..],
        ),
        EngineBackend::ClaudeCode => (
            claude::program(engine, home),
            claude::config_dir(home),
            "/kk/claude",
            &[".credentials.json", ".claude.json"][..],
        ),
        _ => bail!("Select a Codex or Claude Code engine."),
    };
    let program =
        program.map_err(|_| anyhow::anyhow!("Check the program in Settings → Engines."))?;
    let mut cmd = tokio::process::Command::new("bwrap");
    cmd.env_clear()
        .args(claude::program_sandbox(&program))
        .args(["--dir", "/workspace", "--dir", mount]);
    // The CLI can write its own scratch state only inside the temporary
    // sandbox. Never load a workspace's session or user-installed tools.
    if key.is_none() {
        for name in login {
            let file = config.join(name);
            if file.symlink_metadata().is_ok_and(|m| m.is_file()) {
                cmd.arg("--ro-bind")
                    .arg(file)
                    .arg(format!("{mount}/{name}"));
            }
        }
    }
    cmd.args(claude::sandbox_tail())
        .arg("--")
        .arg(&program.path);
    if is_codex {
        cmd.envs(codex::child_env(&program, key)).args([
            "exec",
            "--json",
            "--ephemeral",
            "--skip-git-repo-check",
            "--ignore-user-config",
            "--sandbox",
            "read-only",
            "--web-search",
            "disabled",
            "--no-subagents",
        ]);
        for option in [
            "project_doc_max_bytes=0",
            "analytics.enabled=false",
            "features.statsig_gates=false",
            "features.shell_tool=false",
            "features.view_image=false",
            "features.image_generation=false",
            "features.goals=false",
            "features.send_message_to_user_async=false",
            "features.send_async_message=false",
            "features.plugins=false",
            "features.apps=false",
            "features.hooks=false",
            "features.unified_exec=false",
            "features.code_mode=false",
            "features.code_mode_only=false",
            "features.multi_agent=false",
            "features.multi_agent_v2=false",
            "features.apply_patch_freeform=false",
            "check_for_update_on_startup=false",
            "cli_auth_credentials_store=\"file\"",
        ] {
            cmd.args(["-c", option]);
        }
        cmd.arg("-c").arg(format!(
            "developer_instructions={}",
            toml::Value::String(instructions.into())
        ));
        if let Some(effort) = &engine.reasoning_effort {
            cmd.arg("-c").arg(format!(
                "model_reasoning_effort={}",
                toml::Value::String(effort.clone())
            ));
        }
    } else {
        cmd.envs(claude::child_env(engine, &program, key)).args([
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--no-session-persistence",
            "--restricted",
            "--strict-mcp-config",
            "--tools",
            "",
            "--system-prompt",
            instructions,
        ]);
        if let Some(effort) = &engine.reasoning_effort {
            cmd.arg("--effort").arg(effort);
        }
    }
    if !engine.model.trim().is_empty() {
        cmd.arg("--model").arg(engine.model.trim());
    }
    if is_codex {
        cmd.arg("-");
    }
    let started = std::time::Instant::now();
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("Cannot start the isolated chat. Check bubblewrap and the engine installation.")?;
    let mut stdin = child.stdin.take().context("No program input.")?;
    let stdout = child.stdout.take().context("No program output.")?;
    let write = async move {
        stdin.write_all(prompt.as_bytes()).await?;
        drop(stdin);
        Ok::<_, anyhow::Error>(())
    };
    let read = async move {
        const LIMIT: u64 = 4 * 1024 * 1024;
        let mut buf = Vec::new();
        stdout.take(LIMIT + 1).read_to_end(&mut buf).await?;
        ensure!(
            buf.len() as u64 <= LIMIT,
            "The engine response was too large."
        );
        Ok::<_, anyhow::Error>(buf)
    };
    let (_, bytes) = tokio::try_join!(write, read).context("The chat program did not finish.")?;
    let ok = child
        .wait()
        .await
        .context("The chat program stopped.")?
        .success();
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let output = String::from_utf8_lossy(&bytes);
    let (end, mut usage) = if is_codex {
        let mut stream = codex::Stream::for_eval();
        for line in output.lines() {
            stream.feed(line);
        }
        stream.finish();
        ensure!(!stream.used_tools, "KuruCho cannot run project tools.");
        (stream.end(ok, ""), stream.usage.unwrap_or_default())
    } else {
        let mut stream = claude::Stream::default();
        for line in output.lines() {
            stream.feed(line);
        }
        stream.finish();
        ensure!(!stream.used_tools, "KuruCho cannot run project tools.");
        // The result already includes the individual assistant events.
        let usage = stream.result.as_ref()
            .map(|r| claude::claude_usage(&r["usage"], kk_llm::UsageScope::Turn))
            .unwrap_or_default();
        (stream.end(ok, ""), usage)
    };
    usage.elapsed_ms = elapsed_ms;
    match end {
        claude::End::Done(text) if ok => Ok((text, usage)),
        claude::End::UsageLimit(_) => bail!("This account reached its usage limit."),
        claude::End::Auth(_) => bail!("Sign in again in Settings → Engines."),
        _ => bail!("The chat program could not finish. Check its version and sign-in in Settings → Engines."),
    }
}

/// Messages pushed to connected UIs.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "live", rename_all = "snake_case")]
pub enum Live {
    /// Notify connected tabs only after the reply has passed the final gate.
    Reply {
        nonce: String,
        standing: bool,
        #[serde(skip)]
        admin: Option<String>,
    },
    /// A persisted event.
    Event {
        event: Box<Event>,
    },
    /// A streamed fragment of an assistant turn (not persisted).
    /// `waiting` (request sent, prompt being processed) or `generating`.
    Phase {
        agent_id: String,
        phase: String,
    },
    Delta {
        agent_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
    },
    /// Progress output from an environment (VM creation, provisioning…).
    EnvLog {
        name: String,
        line: String,
    },
    EngineActivity {
        id: String,
        busy: u32,
    },
    EngineHealth {
        health: Vec<EngineHealth>,
    },
    /// Progress of an eval run.
    Eval {
        report: Box<kk_core::eval::EvalReport>,
    },
    EvalFailed,
    Lock {
        locked: bool,
    },
    WorkspacesChanged,
    /// Invalidate cached settings for this workspace only.
    SettingsChanged,
    /// No engine names or credentials. Each caller reloads their own catalog.
    EnginesChanged,
    /// No names or contents, just a request to refresh the shared library.
    SkillsChanged,
    /// VM check progress (`line`) or its outcome (`result`).
    VmCheck {
        running: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        line: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        result: Option<Box<kk_env::vmcheck::VmCheck>>,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveMsg {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(flatten)]
    pub body: Live,
}

/// Prompt profile names: lowercase letters, digits and dashes.
pub fn valid_profile_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 40
        && n.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Ledger helpers for the server (the tool module is private).
pub fn tools_ledger_kind(s: &str) -> anyhow::Result<kk_core::LedgerKind> {
    tools::ledger::kind_of(s)
}

pub fn ledger_upsert(
    ws: &Workspace,
    e: kk_core::LedgerItem,
) -> anyhow::Result<kk_core::LedgerItem> {
    tools::ledger::upsert(ws, e)
}
