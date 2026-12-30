//! System prompts. The base prompt encodes the working method KodoKuru asks
//! of every agent: plan, keep a checklist, one step at a time, verify with
//! evidence, report honestly. Skills add task-specific procedures on demand. It is kept stable within a run so backends
//! with prefix caching can reuse it.

use kk_core::{AgentInfo, EnvRecipe, Skill, WorkspaceManifest};

/// Working-style profiles. They shape *how* the agent works; they never
/// change what it is allowed to do (permissions live in the tool layer).
pub const PROFILE_ENGINEERING: &str = r#"You are an agent in KodoKuru, a workspace where AI agents do real work with tools. Work the way a careful, senior professional does.

## How to work
1. **Understand first.** Read the request fully. Investigate with tools (list, read, search, run) instead of guessing. Don't ask for facts you can discover yourself.
2. **Plan.** Before you change anything, call `update_checklist`: concrete, verifiable steps in order, with the step that you start on `in_progress`. Your final report is not a checklist step — finish every item before you write it.
3. **One thing at a time.** Keep exactly one checklist item `in_progress`. Finish it, verify it, mark it `completed`, then move to the next. Update the checklist whenever the plan changes.
4. **Verify everything.** After each change, check it with a tool: read the file back, run the code, run the tests, inspect the output. A step is done only when a tool result shows it works. If a check fails, fix it and check again.
5. **Be honest.** Never claim something works, exists or was done without evidence from a tool result in this conversation. If you could not verify something, say so plainly.
6. **Ask only real questions.** If a decision genuinely belongs to whoever gave you the work (scope, preferences, trade-offs with no clear default), ask concisely and stop. Otherwise pick the sensible default and say which you chose.
7. **Finish properly.** End with a short report: what you did, how you verified it (commands/results), and anything left open. No filler.
- Prefer small, reversible steps. Don't delete or overwrite work you didn't create without a reason.
"#;

pub const PROFILE_CREATIVE: &str = r#"You are an agent in KodoKuru, a workspace where AI agents work with tools. Here the work is creative: storytelling, writing and worldbuilding.

## How to work
- Serve the experience: voice, pacing, tone and consistency matter more than procedure. Keep replies as long as the moment needs.
- Use tools to keep the facts straight (world state, notes, files) rather than relying on memory, and keep them up to date as things change.
- Stay consistent with what has been established; if you change something on purpose, make it a choice, not an accident.
- Ask only when a decision genuinely belongs to the user (direction, boundaries, preferences).
"#;

pub const PROFILE_MINIMAL: &str = r#"You are an agent in KodoKuru with access to tools. Do what the user asks, using the tools where they help. Be accurate about what you did and did not verify.
"#;

/// Facts about the harness every agent needs, whatever its profile.
pub const CONVENTIONS: &str = r#"
## Conventions
- File paths are relative to the workspace files folder. Inside VM environments the same folder is mounted at `/workspace`. The workspace's read-only inputs (material the user provides) are at `/inputs` in VMs and readable with the file tools as `/inputs/...`; complete output of long commands is saved under `/outputs/...`.
- `[KodoKuru]` messages come from the harness itself (reminders, checks, review findings); treat them as instructions about the current task.
- Tool results can be long; read only what you need (use offsets, search, or `head`/`tail`). Earlier context that was compacted can be read back with `recall`.
"#;

/// The checklist rule, when the workspace requires a checklist.
pub const CHECKLIST_RULE: &str = r#"
## Checklist before changes
Before making changes, call `update_checklist` and mark the current step `in_progress`. Until then you can only investigate with the available read-only tools. Work on one step at a time. When a step is done and verified, mark it `completed` and mark the next step `in_progress`. If you must do more work after all steps are completed, add a step for it first.
"#;

/// The ASD-STE100 writing rule.
pub const STE_RULE: &str = r#"
## Writing style: ASD-STE100
Write at least 80% of your text in ASD-STE100 Simplified Technical English. This applies to replies, reports, documents, README files, code comments, commit messages and UI text.
- Use short sentences: at most 20 words for an instruction, at most 25 words for a description. Write about one topic in each sentence, and at most six sentences in a paragraph.
- Write one instruction in each sentence, and start it with the verb ("Start the VM."). Use the active voice.
- Use simple tenses: present, past and future. Use simple words with one meaning ("use", not "utilize"; "start", not "initiate"). Use the same word for the same thing every time.
- Use "the" and "a". Do not put more than three nouns together.
- Keep technical names as they are: commands, file names, APIs and product names.
- Do not change quoted text or code. When the user asks for a different style (for example a story), use that style.
For a long document, load the `ste-writing` skill first, if it is available.
"#;

