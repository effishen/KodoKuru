//! `recall`: read back an earlier message or tool output by its reference
//! number. Compaction and context trimming replace old material with
//! references; nothing is deleted, so the agent can always look again.

use super::{opt_u, Tool, ToolCtx};
use anyhow::{bail, Result};
use async_trait::async_trait;
use kk_core::*;
use serde_json::{json, Value};
use std::sync::Arc;

pub fn tools() -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(Recall)]
}

struct Recall;

#[async_trait]
impl Tool for Recall {
    fn name(&self) -> &'static str {
        "recall"
    }
    fn changes_things(&self) -> bool {
        false
    }
    fn group(&self) -> &'static str {
        "core"
    }
    fn description(&self) -> String {
        "Read an earlier message or tool output in full by its reference number (the #number shown where older context was summarised or moved out). Long items are returned in pages.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["ref"], "properties": {
            "ref": {"type": "integer", "description": "Reference number, e.g. 42 for [#42]"},
            "offset": {"type": "integer", "description": "Character offset for long items (default 0)"},
            "limit": {"type": "integer", "description": "Characters to return (default 20000)"}
        }})
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let seq = opt_u(&a, "ref").ok_or_else(|| anyhow::anyhow!("ref is required"))? as i64;
        let Some(e) = ctx.ws.store().event(seq)? else {
            bail!("no item #{seq}")
        };
        // Own timeline, or one of this agent's helpers.
        let owner = e.agent_id.clone().unwrap_or_default();
        let mine = owner == ctx.agent.id
            || ctx
                .ws
                .agents()?
                .iter()
                .any(|h| h.id == owner && h.parent.as_deref() == Some(ctx.agent.id.as_str()));
        if !mine || ctx.ws.store().rewound_ranges()?.iter().any(|(a, b)| *a < seq && seq < *b) {
            bail!("#{seq} is not part of your conversation");
        }
        let (label, text) = match e.kind {
            EventKind::Message { text, .. } => ("message", text),
            EventKind::Assistant {
                content,
                tool_calls,
                ..
            } => {
                let mut t = content;
                for c in tool_calls {
                    t.push_str(&format!("\n→ {}({})", c.name, c.arguments));
                }
                ("your earlier reply", t)
            }
            EventKind::ToolResult {
                name,
                output,
                is_error,
                ..
            } => (
                if is_error {
                    "tool error"
                } else {
                    "tool output"
                },
                format!("[{name}]\n{output}"),
            ),
            _ => bail!("#{seq} is not a message or tool output"),
        };
        let total = text.chars().count();
        let offset = opt_u(&a, "offset").unwrap_or(0) as usize;
        let limit = opt_u(&a, "limit").unwrap_or(20_000).clamp(100, 100_000) as usize;
        if offset >= total.max(1) {
            bail!("offset {offset} is past the end ({total} characters)");
        }
        let page: String = text.chars().skip(offset).take(limit).collect();
        let end = offset + page.chars().count();
        let more = if end < total {
            format!("; next: offset={end}")
        } else {
            " [end]".into()
        };
        Ok(format!(
            "#{seq} ({label}), characters {offset}-{end} of {total}{more}\n\n{page}"
        ))
    }
}
