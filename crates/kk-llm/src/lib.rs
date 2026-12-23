//! OpenAI-compatible client: streaming chat completions with tool calls,
//! health checks, and the audio/image endpoints used by capability engines.

pub mod parse;

use futures::StreamExt;
use kk_core::{EngineConfig, SectionSpeed, ToolCall, Usage};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub use parse::{extract_text_tool_calls, repair_json, Piece, ThinkSplitter};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WireToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: WireFunction,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WireFunction {
    pub name: String,
    pub arguments: String,
}

/// A chat message in OpenAI wire format.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChatMessage {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<WireToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// Earlier reasoning to send back (assistant messages only). Sent under
    /// the engine's `reasoning_field`; never serialized by default.
    #[serde(skip)]
    pub reasoning: Option<String>,
}

impl ChatMessage {
    pub fn system(s: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: Some(s.into()),
            tool_calls: None,
            tool_call_id: None,
            reasoning: None,
        }
    }
    pub fn user(s: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: Some(s.into()),
            tool_calls: None,
            tool_call_id: None,
            reasoning: None,
        }
    }
    pub fn assistant(content: impl Into<String>, calls: &[ToolCall]) -> Self {
        let content: String = content.into();
        Self {
            role: "assistant".into(),
            content: Some(content),
            tool_calls: if calls.is_empty() {
                None
            } else {
                Some(
                    calls
                        .iter()
                        .map(|c| WireToolCall {
                            id: c.id.clone(),
                            kind: "function".into(),
                            function: WireFunction {
                                name: c.name.clone(),
                                arguments: c.arguments.clone(),
                            },
                        })
                        .collect(),
                )
            },
            tool_call_id: None,
            reasoning: None,
        }
    }
    pub fn tool(call_id: impl Into<String>, s: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: Some(s.into()),
            tool_calls: None,
            tool_call_id: Some(call_id.into()),
            reasoning: None,
        }
    }
    /// Rough size for context budgeting.
    pub fn approx_chars(&self) -> usize {
        self.content.as_ref().map_or(0, |c| c.len())
            + self.reasoning.as_ref().map_or(0, |r| r.len())
            + self.tool_calls.as_ref().map_or(0, |v| {
                v.iter()
                    .map(|c| c.function.arguments.len() + c.function.name.len() + 16)
                    .sum()
            })
            + 8
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, Default)]
pub struct ChatRequest {
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolSpec>,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f32>,
    pub reasoning_effort: Option<String>,
    /// Ask for a JSON object reply (used by control calls).
    pub json_mode: bool,
}

#[derive(Debug, Clone)]
pub enum StreamEvent {
    /// The first output arrived: prompt processing (prefill) is over.
    Generating,
    Text(String),
    Reasoning(String),
}

/// How a generation ended.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Termination {
    /// The model finished its reply (`stop`, or `tool_calls`).
    #[default]
    Complete,
    /// The output-token limit cut the reply off (`length`): the text may be
    /// unfinished and tool-call arguments incomplete.
    Length,
    /// The backend withheld or stopped the reply (`content_filter`, …).
    Filtered(String),
    /// The stream ended without a finish reason or `[DONE]` (connection
    /// dropped mid-generation): treat like `Length`.
    Incomplete(String),
}

#[derive(Debug, Clone, Default)]
pub struct ChatResponse {
    pub content: String,
    pub reasoning: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Option<Usage>,
    pub finish_reason: Option<String>,
    pub termination: Termination,
    /// Milliseconds until the first output (prompt processing time).
    pub first_token_ms: Option<u64>,
}

/// What `GET /models` told us about an engine.
#[derive(Debug, Clone, Default)]
pub struct HealthInfo {
    pub models: Vec<String>,
    /// Context size the server reports for the configured model, if any
    /// (`max_model_len`, `context_length`, `n_ctx`, …).
    pub context: Option<u32>,
}

#[derive(Debug, Clone)]
pub enum LlmError {
    /// Connection failed, timed out, stalled, or the server was busy/5xx.
    /// Retry later; the engine is offline or overloaded.
    Unreachable(String),
    /// No first token within `first_token_timeout_secs` (prompt processing
    /// took too long, or the server hung).
    FirstTokenTimeout(u64),
    /// The prompt does not fit the model's context window.
    ContextTooLong(String),
    /// The request was rejected (4xx); retrying unchanged will not help.
    Rejected(u16, String),
    Cancelled,
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LlmError::Unreachable(s) => write!(f, "engine unreachable: {s}"),
            LlmError::FirstTokenTimeout(s) => write!(
                f,
                "no output within {s}s (prompt processing too slow or the server hung)"
            ),
            LlmError::ContextTooLong(s) => write!(f, "context too long: {s}"),
            LlmError::Rejected(c, s) => write!(f, "request rejected ({c}): {s}"),
            LlmError::Cancelled => write!(f, "cancelled"),
        }
    }
}

impl std::error::Error for LlmError {}

#[derive(Clone)]
pub struct Client {
    /// Separate direct-only local fallback requests from ordinary engine traffic.
    http: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<(u64, bool), reqwest::Client>>>,
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

fn url(engine: &EngineConfig, path: &str) -> String {
    format!("{}/{}", engine.base_url.trim_end_matches('/'), path)
}

fn toml_to_json(v: &toml::Value) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

fn classify_status(status: u16, body: String) -> LlmError {
    let lower = body.to_lowercase();
    if status == 429 || status >= 500 {
        return LlmError::Unreachable(format!("HTTP {status}: {}", truncate(&body, 300)));
    }
    if (status == 400 || status == 413)
        && (lower.contains("context")
            || lower.contains("too long")
            || lower.contains("maximum")
            || lower.contains("exceed"))
        && (lower.contains("token") || lower.contains("length") || lower.contains("context"))
    {
        return LlmError::ContextTooLong(truncate(&body, 300));
    }
    LlmError::Rejected(status, truncate(&body, 500))
}

fn classify_reqwest(e: reqwest::Error) -> LlmError {
    LlmError::Unreachable(format!("{e}"))
}

pub fn truncate(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.to_string();
    }
    let mut end = n;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    args: String,
}

