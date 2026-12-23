//! Account allowance is separate from the token totals in workspace event logs.
//! Ask Codex itself over stdio. Never read its credential file or start a turn.
use crate::{
    agent::{exit_cancelled, exit_paused, Abort},
    codex,
    workspace::RunCtl,
    Workspace,
};
use kk_core::*;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    net::IpAddr,
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::Mutex,
};

const UNAVAILABLE: &str = "unavailable";
const TTL: u64 = 60;

#[derive(Clone, Serialize)]
pub struct Snapshot {
    pub status: &'static str,
    pub checked_at: i64,
    pub limits: Vec<Bucket>,
    pub credits: Option<Credits>,
    pub reset_credits: Option<u64>,
    #[serde(skip)]
    ordinary_usage_allowed: Option<bool>,
}

#[derive(Clone, Serialize)]
pub struct Credits {
    balance: Option<String>,
    unlimited: bool,
    has_credits: bool,
}

#[derive(Clone, Serialize)]
pub struct Bucket {
    label: String,
    main: bool,
    blocked: bool,
    windows: Vec<Window>,
}

#[derive(Clone, Serialize)]
struct Window {
    remaining: u8,
    minutes: Option<u64>,
    reset: Option<i64>,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Snapshot {
    pub fn empty(status: &'static str) -> Self {
        Self {
            status,
            checked_at: now(),
            limits: vec![],
            credits: None,
            reset_credits: None,
            ordinary_usage_allowed: None,
        }
    }

    fn main(&self) -> Option<&Bucket> {
        self.limits.iter().find(|b| b.main)
    }

    fn expired(&self) -> bool {
        let time = now();
        self.limits
            .iter()
            .flat_map(|b| &b.windows)
            .any(|w| w.reset.is_some_and(|t| t <= time))
    }
}

fn window(v: &Value) -> Option<Window> {
    let used = v["usedPercent"].as_u64()?;
    Some(Window {
        remaining: 100u8.saturating_sub(used.min(100) as u8),
        minutes: v["windowDurationMins"].as_u64().filter(|n| *n > 0),
        reset: v["resetsAt"]
            .as_i64()
            .filter(|t| *t > 0 && chrono::DateTime::from_timestamp(*t, 0).is_some()),
    })
}

fn bucket(id: &str, v: &Value, main: bool) -> Bucket {
    let label = if main {
        "ChatGPT".to_string()
    } else {
        v["limitName"]
            .as_str()
            .unwrap_or(id)
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || " -._".contains(*c))
            .take(60)
            .collect()
    };
    Bucket {
        label,
        main,
        blocked: v["rateLimitReachedType"].is_string() || v["spendControlReached"] == true,
        windows: ["primary", "secondary"]
            .iter()
            .filter_map(|key| window(&v[*key]))
            .collect(),
    }
}

fn parse(v: &Value) -> Snapshot {
    let mut out = Snapshot::empty("ok");
    let legacy = &v["rateLimits"];
    let by_id = v["rateLimitsByLimitId"].as_object();
    // The legacy result mirrors the main bucket. Never add it twice or
    // let a separate model allowance block ordinary Codex work.
    let id = legacy["limitId"].as_str().unwrap_or("codex");
    let main = by_id
        .and_then(|m| m.get("codex").or_else(|| m.get(id)))
        .filter(|m| m.is_object())
        .unwrap_or(legacy);
    out.ordinary_usage_allowed = v["ordinaryUsageAllowed"].as_bool();
    if main.is_object() {
        let mut plan = bucket(id, main, true);
        plan.blocked |= out.ordinary_usage_allowed == Some(false);
        out.limits.push(plan);
    }
    if let Some(map) = by_id {
        for (key, value) in map.iter().take(32) {
            if key != "codex" && key != id && value.is_object() {
                out.limits.push(bucket(key, value, false));
            }
        }
    }
    out.limits.retain(|b| !b.windows.is_empty() || b.blocked);
    let c = if main["credits"].is_object() {
        &main["credits"]
    } else {
        &legacy["credits"]
    };
    if let (Some(unlimited), Some(has_credits)) =
        (c["unlimited"].as_bool(), c["hasCredits"].as_bool())
    {
        let balance = c["balance"]
            .as_str()
            .filter(|s| {
                s.len() <= 32
                    && s.chars().all(|ch| ch.is_ascii_digit() || ch == '.')
                    && s.parse::<f64>().is_ok()
            })
            .map(str::to_string);
        out.credits = Some(Credits {
            balance,
            unlimited,
            has_credits,
        });
    }
    out.reset_credits = v["rateLimitResetCredits"]["availableCount"].as_u64();
    if out.limits.is_empty() && out.credits.is_none() && out.reset_credits.is_none() {
        out.status = UNAVAILABLE;
    }
    out
}

