//! Tools for referenced workspaces (see `crate::refs`): an overview, the
//! conversation, search, and questions to the other agent. All read-only;
//! the files are at `/refs/<name>/...` for the file tools.

use super::{opt_u, s, Tool, ToolCtx};
use anyhow::{bail, Result};
use async_trait::async_trait;
use kk_core::*;
use serde_json::{json, Value};
use std::sync::Arc;

use crate::refs::{self, label};
use crate::workspace::Workspace;

pub fn tools() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(RefInfo),
        Arc::new(RefConversation),
        Arc::new(RefSearch),
        Arc::new(RefAsk),
    ]
}

pub const GROUP: &str = "refs";

fn name_param() -> Value {
    json!({"type": "string", "description": "The name of the reference (as in the prompt, for example `re`)"})
}

/// Events that the conversation is made of, without undone (rewound) ones.
fn conversation(a: &Workspace, events: Vec<Event>) -> Result<Vec<Event>> {
    let mut events = a.store().visible_events(events)?;
    events.retain(|e| {
        matches!(
            e.kind,
            EventKind::Message { .. } | EventKind::Assistant { .. } | EventKind::ToolResult { .. }
        )
    });
    Ok(events)
}

fn status(a: &Workspace) -> String {
    let Ok(main) = a.main_agent() else {
        return "unknown".into();
    };
    match a.store().run_state(&main.id).ok().flatten() {
        Some(RunState::Running) => "working".into(),
        Some(RunState::Paused { reason }) => format!("paused ({reason})"),
        Some(RunState::Error { .. }) => "stopped with an error".into(),
        Some(RunState::WaitingApproval) => "waiting for its user's approval".into(),
        _ if a.is_running(&main.id) => "working".into(),
        _ => "idle".into(),
    }
}

struct RefInfo;
#[async_trait]
impl Tool for RefInfo {
    fn name(&self) -> &'static str {
        "ref_info"
    }
    fn group(&self) -> &'static str {
        GROUP
    }
    fn changes_things(&self) -> bool {
        false
    }
    fn description(&self) -> String {
        "Overview of a referenced workspace: what it is for, its status, its latest final reply, its checklist, ledger, tasks, attachments, VMs and skills. Read-only.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["name"], "properties": {"name": name_param()}})
    }
    async fn available(&self, ctx: &ToolCtx) -> bool {
        !ctx.ws.linked().is_empty()
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let name = s(&a, "name")?;
        let (l, w) = ctx.ws.linked_named(name)?;
        let title = w.name();
        let store = w.store();
        let last = store.last_seq()?;
        let mut o = format!(
            "{}\nWorkspace \"{title}\" (reference `{name}`)",
            label(name, &title)
        );
        if !l.r.role.trim().is_empty() {
            o.push_str(&format!(" — {}", l.r.role.trim()));
        }
        o.push_str(&format!(
            "\nIts agent: {}. Events: {last}. You were last told about event #{}.\n",
            status(&w),
            l.r.seen
        ));
        let main = w.main_agent()?;
        let events = store.visible_agent_events(&main.id, 0)?;
        if let Some((seq, text)) = events.iter().rev().find_map(|e| match &e.kind {
            EventKind::Assistant {
                content,
                tool_calls,
                cut_off: None,
                ..
            } if tool_calls.is_empty() && !content.trim().is_empty() => {
                Some((e.seq, content.clone()))
            }
            _ => None,
        }) {
            o.push_str(&format!(
                "\n## Its latest final reply (#{seq})\n{}\n",
                kk_llm::truncate(text.trim(), 3000)
            ));
        }
        let checklist = store.checklist(&main.id)?;
        if !checklist.is_empty() {
            o.push_str(&format!(
                "\n## Its checklist\n{}\n",
                super::render_checklist(&checklist)
            ));
        }
        let ledger: Vec<_> = store
            .ledger()?
            .into_iter()
            .filter(|e| e.status == "active")
            .collect();
        if !ledger.is_empty() {
            o.push_str("\n## Its ledger (active)\n");
            for e in ledger.iter().take(60) {
                o.push_str(&format!("- [{}] {:?}: {}", e.id, e.kind, e.title));
                if !e.detail.trim().is_empty() {
                    o.push_str(&format!(" — {}", kk_llm::truncate(e.detail.trim(), 300)));
                }
                o.push('\n');
            }
        }
        let tasks = store.tasks()?;
        if !tasks.is_empty() {
            let agents = w.agents()?;
            o.push_str("\n## Its tasks\n");
            for t in tasks.iter().take(40) {
                o.push_str(&format!("- {}\n", super::board::render_task(t, &agents)));
            }
        }
        let attachments: Vec<String> = store
            .events_after(0, 100_000)?
            .into_iter()
            .filter_map(|e| match e.kind {
                EventKind::Attachment { root, path, .. } => {
                    Some(format!("/refs/{name}/{root}/{path}"))
                }
                _ => None,
            })
            .collect();
        if !attachments.is_empty() {
            o.push_str("\n## Its attachments\n");
            for p in attachments.iter().rev().take(30) {
                o.push_str(&format!("- {p}\n"));
            }
        }
        let envs = w.env_recipes().unwrap_or_default();
        if !envs.is_empty() {
            o.push_str(
                "\n## Its VMs (you cannot use them; data on their own disks is not visible)\n",
            );
            for e in &envs {
                o.push_str(&format!("- `{}` ({:?})\n", e.name, e.kind));
            }
        }
        let skills = w.skills().unwrap_or_default();
        if !skills.is_empty() {
            let names: Vec<_> = skills.iter().map(|s| s.name.as_str()).collect();
            o.push_str(&format!("\n## Its skills\n{}\n", names.join(", ")));
        }
        o.push_str(&format!(
            "\nFiles: `list_files path=/refs/{name}/files`. Conversation: `ref_conversation(name=\"{name}\")`. Secrets are never visible to agents, in any workspace.\n"
        ));
        Ok(w.scrub(&o).await)
    }
}