/// Accumulates one streamed reply.
#[derive(Default)]
struct StreamState {
    content: String,
    reasoning: String,
    splitter: ThinkSplitter,
    calls: Vec<PartialCall>,
    usage: Option<Usage>,
    finish_reason: Option<String>,
    first_token_ms: Option<u64>,
    /// `[DONE]` (or a complete non-streaming body) was received.
    done: bool,
    /// Why the stream broke after output had started.
    broken: Option<String>,
    /// When the request was sent, for section timings.
    t0: Option<Instant>,
    /// thinking, reply, tool calls: (first ms, last ms, characters).
    spans: [Option<(u64, u64, usize)>; 3],
}

const SECTIONS: [&str; 3] = ["thinking", "reply", "tool_calls"];

impl StreamState {
    /// Note that `chars` characters of section `i` arrived now.
    fn mark(&mut self, i: usize, chars: usize) {
        let (Some(t0), true) = (self.t0, chars > 0) else {
            return;
        };
        let now = t0.elapsed().as_millis() as u64;
        let s = self.spans[i].get_or_insert((now, now, 0));
        s.1 = now;
        s.2 += chars;
    }
    fn text(&mut self, t: &str, on_event: &mut (dyn FnMut(StreamEvent) + Send)) {
        for p in self.splitter.push(t) {
            self.piece(p, on_event);
        }
    }
    fn reasoning(&mut self, r: &str, on_event: &mut (dyn FnMut(StreamEvent) + Send)) {
        if !r.is_empty() {
            on_event(StreamEvent::Reasoning(r.to_string()));
            self.reasoning.push_str(r);
            self.mark(0, r.chars().count());
        }
    }
    fn piece(&mut self, p: Piece, on_event: &mut (dyn FnMut(StreamEvent) + Send)) {
        match p {
            Piece::Text(t) => {
                on_event(StreamEvent::Text(t.clone()));
                self.content.push_str(&t);
                self.mark(1, t.chars().count());
            }
            Piece::Reasoning(r) => {
                on_event(StreamEvent::Reasoning(r.clone()));
                self.reasoning.push_str(&r);
                self.mark(0, r.chars().count());
            }
        }
    }
    fn finish(
        mut self,
        started: Instant,
        on_event: &mut (dyn FnMut(StreamEvent) + Send),
    ) -> ChatResponse {
        for p in self.splitter.finish() {
            self.piece(p, on_event);
        }
        let streamed = self.t0.is_some();
        let missing_name = self.calls.iter().any(|c| c.name.trim().is_empty());
        let termination = match (&self.broken, self.finish_reason.as_deref()) {
            (Some(why), _) => Termination::Incomplete(why.clone()),
            (None, Some("length")) => Termination::Length,
            (None, Some("stop" | "tool_calls" | "function_call" | "eos" | "end_turn")) => {
                Termination::Complete
            }
            (None, Some("content_filter" | "refusal" | "safety")) => {
                Termination::Filtered(self.finish_reason.clone().unwrap_or_default())
            }
            (None, Some(other)) => {
                Termination::Incomplete(format!("unrecognised finish reason {other:?}"))
            }
            (None, None) if self.done => Termination::Complete,
            (None, None) => {
                Termination::Incomplete("the stream ended without a finish reason".into())
            }
        };
        let mut out = ChatResponse {
            content: self.content,
            finish_reason: self.finish_reason,
            termination,
            first_token_ms: self.first_token_ms,
            usage: self.usage,
            ..Default::default()
        };
        out.tool_calls = self
            .calls
            .into_iter()
            .enumerate()
            .filter(|(_, c)| !c.name.is_empty())
            .map(|(i, c)| ToolCall {
                id: if c.id.is_empty() {
                    format!("call_{i}_{}", started.elapsed().as_micros())
                } else {
                    c.id
                },
                name: c.name,
                arguments: c.args,
            })
            .collect();
        let mut invalid_text = false;
        if out.tool_calls.is_empty() && out.content.contains("<tool_call>") {
            let (rest, calls) = extract_text_tool_calls(&out.content);
            invalid_text = calls.is_empty() && out.content.split("<tool_call>").skip(1)
                .any(|part| part.trim_start().starts_with('{'));
            out.content = rest;
            out.tool_calls = calls;
        }
        if out.termination == Termination::Complete {
            if missing_name || invalid_text {
                out.termination = Termination::Incomplete("invalid tool call".into());
            } else if streamed && !out.tool_calls.is_empty() && out.finish_reason.is_none() {
                out.termination = Termination::Incomplete(
                    "streamed tool call without a finish reason".into(),
                );
            } else if out.tool_calls.is_empty()
                && matches!(out.finish_reason.as_deref(), Some("tool_calls" | "function_call"))
            {
                out.termination = Termination::Incomplete("missing tool call".into());
            }
        }
        if !self.reasoning.trim().is_empty() {
            out.reasoning = Some(self.reasoning.trim().to_string());
        }
        let elapsed = started.elapsed().as_millis() as u64;
        let u = out.usage.get_or_insert_with(Usage::default);
        u.elapsed_ms = elapsed;
        u.first_token_ms = self.first_token_ms;
        u.sections = sections(&self.spans, u.completion_tokens);
        out
    }
}