async fn send(input: &mut tokio::process::ChildStdin, v: Value) -> anyhow::Result<()> {
    input.write_all(format!("{v}\n").as_bytes()).await?;
    Ok(())
}

// Ignore unsolicited notifications. Cap the total output of a probe, including
// malformed lines. Neither server errors nor account details cross the API.
async fn response(
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
    id: u64,
) -> anyhow::Result<Value> {
    loop {
        let mut line = String::new();
        anyhow::ensure!(reader.read_line(&mut line).await? > 0, "Codex disconnected");
        let mut reply: Value = serde_json::from_str(&line)?;
        if reply["id"] == id && reply.get("method").is_none() {
            anyhow::ensure!(reply["result"].is_object(), "No Codex result");
            return Ok(reply["result"].take());
        }
    }
}

async fn probe(home: &Path, engine: &EngineConfig) -> anyhow::Result<Snapshot> {
    let mut cmd = tokio::process::Command::from(codex::plain_command(home, engine)?);
    let mut child = cmd
        .args([
            "app-server",
            "--listen",
            "stdio://",
            "-c",
            "check_for_update_on_startup=false",
            "-c",
            "cli_auth_credentials_store=\"file\"",
            "-c",
            "analytics.enabled=false",
        ])
        .current_dir(codex::config_dir(home))
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child.stdin.take().expect("piped input");
    let mut reader = BufReader::new(child.stdout.take().expect("piped output").take(1024 * 1024));
    send(&mut input, json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"kodokuru","version":env!("CARGO_PKG_VERSION")}}})).await?;
    response(&mut reader, 1).await?;
    send(&mut input, json!({"method":"initialized","params":{}})).await?;
    send(
        &mut input,
        json!({"id":2,"method":"account/read","params":{"refreshToken":false}}),
    )
    .await?;
    let account = response(&mut reader, 2).await?;
    let result = match account["account"]["type"].as_str() {
        Some("chatgpt") => {
            send(&mut input, json!({"id":3,"method":"account/rateLimits/read","params":{"excludeResetCreditDetails":true}})).await?;
            parse(&response(&mut reader, 3).await?)
        }
        Some("apiKey") => Snapshot::empty("api_key"),
        _ if account.get("account").is_some_and(Value::is_null) => Snapshot::empty("signed_out"),
        _ => Snapshot::empty(UNAVAILABLE),
    };
    drop(input);
    let _ = tokio::time::timeout(Duration::from_millis(500), child.wait()).await;
    Ok(result)
}

/// One signed-in account per home. Coalesce simultaneous checks from browser
/// tabs and agents. Keep only the sanitised result in memory.
#[derive(Default)]
pub struct Meter(Mutex<Option<(String, Instant, Snapshot)>>);

impl Meter {
    pub async fn clear(&self) {
        *self.0.lock().await = None;
    }

    pub async fn read(&self, home: &Path, engine: &EngineConfig, refresh: bool) -> Snapshot {
        if engine.backend != EngineBackend::Codex || !engine.api_key.is_empty() {
            return Snapshot::empty("api_key");
        }
        let mut guard = self.0.lock().await;
        if let Some((command, at, result)) = guard.as_ref() {
            let age = at.elapsed().as_secs();
            if command == &engine.command
                && !result.expired()
                && (age < 5 || (!refresh && age < TTL))
            {
                return result.clone();
            }
        }
        let result = if codex::program(engine, home).is_err() {
            Snapshot::empty("missing")
        } else {
            tokio::time::timeout(Duration::from_secs(12), probe(home, engine))
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_else(|| Snapshot::empty(UNAVAILABLE))
        };
        *guard = Some((engine.command.clone(), Instant::now(), result.clone()));
        result
    }
}

