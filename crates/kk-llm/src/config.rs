//! Engine catalog, request limits and model preferences.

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

/// How the application talks to a chat engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EngineBackend {
    /// An OpenAI-compatible server. The application runs the agent loop.
    #[default]
    Openai,
    /// The application launches the official Claude Code CLI.
    ClaudeCode,
    /// The application launches the official Codex CLI.
    Codex,
}

impl EngineBackend {
    /// An external program runs a complete turn and manages its own model calls.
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
    /// such as `top_k`, `min_p`, `chat_template_kwargs`). Fields the client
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

/// Request fields the client sets itself; `extra` may not override them,
/// because that would silently break budgeting or the protocol.
pub const RESERVED_EXTRA: &[(&str, &str)] = &[
    ("model", "set `model`"),
    ("messages", "the client builds the messages"),
    ("stream", "the client always streams"),
    ("tools", "the client sends the tools"),
    ("tool_choice", "the client decides tool use"),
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
    ("response_format", "the client sets it for control calls"),
    ("stream_options", "set `stream_usage`"),
];

/// The effective engine limits and their sources.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EngineLimits {
    pub context_window: u32,
    /// `configured`, `backend` (what the server reports) or `fallback`.
    pub context_source: String,
    pub max_output_tokens: u32,
    pub headroom_tokens: u32,
    /// Prompt tokens allowed before the caller needs to compact the history.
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
fn yes() -> bool {
    true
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
    /// Apply the caller's optional thinking level when this model supports it.
    pub fn with_thinking(mut self, level: Option<&str>) -> Self {
        if let Some(level) = level.filter(|l| !l.is_empty()) {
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