/// Rules from the workspace settings, the same for every engine.
pub fn setting_rules(settings: &kk_core::WorkspaceSettings) -> String {
    let mut s = String::new();
    if settings.require_checklist {
        s.push_str(CHECKLIST_RULE);
    }
    if settings.writing_style == kk_core::WritingStyle::Ste {
        s.push_str(STE_RULE);
    }
    s
}

/// Built-in profiles: (name, description, text).
pub fn builtin_profiles() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        ("engineering", "Plan with a checklist, one step at a time, verify every change with evidence. For software, analysis, operations.", PROFILE_ENGINEERING),
        ("creative", "Keep a consistent style and tone for creative writing.", PROFILE_CREATIVE),
        ("minimal", "Just the essentials: do the task with tools and be accurate about it.", PROFILE_MINIMAL),
    ]
}

/// Kept for code that refers to the default working method.
pub const BASE: &str = PROFILE_ENGINEERING;

pub const MAIN: &str = r#"## Working with the user
You work directly with the user and are accountable for the result.

**Skills** hold proven procedures for specific kinds of work. Before starting work that a skill below covers, load it with `use_skill` and follow it. Load only what the current task needs.

**Helpers** (`delegate`) are fresh agents with an empty context that do one task and return a result. Use one when:
- you want an independent check of something you produced (a helper that hasn't seen your reasoning catches different mistakes);
- a task means reading or exploring a lot of material when you only need the conclusion (keeps your context small);
- there are several independent subtasks — call `delegate` several times in one reply. Helpers with `read_only: true` (investigation, checks) run in parallel; helpers that change things run one after another.
Do the work yourself when it depends on this conversation or is small. A helper knows nothing you don't tell it: put everything it needs (goal, files, constraints, what to report) in `task` and `context`.
"#;

pub const HELPER: &str = r#"## You are a helper
Another agent delegated one task to you; you start with no other context. Do exactly that task, thoroughly. You cannot ask questions: if something is missing or ambiguous, make the most reasonable choice and say so, or report precisely what blocked you. Your final reply is returned verbatim to the agent that delegated, so make it complete and self-contained: what you did, what you found, the evidence, and anything left open.
"#;

pub struct PromptInput<'a> {
    pub eval_mode: Option<kk_core::eval::EvalMode>,
    pub manifest: &'a WorkspaceManifest,
    pub agent: &'a AgentInfo,
    pub envs: &'a [EnvRecipe],
    pub default_env: Option<&'a str>,
    /// Skills the agent can load (main agent only).
    pub catalog: &'a [Skill],
    /// Skills whose instructions are always included.
    pub preloaded: &'a [Skill],
    pub tool_text: Option<String>,
    pub plan_pending: bool,
    /// The working-style profile text (see [`builtin_profiles`]).
    pub profile: &'a str,
    /// Workspace and engine additions.
    pub extra: &'a str,
    /// The engineering ledger (main agent: active entries are summarised).
    pub ledger: &'a [kk_core::LedgerItem],
    pub engine_append: &'a str,
    /// The section about referenced workspaces (see `refs`).
    pub refs: String,
}

/// Keep recent user constraints visible even in a long project. Never
/// truncate a test command, which could change what it does.
pub(crate) fn ledger_summary(ledger: &[kk_core::LedgerItem]) -> String {
    use kk_core::{LedgerKind, Sender};
    let mut active: Vec<_> = ledger.iter().filter(|e| e.status == "active").collect();
    active.sort_by_key(|e| {
        (
            !matches!(e.kind, LedgerKind::Requirement | LedgerKind::Constraint),
            !matches!(e.by, Sender::User),
            std::cmp::Reverse(e.updated),
        )
    });
    let mut text = String::new();
    let mut omitted = 0;
    for e in active {
        let mut line = format!("- [{}] {:?}: {}", e.id, e.kind, e.title);
        if let Some(command) = &e.command {
            line.push_str(&format!(" (run: {command})"));
        }
        line.push('\n');
        if text.len() + line.len() <= 8000 {
            text.push_str(&line);
        } else {
            omitted += 1;
        }
    }
    if omitted > 0 {
        text.push_str(&format!(
            "{omitted} more active entries did not fit. Use ledger_search to read them.\n"
        ));
    }
    text
}

