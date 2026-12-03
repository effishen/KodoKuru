//! The agent loop.
//!
//! One run = repeatedly: rebuild history from the event log → call the
//! engine (streaming) → execute tool calls → repeat, until the agent gives a
//! final reply that survives KodoKuru's checks:
//!
//! - **new input**: messages that arrived during the run are answered first;
//! - **checklist nudge**: open checklist items must be finished or removed;
//! - **verification** (workspace setting): the model's own completion check,
//!   or an independent reviewer helper that inspects the result with a fresh
//!   context and look-and-run tools only.
//!
//! The same loop runs helpers: a `delegate` call creates a helper, runs this
//! loop for it inline and returns its final reply as the tool result.
//! Several delegations in one reply run in parallel. Runs survive engine
//! outages (wait and retry), restarts (resume from the log) and context
//! limits (compaction).

use anyhow::{anyhow, Context, Result};
use kk_core::*;
use kk_llm::{ChatMessage, ChatRequest, ChatResponse, LlmError, StreamEvent};
use std::sync::Arc;
use std::time::Duration;

use crate::context;
use crate::prompt;
use crate::tools::{self, Tool, ToolCtx};
use futures::StreamExt;
use std::collections::BTreeSet;
use crate::workspace::{RunCtl, StopReason, Workspace};
use crate::Live;

const MAX_TOOL_OUTPUT: usize = 60_000;
const MAX_CHECKLIST_NUDGES: u32 = 1;
const MAX_SELF_CHECKS: u32 = 2;
const MAX_REVIEWS: u32 = 2;

enum Exit {
    Cancelled,
    Paused(String),
    Locked,
}

#[derive(Debug)]
enum Abort {
    Exit(ExitKind),
    Fail(anyhow::Error),
}

#[derive(Debug)]
enum ExitKind {
    Cancelled,
    Locked,
    Paused(String),
}

impl From<anyhow::Error> for Abort {
    fn from(e: anyhow::Error) -> Self {
        Abort::Fail(e)
    }
}

pub async fn run(ws: Arc<Workspace>, agent_id: String, ctl: RunCtl) {
    let result = run_inner(&ws, &agent_id, &ctl).await;
    match result {
        Ok(()) => {}
        Err(Abort::Exit(ExitKind::Cancelled)) => match ctl.stop_reason() {
            StopReason::User => {
                ws.set_run_state(&agent_id, RunState::Stopped);
                ws.notice(Some(&agent_id), "info", "Stopped by the user.");
            }
            StopReason::Lock => ws.set_run_state(&agent_id, RunState::Locked),
            // Leave the state as it was so the run resumes next start.
            StopReason::Shutdown | StopReason::None => {}
        },
        Err(Abort::Exit(ExitKind::Locked)) => ws.set_run_state(&agent_id, RunState::Locked),
        Err(Abort::Exit(ExitKind::Paused(reason))) => {
            ws.notice(Some(&agent_id), "warn", format!("Paused: {reason}. Send a message to continue."));
            ws.set_run_state(&agent_id, RunState::Paused { reason });
        }
        Err(Abort::Fail(e)) => {
            tracing::error!("agent {agent_id} failed: {e:#}");
            ws.notice(Some(&agent_id), "error", format!("{e:#}"));
            ws.set_run_state(&agent_id, RunState::Error { message: format!("{e:#}") });
        }
    }
    ws.end_run(&agent_id, &ctl);
}

fn exit<T>(e: Exit) -> Result<T, Abort> {
    Err(Abort::Exit(match e {
        Exit::Cancelled => ExitKind::Cancelled,
        Exit::Paused(r) => ExitKind::Paused(r),
        Exit::Locked => ExitKind::Locked,
    }))
}

/// Seq of the agent's last final reply (assistant turn without tool calls).
fn last_final_seq(ws: &Workspace, agent_id: &str) -> Result<i64> {
    let events = ws.store().agent_events(agent_id, 0)?;
    Ok(events
        .iter()
        .rev()
        .find(|e| matches!(&e.kind, EventKind::Assistant { tool_calls, .. } if tool_calls.is_empty()))
        .map(|e| e.seq)
        .unwrap_or(0))
}

