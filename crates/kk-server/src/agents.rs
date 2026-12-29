//! Administrator-created, persistent agents. No workspace or model call is
//! created by enabling a monitoring capability.
use crate::{
    api::{self, err, R},
    auth::Admin,
    monitor::{self, now, Switches},
    AppState,
};
use anyhow::{ensure, Context, Result};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post, put},
    Json, Router,
};
use kk_agent::{Live, Runtime, Workspace};
use kk_core::{AgentPlan, Duty, EngineKind, Policy, SkillPublishing, StandingAgent};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/agents", post(create))
        .route("/agents/{id}", put(edit))
        .route("/agents/{id}/run", post(run))
        .route("/agents/{id}/check", post(check))
        .route("/monitoring", get(status).put(switches))
        .route("/monitoring/enrol", post(enrol))
        .route("/monitoring/services", put(choose_service))
        .route("/monitoring/host", get(host_status).post(host_request))
        .layer(axum::extract::DefaultBodyLimit::max(32768))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    name: String,
    engine: String,
    plan: AgentPlan,
    #[serde(default)]
    skill_publishing: Option<SkillPublishing>,
    #[serde(default)]
    skill_policy: Option<Policy>,
}

async fn validate(rt: &Arc<Runtime>, p: &Input, old: Option<&AgentPlan>) -> Result<()> {
    ensure!(
        !p.name.trim().is_empty() && p.name.len() <= 120 && !p.name.chars().any(char::is_control),
        "Choose a short agent name"
    );
    ensure!(
        p.plan.duty != Duty::Monitoring
            || (p.skill_publishing.is_none() && p.skill_policy.is_none()),
        "Monitoring agents cannot save or publish skills."
    );
    let engine = rt
        .engine(&p.engine)
        .await
        .context("Choose a configured chat model")?;
    ensure!(engine.kind == EngineKind::Chat, "Select a chat engine");
    monitor::validate_plan(rt, &p.plan, old)
}

fn next(plan: &AgentPlan) -> i64 {
    if plan.minutes == 0 {
        0
    } else {
        now() + 60 * i64::from(plan.minutes)
    }
}

async fn create(State(st): State<AppState>, _: Admin, Json(p): Json<Input>) -> R {
    let _g = st.rt.agent_guard.lock().await;
    validate(&st.rt, &p, None).await?;
    let standing = StandingAgent {
        approved_on: st.rt.home.machine.machine_id.clone(),
        next_run: next(&p.plan),
        plan: p.plan,
        last_alert: 0,
    };
    let w = st
        .rt
        .new_agent(
            p.name.trim(),
            &p.engine,
            standing,
            p.skill_policy.unwrap_or(Policy::Ask),
            p.skill_publishing.unwrap_or_default(),
        )
        .await?;
    Ok(Json(json!({"id":w.id()})))
}
async fn get_agent(
    st: &AppState,
    a: &crate::auth::Authed,
    id: &str,
) -> Result<Arc<Workspace>, api::ApiError> {
    let w = api::ws(st, a, id).await?;
    if !w.is_standing() {
        return Err(err(StatusCode::NOT_FOUND, "No such agent"));
    }
    Ok(w)
}
async fn edit(
    State(st): State<AppState>,
    Admin(a): Admin,
    Path(id): Path<String>,
    Json(p): Json<Input>,
) -> R {
    let _g = st.rt.agent_guard.lock().await;
    let w = get_agent(&st, &a, &id).await?;
    let existing = w.manifest().standing.context("No agent")?;
    if p.plan.duty != existing.plan.duty {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "An agent keeps its type when you rename it",
        ));
    }
    validate(&st.rt, &p, Some(&existing.plan)).await?;
    let main = w.main_agent()?;
    if w.is_running(&main.id) && !p.plan.paused {
        return Err(err(
            StatusCode::CONFLICT,
            "Wait for this run to finish or pause the agent",
        ));
    }
    if p.plan.paused {
        w.stop(&main.id);
    }
    let due = if existing.plan.minutes != p.plan.minutes || !w.armed_here() {
        next(&p.plan)
    } else {
        existing.next_run
    };
    let _skills = st.rt.skill_guard.lock().await;
    w.update_manifest(|m| {
        if let Some(policy) = p.skill_publishing {
            m.set_skill_publishing(policy, &st.rt.home.machine.machine_id);
        }
        if let Some(policy) = p.skill_policy {
            m.settings.skill_policy = policy;
        }
        m.name = p.name.trim().to_owned();
        m.settings.allowed_engines = vec![p.engine.clone()];
        m.settings.default_engine = p.engine;
        m.standing = Some(StandingAgent {
            plan: p.plan,
            approved_on: st.rt.home.machine.machine_id.clone(),
            next_run: due,
            last_alert: existing.last_alert,
        });
    })?;
    st.rt.publish(None, Live::WorkspacesChanged);
    Ok(Json(json!({"id":id})))
}

