//! HTTP(S) server: login/unlock, the JSON API, the live WebSocket and the
//! embedded web UI.

pub mod activity;
mod agents;
mod kurucho;
pub mod host_link;
mod monitor;
pub mod monitor_link;
mod remote;
mod services;
mod telemetry;
#[cfg(target_os = "linux")]
mod screen;
#[cfg(target_os = "linux")]
mod terminal;
mod usage;
pub mod web_update;

mod api;
pub mod auth;
pub mod export;
mod files;
mod markdown;
pub mod tls;

use anyhow::Result;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::Router;
use kk_agent::Runtime;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

pub use auth::Sessions;

#[derive(Clone)]
pub struct AppState {
    pub rt: Arc<Runtime>,
    pub sessions: Arc<Sessions>,
    pub tls: bool,
    /// Cancellation for the eval run in progress, if any.
    pub evals: Arc<std::sync::Mutex<Option<tokio_util::sync::CancellationToken>>>,
}

#[derive(rust_embed::RustEmbed)]
#[folder = "../../web/dist"]
struct Assets;

pub struct ServeOpts {
    pub addr: SocketAddr,
    pub tls: bool,
    /// One-time code required to create the vault on first run.
    pub setup_code: Option<String>,
}

pub(crate) fn terminals_enabled(state: &AppState) -> bool {
    #[cfg(target_os = "linux")]
    { state.tls && unsafe { libc::geteuid() } != 0 }
    #[cfg(not(target_os = "linux"))]
    { let _ = state; false }
}

