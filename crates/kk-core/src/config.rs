//! Configuration files that live in the home folder or a workspace.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// ---------------------------------------------------------------- engines

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum EngineKind {
    #[default]
    Chat,
    Tts,
    Image,
    Stt,
    Embeddings,
}

impl EngineKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            EngineKind::Chat => "chat",
            EngineKind::Tts => "tts",
            EngineKind::Image => "image",
            EngineKind::Stt => "stt",
            EngineKind::Embeddings => "embeddings",
        }
    }
}

/// How tool calls are exchanged with a chat engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ToolCallMode {
    /// OpenAI `tools` / `tool_calls` fields. Text fallbacks are still parsed.
    #[default]
    Native,
    /// Tools are described in the system prompt and parsed from
    /// `<tool_call>{...}</tool_call>` blocks in the reply.
    Text,
}

/// How KodoKuru talks to a chat engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EngineBackend {
    /// An OpenAI-compatible server; KodoKuru runs the agent loop and makes
    /// every model call itself.
    #[default]
    Openai,
    /// The official Claude Code CLI (`claude`), run unmodified in a sandbox.
    /// Claude Code runs the agent loop; KodoKuru provides the workspace,
    /// its tools (over MCP), permissions, checkpoints and verification.
    /// Signs in with the user's own Claude subscription (`kodokuru claude
    /// login`) or, when `api_key` is set, an Anthropic API key.
    ClaudeCode,
    /// OpenAI's Codex CLI (`codex`), run unmodified in a sandbox, the same
    /// way as Claude Code. Signs in with the user's own ChatGPT plan
    /// (device-code sign-in from the web UI) or, when `api_key` is set, an
    /// OpenAI API key.
    Codex,
}

impl EngineBackend {
    /// An agent program (Claude Code, Codex) runs whole agent turns itself;
    /// KodoKuru can't make single model calls through it.
    pub fn is_agent_program(self) -> bool {
        matches!(self, EngineBackend::ClaudeCode | EngineBackend::Codex)
    }
}

/// One entry in the global engine catalog (`engines.toml`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineConfig {
    /// Set only after checking an explicitly selected local fallback.
    #[serde(skip)]
    pub local_fallback: bool,
    pub id: String,
    #[serde(default)]
    pub kind: EngineKind,
    /// `openai` (default), `claude_code` or `codex`.
    #[serde(default, skip_serializing_if = "is_default_backend")]
    pub backend: EngineBackend,
    /// OpenAI-compatible base URL, e.g. `http://10.0.0.20:8000/v1`. For
    /// `claude_code`: optional Anthropic API base URL (`ANTHROPIC_BASE_URL`),
    /// e.g. for a gateway.
    #[serde(default)]
    pub base_url: String,
    /// `claude_code`/`codex` only: path of the `claude`/`codex` program (empty = find it
    /// on PATH).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// Model name sent in requests.
    #[serde(default)]
    pub model: String,
    /// `secret:<name>` reference into the vault, `env:<VAR>`, or empty.
    #[serde(default)]
    pub api_key: String,
    /// Context size in tokens. 0 (unset) means what the server reports, or
    /// 32768 if it reports nothing. When set and the server reports less,
    /// the server's value wins.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub context_window: u32,
    #[serde(default = "default_max_output")]
    pub max_output_tokens: u32,
    /// How many requests this engine may serve at once.
    #[serde(default = "one")]
    pub max_concurrent: u32,
    #[serde(default)]
    pub tool_call_mode: ToolCallMode,
    /// Optional `reasoning_effort` passed to the backend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    /// Levels reported for this model on the last save. Absent = unknown,
    /// empty = do not apply a workspace thinking override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported_efforts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// Members (users who aren't admins) may use this engine in their
    /// workspaces. Admins can use every engine.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
    /// Free text the lead agent reads when choosing engines.
    #[serde(default)]
    pub notes: String,
    /// `local`, `free`, `paid`… informational; `paid` engines can require approval.
    #[serde(default = "default_cost")]
    pub cost: String,
    /// Default voice for TTS engines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    /// Extra JSON merged into every request body (backend-specific options
    /// such as `top_k`, `min_p`, `chat_template_kwargs`). Fields KodoKuru
    /// controls are rejected (see [`RESERVED_EXTRA`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, toml::Value>,
    /// Fraction of the context window kept free for token-estimate error.
    #[serde(default = "default_headroom")]
    pub context_headroom: f32,
    /// Seconds to establish a connection.
    #[serde(default = "default_connect_timeout")]
    pub connect_timeout_secs: u64,
    /// Seconds to wait for the first token (covers prompt processing /
    /// prefill, which is slow for long prompts on local hardware).
    #[serde(default = "default_first_token_timeout")]
    pub first_token_timeout_secs: u64,
    /// Seconds without any data once generation has started.
    #[serde(default = "default_idle_timeout")]
    pub idle_timeout_secs: u64,
    /// Which earlier reasoning is sent back to the model (see the backend's
    /// documentation: some require it across tool calls, others discard it).
    #[serde(default)]
    pub reasoning_history: ReasoningHistory,
    /// Message field used to send reasoning back (`reasoning_content` for
    /// vLLM/DeepSeek-style servers, `reasoning` for others).
    #[serde(default = "default_reasoning_field")]
    pub reasoning_field: String,
    /// Instructions appended to the system prompt for this model (e.g.
    /// model-specific switches). Prompts never change permissions.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt_append: String,
    /// Ask for token usage in streamed replies (`stream_options`). Turn off
    /// for servers that reject the field.
    #[serde(default = "yes")]
    pub stream_usage: bool,
}

