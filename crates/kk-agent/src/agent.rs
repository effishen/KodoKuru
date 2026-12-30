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
use kk_llm::{ChatMessage, ChatRequest, ChatResponse, LlmError, StreamEvent, Termination};
use std::sync::Arc;
use std::time::Duration;

use crate::context;
use crate::prompt;
use crate::tools::{self, Tool, ToolCtx};
use crate::workspace::{RunCtl, StopReason, Workspace};
use crate::Live;
use futures::StreamExt;
use std::collections::BTreeSet;

enum Exit {
    Cancelled,
    Paused(String),
    Locked,
}

#[derive(Debug)]
pub(crate) enum Abort {
    Exit(ExitKind),
    Fail(anyhow::Error),
}

#[derive(Debug)]
pub(crate) enum ExitKind {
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
            // Leave the state as it was so the run resumes next start.
            StopReason::Shutdown | StopReason::None => {}
        },
        Err(Abort::Exit(ExitKind::Locked)) => ws.set_run_state(&agent_id, RunState::Locked),
        Err(Abort::Exit(ExitKind::Paused(reason))) => {
            ws.notice(
                Some(&agent_id),
                "warn",
                format!("Paused: {reason}. Send a message to continue."),
            );
            ws.set_run_state(&agent_id, RunState::Paused { reason });
        }
        Err(Abort::Fail(e)) => {
            tracing::error!("agent {agent_id} failed: {e:#}");
            ws.notice(Some(&agent_id), "error", format!("{e:#}"));
            ws.set_run_state(
                &agent_id,
                RunState::Error {
                    message: format!("{e:#}"),
                },
            );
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

pub(crate) fn exit_paused<T>(reason: String) -> Result<T, Abort> {
    exit(Exit::Paused(reason))
}

pub(crate) fn exit_cancelled<T>() -> Result<T, Abort> {
    exit(Exit::Cancelled)
}

/// Seq of the agent's last final reply (assistant turn without tool calls).
fn last_final_seq(ws: &Workspace, agent_id: &str) -> Result<i64> {
    let events = ws.store().visible_agent_events(agent_id, 0)?;
    Ok(events
        .iter()
        .rev()
        .find(|e| matches!(&e.kind, EventKind::Assistant { tool_calls, cut_off: None, .. } if tool_calls.is_empty()))
        .map(|e| e.seq)
        .unwrap_or(0))
}

/// Add the "time taken" summary under the run's final reply (if the
/// workspace wants one for this run).
fn time_summary(ws: &Workspace, agent_id: &str, inputs_after: i64) {
    let mode = ws.settings().time_summary;
    if mode == TimeSummary::Off {
        return;
    }
    let Ok(events) = ws.store().events_after(inputs_after, 200_000) else {
        return;
    };
    if let Some(kind) = crate::timing::summarize(&events, agent_id, mode, chrono::Utc::now()) {
        let _ = ws.emit(Some(agent_id), kind);
    }
}

async fn run_inner(ws: &Arc<Workspace>, agent_id: &str, ctl: &RunCtl) -> Result<(), Abort> {
    let store = ws.store();
    let agent = store
        .agent(agent_id)?
        .with_context(|| format!("no agent {agent_id}"))?;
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
        if ws.settings().auto_checkpoints {
            let label = ws
                .store()
                .visible_agent_events(agent_id, inputs_after)?
                .iter()
                .rev()
                .find_map(|e| match &e.kind {
                    EventKind::Message {
                        from: Sender::User,
                        text,
                        ..
                    } => Some(text.lines().next().unwrap_or("").to_string()),
                    _ => None,
                })
                .unwrap_or_else(|| "continuing".into());
            // The conversation point is just before this request, so a
            // rewind undoes the request itself too.
            if let Err(e) = ws
                .create_checkpoint_at(
                    &format!("Before: {}", kk_llm::truncate(&label, 80)),
                    true,
                    inputs_after,
                )
                .await
            {
                ws.notice(
                    Some(agent_id),
                    "warn",
                    format!("Could not take a checkpoint before this run: {e:#}"),
                );
            }
        }
        // What is new in the referenced workspaces (no LLM call).
        if let Some(text) = crate::refs::notice(ws).await {
            harness(ws, agent_id, &text)?;
        }
        let task = ws.begin_task(agent_id, ctl);
        let answer = run_turns(ws, &agent, &task, Mode::Main { inputs_after }).await;
        ws.finish_task(agent_id, &task);
        let answer = answer?;
        if agent.is_main() && ws.eval_mode.is_none() && !answer.trim().is_empty() {
            if !ws.is_standing() {
                if let Err(e) = store.record_reply(agent_id, inputs_after) {
                    tracing::warn!("could not record the final reply for the sidebar: {e:#}");
                }
            }
            ws.rt.publish(
                Some(ws.id()),
                Live::Reply {
                    nonce: format!("{:032x}", rand::random::<u128>()),
                    admin: None,
                    standing: ws.is_standing(),
                },
            );
        }
        time_summary(ws, agent_id, inputs_after);
        // Answers to questions from other workspaces go back to them.
        if let Err(e) = crate::refs::deliver_answers(ws, agent_id).await {
            ws.notice(
                Some(agent_id),
                "warn",
                format!("Could not send the answer to the workspace that asked: {e:#}"),
            );
        }
        ws.set_run_state(agent_id, RunState::Idle);
        if !ws.finish_or_continue(agent_id, ctl) {
            return Ok(());
        }
    }
}

/// Run a helper to completion and return its final reply.
pub async fn run_helper(
    ws: &Arc<Workspace>,
    helper: &AgentInfo,
    ctl: &RunCtl,
    only: Option<&'static [&'static str]>,
) -> Result<String> {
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
            ws.set_run_state(
                &helper.id,
                RunState::Paused {
                    reason: reason.clone(),
                },
            );
            Err(anyhow!("the helper stopped early: {reason}"))
        }
        Err(Abort::Fail(e)) => {
            ws.set_run_state(
                &helper.id,
                RunState::Error {
                    message: format!("{e:#}"),
                },
            );
            Err(e)
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Mode {
    /// The workspace's agent. `inputs_after`: seq of its previous final reply.
    Main { inputs_after: i64 },
    /// A helper, optionally limited to some tool names.
    Helper {
        only: Option<&'static [&'static str]>,
    },
}

/// Tool groups unlocked for an agent: its base set plus the groups of
/// preloaded skills and of every skill it has loaded.
fn unlocked_groups(
    ws: &Workspace,
    agent: &AgentInfo,
    preloaded: &[Skill],
) -> Result<BTreeSet<String>> {
    let base = if agent.is_main() {
        tools::MAIN_BASE
    } else {
        tools::HELPER_BASE
    };
    let mut g: BTreeSet<String> = base.iter().map(|s| s.to_string()).collect();
    for s in preloaded {
        g.extend(s.tools.iter().cloned());
    }
    let loaded: BTreeSet<String> = ws
        .store()
        .visible_agent_events(&agent.id, 0)?
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::SkillLoaded { skill } => Some(skill),
            _ => None,
        })
        .collect();
    for name in loaded {
        let skill = match ws.activation(&name) {
            kk_core::SkillActivation::Disabled => None,
            kk_core::SkillActivation::Always => ws.rt.home.skill(&name)?,
            kk_core::SkillActivation::OnDemand => ws.skills()?.into_iter().find(|s| s.name == name),
        };
        if let Some(s) = skill {
            g.extend(s.tools);
        }
    }
    if !agent.is_main() {
        g.remove("delegate");
    }
    Ok(g)
}

/// The system prompt and tools of the agent's next request, built the same
/// way for a run and for the inspector.
struct Prepared {
    system: String,
    tools: Vec<Arc<dyn Tool>>,
    specs: Vec<kk_llm::ToolSpec>,
}