/// Only a configured local chat server can receive a fallback. Do not
/// trust the cost label by itself. No external DNS or URL credentials.
pub fn local_target(ws: &Workspace, engine: &EngineConfig) -> bool {
    if engine.kind != EngineKind::Chat
        || engine.backend != EngineBackend::Openai
        || engine.cost != "local"
        || ws.owned_by_member()
        || (!ws.is_standing() && !ws.settings().engine_allowed(engine))
    {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(&engine.base_url) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    let host = url.host_str().unwrap_or("").trim_matches(['[', ']']);
    host == "localhost"
        || match host.parse::<IpAddr>() {
            Ok(IpAddr::V4(a)) => a.is_loopback() || a.is_private(),
            Ok(IpAddr::V6(a)) => a.is_loopback() || a.is_unique_local(),
            Err(_) => false,
        }
}

pub fn approval(ws: &Workspace, engine: &EngineConfig) -> String {
    let input = format!(
        "{}\n{}\n{}\n{}\n{}",
        ws.rt.home.machine.machine_id,
        ws.id(),
        engine.id,
        engine.base_url,
        engine.model
    );
    format!("{:x}", Sha256::digest(input.as_bytes()))
}

// Dispatch once per new run, before starting a session or taking a slot.
// Never interrupt a tool, replay a partly completed run or change the
// workspace's permanent engine choice.
pub(crate) async fn before_run(
    ws: &Workspace,
    agent: &AgentInfo,
    ctl: &RunCtl,
    engine: EngineConfig,
) -> Result<EngineConfig, Abort> {
    let Some(guard) = ws.manifest().usage_guard else {
        return Ok(engine);
    };
    if ws.owned_by_member() {
        return Ok(engine);
    }
    let started = Instant::now();
    let mut waiting = false;
    loop {
        let snapshot = tokio::select! {
            _ = ctl.cancel.cancelled() => return exit_cancelled(),
            s = ws.rt.usage.read(&ws.rt.home.root, &engine, true) => s,
        };
        if ctl.cancel.is_cancelled() || !ws.armed_here() {
            return exit_cancelled();
        }
        let settings = ws.settings();
        if ws.manifest().usage_guard.as_ref() != Some(&guard)
            || settings.confined
            || !settings.engine_allowed(&engine)
            || !ws.rt.engine(&engine.id).await.is_some_and(|e| {
                e.backend == EngineBackend::Codex
                    && e.api_key.is_empty()
                    && e.command == engine.command
            })
        {
            return exit_paused(
                "Engine settings changed. Review Engine usage before you continue.".into(),
            );
        }
        let Some(main) = snapshot.main() else {
            return exit_paused(
                "Could not check the ChatGPT allowance. Check Engine usage before you continue."
                    .into(),
            );
        };
        if main
            .windows
            .iter()
            .any(|w| w.reset.is_some_and(|t| t <= now()))
        {
            return exit_paused(
                "The ChatGPT reading is out of date. Refresh Engine usage before you continue."
                    .into(),
            );
        }
        let remaining = main.windows.iter().map(|w| w.remaining).min();
        if !main.blocked && remaining.is_some_and(|n| n >= 5) {
            if waiting {
                // A reset time and a new percentage alone do not confirm
                // that the provider permits ordinary usage again.
                if snapshot.ordinary_usage_allowed != Some(true) {
                    return exit_paused(
                        "Codex did not confirm the reset. Refresh Engine usage before you continue.".into(),
                    );
                }
                ws.set_run_state(&agent.id, RunState::Running);
                ws.notice(
                    Some(&agent.id),
                    "info",
                    "ChatGPT allowance is available again. Resuming work.",
                );
            }
            return Ok(engine);
        }
        let reason = if main.blocked {
            "ChatGPT reports a usage limit."
        } else {
            "Less than 5% of the ChatGPT allowance remains."
        };
        match guard.action {
            UsageAction::Pause => return exit_paused(reason.into()),
            UsageAction::Local => {
                let Some(mut target) = ws
                    .rt
                    .engine(&guard.fallback)
                    .await
                    .filter(|e| local_target(ws, e) && approval(ws, e) == guard.approval)
                else {
                    return exit_paused(format!(
                        "{reason} Review the local engine in Engine usage."
                    ));
                };
                target.local_fallback = true;
                ws.notice(
                    Some(&agent.id),
                    "warn",
                    format!("{reason} Using {} for this run.", target.id),
                );
                return Ok(target.with_thinking(&settings));
            }
            UsageAction::Wait => {
                let at = main
                    .windows
                    .iter()
                    .filter(|w| w.remaining < 5)
                    .filter_map(|w| w.reset)
                    .max();
                let Some(at) = at.filter(|at| *at > now()) else {
                    return exit_paused(format!("{reason} No future reset time is available."));
                };
                let secs = (at - now()).max(1) as u64;
                let limit = u64::from(settings.engine_wait_minutes) * 60;
                if limit > 0 && started.elapsed().as_secs().saturating_add(secs) > limit {
                    return exit_paused(format!(
                        "{reason} The reset is beyond the workspace wait limit."
                    ));
                }
                if !waiting {
                    let when = chrono::DateTime::from_timestamp(at, 0).unwrap();
                    let msg = format!(
                        "{reason} Waiting for a new reading at {}.",
                        when.format("%a %H:%M UTC")
                    );
                    ws.notice(Some(&agent.id), "warn", msg.clone());
                    ws.set_run_state(
                        &agent.id,
                        RunState::WaitingEngine {
                            engine: engine.id.clone(),
                            reason: msg,
                            queued: false,
                        },
                    );
                    waiting = true;
                }
                tokio::select! {
                    _ = ctl.cancel.cancelled() => return exit_cancelled(),
                    _ = tokio::time::sleep(Duration::from_secs(secs.clamp(5, TTL))) => {}
                }
            }
        }
    }
}