/// Which earlier reasoning goes back into requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningHistory {
    /// Never (what most chat templates do themselves).
    #[default]
    None,
    /// Reasoning of the assistant turns since the last user message, i.e.
    /// within the current tool-calling loop (interleaved-thinking models).
    ToolLoop,
    /// All earlier reasoning.
    All,
}

/// Request fields KodoKuru sets itself; `extra` may not override them,
/// because that would silently break budgeting or the protocol.
pub const RESERVED_EXTRA: &[(&str, &str)] = &[
    ("model", "set `model`"),
    ("messages", "KodoKuru builds the messages"),
    ("stream", "KodoKuru always streams"),
    ("tools", "KodoKuru sends the tools"),
    ("tool_choice", "KodoKuru decides tool use"),
    (
        "max_tokens",
        "set `max_output_tokens` so context budgeting stays correct",
    ),
    (
        "max_completion_tokens",
        "set `max_output_tokens` so context budgeting stays correct",
    ),
    ("temperature", "set `temperature`"),
    ("reasoning_effort", "set `reasoning_effort`"),
    ("response_format", "KodoKuru sets it for control calls"),
    ("stream_options", "set `stream_usage`"),
];

/// The limits KodoKuru actually uses for an engine, with where they came
/// from, so they can be shown to the user.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EngineLimits {
    pub context_window: u32,
    /// `configured`, `backend` (what the server reports) or `fallback`.
    pub context_source: String,
    pub max_output_tokens: u32,
    pub headroom_tokens: u32,
    /// Prompt tokens allowed before KodoKuru compacts.
    pub prompt_budget: u32,
    pub notes: Vec<String>,
}

