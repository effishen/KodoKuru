//! Plan data is admin-only. Workspace totals follow normal ownership rules.
use crate::{
    api::{self, err, R},
    auth::{Admin, Authed},
    AppState,
};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, put},
    Json, Router,
};
use kk_agent::usage::{approval, local_target, Snapshot};
use kk_core::{EngineBackend, UsageAction, UsageGuard};
use serde::Deserialize;
use serde_json::{json, Value};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/usage/chatgpt", get(account))
        .route("/usage/workspaces", get(totals))
        .route("/workspaces/{id}/usage", put(set_guard))
}

#[derive(Deserialize)]
struct Refresh {
    #[serde(default)]
    refresh: bool,
}

async fn account(
    State(st): State<AppState>,
    _: Admin,
    Query(q): Query<Refresh>,
) -> R<Json<Snapshot>> {
    let engines = st.rt.engines().await;
    let mut codex = engines
        .engines
        .iter()
        .filter(|e| e.backend == EngineBackend::Codex);
    let Some(engine) = codex.clone().find(|e| e.api_key.is_empty()) else {
        return Ok(Json(Snapshot::empty(if codex.next().is_some() {
            "api_key"
        } else {
            "unconfigured"
        })));
    };
    Ok(Json(
        st.rt.usage.read(&st.rt.home.root, engine, q.refresh).await,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Period {
    Day,
    Week,
    All,
}

#[derive(Deserialize)]
struct Range {
    period: Period,
}

async fn totals(State(st): State<AppState>, a: Authed, Query(q): Query<Range>) -> R {
    let time = chrono::Utc::now().timestamp();
    let since = match q.period {
        Period::Day => time - 86400,
        Period::Week => time - 7 * 86400,
        Period::All => 0,
    };
    let engines = st.rt.engines().await;
    let workspaces = st.rt.workspaces().await;
    // Do not hold the async runtime while SQLite aggregates a long history.
    let rows = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<Value>> {
        let mut rows = vec![];
        for w in workspaces {
            if !a.can_access(&w.owner()) { continue; }
            let mut row = json!({"id":w.id(), "name":w.name(), "rows":w.store().engine_usage(since)?});
            if a.user.is_admin() && !w.owned_by_member() {
                let guard = w.manifest().usage_guard;
                let local: Vec<_> = engines.engines.iter().filter(|e| local_target(&w, e))
                    .map(|e| json!({"id":e.id, "url":e.base_url, "model":e.model,
                        "approval":approval(&w, e)})).collect();
                let needs_review = guard.as_ref().is_some_and(|g| g.action == UsageAction::Local &&
                    !engines.get(&g.fallback).is_some_and(|e| local_target(&w, e) && approval(&w, e) == g.approval));
                row["guard"] = json!({"action":guard.as_ref().map(|g|g.action),
                    "fallback":guard.as_ref().map(|g| &g.fallback), "review":needs_review, "local":local});
            }
            if a.can_access(&w.owner()) { rows.push(row); }
        }
        Ok(rows)
    }).await.map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Could not read workspace usage"))??;
    Ok(Json(json!({"workspaces":rows,"as_of":time})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    action: Option<UsageAction>,
    #[serde(default)]
    fallback: String,
    #[serde(default)]
    approval: String,
}

async fn set_guard(
    State(st): State<AppState>,
    Admin(a): Admin,
    Path(id): Path<String>,
    Json(choice): Json<Choice>,
) -> R {
    let w = api::ws(&st, &a, &id).await?;
    if w.owned_by_member() {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Choose an administrator workspace",
        ));
    }
    let guard = if let Some(action) = choice.action {
        let mut g = UsageGuard {
            action,
            fallback: String::new(),
            approval: String::new(),
        };
        if action == UsageAction::Local {
            let Some(engine) = st
                .rt
                .engine(&choice.fallback)
                .await
                .filter(|e| local_target(&w, e))
            else {
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    "Choose an allowed local chat engine",
                ));
            };
            g.approval = approval(&w, &engine);
            if choice.approval != g.approval {
                return Err(err(
                    StatusCode::CONFLICT,
                    "The local engine changed. Refresh and review the address and model.",
                ));
            }
            g.fallback = engine.id;
        }
        Some(g)
    } else {
        None
    };
    w.update_manifest(|m| m.usage_guard = guard)?;
    Ok(Json(json!({"ok":true})))
}
