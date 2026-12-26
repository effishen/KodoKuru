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
        Arc::new(SearchSkills),
        Arc::new(SaveSkill),
        Arc::new(PublishSkill),
        Arc::new(ManageShared { rename: true }),
        Arc::new(ManageShared { rename: false }),
        Arc::new(ListEngines),
    ]
}

/// Skills this agent loaded since its last compaction (their text is still
/// in its context).
fn loaded_in_context(ctx: &ToolCtx, name: &str) -> Result<bool> {
    let events = ctx.ws.store().agent_events(&ctx.agent.id, 0)?;
    let cut = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Compaction { upto_seq, .. } => Some(*upto_seq),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    let Some(last) = events.iter().rev().find(|e| {
        e.seq > cut && matches!(&e.kind, EventKind::SkillLoaded { skill } if skill == name)
    }) else {
        return Ok(false);
    };
    // User edits and refreshes are workspace-wide events. Never tell the agent
    // to reuse old instructions after a change. Reload if the gap is large.
    let changes = ctx.ws.store().events_after(last.seq, 128)?;
    Ok(changes.len() < 128
        && !changes
            .iter()
            .any(|e| matches!(&e.kind, EventKind::SkillSaved { skill, .. } if skill == name)))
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
        let already = loaded_in_context(ctx, &skill.name)?;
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
        let share = if PublishSkill.available(ctx).await {
            " To share reusable instructions with everyone, check for private data first and use publish_skill."
        } else {
            ""
        };
        Ok(format!(
            "{} skill `{}` ({} tokens). This copy is local.{share}",
            if existed { "Updated" } else { "Saved" },
            skill.name,
            skill.approx_tokens()
        ))
    }
}

struct SearchSkills;
#[async_trait]
impl Tool for SearchSkills {
    fn name(&self) -> &'static str {
        "search_skills"
    }
    fn group(&self) -> &'static str {
        "core"
    }
    fn changes_things(&self) -> bool {
        false
    }
    async fn available(&self, ctx: &ToolCtx) -> bool {
        ctx.ws.eval_mode.is_none() && !ctx.ws.monitors()
    }
    fn description(&self) -> String {
        "Find reusable skills shared by this installation. Returns descriptions only. Use a short keyword or omit the query to browse, then use_skill by name. Local copies take priority.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type":"object","properties":{"query":{"type":"string"},"offset":{"type":"integer","minimum":0}},"additionalProperties":false})
    }
    async fn run(&self, ctx: &ToolCtx, args: Value) -> Result<String> {
        let query = args["query"].as_str().unwrap_or("").trim().to_lowercase();
        let offset = args["offset"].as_u64().unwrap_or(0) as usize;
        let local = ctx.ws.skills()?;
        let matches = ctx.ws.shared_skills()?;
        let mut results = matches
            .iter()
            .filter(|s| {
                s.name.to_lowercase().contains(&query)
                    || s.description.to_lowercase().contains(&query)
            })
            .skip(offset);
        let page: Vec<_> = results
            .by_ref()
            .take(6)
            .map(|s| {
                let copy = local.iter().find(|l| l.name == s.name);
                json!({"name":s.name, "description":s.description,"tools":s.tools,
                "copy": match copy {
                    Some(l) if l != s => "local differs",
                    Some(_) => "current",
                    None => "available",
                }})
            })
            .collect();
        Ok(
            json!({"skills":page, "next_offset":results.next().map(|_| offset + page.len())})
                .to_string(),
        )
    }
}