async fn run_inner(ws: &Arc<Workspace>, agent_id: &str, ctl: &RunCtl) -> Result<(), Abort> {
    let store = ws.store();
    let agent = store.agent(agent_id)?.with_context(|| format!("no agent {agent_id}"))?;
    let mut first = true;
    loop {
        if !first && !context::has_unprocessed_input(store, agent_id)? {
            // Spurious wake: nothing new to answer.
            if ws.finish_or_continue(agent_id, ctl) {
                continue;
            }
            return Ok(());
        }
        first = false;
        if ws.rt.is_locked().await {
            return exit(Exit::Locked);
        }
        ws.set_run_state(agent_id, RunState::Running);
        let inputs_after = last_final_seq(ws, agent_id)?;
        run_turns(ws, &agent, ctl, Mode::Main { inputs_after }).await?;
        ws.set_run_state(agent_id, RunState::Idle);
        if !ws.finish_or_continue(agent_id, ctl) {
            return Ok(());
        }
    }
}

/// Run a helper to completion and return its final reply.
pub async fn run_helper(ws: &Arc<Workspace>, helper: &AgentInfo, ctl: &RunCtl, only: Option<&'static [&'static str]>) -> Result<String> {
    ws.set_run_state(&helper.id, RunState::Running);
    // Boxed: run_turns -> review -> run_helper -> run_turns recurses.
    let r = Box::pin(run_turns(ws, helper, ctl, Mode::Helper { only })).await;
    match r {
        Ok(text) => {
            ws.set_run_state(&helper.id, RunState::Idle);
            Ok(text)
        }
        Err(Abort::Exit(ExitKind::Cancelled)) => {
            ws.set_run_state(&helper.id, RunState::Stopped);
            Err(anyhow!("the helper was stopped"))
        }
        Err(Abort::Exit(ExitKind::Locked)) => Err(anyhow!("KodoKuru was locked")),
        Err(Abort::Exit(ExitKind::Paused(reason))) => {
            ws.set_run_state(&helper.id, RunState::Paused { reason: reason.clone() });
            Err(anyhow!("the helper stopped early: {reason}"))
        }
        Err(Abort::Fail(e)) => {
            ws.set_run_state(&helper.id, RunState::Error { message: format!("{e:#}") });
            Err(e)
        }
    }
}

#[derive(Clone, Copy)]
enum Mode {
    /// The workspace's agent. `inputs_after`: seq of its previous final reply.
    Main { inputs_after: i64 },
    /// A helper, optionally limited to some tool names.
    Helper { only: Option<&'static [&'static str]> },
}

/// Tool groups unlocked for an agent: its base set plus the groups of
/// preloaded skills and of every skill it has loaded.
fn unlocked_groups(ws: &Workspace, agent: &AgentInfo, preloaded: &[Skill]) -> Result<BTreeSet<String>> {
    let base = if agent.is_main() { tools::MAIN_BASE } else { tools::HELPER_BASE };
    let mut g: BTreeSet<String> = base.iter().map(|s| s.to_string()).collect();
    for s in preloaded {
        g.extend(s.tools.iter().cloned());
    }
    let loaded: BTreeSet<String> = ws
        .store()
        .agent_events(&agent.id, 0)?
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::SkillLoaded { skill } => Some(skill),
            _ => None,
        })
        .collect();
    for name in loaded {
        if let Some(s) = ws.skills()?.into_iter().find(|s| s.name == name) {
            g.extend(s.tools);
        }
    }
    if !agent.is_main() {
        g.remove("delegate");
    }
    Ok(g)
}

