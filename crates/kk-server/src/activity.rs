//! What the running KodoKuru is doing, for `kodokuru.sh` and `kodokuru
//! status`: written to `<home>/run/activity.json` (mode 0600) every couple
//! of seconds while something changes, so the command line can tell you
//! what a restart would interrupt without logging in.

use kk_agent::Runtime;
use kk_core::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Activity {
    pub updated: Option<chrono::DateTime<chrono::Utc>>,
    /// The vault is locked: nothing can run until someone logs in.
    pub locked: bool,
    pub agents: Vec<AgentActivity>,
    pub evals_running: bool,
    pub vm_check_running: bool,
    /// Claude Code being installed or updated.
    pub claude_install: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentActivity {
    pub workspace: String,
    pub agent: String,
    /// working | queued | waiting_engine | waiting_approval | locked | paused
    pub state: String,
    pub engine: String,
    pub detail: String,
}

pub async fn snapshot(rt: &Arc<Runtime>, evals_running: bool) -> Activity {
    // Locked only once set up (before that, the setup code is shown).
    let locked = rt.vault_exists() && rt.is_locked().await;
    let mut agents = Vec::new();
    for ws in rt.workspaces().await {
        let Ok(list) = ws.agents() else { continue };
        let settings = ws.settings();
        for a in list {
            let state = ws
                .store()
                .run_state(&a.id)
                .ok()
                .flatten()
                .unwrap_or(RunState::Idle);
            let (state, detail) = match state {
                // Nothing runs while locked: it continues after login.
                RunState::Running | RunState::WaitingEngine { .. } if locked => {
                    ("locked", String::new())
                }
                RunState::Running => ("working", String::new()),
                RunState::WaitingEngine {
                    reason,
                    queued: true,
                    ..
                } => ("queued", reason),
                RunState::WaitingEngine { reason, .. } => ("waiting_engine", reason),
                RunState::WaitingApproval => (
                    "waiting_approval",
                    ws.pending_approvals()
                        .first()
                        .and_then(|p| p["summary"].as_str().map(str::to_string))
                        .unwrap_or_default(),
                ),
                RunState::Locked => ("locked", String::new()),
                RunState::Paused { reason } => ("paused", reason),
                RunState::Idle | RunState::Stopped | RunState::Error { .. } => continue,
            };
            let choice = a.engine.clone().or_else(|| {
                if a.is_main() {
                    None
                } else {
                    settings.helper_engine.clone()
                }
            });
            let engine = rt
                .chat_engine(&settings, choice.as_deref())
                .await
                .map(|e| e.id)
                .unwrap_or_else(|_| "?".into());
            agents.push(AgentActivity {
                workspace: ws.name(),
                agent: a.name.clone(),
                state: state.into(),
                engine,
                detail,
            });
        }
    }
    Activity {
        updated: Some(chrono::Utc::now()),
        locked,
        agents,
        evals_running,
        vm_check_running: rt.vm_check_running(),
        claude_install: rt.claude.job().state == "running",
    }
}

/// Keep `run/activity.json` current until the process ends.
pub fn spawn_writer(
    rt: Arc<Runtime>,
    evals: Arc<std::sync::Mutex<Option<tokio_util::sync::CancellationToken>>>,
) {
    tokio::spawn(async move {
        let path = rt.home.run_dir().join("activity.json");
        let mut last: Option<Activity> = None;
        let mut written = std::time::Instant::now();
        loop {
            let running = evals.lock().unwrap().is_some();
            let mut a = snapshot(&rt, running).await;
            let same = last.as_ref().is_some_and(|l| {
                Activity {
                    updated: None,
                    ..l.clone()
                } == Activity {
                    updated: None,
                    ..a.clone()
                }
            });
            // Rewrite on change, and every 30 s so readers can tell it's live.
            if !same || written.elapsed() > Duration::from_secs(30) {
                a.updated = Some(chrono::Utc::now());
                if let Ok(json) = serde_json::to_vec_pretty(&a) {
                    let _ = kk_home::fsutil::write_atomic_mode(&path, &json, Some(0o600));
                }
                written = std::time::Instant::now();
                last = Some(a);
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}