async fn prepare(
    tctx: &ToolCtx,
    engine: &EngineConfig,
    preloaded: &[Skill],
    only: Option<&'static [&'static str]>,
    profile_text: &str,
) -> Result<Prepared> {
    let ws = &tctx.ws;
    let agent = &tctx.agent;
    let settings = ws.settings();
    // The prompt describes the settings in force (a member's workspace is
    // confined whatever its stored settings say).
    let manifest = WorkspaceManifest {
        settings: settings.clone(),
        ..ws.manifest()
    };
    let envs = ws.env_recipes().unwrap_or_default();
    let catalog = ws.skills().unwrap_or_default();
    let text_mode = engine.tool_call_mode == ToolCallMode::Text;
    let groups = unlocked_groups(ws, agent, preloaded)?;
    let tools = tools::available(tctx, &groups, only).await;
    let mut system = prompt::system_prompt(&prompt::PromptInput {
        eval_mode: ws.eval_mode,
        manifest: &manifest,
        agent,
        envs: &envs,
        default_env: settings.default_environment.as_deref(),
        catalog: &catalog,
        preloaded,
        tool_text: text_mode.then(|| tools::text_instructions(&tools)),
        plan_pending: settings.approval_mode == ApprovalMode::PlanFirst && !ws.plan_approved()?,
        profile: profile_text,
        extra: &settings.prompt_extra,
        engine_append: &engine.prompt_append,
        refs: crate::refs::prompt_section(ws),
        ledger: &ws.store().ledger().unwrap_or_default(),
    });
    prompt::append_workspace_guidance(&mut system, ws, agent, only, &catalog, preloaded);
    let specs = if text_mode {
        vec![]
    } else {
        tools::specs(&tools)
    };
    Ok(Prepared {
        system,
        tools,
        specs,
    })
}

/// What the main agent's next request would look like (inference
/// inspector): engine, effective limits, sampling, system prompt, tools,
/// and the context size, without sending anything.
pub async fn inspect(ws: &Arc<Workspace>) -> Result<serde_json::Value> {
    let agent = ws.main_agent()?;
    let settings = ws.settings();
    let rt = &ws.rt;
    let engine = rt
        .chat_engine(&settings, agent.engine.as_deref())
        .await?
        .with_thinking(settings.thinking.as_deref());
    if engine.backend == EngineBackend::ClaudeCode {
        return crate::claude::inspect(ws, &agent, &engine).await;
    }
    if engine.backend == EngineBackend::Codex {
        return crate::codex::inspect(ws, &agent, &engine).await;
    }
    let limits = rt.engine_limits(&engine).await;
    let tctx = ToolCtx {
        ws: ws.clone(),
        agent: agent.clone(),
        cancel: Default::default(),
        ctl: RunCtl::detached(),
        call_id: String::new(),
        read_only: false,
    };
    let mut preloaded = Vec::new();
    for n in &ws.manifest().preload {
        if let Some(s) = ws.find_skill(n)? {
            preloaded.push(s);
        }
    }
    let profile = rt
        .prompt_profile(&settings.prompt_profile)
        .unwrap_or_else(|| prompt::PROFILE_ENGINEERING.to_string());
    let p = prepare(&tctx, &engine, &preloaded, None, &profile).await?;
    let hist = context::load(ws.store(), &agent.id)?;
    let msgs = context::to_messages(
        &hist,
        &ws.agents()?,
        engine.tool_call_mode == ToolCallMode::Text,
        engine.reasoning_history,
    );
    let tools_chars = serde_json::to_string(&p.specs)
        .map(|s| s.len())
        .unwrap_or(0);
    let est = context::approx_tokens(&msgs, &p.system, tools_chars);
    let budget =
        (limits.prompt_budget as f32 * settings.compaction.trigger.clamp(0.3, 1.0)) as usize;
    let mut eng = serde_json::to_value(&engine)?;
    // Never show credentials: only whether a key is configured.
    eng["api_key"] = serde_json::json!(if engine.api_key.is_empty() {
        "none"
    } else {
        "configured"
    });
    Ok(serde_json::json!({
        "agent": agent.name,
        "engine": eng,
        "limits": limits,
        "compaction_budget": budget,
        "context_estimate": est,
        "messages": msgs.len(),
        "restriction": ws.restriction(&agent)?,
        "prompt_profile": settings.prompt_profile,
        "system_prompt": p.system,
        "tools": p.specs.iter().map(|t| serde_json::json!({"name": t.name, "description": t.description, "parameters": t.parameters})).collect::<Vec<_>>(),
        "tool_names": p.tools.iter().map(|t| t.name()).collect::<Vec<_>>(),
        "settings": settings,
    }))
}