/// Run model/tool turns until a final reply is accepted. Returns its text.
async fn run_turns(ws: &Arc<Workspace>, agent: &AgentInfo, ctl: &RunCtl, mode: Mode) -> Result<String, Abort> {
    let store = ws.store();
    let rt = &ws.rt;
    let settings = ws.settings();
    let engine = rt.chat_engine(&settings, agent.engine.as_deref()).await?;
    let key = rt.resolve_key(&engine.api_key).await?;
    let tctx = ToolCtx { ws: ws.clone(), agent: agent.clone(), cancel: ctl.cancel.clone(), ctl: ctl.clone() };
    let text_mode = engine.tool_call_mode == ToolCallMode::Text;
    let envs = ws.env_recipes().unwrap_or_default();
    let manifest = ws.manifest();
    let catalog = ws.skills().unwrap_or_default();
    let preload_names: Vec<String> = match mode {
        Mode::Main { .. } => manifest.preload.clone(),
        Mode::Helper { .. } => agent.skill.iter().cloned().collect(),
    };
    let mut preloaded = Vec::new();
    for n in &preload_names {
        match ws.find_skill(n)? {
            Some(s) => preloaded.push(s),
            None => ws.notice(Some(&agent.id), "warn", format!("Skill `{n}` is missing; continuing without it.")),
        }
    }
    // Preloaded skills are in use for this run: record them for usage stats.
    for s in &preloaded {
        ws.emit(Some(&agent.id), EventKind::SkillLoaded { skill: s.name.clone() })?;
    }
    let only = match mode {
        Mode::Helper { only } => only,
        Mode::Main { .. } => None,
    };
    let ctx_window = engine.context_window.max(2048) as usize;
    let max_out = (engine.max_output_tokens as usize).min(ctx_window / 2).max(256);
    let budget = (ctx_window - max_out) * 85 / 100;

    let mut steps = 0u32;
    let mut nudges = 0u32;
    let mut checks = 0u32;
    let mut reviews = 0u32;
    let mut empty_replies = 0u32;
    let mut did_work = false;
    let mut compacted_for_overflow = false;

    loop {
        if ctl.cancel.is_cancelled() {
            return exit(Exit::Cancelled);
        }
        let groups = unlocked_groups(ws, agent, &preloaded)?;
        let tools = tools::available(&tctx, &groups, only).await;
        let system = prompt::system_prompt(&prompt::PromptInput {
            manifest: &manifest,
            agent,
            envs: &envs,
            default_env: settings.default_environment.as_deref(),
            catalog: &catalog,
            preloaded: &preloaded,
            tool_text: text_mode.then(|| tools::text_instructions(&tools)),
        });
        let specs = if text_mode { vec![] } else { tools::specs(&tools) };
        let tools_chars = serde_json::to_string(&specs).map(|s| s.len()).unwrap_or(0);

        let agents = ws.agents()?;
        let hist = context::load(store, &agent.id)?;
        let msgs = context::to_messages(&hist, &agents, text_mode);
        if context::approx_tokens(&msgs, &system, tools_chars) > budget {
            compact(ws, agent, &engine, key.as_deref(), ctl).await?;
            continue;
        }
        let mut messages = Vec::with_capacity(msgs.len() + 1);
        messages.push(ChatMessage::system(system.clone()));
        messages.extend(msgs);
        let req = ChatRequest {
            messages,
            tools: specs.clone(),
            max_tokens: Some(max_out as u32),
            temperature: None,
            reasoning_effort: None,
            json_mode: false,
        };
        let resp = match call_llm(ws, &agent.id, &engine, key.as_deref(), &req, ctl, true).await {
            Ok(r) => r,
            Err(Abort::Fail(e)) if e.downcast_ref::<Overflow>().is_some() && !compacted_for_overflow => {
                compacted_for_overflow = true;
                ws.notice(Some(&agent.id), "info", "The engine reported the context is too long; compacting.");
                compact(ws, agent, &engine, key.as_deref(), ctl).await?;
                continue;
            }
            Err(e) => return Err(e),
        };
        compacted_for_overflow = false;
        ws.emit(
            Some(&agent.id),
            EventKind::Assistant {
                content: resp.content.clone(),
                reasoning: resp.reasoning.clone(),
                tool_calls: resp.tool_calls.clone(),
                usage: resp.usage.clone(),
                engine: engine.id.clone(),
            },
        )?;

        if !resp.tool_calls.is_empty() {
            did_work = true;
            execute_calls(ws, &tctx, &tools, &resp.tool_calls, settings.max_parallel_helpers.max(1) as usize).await?;
            steps += 1;
            if steps >= settings.max_steps_per_run {
                return exit(Exit::Paused(format!("reached the limit of {} tool steps in one run", settings.max_steps_per_run)));
            }
            continue;
        }

        // ---- candidate final reply
        if resp.content.trim().is_empty() {
            empty_replies += 1;
            if empty_replies <= 2 {
                harness(ws, &agent.id, "Your last reply was empty. Continue the task, or give your final report.")?;
                continue;
            }
        }
        if matches!(mode, Mode::Main { .. }) && context::has_unprocessed_input(store, &agent.id)? {
            // Messages arrived while we were working: answer them too.
            ctl.again.store(false, std::sync::atomic::Ordering::SeqCst);
            continue;
        }
        let open: Vec<ChecklistItem> = open_items(&store.checklist(&agent.id)?).into_iter().cloned().collect();
        if !open.is_empty() && nudges < MAX_CHECKLIST_NUDGES {
            nudges += 1;
            let list = open.iter().map(|i| format!("- {}", i.content)).collect::<Vec<_>>().join("\n");
            harness(
                ws,
                &agent.id,
                &format!(
                    "Your checklist still has {} open item(s):\n{list}\nContinue with the next one. If an item is no longer needed, update the checklist (mark items completed only when verified). Then give your final report.",
                    open.len()
                ),
            )?;
            continue;
        }
        if let Mode::Main { inputs_after } = mode {
            if did_work {
                match settings.verification {
                    Verification::Off => {}
                    Verification::SelfCheck if checks < MAX_SELF_CHECKS => {
                        checks += 1;
                        if let Verdict::Continue { unmet, next } =
                            self_check(ws, agent, &engine, key.as_deref(), &system, &specs, text_mode, ctl).await?
                        {
                            harness(
                                ws,
                                &agent.id,
                                &format!("Completion check: not finished yet.\nUnmet: {unmet}\nNext: {next}\nContinue working, then give your final report."),
                            )?;
                            continue;
                        }
                    }
                    Verification::Reviewer if reviews < MAX_REVIEWS => {
                        reviews += 1;
                        if let Some(problems) = review(ws, agent, inputs_after, &resp.content, ctl).await? {
                            harness(
                                ws,
                                &agent.id,
                                &format!(
                                    "An independent review of your work found problems:\n{problems}\nCheck each one against the workspace. Fix the real ones; if a finding is wrong, say why in your report. Then give your final report."
                                ),
                            )?;
                            continue;
                        }
                    }
                    _ => {}
                }
            }
        }
        return Ok(resp.content);
    }
}