pub fn router(state: AppState) -> Router {
    use api::*;
    let _ = state.rt.monitor_read.set(monitor::model_view);
    let api = Router::new()
        .merge(agents::routes())
        .merge(kurucho::routes())
        .merge(remote::routes())
        .merge(usage::routes())
        .merge(web_update::routes())
        .route("/state", get(get_state))
        .route("/me/ui", get(get_ui_prefs).put(put_ui_prefs))
        .route("/setup", post(setup))
        .route("/login", post(login))
        .route("/recover", post(recover))
        .route("/logout", post(logout))
        .route("/password", post(change_password))
        .route("/recovery-key", post(rotate_recovery))
        .route("/users", get(list_users).post(add_user))
        .route("/users/{id}", put(update_user).delete(delete_user))
        .route("/workspaces/{id}/owner", put(set_owner))
        .route("/workspaces/{id}/name", put(rename_workspace))
        .route("/engines", get(get_engines).put(put_engines))
        .route("/engines/check", post(check_engines))
        .route("/engines/entry", post(upsert_engine))
        .route("/engines/models", post(list_models))
        .route("/engines/entry/{id}", axum::routing::delete(delete_engine))
        .route("/claude", get(claude_status))
        .route("/claude/latest", get(claude_latest))
        .route("/claude/install", post(claude_install))
        .route("/claude/login", post(claude_login))
        .route("/claude/login/code", post(claude_login_code))
        .route("/claude/login/cancel", post(claude_login_cancel))
        .route("/claude/logout", post(claude_logout))
        .route("/codex", get(codex_status))
        .route("/codex/latest", get(codex_latest))
        .route("/codex/install", post(codex_install))
        .route("/codex/repair", post(codex_repair))
        .route("/codex/login", post(codex_login))
        .route("/codex/login/cancel", post(codex_login_cancel))
        .route("/codex/logout", post(codex_logout))
        .route("/github", get(github_connections).put(connect_github))
        .route("/github/{revision}", axum::routing::delete(disconnect_github))
        .route("/github/device", post(begin_github))
        .route("/github/device/{revision}", post(poll_github).delete(cancel_github))
        .route("/github/{revision}/repositories", get(github_repositories))
        .route("/github/{revision}/access", put(assign_github))
        .route("/github/{revision}/test", post(test_github))
        .route("/secrets", get(list_secrets))
        .route("/secrets/{name}", put(put_secret).delete(delete_secret))
        .route("/skills", get(list_skills))
        .route("/skill-library/export", get(export_skills))
        .route(
            "/skill-library/import",
            post(import_skills).layer(axum::extract::DefaultBodyLimit::max(
                kk_agent::skill_transfer::MAX_BYTES + 1024,
            )),
        )
        .route("/skill-rules", put(put_skill_rules))
        .route("/prompts", get(list_prompts))
        .route("/prompts/{name}", put(save_prompt).delete(delete_prompt))
        .route("/workspaces/{id}/inspector", get(inspector))
        .route("/workspaces/{id}/diagnostics", get(diagnostics))
        .route("/export", get(export::export))
        .route("/workspaces/{id}/ledger", get(get_ledger).post(put_ledger))
        .route(
            "/workspaces/{id}/checkpoints",
            get(list_checkpoints).post(create_checkpoint),
        )
        .route("/workspaces/{id}/checkpoints/{cp}/rewind", post(rewind))
        .route(
            "/workspaces/{id}/messages/{seq}/rewind",
            post(rewind_message),
        )
        .route("/workspaces/{id}/references", put(put_references))
        .route("/skills/{name}/history", get(skill_history))
        .route("/skills/{name}", put(put_skill).delete(delete_skill))
        .route("/evals", get(list_evals))
        .route("/evals/run", post(run_evals))
        .route("/evals/cancel", post(cancel_evals))
        .route("/evals/reports/delete", post(delete_reports))
        .route("/evals/reports/{id}/actions", get(eval_actions))
        .route("/evals/reports/{id}/{case}/{run}/reply", get(eval_reply))
        .route(
            "/evals/{id}",
            get(get_eval).put(put_eval).delete(delete_eval),
        )
        .route("/templates", get(list_templates))
        .route("/doctor", get(doctor))
        .route("/vm-check", get(get_vm_check).post(start_vm_check))
        .route("/vm-check/cancel", post(cancel_vm_check))
        .route("/workspaces", get(list_workspaces).post(create_workspace))
        .route(
            "/workspaces/{id}",
            get(get_workspace).delete(delete_workspace),
        )
        .route(
            "/workspaces/{id}/settings",
            put(put_settings).patch(patch_settings),
        )
        .route("/workspaces/{id}/export/markdown", post(markdown::export))
        .route("/workspaces/{id}/events", get(get_events))
        .route("/workspaces/{id}/replies/{seq}/read", put(mark_reply_read))
        .route("/workspaces/{id}/messages", post(post_message))
        .route("/workspaces/{id}/stop", post(stop_agent))
        .route("/workspaces/{id}/skills", get(workspace_skills))
        .route(
            "/workspaces/{id}/skills/{name}/{action}",
            post(workspace_skill_action),
        )
        .route("/workspaces/{id}/approvals/{apid}", post(resolve_approval))
        .route("/workspaces/{id}/files", get(files::get_files))
        .route("/workspaces/{id}/files/op", post(files::file_op))
        .route(
            "/workspaces/{id}/files/content",
            // Uploads can be large; they stream to disk.
            put(files::put_content).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route("/workspaces/{id}/download", get(files::download))
        .route("/workspaces/{id}/state", get(get_world_state))
        .route("/workspaces/{id}/envs/{name}/{action}", post(env_action))
        .route("/ws", get(ws_handler));
    #[cfg(target_os = "linux")]
    let api = api
        .route("/terminal", get(terminal::upgrade))
        .route("/screen", get(screen::upgrade));
    Router::new()
        .nest("/api", api)
        .fallback(static_handler)
        .with_state(state)
        .layer(axum::middleware::map_response(security_headers))
}

async fn security_headers(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    h.insert(header::X_FRAME_OPTIONS, "DENY".parse().unwrap());
    h.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    res
}

async fn static_handler(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    let (file, name) = match Assets::get(path) {
        Some(f) => (f, path.to_string()),
        // Single-page app: unknown routes get index.html.
        None if !path.starts_with("api/") && !path.contains('.') => match Assets::get("index.html")
        {
            Some(f) => (f, "index.html".into()),
            None => return StatusCode::NOT_FOUND.into_response(),
        },
        None => return StatusCode::NOT_FOUND.into_response(),
    };
    let mime = mime_guess::from_path(&name).first_or_octet_stream();
    let cache = if name.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    (
        [
            (header::CONTENT_TYPE, mime.as_ref().to_string()),
            (header::CACHE_CONTROL, cache.to_string()),
        ],
        file.data,
    )
        .into_response()
}

async fn ws_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let Some((token, uid)) = st.sessions.check(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    // Refuse cross-site WebSocket connections.
    if let (Some(origin), Some(host)) = (headers.get(header::ORIGIN), headers.get(header::HOST)) {
        let o = origin.to_str().unwrap_or("");
        let h = host.to_str().unwrap_or("");
        if !o.ends_with(&format!("://{h}")) {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    ws.on_upgrade(move |socket| live(socket, st, token, uid))
}

/// Whether a live message may go to this user: admins get everything;
/// members get their own workspaces' messages and the global ones that
/// aren't admin business. The role is looked up per message, so a change
/// applies at once.
async fn visible(
    st: &AppState,
    uid: &str,
    owners: &mut HashMap<String, String>,
    m: &kk_agent::LiveMsg,
) -> Option<serde_json::Value> {
    let user = st.rt.user(uid)?;
    if let kk_agent::Live::Reply { admin: Some(recipient), .. } = &m.body {
        if recipient != uid || !user.is_admin() { return None; }
    }
    let mut v = serde_json::to_value(m).ok()?;
    if user.is_admin() {
        return Some(v);
    }
    match &m.workspace_id {
        Some(id) => {
            if !owners.contains_key(id) {
                let owner = st
                    .rt
                    .workspace(id)
                    .await
                    .map(|w| w.owner())
                    .unwrap_or_default();
                owners.insert(id.clone(), owner);
            }
            (owners[id] == uid).then_some(v)
        }
        None => match &m.body {
            kk_agent::Live::Eval { .. } | kk_agent::Live::EvalFailed => None,
            kk_agent::Live::EngineActivity { id, .. } => {
                st.rt.engines().await.engines.iter()
                    .any(|e| e.shared && &e.id == id)
                    .then_some(v)
            }
            kk_agent::Live::EngineHealth { health } => {
                let shared: Vec<String> = st
                    .rt
                    .engines()
                    .await
                    .engines
                    .into_iter()
                    .filter(|e| e.shared)
                    .map(|e| e.id)
                    .collect();
                let h: Vec<_> = health.iter().filter(|h| shared.contains(&h.id)).collect();
                v["health"] = serde_json::to_value(h).ok()?;
                Some(v)
            }
            _ => Some(v),
        },
    }
}

async fn live(mut socket: WebSocket, st: AppState, token: String, uid: String) {
    let mut rx = st.rt.live.subscribe();
    let mut owners: HashMap<String, String> = HashMap::new();
    let is_admin = st.rt.user(&uid).is_some_and(|u| u.is_admin());
    let mut health = st.rt.health().await;
    if !is_admin {
        let shared: Vec<String> = st
            .rt
            .engines()
            .await
            .engines
            .into_iter()
            .filter(|e| e.shared)
            .map(|e| e.id)
            .collect();
        health.retain(|h| shared.contains(&h.id));
    }
    let hello =
        serde_json::json!({"live": "hello", "locked": st.rt.is_locked().await, "health": health});
    if socket
        .send(Message::Text(hello.to_string().into()))
        .await
        .is_err()
    {
        return;
    }
    loop {
        tokio::select! {
            msg = rx.recv() => match msg {
                Ok(m) => {
                    // The session may have ended (logout, removed user).
                    if st.sessions.peek(&token).is_none() { break; }
                    if matches!(m.body, kk_agent::Live::WorkspacesChanged) { owners.clear(); }
                    let Some(v) = visible(&st, &uid, &mut owners, &m).await else { continue };
                    if socket.send(Message::Text(v.to_string().into())).await.is_err() { break; }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    // The UI re-fetches events after this.
                    if socket.send(Message::Text(r#"{"live":"resync"}"#.into())).await.is_err() { break; }
                }
                Err(_) => break,
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            }
        }
    }
}

/// Serve until SIGINT/SIGTERM, then stop agent runs so they resume next time.
pub async fn serve(rt: Arc<Runtime>, opts: ServeOpts) -> Result<()> {
    let sessions = Arc::new(Sessions::new(opts.setup_code));
    let state = AppState {
        rt: rt.clone(),
        sessions: sessions.clone(),
        tls: opts.tls,
        evals: Default::default(),
    };
    activity::spawn_writer(rt.clone(), state.evals.clone());
    let app = router(state).into_make_service();
    agents::start(rt.clone());
    kurucho::start(rt.clone());
    let handle = axum_server::Handle::new();
    let h2 = handle.clone();
    let rt2 = rt.clone();
    let active_sessions = sessions.clone();
    tokio::spawn(async move {
        shutdown_signal().await;
        tracing::info!(
            "shutting down: pausing agent runs (they resume on next start) and stopping VMs"
        );
        active_sessions.clear();
        rt2.shutdown().await;
        h2.graceful_shutdown(Some(std::time::Duration::from_secs(5)));
    });
    if opts.tls {
        kk_core::crypto::install();
        let certs = tls::ensure(&rt.home.tls_dir())?;
        tracing::info!("TLS certificate SHA-256 fingerprint: {}", certs.fingerprint);
        tracing::info!("TLS 1.3 with post-quantum hybrid key exchange (X25519MLKEM768) preferred");
        let cfg = axum_server::tls_rustls::RustlsConfig::from_config(tls::server_config(&certs)?);
        axum_server::bind_rustls(opts.addr, cfg)
            .map(|inner| tls::KxAcceptor { inner })
            .handle(handle)
            .serve(app)
            .await?;
    } else {
        axum_server::bind(opts.addr)
            .handle(handle)
            .serve(app)
            .await?;
    }
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
}