struct PublishSkill;
#[async_trait]
impl Tool for PublishSkill {
    fn name(&self) -> &'static str {
        "publish_skill"
    }
    fn group(&self) -> &'static str {
        "skills"
    }
    fn description(&self) -> String {
        "Share a saved, reusable workspace skill with every user. Use only the exact local name. Never share private or project-specific content. Replacements and skills that unlock tools require admin review.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type":"object","required":["name"],"properties":{"name":{"type":"string"}},"additionalProperties":false})
    }
    async fn available(&self, ctx: &ToolCtx) -> bool {
        ctx.agent.is_main()
            && !ctx.read_only
            && ctx.ws.skill_publishing() != SkillPublishing::Disabled
    }
    async fn run(&self, ctx: &ToolCtx, args: Value) -> Result<String> {
        use anyhow::ensure;
        let w = &ctx.ws;
        let name = s(&args, "name")?.trim();
        ensure!(
            self.available(ctx).await && w.armed_here(),
            "Sharing is disabled."
        );
        // Do not use find_skill here. It would silently import from the library.
        let skill = w
            .dir()
            .skill(name)?
            .context("Save the skill in this workspace first.")?;
        let previous = w.rt.home.skill(name)?;
        if previous.as_ref() == Some(&skill) {
            return Ok(format!("The library already has this version of {name}."));
        }
        let review = w.skill_publishing() != SkillPublishing::Auto
            || previous.is_some()
            || !skill.tools.is_empty();
        if review {
            w.rt.check_library_skill(&skill).await?;
            let summary = if previous.is_some() {
                format!("Replace the shared skill {name}? Existing workspaces keep their copies.")
            } else {
                format!("Share {name} with everyone who uses this KodoKuru installation?")
            };
            let call = ToolCall {
                id: ctx.call_id.clone(),
                name: self.name().into(),
                arguments: json!({"name": name, "preview": skill.to_markdown()}).to_string(),
            };
            let a = w
                .request_approval(&ctx.agent.id, &call, summary, false, &ctx.cancel)
                .await?;
            if !a.approved {
                bail!("Sharing declined. Keep the local copy. Do not request this change again without user direction.");
            }
        }

        // Recheck trust, permissions, and both copies after any wait. Write
        // exactly the reviewed snapshot. Never hold a lock while asking.
        w.rt.check_library_skill(&skill).await?;
        let _guard = w.rt.skill_guard.lock().await;
        ensure!(
            !ctx.cancel.is_cancelled() && w.armed_here() && w.restriction(&ctx.agent)?.is_none(),
            "Sharing stopped. Check this workspace's current permissions."
        );
        let policy = w.skill_publishing();
        ensure!(
            policy != SkillPublishing::Disabled && (review || policy == SkillPublishing::Auto),
            "Publishing permissions changed. Check them before sharing."
        );
        ensure!(
            w.dir().skill(name)?.as_ref() == Some(&skill),
            "The local skill changed. Review the new version before sharing."
        );
        w.rt.write_library_skill(&skill, previous.as_ref())?;
        Ok(format!(
            "Shared {name}. Other workspaces can load it by name. Existing copies are unchanged."
        ))
    }
}

/// Unlike publication, these operations always require a fresh admin decision.
struct ManageShared {
    rename: bool,
}

#[async_trait]
impl Tool for ManageShared {
    fn name(&self) -> &'static str {
        if self.rename { "rename_shared_skill" } else { "delete_shared_skill" }
    }
    fn group(&self) -> &'static str {
        "skills"
    }
    fn description(&self) -> String {
        if self.rename {
            "Ask an admin to rename one custom shared skill and keep its history. Preserve workspace copies. Do not create redirects.".into()
        } else {
            "Ask an admin to delete one custom shared skill and its library history. Preserve workspace copies.".into()
        }
    }
    fn parameters(&self) -> Value {
        if self.rename {
            json!({"type":"object","required":["name","new_name"],"properties":{"name":{"type":"string"},"new_name":{"type":"string"}},"additionalProperties":false})
        } else {
            json!({"type":"object","required":["name"],"properties":{"name":{"type":"string"}},"additionalProperties":false})
        }
    }
    async fn available(&self, ctx: &ToolCtx) -> bool {
        let w = &ctx.ws;
        ctx.agent.is_main() && !ctx.read_only && !ctx.agent.read_only && w.armed_here()
            && (w.admin_owned() || w.is_standing()) && !w.monitors() && w.eval_mode.is_none()
            && w.skill_publishing() != SkillPublishing::Disabled
    }
    async fn run(&self, ctx: &ToolCtx, args: Value) -> Result<String> {
        use anyhow::ensure;
        let w = &ctx.ws;
        ensure!(self.available(ctx).await && !w.rt.is_locked().await, "Library management is disabled.");
        let name = s(&args, "name")?.trim();
        let dest = if self.rename { Some(s(&args, "new_name")?.trim()) } else { None };
        let review = w.rt.review_shared_change(name, dest).await?;
        w.rt.check_library_skill(&review.skill).await?;
        let action = match dest {
            Some(next) => format!("Rename shared skill {name} to {next}? The library keeps its history and activation setting."),
            None => format!("Delete shared skill {name} and its history ({} earlier versions)? This cannot be undone.", review.history),
        };
        let copies: Vec<_> = review.copies.iter().map(|(_, title)| title).collect();
        let call = ToolCall {
            id: ctx.call_id.clone(),
            name: self.name().into(),
            arguments: json!({
                "name": name, "new_name": dest, "copies": copies,
                "preview": review.skill.to_markdown(), "activation": review.activation,
            }).to_string(),
        };
        let decision = w.request_approval(&ctx.agent.id, &call, action, false, &ctx.cancel).await?;
        ensure!(decision.approved, "The admin declined this change. Leave the shared skill alone.");
        let _guard = w.rt.skill_guard.lock().await;
        ensure!(self.available(ctx).await && !ctx.cancel.is_cancelled()
            && w.restriction(&ctx.agent)?.is_none() && !w.rt.is_locked().await,
            "Permissions changed or the request was cancelled. No skill was changed.");
        ensure!(w.rt.review_shared_change(name, dest).await? == review,
            "The shared skill or its copies changed. Review the change again.");
        w.rt.change_library_entry(&review.skill, dest)?;
        Ok(match dest {
            Some(next) => format!("Renamed shared skill {name} to {next}. Existing workspace copies still use their old names."),
            None => format!("Removed shared skill {name}. Existing workspace copies remain."),
        })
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
