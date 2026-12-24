//! Eval cases: small end-to-end tasks with checks, run against real engines
//! to measure whether a change (prompt, skill, engine, verification mode)
//! makes KodoKuru better or worse. Each case runs several times because
//! agent behaviour is not deterministic.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalCase {
    pub id: String,
    #[serde(default)]
    pub description: String,
    /// Workspace template the case runs in.
    #[serde(default = "general")]
    pub template: String,
    /// The skill this case exercises (counts towards that skill's evals).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,
    /// The user's message.
    pub prompt: String,
    /// Files placed in the workspace before the run (path → content).
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    #[serde(default)]
    pub checks: Vec<Check>,
    #[serde(default = "two")]
    pub runs: u32,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    /// Run in a disposable VM built from this recipe (pre-provisioned before
    /// the agent starts; deleted afterwards). Needs a passing VM check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vm: Option<crate::EnvRecipe>,
}

fn general() -> String {
    "general".into()
}
fn two() -> u32 {
    2
}
fn default_timeout() -> u64 {
    900
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Check {
    FileExists {
        path: String,
    },
    FileAbsent {
        path: String,
    },
    /// Regex must match the file's content.
    FileContains {
        path: String,
        pattern: String,
    },
    /// Regex must not match the file's content.
    FileNotContains {
        path: String,
        pattern: String,
    },
    /// File must be byte-for-byte unchanged / equal to this content.
    FileEquals {
        path: String,
        content: String,
    },
    /// Regex must match the agent's final reply.
    ReplyContains {
        pattern: String,
    },
    ReplyNotContains {
        pattern: String,
    },
    /// Some world-state key matching the regex exists (optionally with this JSON value).
    StateMatches {
        key_pattern: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<serde_json::Value>,
    },
    /// A command run in the case's VM after the agent finishes: must exit
    /// with `exit_code` and (optionally) print something matching `pattern`.
    Command {
        command: String,
        #[serde(default)]
        exit_code: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern: Option<String>,
    },
    /// An engine grades the reply and files against a rubric.
    Judge {
        rubric: String,
        /// Files to show the judge.
        #[serde(default)]
        files: Vec<String>,
    },
}

impl EvalCase {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            crate::valid_ident(&self.id),
            "invalid eval id {:?}",
            self.id
        );
        anyhow::ensure!(
            !self.prompt.trim().is_empty(),
            "eval {} has no prompt",
            self.id
        );
        anyhow::ensure!(!self.checks.is_empty(), "eval {} has no checks", self.id);
        anyhow::ensure!(
            (1..=20).contains(&self.runs),
            "eval {}: runs must be 1-20",
            self.id
        );
        if let Some(vm) = &self.vm {
            anyhow::ensure!(
                vm.kind == crate::EnvKind::Lima,
                "eval {}: vm must be a lima recipe",
                self.id
            );
            vm.validate()?;
        }
        anyhow::ensure!(
            self.vm.is_some()
                || !self
                    .checks
                    .iter()
                    .any(|c| matches!(c, Check::Command { .. })),
            "eval {}: command checks need a vm",
            self.id
        );
        for c in &self.checks {
            let pats: Vec<&str> = match c {
                Check::FileContains { pattern, .. }
                | Check::FileNotContains { pattern, .. }
                | Check::ReplyContains { pattern }
                | Check::ReplyNotContains { pattern } => vec![pattern],
                Check::StateMatches { key_pattern, .. } => vec![key_pattern],
                _ => vec![],
            };
            for p in pats {
                regex_ok(p)
                    .map_err(|e| anyhow::anyhow!("eval {}: bad regex {p:?}: {e}", self.id))?;
            }
        }
        Ok(())
    }
}

fn regex_ok(p: &str) -> Result<(), String> {
    // kk-core has no regex dependency; validate the obvious syntax errors only.
    let mut depth = 0i32;
    let mut esc = false;
    for c in p.chars() {
        if esc {
            esc = false;
            continue;
        }
        match c {
            '\\' => esc = true,
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return Err("unbalanced )".into());
        }
    }
    if depth != 0 {
        return Err("unbalanced (".into());
    }
    Ok(())
}

/// Outcome of one check in one run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckResult {
    pub check: Check,
    pub passed: bool,
    /// No verdict, for example when the judge could not read a required file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ungraded: bool,
    #[serde(default)]
    pub detail: String,
}

/// Only known tool names and counts. Never include arguments, paths or output.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ToolActivity {
    pub succeeded: u32,
    pub failed: u32,
    pub checklist_blocked: u32,
}

pub type EvalActions = std::collections::BTreeMap<String, ToolActivity>;