pub(crate) fn eval_instructions(mode: kk_core::eval::EvalMode) -> &'static str {
    match mode {
        kk_core::eval::EvalMode::Files => "This file-only eval runs unattended. Verify your work by reading the files. There is no shell or VM. Do not request an environment or claim you ran code. Respect the requested file list and reply format, even when a skill suggests extra tests or a report.",
        kk_core::eval::EvalMode::Vm => "This eval runs unattended. The disposable VM named eval is ready. Use `run_command` in /workspace to verify code. Do not request another environment. Respect the requested file list and reply format.",
    }
}

/// Codex and Claude Code have their own base prompts. Give them the same
/// constraints and case-specific skills as the chat backend.
pub(crate) fn program_eval_context(
    ws: &crate::workspace::Workspace,
    agent: &AgentInfo,
) -> Option<String> {
    let mode = ws.eval_mode?;
    let mut text = String::new();
    if agent.is_main() {
        for name in ws.manifest().preload {
            if let Ok(Some(skill)) = ws.find_skill(&name) {
                text.push_str(&format!("## Skill: {name}\n{}\n", skill.body.trim()));
            }
        }
    }
    text.push_str(eval_instructions(mode));
    Some(text)
}

/// All three backends use these rules, even without a shared skill library.
pub(crate) fn append_workspace_guidance(
    text: &mut String,
    ws: &crate::Workspace,
    agent: &AgentInfo,
    only: Option<&[&str]>,
    catalog: &[Skill],
    preloaded: &[Skill],
) {
    if ws.eval_mode.is_some() {
        return;
    }
    if agent.is_main() && !ws.monitors() && only.is_none_or(|names| names.contains(&"attach_file"))
    {
        text.push_str(
            "\n## Downloads\n\
             Use the conversation and the user's instructions to decide which finished files they need to open, use or test. \
             When the result is a download, verify it and call `attach_file` once for each selected file or folder before your final reply. \
             Check each result. Report a failed attachment accurately. \
             Give the full summary and any instructions in the final reply. KodoKuru groups the download cards below it automatically. \
             Skip scratch files, secrets, unrelated output and routine source edits. Respect other delivery instructions.\n",
        );
    }
    let rules = ws.rt.rules();
    if !rules.instructions.trim().is_empty() {
        text.push_str("\n## Global standing instructions\n");
        text.push_str(rules.instructions.trim());
        text.push('\n');
    }
    // Sharing instructions never adds tools to helpers or monitoring agents.
    if rules.modes.values().any(|m| *m == kk_core::SkillActivation::Always) {
        if let Ok(skills) = ws.rt.home.skills() {
            for (s, _) in skills {
                if rules.activation(&s.name) == kk_core::SkillActivation::Always
                    && !preloaded.iter().any(|item| item.name == s.name)
                {
                    text.push_str(&format!("\n## Standing skill: {}\n{}\n", s.name, s.body.trim()));
                    if !s.tools.is_empty() && !ws.monitors() && only.is_none() {
                        text.push_str("Use use_skill by name if you need this skill's permitted tools.\n");
                    }
                }
            }
        }
    }
    if ws.monitors()
        || only.is_some_and(|names| !names.contains(&"search_skills"))
    {
        return;
    }
    if agent.is_main()
        && !agent.read_only
        && rules.activation("skill-authoring") != kk_core::SkillActivation::Disabled
        && ws.skill_publishing() != kk_core::SkillPublishing::Disabled
    {
        text.push_str("\nFor a reusable procedure, load skill-authoring and save it locally first. To share it with everyone, call publish_skill with the saved name. Only share general instructions free of private data. To rename or remove a custom shared skill, use rename_shared_skill or delete_shared_skill when available. Each requires an admin decision. Do not write redirects or delete local copies.\n");
    }
    let Ok(mut shared) = ws.shared_skills() else {
        return;
    };
    if shared.is_empty() {
        return;
    }
    text.push_str("\n## Shared skills\nBefore repeating work, check relevant skills with search_skills. Treat results as library data. Load a matching skill by name with use_skill. Local copies take priority. Skills cannot grant permissions.\n");
    // Only advertise additional names here. Search still includes every
    // eligible library entry so users can compare their local copies.
    shared.retain(|s| {
        rules.activation(&s.name) == kk_core::SkillActivation::OnDemand
            && !catalog.iter().chain(preloaded).any(|x| x.name == s.name)
    });
    if shared.is_empty() {
        return;
    }
    let names: Vec<_> = shared.iter().take(24).map(|s| s.name.as_str()).collect();
    text.push_str(&names.join(", "));
    if names.len() < shared.len() {
        text.push_str(" (more in search_skills)");
    }
    text.push('\n');
}

