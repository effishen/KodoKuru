//! `delegate`: hand one task to a fresh-context helper and get its result.
//! Several `delegate` calls in one reply run in parallel (see agent.rs).

use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use kk_core::*;
use serde_json::{json, Value};
use std::sync::Arc;

use super::{opt_s, s, Tool, ToolCtx};

pub fn tools() -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(Delegate)]
}

pub const NAME: &str = "delegate";

pub struct Delegate;

#[async_trait]
impl Tool for Delegate {
    fn name(&self) -> &'static str {
        NAME
    }
    fn group(&self) -> &'static str {
        "delegate"
    }
    fn description(&self) -> String {
        "Give one self-contained task to a helper agent with a fresh, empty context; returns the helper's final report. Use for an independent check, for exploring lots of material when you only need the conclusion, or for independent subtasks (call it several times in one reply to run them in parallel). The helper sees only what you put in task and context.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["title", "task"], "properties": {
            "title": {"type": "string", "description": "a few words, shown to the user"},
            "task": {"type": "string", "description": "what to do and what to report back"},
            "context": {"type": "string", "description": "everything the helper needs to know: goal, relevant files, constraints, findings so far"},
            "skill": {"type": "string", "description": "a skill to preload into the helper"},
            "engine": {"type": "string", "description": "chat engine for the helper (default: same as yours)"}
        }})
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        if !ctx.agent.is_main() {
            bail!("helpers cannot delegate further");
        }
        let skill = match opt_s(&a, "skill") {
            Some(name) => Some(ctx.ws.find_skill(name)?.with_context(|| format!("no skill {name:?}"))?.name),
            None => None,
        };
        let engine = opt_s(&a, "engine").map(str::to_string);
        // Validate the engine up front for a clear error.
        ctx.ws.rt.chat_engine(&ctx.ws.settings(), engine.as_deref()).await?;
        let title = s(&a, "title")?;
        let mut text = s(&a, "task")?.trim().to_string();
        if let Some(c) = opt_s(&a, "context") {
            text.push_str("\n\n## Context\n");
            text.push_str(c.trim());
        }
        let helper = ctx.ws.create_helper(&ctx.agent, title, skill, engine)?;
        ctx.ws.emit(
            Some(&helper.id),
            EventKind::Message {
                to: helper.id.clone(),
                from: Sender::agent(&ctx.agent.id),
                text,
                kind: MessageKind::Delegation,
            },
        )?;
        let result = crate::agent::run_helper(&ctx.ws, &helper, &ctx.ctl, None).await?;
        Ok(format!("[Result from {} — \"{}\"]\n{}", helper.name, title, result))
    }
}
