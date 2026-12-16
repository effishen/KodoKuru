//! The append-only event log. Everything that happens in a workspace is an
//! event; the UI replays events and agent conversations are rebuilt from them.

use serde::{Deserialize, Serialize};

use crate::{ChecklistItem, Task};

/// Who produced something.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Sender {
    User,
    Agent {
        id: String,
    },
    /// KodoKuru itself (nudges, completion checks, interruption notices).
    Harness,
    /// The agent of another workspace: a question to this workspace, or
    /// the answer to a question that this workspace asked.
    Workspace {
        id: String,
        name: String,
        /// An answer to this workspace's question (else: a question).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        answer: bool,
    },
}

impl Sender {
    pub fn agent(id: impl Into<String>) -> Self {
        Sender::Agent { id: id.into() }
    }
    pub fn agent_id(&self) -> Option<&str> {
        match self {
            Sender::Agent { id } => Some(id),
            _ => None,
        }
    }
}

/// Whether the event is part of the user-facing conversation or internal
/// team activity. The user can always see internal events in the UI; the
/// flag lets views (e.g. a game "table") hide them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    #[default]
    Public,
    Internal,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Raw JSON arguments as produced by the model.
    pub arguments: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Usage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    #[serde(default)]
    pub elapsed_ms: u64,
    /// Until the first output: prompt processing (prefill) plus the trip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<u64>,
    /// How long each part of the reply took to stream, for tokens/s.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<SectionSpeed>,
}

/// One part of a streamed reply: `thinking`, `reply` or `tool_calls`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionSpeed {
    pub kind: String,
    /// From its first to its last streamed piece.
    pub ms: u64,
    pub tokens: u32,
    /// `tokens` is estimated: the server's completion count shared out by
    /// length, or ~4 characters per token when the server reports none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub estimated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    /// The workspace's agent; the one the user talks to.
    Main,
    /// A fresh-context helper doing one delegated task; its final reply is
    /// returned to the parent as a tool result.
    Helper,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentInfo {
    pub id: String,
    pub name: String,
    pub kind: AgentKind,
    /// The agent that delegated to this helper.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Short description of the delegated task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// Skill preloaded into a helper.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,
    /// Engine override for a helper.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    pub created_by: Sender,
    /// May not change anything (independent reviewers, read-only helpers):
    /// enforced by the tool layer; commands run confined read-only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
}