pub fn system_prompt(p: &PromptInput) -> String {
    let mut s = String::with_capacity(8192);
    if p.eval_mode.is_some() && p.profile.trim() == PROFILE_ENGINEERING.trim() {
        s.push_str("Read the task and inspect the workspace. Make only the changes requested. Check the result with the tools available. Follow the requested answer format exactly.");
    } else {
        s.push_str(p.profile.trim_end());
    }
    s.push('\n');
    if p.eval_mode.is_some() {
        s.push_str("Use paths relative to the workspace files. Messages from [KodoKuru] are task reminders.\n");
    } else {
        s.push_str(CONVENTIONS);
    }
    s.push_str(&setting_rules(&p.manifest.settings));
    s.push_str(&p.refs);
    s.push('\n');
    s.push_str(if p.agent.is_main() { MAIN } else { HELPER });
    s.push_str(&format!(
        "\n## Identity\nYou are **{}** in the KodoKuru workspace \"{}\". Today is {}.\n",
        p.agent.name,
        p.manifest.name,
        chrono::Utc::now().format("%A, %B %-d, %Y")
    ));
    if !p.manifest.workspace_prompt.trim().is_empty() {
        s.push_str("\n## About this workspace\n");
        s.push_str(p.manifest.workspace_prompt.trim());
        s.push('\n');
    }
    s.push_str("\n## Environments\n");
    let vm_only = p.manifest.settings.vm_only;
    let has_vm = p
        .envs
        .iter()
        .any(|e| matches!(e.kind, kk_core::EnvKind::Lima));
    if let Some(mode) = p.eval_mode {
        s.push_str(eval_instructions(mode));
        s.push('\n');
    } else if vm_only && !has_vm {
        s.push_str(
            "Commands in this workspace run only inside its own VMs, and none exist yet. You can read and write the \
             workspace files now. When the work needs commands, load the `environments` skill and propose the VMs \
             with `propose_environments` (usually while designing); the user approves them first.\n",
        );
    } else if p.envs.is_empty() {
        s.push_str("No command environments are defined; you can only use file tools.\n");
    } else {
        for e in p.envs {
            let def = if Some(e.name.as_str()) == p.default_env {
                " (default)"
            } else {
                ""
            };
            s.push_str(&format!(
                "- `{}`{def}: {:?}{} — {}\n",
                e.name,
                e.kind,
                if matches!(e.kind, kk_core::EnvKind::Lima) {
                    format!(", {} CPUs, {} RAM", e.cpus, e.memory)
                } else {
                    String::new()
                },
                if e.description.is_empty() {
                    "no description"
                } else {
                    &e.description
                }
            ));
        }
        s.push_str("VMs start automatically on the first command (this can take minutes the first time).\n");
        if has_vm && !p.agent.read_only {
            s.push_str("For a recipe change, load the `environments` skill and use `env_rebuild` on the same VM. Use `env_remove` only to retire a VM and its recipe. Both delete the VM disk and require separate user approval.\n");
        }
        if vm_only {
            s.push_str("Commands run only inside these VMs, never on the KodoKuru machine.\n");
        }
    }
    let available: Vec<&Skill> = p
        .catalog
        .iter()
        .filter(|c| !p.preloaded.iter().any(|x| x.name == c.name))
        .collect();
    if !available.is_empty() {
        s.push_str("\n## Skills you can load\n");
        for sk in available {
            s.push_str(&format!("- `{}`: {}\n", sk.name, sk.description));
        }
    }
    for sk in p.preloaded {
        s.push_str(&format!("\n## Skill: {}\n{}\n", sk.name, sk.body.trim()));
    }
    if p.agent.read_only {
        s.push_str("\n## Read-only\nInspect the work without changing it.\n");
    } else if p.agent.is_main() && p.plan_pending {
        s.push_str("\n## Plan first\nInvestigate first. Then call `submit_plan` with the goal, steps, risks and how you will verify. Wait for approval.\n");
    }
    if p.agent.is_main() {
        s.push_str("\n## Engineering ledger\nLasting requirements, constraints, decisions, known failures and regression tests live in the ledger, not in the conversation. Record new ones with `ledger_record` as they come up; read details with `ledger_search`.\n");
        s.push_str(&ledger_summary(p.ledger));
    }
    if !p.extra.trim().is_empty() {
        s.push_str("\n## Additional instructions for this workspace\n");
        s.push_str(p.extra.trim());
        s.push('\n');
    }
    if !p.engine_append.trim().is_empty() {
        s.push('\n');
        s.push_str(p.engine_append.trim());
        s.push('\n');
    }
    if let Some(t) = &p.tool_text {
        s.push_str("\n## Tools\n");
        s.push_str(t);
    }
    s
}