/// Execute one assistant turn's tool calls. Ordinary calls run in order;
/// `delegate` calls run in parallel (bounded). Results are recorded in call
/// order as soon as each prefix of calls has finished.
async fn execute_calls(ws: &Arc<Workspace>, ctx: &ToolCtx, tools: &[Arc<dyn Tool>], calls: &[ToolCall], parallel: usize) -> Result<(), Abort> {
    let n = calls.len();
    let mut results: Vec<Option<(String, bool)>> = vec![None; n];
    let mut emitted = 0usize;
    let flush = |results: &mut Vec<Option<(String, bool)>>, emitted: &mut usize| -> Result<(), Abort> {
        while *emitted < n {
            let Some((output, is_error)) = results[*emitted].take() else { break };
            let c = &calls[*emitted];
            ws.emit(Some(&ctx.agent.id), EventKind::ToolResult { call_id: c.id.clone(), name: c.name.clone(), output, is_error })?;
            *emitted += 1;
        }
        Ok(())
    };
    let is_delegate = |c: &ToolCall| c.name == tools::delegate::NAME;
    for (i, c) in calls.iter().enumerate() {
        if is_delegate(c) {
            continue;
        }
        if ctx.cancel.is_cancelled() {
            return exit(Exit::Cancelled);
        }
        results[i] = Some(execute_tool(ws, ctx, tools, c).await?);
        flush(&mut results, &mut emitted)?;
    }
    let delegated: Vec<usize> = (0..n).filter(|i| is_delegate(&calls[*i])).collect();
    if !delegated.is_empty() {
        let mut stream = futures::stream::iter(delegated)
            .map(|i| async move { (i, execute_tool(ws, ctx, tools, &calls[i]).await) })
            .buffer_unordered(parallel);
        while let Some((i, r)) = stream.next().await {
            results[i] = Some(r?);
            flush(&mut results, &mut emitted)?;
        }
    }
    Ok(())
}