struct RefConversation;
#[async_trait]
impl Tool for RefConversation {
    fn name(&self) -> &'static str {
        "ref_conversation"
    }
    fn group(&self) -> &'static str {
        GROUP
    }
    fn changes_things(&self) -> bool {
        false
    }
    fn description(&self) -> String {
        "Read the conversation of a referenced workspace: messages, replies, tool calls and results of all its agents, with event numbers (#seq). Without `after` or `before` you get the latest events. Page forward with `after`, back with `before`. Give `seq` to read one event in full. Read-only.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["name"], "properties": {
            "name": name_param(),
            "after": {"type": "integer", "description": "Events after this #seq (0: from the start)"},
            "before": {"type": "integer", "description": "Events before this #seq"},
            "seq": {"type": "integer", "description": "Read this one event in full"},
            "limit": {"type": "integer", "description": "Events to return (default 30, max 100)"},
            "tool_output": {"type": "integer", "description": "Characters of each tool result (default 1500, max 8000)"}
        }})
    }
    async fn available(&self, ctx: &ToolCtx) -> bool {
        !ctx.ws.linked().is_empty()
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let name = s(&a, "name")?;
        let (_, w) = ctx.ws.linked_named(name)?;
        let title = w.name();
        let store = w.store();
        let agents = w.agents()?;
        let limit = opt_u(&a, "limit").unwrap_or(30).clamp(1, 100) as usize;
        let chars = opt_u(&a, "tool_output").unwrap_or(1500).clamp(200, 8000) as usize;
        let head = label(name, &title);
        if let Some(seq) = opt_u(&a, "seq") {
            let Some(e) = store.event(seq as i64)? else {
                bail!("no event #{seq} in `{name}`");
            };
            let events = conversation(&w, vec![e])?;
            if events.is_empty() {
                bail!("no such conversation event #{seq}");
            }
            let text = crate::context::render_plain(&events, &agents, 50_000);
            return Ok(format!("{head}\n{}", w.scrub(&text).await));
        }
        let last = store.last_seq()?;
        let events = match (opt_u(&a, "after"), opt_u(&a, "before")) {
            (Some(after), _) => {
                let mut out = Vec::new();
                let mut from = after as i64;
                while out.len() < limit && from < last {
                    let batch = store.events_after(from, 500)?;
                    let Some(end) = batch.last().map(|e| e.seq) else {
                        break;
                    };
                    out.extend(conversation(&w, batch)?);
                    from = end;
                }
                out.truncate(limit);
                out
            }
            (None, before) => {
                let before = before.map(|b| b as i64).unwrap_or(last + 1);
                let mut out: Vec<Event> = Vec::new();
                let mut to = before;
                while out.len() < limit && to > 1 {
                    let from = (to - 500).max(0);
                    let mut batch = conversation(&w, store.events_after(from, 500)?)?;
                    batch.retain(|e| e.seq < to);
                    batch.extend(out);
                    out = batch;
                    to = from + 1;
                    if from == 0 {
                        break;
                    }
                }
                let skip = out.len().saturating_sub(limit);
                out.split_off(skip)
            }
        };
        if events.is_empty() {
            return Ok(format!(
                "{head}\nNo events there. The latest event is #{last}."
            ));
        }
        let (first, end) = (events[0].seq, events[events.len() - 1].seq);
        let body = crate::context::render_plain(&events, &agents, chars).replace(
            "full output via recall(ref=",
            &format!("full output via ref_conversation(name=\"{name}\", seq="),
        );
        let mut o = format!("{head}\nEvents #{first}–#{end} of #{last}:\n\n{body}");
        if first > 1 {
            o.push_str(&format!(
                "Earlier: ref_conversation(name=\"{name}\", before={first}). "
            ));
        }
        if end < last {
            o.push_str(&format!(
                "Later: ref_conversation(name=\"{name}\", after={end})."
            ));
        }
        Ok(w.scrub(&o).await)
    }
}