/// Run model/tool turns until a final reply is accepted. Returns its text.
async fn run_turns(
    ws: &Arc<Workspace>,
    agent: &AgentInfo,
    ctl: &RunCtl,
    mode: Mode,
) -> Result<String, Abort> {
    let store = ws.store();
    let rt = &ws.rt;
    let settings = ws.settings();
    let engine = rt
        .chat_engine(&settings, engine_choice(agent, &settings).as_deref())
        .await?
        .with_thinking(settings.thinking.as_deref());
    if engine.backend == EngineBackend::ClaudeCode {
        return crate::claude::run_turns(ws, agent, ctl, mode, &engine).await;
    }
    let engine = if engine.backend == EngineBackend::Codex && engine.api_key.is_empty() {
        crate::usage::before_run(ws, agent, ctl, engine).await?
    } else {
        engine
    };
    if engine.backend == EngineBackend::Codex {
        return crate::codex::run_turns(ws, agent, ctl, mode, &engine).await;
    }
    let key = rt.resolve_key(&engine.api_key).await?;
    let tctx = ToolCtx {
        ws: ws.clone(),
        agent: agent.clone(),
        cancel: ctl.cancel.clone(),
        ctl: ctl.clone(),
        call_id: String::new(),
        read_only: false,
    };
    let text_mode = engine.tool_call_mode == ToolCallMode::Text;
    let manifest = ws.manifest();
    let preload_names: Vec<String> = match mode {
        Mode::Main { .. } => manifest.preload.clone(),
        Mode::Helper { .. } => agent.skill.iter().cloned().collect(),
    };
    let mut preloaded = Vec::new();
    for n in &preload_names {
        match ws.find_skill(n)? {
            Some(s) => preloaded.push(s),
            None if ws.activation(n) == kk_core::SkillActivation::Disabled => {}
            None => ws.notice(
                Some(&agent.id),
                "warn",
                format!("Skill `{n}` is missing; continuing without it."),
            ),
        }
    }
    // Preloaded skills are in use for this run: record them for usage stats.
    for s in &preloaded {
        ws.emit(
            Some(&agent.id),
            EventKind::SkillLoaded {
                skill: s.name.clone(),
            },
        )?;
    }
    let only = match mode {
        Mode::Helper { only } => only,
        Mode::Main { .. } => None,
    };
    let profile_text = rt
        .prompt_profile(&settings.prompt_profile)
        .unwrap_or_else(|| {
            ws.notice(
                Some(&agent.id),
                "warn",
                format!(
                    "Prompt profile `{}` not found; using `engineering`.",
                    settings.prompt_profile
                ),
            );
            prompt::PROFILE_ENGINEERING.to_string()
        });
    // Effective limits: the engine's settings, narrowed only by what the
    // server itself reports (shown in Settings → Engines and the inspector).
    let limits = rt.engine_limits(&engine).await;
    if limits.max_output_tokens < 256 || limits.prompt_budget < 512 {
        return exit_paused(format!(
            "The context window of {} tokens is too small for the prompt and reply. Check the engine limits.",
            limits.context_window
        ));
    }
    let max_out = limits.max_output_tokens as usize;
    let budget =
        (limits.prompt_budget as f32 * settings.compaction.trigger.clamp(0.3, 1.0)) as usize;
    let control_tokens = settings
        .control_max_tokens
        .unwrap_or(limits.max_output_tokens)
        .min(limits.max_output_tokens);

    let mut steps = 0u32;
    // Rounds in a row with the same tool calls and the same results.
    let (mut last_round, mut same_rounds) = (0u64, 0u32);
    let mut gate = Gate::default();
    let mut empty_replies = 0u32;
    let mut cutoffs = 0u32;
    let mut last_compaction: Option<usize> = None;
    let mut did_work = false;
    let mut compacted_for_overflow = false;

    loop {
        if ctl.cancel.is_cancelled() {
            return exit(Exit::Cancelled);
        }
        let Prepared {
            system,
            tools,
            specs,
        } = prepare(&tctx, &engine, &preloaded, only, &profile_text).await?;
        let tools_chars = serde_json::to_string(&specs).map(|s| s.len()).unwrap_or(0);

        let agents = ws.agents()?;
        let hist = context::load(store, &agent.id)?;
        gate.seen_through = hist.events.last().map_or(0, |e| e.seq);
        let turn = ctl.for_prompt(agent, gate.seen_through);
        let ctl = &turn;
        let tctx = ToolCtx {
            ctl: turn.clone(),
            ..tctx.clone()
        };
        let msgs = context::to_messages(&hist, &agents, text_mode, engine.reasoning_history);
        let size = context::approx_tokens(&msgs, &system, tools_chars);
        if size > budget {
            // A compaction that does not shrink the context would loop.
            if let Some(prev) = last_compaction {
                if size >= prev * 97 / 100 {
                    return exit(Exit::Paused(format!(
                        "compaction could not make the conversation fit (still ~{size} tokens for a {budget}-token budget); \
                         raise the engine's context_window or start a new conversation"
                    )));
                }
            }
            // A small trim must still get a chance to progress to a summary.
            last_compaction = compact(ws, agent, &engine, key.as_deref(), ctl, budget)
                .await?
                .then_some(size);
            continue;
        }
        last_compaction = None;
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
        let mut resp = match call_llm(
            ws,
            &agent.id,
            &engine,
            key.as_deref(),
            &req,
            ctl,
            true,
            "turn",
        )
        .await
        {
            Ok(r) => r,
            Err(_) if agent.is_main() && ctl.stale() && !ctl.cancel.is_cancelled() => {
                gate = Gate::default();
                continue;
            }
            Err(Abort::Fail(e))
                if e.downcast_ref::<Overflow>().is_some() && !compacted_for_overflow =>
            {
                ws.notice(
                    Some(&agent.id),
                    "info",
                    "The engine reported the context is too long; compacting.",
                );
                compacted_for_overflow =
                    compact(ws, agent, &engine, key.as_deref(), ctl, budget * 3 / 4).await?;
                continue;
            }
            Err(e) => return Err(e),
        };
        compacted_for_overflow = false;

        // Do not act on a stale local response. The next request includes
        // the follow-up in its original position, before any tool is run.
        if matches!(mode, Mode::Main { .. }) && gate.newer_input(ws, agent)? {
            gate = Gate::default();
            continue;
        }

        // Validate the entire batch before running its first operation. A
        // retry must not repeat a successful write from a damaged batch.
        if resp.termination == Termination::Complete {
            let mut ids = BTreeSet::new();
            if resp
                .tool_calls
                .iter()
                .any(|c| !ids.insert(c.id.as_str()) || tools::parse_args(c).is_err())
            {
                resp.termination = Termination::Incomplete(
                    "invalid tool arguments or duplicate call IDs".into(),
                );
            }
        }

        // How did the generation end? A cut-off reply is never accepted as
        // final, and its tool calls are never run: their arguments may be
        // incomplete, and running half a tool call can do damage.
        let cut_off = match &resp.termination {
            Termination::Complete | Termination::Filtered(_) => None,
            Termination::Length => Some("length".to_string()),
            Termination::Incomplete(why) => Some(format!("incomplete: {why}")),
        };
        let dropped: Vec<String> = if cut_off.is_some() {
            resp.tool_calls.iter().map(|c| c.name.clone()).collect()
        } else {
            vec![]
        };
        ws.emit(
            Some(&agent.id),
            EventKind::Assistant {
                content: resp.content.clone(),
                reasoning: resp.reasoning.clone(),
                tool_calls: if cut_off.is_some() {
                    vec![]
                } else {
                    resp.tool_calls.clone()
                },
                usage: resp.usage.clone(),
                engine: engine.id.clone(),
                finish_reason: resp.finish_reason.clone(),
                cut_off: cut_off.clone().map(|reason| CutOff {
                    reason,
                    dropped_calls: dropped.clone(),
                }),
            },
        )?;
        if let Termination::Filtered(reason) = &resp.termination {
            return exit(Exit::Paused(format!(
                "the engine stopped the reply with finish reason `{reason}` (backend filter or refusal); nothing in it was run"
            )));
        }
        if let Some(reason) = cut_off {
            cutoffs += 1;
            let what = if reason == "length" {
                format!("by the output limit ({max_out} tokens)")
            } else {
                format!(
                    "because the stream broke ({})",
                    reason.trim_start_matches("incomplete: ")
                )
            };
            let dropped_note = if dropped.is_empty() {
                String::new()
            } else {
                format!(
                    " It included unfinished tool call(s) ({}), which were NOT run.",
                    dropped.join(", ")
                )
            };
            if cutoffs > settings.max_continuations {
                return exit(Exit::Paused(format!(
                    "the model's reply was cut off {what} {cutoffs} times in a row; raise the engine's max_output_tokens, or ask for smaller steps"
                )));
            }
            ws.notice(
                Some(&agent.id),
                "warn",
                format!("The reply was cut off {what}.{dropped_note} Asking the model to continue ({cutoffs}/{}).", settings.max_continuations),
            );
            harness(
                ws,
                &agent.id,
                &format!(
                    "Your previous reply was cut off {what} before it finished.{dropped_note} Continue from where you stopped. \
                     Re-issue any tool call in full; split large outputs (e.g. write big files in several smaller write/edit calls)."
                ),
            )?;
            continue;
        }
        cutoffs = 0;

        if !resp.tool_calls.is_empty() {
            did_work = true;
            let round = execute_calls(
                ws,
                &tctx,
                &tools,
                &resp.tool_calls,
                settings.max_parallel_helpers.max(1) as usize,
            )
            .await?;
            if ctl.stale() {
                if !agent.is_main() {
                    return exit_cancelled();
                }
                gate = Gate::default();
                continue;
            }
            steps += 1;
            let limit = settings.max_steps_per_run;
            if limit > 0 && steps >= limit {
                return exit(Exit::Paused(format!(
                    "reached the limit of {limit} tool steps in one run"
                )));
            }
            // An agent that does the same thing again and again, with the
            // same results, makes no progress: warn it, then pause.
            if round == last_round {
                same_rounds += 1;
            } else {
                (last_round, same_rounds) = (round, 1);
            }
            if same_rounds == STUCK_WARN {
                harness(
                    ws,
                    &agent.id,
                    &format!(
                        "You made the same tool calls {STUCK_WARN} times in a row, and got the same results. \
                         Do not do this again. Try a different approach, or report what stops you."
                    ),
                )?;
            } else if same_rounds >= STUCK_PAUSE {
                return exit(Exit::Paused(format!(
                    "the agent made the same tool calls {STUCK_PAUSE} times in a row with the same results"
                )));
            }
            continue;
        }

        // ---- candidate final reply
        if resp.content.trim().is_empty() {
            empty_replies += 1;
            if empty_replies <= 2 {
                harness(
                    ws,
                    &agent.id,
                    "Your last reply was empty. Continue the task, or give your final report.",
                )?;
                continue;
            }
        }
        let checker = Checker::Llm {
            engine: &engine,
            key: key.as_deref(),
            system: &system,
            specs: &specs,
            text_mode,
            max_tokens: control_tokens,
        };
        match gate_final(
            ws,
            agent,
            ctl,
            mode,
            &mut gate,
            &resp.content,
            did_work,
            checker,
        )
        .await?
        {
            Gated::Again => continue,
            Gated::Accept => {}
        }
        return Ok(resp.content);
    }
}

/// The engine of an agent: its own, else (helpers) the workspace's helper
/// engine, else the workspace default.
pub(crate) fn engine_choice(agent: &AgentInfo, settings: &WorkspaceSettings) -> Option<String> {
    agent.engine.clone().or_else(|| {
        if agent.is_main() {
            None
        } else {
            settings.helper_engine.clone()
        }
    })
}

