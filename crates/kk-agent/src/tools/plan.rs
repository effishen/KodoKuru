//! `submit_plan`: in plan-first workspaces the agent investigates read-only,
//! then asks the user to approve a plan. Approval unlocks changes for the
//! current request (enforced by the tool layer, not the prompt).

use super::{s, Tool, ToolCtx};
use anyhow::Result;
use async_trait::async_trait;
use kk_core::*;
use serde_json::{json, Value};
use std::sync::Arc;

pub fn tools() -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(SubmitPlan)]
}

struct SubmitPlan;

#[async_trait]
impl Tool for SubmitPlan {
    fn name(&self) -> &'static str {
        "submit_plan"
    }
    fn group(&self) -> &'static str {
        "core"
    }
    fn changes_things(&self) -> bool {
        false
    }
    fn editable(&self) -> bool {
        true
    }
    fn description(&self) -> String {
        "Ask the user to approve your plan before making changes (plan-first workspaces). Give the goal, the steps, the files or systems you will change, risks, and how you will verify the result. The user can edit or reject it; once approved you may make changes for this request.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["plan"], "properties": {
            "plan": {"type": "string", "description": "The plan, in Markdown"}
        }})
    }
    async fn available(&self, ctx: &ToolCtx) -> bool {
        ctx.agent.is_main() && ctx.ws.settings().approval_mode == ApprovalMode::PlanFirst
    }
    async fn approval(&self, _ctx: &ToolCtx, a: &Value) -> Option<String> {
        let plan = a["plan"].as_str().unwrap_or("").trim();
        let first = plan
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("(empty plan)");
        Some(format!(
            "Approve this plan? {}",
            first.trim_start_matches('#').trim()
        ))
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let plan = s(&a, "plan")?.trim().to_string();
        anyhow::ensure!(!plan.is_empty(), "the plan is empty");
        ctx.ws
            .emit(Some(&ctx.agent.id), EventKind::PlanApproved { plan })?;
        Ok("The user approved the plan. You may now make the changes for this request: follow the plan, and tell the user if it has to change.".into())
    }
}
