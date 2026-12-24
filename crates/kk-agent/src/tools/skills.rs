//! Skills (progressive disclosure) and the engine catalog.

use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use kk_core::*;
use serde_json::{json, Value};
use std::sync::Arc;

use super::{s, str_list, Tool, ToolCtx, GROUPS};

pub fn tools() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(UseSkill),
        Arc::new(SaveSkill),
        Arc::new(ListEngines),
    ]
}

/// Skills this agent loaded since its last compaction (their text is still
/// in its context).
fn loaded_in_context(ctx: &ToolCtx) -> Result<Vec<String>> {
    let events = ctx.ws.store().agent_events(&ctx.agent.id, 0)?;
    let cut = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Compaction { upto_seq, .. } => Some(*upto_seq),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    Ok(events
        .iter()
        .filter(|e| e.seq > cut)
        .filter_map(|e| match &e.kind {
            EventKind::SkillLoaded { skill } => Some(skill.clone()),
            _ => None,
        })
        .collect())
}

struct UseSkill;
#[async_trait]
impl Tool for UseSkill {
    fn name(&self) -> &'static str {
        "use_skill"
    }
    fn changes_things(&self) -> bool {
        false
    }
    fn group(&self) -> &'static str {
        "core"
    }
    fn description(&self) -> String {
        "Load a skill's instructions (and any tools it needs). Do this before work that one of the listed skills covers, then follow the instructions.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["name"], "properties": {"name": {"type": "string"}}})
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let name = s(&a, "name")?.trim();
        let skill = ctx.ws.find_skill(name)?.with_context(|| {
            let names: Vec<String> = ctx
                .ws
                .skills()
                .unwrap_or_default()
                .into_iter()
                .map(|s| s.name)
                .collect();
            format!("no skill {name:?}; available: {}", names.join(", "))
        })?;
        let already = loaded_in_context(ctx)?.contains(&skill.name);
        ctx.ws.emit(
            Some(&ctx.agent.id),
            EventKind::SkillLoaded {
                skill: skill.name.clone(),
            },
        )?;
        if already {
            return Ok(format!("Skill `{}` is already loaded earlier in this conversation; follow those instructions.", skill.name));
        }
        let mut out = format!(
            "Skill `{}` loaded. Follow these instructions for this task.\n\n{}",
            skill.name,
            skill.body.trim()
        );
        if ctx.ws.eval_mode.is_none() && !skill.tools.is_empty() {
            out.push_str(&format!("\n\n(Tools unlocked: {})", skill.tools.join(", ")));
        }
        Ok(out)
    }
}

struct SaveSkill;
#[async_trait]
impl Tool for SaveSkill {
    fn name(&self) -> &'static str {
        "save_skill"
    }
    fn group(&self) -> &'static str {
        "skills"
    }
    fn description(&self) -> String {
        "Create or replace a skill in this workspace (same name replaces). The description decides when it gets used: start it with \"Use when…\".".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["name", "description", "body"], "properties": {
            "name": {"type": "string", "description": "lowercase-with-dashes"},
            "description": {"type": "string", "description": "one sentence: when to use it"},
            "body": {"type": "string", "description": "the instructions, in Markdown"},
            "tools": {"type": "array", "items": {"type": "string"}, "description": "extra tool groups it needs (env, state, media)"}
        }})
    }
    async fn approval(&self, ctx: &ToolCtx, a: &Value) -> Option<String> {
        (ctx.ws.settings().skill_policy == Policy::Ask).then(|| {
            format!(
                "Save skill `{}`: {}",
                a.get("name").and_then(|v| v.as_str()).unwrap_or("?"),
                a.get("description").and_then(|v| v.as_str()).unwrap_or("")
            )
        })
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let tools = str_list(&a, "tools");
        for t in &tools {
            if !GROUPS.iter().any(|(g, _)| g == t) {
                bail!("unknown tool group {t:?}");
            }
        }
        let skill = Skill {
            name: s(&a, "name")?.trim().to_lowercase(),
            description: s(&a, "description")?.trim().to_string(),
            tools,
            body: s(&a, "body")?.to_string(),
        };
        skill.validate()?;
        for other in ctx.ws.skills()? {
            if other.name != skill.name {
                let o = kk_core::skill::description_overlap(&other.description, &skill.description);
                if o >= 0.6 {
                    bail!(
                        "this description overlaps heavily with skill `{}` ({:.0}%); improve that skill instead (save with its name), or make the description more specific",
                        other.name,
                        o * 100.0
                    );
                }
            }
        }
        let existed = ctx.ws.skills()?.iter().any(|s| s.name == skill.name);
        ctx.ws.save_skill(&skill, Sender::agent(&ctx.agent.id))?;
        Ok(format!(
            "{} skill `{}` ({} tokens). The user can promote it to their library for all workspaces.",
            if existed { "Updated" } else { "Saved" },
            skill.name,
            skill.approx_tokens()
        ))
    }
}

struct ListEngines;
#[async_trait]
impl Tool for ListEngines {
    fn name(&self) -> &'static str {
        "list_engines"
    }
    fn changes_things(&self) -> bool {
        false
    }
    fn group(&self) -> &'static str {
        "core"
    }
    fn description(&self) -> String {
        "List the engines (chat models, text-to-speech, image…) with notes, cost, context size and status. Use it to pick an engine for a helper or for media.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }
    async fn run(&self, ctx: &ToolCtx, _a: Value) -> Result<String> {
        let engines = ctx.ws.rt.engines().await;
        let health = ctx.ws.rt.health().await;
        let settings = ctx.ws.settings();
        if engines.engines.is_empty() {
            return Ok("No engines are configured.".into());
        }
        let mut out = Vec::new();
        for e in &engines.engines {
            let h = health
                .iter()
                .find(|h| h.id == e.id)
                .map(|h| h.status.as_str())
                .unwrap_or("unknown");
            let ctx_size = e
                .limits(
                    health
                        .iter()
                        .find(|h| h.id == e.id)
                        .and_then(|h| h.backend_context),
                )
                .context_window;
            let allowed = if settings.engine_allowed(e) {
                ""
            } else {
                " [NOT allowed in this workspace]"
            };
            let default = if engines.default_chat == e.id {
                " (default chat)"
            } else {
                ""
            };
            out.push(format!(
                "- {}{default}: kind={} model={} cost={} status={h}{}{allowed}\n  {}",
                e.id,
                e.kind.as_str(),
                if e.model.is_empty() { "-" } else { &e.model },
                e.cost,
                if e.kind == EngineKind::Chat {
                    format!(" context={ctx_size}")
                } else {
                    String::new()
                },
                if e.notes.is_empty() {
                    "(no notes)"
                } else {
                    &e.notes
                }
            ));
        }
        Ok(out.join("\n"))
    }
}
