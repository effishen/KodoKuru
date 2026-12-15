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
    /// Delegating changes nothing by itself; every helper call is checked
    /// on its own (a restricted agent gets restricted helpers).
    fn changes_things(&self) -> bool {
        false
    }
    fn group(&self) -> &'static str {
        "delegate"
    }
    fn description(&self) -> String {
        "Give one self-contained task to a helper agent with a fresh, empty context; returns the helper's final report and the files it changed. Use for an independent check, for exploring lots of material when you only need the conclusion, or for independent subtasks. Set read_only for helpers that only investigate or check: those run in parallel when you call delegate several times in one reply (and cannot change anything, enforced). Helpers that may change things run one after another so they never edit the same files at once. The helper sees only what you put in task and context.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["title", "task"], "properties": {
            "title": {"type": "string", "description": "a few words, shown to the user"},
            "task": {"type": "string", "description": "what to do and what to report back"},
            "context": {"type": "string", "description": "everything the helper needs to know: goal, relevant files, constraints, findings so far"},
            "skill": {"type": "string", "description": "a skill to preload into the helper"},
            "engine": {"type": "string", "description": "chat engine for the helper (default: same as yours)"},
            "read_only": {"type": "boolean", "description": "the helper only reads and runs things (enforced); read-only helpers run in parallel"}
        }})
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        if !ctx.agent.is_main() {
            bail!("helpers cannot delegate further");
        }
        let skill = match opt_s(&a, "skill") {
            Some(name) => Some(
                ctx.ws
                    .find_skill(name)?
                    .with_context(|| format!("no skill {name:?}"))?
                    .name,
            ),
            None => None,
        };
        let engine = opt_s(&a, "engine").map(str::to_string);
        // Validate the engine up front for a clear error.
        ctx.ws
            .rt
            .chat_engine(&ctx.ws.settings(), engine.as_deref())
            .await?;
        let title = s(&a, "title")?;
        let mut text = s(&a, "task")?.trim().to_string();
        if let Some(c) = opt_s(&a, "context") {
            text.push_str("\n\n## Context\n");
            text.push_str(c.trim());
        }
        // Each helper has its own checklist. A missing checklist on the
        // parent must not make a writing helper permanently read-only.
        let planning = ctx.ws.settings().approval_mode == kk_core::ApprovalMode::PlanFirst
            && !ctx.ws.plan_approved()?;
        let read_only = planning || a.get("read_only").and_then(Value::as_bool).unwrap_or(false);
        let helper = ctx
            .ws
            .create_helper_with(&ctx.agent, title, skill, engine, read_only)?;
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
        Ok(format!(
            "[Result from {} — \"{}\"]\n{}{}",
            helper.name,
            title,
            result,
            provenance(&ctx.ws, &helper.id)?
        ))
    }
}

/// What a helper changed, from its own tool calls: files written, edited,
/// moved or deleted, and whether it ran commands (which may change more).
fn provenance(ws: &crate::workspace::Workspace, helper_id: &str) -> Result<String> {
    let mut changed: Vec<String> = Vec::new();
    let mut commands = 0;
    let mut pending = std::collections::HashMap::new();
    for e in ws.store().agent_events(helper_id, 0)? {
        let c = match e.kind {
            EventKind::Assistant { tool_calls, .. } => {
                for call in tool_calls {
                    pending.insert(call.id.clone(), call);
                }
                continue;
            }
            EventKind::ToolResult { call_id, is_error, .. } => {
                let Some(call) = pending.remove(&call_id) else { continue };
                if is_error {
                    continue;
                }
                call
            }
            _ => continue,
        };
        let a: Value = serde_json::from_str(&c.arguments).unwrap_or(Value::Null);
        let path = |k: &str| a[k].as_str().map(str::to_string);
        match c.name.as_str() {
            "write_file" | "edit_file" | "delete_path" => {
                changed.extend(path("path").map(|p| {
                    format!(
                        "{} ({})",
                        p,
                        c.name.trim_end_matches("_file").trim_end_matches("_path")
                    )
                }))
            }
            "move_path" => changed.extend(
                path("from")
                    .zip(path("to"))
                    .map(|(f, t)| format!("{f} → {t} (move)")),
            ),
            "run_command" => commands += 1,
            _ => {}
        }
    }
    changed.dedup();
    let mut s = String::new();
    if !changed.is_empty() {
        s.push_str(&format!(
            "\n\n[KodoKuru] Files this helper changed: {}",
            changed.join(", ")
        ));
    }
    if commands > 0 {
        s.push_str(&format!(
            "\n[KodoKuru] It also ran {commands} command(s), which may have changed other files."
        ));
    }
    if changed.is_empty() && commands == 0 {
        s.push_str("\n\n[KodoKuru] The helper's confirmed operations changed no files.");
    }
    Ok(s)
}