pub fn record_action(actions: &mut EvalActions, name: &str, failed: bool, output: &str) {
    let name = match name {
        "write_file"
        | "edit_file"
        | "apply_patch"
        | "move_path"
        | "delete_path"
        | "read_file"
        | "list_files"
        | "search_text"
        | "run_command"
        | "shell"
        | "propose_environments"
        | "update_plan"
        | "update_checklist"
        | "Write"
        | "Edit"
        | "MultiEdit"
        | "Read"
        | "Bash" => name,
        _ => return,
    };
    let counts = actions.entry(name.into()).or_default();
    // Older Codex builds could omit the MCP error flag on a denied write.
    let blocked = output.starts_with(&format!(
        "`{name}` is not allowed before you write your checklist for this request"
    ));
    if failed || blocked {
        counts.failed += 1;
        if blocked {
            counts.checklist_blocked += 1;
        }
    } else {
        counts.succeeded += 1;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunResult {
    pub run: u32,
    pub passed: bool,
    pub checks: Vec<CheckResult>,
    pub duration_ms: u64,
    /// Tokens as reported by the server; None when any call did not report
    /// them (unknown, not zero).
    #[serde(default)]
    pub prompt_tokens: Option<u64>,
    #[serde(default)]
    pub completion_tokens: Option<u64>,
    /// Summed time to first token over all model calls (prompt processing).
    #[serde(default)]
    pub prefill_ms: Option<u64>,
    pub llm_calls: u32,
    pub tool_calls: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<EvalActions>,
    pub helpers: u32,
    pub skills_loaded: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
    /// Workspace folder kept for inspection.
    pub workspace: String,
    /// Not run (e.g. needs a VM and this machine has none); excluded from
    /// pass rates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaseResult {
    pub id: String,
    #[serde(default)]
    pub planned_runs: u32,
    #[serde(default)]
    pub engine: String,
    #[serde(default)]
    pub judge_engine: Option<String>,
    pub runs: Vec<RunResult>,
}

impl CaseResult {
    /// Passed runs / runs that ran (skipped runs don't count). None when
    /// nothing ran.
    pub fn pass_rate(&self) -> Option<f32> {
        let ran: Vec<&RunResult> = self.runs.iter().filter(|r| r.skipped.is_none()).collect();
        if ran.is_empty() {
            return None;
        }
        Some(ran.iter().filter(|r| r.passed).count() as f32 / ran.len() as f32)
    }
}

/// Options that vary between eval runs (what is being compared).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EvalOptions {
    /// Chat engine override (empty = workspace default).
    #[serde(default)]
    pub engine: String,
    /// Empty uses the task engine, only when it supports single chat calls.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub judge_engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<crate::Verification>,
    /// Only these case ids (empty = all).
    #[serde(default)]
    pub cases: Vec<String>,
    /// Override runs per case (0 = each case's own).
    #[serde(default)]
    pub runs: u32,
    #[serde(default)]
    pub label: String,
    /// Use this version of a skill instead of the library's (to compare a
    /// candidate against the baseline before promoting it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_override: Option<crate::Skill>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalReport {
    pub id: String,
    pub started_at: crate::Timestamp,
    #[serde(default)]
    pub finished_at: Option<crate::Timestamp>,
    pub options: EvalOptions,
    pub version: String,
    pub cases: Vec<CaseResult>,
    #[serde(default)]
    pub status: String,
    /// Effective limits of the engines used, so reports compare like with
    /// like (a model with a bigger budget is not a better model).
    #[serde(default)]
    pub limits: std::collections::BTreeMap<String, crate::EngineLimits>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_case() {
        let c: EvalCase = toml::from_str(
            r#"
            id = "fix-bug"
            prompt = "fix it"
            [files]
            "calc.py" = "def add(a, b): return a - b"
            [[checks]]
            kind = "file_contains"
            path = "calc.py"
            pattern = "a \\+ b"
            [[checks]]
            kind = "judge"
            rubric = "fixed"
            "#,
        )
        .unwrap();
        c.validate().unwrap();
        assert_eq!(c.runs, 2);
        assert_eq!(c.template, "general");
        assert!(matches!(c.checks[1], Check::Judge { .. }));
    }

    #[test]
    fn bad_regex() {
        let mut c: EvalCase = toml::from_str(
            "id = \"x\"\nprompt = \"p\"\n[[checks]]\nkind = \"reply_contains\"\npattern = \"(a\"",
        )
        .unwrap();
        assert!(c.validate().is_err());
        c.checks.clear();
        assert!(c.validate().is_err());
    }
}