/// Counters of the checks a run has made on its final replies.
#[derive(Default)]
pub(crate) struct Gate {
    /// Last event included in this invocation, before waiting for the model.
    pub(crate) seen_through: i64,
    nudges: u32,
    checks: u32,
    reviews: u32,
    last_problems: Option<String>,
    last_reviewer: Option<String>,
}

impl Gate {
    fn newer_input(&self, ws: &Workspace, agent: &AgentInfo) -> Result<bool> {
        Ok(ws
            .store()
            .agent_events(&agent.id, self.seen_through)?
            .iter()
            .any(|e| matches!(e.kind, EventKind::Message { .. })))
    }
}

pub(crate) enum Gated {
    /// The reply is the run's final reply.
    Accept,
    /// More work: a harness message (or new input) is waiting.
    Again,
}

/// How a completion check is made for the agent's engine.
pub(crate) enum Checker<'a> {
    Llm {
        engine: &'a EngineConfig,
        key: Option<&'a str>,
        system: &'a str,
        specs: &'a [kk_llm::ToolSpec],
        text_mode: bool,
        max_tokens: u32,
    },
    /// An agent program (Claude Code, Codex) checks within its own session.
    Program { engine: &'a EngineConfig },
}

/// KodoKuru's checks on a candidate final reply, the same for every engine:
/// new input first, open checklist items, then verification (completion
/// check or independent review). Only affirmative evidence counts as
/// verified; every other outcome is recorded and shown as what it is.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn gate_final(
    ws: &Arc<Workspace>,
    agent: &AgentInfo,
    ctl: &RunCtl,
    mode: Mode,
    g: &mut Gate,
    reply: &str,
    did_work: bool,
    checker: Checker<'_>,
) -> Result<Gated, Abort> {
    let store = ws.store();
    let settings = ws.settings();
    // A follow-up can precede the assistant event in the log even though
    // the model never saw it. Compare against the actual input snapshot.
    if matches!(mode, Mode::Main { .. }) && g.newer_input(ws, agent)? {
        return Ok(Gated::Again);
    }
    let open: Vec<ChecklistItem> = open_items(&store.checklist(&agent.id)?)
        .into_iter()
        .cloned()
        .collect();
    if !open.is_empty() && g.nudges < settings.checklist_reminders {
        g.nudges += 1;
        let list = open
            .iter()
            .map(|i| format!("- {}", i.content))
            .collect::<Vec<_>>()
            .join("\n");
        harness(
            ws,
            &agent.id,
            &format!(
                "Your checklist still has {} open item(s):\n{list}\nContinue with the next one. If an item is no longer needed, update the checklist (mark items completed only when verified). Then give your final report.",
                open.len()
            ),
        )?;
        return Ok(Gated::Again);
    }
    let Mode::Main { inputs_after } = mode else {
        return Ok(Gated::Accept);
    };
    if !did_work {
        return Ok(Gated::Accept);
    }
    let (status, method, detail, link) = match settings.verification {
        Verification::Off => (
            VerificationStatus::NotReviewed,
            "none",
            "verification is off for this workspace".to_string(),
            None,
        ),
        Verification::SelfCheck if g.checks < settings.max_self_checks => {
            g.checks += 1;
            let verdict = match checker {
                Checker::Llm {
                    engine,
                    key,
                    system,
                    specs,
                    text_mode,
                    max_tokens,
                } => {
                    self_check(
                        ws, agent, engine, key, system, specs, text_mode, max_tokens, ctl,
                    )
                    .await?
                }
                Checker::Program { engine } => {
                    let text = match engine.backend {
                        EngineBackend::Codex => {
                            crate::codex::self_check(ws, agent, engine, ctl).await?
                        }
                        _ => crate::claude::self_check(ws, agent, engine, ctl).await?,
                    };
                    let v = parse_verdict(&ChatResponse {
                        content: text,
                        ..Default::default()
                    });
                    let _ = ws.emit(
                        Some(&agent.id),
                        EventKind::Notice {
                            level: "check".into(),
                            text: format!("Completion check: {}", verdict_label(&v)),
                            link: None,
                        },
                    );
                    v
                }
            };
            match verdict {
                Verdict::Continue { unmet, next } => {
                    g.last_problems = Some(unmet.clone());
                    harness(ws, &agent.id, &format!("Completion check: not finished yet.\nUnmet: {unmet}\nNext: {next}\nContinue working, then give your final report."))?;
                    return Ok(Gated::Again);
                }
                Verdict::Complete => (
                    VerificationStatus::Pass,
                    "self_check",
                    "the agent's completion check found the request met (self-assessed)".into(),
                    None,
                ),
                Verdict::NeedsInput => (
                    VerificationStatus::NeedsInput,
                    "self_check",
                    "the agent is waiting for your answer".into(),
                    None,
                ),
                Verdict::Unknown => (
                    VerificationStatus::Inconclusive,
                    "self_check",
                    "the completion check gave no clear answer".into(),
                    None,
                ),
            }
        }
        Verification::SelfCheck => (
            VerificationStatus::Fail,
            "self_check",
            format!(
                "still unmet after {} completion checks: {}",
                settings.max_self_checks,
                g.last_problems.clone().unwrap_or_default()
            ),
            None,
        ),
        Verification::Reviewer if g.reviews < settings.max_reviews => {
            g.reviews += 1;
            match review(ws, agent, inputs_after, reply, ctl).await? {
                ReviewOutcome::Fail { problems, helper } => {
                    g.last_problems = Some(problems.clone());
                    g.last_reviewer = Some(helper);
                    harness(
                        ws,
                        &agent.id,
                        &format!(
                            "An independent review of your work found problems:\n{problems}\nCheck each one against the workspace. Fix the real ones; if a finding is wrong, say why in your report. Then give your final report."
                        ),
                    )?;
                    return Ok(Gated::Again);
                }
                ReviewOutcome::Pass { helper } => (
                    VerificationStatus::Pass,
                    "reviewer",
                    "an independent reviewer checked the work and passed it".into(),
                    Some(helper),
                ),
                ReviewOutcome::Inconclusive { helper, text } => (
                    VerificationStatus::Inconclusive,
                    "reviewer",
                    format!(
                        "the reviewer gave no clear verdict: {}",
                        kk_llm::truncate(text.trim(), 300)
                    ),
                    Some(helper),
                ),
                ReviewOutcome::Unavailable(why) => {
                    (VerificationStatus::Unavailable, "reviewer", why, None)
                }
                ReviewOutcome::NothingToReview => (
                    VerificationStatus::NotReviewed,
                    "reviewer",
                    "no request from the user to review against".into(),
                    None,
                ),
            }
        }
        Verification::Reviewer => (
            VerificationStatus::Fail,
            "reviewer",
            format!(
                "the last of {} reviews still found problems; they were not resolved:\n{}",
                settings.max_reviews,
                g.last_problems.clone().unwrap_or_default()
            ),
            g.last_reviewer.clone(),
        ),
    };
    if g.newer_input(ws, agent)? {
        return Ok(Gated::Again);
    }
    let label = match status {
        VerificationStatus::Pass => "PASS",
        VerificationStatus::Fail => "FAIL",
        VerificationStatus::Inconclusive => "INCONCLUSIVE",
        VerificationStatus::Unavailable => "UNAVAILABLE",
        VerificationStatus::NotReviewed => "NOT REVIEWED",
        VerificationStatus::NeedsInput => "NEEDS INPUT",
    };
    ws.emit(
        Some(&agent.id),
        EventKind::Verification {
            status,
            method: method.into(),
            detail: detail.clone(),
            link,
        },
    )?;
    if !matches!(
        status,
        VerificationStatus::Pass | VerificationStatus::NotReviewed | VerificationStatus::NeedsInput
    ) {
        ws.notice(
            Some(&agent.id),
            "warn",
            format!("Not verified ({label}): {detail}"),
        );
    }
    Ok(Gated::Accept)
}