fn harness(ws: &Workspace, agent_id: &str, text: &str) -> Result<()> {
    // Emitted directly (not send_message) so it doesn't re-wake this run.
    ws.emit(
        Some(agent_id),
        EventKind::Message { to: agent_id.into(), from: Sender::Harness, text: text.into(), kind: MessageKind::Harness },
    )?;
    Ok(())
}

#[derive(Debug)]
struct Overflow;
impl std::fmt::Display for Overflow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "context too long")
    }
}
impl std::error::Error for Overflow {}

/// Call the engine, waiting for a free slot and retrying while it is
/// offline. Streams deltas to the UI when `stream_ui` is set.
async fn call_llm(
    ws: &Arc<Workspace>,
    agent_id: &str,
    engine: &EngineConfig,
    key: Option<&str>,
    req: &ChatRequest,
    ctl: &RunCtl,
    stream_ui: bool,
) -> Result<ChatResponse, Abort> {
    let rt = ws.rt.clone();
    let mut backoff = Duration::from_secs(3);
    loop {
        let sem = rt.slot(engine);
        let permit = match sem.clone().try_acquire_owned() {
            Ok(p) => p,
            Err(_) => {
                ws.set_run_state(agent_id, RunState::WaitingEngine { engine: engine.id.clone(), reason: "busy with another agent".into() });
                tokio::select! {
                    p = sem.acquire_owned() => p.map_err(|e| anyhow!("{e}"))?,
                    _ = ctl.cancel.cancelled() => return exit(Exit::Cancelled),
                }
            }
        };
        ws.set_run_state(agent_id, RunState::Running);
        let wid = ws.id().to_string();
        let aid = agent_id.to_string();
        let rt2 = rt.clone();
        let mut on_event = move |ev: StreamEvent| {
            if !stream_ui {
                return;
            }
            let (text, reasoning) = match ev {
                StreamEvent::Text(t) => (Some(t), None),
                StreamEvent::Reasoning(r) => (None, Some(r)),
            };
            rt2.publish(Some(&wid), Live::Delta { agent_id: aid.clone(), text, reasoning });
        };
        let r = rt.client.chat(engine, key, req, &mut on_event, &ctl.cancel).await;
        drop(permit);
        match r {
            Ok(resp) => return Ok(resp),
            Err(LlmError::Cancelled) => return exit(Exit::Cancelled),
            Err(LlmError::Unreachable(msg)) => {
                tracing::warn!("engine {} unreachable: {msg}", engine.id);
                ws.set_run_state(agent_id, RunState::WaitingEngine { engine: engine.id.clone(), reason: kk_llm::truncate(&msg, 200) });
                tokio::select! {
                    _ = tokio::time::sleep(backoff) => {}
                    _ = ctl.cancel.cancelled() => return exit(Exit::Cancelled),
                }
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
            Err(LlmError::ContextTooLong(_)) => return Err(Abort::Fail(anyhow::Error::new(Overflow))),
            Err(LlmError::Rejected(code, body)) => {
                return Err(Abort::Fail(anyhow!("engine {} rejected the request (HTTP {code}): {body}", engine.id)))
            }
        }
    }
}

async fn execute_tool(ws: &Arc<Workspace>, ctx: &ToolCtx, tools: &[Arc<dyn Tool>], call: &ToolCall) -> Result<(String, bool), Abort> {
    let Some(tool) = tools.iter().find(|t| t.name() == call.name) else {
        let names = tools.iter().map(|t| t.name()).collect::<Vec<_>>().join(", ");
        return Ok((format!("Unknown tool `{}`. Available tools: {names}", call.name), true));
    };
    let mut args = match tools::parse_args(call) {
        Ok(a) => a,
        Err(e) => return Ok((e, true)),
    };
    // What the user said or changed on the approval card, for the agent.
    let mut preface = String::new();
    if let Some(summary) = tool.approval(ctx, &args).await {
        match ws.request_approval(&ctx.agent.id, call, summary, tool.editable(), &ctx.cancel).await {
            Ok(a) if a.approved => {
                if let Some(edited) = a.edited {
                    if edited != args {
                        preface.push_str(&format!(
                            "The user edited the arguments before approving. What was actually done uses: {edited}\n"
                        ));
                    }
                    args = edited;
                }
                if !a.note.trim().is_empty() {
                    preface.push_str(&format!("Note from the user on approval: {}\n", a.note.trim()));
                }
            }
            Ok(a) => {
                let note = if a.note.is_empty() { String::new() } else { format!(" Note from the user: {}", a.note) };
                return Ok((
                    format!("The user denied this action.{note} Do not retry it unchanged; adjust your plan or ask the user."),
                    true,
                ));
            }
            Err(_) => return exit(Exit::Cancelled),
        }
    }
    let fut = tool.run(ctx, args);
    let r = tokio::select! {
        r = fut => r,
        _ = ctx.cancel.cancelled() => return exit(Exit::Cancelled),
    };
    Ok(match r {
        Ok(out) => (cap(&format!("{preface}{out}")), false),
        Err(e) => (cap(&format!("{preface}Error: {e:#}")), true),
    })
}

fn cap(s: &str) -> String {
    if s.len() <= MAX_TOOL_OUTPUT {
        return s.to_string();
    }
    kk_env::cap_output(s.as_bytes(), MAX_TOOL_OUTPUT)
}

enum Verdict {
    Complete,
    Continue { unmet: String, next: String },
    NeedsInput,
    Unknown,
}

#[allow(clippy::too_many_arguments)]
async fn self_check(
    ws: &Arc<Workspace>,
    agent: &AgentInfo,
    engine: &EngineConfig,
    key: Option<&str>,
    system: &str,
    specs: &[kk_llm::ToolSpec],
    text_mode: bool,
    ctl: &RunCtl,
) -> Result<Verdict, Abort> {
    let agents = ws.agents()?;
    let hist = context::load(ws.store(), &agent.id)?;
    let mut messages = vec![ChatMessage::system(system.to_string())];
    messages.extend(context::to_messages(&hist, &agents, text_mode));
    messages.push(ChatMessage::user(prompt::COMPLETION_CHECK));
    let req = ChatRequest {
        messages,
        tools: specs.to_vec(),
        max_tokens: Some(1024),
        temperature: Some(0.0),
        reasoning_effort: None,
        json_mode: false,
    };
    let resp = match call_llm(ws, &agent.id, engine, key, &req, ctl, false).await {
        Ok(r) => r,
        Err(Abort::Fail(e)) if e.downcast_ref::<Overflow>().is_some() => return Ok(Verdict::Unknown),
        Err(e) => return Err(e),
    };
    let v = parse_verdict(&resp);
    let label = match &v {
        Verdict::Complete => "COMPLETE".to_string(),
        Verdict::NeedsInput => "NEEDS_INPUT".to_string(),
        Verdict::Unknown => "unclear (accepted)".to_string(),
        Verdict::Continue { unmet, .. } => format!("CONTINUE — {unmet}"),
    };
    let _ = ws.emit(Some(&agent.id), EventKind::Notice { level: "check".into(), text: format!("Completion check: {label}"), link: None });
    Ok(v)
}

fn parse_verdict(resp: &ChatResponse) -> Verdict {
    if !resp.tool_calls.is_empty() {
        return Verdict::Continue { unmet: "the agent wants to keep working".into(), next: "continue with the planned tool calls".into() };
    }
    let text = resp.content.trim();
    let json = text.find('{').and_then(|a| text.rfind('}').map(|b| &text[a..=b]));
    if let Some(v) = json.and_then(kk_llm::repair_json).and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()) {
        let status = v["status"].as_str().unwrap_or("").to_ascii_uppercase();
        let field = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
        return match status.as_str() {
            "COMPLETE" => Verdict::Complete,
            "NEEDS_INPUT" => Verdict::NeedsInput,
            "CONTINUE" => {
                let unmet = field("unmet_requirement");
                let next = field("next_action");
                if unmet.is_empty() && next.is_empty() {
                    Verdict::Complete
                } else {
                    Verdict::Continue { unmet, next }
                }
            }
            _ => Verdict::Unknown,
        };
    }
    let up = text.to_ascii_uppercase();
    if up.contains("NEEDS_INPUT") {
        Verdict::NeedsInput
    } else if up.contains("CONTINUE") && !up.contains("COMPLETE") {
        Verdict::Continue { unmet: kk_llm::truncate(text, 300), next: "address the unmet requirement".into() }
    } else {
        Verdict::Unknown
    }
}