impl EngineConfig {
    pub fn validate(&self) -> anyhow::Result<()> {
        if let Some(levels) = &self.supported_efforts {
            anyhow::ensure!(
                levels.len() <= 64 && levels.iter().all(|v| valid_effort(v)),
                "engine `{}`: invalid effort list",
                self.id
            );
            anyhow::ensure!(
                self.reasoning_effort
                    .as_ref()
                    .is_none_or(|e| levels.contains(e)),
                "engine `{}`: choose an effort this model supports or use Default",
                self.id
            );
        }
        if self.backend.is_agent_program() {
            // Claude Code and Codex take no sampling parameters; refuse
            // rather than silently ignore them.
            anyhow::ensure!(
                self.kind == EngineKind::Chat,
                "engine `{}`: backend {:?} must be a chat engine",
                self.id,
                self.backend
            );
            anyhow::ensure!(
                self.temperature.is_none() && self.extra.is_empty(),
                "engine `{}`: remove temperature and extra parameters for this agent program",
                self.id
            );
            if let Some(e) = &self.reasoning_effort {
                anyhow::ensure!(
                    valid_effort(e)
                        && (self.backend != EngineBackend::ClaudeCode
                            || self.supported_efforts.is_some()
                            || CLAUDE_EFFORTS.contains(&e.as_str())),
                    "engine `{}`: choose a supported reasoning effort or use Default",
                    self.id
                );
            }
            anyhow::ensure!(
                self.base_url.is_empty()
                    || self.base_url.starts_with("https://")
                    || self.base_url.starts_with("http://127.0.0.1")
                    || self.base_url.starts_with("http://localhost"),
                "engine `{}`: use an HTTPS base URL or a local http://127.0.0.1 gateway",
                self.id
            );
            return Ok(());
        }
        for (k, why) in RESERVED_EXTRA {
            anyhow::ensure!(
                !self.extra.contains_key(*k),
                "engine `{}`: `extra.{k}` is not allowed: {why}",
                self.id
            );
        }
        anyhow::ensure!(
            (0.0..=0.5).contains(&self.context_headroom),
            "engine `{}`: context_headroom must be between 0 and 0.5",
            self.id
        );
        anyhow::ensure!(
            self.context_window == 0 || self.context_window >= 2048,
            "engine `{}`: context_window must be at least 2048 (or left out to use what the server reports)",
            self.id
        );
        anyhow::ensure!(
            self.max_output_tokens >= 256,
            "engine `{}`: max_output_tokens must be at least 256",
            self.id
        );
        if self.context_window > 0 {
            anyhow::ensure!(
                self.max_output_tokens <= self.context_window.saturating_sub(1024),
                "engine `{}`: max_output_tokens must be at most context_window - 1024 ({})",
                self.id,
                self.context_window.saturating_sub(1024)
            );
        }
        anyhow::ensure!(
            self.connect_timeout_secs > 0
                && self.first_token_timeout_secs > 0
                && self.idle_timeout_secs > 0,
            "engine `{}`: timeouts must be positive",
            self.id
        );
        anyhow::ensure!(
            !self.reasoning_field.trim().is_empty(),
            "engine `{}`: reasoning_field is empty",
            self.id
        );
        Ok(())
    }

    /// Effective limits, given the context size the backend reports (if any).
    /// A configured size wins unless the server reports a smaller one; with
    /// none configured, the server's size is used, else [`FALLBACK_CONTEXT`].
    pub fn limits(&self, backend_context: Option<u32>) -> EngineLimits {
        let mut notes = Vec::new();
        let backend = backend_context.filter(|b| *b > 0);
        let (context, source) = match (self.context_window, backend) {
            (0, Some(b)) => (b, "backend"),
            (0, None) => {
                notes.push(format!(
                    "No context size is set and the server didn't report one; assuming {FALLBACK_CONTEXT}. Set it in the engine's settings."
                ));
                (FALLBACK_CONTEXT, "fallback")
            }
            (c, Some(b)) if b < c => {
                notes.push(format!("The server reports a {b}-token context, smaller than the configured {c}; using {b}."));
                (b, "backend")
            }
            (c, _) => (c, "configured"),
        };
        let headroom = (context as f64 * self.context_headroom as f64) as u32;
        let usable = context.saturating_sub(headroom);
        // When a smaller backend window cannot accommodate the configured
        // reply, keep room for the system prompt and tools as well.
        let output = if self.max_output_tokens > usable.saturating_sub(1024) {
            self.max_output_tokens
                .min(usable / 2)
                .min(usable.saturating_sub(512))
        } else {
            self.max_output_tokens
        };
        let prompt_budget = usable.saturating_sub(output);
        if output < self.max_output_tokens {
            notes.push(format!(
                "With {context} tokens and {headroom} reserved, the output limit changes from {} to {output}.",
                self.max_output_tokens
            ));
        }
        EngineLimits {
            context_window: context,
            context_source: source.into(),
            max_output_tokens: output,
            headroom_tokens: headroom,
            prompt_budget,
            notes,
        }
    }
}

/// Context size assumed when none is configured and the server reports none.
pub const FALLBACK_CONTEXT: u32 = 32_768;

fn is_zero(v: &u32) -> bool {
    *v == 0
}
fn default_headroom() -> f32 {
    0.05
}
fn default_connect_timeout() -> u64 {
    10
}
fn default_first_token_timeout() -> u64 {
    1800
}
fn default_idle_timeout() -> u64 {
    300
}
fn default_reasoning_field() -> String {
    "reasoning_content".into()
}
fn default_max_output() -> u32 {
    8_192
}
fn one() -> u32 {
    1
}
fn default_cost() -> String {
    "local".into()
}

fn is_default_backend(b: &EngineBackend) -> bool {
    *b == EngineBackend::Openai
}