/// Section timings with token counts: the server's completion count shared
/// out by length when it gave one, else ~4 characters per token.
fn sections(spans: &[Option<(u64, u64, usize)>; 3], completion: u32) -> Vec<SectionSpeed> {
    let total: usize = spans.iter().flatten().map(|s| s.2).sum();
    let present = spans.iter().flatten().count();
    spans
        .iter()
        .zip(SECTIONS)
        .filter_map(|(s, kind)| {
            let (first, last, chars) = (*s)?;
            let (tokens, estimated) = if completion > 0 && total > 0 {
                (
                    (completion as u64 * chars as u64 / total as u64) as u32,
                    present > 1,
                )
            } else {
                (chars.div_ceil(4) as u32, true)
            };
            Some(SectionSpeed {
                kind: kind.into(),
                ms: last.saturating_sub(first),
                tokens,
                estimated,
            })
        })
        .collect()
}

/// Model list and context size from a `/models` response.
fn parse_models(v: &Value, model: &str) -> HealthInfo {
    let list = v["data"].as_array().cloned().unwrap_or_default();
    let models = list
        .iter()
        .filter_map(|m| m["id"].as_str().map(str::to_string))
        .collect();
    let entry = list
        .iter()
        .find(|m| m["id"].as_str() == Some(model))
        .or(if list.len() == 1 { list.first() } else { None });
    HealthInfo {
        models,
        context: entry.and_then(model_context),
    }
}

/// The context size a `/models` entry reports, if any.
fn model_context(m: &Value) -> Option<u32> {
    [
        "max_model_len",
        "context_length",
        "context_window",
        "max_context_length",
        "n_ctx",
    ]
    .iter()
    .find_map(|k| m[*k].as_u64())
    .or_else(|| m["meta"]["n_ctx"].as_u64())
    .or_else(|| m["meta"]["n_ctx_train"].as_u64())
    .map(|c| c.min(u32::MAX as u64) as u32)
}

/// One model a server offers, from its `/models` list.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ModelInfo {
    pub id: String,
    /// Context size, when the server reports it.
    pub context: Option<u32>,
}

impl Client {
    pub fn new() -> Self {
        kk_core::crypto::install();
        Client {
            http: Default::default(),
        }
    }

    fn http_for(&self, engine: &EngineConfig) -> reqwest::Client {
        let secs = engine.connect_timeout_secs.max(1);
        self.http
            .lock()
            .unwrap()
            .entry((secs, engine.local_fallback))
            .or_insert_with(|| {
                let mut builder = reqwest::Client::builder();
                if engine.local_fallback {
                    builder = builder
                        .no_proxy()
                        .redirect(reqwest::redirect::Policy::none());
                }
                builder
                    .connect_timeout(Duration::from_secs(secs))
                    .pool_idle_timeout(Duration::from_secs(60))
                    .build()
                    .expect("http client")
            })
            .clone()
    }

    fn auth(&self, rb: reqwest::RequestBuilder, key: Option<&str>) -> reqwest::RequestBuilder {
        match key {
            Some(k) if !k.is_empty() => rb.bearer_auth(k),
            _ => rb,
        }
    }

    /// `GET /models`: online/offline indicator, and the real context size
    /// when the server reports one.
    pub async fn health(
        &self,
        engine: &EngineConfig,
        key: Option<&str>,
    ) -> Result<HealthInfo, LlmError> {
        let rb = self
            .http_for(engine)
            .get(url(engine, "models"))
            .timeout(Duration::from_secs(8));
        let resp = self.auth(rb, key).send().await.map_err(classify_reqwest)?;
        let status = resp.status().as_u16();
        let body = resp.text().await.map_err(classify_reqwest)?;
        if status >= 400 {
            return Err(classify_status(status, body));
        }
        let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        Ok(parse_models(&v, &engine.model))
    }

