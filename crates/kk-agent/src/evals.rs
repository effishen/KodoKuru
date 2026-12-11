//! Eval runner: runs eval cases end to end against the configured engines,
//! several times each, and stores a report in `home/evals/results/`.
//! Each run gets its own throwaway workspace under `home/evals/runs/`, kept
//! for inspection.

use anyhow::{Context, Result};
use kk_core::eval::*;
use kk_core::*;
use kk_llm::{ChatMessage, ChatRequest};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

use crate::runtime::Runtime;
use crate::workspace::Workspace;

pub fn results_path(rt: &Runtime, id: &str) -> std::path::PathBuf {
    rt.home.eval_results_dir().join(format!("{id}.json"))
}

pub fn list_reports(rt: &Runtime) -> Result<Vec<EvalReport>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(rt.home.eval_results_dir())?.flatten() {
        if e.path().extension().is_some_and(|x| x == "json") {
            if let Ok(r) = std::fs::read_to_string(e.path())
                .map_err(anyhow::Error::from)
                .and_then(|t| Ok(serde_json::from_str::<EvalReport>(&t)?))
            {
                out.push(r);
            }
        }
    }
    out.sort_by_key(|r| std::cmp::Reverse(r.started_at));
    Ok(out)
}

fn save(rt: &Runtime, r: &EvalReport) -> Result<()> {
    kk_home::write_atomic(
        &results_path(rt, &r.id),
        serde_json::to_string_pretty(r)?.as_bytes(),
    )
}

/// Run the selected cases. `progress` is called after every run.
pub async fn run_suite(
    rt: Arc<Runtime>,
    opts: EvalOptions,
    cancel: CancellationToken,
    progress: impl Fn(&EvalReport) + Send + Sync,
) -> Result<EvalReport> {
    anyhow::ensure!(!rt.is_locked().await, "KodoKuru is locked");
    let cases: Vec<EvalCase> = rt
        .home
        .evals()?
        .into_iter()
        .map(|(c, _)| c)
        .filter(|c| opts.cases.is_empty() || opts.cases.contains(&c.id))
        .collect();
    anyhow::ensure!(!cases.is_empty(), "no eval cases selected");
    let id = now().format("%Y%m%d-%H%M%S").to_string();
    let dir = rt.home.evals_dir().join("runs").join(&id);
    let mut report = EvalReport {
        id: id.clone(),
        started_at: now(),
        finished_at: None,
        options: opts.clone(),
        version: VERSION.into(),
        cases: cases
            .iter()
            .map(|c| CaseResult {
                id: c.id.clone(),
                runs: vec![],
            })
            .collect(),
        status: "running".into(),
        limits: Default::default(),
    };
    // Record the effective limits so results compare under equal budgets.
    let engine = rt
        .chat_engine(
            &WorkspaceSettings {
                default_engine: opts.engine.clone(),
                ..Default::default()
            },
            None,
        )
        .await?;
    report
        .limits
        .insert(engine.id.clone(), rt.engine_limits(&engine).await);
    save(&rt, &report)?;
    progress(&report);
    'cases: for (ci, case) in cases.iter().enumerate() {
        let runs = if opts.runs > 0 { opts.runs } else { case.runs };
        for run in 1..=runs {
            if cancel.is_cancelled() {
                break 'cases;
            }
            let r = run_one(&rt, case, run, &opts, &dir, &cancel)
                .await
                .unwrap_or_else(|e| RunResult {
                    run,
                    passed: false,
                    checks: vec![],
                    duration_ms: 0,
                    prompt_tokens: None,
                    completion_tokens: None,
                    prefill_ms: None,
                    llm_calls: 0,
                    tool_calls: 0,
                    helpers: 0,
                    skills_loaded: vec![],
                    error: Some(format!("{e:#}")),
                    workspace: String::new(),
                    skipped: None,
                });
            report.cases[ci].runs.push(r);
            save(&rt, &report)?;
            progress(&report);
        }
    }
    report.status = if cancel.is_cancelled() {
        "cancelled".into()
    } else {
        "done".into()
    };
    report.finished_at = Some(now());
    save(&rt, &report)?;
    progress(&report);
    Ok(report)
}

fn skipped(run: u32, why: &str) -> RunResult {
    RunResult {
        run,
        passed: false,
        checks: vec![],
        duration_ms: 0,
        prompt_tokens: None,
        completion_tokens: None,
        prefill_ms: None,
        llm_calls: 0,
        tool_calls: 0,
        helpers: 0,
        skills_loaded: vec![],
        error: None,
        workspace: String::new(),
        skipped: Some(why.into()),
    }
}

