//! Admin-only SSH connections. Never accept SSH options from a workspace.
use crate::{
    api::{err, R},
    auth::Admin,
    AppState,
};
use axum::{
    extract::{DefaultBodyLimit, Path, State},
    http::StatusCode,
    routing::{get, post, put},
    Json, Router,
};
use kk_agent::remote;
use serde_json::json;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/remote", get(settings).post(add))
        .route("/remote/{revision}", put(update).delete(remove))
        .route("/remote/{revision}/test", post(test))
        .layer(DefaultBodyLimit::max(192 * 1024))
}

fn check(st: &AppState) -> R<()> {
    if !crate::terminals_enabled(st) {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Remote machines require HTTPS and a non-root Linux service.",
        ));
    }
    Ok(())
}

async fn settings(State(st): State<AppState>, Admin(a): Admin) -> R {
    check(&st)?;
    Ok(Json(remote::settings(&st.rt, &a.user.id).await?))
}

async fn add(
    State(st): State<AppState>,
    Admin(a): Admin,
    Json(connection): Json<remote::Connection>,
) -> R {
    check(&st)?;
    remote::add(&st.rt, &a.user.id, connection).await?;
    Ok(Json(json!({"ok":true})))
}

async fn update(
    State(st): State<AppState>,
    Admin(a): Admin,
    Path(revision): Path<String>,
    Json(access): Json<remote::Access>,
) -> R {
    check(&st)?;
    remote::update(&st.rt, &a.user.id, &revision, access).await?;
    Ok(Json(json!({"ok":true})))
}

async fn remove(State(st): State<AppState>, Admin(a): Admin, Path(revision): Path<String>) -> R {
    check(&st)?;
    remote::remove(&st.rt, &a.user.id, &revision).await?;
    Ok(Json(json!({"ok":true})))
}

async fn test(State(st): State<AppState>, Admin(a): Admin, Path(revision): Path<String>) -> R {
    check(&st)?;
    remote::test(&st.rt, &a.user.id, &revision).await?;
    Ok(Json(json!({"ok":true})))
}