struct RefSearch;
#[async_trait]
impl Tool for RefSearch {
    fn name(&self) -> &'static str {
        "ref_search"
    }
    fn group(&self) -> &'static str {
        GROUP
    }
    fn changes_things(&self) -> bool {
        false
    }
    fn description(&self) -> String {
        "Search the conversation of a referenced workspace (messages, replies, tool calls and results; not case-sensitive). Returns event numbers with short extracts, newest first; read one with ref_conversation(seq=...). To search its files, use search_text with path /refs/<name>/files.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["name", "query"], "properties": {
            "name": name_param(),
            "query": {"type": "string", "description": "Text to find"},
            "limit": {"type": "integer", "description": "Results (default 20, max 60)"}
        }})
    }
    async fn available(&self, ctx: &ToolCtx) -> bool {
        !ctx.ws.linked().is_empty()
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let name = s(&a, "name")?;
        let query = s(&a, "query")?.trim().to_lowercase();
        anyhow::ensure!(!query.is_empty(), "the query is empty");
        let limit = opt_u(&a, "limit").unwrap_or(20).clamp(1, 60) as usize;
        let (_, w) = ctx.ws.linked_named(name)?;
        let title = w.name();
        let agents = w.agents()?;
        let who = |id: &Option<String>| {
            id.as_ref()
                .and_then(|id| agents.iter().find(|a| &a.id == id))
                .map(|a| a.name.clone())
                .unwrap_or_default()
        };
        let mut hits = Vec::new();
        for e in conversation(&w, w.store().events_after(0, 1_000_000)?)?
            .iter()
            .rev()
        {
            let (kind, texts): (&str, Vec<&str>) = match &e.kind {
                EventKind::Message { text, .. } => ("message", vec![text]),
                EventKind::Assistant {
                    content,
                    tool_calls,
                    ..
                } => (
                    "reply",
                    std::iter::once(content.as_str())
                        .chain(tool_calls.iter().map(|c| c.arguments.as_str()))
                        .collect(),
                ),
                EventKind::ToolResult { output, .. } => ("tool result", vec![output]),
                _ => continue,
            };
            for t in texts {
                if let Some(snip) = snippet(t, &query) {
                    hits.push(format!("#{} {kind} ({}): {snip}", e.seq, who(&e.agent_id)));
                    break;
                }
            }
            if hits.len() >= limit {
                break;
            }
        }
        let head = label(name, &title);
        if hits.is_empty() {
            return Ok(format!(
                "{head}\nNo match for \"{query}\" in its conversation."
            ));
        }
        let o = format!(
            "{head}\n{}\nRead one: ref_conversation(name=\"{name}\", seq=<#>), or the events around it with after=<#-5>.",
            hits.join("\n")
        );
        Ok(w.scrub(&o).await)
    }
}

/// About 240 characters around the first match, on one line.
fn snippet(text: &str, query: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let at = lower.find(query)?;
    // Byte offsets in `lower` can differ from `text`; work on chars.
    let chars: Vec<char> = text.chars().collect();
    let at_char = lower[..at].chars().count();
    let start = at_char.saturating_sub(100);
    let end = (at_char + query.chars().count() + 140).min(chars.len());
    let mut s: String = chars[start..end].iter().collect();
    s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(format!(
        "{}{s}{}",
        if start > 0 { "…" } else { "" },
        if end < chars.len() { "…" } else { "" }
    ))
}

struct RefAsk;
#[async_trait]
impl Tool for RefAsk {
    fn name(&self) -> &'static str {
        "ref_ask"
    }
    fn group(&self) -> &'static str {
        GROUP
    }
    fn changes_things(&self) -> bool {
        false
    }
    fn description(&self) -> String {
        "Ask the agent of a referenced workspace a question about its work (for example a detail that its conversation and files do not make clear). The question appears in its conversation, and its user sees it. The answer comes later as a message to you: continue with other work, or give your final reply and continue when the answer comes. Ask precise, self-contained questions.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["name", "question"], "properties": {
            "name": name_param(),
            "question": {"type": "string", "description": "The question, complete and self-contained"}
        }})
    }
    async fn available(&self, ctx: &ToolCtx) -> bool {
        ctx.agent.is_main() && !ctx.ws.linked().is_empty()
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let name = s(&a, "name")?;
        let question = s(&a, "question")?.trim();
        anyhow::ensure!(!question.is_empty(), "the question is empty");
        if let Some(why) = refs::ask_blocked(&ctx.ws, &ctx.agent.id)? {
            bail!("You cannot ask now: {why}.");
        }
        let (_, w) = ctx.ws.linked_named(name)?;
        refs::ask(&w, &ctx.ws, question)?;
        Ok(format!(
            "Your question is in the conversation of \"{}\" (`{name}`). Its agent answers when it is free; the answer comes to you as a message. Continue with other work, or give your final reply now.",
            w.name()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::snippet;

    #[test]
    fn snippets_are_short_and_safe_with_unicode() {
        let t = format!(
            "{}Ünïcode ÄÖ the OFFSET is 0x40 here{}",
            "x".repeat(300),
            "y".repeat(300)
        );
        let s = snippet(&t, "offset").unwrap();
        assert!(s.contains("OFFSET is 0x40") && s.starts_with('…') && s.ends_with('…'));
        assert!(s.chars().count() < 260);
        assert!(snippet("nothing", "offset").is_none());
    }
}