/// Summarise older history so the conversation fits the context window.
async fn compact(ws: &Arc<Workspace>, agent: &AgentInfo, engine: &EngineConfig, key: Option<&str>, ctl: &RunCtl) -> Result<(), Abort> {
    let hist = context::load(ws.store(), &agent.id)?;
    let ctx_chars = engine.context_window as usize * 7 / 2;
    let cut = context::choose_cut(&hist.events, ctx_chars / 4).filter(|c| *c > 0);
    let Some(cut) = cut else {
        return Err(Abort::Fail(anyhow!("the conversation cannot be compacted further (a single message is larger than the context window)")));
    };
    ws.notice(Some(&agent.id), "info", "Compacting older context into a summary…");
    let agents = ws.agents()?;
    let mut transcript = context::render_plain(&hist.events[..cut], &agents, 2000);
    let room = ctx_chars * 55 / 100;
    if transcript.len() > room {
        let mut start = transcript.len() - room;
        while !transcript.is_char_boundary(start) {
            start += 1;
        }
        transcript = format!("[… earliest part omitted …]\n{}", &transcript[start..]);
    }
    let mut user = String::new();
    if let Some(s) = &hist.summary {
        user.push_str(&format!("## Earlier summary\n{s}\n\n"));
    }
    user.push_str(&format!("## Conversation to summarise\n{transcript}\n\n{}", prompt::COMPACTION));
    let req = ChatRequest {
        messages: vec![
            ChatMessage::system(format!(
                "You maintain the working memory of {}, an agent in KodoKuru. You write precise, complete summaries.",
                agent.name
            )),
            ChatMessage::user(user),
        ],
        tools: vec![],
        max_tokens: Some(engine.max_output_tokens.min(4096)),
        temperature: Some(0.2),
        reasoning_effort: None,
        json_mode: false,
    };
    let resp = call_llm(ws, &agent.id, engine, key, &req, ctl, false).await?;
    let summary = resp.content.trim();
    if summary.is_empty() {
        return Err(Abort::Fail(anyhow!("compaction produced an empty summary")));
    }
    ws.emit(Some(&agent.id), EventKind::Compaction { summary: summary.to_string(), upto_seq: hist.events[cut - 1].seq })?;
    Ok(())
}

