//! Admin controls for an existing Kido source installation. The worker runs
//! from the installed program, independent of the web server and terminal.
use crate::{
    api::{err, R},
    auth::Admin,
    AppState,
};
use axum::{
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

const HELPER: &str = include_str!("../../../assets/web_update.py");

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/software-update", get(status).post(action))
        .layer(DefaultBodyLimit::max(8192))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Check {},
    Build { ticket: String, password: String },
    Apply { ticket: String, activity: String },
    Discard { ticket: String },
}

fn helper(home: &Path, cache: &Path, op: &str) -> Command {
    let mut c = Command::new("python3");
    c.env_clear();
    for key in [
        "HOME",
        "USER",
        "LOGNAME",
        "PATH",
        "LANG",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "SSH_AUTH_SOCK",
        "RUSTUP_HOME",
        "CARGO_HOME",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "HTTPS_PROXY",
        "NO_PROXY",
    ] {
        if let Some(value) = std::env::var_os(key) {
            c.env(key, value);
        }
    }
    c.args(["-I", "-B", "-c", HELPER, op])
        .arg(home)
        .arg(cache)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    c
}

/// Local entry point for the exact job reserved by an authenticated request.
/// No operation is accepted from the command line without that reservation.
#[cfg(target_os = "linux")]
pub fn worker(home: &Path, cache: &Path, job: &str) -> anyhow::Result<()> {
    use std::os::unix::process::CommandExt;
    anyhow::ensure!(
        job.len() == 32 && job.bytes().all(|c| c.is_ascii_hexdigit()),
        "Invalid job"
    );
    // SAFETY: prctl applies only to this dedicated process and its descendants.
    anyhow::ensure!(
        unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } == 0,
        "Cannot start the update worker"
    );
    Err(helper(home, cache, "worker").arg(job).exec().into())
}

async fn activity(st: &AppState) -> (Vec<String>, String) {
    let evals = st.evals.lock().unwrap().is_some();
    let a = crate::activity::snapshot(&st.rt, evals).await;
    let mut active = a
        .agents
        .into_iter()
        .filter(|x| !matches!(x.state.as_str(), "paused" | "locked"))
        .map(|x| format!("{} · {}", x.workspace, x.agent))
        .collect::<Vec<_>>();
    if a.evals_running {
        active.push("Evaluation".into());
    }
    if a.vm_check_running {
        active.push("VM check".into());
    }
    if a.claude_install {
        active.push("Claude Code installation".into());
    }
    active.sort();
    let stamp = hex::encode(Sha256::digest(json!(active).to_string()));
    (active, stamp)
}

async fn permitted(st: &AppState) -> R<()> {
    if !crate::terminals_enabled(st) || st.rt.is_locked().await {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Use HTTPS and unlock KodoKuru as an admin on Linux.",
        ));
    }
    Ok(())
}

async fn run(st: &AppState, op: &str, ticket: &str) -> R {
    if !ticket.is_empty() && !(ticket.len() == 32 && ticket.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        return Err(err(StatusCode::BAD_REQUEST, "Check the update again."));
    }
    let mut c = helper(&st.rt.home.root, &st.rt.home.cache, op);
    c.arg(std::process::id().to_string()).arg(ticket);
    let failure = || {
        err(StatusCode::SERVICE_UNAVAILABLE, "Cannot run the updater. Check Python 3.10 or later and the launcher in a separate terminal.")
    };
    let proc = tokio::process::Command::from(c).kill_on_drop(true).output();
    let output = tokio::time::timeout(Duration::from_secs(80), proc)
        .await
        .map_err(|_| failure())?
        .map_err(|_| failure())?;
    if !output.status.success() {
        return Err(failure());
    }
    let mut data: Value = serde_json::from_slice(&output.stdout).map_err(|_| failure())?;
    if let Some(msg) = data["error"].as_str() {
        return Err(err(StatusCode::CONFLICT, msg));
    }
    if data["phase"] == "ready" {
        let (active, stamp) = activity(st).await;
        data["active"] = json!(active);
        data["activity"] = json!(stamp);
    }
    Ok(Json(data))
}

async fn status(State(st): State<AppState>, _: Admin) -> R {
    permitted(&st).await?;
    run(&st, "status", "").await
}

async fn action(State(st): State<AppState>, Admin(admin): Admin, Json(request): Json<Action>) -> R {
    permitted(&st).await?;
    let (op, ticket) = match request {
        Action::Check {} => ("check", String::new()),
        Action::Build { ticket, password } => {
            tokio::time::sleep(st.sessions.backoff()).await;
            let ok = st
                .rt
                .with_users(|v| v.login(&admin.user.name, &password))
                .await?
                .is_some_and(|u| u.id == admin.user.id && u.is_admin());
            st.sessions.record(ok);
            if !ok {
                return Err(err(
                    StatusCode::FORBIDDEN,
                    "Check your KodoKuru admin password.",
                ));
            }
            ("build", ticket)
        }
        Action::Apply {
            ticket,
            activity: reviewed,
        } => {
            if activity(&st).await.1 != reviewed {
                return Err(err(
                    StatusCode::CONFLICT,
                    "Active work changed. Review it before restarting.",
                ));
            }
            ("apply", ticket)
        }
        Action::Discard { ticket } => ("discard", ticket),
    };
    if st.sessions.peek(&admin.token).as_ref() != Some(&admin.user.id)
        || !st.rt.user(&admin.user.id).is_some_and(|u| u.is_admin())
        || st.rt.is_locked().await
    {
        return Err(err(StatusCode::FORBIDDEN, "Sign in again as an admin."));
    }
    tracing::info!(operation = op, "admin software update request");
    run(&st, op, &ticket).await
}