impl AgentInfo {
    pub fn is_main(&self) -> bool {
        self.kind == AgentKind::Main
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MessageKind {
    Chat,
    /// The task given to a helper.
    Delegation,
    /// Harness control text (nudges, completion checks, review findings).
    Harness,
}

/// One line of a time summary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TimePhase {
    pub label: String,
    pub ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RunState {
    Idle,
    Running,
    /// Engine offline or busy; the run will continue when it is back.
    WaitingEngine {
        engine: String,
        reason: String,
        /// Waiting only for a free slot: the engine is up but serving as
        /// many requests as it may at once (its `max_concurrent`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        queued: bool,
    },
    WaitingApproval,
    /// Waiting for the vault to be unlocked.
    Locked,
    Stopped,
    Paused {
        reason: String,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventKind {
    WorkspaceCreated {
        name: String,
        template: String,
    },
    AgentCreated {
        agent: AgentInfo,
    },
    /// The agent loaded a skill's instructions (used for usage stats).
    SkillLoaded {
        skill: String,
    },
    /// A skill was created or changed in this workspace.
    SkillSaved {
        skill: String,
        by: Sender,
    },
    /// Input to an agent: from the user, another agent, or the harness.
    Message {
        to: String,
        from: Sender,
        text: String,
        kind: MessageKind,
    },
    /// A complete assistant turn (streamed deltas are not persisted).
    Assistant {
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
        #[serde(default)]
        tool_calls: Vec<ToolCall>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<Usage>,
        engine: String,
        /// The backend's finish reason (`stop`, `tool_calls`, `length`, …).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        finish_reason: Option<String>,
        /// Cut off (output limit or broken stream). Its tool calls, if any,
        /// were dropped unrun and are listed here by name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cut_off: Option<CutOff>,
    },
    ToolResult {
        call_id: String,
        name: String,
        output: String,
        is_error: bool,
    },
    Checklist {
        items: Vec<ChecklistItem>,
    },
    TaskUpsert {
        task: Task,
    },
    RunState {
        state: RunState,
    },
    ApprovalRequested {
        approval_id: String,
        call_id: String,
        tool: String,
        summary: String,
        arguments: String,
    },
    ApprovalResolved {
        approval_id: String,
        approved: bool,
        #[serde(default)]
        note: String,
        /// The arguments as the user edited them before approving.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arguments: Option<String>,
    },
    /// Older history of an agent summarised to fit the context window.
    Compaction {
        summary: String,
        /// Events with seq <= this are replaced by the summary.
        upto_seq: i64,
    },
    /// One model call, for the inference inspector: what was really sent
    /// (settings, limits, sizes) and how it ended. No prompt contents.
    LlmCall {
        /// `turn`, `self_check`, `compaction`.
        purpose: String,
        engine: String,
        model: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_tokens: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        temperature: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_effort: Option<String>,
        /// Request fields added from the engine's `extra`.
        #[serde(default)]
        extra_fields: Vec<String>,
        messages: u32,
        tools: u32,
        /// Characters in the request's messages and tool schemas.
        prompt_chars: u64,
        /// KodoKuru's estimate (the server's count is `prompt_tokens`).
        est_prompt_tokens: u32,
        context_window: u32,
        /// Tokens reported by the server; absent = not reported (unknown).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt_tokens: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        completion_tokens: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        finish_reason: Option<String>,
        /// `complete`, `length`, `filtered`, `incomplete`, or `error`.
        outcome: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first_token_ms: Option<u64>,
        elapsed_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// Saved request body (opt-in capture), relative to the workspace.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_file: Option<String>,
    },
    /// How the final reply of a run was verified. Only `pass` counts as
    /// verified; everything else is shown as such.
    Verification {
        status: VerificationStatus,
        /// `reviewer`, `self_check` or `none`.
        method: String,
        detail: String,
        /// The reviewer helper, when there was one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<String>,
    },
    /// A checkpoint of the workspace files was taken.
    Checkpoint {
        id: String,
        label: String,
        auto: bool,
        files: u32,
        bytes: u64,
    },
    /// Files were restored to a checkpoint. With `conversation`, the
    /// agent's conversation also goes back to `to_seq`: later events are
    /// hidden from it (kept in the log, shown as rewound in the UI).
    Rewind {
        checkpoint: String,
        to_seq: i64,
        conversation: bool,
        /// Checkpoint of the state before the rewind (to undo it).
        undo: String,
    },
    /// A file or folder the agent put in the conversation for the user (its
    /// result), shown as a card to open or download. Points at the live
    /// file in the workspace, not a copy.
    Attachment {
        /// `files` (the workspace files).
        root: String,
        path: String,
        #[serde(default)]
        caption: String,
        is_dir: bool,
        /// Size in bytes when attached (a folder: its files' total).
        size: u64,
    },
    /// KodoKuru shut down while this agent was mid-run (it resumes after the
    /// restart). Lets time summaries count the downtime as waiting.
    Shutdown {},
    /// How long a run took, added under its final reply (see
    /// `WorkspaceSettings::time_summary`). Times are measured by KodoKuru,
    /// not by the model. `phases` follow the agent's checklist when it kept
    /// one, otherwise model, tool and engine-wait time.
    TimeTaken {
        started: crate::Timestamp,
        ended: crate::Timestamp,
        total_ms: u64,
        /// Time spent waiting (all of `waits`); included in `total_ms`.
        /// Before `waits` existed: only approval waits, not in the total.
        waited_ms: u64,
        /// Working time, by phase.
        phases: Vec<TimePhase>,
        /// Waiting time, by kind (approval, busy engine, offline engine,
        /// restart, stopped or paused). Absent in older summaries.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        waits: Option<Vec<TimePhase>>,
    },
    /// An agent that runs on an external agent engine (Claude Code) has a
    /// conversation there too: its session id, and the last event of this
    /// log that has been sent to it (later messages are sent next time).
    ExternalSession {
        engine: String,
        session_id: String,
        upto: i64,
    },
    /// A new version of an engineering-ledger entry (the latest version of
    /// each id wins; nothing is deleted).
    LedgerEntry {
        entry: LedgerItem,
    },
    /// The user approved the agent's plan (plan-first workspaces): changes
    /// are allowed for this request, including verification and corrections.
    PlanApproved {
        plan: String,
    },
    /// Lossless first stage of compaction: large tool results with
    /// seq <= this are shown as references (readable with `recall`).
    ContextTrim {
        elide_upto: i64,
    },
    StateSet {
        key: String,
        value: serde_json::Value,
    },
    EnvState {
        name: String,
        state: String,
        #[serde(default)]
        detail: String,
    },
    Notice {
        level: String,
        text: String,
        /// A helper agent whose transcript explains this notice (e.g. a review).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VerificationStatus {
    /// Affirmative evidence the request is met.
    Pass,
    /// Problems were found and not resolved.
    Fail,
    /// The check ran but gave no clear answer.
    Inconclusive,
    /// The check could not run (missing skill, reviewer error, …).
    Unavailable,
    /// Verification is off, or nothing needed checking.
    NotReviewed,
    /// The agent is waiting for the user's answer.
    NeedsInput,
}

/// Durable engineering memory, independent of conversation summaries.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum LedgerKind {
    Requirement,
    Constraint,
    Decision,
    /// A known failure or bug.
    Failure,
    /// A regression test that must keep passing.
    RegressionTest,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LedgerItem {
    pub id: String,
    pub kind: LedgerKind,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    /// `active`, `resolved` (failures), `superseded`, `retired`.
    #[serde(default = "active")]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<String>,
    /// For regression tests: the command to run and what it must show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<String>,
    /// Event references (#seq) with the evidence.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<i64>,
    pub by: Sender,
    pub updated: crate::Timestamp,
}

fn active() -> String {
    "active".into()
}

/// Why an assistant reply was cut off, and what was not run because of it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CutOff {
    /// `length` (output limit) or `incomplete: <why>` (stream broke).
    pub reason: String,
    /// Names of tool calls that were incomplete and therefore not run.
    #[serde(default)]
    pub dropped_calls: Vec<String>,
}

/// A persisted event.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub seq: i64,
    pub ts: crate::Timestamp,
    /// The agent whose timeline this belongs to, if any.
    pub agent_id: Option<String>,
    pub visibility: Visibility,
    #[serde(flatten)]
    pub kind: EventKind,
}

/// An event before it has been assigned a sequence number.
#[derive(Debug, Clone)]
pub struct NewEvent {
    pub agent_id: Option<String>,
    pub visibility: Visibility,
    pub kind: EventKind,
}

impl NewEvent {
    pub fn new(agent_id: Option<&str>, kind: EventKind) -> Self {
        Self {
            agent_id: agent_id.map(str::to_string),
            visibility: Visibility::Public,
            kind,
        }
    }
    pub fn internal(mut self) -> Self {
        self.visibility = Visibility::Internal;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_json_shape() {
        let e = Event {
            seq: 1,
            ts: crate::now(),
            agent_id: Some("a-1".into()),
            visibility: Visibility::Public,
            kind: EventKind::Message {
                to: "a-1".into(),
                from: Sender::User,
                text: "hi".into(),
                kind: MessageKind::Chat,
            },
        };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["type"], "message");
        assert_eq!(v["from"]["kind"], "user");
        let back: Event = serde_json::from_value(v).unwrap();
        assert_eq!(back.kind, e.kind);
    }
}