/// Independent review: a fresh helper with the reviewer skill and
/// look-and-run tools checks the work. Returns the problems on FAIL.
async fn review(ws: &Arc<Workspace>, agent: &AgentInfo, inputs_after: i64, reply: &str, ctl: &RunCtl) -> Result<Option<String>, Abort> {
    let settings = ws.settings();
    let Some(skill) = ws.find_skill(&settings.reviewer_skill)? else {
        ws.notice(Some(&agent.id), "warn", format!("Reviewer skill `{}` not found; skipping the review.", settings.reviewer_skill));
        return Ok(None);
    };
    let requests: Vec<String> = ws
        .store()
        .agent_events(&agent.id, inputs_after)?
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::Message { from: Sender::User, text, .. } => Some(text),
            _ => None,
        })
        .collect();
    if requests.is_empty() {
        return Ok(None);
    }
    let checklist = tools::render_checklist(&ws.store().checklist(&agent.id)?);
    let helper = ws.create_helper(agent, "Independent review", Some(skill.name.clone()), None)?;
    ws.emit(
        Some(&helper.id),
        EventKind::Message {
            to: helper.id.clone(),
            from: Sender::agent(&agent.id),
            text: prompt::review_task(&requests, reply, &checklist),
            kind: MessageKind::Delegation,
        },
    )?;
    let out = match run_helper(ws, &helper, ctl, Some(tools::REVIEWER_TOOLS)).await {
        Ok(t) => t,
        Err(e) => {
            if ctl.cancel.is_cancelled() {
                return exit(Exit::Cancelled);
            }
            ws.emit(
                Some(&agent.id),
                EventKind::Notice { level: "review".into(), text: format!("Independent review failed to run: {e:#}"), link: Some(helper.id) },
            )?;
            return Ok(None);
        }
    };
    let verdict = parse_review(&out);
    let text = match &verdict {
        Some(p) => format!("Independent review: FAIL — {} problem(s)", p.lines().filter(|l| l.trim_start().starts_with('-')).count().max(1)),
        None if out.to_uppercase().contains("VERDICT: PASS") => "Independent review: PASS".to_string(),
        None => "Independent review: no clear verdict (accepted)".to_string(),
    };
    ws.emit(Some(&agent.id), EventKind::Notice { level: "review".into(), text, link: Some(helper.id) })?;
    Ok(verdict)
}

