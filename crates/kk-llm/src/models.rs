//! Model metadata only. Listing models never starts an inference request.
use super::{model_context, Client, LlmError};
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, Clone, serde::Serialize)]
pub struct ModelInfo {
    pub id: String,
    pub context: Option<u32>,
    pub is_default: bool,
    pub default_effort: Option<String>,
    /// None means the provider did not say. An empty list means no effort control.
    pub efforts: Option<Vec<String>>,
}

fn level(v: &Value) -> Option<&str> {
    v.as_str()
        .or_else(|| v["reasoningEffort"].as_str())
        .or_else(|| v["reasoning_effort"].as_str())
        .or_else(|| v["effort"].as_str())
        .or_else(|| v["value"].as_str())
        .filter(|s| kk_core::valid_effort(s))
}

fn effort_choices(m: &Value) -> Option<Vec<String>> {
    let caps = &m["capabilities"];
    let effort = &caps["effort"];
    if [
        &m["supportsEffort"],
        &m["supports_reasoning_effort"],
        &m["supportsReasoningEffort"],
        &m["reasoning_effort"]["supported"],
        &m["supports_reasoning"],
        &caps["reasoning"],
        &caps["reasoning_effort"],
        effort,
        &effort["supported"],
    ]
    .iter()
    .any(|v| v.as_bool() == Some(false))
    {
        return Some(vec![]);
    }
    // Codex, Claude Code, and the common OpenAI-compatible extensions.
    for values in [
        &m["supportedReasoningEfforts"],
        &m["supportedEffortLevels"],
        &m["supported_reasoning_efforts"],
        &m["reasoning_efforts"],
        &m["reasoning_effort_levels"],
        &m["supported_effort_levels"],
        &m["supported_efforts"],
        &m["reasoning_effort"]["levels"],
        &m["reasoning_effort"]["values"],
        &m["reasoning_effort"],
        &m["reasoning_effort"]["enum"],
        &m["reasoning"]["efforts"],
        &m["reasoning"]["effort"],
        &caps["reasoning_efforts"],
        &caps["supported_reasoning_efforts"],
        &caps["reasoning_effort"]["levels"],
        &caps["reasoning_effort"]["enum"],
        &caps["reasoning_effort"],
        &caps["reasoning"]["efforts"],
        &effort["levels"],
        &m["parameters"]["reasoning_effort"]["enum"],
    ] {
        if let Some(list) = values.as_array() {
            let mut out = Vec::new();
            for name in list.iter().filter_map(level).take(64) {
                if !out.iter().any(|v| v == name) {
                    out.push(name.to_owned());
                }
            }
            if !out.is_empty() || list.is_empty() {
                return Some(out);
            }
        }
    }
    // Anthropic supplies a separate support flag for each level.
    if kk_core::CLAUDE_EFFORTS
        .iter()
        .any(|k| effort[*k]["supported"].is_boolean())
    {
        return Some(
            kk_core::CLAUDE_EFFORTS
                .iter()
                .filter(|k| effort[**k]["supported"] == true)
                .map(|k| k.to_string())
                .collect(),
        );
    }
    // A parameter name alone (e.g. OpenRouter) tells us nothing about levels.
    if let Some(params) = m["supported_parameters"].as_array() {
        if !params.is_empty()
            && !params
                .iter()
                .any(|p| p == "reasoning" || p == "reasoning_effort")
        {
            return Some(vec![]);
        }
    }
    None
}

impl ModelInfo {
    pub fn parse(m: &Value) -> Option<Self> {
        let id = m["id"]
            .as_str()
            .or_else(|| m["model"].as_str())
            .or_else(|| m["value"].as_str())
            .or_else(|| m["name"].as_str())
            .or_else(|| m.as_str())?;
        Self::with_id(m, id)
    }

    pub fn with_id(m: &Value, id: &str) -> Option<Self> {
        let id = id.trim();
        if id.is_empty()
            || id.len() > 512
            || id.chars().any(char::is_control)
            || m["hidden"] == true
        {
            return None;
        }
        let efforts = effort_choices(m);
        let default_effort = [
            &m["defaultReasoningEffort"],
            &m["default_reasoning_effort"],
            &m["reasoning_effort"]["default"],
            &m["defaultEffort"],
        ]
        .into_iter()
        .find_map(level)
        .filter(|v| {
            efforts
                .as_ref()
                .is_none_or(|list| list.iter().any(|e| e == v))
        });
        Some(Self {
            id: id.to_string(),
            context: model_context(m),
            is_default: m["isDefault"] == true || m["is_default"] == true || m["default"] == true,
            default_effort: default_effort.map(str::to_string),
            efforts,
        })
    }
}

impl Client {
    /// The UI accepts an OpenAI-compatible base URL or an Anthropic API base.
    /// Never follow provider links with credentials or echo upstream error bodies.
    pub async fn list_models(
        &self,
        base_url: &str,
        key: Option<&str>,
        anthropic: bool,
    ) -> Result<Vec<ModelInfo>, LlmError> {
        let base = base_url.trim().trim_end_matches('/');
        let suffix = if anthropic && !base.ends_with("/v1") {
            "/v1/models"
        } else {
            "/models"
        };
        let bad_url = || {
            LlmError::Rejected(400, "Check the server address. Use an HTTP or HTTPS base URL without credentials, a query or a fragment.".into())
        };
        if !base.starts_with("http://") && !base.starts_with("https://") {
            return Err(bad_url());
        }
        let url = reqwest::Url::parse(&format!("{base}{suffix}")).map_err(|_| bad_url())?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(bad_url());
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| LlmError::Unreachable("Cannot start the model request.".into()))?;
        let invalid = || {
            LlmError::Rejected(
                502,
                "Expected a model list. Check the server address and API version.".into(),
            )
        };
        let mut after: Option<String> = None;
        let mut remaining = 8 * 1024 * 1024;
        let mut out = Vec::new();
        for _ in 0..20 {
            let mut rb = http.get(url.clone());
            if anthropic {
                rb = rb
                    .header("anthropic-version", "2023-06-01")
                    .header("x-api-key", key.unwrap_or_default())
                    .query(&[("limit", "100")]);
            } else {
                rb = self.auth(rb, key);
            }
            if let Some(cursor) = &after {
                rb = rb.query(&[("after_id", cursor)]);
            }
            let mut resp = rb
                .send()
                .await
                .map_err(|_| LlmError::Unreachable("Check the address and connection.".into()))?;
            if !resp.status().is_success() {
                let status = resp.status().as_u16();
                let msg = match status {
                    401 | 403 => "Check the API key and its model access.",
                    404 => "Check the server address. Most servers use /v1.",
                    429 => "Too many requests. Try again later.",
                    _ => "The server did not return its models.",
                };
                return Err(LlmError::Rejected(status, msg.into()));
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(|_| invalid())? {
                if chunk.len() > remaining {
                    return Err(invalid());
                }
                remaining -= chunk.len();
                bytes.extend_from_slice(&chunk);
            }
            let page: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
            let list = page["data"]
                .as_array()
                .or_else(|| page["models"].as_array())
                .or_else(|| page.as_array())
                .ok_or_else(invalid)?;
            out.extend(list.iter().filter_map(ModelInfo::parse));
            if page["has_more"] != true {
                out.sort_by(|a, b| a.id.cmp(&b.id));
                out.dedup_by(|a, b| a.id == b.id);
                return Ok(out);
            }
            let next = page["last_id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 512 && Some(*s) != after.as_deref())
                .ok_or_else(invalid)?;
            after = Some(next.to_owned());
        }
        Err(invalid())
    }
}