/// A bounded provider token, also safe as a single CLI argument.
pub fn valid_effort(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.len() <= 32
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

/// Choices for engines saved before model discovery or without metadata.
pub const THINKING_LEVELS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max"];

/// Compatibility mapping only when the provider supplied no list.
pub fn effort_for(level: &str, backend: &EngineBackend) -> String {
    let level = if THINKING_LEVELS.contains(&level) {
        level
    } else {
        "medium"
    };
    match backend {
        EngineBackend::ClaudeCode if matches!(level, "minimal" | "none") => "low".into(),
        EngineBackend::ClaudeCode => level.into(),
        _ if level == "max" => "high".into(),
        _ => level.into(),
    }
}

impl EngineConfig {
    /// This engine with the workspace's thinking level, if it chose one.
    pub fn with_thinking(mut self, settings: &WorkspaceSettings) -> Self {
        if let Some(level) = settings.thinking.as_deref().filter(|l| !l.is_empty()) {
            // Helpers can use a different model. Never send one model's
            // unsupported level to another, or round a reported level down.
            match &self.supported_efforts {
                Some(list) if list.iter().any(|e| e == level) => {
                    self.reasoning_effort = Some(level.to_owned())
                }
                None if THINKING_LEVELS.contains(&level) => {
                    self.reasoning_effort = Some(effort_for(level, &self.backend))
                }
                _ => {}
            }
        }
        self
    }
}

/// Effort levels Claude Code accepts (`--effort`).
pub const CLAUDE_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EnginesFile {
    /// Engine used by roles that do not name one.
    #[serde(default)]
    pub default_chat: String,
    #[serde(default, rename = "engine")]
    pub engines: Vec<EngineConfig>,
}

impl EnginesFile {
    pub fn get(&self, id: &str) -> Option<&EngineConfig> {
        self.engines.iter().find(|e| e.id == id)
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        let mut seen = std::collections::HashSet::new();
        for e in &self.engines {
            anyhow::ensure!(crate::valid_ident(&e.id), "invalid engine id {:?}", e.id);
            anyhow::ensure!(seen.insert(&e.id), "duplicate engine id {:?}", e.id);
            anyhow::ensure!(
                e.backend.is_agent_program()
                    || e.base_url.starts_with("http://")
                    || e.base_url.starts_with("https://"),
                "engine {}: base_url must start with http:// or https://",
                e.id
            );
            anyhow::ensure!(
                e.max_concurrent >= 1,
                "engine {}: max_concurrent must be >= 1",
                e.id
            );
            e.validate()?;
        }
        if !self.default_chat.is_empty() {
            let d = self.get(&self.default_chat).ok_or_else(|| {
                anyhow::anyhow!("default_chat {:?} is not defined", self.default_chat)
            })?;
            anyhow::ensure!(
                d.kind == EngineKind::Chat,
                "default_chat must be a chat engine"
            );
        }
        Ok(())
    }
}

// -------------------------------------------------------------- templates

/// A kind of workspace: which skills it has, which are always loaded, its
/// environments and settings. There is one agent per workspace; templates
/// shape it with skills rather than with a team of agents.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Template {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Display name of the workspace's agent.
    #[serde(default = "default_agent_name")]
    pub agent_name: String,
    /// Skills copied into the workspace (available via `use_skill`).
    #[serde(default)]
    pub skills: Vec<String>,
    /// Skills whose instructions are always in the agent's prompt.
    #[serde(default)]
    pub preload: Vec<String>,
    #[serde(default)]
    pub settings: WorkspaceSettings,
    #[serde(default, rename = "environment")]
    pub environments: Vec<EnvRecipe>,
    /// Extra text added to the agent's prompt in this kind of workspace.
    #[serde(default)]
    pub workspace_prompt: String,
}

fn default_agent_name() -> String {
    "KodoKuru".into()
}

// ------------------------------------------------------------- workspaces

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Policy {
    #[default]
    Auto,
    Ask,
}

/// Publishing to the installation-wide library is separate from local edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SkillPublishing {
    Disabled,
    #[default]
    Ask,
    Auto,
}

/// When KodoKuru adds a "time taken" summary under a run's final reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TimeSummary {
    Off,
    /// Runs that were long or extensive: two minutes or more, a checklist
    /// of two or more items, or eight or more tool calls.
    #[default]
    Long,
    Always,
}

/// The language style that agents write in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WritingStyle {
    /// ASD-STE100 Simplified Technical English, for at least 80% of the
    /// text (replies, reports, documents, comments, commit messages).
    #[default]
    Ste,
    /// No style rule.
    Plain,
}