/// `VERDICT: FAIL` + the problems after it, or None for PASS/unclear.
fn parse_review(text: &str) -> Option<String> {
    let up = text.to_uppercase();
    let i = up.rfind("VERDICT:")?;
    let rest = &text[i + "VERDICT:".len()..];
    let rest_up = rest.trim_start().to_uppercase();
    if !rest_up.starts_with("FAIL") {
        return None;
    }
    let after = rest.trim_start()[4..].trim().trim_matches('`').trim();
    Some(if after.is_empty() { "(the reviewer gave no details)".to_string() } else { after.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(c: &str) -> ChatResponse {
        ChatResponse { content: c.into(), ..Default::default() }
    }

    #[test]
    fn verdicts() {
        assert!(matches!(parse_verdict(&resp(r#"{"status":"COMPLETE"}"#)), Verdict::Complete));
        assert!(matches!(
            parse_verdict(&resp("Sure:\n```json\n{\"status\": \"CONTINUE\", \"unmet_requirement\": \"tests\", \"next_action\": \"run them\"}\n```")),
            Verdict::Continue { .. }
        ));
        assert!(matches!(parse_verdict(&resp(r#"{"status":"CONTINUE"}"#)), Verdict::Complete));
        assert!(matches!(parse_verdict(&resp("NEEDS_INPUT")), Verdict::NeedsInput));
        assert!(matches!(parse_verdict(&resp("whatever")), Verdict::Unknown));
    }

    #[test]
    fn reviews() {
        assert_eq!(parse_review("All good.\nVERDICT: PASS"), None);
        assert_eq!(parse_review("```\nVERDICT: FAIL\n- tests missing\n```").as_deref(), Some("- tests missing"));
        assert_eq!(parse_review("verdict: fail"), Some("(the reviewer gave no details)".into()));
        assert_eq!(parse_review("no verdict here"), None);
    }
}