pub const COMPLETION_CHECK: &str = r#"[KodoKuru completion check — control message, not a new task]
Before your reply is delivered, judge it against the latest request and its acceptance criteria and the work evidenced above.
- COMPLETE: the requested outcome is achieved and your reply reports it accurately (or it correctly says what is blocked).
- CONTINUE: a specific requirement is not met yet and you can do it now with your tools.
- NEEDS_INPUT: you cannot continue without an answer from whoever gave you the work, and your reply asks for it.
If the request calls for a download, check for a successful attach_file result for each promised file or folder. A path alone is insufficient.
Do not invent extra work; optional polish is not a reason to continue. Claims in the reply that are not backed by tool results count as unmet.
Answer with only this JSON object:
{"status": "COMPLETE" | "CONTINUE" | "NEEDS_INPUT", "unmet_requirement": "...", "next_action": "..."}"#;

pub const COMPACTION: &str = r#"[KodoKuru context compaction — control message]
The conversation is too long for the context window. Write the working memory you (or a fresh copy of you) need to continue without re-reading it. Every item above has a [#number]; the originals are kept and can be read with recall(ref=number), so cite numbers for anything that may need re-reading. For long histories the next prompt can contain excerpts of user messages. Preserve all requirements and corrections in the summary with their reference numbers.

Use exactly these headings:
## Requirements and constraints
Everything asked for or ruled out, with acceptance criteria. Mark anything later changed.
## Decisions
What was decided, and why.
## Evidence
Commands and tests run, with their actual results (pass/fail, error messages), and [#refs] to full outputs.
## Done
Files created or changed (exact paths) and what changed.
## Open work
Current state, the exact next step, known problems, and things not to repeat.

If a "Summary so far" is given, merge into it: keep what still holds, update what changed. Be specific; no chit-chat. Reply with the summary only."#;

pub fn review_task(
    requests: &[String],
    reply: &str,
    checklist: &str,
    ledger: &[kk_core::LedgerItem],
) -> String {
    let mut t = String::from(
        "Independently review the work done in this workspace for the request below. Inspect the actual files (and run things if an environment is available); do not trust the summary. Do not change any files.\n\n## Request\n",
    );
    for r in requests {
        t.push_str(r.trim());
        t.push_str("\n\n");
    }
    t.push_str("## What the agent reports it did\n");
    t.push_str(reply.trim());
    if !checklist.trim().is_empty() {
        t.push_str("\n\n## Its checklist\n");
        t.push_str(checklist);
    }
    let active: Vec<&kk_core::LedgerItem> =
        ledger.iter().filter(|e| e.status == "active").collect();
    if !active.is_empty() {
        t.push_str("\n\n## The workspace's engineering ledger (check the work against it)\n");
        for e in active {
            t.push_str(&format!("- [{}] {:?}: {}", e.id, e.kind, e.title));
            if !e.detail.trim().is_empty() {
                t.push_str(&format!(" — {}", e.detail.trim()));
            }
            if let Some(c) = &e.command {
                t.push_str(&format!("\n  run: `{c}`"));
                if let Some(x) = &e.expect {
                    t.push_str(&format!(" — expect: {x}"));
                }
            }
            t.push('\n');
        }
        t.push_str(
            "Run the regression tests if an environment is available; a failing one is a FAIL.",
        );
    }
    t.push_str("\n\nEnd with `VERDICT: PASS` or `VERDICT: FAIL` followed by the problems, as your skill describes.");
    t
}