/// How a final reply is checked before it counts as done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Verification {
    /// No check.
    Off,
    /// The agent judges its own reply (COMPLETE / CONTINUE / NEEDS_INPUT).
    #[default]
    SelfCheck,
    /// A fresh-context reviewer helper checks the result independently,
    /// without seeing how it was produced.
    Reviewer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceSettings {
    /// Chat engine for the agent; empty means the global default.
    #[serde(default)]
    pub default_engine: String,
    /// Whether shell commands need approval.
    #[serde(default)]
    pub command_policy: Policy,
    /// Whether engines with `cost = "paid"` need approval per use.
    #[serde(default = "ask")]
    pub paid_engine_policy: Policy,
    /// Whether the agent may save new skills without approval.
    #[serde(default = "ask")]
    pub skill_policy: Policy,
    /// Automatic applies only to new, instruction-only skills on a trusted machine.
    #[serde(default)]
    pub skill_publishing: SkillPublishing,
    /// Whether VMs the agent proposes are created without approval.
    #[serde(default = "ask")]
    pub env_policy: Policy,
    /// Commands run only inside this workspace's VMs (never on the host).
    #[serde(default = "yes")]
    pub vm_only: bool,
    /// `autonomous`: the agent works through requests on its own.
    /// `plan_first`: for each request it may only investigate (read-only)
    /// until the user approves its plan; enforced by the tool layer.
    #[serde(default)]
    pub approval_mode: ApprovalMode,
    #[serde(default)]
    pub verification: Verification,
    /// Skill the reviewer helper uses.
    #[serde(default = "default_reviewer_skill")]
    pub reviewer_skill: String,
    /// Engine for the independent reviewer (unset = the workspace's engine).
    /// A different model catches different mistakes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer_engine: Option<String>,
    /// Engine for helpers the agent delegates to (unset = the agent's own
    /// engine). With Claude Code as the agent, set a local engine here so
    /// Claude orchestrates and local models do the delegated work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helper_engine: Option<String>,
    /// How hard the agents think, overriding their engines' own
    /// `reasoning_effort` where supported (None:
    /// the engine's setting). Mapped to the nearest level the backend has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    /// Engine ids the agent may use. Empty means all.
    #[serde(default)]
    pub allowed_engines: Vec<String>,
    /// Set at run time, never stored: the workspace belongs to a member, so
    /// only engines shared with members may be used, and commands run only
    /// in VMs (the host is shared with other users).
    #[serde(skip)]
    pub confined: bool,
    /// Tool rounds in one run before it pauses. 0 means no limit.
    #[serde(default = "default_max_steps")]
    pub max_steps_per_run: u32,
    /// Helpers that may run at once (also bounded by engine capacity).
    #[serde(default = "default_parallel")]
    pub max_parallel_helpers: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_environment: Option<String>,

    // ---- orchestration budgets (all shown and editable in the UI)
    /// Continuations after a reply is cut off (output limit or broken
    /// stream) before the run pauses.
    #[serde(default = "three")]
    pub max_continuations: u32,
    /// Completion self-checks per run (verification = self_check).
    #[serde(default = "two")]
    pub max_self_checks: u32,
    /// Independent reviews per run (verification = reviewer).
    #[serde(default = "two")]
    pub max_reviews: u32,
    /// Reminders about open checklist items before a reply is accepted.
    #[serde(default = "one")]
    pub checklist_reminders: u32,
    /// An agent must write its checklist, and mark the step that it works
    /// on `in_progress`, before it may change anything. Until then it can
    /// only investigate (enforced by the tool layer).
    #[serde(default = "yes")]
    pub require_checklist: bool,
    /// The language style of the agents' text.
    #[serde(default)]
    pub writing_style: WritingStyle,
    /// Output budget for control calls (self-check, compaction); unset =
    /// the engine's full output budget, so reasoning models have room.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_max_tokens: Option<u32>,
    /// Minutes to keep waiting for an offline engine before pausing the run
    /// (0 = wait until it is back).
    #[serde(default)]
    pub engine_wait_minutes: u32,
    /// Largest tool result put into the context, in bytes. Longer output is
    /// saved in full and can be read in pages.
    #[serde(default = "default_tool_output")]
    pub tool_output_limit: u32,
    #[serde(default)]
    pub compaction: CompactionSettings,
    /// Take a checkpoint of the files before every agent run.
    #[serde(default = "yes")]
    pub auto_checkpoints: bool,
    /// Add a "time taken" summary under the final reply of a run.
    #[serde(default)]
    pub time_summary: TimeSummary,
    /// Automatic checkpoints kept (manual ones are always kept).
    #[serde(default = "default_keep_checkpoints")]
    pub keep_checkpoints: u32,
    /// Save every request body under `debug/requests/` in the workspace
    /// (local only; contains prompts and file contents; never exported).
    #[serde(default)]
    pub capture_requests: bool,
    /// Working-style instructions: a built-in profile (`engineering`,
    /// `creative`, `minimal`) or one defined in `home/prompts/`.
    #[serde(default = "default_profile")]
    pub prompt_profile: String,
    /// Extra instructions appended to the system prompt.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt_extra: String,
}

