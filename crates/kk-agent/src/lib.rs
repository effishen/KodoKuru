//! The KodoKuru agent runtime: one agent per workspace with skills loaded on
//! demand, fresh-context helpers for delegated tasks, tools, and the loop.

pub mod agent;
pub mod catalog;
pub mod claude;
pub mod claude_setup;
pub mod codex;
pub mod codex_setup;
pub mod context;
pub mod evals;
pub mod github;
pub mod mcp;
pub mod prompt;
pub mod refs;
pub mod runtime;
pub mod skills;
pub mod timing;
pub mod tools;
pub mod usage;
pub mod workspace;

pub use runtime::{EngineHealth, Runtime};
pub use workspace::{VmAction, Workspace};

use kk_core::Event;
use serde::Serialize;

/// Messages pushed to connected UIs.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "live", rename_all = "snake_case")]
pub enum Live {
    /// A persisted event.
    Event {
        event: Box<Event>,
    },
    /// A streamed fragment of an assistant turn (not persisted).
    /// `waiting` (request sent, prompt being processed) or `generating`.
    Phase {
        agent_id: String,
        phase: String,
    },
    Delta {
        agent_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
    },
    /// Progress output from an environment (VM creation, provisioning…).
    EnvLog {
        name: String,
        line: String,
    },
    EngineHealth {
        health: Vec<EngineHealth>,
    },
    /// Progress of an eval run.
    Eval {
        report: Box<kk_core::eval::EvalReport>,
    },
    EvalFailed,
    Lock {
        locked: bool,
    },
    WorkspacesChanged,
    /// Invalidate cached settings for this workspace only.
    SettingsChanged,
    /// No engine names or credentials. Each caller reloads their own catalog.
    EnginesChanged,
    /// No names or contents, just a request to refresh the shared library.
    SkillsChanged,
    /// VM check progress (`line`) or its outcome (`result`).
    VmCheck {
        running: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        line: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        result: Option<Box<kk_env::vmcheck::VmCheck>>,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveMsg {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(flatten)]
    pub body: Live,
}

/// Prompt profile names: lowercase letters, digits and dashes.
pub fn valid_profile_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 40
        && n.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Ledger helpers for the server (the tool module is private).
pub fn tools_ledger_kind(s: &str) -> anyhow::Result<kk_core::LedgerKind> {
    tools::ledger::kind_of(s)
}

pub fn ledger_upsert(
    ws: &Workspace,
    e: kk_core::LedgerItem,
) -> anyhow::Result<kk_core::LedgerItem> {
    tools::ledger::upsert(ws, e)
}