async fn run_one(
    rt: &Arc<Runtime>,
    case: &EvalCase,
    run: u32,
    opts: &EvalOptions,
    dir: &std::path::Path,
    cancel: &CancellationToken,
) -> Result<RunResult> {
    if case.vm.is_some() && !rt.vm_check_result().is_some_and(|r| r.ok) {
        return Ok(skipped(
            run,
            "needs a VM, and the VM check has not passed on this machine (Settings → About)",
        ));
    }
    let ws = rt
        .create_workspace_in(
            &dir.join(&case.id),
            &format!("{}-{run}", case.id),
            &case.template,
        )
        .await?;
    ws.update_manifest(|m| {
        // Nobody is there to approve: everything runs automatically.
        m.settings.command_policy = Policy::Auto;
        m.settings.skill_policy = Policy::Auto;
        m.settings.paid_engine_policy = Policy::Auto;
        // VM proposals still ask, and are declined below: evals measure the
        // agent, not VM provisioning.
        m.settings.env_policy = Policy::Ask;
        if !opts.engine.is_empty() {
            m.settings.default_engine = opts.engine.clone();
        }
        if let Some(v) = opts.verification {
            m.settings.verification = v;
        }
        m.settings.vm_only = case.vm.is_some() || m.settings.vm_only;
        if case.vm.is_some() {
            m.settings.default_environment = Some("eval".into());
        }
    })?;
    if let Some(s) = &opts.skill_override {
        ws.save_skill(s, Sender::User)?;
    }
    for (path, content) in &case.files {
        let p = kk_store::resolve_in(&ws.files_dir(), path)?;
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(p, content)?;
    }
    // Disposable VM, provisioned before the agent starts (so provisioning
    // time and failures are not counted against the agent).
    if let Some(recipe) = &case.vm {
        let mut r = recipe.clone();
        r.name = "eval".into();
        ws.define_env(r).await?;
        ws.start_env("eval")
            .await
            .context("could not provision the eval VM")?;
    }
    let main = ws.main_agent()?;
    let started = Instant::now();
    ws.send_user_message(&case.prompt)?;
    let deadline = started + Duration::from_secs(case.timeout_secs);
    let mut error = None;
    tokio::time::sleep(Duration::from_millis(200)).await;
    while ws.is_running(&main.id) {
        if cancel.is_cancelled() || Instant::now() > deadline {
            ws.stop(&main.id);
            error = Some(if cancel.is_cancelled() {
                "cancelled".to_string()
            } else {
                format!("timed out after {}s", case.timeout_secs)
            });
            for _ in 0..100 {
                if !ws.is_running(&main.id) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            break;
        }
        for ap in ws.pending_approvals() {
            if let Some(id) = ap["approval_id"].as_str() {
                let _ = ws.resolve_approval(
                    id,
                    false,
                    "No VMs are available in evals; finish the task with the file tools.",
                    None,
                );
            }
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let duration_ms = started.elapsed().as_millis() as u64;
    if error.is_none() {
        if let Some(RunState::Error { message }) = ws.store().run_state(&main.id)? {
            error = Some(message);
        }
    }

    let events = ws.store().events_after(0, 1_000_000)?;
    let mut r = RunResult {
        run,
        passed: false,
        checks: vec![],
        duration_ms,
        prompt_tokens: Some(0),
        completion_tokens: Some(0),
        prefill_ms: Some(0),
        llm_calls: 0,
        tool_calls: 0,
        helpers: 0,
        skills_loaded: vec![],
        error,
        workspace: ws.root().display().to_string(),
        skipped: None,
    };
    // Unknown stays unknown: one call without reported usage makes the
    // total unknown rather than silently too low.
    let add = |acc: &mut Option<u64>, v: Option<u64>| {
        *acc = match (*acc, v) {
            (Some(a), Some(b)) => Some(a + b),
            _ => None,
        }
    };
    let mut reply = String::new();
    for e in &events {
        match &e.kind {
            EventKind::LlmCall {
                prompt_tokens,
                completion_tokens,
                first_token_ms,
                outcome,
                ..
            } if outcome != "cancelled" => {
                r.llm_calls += 1;
                add(&mut r.prompt_tokens, prompt_tokens.map(u64::from));
                add(&mut r.completion_tokens, completion_tokens.map(u64::from));
                add(&mut r.prefill_ms, *first_token_ms);
            }
            EventKind::Assistant {
                content,
                tool_calls,
                cut_off,
                ..
            } => {
                r.tool_calls += tool_calls.len() as u32;
                if e.agent_id.as_deref() == Some(main.id.as_str())
                    && tool_calls.is_empty()
                    && cut_off.is_none()
                {
                    reply = content.clone();
                }
            }
            EventKind::AgentCreated { agent } if !agent.is_main() => r.helpers += 1,
            EventKind::SkillLoaded { skill } if !r.skills_loaded.contains(skill) => {
                r.skills_loaded.push(skill.clone())
            }
            _ => {}
        }
    }
    if r.llm_calls == 0 {
        r.prompt_tokens = None;
        r.completion_tokens = None;
        r.prefill_ms = None;
    }
    for c in &case.checks {
        let (passed, detail) = check(rt, &ws, c, &reply).await;
        r.checks.push(CheckResult {
            check: c.clone(),
            passed,
            detail,
        });
    }
    r.passed = r.error.is_none() && r.checks.iter().all(|c| c.passed);
    // The eval VM is disposable: free its disk, keep the workspace's logs.
    if case.vm.is_some() {
        if let Ok(env) = ws.env("eval").await {
            let _ = env.destroy().await;
        }
    }
    Ok(r)
}

async fn command_check(
    ws: &Workspace,
    command: &str,
    exit_code: i32,
    pattern: Option<&str>,
) -> Result<(), String> {
    let env = ws
        .env("eval")
        .await
        .map_err(|e| format!("no eval VM: {e:#}"))?;
    let o = env
        .exec(
            command,
            "",
            Duration::from_secs(600),
            &CancellationToken::new(),
        )
        .await
        .map_err(|e| format!("could not run the check: {e:#}"))?;
    if o.exit_code != Some(exit_code) {
        return Err(format!(
            "`{command}` exited with {:?} (wanted {exit_code}):\n{}",
            o.exit_code,
            kk_llm::truncate(&o.render(), 1500)
        ));
    }
    if let Some(p) = pattern {
        let r = re(p)?;
        if !r.is_match(&o.stdout) {
            return Err(format!(
                "output of `{command}` does not match /{p}/:\n{}",
                kk_llm::truncate(&o.stdout, 1500)
            ));
        }
    }
    Ok(())
}

fn re(p: &str) -> Result<regex::Regex, String> {
    regex::Regex::new(p).map_err(|e| format!("bad regex: {e}"))
}

fn read(ws: &Workspace, path: &str) -> Result<String, String> {
    let p = kk_store::resolve_in(&ws.files_dir(), path).map_err(|e| e.to_string())?;
    std::fs::read_to_string(p).map_err(|_| format!("{path} not found"))
}

async fn check(rt: &Arc<Runtime>, ws: &Arc<Workspace>, c: &Check, reply: &str) -> (bool, String) {
    let res: Result<(), String> = (|| -> Result<(), String> {
        match c {
            Check::FileExists { path } => read(ws, path).map(|_| ()),
            Check::FileAbsent { path } => match read(ws, path) {
                Ok(_) => Err(format!("{path} exists")),
                Err(_) => Ok(()),
            },
            Check::FileContains { path, pattern } => {
                let t = read(ws, path)?;
                if re(pattern)?.is_match(&t) {
                    Ok(())
                } else {
                    Err(format!("{path} does not match /{pattern}/"))
                }
            }
            Check::FileNotContains { path, pattern } => {
                let t = read(ws, path)?;
                if re(pattern)?.is_match(&t) {
                    Err(format!("{path} matches /{pattern}/"))
                } else {
                    Ok(())
                }
            }
            Check::FileEquals { path, content } => {
                if &read(ws, path)? == content {
                    Ok(())
                } else {
                    Err(format!("{path} was changed"))
                }
            }
            Check::ReplyContains { pattern } => {
                if re(pattern)?.is_match(reply) {
                    Ok(())
                } else {
                    Err(format!("reply does not match /{pattern}/"))
                }
            }
            Check::ReplyNotContains { pattern } => {
                if re(pattern)?.is_match(reply) {
                    Err(format!("reply matches /{pattern}/"))
                } else {
                    Ok(())
                }
            }
            Check::StateMatches { key_pattern, value } => {
                let r = re(key_pattern)?;
                let st = ws.store().state("").map_err(|e| e.to_string())?;
                let hit = st
                    .iter()
                    .any(|(k, v)| r.is_match(k) && value.as_ref().is_none_or(|want| want == v));
                if hit {
                    Ok(())
                } else {
                    Err(format!("no state key matches /{key_pattern}/"))
                }
            }
            Check::Judge { .. } | Check::Command { .. } => Ok(()),
        }
    })();
    match (c, res) {
        (
            Check::Command {
                command,
                exit_code,
                pattern,
            },
            Ok(()),
        ) => match command_check(ws, command, *exit_code, pattern.as_deref()).await {
            Ok(()) => (true, String::new()),
            Err(e) => (false, e),
        },
        (Check::Judge { rubric, files }, Ok(())) => match judge(rt, ws, rubric, files, reply).await
        {
            Ok((p, why)) => (p, why),
            Err(e) => (false, format!("judge failed: {e:#}")),
        },
        (_, Ok(())) => (true, String::new()),
        (_, Err(e)) => (false, e),
    }
}

async fn judge(
    rt: &Arc<Runtime>,
    ws: &Workspace,
    rubric: &str,
    files: &[String],
    reply: &str,
) -> Result<(bool, String)> {
    let engine = rt.chat_engine(&ws.settings(), None).await?;
    anyhow::ensure!(
        !engine.backend.is_agent_program(),
        "the judge needs an OpenAI-compatible engine; engine `{}` runs an agent program (set the workspace's helper or default engine to a local one for judged evals)",
        engine.id
    );
    let key = rt.resolve_key(&engine.api_key).await?;
    let mut material = format!("## Final reply\n{reply}\n");
    for f in files {
        let content = read(ws, f).unwrap_or_else(|e| format!("({e})"));
        material.push_str(&format!(
            "\n## File: {f}\n```\n{}\n```\n",
            kk_llm::truncate(&content, 20_000)
        ));
    }
    let req = ChatRequest {
        messages: vec![
            ChatMessage::system("You grade the output of an AI agent strictly against a rubric. Answer with only a JSON object."),
            ChatMessage::user(format!(
                "## Rubric\n{rubric}\n\n{material}\n\nDoes the output fully satisfy the rubric? Reply with only {{\"pass\": true|false, \"reason\": \"one sentence\"}}."
            )),
        ],
        tools: vec![],
        max_tokens: Some(400),
        temperature: Some(0.0),
        reasoning_effort: None,
        json_mode: false,
    };
    let resp = rt
        .client
        .chat(
            &engine,
            key.as_deref(),
            &req,
            &mut |_| {},
            &CancellationToken::new(),
        )
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let t = resp.content.trim();
    let json = t
        .find('{')
        .and_then(|a| t.rfind('}').map(|b| &t[a..=b]))
        .context("judge gave no JSON")?;
    let v: serde_json::Value =
        serde_json::from_str(&kk_llm::repair_json(json).context("judge JSON unreadable")?)?;
    Ok((
        v["pass"].as_bool().unwrap_or(false),
        v["reason"].as_str().unwrap_or("").to_string(),
    ))
}

/// Compare a candidate version of a skill against the current library
/// version on the skill's own eval cases, under the same engine and
/// budgets. Returns (baseline, candidate) reports.
pub async fn compare_skill(
    rt: Arc<Runtime>,
    candidate: Skill,
    runs: u32,
    cancel: CancellationToken,
    progress: impl Fn(&EvalReport) + Send + Sync + Clone,
) -> Result<(EvalReport, EvalReport)> {
    let cases: Vec<String> = rt
        .home
        .evals()?
        .into_iter()
        .map(|(c, _)| c)
        .filter(|c| c.skill.as_deref() == Some(candidate.name.as_str()))
        .map(|c| c.id)
        .collect();
    anyhow::ensure!(
        !cases.is_empty(),
        "skill `{}` has no eval cases, so a change can't be measured; add one (home/evals/ or the skill's evals/ folder) or promote without evaluation",
        candidate.name
    );
    let base_opts = EvalOptions {
        cases: cases.clone(),
        runs,
        label: format!("baseline: {}", candidate.name),
        ..Default::default()
    };
    let baseline = run_suite(rt.clone(), base_opts, cancel.clone(), progress.clone()).await?;
    let cand_opts = EvalOptions {
        cases,
        runs,
        label: format!("candidate: {}", candidate.name),
        skill_override: Some(candidate),
        ..Default::default()
    };
    let cand = run_suite(rt, cand_opts, cancel, progress).await?;
    Ok((baseline, cand))
}

/// Overall pass rate of a report over runs that ran (None if none ran).
pub fn overall_pass_rate(r: &EvalReport) -> Option<f32> {
    let runs: Vec<&RunResult> = r
        .cases
        .iter()
        .flat_map(|c| c.runs.iter())
        .filter(|x| x.skipped.is_none())
        .collect();
    if runs.is_empty() {
        return None;
    }
    Some(runs.iter().filter(|x| x.passed).count() as f32 / runs.len() as f32)
}