fn default_keep_checkpoints() -> u32 {
    30
}

fn default_profile() -> String {
    "engineering".into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    #[default]
    Autonomous,
    PlanFirst,
}

/// When and how history is compacted.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CompactionSettings {
    /// Compact when the prompt exceeds this fraction of the engine's prompt
    /// budget.
    #[serde(default = "default_compact_at")]
    pub trigger: f32,
    /// Fraction of the prompt budget kept verbatim (most recent history).
    #[serde(default = "default_keep_recent")]
    pub keep_recent: f32,
    /// Summary output budget; unset = the engine's full output budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_max_tokens: Option<u32>,
}

impl Default for CompactionSettings {
    fn default() -> Self {
        Self {
            trigger: default_compact_at(),
            keep_recent: default_keep_recent(),
            summary_max_tokens: None,
        }
    }
}

fn default_compact_at() -> f32 {
    1.0
}
fn default_keep_recent() -> f32 {
    0.3
}
fn default_tool_output() -> u32 {
    60_000
}
fn two() -> u32 {
    2
}
fn three() -> u32 {
    3
}

fn yes() -> bool {
    true
}
fn ask() -> Policy {
    Policy::Ask
}
fn default_reviewer_skill() -> String {
    "review".into()
}
fn default_max_steps() -> u32 {
    0
}
fn default_parallel() -> u32 {
    3
}

impl Default for WorkspaceSettings {
    fn default() -> Self {
        toml::from_str("").expect("defaults")
    }
}

impl WorkspaceSettings {
    pub fn engine_allowed(&self, e: &EngineConfig) -> bool {
        (self.allowed_engines.is_empty() || self.allowed_engines.contains(&e.id))
            && (!self.confined || e.shared)
    }
}

/// A persistent responsibility. A normal workspace never has this record.
/// A name or a user-supplied template cannot grant access to monitoring.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Duty {
    General,
    Monitoring,
    Research,
    Automation,
    Integration,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AgentPlan {
    pub duty: Duty,
    pub instructions: String,
    /// 0 means no periodic model calls.
    pub minutes: u32,
    pub paused: bool,
    pub notify: bool,
    pub investigate: bool,
    pub targets: Vec<String>,
    /// Subset for which the operator also permits a fresh diagnostic request.
    pub refresh: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StandingAgent {
    pub plan: AgentPlan,
    /// A copy of a home must never arm a timer on a different machine.
    pub approved_on: String,
    pub next_run: i64,
    #[serde(default)]
    pub last_alert: i64,
}

/// Optional checks for new ChatGPT runs. Local routing is approved per host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageAction {
    Pause,
    Wait,
    Local,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageGuard {
    pub action: UsageAction,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fallback: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub approval: String,
}

/// A dynamic reference reads matches at run time. Selected is the legacy list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceScope {
    #[default]
    Selected,
    Admins,
    All,
}

/// `workspace.toml`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceManifest {
    /// Set by an administrator on this machine, never by a template.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub skill_publishing_on: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_guard: Option<UsageGuard>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<StandingAgent>,
    pub id: String,
    pub name: String,
    pub template: String,
    pub schema_version: u32,
    pub created_at: crate::Timestamp,
    #[serde(default = "default_agent_name")]
    pub agent_name: String,
    #[serde(default)]
    pub preload: Vec<String>,
    #[serde(default)]
    pub workspace_prompt: String,
    #[serde(default)]
    pub settings: WorkspaceSettings,
    /// Id of the user the workspace belongs to. Empty, or a user this
    /// KodoKuru doesn't know (a workspace copied from elsewhere): only
    /// admins see it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub owner: String,
    /// Other workspaces that this workspace reads (read-only, live).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<WorkspaceRef>,
    #[serde(default)]
    pub reference_scope: ReferenceScope,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference_exclusions: Vec<String>,
}