/// Execute one assistant turn's tool calls. Ordinary calls run in order;
/// `delegate` calls run in parallel (bounded). Results are recorded in call
/// order as soon as each prefix of calls has finished.
async fn execute_calls(
    ws: &Arc<Workspace>,
    ctx: &ToolCtx,
    tools: &[Arc<dyn Tool>],
    calls: &[ToolCall],
    parallel: usize,
) -> Result<u64, Abort> {
    use std::hash::{Hash, Hasher};
    let n = calls.len();
    let mut results: Vec<Option<(String, bool)>> = vec![None; n];
    let mut emitted = 0usize;
    // A fingerprint of the calls and their results, to find a stuck agent.
    let mut print = std::collections::hash_map::DefaultHasher::new();
    let mut flush =
        |results: &mut Vec<Option<(String, bool)>>, emitted: &mut usize| -> Result<(), Abort> {
            while *emitted < n {
                let Some((output, is_error)) = results[*emitted].take() else {
                    break;
                };
                let c = &calls[*emitted];
                (&c.name, &c.arguments, &output, is_error).hash(&mut print);
                ws.emit(
                    Some(&ctx.agent.id),
                    EventKind::ToolResult {
                        call_id: c.id.clone(),
                        name: c.name.clone(),
                        output,
                        is_error,
                    },
                )?;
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
    // Read-only helpers run in parallel; helpers that may change things run
    // one at a time, so two of them never edit the same files at once.
    let is_ro = |c: &ToolCall| {
        ctx.agent.read_only
            || serde_json::from_str::<serde_json::Value>(&c.arguments)
                .ok()
                .and_then(|a| a["read_only"].as_bool())
                .unwrap_or(false)
    };
    let readers: Vec<usize> = (0..n)
        .filter(|i| is_delegate(&calls[*i]) && is_ro(&calls[*i]))
        .collect();
    let writers: Vec<usize> = (0..n)
        .filter(|i| is_delegate(&calls[*i]) && !is_ro(&calls[*i]))
        .collect();
    if !readers.is_empty() {
        let mut stream = futures::stream::iter(readers)
            .map(|i| async move { (i, execute_tool(ws, ctx, tools, &calls[i]).await) })
            .buffer_unordered(parallel);
        while let Some((i, r)) = stream.next().await {
            results[i] = Some(r?);
            flush(&mut results, &mut emitted)?;
        }
    }
    for i in writers {
        if ctx.cancel.is_cancelled() {
            return exit(Exit::Cancelled);
        }
        results[i] = Some(execute_tool(ws, ctx, tools, &calls[i]).await?);
        flush(&mut results, &mut emitted)?;
    }
    Ok(print.finish())
}

/// Rounds in a row with the same calls and results before a warning, and
/// before the run pauses.
const STUCK_WARN: u32 = 3;
const STUCK_PAUSE: u32 = 6;

fn harness(ws: &Workspace, agent_id: &str, text: &str) -> Result<()> {
    // Emitted directly (not send_message) so it doesn't re-wake this run.
    ws.emit(
        Some(agent_id),
        EventKind::Message {
            to: agent_id.into(),
            from: Sender::Harness,
            text: text.into(),
            kind: MessageKind::Harness,
        },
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

/// Record a model call for the inference inspector (and optionally save
/// the exact request body locally).
fn record_call(
    ws: &Workspace,
    agent_id: &str,
    engine: &EngineConfig,
    req: &ChatRequest,
    purpose: &str,
    r: &Result<ChatResponse, LlmError>,
    started: std::time::Instant,
) {
    let body = kk_llm::Client::request_body(engine, req);
    let prompt_chars = body["messages"].to_string().len() as u64
        + body
            .get("tools")
            .map(|t| t.to_string().len() as u64)
            .unwrap_or(0);
    let request_file = ws
        .settings()
        .capture_requests
        .then(|| {
            let dir = ws.root().join("debug").join("requests");
            let name = format!(
                "{}-{purpose}-{agent_id}.json",
                kk_core::now().format("%Y%m%dT%H%M%S%.3f")
            );
            let ok = std::fs::create_dir_all(&dir)
                .and_then(|_| {
                    std::fs::write(
                        dir.join(&name),
                        serde_json::to_vec_pretty(&body).unwrap_or_default(),
                    )
                })
                .is_ok();
            ok.then(|| format!("debug/requests/{name}"))
        })
        .flatten();
    let (outcome, finish_reason, first_token_ms, usage, error) = match r {
        Ok(resp) => (
            match &resp.termination {
                Termination::Complete => "complete",
                Termination::Length => "length",
                Termination::Filtered(_) => "filtered",
                Termination::Incomplete(_) => "incomplete",
            },
            resp.finish_reason.clone(),
            resp.first_token_ms,
            resp.usage.clone(),
            None,
        ),
        Err(LlmError::Cancelled) => ("cancelled", None, None, None, None),
        Err(e) => (
            "error",
            None,
            None,
            None,
            Some(kk_llm::truncate(&e.to_string(), 300)),
        ),
    };
    let known = |n: u32| (n > 0).then_some(n);
    let _ = ws.emit(
        Some(agent_id),
        EventKind::LlmCall {
            purpose: purpose.into(),
            engine: engine.id.clone(),
            model: engine.model.clone(),
            max_tokens: req.max_tokens,
            temperature: req.temperature.or(engine.temperature),
            reasoning_effort: req
                .reasoning_effort
                .clone()
                .or(engine.reasoning_effort.clone()),
            extra_fields: engine.extra.keys().cloned().collect(),
            messages: req.messages.len() as u32,
            tools: req.tools.len() as u32,
            prompt_chars,
            est_prompt_tokens: (prompt_chars * 2 / 7) as u32,
            context_window: engine
                .limits(ws.rt.backend_context_now(&engine.id))
                .context_window,
            usage_scope: Some(UsageScope::Request),
            session_totals: None,
            cached_input_tokens: usage.as_ref().and_then(|u| u.cached_input_tokens),
            prompt_tokens: usage.as_ref().and_then(|u| known(u.prompt_tokens)),
            completion_tokens: usage.as_ref().and_then(|u| known(u.completion_tokens)),
            finish_reason,
            outcome: outcome.into(),
            first_token_ms,
            elapsed_ms: started.elapsed().as_millis() as u64,
            error,
            request_file,
        },
    );
}

/// Call the engine, waiting for a free slot and retrying while it is
/// offline. Streams deltas to the UI when `stream_ui` is set.
#[allow(clippy::too_many_arguments)]
async fn call_llm(
    ws: &Arc<Workspace>,
    agent_id: &str,
    engine: &EngineConfig,
    key: Option<&str>,
    req: &ChatRequest,
    ctl: &RunCtl,
    stream_ui: bool,
    purpose: &str,
) -> Result<ChatResponse, Abort> {
    if engine.backend.is_agent_program() {
        return Err(Abort::Fail(anyhow!(
            "engine `{}` runs {}, which runs whole agent turns, not single model calls ({purpose}); use an OpenAI-compatible engine for this",
            engine.id,
            if engine.backend == EngineBackend::Codex { "Codex" } else { "Claude Code" }
        )));
    }
    let rt = ws.rt.clone();
    let mut backoff = Duration::from_secs(3);
    let wait_limit = ws.settings().engine_wait_minutes;
    let mut offline_since: Option<std::time::Instant> = None;
    let mut first_token_timeouts = 0u32;
    loop {
        let sem = rt.slot(engine);
        let permit = match sem.clone().try_acquire_owned() {
            Ok(p) => p,
            Err(_) => {
                ws.set_run_state(
                    agent_id,
                    RunState::WaitingEngine {
                        engine: engine.id.clone(),
                        reason: queue_reason(engine, &sem),
                        queued: true,
                    },
                );
                tokio::select! {
                    p = sem.acquire_owned() => p.map_err(|e| anyhow!("{e}"))?,
                    _ = ctl.cancel.cancelled() => return exit(Exit::Cancelled),
                    _ = ctl.corrected(), if purpose != "compaction" => return exit(Exit::Cancelled),
                }
            }
        };
        ws.set_run_state(agent_id, RunState::Running);
        let wid = ws.id().to_string();
        let aid = agent_id.to_string();
        let rt2 = rt.clone();
        if stream_ui {
            rt.publish(
                Some(&wid),
                Live::Phase {
                    agent_id: aid.clone(),
                    phase: "waiting".into(),
                },
            );
        }
        let mut on_event = move |ev: StreamEvent| {
            if !stream_ui {
                return;
            }
            let (text, reasoning) = match ev {
                StreamEvent::Generating => {
                    rt2.publish(
                        Some(&wid),
                        Live::Phase {
                            agent_id: aid.clone(),
                            phase: "generating".into(),
                        },
                    );
                    return;
                }
                StreamEvent::Text(t) => (Some(t), None),
                StreamEvent::Reasoning(r) => (None, Some(r)),
            };
            rt2.publish(
                Some(&wid),
                Live::Delta {
                    agent_id: aid.clone(),
                    text,
                    reasoning,
                },
            );
        };
        let started = std::time::Instant::now();
        let activity = rt.engine_activity(&engine.id);
        // Abort only this obsolete generation. The run, its files and
        // the separate Stop button's cancellation token remain intact.
        let r = tokio::select! {
            biased;
            _ = ctl.corrected(), if purpose != "compaction" => Err(LlmError::Cancelled),
            response = rt.client.chat(engine, key, req, &mut on_event, &ctl.cancel) => response,
        };
        drop(activity);
        drop(permit);
        record_call(ws, agent_id, engine, req, purpose, &r, started);
        match r {
            Ok(resp) => return Ok(resp),
            Err(LlmError::Cancelled) => return exit(Exit::Cancelled),
            Err(LlmError::FirstTokenTimeout(secs)) => {
                // Retrying restarts prompt processing from zero, so only once.
                first_token_timeouts += 1;
                if first_token_timeouts > 1 {
                    return exit(Exit::Paused(format!(
                        "engine {} produced no output within {secs}s twice (prompt processing too slow, or the server hung); \
                         raise its first_token_timeout_secs or check the server",
                        engine.id
                    )));
                }
                ws.notice(
                    Some(agent_id),
                    "warn",
                    format!(
                        "Engine {} produced no output within {secs}s; retrying once.",
                        engine.id
                    ),
                );
            }
            Err(LlmError::Unreachable(msg)) => {
                tracing::warn!("engine {} unreachable: {msg}", engine.id);
                let since = *offline_since.get_or_insert_with(std::time::Instant::now);
                if wait_limit > 0 && since.elapsed() > Duration::from_secs(wait_limit as u64 * 60) {
                    return exit(Exit::Paused(format!(
                        "engine {} has been unreachable for over {wait_limit} minute(s): {}",
                        engine.id,
                        kk_llm::truncate(&msg, 200)
                    )));
                }
                ws.set_run_state(
                    agent_id,
                    RunState::WaitingEngine {
                        engine: engine.id.clone(),
                        reason: kk_llm::truncate(&msg, 200),
                        queued: false,
                    },
                );
                tokio::select! {
                    _ = tokio::time::sleep(backoff) => {}
                    _ = ctl.cancel.cancelled() => return exit(Exit::Cancelled),
                    _ = ctl.corrected(), if purpose != "compaction" => return exit(Exit::Cancelled),
                }
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
            Err(LlmError::ContextTooLong(_)) => {
                return Err(Abort::Fail(anyhow::Error::new(Overflow)))
            }
            Err(LlmError::Rejected(code, body)) => {
                return Err(Abort::Fail(anyhow!(
                    "engine {} rejected the request (HTTP {code}): {body}",
                    engine.id
                )))
            }
        }
    }
}

pub(crate) async fn execute_tool(
    ws: &Arc<Workspace>,
    ctx: &ToolCtx,
    tools: &[Arc<dyn Tool>],
    call: &ToolCall,
) -> Result<(String, bool), Abort> {
    if ctx.ctl.stale() {
        return Ok(("Skipped after a new user message.".into(), true));
    }
    let Some(tool) = tools.iter().find(|t| t.name() == call.name) else {
        let names = tools
            .iter()
            .map(|t| t.name())
            .collect::<Vec<_>>()
            .join(", ");
        return Ok((
            format!("Unknown tool `{}`. Available tools: {names}", call.name),
            true,
        ));
    };
    // Permission boundary, enforced here rather than by the prompt.
    let restriction = ws.restriction(&ctx.agent)?;
    if let Some(why) = &restriction {
        if tool.changes_things()
            && tool.name() != tools::shell::RUN_COMMAND
            && tool.name() != tools::envs::PROPOSE
        {
            return Ok((
                format!(
                    "`{}` is not allowed {why}. Use read-only tools to inspect the files.",
                    call.name
                ),
                true,
            ));
        }
    }
    let ctx = &ToolCtx {
        call_id: call.id.clone(),
        read_only: restriction.is_some(),
        ..ctx.clone()
    };
    let mut args = match tools::parse_args(call) {
        Ok(a) => a,
        Err(e) => return Ok((e, true)),
    };
    // What the user said or changed on the approval card, for the agent.
    let mut preface = String::new();
    if let Some(summary) = tool.approval(ctx, &args).await {
        match ws
            .request_approval(&ctx.agent.id, call, summary, tool.editable(), &ctx.ctl)
            .await
        {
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
                    preface.push_str(&format!(
                        "Note from the user on approval: {}\n",
                        a.note.trim()
                    ));
                }
            }
            Ok(_) if ctx.ctl.stale() => {
                return Ok((
                    "An updated request superseded the pending approval.".into(),
                    true,
                ));
            }
            Ok(a) => {
                let note = if a.note.is_empty() {
                    String::new()
                } else {
                    format!(" Note from the user: {}", a.note)
                };
                return Ok((
                    format!("The user denied this action.{note} Do not retry it unchanged; adjust your plan or ask the user."),
                    true,
                ));
            }
            Err(_) => return exit(Exit::Cancelled),
        }
        // Permission may have changed while an approval card was open.
        if !ctx.read_only && tool.changes_things() {
            if let Some(why) = ws.restriction(&ctx.agent)? {
                return Ok((format!("{} is no longer allowed {why}.", call.name), true));
            }
        }
    }
    if ctx.cancel.is_cancelled() {
        return exit(Exit::Cancelled);
    }
    if ctx.ctl.stale() {
        return Ok(("Skipped after a new user message.".into(), true));
    }
    let source = crate::refs::source_of(ws, &call.name, &args);
    let fut = tool.run(ctx, args);
    let r = tokio::select! {
        r = fut => r,
        _ = ctx.cancel.cancelled() => return exit(Exit::Cancelled),
    };
    let limit = ws.settings().tool_output_limit.max(2000) as usize;
    // A result from a referenced workspace: say so, and remove vault values.
    let r = match (r, source) {
        (Ok(out), Some(l)) => Ok(format!("{l}\n{}", ws.scrub(&out).await)),
        (r, _) => r,
    };
    Ok(match r {
        Ok(out) => (cap(ctx, &format!("{preface}{out}"), limit), false),
        Err(e) => (cap(ctx, &format!("{preface}Error: {e:#}"), limit), true),
    })
}

/// Keep a tool result within the context budget. Longer results are saved
/// in full under `/outputs`, and the agent is told how to page through them.
fn cap(ctx: &ToolCtx, s: &str, limit: usize) -> String {
    if s.len() <= limit {
        return s.to_string();
    }
    let path = ctx.output_path("txt");
    let saved = std::fs::create_dir_all(ctx.ws.outputs_dir())
        .and_then(|_| std::fs::write(&path, s))
        .is_ok();
    ctx.ws.prune_outputs();
    let mut out = kk_env::cap_output(s.as_bytes(), limit);
    if saved {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push_str(&format!(
            "\n[KodoKuru] The full result ({} bytes) is saved: read_file path=/outputs/{name} (use offset/limit to page).",
            s.len()
        ));
    }
    out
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
    max_tokens: u32,
    ctl: &RunCtl,
) -> Result<Verdict, Abort> {
    let agents = ws.agents()?;
    let hist = context::load(ws.store(), &agent.id)?;
    let mut messages = vec![ChatMessage::system(system.to_string())];
    messages.extend(context::to_messages(
        &hist,
        &agents,
        text_mode,
        engine.reasoning_history,
    ));
    messages.push(ChatMessage::user(prompt::COMPLETION_CHECK));
    // The engine's own sampling settings, and a full output budget:
    // reasoning models think before they answer.
    let req = ChatRequest {
        messages,
        tools: specs.to_vec(),
        max_tokens: Some(max_tokens),
        temperature: None,
        reasoning_effort: None,
        json_mode: false,
    };
    let resp = match call_llm(ws, &agent.id, engine, key, &req, ctl, false, "self_check").await {
        Ok(r) => r,
        Err(_) if ctl.stale() && !ctl.cancel.is_cancelled() => return Ok(Verdict::Unknown),
        Err(Abort::Fail(e)) if e.downcast_ref::<Overflow>().is_some() => {
            return Ok(Verdict::Unknown)
        }
        Err(e) => return Err(e),
    };
    let v = if resp.termination == Termination::Complete {
        parse_verdict(&resp)
    } else {
        Verdict::Unknown
    };
    let _ = ws.emit(
        Some(&agent.id),
        EventKind::Notice {
            level: "check".into(),
            text: format!("Completion check: {}", verdict_label(&v)),
            link: None,
        },
    );
    Ok(v)
}

fn verdict_label(v: &Verdict) -> String {
    match v {
        Verdict::Complete => "COMPLETE".to_string(),
        Verdict::NeedsInput => "NEEDS_INPUT".to_string(),
        Verdict::Unknown => "unclear".to_string(),
        Verdict::Continue { unmet, .. } => format!("CONTINUE — {unmet}"),
    }
}

fn parse_verdict(resp: &ChatResponse) -> Verdict {
    if !resp.tool_calls.is_empty() {
        return Verdict::Continue {
            unmet: "the agent wants to keep working".into(),
            next: "continue with the planned tool calls".into(),
        };
    }
    let text = resp.content.trim();
    // A pass must be an explicit, complete JSON verdict. A quoted example
    // or a reconstructed fragment is not evidence of completion.
    let body = text.strip_prefix("```json")
        .or_else(|| text.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(text)
        .trim();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        let status = v["status"].as_str().unwrap_or("").to_ascii_uppercase();
        let field = |key: &str, fallback: &str| {
            v[key].as_str().map(str::trim).filter(|s| !s.is_empty())
                .unwrap_or(fallback).to_owned()
        };
        return match status.as_str() {
            "COMPLETE" => Verdict::Complete,
            "NEEDS_INPUT" => Verdict::NeedsInput,
            "CONTINUE" => Verdict::Continue {
                unmet: field("unmet_requirement", "The check asked for more work."),
                next: field("next_action", "Check the request and finish any missing work."),
            },
            _ => Verdict::Unknown,
        };
    }
    let up = text.to_ascii_uppercase();
    if up.contains("NEEDS_INPUT") {
        Verdict::NeedsInput
    } else if up.contains("CONTINUE") && !up.contains("COMPLETE") {
        Verdict::Continue {
            unmet: kk_llm::truncate(text, 300),
            next: "address the unmet requirement".into(),
        }
    } else {
        Verdict::Unknown
    }
}

/// Make the conversation fit the prompt budget, losing as little as
/// possible:
///
/// 1. **Trim** (lossless): large tool outputs older than the recent window
///    become references the agent can read back with `recall`.
/// 2. **Summarise** the older part, chunk by chunk so nothing is skipped
///    unread. User requests or excerpts are carried next to the
///    summary, and every original stays in the event log (`recall`).
///
/// A summary cut off by the output limit is retried once more compactly,
/// then reported; it is never used silently.
async fn compact(
    ws: &Arc<Workspace>,
    agent: &AgentInfo,
    engine: &EngineConfig,
    key: Option<&str>,
    ctl: &RunCtl,
    budget: usize,
) -> Result<bool, Abort> {
    let settings = ws.settings();
    let limits = ws.rt.engine_limits(engine).await;
    let hist = context::load(ws.store(), &agent.id)?;
    let keep_chars =
        (budget as f32 * settings.compaction.keep_recent.clamp(0.05, 0.8) * 3.5) as usize;
    let Some(cut) = context::choose_cut(&hist.events, keep_chars).filter(|c| *c > 0) else {
        return exit(Exit::Paused(
            "the conversation cannot be compacted further: the most recent exchange alone is larger than the context budget. \
             Raise the engine's context_window (if the model allows), or start a new conversation"
                .into(),
        ));
    };
    let cut_seq = hist.events[cut - 1].seq;

    // Stage 1: lossless trim.
    let trimmable = hist.events[..cut].iter().any(|e| {
        e.seq > hist.elide_upto && matches!(&e.kind, EventKind::ToolResult { output, .. } if output.len() > context::ELIDE_OVER)
    });
    if trimmable {
        ws.emit(
            Some(&agent.id),
            EventKind::ContextTrim {
                elide_upto: cut_seq,
            },
        )?;
        ws.notice(
            Some(&agent.id),
            "info",
            "Context is full: older tool outputs were moved out of the prompt. Nothing was deleted; the agent can read them back with recall.",
        );
        return Ok(false);
    }

    // Stage 2: summarise the older part, in chunks that fit the engine.
    ws.notice(
        Some(&agent.id),
        "info",
        "Compacting older context into a summary (originals are kept and can be recalled)…",
    );
    let agents = ws.agents()?;
    let room = (limits.prompt_budget as usize * 7 / 2) * 55 / 100;
    let per_tool = (room / 10).max(2000);
    let mut chunks: Vec<String> = Vec::new();
    let mut cur = String::new();
    for e in &hist.events[..cut] {
        let r = context::render_plain(std::slice::from_ref(e), &agents, per_tool);
        if !cur.is_empty() && cur.len() + r.len() > room {
            chunks.push(std::mem::take(&mut cur));
        }
        cur.push_str(&r);
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    let max_tokens = settings
        .compaction
        .summary_max_tokens
        .unwrap_or(limits.max_output_tokens)
        .min(limits.max_output_tokens);
    let mut summary = hist.summary.clone();
    let n = chunks.len();
    for (i, chunk) in chunks.iter().enumerate() {
        summary = Some(
            summarize(
                ws,
                agent,
                engine,
                key,
                ctl,
                summary.as_deref(),
                chunk,
                i + 1,
                n,
                max_tokens,
            )
            .await?,
        );
    }
    let summary = summary.unwrap_or_default();
    ws.emit(
        Some(&agent.id),
        EventKind::Compaction {
            summary,
            upto_seq: cut_seq,
        },
    )?;
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
async fn summarize(
    ws: &Arc<Workspace>,
    agent: &AgentInfo,
    engine: &EngineConfig,
    key: Option<&str>,
    ctl: &RunCtl,
    previous: Option<&str>,
    chunk: &str,
    part: usize,
    parts: usize,
    max_tokens: u32,
) -> Result<String, Abort> {
    let mut user = String::new();
    if let Some(s) = previous {
        user.push_str(&format!("## Summary so far\n{s}\n\n"));
    }
    let of = if parts > 1 {
        format!(" (part {part} of {parts})")
    } else {
        String::new()
    };
    user.push_str(&format!(
        "## Conversation to add to the summary{of}\n{chunk}\n\n{}",
        prompt::COMPACTION
    ));
    let system = format!("You maintain the working memory of {}, an agent in KodoKuru. You write precise, complete summaries.", agent.name);
    for attempt in 0..2 {
        let mut text = user.clone();
        if attempt == 1 {
            text.push_str("\n\nYour previous summary was cut off by the output limit. Write a more compact one: keep every requirement, decision, piece of evidence and open item, with #references; drop narration.");
        }
        let req = ChatRequest {
            messages: vec![ChatMessage::system(system.clone()), ChatMessage::user(text)],
            tools: vec![],
            max_tokens: Some(max_tokens),
            temperature: None,
            reasoning_effort: None,
            json_mode: false,
        };
        let resp = call_llm(ws, &agent.id, engine, key, &req, ctl, false, "compaction").await?;
        let summary = resp.content.trim().to_string();
        match resp.termination {
            Termination::Complete if !summary.is_empty() => return Ok(summary),
            Termination::Complete => {
                return Err(Abort::Fail(anyhow!("compaction produced an empty summary")))
            }
            Termination::Length | Termination::Incomplete(_) => continue,
            Termination::Filtered(r) => {
                return exit(Exit::Paused(format!(
                    "the engine stopped the compaction summary (finish reason `{r}`)"
                )))
            }
        }
    }
    exit(Exit::Paused(format!(
        "the compaction summary was cut off twice by the output limit ({max_tokens} tokens); raise compaction.summary_max_tokens \
         or the engine's max_output_tokens"
    )))
}

enum ReviewOutcome {
    Pass { helper: String },
    Fail { problems: String, helper: String },
    Inconclusive { helper: String, text: String },
    Unavailable(String),
    NothingToReview,
}

/// Independent review: a fresh, read-only helper (enforced) with the
/// reviewer skill checks the work. It never counts as passed unless the
/// reviewer says PASS.
async fn review(
    ws: &Arc<Workspace>,
    agent: &AgentInfo,
    inputs_after: i64,
    reply: &str,
    ctl: &RunCtl,
) -> Result<ReviewOutcome, Abort> {
    let settings = ws.settings();
    let Some(skill) = ws.find_skill(&settings.reviewer_skill)? else {
        return Ok(ReviewOutcome::Unavailable(format!(
            "the reviewer skill `{}` was not found",
            settings.reviewer_skill
        )));
    };
    let requests: Vec<String> = ws
        .store()
        .visible_agent_events(&agent.id, inputs_after)?
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::Message {
                from: Sender::User,
                text,
                ..
            } => Some(text),
            _ => None,
        })
        .collect();
    if requests.is_empty() {
        return Ok(ReviewOutcome::NothingToReview);
    }
    let checklist = tools::render_checklist(&ws.store().checklist(&agent.id)?);
    // Read-only, enforced: the reviewer can look and run things (confined)
    // but cannot change the work it is judging.
    // The reviewer's engine: its own setting, else the agent's engine (not
    // the helper engine: a review is only as good as the model doing it).
    let engine = match &settings.reviewer_engine {
        Some(e) => Some(e.clone()),
        None => ws
            .rt
            .chat_engine(&settings, agent.engine.as_deref())
            .await
            .ok()
            .map(|e| e.id),
    };
    let helper = ws.create_helper_with(
        agent,
        "Independent review",
        Some(skill.name.clone()),
        engine,
        true,
    )?;
    ws.emit(
        Some(&helper.id),
        EventKind::Message {
            to: helper.id.clone(),
            from: Sender::agent(&agent.id),
            text: prompt::review_task(
                &requests,
                reply,
                &checklist,
                &ws.store().ledger().unwrap_or_default(),
            ),
            kind: MessageKind::Delegation,
        },
    )?;
    let out = match run_helper(ws, &helper, ctl, Some(tools::REVIEWER_TOOLS)).await {
        Ok(t) => t,
        Err(e) => {
            if ctl.cancel.is_cancelled() {
                return exit(Exit::Cancelled);
            }
            return Ok(ReviewOutcome::Unavailable(format!(
                "the reviewer failed to run: {e:#}"
            )));
        }
    };
    let outcome = match parse_review(&out) {
        Some(ReviewVerdict::Fail(p)) => ReviewOutcome::Fail {
            problems: p,
            helper: helper.id.clone(),
        },
        Some(ReviewVerdict::Pass) => ReviewOutcome::Pass {
            helper: helper.id.clone(),
        },
        None => ReviewOutcome::Inconclusive {
            helper: helper.id.clone(),
            text: out.clone(),
        },
    };
    let text = match &outcome {
        ReviewOutcome::Fail { problems, .. } => {
            format!(
                "Independent review: FAIL — {} problem(s)",
                problems
                    .lines()
                    .filter(|l| l.trim_start().starts_with('-'))
                    .count()
                    .max(1)
            )
        }
        ReviewOutcome::Pass { .. } => "Independent review: PASS".to_string(),
        _ => "Independent review: no clear verdict".to_string(),
    };
    ws.emit(
        Some(&agent.id),
        EventKind::Notice {
            level: "review".into(),
            text,
            link: Some(helper.id),
        },
    )?;
    Ok(outcome)
}

#[derive(Debug, PartialEq)]
enum ReviewVerdict {
    Pass,
    Fail(String),
}

/// The reviewer's single `VERDICT:` line: PASS, or FAIL with the problems
/// after it. None when there is no clear verdict.
fn parse_review(text: &str) -> Option<ReviewVerdict> {
    let mut verdict = None;
    let mut problems = Vec::new();
    for line in text.lines() {
        let line = line.trim().trim_matches(['*', '`']).trim();
        if line.is_empty() {
            continue;
        }
        let Some((_, rest)) = line.split_once(':')
            .filter(|(key, _)| key.eq_ignore_ascii_case("VERDICT"))
        else {
            match verdict {
                Some(true) => return None, // PASS must end the report.
                Some(false) => problems.push(line),
                None => {}
            }
            continue;
        };
        if verdict.is_some() {
            return None;
        }
        let value = rest.trim().trim_matches(['*', '`']).trim();
        if value.eq_ignore_ascii_case("PASS") {
            verdict = Some(true);
        } else if value.split_whitespace().next()?.eq_ignore_ascii_case("FAIL") {
            verdict = Some(false);
            let details = value[4..].trim();
            if !details.is_empty() {
                problems.push(details);
            }
        } else {
            return None;
        }
    }
    match verdict? {
        true => Some(ReviewVerdict::Pass),
        false if problems.is_empty() => Some(ReviewVerdict::Fail(
            "(the reviewer gave no details)".into(),
        )),
        false => Some(ReviewVerdict::Fail(problems.join("\n"))),
    }
}

/// Why a request is queued, for the run state the UI shows.
fn queue_reason(engine: &EngineConfig, sem: &tokio::sync::Semaphore) -> String {
    let max = engine.max_concurrent.max(1) as usize;
    let busy = max.saturating_sub(sem.available_permits()).max(1);
    format!(
        "busy with {busy} other request{} (it takes {max} at a time)",
        if busy == 1 { "" } else { "s" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(c: &str) -> ChatResponse {
        ChatResponse {
            content: c.into(),
            ..Default::default()
        }
    }

    #[test]
    fn verdicts() {
        assert!(matches!(
            parse_verdict(&resp(r#"{"status":"COMPLETE"}"#)),
            Verdict::Complete
        ));
        assert!(matches!(
            parse_verdict(&resp("Sure:\n```json\n{\"status\": \"CONTINUE\", \"unmet_requirement\": \"tests\", \"next_action\": \"run them\"}\n```")),
            Verdict::Continue { .. }
        ));
        assert!(matches!(
            parse_verdict(&resp(r#"{"status":"CONTINUE"}"#)),
            Verdict::Continue { .. }
        ));
        assert!(matches!(
            parse_verdict(&resp("NEEDS_INPUT")),
            Verdict::NeedsInput
        ));
        assert!(matches!(parse_verdict(&resp("whatever")), Verdict::Unknown));
    }

    #[test]
    fn reviews() {
        assert_eq!(
            parse_review("All good.\nVERDICT: PASS"),
            Some(ReviewVerdict::Pass)
        );
        assert_eq!(parse_review("**VERDICT: PASS**"), Some(ReviewVerdict::Pass));
        assert_eq!(
            parse_review("```\nVERDICT: FAIL\n- tests missing\n```"),
            Some(ReviewVerdict::Fail("- tests missing".into()))
        );
        assert_eq!(
            parse_review("verdict: fail"),
            Some(ReviewVerdict::Fail("(the reviewer gave no details)".into()))
        );
        assert_eq!(
            parse_review("no verdict here"),
            None,
            "unclear is not a pass"
        );
        assert_eq!(parse_review("VERDICT: probably fine"), None);
    }
}