    /// `GET /models` at a server address, for choosing a model while
    /// setting up an engine.
    pub async fn list_models(
        &self,
        base_url: &str,
        key: Option<&str>,
    ) -> Result<Vec<ModelInfo>, LlmError> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| LlmError::Unreachable(e.to_string()))?;
        let rb = http
            .get(format!("{}/models", base_url.trim().trim_end_matches('/')))
            .timeout(Duration::from_secs(10));
        let resp = self.auth(rb, key).send().await.map_err(classify_reqwest)?;
        let status = resp.status().as_u16();
        let body = resp.text().await.map_err(classify_reqwest)?;
        if status >= 400 {
            return Err(classify_status(status, body));
        }
        let v: Value = serde_json::from_str(&body).map_err(|_| {
            LlmError::Rejected(
                status,
                "the server's answer isn't a model list (is the address right, ending in /v1?)"
                    .into(),
            )
        })?;
        let mut out: Vec<ModelInfo> = v["data"]
            .as_array()
            .or_else(|| v["models"].as_array())
            .map(|l| {
                l.iter()
                    .filter_map(|m| {
                        let id = m["id"].as_str().or_else(|| m["name"].as_str())?;
                        Some(ModelInfo {
                            id: id.to_string(),
                            context: model_context(m),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out.dedup_by(|a, b| a.id == b.id);
        Ok(out)
    }

    /// The JSON body of a chat request, exactly as sent. Engine settings
    /// (model, temperature, reasoning effort, `extra`) are applied here and
    /// nowhere else, so what the user configured is what the server gets.
    pub fn request_body(engine: &EngineConfig, req: &ChatRequest) -> Value {
        let messages: Vec<Value> = req
            .messages
            .iter()
            .map(|m| {
                let mut v = serde_json::to_value(m).unwrap_or(Value::Null);
                if let (Some(r), Some(obj)) = (m.reasoning.as_ref(), v.as_object_mut()) {
                    obj.insert(engine.reasoning_field.clone(), Value::String(r.clone()));
                }
                v
            })
            .collect();
        let mut body = json!({
            "model": engine.model,
            "messages": messages,
            "stream": true,
        });
        if engine.stream_usage {
            body["stream_options"] = json!({"include_usage": true});
        }
        if !req.tools.is_empty() {
            body["tools"] = Value::Array(
                req.tools
                    .iter()
                    .map(|t| json!({"type": "function", "function": {"name": t.name, "description": t.description, "parameters": t.parameters}}))
                    .collect(),
            );
        }
        if let Some(m) = req.max_tokens {
            body["max_tokens"] = json!(m);
        }
        if let Some(t) = req.temperature.or(engine.temperature) {
            body["temperature"] = json!(t);
        }
        if let Some(r) = req
            .reasoning_effort
            .as_ref()
            .or(engine.reasoning_effort.as_ref())
        {
            body["reasoning_effort"] = json!(r);
        }
        if req.json_mode {
            body["response_format"] = json!({"type": "json_object"});
        }
        for (k, v) in &engine.extra {
            // Validation rejects reserved fields; never let one through.
            if kk_core::RESERVED_EXTRA.iter().any(|(r, _)| r == k) {
                continue;
            }
            body[k] = toml_to_json(v);
        }
        body
    }

    /// Streaming chat completion. `on_event` receives text and reasoning
    /// deltas as they arrive; the full response is returned at the end.
    ///
    /// Timeouts: `first_token_timeout_secs` covers sending the request and
    /// prompt processing until the first output; `idle_timeout_secs` the
    /// gaps between outputs after that. A failure after output has started
    /// returns what arrived with [`Termination::Incomplete`], so the caller
    /// can continue instead of paying for prompt processing again from zero.
    pub async fn chat(
        &self,
        engine: &EngineConfig,
        key: Option<&str>,
        req: &ChatRequest,
        on_event: &mut (dyn FnMut(StreamEvent) + Send),
        cancel: &CancellationToken,
    ) -> Result<ChatResponse, LlmError> {
        let body = Self::request_body(engine, req);
        let first_token = Duration::from_secs(engine.first_token_timeout_secs.max(1));
        let idle = Duration::from_secs(engine.idle_timeout_secs.max(1));

        let started = Instant::now();
        let rb = self
            .http_for(engine)
            .post(url(engine, "chat/completions"))
            .json(&body);
        let send = self.auth(rb, key).send();
        let resp = tokio::select! {
            r = tokio::time::timeout(first_token, send) => match r {
                Err(_) => return Err(LlmError::FirstTokenTimeout(first_token.as_secs())),
                Ok(r) => r.map_err(classify_reqwest)?,
            },
            _ = cancel.cancelled() => return Err(LlmError::Cancelled),
        };
        let status = resp.status().as_u16();
        if status >= 400 {
            let text = resp.text().await.unwrap_or_default();
            return Err(classify_status(status, text));
        }
        let is_sse = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.contains("event-stream"));

        let mut st = StreamState {
            t0: Some(started),
            ..Default::default()
        };
        if !is_sse {
            // One body: no per-section timing.
            st.t0 = None;
            // Server ignored `stream: true`; parse a normal response.
            let left = first_token.saturating_sub(started.elapsed());
            let text = tokio::select! {
                r = tokio::time::timeout(left, resp.text()) => match r {
                    Err(_) => return Err(LlmError::FirstTokenTimeout(first_token.as_secs())),
                    Ok(t) => t.map_err(classify_reqwest)?,
                },
                _ = cancel.cancelled() => return Err(LlmError::Cancelled),
            };
            let v: Value = serde_json::from_str(&text)
                .map_err(|e| LlmError::Rejected(status, format!("invalid JSON response: {e}")))?;
            if let Some(err) = v.get("error") {
                return Err(LlmError::Rejected(status, err.to_string()));
            }
            st.first_token_ms = Some(started.elapsed().as_millis() as u64);
            on_event(StreamEvent::Generating);
            let msg = &v["choices"][0]["message"];
            if let Some(r) = msg["reasoning_content"]
                .as_str()
                .or(msg["reasoning"].as_str())
            {
                st.reasoning(r, on_event);
            }
            if let Some(c) = msg["content"].as_str() {
                st.text(c, on_event);
            }
            if let Some(tc) = msg["tool_calls"].as_array() {
                for c in tc {
                    st.calls.push(PartialCall {
                        id: c["id"].as_str().unwrap_or_default().to_string(),
                        name: c["function"]["name"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                        args: match &c["function"]["arguments"] {
                            Value::String(s) => s.clone(),
                            other if other.is_null() => String::new(),
                            other => other.to_string(),
                        },
                    });
                }
            }
            st.finish_reason = v["choices"][0]["finish_reason"]
                .as_str()
                .map(str::to_string);
            st.done = true;
            st.usage = parse_usage(&v["usage"]);
        } else {
            let mut stream = resp.bytes_stream();
            // Raw bytes until a full line is in: a multi-byte character may
            // be split across network chunks.
            let mut buf: Vec<u8> = Vec::new();
            'outer: loop {
                let wait = if st.first_token_ms.is_some() {
                    idle
                } else {
                    first_token.saturating_sub(started.elapsed())
                };
                let next = tokio::select! {
                    n = tokio::time::timeout(wait, stream.next()) => n,
                    _ = cancel.cancelled() => return Err(LlmError::Cancelled),
                };
                let chunk = match next {
                    Err(_) if st.first_token_ms.is_none() => {
                        return Err(LlmError::FirstTokenTimeout(first_token.as_secs()))
                    }
                    Err(_) => {
                        st.broken = Some(format!("no data for {}s", idle.as_secs()));
                        break;
                    }
                    Ok(None) => break,
                    Ok(Some(Err(e))) if st.first_token_ms.is_none() => {
                        return Err(LlmError::Unreachable(format!(
                            "stream interrupted before any output: {e}"
                        )))
                    }
                    Ok(Some(Err(e))) => {
                        st.broken = Some(format!("stream interrupted: {e}"));
                        break;
                    }
                    Ok(Some(Ok(b))) => b,
                };
                buf.extend_from_slice(&chunk);
                while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                    let raw: Vec<u8> = buf.drain(..=pos).collect();
                    let Ok(line) = std::str::from_utf8(&raw) else {
                        st.broken = Some("invalid UTF-8 in the response stream".into());
                        break 'outer;
                    };
                    let line = line.trim_end_matches(['\n', '\r']);
                    let Some(data) = line.strip_prefix("data:") else {
                        continue;
                    };
                    let data = data.trim();
                    if data == "[DONE]" {
                        st.done = true;
                        break 'outer;
                    }
                    if data.is_empty() {
                        continue;
                    }
                    let Ok(v) = serde_json::from_str::<Value>(data) else {
                        st.broken = Some("invalid JSON in the response stream".into());
                        break 'outer;
                    };
                    if let Some(err) = v.get("error") {
                        if st.first_token_ms.is_none() {
                            return Err(classify_status(
                                if status >= 400 { status } else { 400 },
                                err.to_string(),
                            ));
                        }
                        st.broken = Some(format!("the server reported an error mid-stream: {err}"));
                        break 'outer;
                    }
                    if let Some(u) = parse_usage(&v["usage"]) {
                        st.usage = Some(u);
                    }
                    let choice = &v["choices"][0];
                    let delta = &choice["delta"];
                    // A role, an empty delta or an empty tool list is a prefill
                    // heartbeat. Keep the first-token deadline in force.
                    let has_output = ["content", "reasoning_content", "reasoning"]
                        .iter()
                        .any(|key| delta[*key].as_str().is_some_and(|s| !s.is_empty()))
                        || delta["tool_calls"].as_array().is_some_and(|calls| !calls.is_empty());
                    if has_output && st.first_token_ms.is_none() {
                        st.first_token_ms = Some(started.elapsed().as_millis() as u64);
                        on_event(StreamEvent::Generating);
                    }
                    if let Some(r) = delta["reasoning_content"]
                        .as_str()
                        .or(delta["reasoning"].as_str())
                    {
                        st.reasoning(r, on_event);
                    }
                    if let Some(c) = delta["content"].as_str() {
                        st.text(c, on_event);
                    }
                    if let Some(tcs) = delta["tool_calls"].as_array() {
                        for tc in tcs {
                            let idx = tc["index"]
                                .as_u64()
                                .unwrap_or(st.calls.len().saturating_sub(1) as u64)
                                as usize;
                            if idx > st.calls.len() {
                                st.broken = Some("missing tool call in the response stream".into());
                                break 'outer;
                            }
                            if idx == st.calls.len() {
                                st.calls.push(PartialCall::default());
                            }
                            let pc = &mut st.calls[idx];
                            if let Some(id) = tc["id"].as_str() {
                                if !id.is_empty() {
                                    pc.id = id.to_string();
                                }
                            }
                            if let Some(n) = tc["function"]["name"].as_str() {
                                pc.name.push_str(n);
                            }
                            let before = pc.args.len();
                            match &tc["function"]["arguments"] {
                                Value::String(a) => pc.args.push_str(a),
                                Value::Null => {}
                                other => pc.args.push_str(&other.to_string()),
                            }
                            let added = st.calls[idx].args.len() - before;
                            st.mark(2, added);
                        }
                    }
                    if let Some(f) = choice["finish_reason"].as_str() {
                        st.finish_reason = Some(f.to_string());
                    }
                }
            }
        }
        Ok(st.finish(started, on_event))
    }

    /// `POST /audio/speech` — returns audio bytes.
    pub async fn tts(
        &self,
        engine: &EngineConfig,
        key: Option<&str>,
        text: &str,
        voice: &str,
        format: &str,
    ) -> Result<Vec<u8>, LlmError> {
        let mut body = json!({"model": engine.model, "input": text, "voice": voice, "response_format": format});
        for (k, v) in &engine.extra {
            body[k] = toml_to_json(v);
        }
        let rb = self
            .http_for(engine)
            .post(url(engine, "audio/speech"))
            .json(&body)
            .timeout(Duration::from_secs(600));
        let resp = self.auth(rb, key).send().await.map_err(classify_reqwest)?;
        let status = resp.status().as_u16();
        if status >= 400 {
            return Err(classify_status(
                status,
                resp.text().await.unwrap_or_default(),
            ));
        }
        Ok(resp.bytes().await.map_err(classify_reqwest)?.to_vec())
    }

    /// `POST /images/generations` with `b64_json` — returns image bytes.
    pub async fn image(
        &self,
        engine: &EngineConfig,
        key: Option<&str>,
        prompt: &str,
        size: &str,
    ) -> Result<Vec<u8>, LlmError> {
        use base64::Engine as _;
        let mut body = json!({"model": engine.model, "prompt": prompt, "size": size, "n": 1, "response_format": "b64_json"});
        for (k, v) in &engine.extra {
            body[k] = toml_to_json(v);
        }
        let rb = self
            .http_for(engine)
            .post(url(engine, "images/generations"))
            .json(&body)
            .timeout(Duration::from_secs(600));
        let resp = self.auth(rb, key).send().await.map_err(classify_reqwest)?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(classify_reqwest)?;
        if status >= 400 {
            return Err(classify_status(status, text));
        }
        let v: Value =
            serde_json::from_str(&text).map_err(|e| LlmError::Rejected(status, e.to_string()))?;
        let b64 = v["data"][0]["b64_json"]
            .as_str()
            .ok_or_else(|| LlmError::Rejected(status, "response has no data[0].b64_json".into()))?;
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|e| LlmError::Rejected(status, e.to_string()))
    }
}

fn parse_usage(v: &Value) -> Option<Usage> {
    let p = v.get("prompt_tokens")?.as_u64()? as u32;
    let c = v
        .get("completion_tokens")
        .and_then(|c| c.as_u64())
        .unwrap_or(0) as u32;
    Some(Usage {
        prompt_tokens: p,
        completion_tokens: c,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::post, Router};

    fn engine(base: &str) -> EngineConfig {
        toml::from_str(&format!("id = \"t\"\nbase_url = \"{base}\"\nmodel = \"m\"")).unwrap()
    }

    async fn serve(body: &'static str, ctype: &'static str) -> String {
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move || async move { ([(axum::http::header::CONTENT_TYPE, ctype)], body) }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        format!("http://{addr}/v1")
    }

    #[tokio::test]
    async fn streams_text_reasoning_and_tool_calls() {
        let sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"think \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"pa\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"th\\\":\\\"a\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":3}}\n\n",
            "data: [DONE]\n\n"
        );
        let base = serve(sse, "text/event-stream").await;
        let c = Client::new();
        let mut deltas = Vec::new();
        let r = c
            .chat(
                &engine(&base),
                None,
                &ChatRequest::default(),
                &mut |e| deltas.push(format!("{e:?}")),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(r.content, "Hi");
        assert_eq!(r.reasoning.as_deref(), Some("think"));
        assert_eq!(
            r.tool_calls,
            vec![ToolCall {
                id: "c1".into(),
                name: "read_file".into(),
                arguments: "{\"path\":\"a\"}".into()
            }]
        );
        assert_eq!(r.usage.unwrap().prompt_tokens, 5);
        assert_eq!(
            deltas,
            vec!["Generating", "Reasoning(\"think \")", "Text(\"Hi\")"]
        );
    }

    #[tokio::test]
    async fn non_streaming_fallback() {
        let body = r#"{"choices":[{"message":{"content":"<think>hmm</think>Done."},"finish_reason":"stop"}]}"#;
        let base = serve(body, "application/json").await;
        let r = Client::new()
            .chat(
                &engine(&base),
                None,
                &ChatRequest::default(),
                &mut |_| {},
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(r.content, "Done.");
        assert_eq!(r.reasoning.as_deref(), Some("hmm"));
    }

    #[tokio::test]
    async fn unreachable_is_classified() {
        let e = Client::new()
            .chat(
                &engine("http://127.0.0.1:9/v1"),
                None,
                &ChatRequest::default(),
                &mut |_| {},
                &CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(matches!(e, LlmError::Unreachable(_)), "{e:?}");
    }

    #[test]
    fn status_classification() {
        assert!(matches!(
            classify_status(503, "busy".into()),
            LlmError::Unreachable(_)
        ));
        assert!(matches!(
            classify_status(
                400,
                "This model's maximum context length is 8192 tokens".into()
            ),
            LlmError::ContextTooLong(_)
        ));
        assert!(matches!(
            classify_status(401, "bad key".into()),
            LlmError::Rejected(401, _)
        ));
    }

    // ------------------------------------------------ regression tests

    use std::sync::{Arc, Mutex};

    /// A server that records each request body and answers with `chunks`
    /// (sent separately, `gap` apart) after waiting `delay`.
    async fn scripted(
        chunks: Vec<Vec<u8>>,
        delay: Duration,
        gap: Duration,
    ) -> (String, Arc<Mutex<Vec<Value>>>) {
        let seen: Arc<Mutex<Vec<Value>>> = Default::default();
        let seen2 = seen.clone();
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move |body: axum::Json<Value>| {
                let chunks = chunks.clone();
                let seen = seen2.clone();
                async move {
                    seen.lock().unwrap().push(body.0);
                    tokio::time::sleep(delay).await;
                    let stream =
                        futures::stream::unfold(chunks.into_iter(), move |mut it| async move {
                            let c = it.next()?;
                            tokio::time::sleep(gap).await;
                            Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(c)), it))
                        });
                    (
                        [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                        axum::body::Body::from_stream(stream),
                    )
                }
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (format!("http://{addr}/v1"), seen)
    }

    fn sse(v: Value) -> Vec<u8> {
        format!("data: {v}\n\n").into_bytes()
    }

    fn text_chunk(t: &str) -> Vec<u8> {
        sse(json!({"choices": [{"delta": {"content": t}}]}))
    }

    fn done() -> Vec<u8> {
        b"data: [DONE]\n\n".to_vec()
    }

    async fn run(base: &str, cfg: &str) -> Result<ChatResponse, LlmError> {
        let e: EngineConfig = toml::from_str(&format!(
            "id = \"t\"\nbase_url = \"{base}\"\nmodel = \"m\"\n{cfg}"
        ))
        .unwrap();
        e.validate().unwrap();
        Client::new()
            .chat(
                &e,
                None,
                &ChatRequest::default(),
                &mut |_| {},
                &CancellationToken::new(),
            )
            .await
    }

    #[tokio::test]
    async fn engine_parameters_reach_the_server_unchanged() {
        let (base, seen) = scripted(
            vec![
                text_chunk("ok"),
                sse(json!({"choices": [{"delta": {}, "finish_reason": "stop"}]})),
                done(),
            ],
            Duration::ZERO,
            Duration::ZERO,
        )
        .await;
        let e: EngineConfig = toml::from_str(&format!(
            "id = \"t\"\nbase_url = \"{base}\"\nmodel = \"qwen3-coder\"\ntemperature = 0.7\nreasoning_effort = \"high\"\nmax_output_tokens = 12000\n\
             reasoning_history = \"tool_loop\"\nreasoning_field = \"reasoning\"\n\
             [extra]\ntop_k = 20\nmin_p = 0.05\nchat_template_kwargs = {{ enable_thinking = true }}\n"
        ))
        .unwrap();
        e.validate().unwrap();
        let mut asst = ChatMessage::assistant("calling", &[]);
        asst.reasoning = Some("I should list files".into());
        let req = ChatRequest {
            messages: vec![ChatMessage::user("hi"), asst, ChatMessage::user("go on")],
            max_tokens: Some(e.limits(None).max_output_tokens),
            ..Default::default()
        };
        let r = Client::new()
            .chat(&e, None, &req, &mut |_| {}, &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(r.termination, Termination::Complete);
        let body = seen.lock().unwrap()[0].clone();
        assert_eq!(body["model"], "qwen3-coder");
        assert!((body["temperature"].as_f64().unwrap() - 0.7).abs() < 1e-6);
        assert_eq!(body["reasoning_effort"], "high");
        assert_eq!(
            body["max_tokens"], 12000,
            "configured output budget is sent as is"
        );
        assert_eq!(body["top_k"], 20);
        assert_eq!(body["chat_template_kwargs"]["enable_thinking"], true);
        assert_eq!(
            body["messages"][1]["reasoning"], "I should list files",
            "reasoning sent under the configured field"
        );
        assert!(body["messages"][1].get("reasoning_content").is_none());
        assert!(body["messages"][0].get("reasoning").is_none());
        // What request_body builds is exactly what was sent.
        assert_eq!(Client::request_body(&e, &req), body);
    }

    #[test]
    fn reserved_extra_fields_are_rejected() {
        for k in [
            "max_tokens",
            "model",
            "messages",
            "tools",
            "stream",
            "temperature",
        ] {
            let e: EngineConfig = toml::from_str(&format!(
                "id = \"t\"\nbase_url = \"http://x/v1\"\n[extra]\n{k} = 1\n"
            ))
            .unwrap();
            let err = e.validate().unwrap_err().to_string();
            assert!(err.contains(&format!("extra.{k}")), "{err}");
        }
        let e: EngineConfig = toml::from_str("id = \"t\"\nbase_url = \"http://x/v1\"\ncontext_window = 8192\nmax_output_tokens = 8000\n").unwrap();
        assert!(
            e.validate().is_err(),
            "output budget must leave room for the prompt"
        );
    }

    #[test]
    fn section_speeds() {
        // 300 chars of thinking over 2 s, 100 chars of reply over 1 s; the
        // server counted 100 completion tokens: shared out by length.
        let spans = [Some((100, 2100, 300)), Some((2200, 3200, 100)), None];
        let s = sections(&spans, 100);
        assert_eq!(s.len(), 2);
        assert_eq!(
            (s[0].kind.as_str(), s[0].ms, s[0].tokens, s[0].estimated),
            ("thinking", 2000, 75, true)
        );
        assert_eq!(
            (s[1].kind.as_str(), s[1].ms, s[1].tokens),
            ("reply", 1000, 25)
        );
        // One section: the server's count is exact.
        let s = sections(&[None, Some((0, 500, 40)), None], 12);
        assert_eq!((s[0].tokens, s[0].estimated), (12, false));
        // No count from the server: ~4 characters per token.
        let s = sections(&[None, None, Some((0, 10, 41))], 0);
        assert_eq!(
            (s[0].kind.as_str(), s[0].tokens, s[0].estimated),
            ("tool_calls", 11, true)
        );
    }

    #[test]
    fn limits_are_explained() {
        let e: EngineConfig = toml::from_str("id = \"t\"\nbase_url = \"http://x/v1\"\ncontext_window = 65536\nmax_output_tokens = 16384\n").unwrap();
        let l = e.limits(None);
        assert_eq!(
            (
                l.context_window,
                l.max_output_tokens,
                l.context_source.as_str()
            ),
            (65536, 16384, "configured")
        );
        assert_eq!(l.prompt_budget, 65536 - 16384 - 3276);
        let l = e.limits(Some(32768));
        assert_eq!(
            (l.context_window, l.context_source.as_str()),
            (32768, "backend")
        );
        assert!(!l.notes.is_empty());
        let l = e.limits(Some(131072));
        assert_eq!(
            l.context_window, 65536,
            "a larger backend context does not override the user's setting"
        );
        // Nothing configured: the server's size, however large.
        let e: EngineConfig = toml::from_str("id = \"t\"\nbase_url = \"http://x/v1\"\n").unwrap();
        let l = e.limits(Some(1_048_576));
        assert_eq!(
            (l.context_window, l.context_source.as_str()),
            (1_048_576, "backend")
        );
        let l = e.limits(None);
        assert_eq!(
            (l.context_window, l.context_source.as_str()),
            (kk_core::FALLBACK_CONTEXT, "fallback")
        );
        assert!(!l.notes.is_empty());
        // A configured million-token context is used as is.
        let e: EngineConfig =
            toml::from_str("id = \"t\"\nbase_url = \"http://x/v1\"\ncontext_window = 1048576\n")
                .unwrap();
        e.validate().unwrap();
        assert_eq!(e.limits(None).context_window, 1_048_576);
    }

    #[test]
    fn backend_context_is_read_from_models() {
        let v = json!({"data": [{"id": "a", "max_model_len": 40960}, {"id": "m", "meta": {"n_ctx_train": 131072}}]});
        assert_eq!(parse_models(&v, "a").context, Some(40960));
        assert_eq!(parse_models(&v, "m").context, Some(131072));
        assert_eq!(parse_models(&v, "zzz").context, None);
        assert_eq!(
            parse_models(
                &json!({"data": [{"id": "x", "context_length": 8192}]}),
                "other"
            )
            .context,
            Some(8192)
        );
    }

    #[tokio::test]
    async fn utf8_split_across_chunks_survives() {
        let full = text_chunk("héllo 日本語 ✓");
        // Split inside the multi-byte characters.
        let cut1 = full.iter().position(|b| *b == 0xC3).unwrap() + 1;
        let cut2 = full.windows(3).position(|w| w == "本".as_bytes()).unwrap() + 2;
        let chunks = vec![
            full[..cut1].to_vec(),
            full[cut1..cut2].to_vec(),
            full[cut2..].to_vec(),
            done(),
        ];
        let (base, _) = scripted(chunks, Duration::ZERO, Duration::from_millis(20)).await;
        let r = run(&base, "").await.unwrap();
        assert_eq!(r.content, "héllo 日本語 ✓");
    }

    #[tokio::test]
    async fn length_limit_is_reported_with_partial_tool_call() {
        let chunks = vec![
            text_chunk("Writing the file"),
            sse(
                json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c1", "function": {"name": "write_file", "arguments": "{\"path\": \"a.txt\", \"content\": \"abc"}}]}, "finish_reason": "length"}]}),
            ),
            done(),
        ];
        let (base, _) = scripted(chunks, Duration::ZERO, Duration::ZERO).await;
        let r = run(&base, "").await.unwrap();
        assert_eq!(r.termination, Termination::Length);
        assert_eq!(r.tool_calls.len(), 1);
        assert!(
            serde_json::from_str::<Value>(&r.tool_calls[0].arguments).is_err(),
            "arguments are incomplete"
        );
    }

    #[tokio::test]
    async fn filtered_and_incomplete_streams_are_distinguished() {
        let (base, _) = scripted(
            vec![
                text_chunk("I can"),
                sse(json!({"choices": [{"delta": {}, "finish_reason": "content_filter"}]})),
                done(),
            ],
            Duration::ZERO,
            Duration::ZERO,
        )
        .await;
        assert_eq!(
            run(&base, "").await.unwrap().termination,
            Termination::Filtered("content_filter".into())
        );
        // Connection closes mid-generation: no finish reason, no [DONE].
        let (base, _) = scripted(
            vec![text_chunk("partial answ")],
            Duration::ZERO,
            Duration::ZERO,
        )
        .await;
        let r = run(&base, "").await.unwrap();
        assert!(
            matches!(r.termination, Termination::Incomplete(_)),
            "{:?}",
            r.termination
        );
        assert_eq!(r.content, "partial answ");
    }

    #[tokio::test]
    async fn slow_prefill_is_waited_for_then_idle_gaps_are_bounded() {
        // 1.5s before the first token: fine with a 3s first-token timeout,
        // even though it is longer than the 1s idle timeout.
        let (base, _) = scripted(
            vec![
                text_chunk("late but fine"),
                sse(json!({"choices": [{"delta": {}, "finish_reason": "stop"}]})),
                done(),
            ],
            Duration::from_millis(1500),
            Duration::ZERO,
        )
        .await;
        let r = run(&base, "first_token_timeout_secs = 3\nidle_timeout_secs = 1")
            .await
            .unwrap();
        assert_eq!(r.content, "late but fine");
        assert!(r.first_token_ms.unwrap() >= 1400);
        // Too slow for the first-token timeout.
        let (base, _) = scripted(
            vec![text_chunk("x"), done()],
            Duration::from_millis(2500),
            Duration::ZERO,
        )
        .await;
        assert!(matches!(
            run(&base, "first_token_timeout_secs = 1").await,
            Err(LlmError::FirstTokenTimeout(1))
        ));
        // Output started, then stalled longer than the idle timeout: keep what arrived.
        let (base, _) = scripted(
            vec![text_chunk("started"), text_chunk(" never")],
            Duration::ZERO,
            Duration::from_millis(2500),
        )
        .await;
        let r = run(&base, "idle_timeout_secs = 1\nfirst_token_timeout_secs = 5")
            .await
            .unwrap();
        assert!(matches!(r.termination, Termination::Incomplete(_)));
        assert_eq!(r.content, "started");
    }

    #[tokio::test]
    async fn think_tags_split_across_chunks() {
        let chunks = vec![
            text_chunk("<thi"),
            text_chunk("nk>plan it</th"),
            text_chunk("ink>Answer"),
            done(),
        ];
        let (base, _) = scripted(chunks, Duration::ZERO, Duration::from_millis(5)).await;
        let r = run(&base, "").await.unwrap();
        assert_eq!(r.content, "Answer");
        assert_eq!(r.reasoning.as_deref(), Some("plan it"));
    }

    #[tokio::test]
    async fn literal_angle_brackets_are_not_swallowed() {
        let chunks = vec![
            text_chunk("Use a <thead> and x < y; also <b>bold</b>"),
            done(),
        ];
        let (base, _) = scripted(chunks, Duration::ZERO, Duration::ZERO).await;
        let r = run(&base, "").await.unwrap();
        assert_eq!(r.content, "Use a <thead> and x < y; also <b>bold</b>");
        assert!(r.reasoning.is_none());
    }

    #[tokio::test]
    async fn text_tool_calls_and_malformed_arguments() {
        // Text-format call (no native tool_calls): extracted.
        let chunks = vec![text_chunk("Let me look.\n<tool_call>\n{\"name\": \"list_files\", \"arguments\": {\"path\": \".\"}}\n</tool_call>"), done()];
        let (base, _) = scripted(chunks, Duration::ZERO, Duration::ZERO).await;
        let r = run(&base, "").await.unwrap();
        assert_eq!(r.tool_calls.len(), 1);
        assert_eq!(r.tool_calls[0].name, "list_files");
        assert_eq!(r.content.trim(), "Let me look.");
        // Native call with malformed arguments: passed through unchanged for
        // the agent loop to report back to the model.
        let chunks = vec![
            sse(
                json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c", "function": {"name": "read_file", "arguments": "{path: oops"}}]}, "finish_reason": "tool_calls"}]}),
            ),
            done(),
        ];
        let (base, _) = scripted(chunks, Duration::ZERO, Duration::ZERO).await;
        let r = run(&base, "").await.unwrap();
        assert_eq!(r.termination, Termination::Complete);
        assert_eq!(r.tool_calls[0].arguments, "{path: oops");
    }
}