fn run_task(w: &Arc<Workspace>, why: &str) -> Result<()> {
    let plan = w.manifest().standing.context("No agent")?.plan;
    ensure!(
        w.armed_here(),
        "Review Agent settings and resume this agent"
    );
    ensure!(
        !w.is_running(&w.main_agent()?.id) && w.pending_approvals().is_empty(),
        "The agent is already working"
    );
    if plan.duty == Duty::Monitoring {
        ensure!(
            monitor::views(w, false)?.iter().any(|m| m.machine.enabled),
            "No active machine is assigned"
        );
    }
    let text = if w.monitors() {
        format!("[{why}] Use monitor_status to check the assigned machines. Follow your instructions. Report any missing data, what changed, and recommended actions.")
    } else {
        format!("[{why}] Carry out your assigned task. Report the result and any limits.")
    };
    w.send_user_message(&text)?;
    Ok(())
}
async fn run(State(st): State<AppState>, Admin(a): Admin, Path(id): Path<String>) -> R {
    let _g = st.rt.agent_guard.lock().await;
    let w = get_agent(&st, &a, &id).await?;
    run_task(&w, "Run now")?;
    Ok(Json(json!({"ok":true})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    target: String,
    #[serde(default)]
    baseline: bool,
    observed_at: Option<i64>,
}
async fn check(
    State(st): State<AppState>,
    Admin(a): Admin,
    Path(id): Path<String>,
    Json(r): Json<Check>,
) -> R {
    let _g = st.rt.agent_guard.lock().await;
    let w = get_agent(&st, &a, &id).await?;
    let p = w.manifest().standing.context("No agent")?.plan;
    if !w.armed_here()
        || !w.monitors()
        || !p.targets.contains(&r.target)
        || !p.refresh.contains(&r.target)
    {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Fresh checks are disabled for this machine",
        ));
    }
    let store = monitor::db(&st.rt, false)?.context("Monitoring is off")?;
    store.request(&r.target, r.baseline, r.observed_at)?;
    Ok(Json(json!({"queued":true})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SwitchUpdate {
    host: Option<bool>,
    remote: Option<bool>,
}

async fn switches(State(st): State<AppState>, _: Admin, Json(update): Json<SwitchUpdate>) -> R {
    let _g = st.rt.agent_guard.lock().await;
    // Both screens can set a single switch. Preserve the other setting under the same lock.
    let create = update.host == Some(true) || update.remote == Some(true);
    let disable_host = if let Some(mut store) = monitor::db(&st.rt, create)? {
        let old = store.switches()?;
        let s = Switches {
            host: update.host.unwrap_or(old.host),
            remote: update.remote.unwrap_or(old.remote),
        };
        let disable = old.host && !s.host;
        store.configure(s, &st.rt.home.machine.hostname)?;
        disable
    } else {
        false
    };
    if disable_host {
        let _ = crate::host_link::exchange(kk_core::host::Request::Disable {}).await;
    }
    Ok(Json(json!({"ok":true})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enrol {
    fingerprint: String,
    name: String,
    enabled: bool,
}
async fn enrol(State(st): State<AppState>, _: Admin, Json(p): Json<Enrol>) -> R {
    let _g = st.rt.agent_guard.lock().await;
    let id = p.fingerprint.trim().replace(':', "").to_ascii_lowercase();
    let store = monitor::db(&st.rt, false)?.context("Enable remote monitoring first")?;
    store.enroll(&id, p.name.trim(), p.enabled)?;
    Ok(Json(json!({"id":id})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ServiceChoice {
    machine: String,
    service: String,
    watch: bool,
}

async fn choose_service(
    State(st): State<AppState>,
    _: Admin,
    Json(choice): Json<ServiceChoice>,
) -> R {
    let _guard = st.rt.agent_guard.lock().await;
    let mut store = monitor::db(&st.rt, false)?.context("Enable monitoring first")?;
    store
        .set_watch(&choice.machine, &choice.service, choice.watch)
        .map_err(|e| err(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(json!({"ok":true})))
}

async fn status(State(st): State<AppState>, _: Admin) -> R {
    let rt = &st.rt;
    let agents = rt.workspaces().await;
    let ready: Vec<_> = agents
        .iter()
        .filter(|w| w.is_standing() && w.armed_here())
        .map(|w| w.id().to_owned())
        .collect();
    let rt = rt.clone();
    let v = tokio::task::spawn_blocking(move || -> Result<Value> {
        let mut switches = Switches::default();
        let mut machines = vec![];
        let mut states = vec![];
        if let Some(store) = monitor::db(&rt, false)? {
            switches = store.switches()?;
            machines = store.machines()?;
            let targets: Vec<_> = machines.iter().map(|m| m.id.clone()).collect();
            states = store.view(&targets, true)?;
        }
        Ok(json!({
            "switches": switches, "machines": machines, "states": states,
            "ready": ready, "now": now()
        }))
    })
    .await
    .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(Json(v))
}

/// One wake-up for overdue intervals. No catch-up burst after downtime.
/// Never run the model for a routine sample or for an unchanged incident.
fn tick(w: &Arc<Workspace>) -> Result<()> {
    let Some(a) = w.manifest().standing else {
        return Ok(());
    };
    if !w.armed_here() || w.is_running(&w.main_agent()?.id) || !w.pending_approvals().is_empty() {
        return Ok(());
    }
    let scheduled = a.plan.minutes > 0 && now() >= a.next_run;
    if !scheduled && !a.plan.investigate {
        return Ok(());
    }
    let mut alert = 0;
    if w.monitors() {
        let view = monitor::views(w, false)?;
        if !view.iter().any(|s| s.machine.enabled) {
            return Ok(());
        }
        if a.plan.investigate {
            alert = view.iter().map(|s| s.alert_since).max().unwrap_or_default();
        }
    }
    // A remote endpoint can change its readings at will. Bound the number
    // of alert-triggered model requests even when the readings oscillate.
    if !scheduled && (alert <= a.last_alert || now() - a.last_alert < 300) {
        return Ok(());
    }
    let due = if scheduled { next(&a.plan) } else { a.next_run };
    w.update_manifest(|m| {
        if let Some(agent) = m.standing.as_mut() {
            if alert > agent.last_alert {
                agent.last_alert = now();
            }
            agent.next_run = due;
        }
    })?;
    run_task(
        w,
        if alert > a.last_alert {
            "Automatic alert review"
        } else {
            "Scheduled run"
        },
    )?;
    w.rt.publish(None, Live::WorkspacesChanged);
    Ok(())
}

pub fn start(rt: Arc<Runtime>) {
    tokio::spawn(async move {
        loop {
            if let Err(e) = monitor::collect(&rt).await {
                tracing::warn!("Local monitoring check failed: {e}")
            }
            if !rt.is_locked().await {
                let _g = rt.agent_guard.lock().await;
                for w in rt.workspaces().await {
                    if !w.is_standing() {
                        continue;
                    }
                    if let Err(e) = tick(&w) {
                        tracing::warn!("Agent schedule {}: {e}", w.id());
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
    });
}

// Neither the HTTP interface nor an LLM can claim, approve or complete a request.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostRequest {
    action: kk_core::host::Action,
}

async fn host_status(State(st): State<AppState>, _: Admin) -> R {
    use kk_core::host::{Action, Reply, Request};
    if !monitor::host_enabled(&st.rt)? {
        return Err(err(StatusCode::FORBIDDEN, "Enable host monitoring first"));
    }
    let inventory = monitor::db(&st.rt, false)?
        .context("Enable host monitoring first")?
        .host_inventory()?;
    let actions = Action::ALL
        .into_iter()
        .filter(|a| inventory.allows(*a))
        .map(|a| json!({"key":a.key(),"label":a.label()}))
        .collect::<Vec<_>>();
    let status = match crate::host_link::exchange(Request::Status {}).await {
        Ok(Reply::Status(s)) => Some(s),
        _ => None,
    };
    let ticket_label = status
        .as_ref()
        .and_then(|s| s.ticket.as_ref())
        .map(|t| t.action.label());
    Ok(Json(
        json!({"status":status,"actions":actions,"ticket_label":ticket_label}),
    ))
}

async fn host_request(State(st): State<AppState>, _: Admin, Json(body): Json<HostRequest>) -> R {
    use kk_core::host::{Reply, Request};
    if !monitor::host_enabled(&st.rt)? {
        return Err(err(StatusCode::FORBIDDEN, "Enable host monitoring first"));
    }
    // Never rely on a dropdown or a stale sample to authorize a request.
    // This reads only the local host, even when a remote machine is selected.
    if !matches!(
        body.action,
        kk_core::host::Action::Dependencies | kk_core::host::Action::VmDependencies
    ) {
        let (current, _) = crate::services::scan().await;
        if !current.allows(body.action) {
            return Err(err(StatusCode::CONFLICT,"This action is unavailable on this host. Check the latest service state and available updates."));
        }
    }
    let _guard = st.rt.agent_guard.lock().await;
    if !monitor::host_enabled(&st.rt)? {
        return Err(err(StatusCode::FORBIDDEN, "Enable host monitoring first"));
    }
    match crate::host_link::exchange(Request::Request {
        action: body.action,
    })
    .await
    {
        Ok(Reply::Status(s)) => Ok(Json(json!({"status":s}))),
        Ok(Reply::Busy) => Err(err(
            StatusCode::CONFLICT,
            "Another request is waiting or running",
        )),
        _ => Err(err(
            StatusCode::SERVICE_UNAVAILABLE,
            "The local host service did not confirm the request. Check status before retrying.",
        )),
    }
}
