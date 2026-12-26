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
    /// Compare text while accepting CRLF and an optional final newline.
    TextEquals {
        path: String,
        content: String,
    },
    /// Match JSON values, including types and array order, independent of formatting.
    JsonEquals {
        path: String,
        value: serde_json::Value,
    },
    /// Compare the entire file to the original fixture.
    FileUnchanged {
        path: String,
    },
    /// Exact set of regular files in the workspace. No extra files or links.
    FileSet {
        paths: Vec<String>,
        /// Permit bytecode and pytest caches when a task asks the agent to run tests.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        ignore_python_caches: bool,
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
        stdout: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvalMode {
    Files,
    Vm,
}

impl EvalCase {
    pub fn mode(&self) -> EvalMode {
        if self.vm.is_some() {
            EvalMode::Vm
        } else {
            EvalMode::Files
        }
    }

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
        anyhow::ensure!(
            self.timeout_secs > 0
                && std::time::Instant::now()
                    .checked_add(std::time::Duration::from_secs(self.timeout_secs))
                    .is_some(),
            "Enter a valid task timeout in seconds."
        );
        let path_ok = |path: &str| -> anyhow::Result<()> {
            let rel = path.strip_prefix("/workspace/").unwrap_or(path);
            anyhow::ensure!(
                rel.trim() == rel
                    && !rel.is_empty()
                    && !rel.contains('\0')
                    && !std::path::Path::new(rel).is_absolute()
                    && std::path::Path::new(rel).components().all(|c| matches!(
                        c,
                        std::path::Component::Normal(_) | std::path::Component::CurDir
                    ))
                    && rel.split('/').any(|part| !part.is_empty() && part != "."),
                "Use a file path inside the workspace for {path:?}."
            );
            Ok(())
        };
        for path in self.files.keys() {
            path_ok(path)?;
        }
        for c in &self.checks {
            match c {
                Check::FileContains { path, .. }
                | Check::FileNotContains { path, .. }
                | Check::FileEquals { path, .. }
                | Check::TextEquals { path, .. }
                | Check::FileExists { path }
                | Check::FileAbsent { path }
                | Check::JsonEquals { path, .. } => path_ok(path)?,
                Check::FileUnchanged { path } => {
                    path_ok(path)?;
                    anyhow::ensure!(
                        self.files.contains_key(path),
                        "Add the original {path} to [files]."
                    );
                }
                Check::FileSet { paths, .. } => {
                    for path in paths {
                        path_ok(path)?;
                    }
                }
                Check::Command { command, .. } => anyhow::ensure!(
                    !command.trim().is_empty(),
                    "Enter a command for the VM check."
                ),
                Check::Judge { files, rubric } => {
                    anyhow::ensure!(!rubric.trim().is_empty(), "Enter grading criteria.");
                    for path in files {
                        path_ok(path)?;
                    }
                }
                _ => {}
            }
            let pattern = match c {
                Check::FileContains { pattern, .. }
                | Check::FileNotContains { pattern, .. }
                | Check::ReplyContains { pattern }
                | Check::ReplyNotContains { pattern }
                | Check::Command {
                    pattern: Some(pattern),
                    ..
                } => pattern,
                Check::StateMatches { key_pattern, .. } => key_pattern,
                _ => continue,
            };
            regex::Regex::new(pattern)
                .map_err(|e| anyhow::anyhow!("Invalid pattern in {}. {e}", self.id))?;
        }
        Ok(())
    }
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
    /// Event used for reply checks. Zero means no answer. Older reports
    /// omit this field. The text stays in the run's workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_seq: Option<i64>,
    pub duration_ms: u64,
    /// Tokens as reported by the server; None when any call did not report
    /// them (unknown, not zero).
    #[serde(default)]
    pub prompt_tokens: Option<u64>,
    #[serde(default)]
    pub completion_tokens: Option<u64>,
    /// Summed latency to first output, when every call reports it.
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<EvalMode>,
    #[serde(default)]
    pub planned_runs: u32,
    #[serde(default)]
    pub engine: String,
    /// The configured task model at the time of the run, independent of
    /// later edits to the engine. Older reports only have the engine ID.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default)]
    pub judge_engine: Option<String>,
    pub runs: Vec<RunResult>,
}

impl RunResult {
    pub fn scored(&self) -> bool {
        self.skipped.is_none()
            && self.error.is_none()
            && (self.passed || self.checks.iter().any(|k| !k.passed && !k.ungraded))
    }
}

impl CaseResult {
    /// Scores include completed task verdicts only.
    pub fn pass_rate(&self) -> Option<f32> {
        let ran: Vec<&RunResult> = self.runs.iter().filter(|r| r.scored()).collect();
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
    /// Older reports may include cumulative counts from resumed sessions.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scoped_usage: bool,
    pub id: String,
    pub started_at: crate::Timestamp,
    #[serde(default)]
    pub finished_at: Option<crate::Timestamp>,
    pub options: EvalOptions,
    pub version: String,
    pub cases: Vec<CaseResult>,
    #[serde(default)]
    pub status: String,
    /// Short live update. No commands, tool arguments or model output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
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