impl WorkspaceManifest {
    /// Bind automatic publishing to the machine where the admin enabled it.
    pub fn set_skill_publishing(&mut self, policy: SkillPublishing, machine: &str) {
        self.settings.skill_publishing = policy;
        self.skill_publishing_on = if policy == SkillPublishing::Auto {
            machine.to_owned()
        } else {
            String::new()
        };
    }
}

/// A read-only reference to another workspace. The agent reads its
/// conversation, files, ledger, tasks and checklists, and can ask its agent
/// questions. Nothing is copied.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceRef {
    /// Id of the workspace that is read.
    pub workspace: String,
    /// Short name for the agent and for paths: `/refs/<name>/...`.
    pub name: String,
    /// What the other workspace is for this one, in the user's words (for
    /// example "the RE researcher: findings about the firmware").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub role: String,
    /// The last event of the other workspace that the agent was told about.
    #[serde(default)]
    pub seen: i64,
}

impl WorkspaceRef {
    /// A name that is safe in a path: lowercase letters, digits and `-`.
    pub fn valid_name(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= 40
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            && !name.starts_with('-')
    }

    /// A valid name made from a workspace name ("RE research" → "re-research").
    pub fn name_from(title: &str) -> String {
        let mut s = String::new();
        for c in title.chars().flat_map(|c| c.to_lowercase()) {
            if c.is_ascii_alphanumeric() {
                s.push(c);
            } else if !s.ends_with('-') && !s.is_empty() {
                s.push('-');
            }
        }
        let s: String = s.trim_end_matches('-').chars().take(40).collect();
        let s = s.trim_end_matches('-').to_string();
        if s.is_empty() {
            "ref".into()
        } else {
            s
        }
    }
}

// ----------------------------------------------------------- environments

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum EnvKind {
    /// No command execution; file tools only.
    #[default]
    None,
    /// Commands run directly on the KodoKuru host inside the workspace
    /// `files/` folder. No isolation — for trusted/testing use only.
    Host,
    /// A Lima VM whose disk lives inside the workspace.
    Lima,
}

/// `envs/<name>/env.toml` — the recipe an environment is (re)built from.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvRecipe {
    pub name: String,
    #[serde(default)]
    pub kind: EnvKind,
    #[serde(default)]
    pub description: String,
    /// Lima base template, e.g. `template:ubuntu-lts` or `template:debian-12`.
    #[serde(default = "default_image")]
    pub image: String,
    #[serde(default = "default_cpus")]
    pub cpus: u32,
    #[serde(default = "default_memory")]
    pub memory: String,
    #[serde(default = "default_disk")]
    pub disk: String,
    /// Shell script run as root on first boot (and on rebuild).
    #[serde(default)]
    pub provision: String,
    /// Folders (relative to the workspace files, e.g. `node_modules`,
    /// `target`) kept on the VM's own disk instead of the shared folder,
    /// for speed. In `files/` they appear as symlinks into the VM.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local_dirs: Vec<String>,
    /// Allow outbound internet from the guest. NOT ENFORCED YET: recorded in
    /// the recipe for when network isolation lands; VMs currently have network.
    #[serde(default = "yes")]
    pub network: bool,
}

fn default_image() -> String {
    "template:ubuntu-lts".into()
}
fn default_cpus() -> u32 {
    2
}
fn default_memory() -> String {
    "4GiB".into()
}
fn default_disk() -> String {
    "40GiB".into()
}

impl EnvRecipe {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            crate::valid_ident(&self.name),
            "invalid environment name {:?}",
            self.name
        );
        anyhow::ensure!(self.cpus >= 1 && self.cpus <= 128, "cpus out of range");
        for d in &self.local_dirs {
            let ok = !d.is_empty()
                && !d.starts_with('/')
                && d.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
                && d.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c));
            anyhow::ensure!(ok, "local_dirs entry {d:?} must be a plain relative path like node_modules or web/target");
        }
        Ok(())
    }
}

// ------------------------------------------------------------ home config

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillActivation {
    Always,
    #[default]
    OnDemand,
    Disabled,
}

