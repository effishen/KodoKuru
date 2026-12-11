//! The engineering ledger: requirements, constraints, decisions, known
//! failures and regression tests, kept apart from the conversation so they
//! survive compaction and new conversations. Stored as events (portable,
//! nothing deleted); the latest version of each entry wins.

use super::{opt_s, s, Tool, ToolCtx};
use anyhow::{bail, Result};
use async_trait::async_trait;
use kk_core::*;
use serde_json::{json, Value};
use std::sync::Arc;

pub fn tools() -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(Record), Arc::new(Search)]
}

pub fn kind_of(s: &str) -> Result<LedgerKind> {
    Ok(match s {
        "requirement" => LedgerKind::Requirement,
        "constraint" => LedgerKind::Constraint,
        "decision" => LedgerKind::Decision,
        "failure" => LedgerKind::Failure,
        "regression_test" => LedgerKind::RegressionTest,
        other => bail!("unknown ledger kind {other:?} (requirement, constraint, decision, failure, regression_test)"),
    })
}

pub fn render(e: &LedgerItem, full: bool) -> String {
    let mut t = format!("[{}] {:?} ({}) {}", e.id, e.kind, e.status, e.title);
    if full {
        if !e.detail.trim().is_empty() {
            t.push_str(&format!(
                "\n    {}",
                e.detail.trim().replace('\n', "\n    ")
            ));
        }
        if let Some(c) = &e.command {
            t.push_str(&format!("\n    command: {c}"));
        }
        if let Some(x) = &e.expect {
            t.push_str(&format!("\n    expect: {x}"));
        }
        if let Some(s) = &e.supersedes {
            t.push_str(&format!("\n    supersedes: {s}"));
        }
        if !e.refs.is_empty() {
            t.push_str(&format!(
                "\n    evidence: {}",
                e.refs
                    .iter()
                    .map(|r| format!("#{r}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    t
}

/// Write a new version of an entry (new or existing id). Supersession marks
/// the old entry superseded. Shared by the tool and the user's API.
pub fn upsert(ws: &crate::workspace::Workspace, mut e: LedgerItem) -> Result<LedgerItem> {
    anyhow::ensure!(!e.title.trim().is_empty(), "the entry needs a title");
    let all = ws.store().ledger()?;
    if e.id.is_empty() {
        let prefix = match e.kind {
            LedgerKind::Requirement => "R",
            LedgerKind::Constraint => "C",
            LedgerKind::Decision => "D",
            LedgerKind::Failure => "F",
            LedgerKind::RegressionTest => "T",
        };
        let n = all.iter().filter(|x| x.id.starts_with(prefix)).count() + 1;
        e.id = format!("{prefix}{n}");
    }
    if e.kind == LedgerKind::RegressionTest {
        anyhow::ensure!(
            e.command.as_deref().is_some_and(|c| !c.trim().is_empty()),
            "a regression test needs the command that runs it"
        );
    }
    if let Some(old) = e.supersedes.clone() {
        let Some(mut prev) = all.into_iter().find(|x| x.id == old) else {
            bail!("no ledger entry {old}")
        };
        prev.status = "superseded".into();
        prev.updated = now();
        ws.emit(None, EventKind::LedgerEntry { entry: prev })?;
    }
    e.updated = now();
    ws.emit(None, EventKind::LedgerEntry { entry: e.clone() })?;
    Ok(e)
}

struct Record;
#[async_trait]
impl Tool for Record {
    fn name(&self) -> &'static str {
        "ledger_record"
    }
    fn group(&self) -> &'static str {
        "core"
    }
    fn changes_things(&self) -> bool {
        false
    }
    fn description(&self) -> String {
        "Record a lasting fact in the workspace's engineering ledger, which survives compaction and new conversations: a requirement or constraint from the user, a design decision (with why), a known failure, or a regression test that must keep passing (with its command). Update an entry by giving its id; replace one with supersedes. Reviewers check work against the ledger.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["kind", "title"], "properties": {
            "kind": {"type": "string", "enum": ["requirement", "constraint", "decision", "failure", "regression_test"]},
            "title": {"type": "string", "description": "one line"},
            "detail": {"type": "string", "description": "the full statement, rationale, or failure description"},
            "id": {"type": "string", "description": "existing entry to update"},
            "status": {"type": "string", "enum": ["active", "resolved", "retired"], "description": "e.g. resolved for a fixed failure"},
            "supersedes": {"type": "string", "description": "id of the entry this replaces"},
            "command": {"type": "string", "description": "regression tests: the command that runs the test"},
            "expect": {"type": "string", "description": "regression tests: what passing looks like"},
            "refs": {"type": "array", "items": {"type": "integer"}, "description": "#numbers of the evidence"}
        }})
    }
    async fn available(&self, ctx: &ToolCtx) -> bool {
        ctx.agent.is_main()
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let existing = match opt_s(&a, "id") {
            Some(id) => Some(
                ctx.ws
                    .store()
                    .ledger()?
                    .into_iter()
                    .find(|x| x.id == id)
                    .ok_or_else(|| anyhow::anyhow!("no ledger entry {id}"))?,
            ),
            None => None,
        };
        let e = LedgerItem {
            id: existing.as_ref().map(|x| x.id.clone()).unwrap_or_default(),
            kind: kind_of(s(&a, "kind")?)?,
            title: s(&a, "title")?.trim().to_string(),
            detail: opt_s(&a, "detail")
                .map(str::to_string)
                .or(existing.as_ref().map(|x| x.detail.clone()))
                .unwrap_or_default(),
            status: opt_s(&a, "status").unwrap_or("active").to_string(),
            supersedes: opt_s(&a, "supersedes").map(str::to_string),
            command: opt_s(&a, "command")
                .map(str::to_string)
                .or(existing.as_ref().and_then(|x| x.command.clone())),
            expect: opt_s(&a, "expect")
                .map(str::to_string)
                .or(existing.as_ref().and_then(|x| x.expect.clone())),
            refs: a["refs"]
                .as_array()
                .map(|v| v.iter().filter_map(|x| x.as_i64()).collect())
                .unwrap_or_default(),
            by: Sender::agent(&ctx.agent.id),
            updated: now(),
        };
        let e = upsert(&ctx.ws, e)?;
        Ok(format!("Recorded {}", render(&e, false)))
    }
}

struct Search;
#[async_trait]
impl Tool for Search {
    fn name(&self) -> &'static str {
        "ledger_search"
    }
    fn group(&self) -> &'static str {
        "core"
    }
    fn changes_things(&self) -> bool {
        false
    }
    fn description(&self) -> String {
        "Search the workspace's engineering ledger (requirements, constraints, decisions, known failures, regression tests) by words and/or kind. Check it before changing direction or declaring work done.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {
            "query": {"type": "string", "description": "words to match in title or detail (empty = all)"},
            "kind": {"type": "string", "enum": ["requirement", "constraint", "decision", "failure", "regression_test"]},
            "include_inactive": {"type": "boolean", "description": "also superseded/resolved/retired entries"}
        }})
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let words: Vec<String> = opt_s(&a, "query")
            .unwrap_or("")
            .to_lowercase()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let kind = opt_s(&a, "kind").map(kind_of).transpose()?;
        let inactive = a["include_inactive"].as_bool().unwrap_or(false);
        let hits: Vec<String> = ctx
            .ws
            .store()
            .ledger()?
            .into_iter()
            .filter(|e| inactive || e.status == "active")
            .filter(|e| kind.is_none_or(|k| e.kind == k))
            .filter(|e| {
                let hay = format!(
                    "{} {} {}",
                    e.title,
                    e.detail,
                    e.command.clone().unwrap_or_default()
                )
                .to_lowercase();
                words.iter().all(|w| hay.contains(w))
            })
            .map(|e| render(&e, true))
            .collect();
        if hits.is_empty() {
            return Ok("No matching ledger entries.".into());
        }
        Ok(format!(
            "{} entr{}:\n{}",
            hits.len(),
            if hits.len() == 1 { "y" } else { "ies" },
            hits.join("\n")
        ))
    }
}