/// Global rules apply to prompts. They never grant a tool or workspace access.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillRules {
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub modes: BTreeMap<String, SkillActivation>,
}

impl SkillRules {
    pub fn activation(&self, name: &str) -> SkillActivation {
        self.modes.get(name).copied().unwrap_or_default()
    }
}

/// `kodokuru.toml` in the home folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeSettings {
    pub schema_version: u32,
    pub home_id: String,
    #[serde(default = "default_bind")]
    pub bind: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "yes")]
    pub tls: bool,
    /// Check for updates at startup and offer them (installing always asks).
    #[serde(default = "yes")]
    pub auto_update: bool,
    #[serde(default = "default_repo")]
    pub update_repo: String,
    #[serde(default)]
    pub skill_rules: SkillRules,
}

fn default_bind() -> String {
    "0.0.0.0".into()
}
fn default_port() -> u16 {
    7443
}
fn default_repo() -> String {
    "effishen/KodoKuru".into()
}

/// `machines/<machine-id>.toml` — settings that differ per host machine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MachineSettings {
    pub machine_id: String,
    #[serde(default)]
    pub hostname: String,
    /// Upper bound on total VM CPUs this machine may allocate.
    #[serde(default)]
    pub max_vm_cpus: u32,
    /// Upper bound on concurrently running VMs.
    #[serde(default = "default_max_vms")]
    pub max_running_vms: u32,
    /// Override port for this machine (0 = use home setting).
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub last_seen: Option<crate::Timestamp>,
}

fn default_max_vms() -> u32 {
    4
}

#[cfg(test)]
mod tests {
    #[test]
    fn workspace_thinking_maps_to_each_backend() {
        let e = |backend: &str| -> EngineConfig {
            toml::from_str(&format!(
                "id = \"e\"\nbackend = \"{backend}\"\nreasoning_effort = \"low\""
            ))
            .unwrap()
        };
        let mut ws = WorkspaceSettings::default();
        assert_eq!(
            e("openai").with_thinking(&ws).reasoning_effort.as_deref(),
            Some("low"),
            "no choice: the engine's own"
        );
        ws.thinking = Some("max".into());
        assert_eq!(
            e("openai").with_thinking(&ws).reasoning_effort.as_deref(),
            Some("high")
        );
        assert_eq!(
            e("codex").with_thinking(&ws).reasoning_effort.as_deref(),
            Some("high")
        );
        assert_eq!(
            e("claude_code")
                .with_thinking(&ws)
                .reasoning_effort
                .as_deref(),
            Some("max")
        );
        ws.thinking = Some("minimal".into());
        assert_eq!(
            e("claude_code")
                .with_thinking(&ws)
                .reasoning_effort
                .as_deref(),
            Some("low")
        );
        assert_eq!(
            e("codex").with_thinking(&ws).reasoning_effort.as_deref(),
            Some("minimal")
        );
    }

    use super::*;

    #[test]
    fn engines_parse_and_validate() {
        let f: EnginesFile = toml::from_str(
            r#"
            default_chat = "local"
            [[engine]]
            id = "local"
            base_url = "http://10.0.0.20:8000/v1"
            model = "qwen"
            [[engine]]
            id = "tts"
            kind = "tts"
            base_url = "https://example.com/v1"
            cost = "paid"
            "#,
        )
        .unwrap();
        f.validate().unwrap();
        assert_eq!(f.get("local").unwrap().max_concurrent, 1);
        assert_eq!(f.get("tts").unwrap().kind, EngineKind::Tts);
    }

    #[test]
    fn bad_default_rejected() {
        let f: EnginesFile = toml::from_str("default_chat = \"nope\"").unwrap();
        assert!(f.validate().is_err());
    }

    #[test]
    fn settings_defaults() {
        let s = WorkspaceSettings::default();
        assert_eq!(s.verification, Verification::SelfCheck);
        assert_eq!(s.paid_engine_policy, Policy::Ask);
        assert_eq!(s.reviewer_skill, "review");
        let e: EngineConfig =
            toml::from_str("id = \"anything\"\nbase_url = \"http://x/v1\"").unwrap();
        assert!(s.engine_allowed(&e));
        // A member's workspace may use only shared engines.
        let confined = WorkspaceSettings {
            confined: true,
            ..WorkspaceSettings::default()
        };
        assert!(!confined.engine_allowed(&e));
        assert!(confined.engine_allowed(&EngineConfig { shared: true, ..e }));
    }
}
