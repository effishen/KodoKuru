//! Settings → Export. Diagnostics contain measurements and settings.
//! Review exports may contain file excerpts in conversations or tool results.
//! Saved requests are local only.

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use futures::StreamExt;
use kk_core::*;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;

use crate::api::{diagnostic_calls, diagnostic_health, diagnostic_settings, engines_info, ApiError};
use crate::auth::Authed;
use crate::AppState;

/// Longest tool result kept in a transcript (the rest is cut).
const MAX_RESULT: usize = 20_000;

#[derive(Deserialize)]
pub struct ExportQ {
    /// Comma-separated workspace ids, or `all`.
    #[serde(default)]
    ws: String,
    /// Comma-separated parts: calls, conversation, thinking, tool_results,
    /// prompts, skills, ledger, evals.
    #[serde(default)]
    inc: String,
}

struct Scrub(Vec<(String, String)>);
impl Scrub {
    fn text(&self, s: &str) -> String {
        let mut out = s.to_string();
        for (name, v) in &self.0 {
            if v.len() >= 6 && out.contains(v.as_str()) {
                out = out.replace(v.as_str(), &format!("«secret:{name}»"));
            }
        }
        out
    }
}

struct Zip {
    z: zip::ZipWriter<std::fs::File>,
    scrub: Scrub,
}
impl Zip {
    fn put(&mut self, path: &str, text: &str) -> anyhow::Result<()> {
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .large_file(true);
        self.z.start_file(path, opts)?;
        self.z.write_all(self.scrub.text(text).as_bytes())?;
        Ok(())
    }
    fn json(&mut self, path: &str, v: &impl serde::Serialize) -> anyhow::Result<()> {
        self.put(path, &serde_json::to_string_pretty(v)?)
    }
    /// Text files under `dir` (up to 1 MiB each), at `prefix/…`.
    fn dir(&mut self, dir: &Path, prefix: &str) -> anyhow::Result<()> {
        let mut stack = vec![(dir.to_path_buf(), prefix.to_string())];
        while let Some((d, pre)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else {
                continue;
            };
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let ft = match e.file_type() {
                    Ok(t) => t,
                    Err(_) => continue,
                };
                if ft.is_dir() {
                    stack.push((e.path(), format!("{pre}/{name}")));
                } else if ft.is_file() && e.metadata().map(|m| m.len() <= 1 << 20).unwrap_or(false)
                {
                    if let Ok(t) = std::fs::read_to_string(e.path()) {
                        self.put(&format!("{pre}/{name}"), &t)?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn slug(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() {
        "workspace".into()
    } else {
        s
    }
}

fn cut(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n… ({} more bytes cut)", &s[..end], s.len() - end)
}

fn fence(s: &str) -> String {
    let ticks = if s.contains("```") { "````" } else { "```" };
    format!("{ticks}\n{}\n{ticks}", s.trim_end())
}

/// A readable transcript of one agent's timeline.
fn transcript(
    events: &[Event],
    agent: &AgentInfo,
    names: &std::collections::HashMap<String, String>,
    rewound: &[(i64, i64)],
    inc: &BTreeSet<String>,
) -> String {
    let thinking = inc.contains("thinking");
    let results = inc.contains("tool_results");
    let mut out = format!(
        "## {} ({}{})\n\n",
        agent.name,
        if agent.is_main() {
            "main agent"
        } else {
            "helper"
        },
        agent
            .engine
            .as_deref()
            .map(|e| format!(", engine {e}"))
            .unwrap_or_default()
    );
    if let Some(t) = &agent.task {
        out.push_str(&format!("Task:\n\n{}\n\n", fence(t)));
    }
    let mut in_rewind = false;
    for e in events
        .iter()
        .filter(|e| e.agent_id.as_deref() == Some(agent.id.as_str()))
    {
        let gone = rewound.iter().any(|(a, b)| e.seq > *a && e.seq < *b);
        if gone != in_rewind {
            out.push_str(if gone {
                "> ⟲ The following was later rewound (the user edited or removed a message); the agent no longer sees it.\n\n"
            } else {
                "> ⟲ End of the rewound part.\n\n"
            });
            in_rewind = gone;
        }
        let at = e.ts.format("%Y-%m-%d %H:%M:%S UTC");
        match &e.kind {
            EventKind::Message {
                from, text, kind, ..
            } => {
                let who = match from {
                    Sender::User => "User".to_string(),
                    Sender::Harness => "KodoKuru (harness)".to_string(),
                    Sender::Agent { id } => names.get(id).cloned().unwrap_or_else(|| id.clone()),
                    Sender::Workspace { name, answer, .. } => format!(
                        "{} the workspace \"{name}\"",
                        if *answer {
                            "Answer from"
                        } else {
                            "Question from"
                        }
                    ),
                };
                let what = match kind {
                    MessageKind::Delegation => " (task)",
                    MessageKind::Harness => " (harness)",
                    MessageKind::Chat => "",
                };
                out.push_str(&format!("### {who}{what} · {at}\n\n{text}\n\n"));
            }
            EventKind::Assistant {
                content,
                reasoning,
                tool_calls,
                usage,
                engine,
                cut_off,
                ..
            } => {
                out.push_str(&format!("### {} · {at} · {engine}", agent.name));
                if let Some(u) = usage {
                    match u.scope {
                        Some(UsageScope::Session) => out.push_str(" · Turn tokens unavailable (session report)"),
                        Some(scope) => {
                            let label = if scope == UsageScope::Turn { "Turn" } else { "Request" };
                            let tokens = |n: u32| if n > 0 { n.to_string() } else { "–".into() };
                            if u.prompt_tokens > 0 || u.completion_tokens > 0 {
                                out.push_str(&format!(" · {label} {} in / {} out tok",
                                    tokens(u.prompt_tokens), tokens(u.completion_tokens)));
                                if let Some(cached) = u.cached_input_tokens {
                                    out.push_str(&format!(" ({cached} cached input)"));
                                }
                            }
                        }
                        None => out.push_str(" · Legacy token scope unknown"),
                    }
                    if u.elapsed_ms > 0 {
                        out.push_str(&format!(" · {} ms", u.elapsed_ms));
                    }
                }
                out.push_str("\n\n");
                if thinking {
                    if let Some(r) = reasoning.as_deref().filter(|r| !r.trim().is_empty()) {
                        out.push_str("<details><summary>Thinking</summary>\n\n");
                        out.push_str(&fence(r));
                        out.push_str("\n\n</details>\n\n");
                    }
                }
                if !content.trim().is_empty() {
                    out.push_str(content.trim());
                    out.push_str("\n\n");
                }
                for c in tool_calls {
                    out.push_str(&format!(
                        "**Tool call** `{}` ({}):\n\n{}\n\n",
                        c.name,
                        c.id,
                        fence(&c.arguments)
                    ));
                }
                if let Some(c) = cut_off {
                    out.push_str(&format!("_Cut off: {}_\n\n", c.reason));
                }
            }
            EventKind::ToolResult {
                name,
                output,
                is_error,
                call_id,
            } => {
                if results {
                    out.push_str(&format!(
                        "**Result of** `{name}` ({call_id}){}:\n\n{}\n\n",
                        if *is_error { ", error" } else { "" },
                        fence(&cut(output, MAX_RESULT))
                    ));
                } else {
                    out.push_str(&format!(
                        "**Result of** `{name}`{}: ({} bytes, not exported)\n\n",
                        if *is_error { " (error)" } else { "" },
                        output.len()
                    ));
                }
            }
            EventKind::Checklist { items } => {
                out.push_str(&format!(
                    "_Checklist · {at}_\n\n{}\n\n",
                    crate_checklist(items)
                ));
            }
            EventKind::Notice { level, text, .. } => {
                out.push_str(&format!("_Notice ({level}) · {at}: {text}_\n\n"))
            }
            EventKind::Verification {
                status,
                method,
                detail,
                ..
            } => out.push_str(&format!(
                "_Verification: {status:?} by {method} · {detail}_\n\n"
            )),
            EventKind::ApprovalRequested { tool, summary, .. } => out.push_str(&format!(
                "_Asked for approval · {at}: `{tool}` {summary}_\n\n"
            )),
            EventKind::ApprovalResolved { approved, note, .. } => out.push_str(&format!(
                "_{} · {at}{}_\n\n",
                if *approved { "Approved" } else { "Declined" },
                if note.is_empty() {
                    String::new()
                } else {
                    format!(": {note}")
                }
            )),
            EventKind::RunState { state } => match state {
                RunState::WaitingEngine { engine, reason, .. } => {
                    out.push_str(&format!("_Waiting for {engine} · {at}: {reason}_\n\n"))
                }
                RunState::Paused { reason } => {
                    out.push_str(&format!("_Paused · {at}: {reason}_\n\n"))
                }
                RunState::Error { message } => {
                    out.push_str(&format!("_Error · {at}: {message}_\n\n"))
                }
                _ => {}
            },
            EventKind::TimeTaken {
                total_ms,
                waited_ms,
                phases,
                waits,
                ..
            } => {
                out.push_str(&format!("_Time taken: {} s", total_ms / 1000));
                match waits {
                    Some(w) => {
                        out.push_str(&format!(
                            " (working {} s, waiting {} s)",
                            total_ms.saturating_sub(*waited_ms) / 1000,
                            waited_ms / 1000
                        ));
                        for p in phases {
                            out.push_str(&format!("; {}: {} s", p.label, p.ms / 1000));
                        }
                        for p in w {
                            out.push_str(&format!("; {}: {} s", p.label, p.ms / 1000));
                        }
                    }
                    None => {
                        out.push_str(&format!(" (waited for the user {} s)", waited_ms / 1000));
                        for p in phases {
                            out.push_str(&format!("; {}: {} s", p.label, p.ms / 1000));
                        }
                    }
                }
                out.push_str("_\n\n");
            }
            EventKind::Attachment { path, caption, .. } => out.push_str(&format!(
                "_Attached `{path}`{}_\n\n",
                if caption.is_empty() {
                    String::new()
                } else {
                    format!(": {caption}")
                }
            )),
            EventKind::Shutdown {} => {
                out.push_str(&format!("_KodoKuru shut down mid-run · {at}_\n\n"))
            }
            EventKind::PlanApproved { .. } => {
                out.push_str(&format!("_Plan approved by the user · {at}_\n\n"))
            }
            _ => {}
        }
    }
    out
}

fn crate_checklist(items: &[ChecklistItem]) -> String {
    kk_agent::tools::render_checklist(items)
}

/// Strip what wasn't chosen from a raw event.
fn raw_event(e: &Event, inc: &BTreeSet<String>) -> Option<Value> {
    let mut v = serde_json::to_value(e).ok()?;
    match &e.kind {
        // Only export these as filtered records in llm_calls.json.
        EventKind::LlmCall { .. } => return None,
        EventKind::Assistant { .. } if !inc.contains("thinking") => {
            v.as_object_mut()?.remove("reasoning");
        }
        EventKind::ToolResult { output, .. } if !inc.contains("tool_results") => {
            v["output"] = json!(format!("({} bytes, not exported)", output.len()));
        }
        EventKind::ToolResult { output, .. } => v["output"] = json!(cut(output, MAX_RESULT)),
        _ => {}
    }
    Some(v)
}

pub async fn export(
    State(st): State<AppState>,
    a: Authed,
    Query(q): Query<ExportQ>,
) -> Result<Response, ApiError> {
    let inc: BTreeSet<String> = q
        .inc
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if inc.contains("requests") {
        return Err(ApiError(
            axum::http::StatusCode::BAD_REQUEST,
            "Saved model requests stay on this machine.".into(),
        ));
    }
    let admin = a.user.is_admin();
    let wanted: Option<BTreeSet<&str>> =
        (q.ws != "all" && !q.ws.is_empty()).then(|| q.ws.split(',').collect());
    let mut spaces = Vec::new();
    for w in st.rt.workspaces().await {
        if !a.can_access(&w.owner()) {
            continue;
        }
        if wanted.as_ref().is_some_and(|ids| !ids.contains(w.id())) {
            continue;
        }
        spaces.push(w);
    }
    let engines = engines_info(&st).await;
    let health = diagnostic_health(&st).await;
    let profiles = (admin && inc.contains("prompts")).then(|| st.rt.prompt_profiles());
    let skills = if admin && inc.contains("skills") {
        st.rt.home.skills().ok()
    } else {
        None
    };
    let home_root = st.rt.home.root.clone();
    let scrub = Scrub(st.rt.secret_values().await);
    let now = kk_core::now();

    let tmp = tempfile::NamedTempFile::new().map_err(anyhow::Error::from)?;
    let file = tmp.reopen().map_err(anyhow::Error::from)?;
    let inc2 = inc.clone();
    let count = spaces.len();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let inc = inc2;
        let mut z = Zip { z: zip::ZipWriter::new(file), scrub };
        let parts: Vec<&str> = inc.iter().map(String::as_str).collect();
        z.put(
            "README.md",
            &format!(
                "# KodoKuru export\n\nKodoKuru {} · exported {now} · {count} workspace(s)\nIncluded: settings, engines (without keys), versions{}{}.\n\n\
                 Saved model requests stay local. Review exports can contain file contents, command output and private text. \
                 Check all selected content before you share this archive.\n\n\
                 - `kodokuru.json`: versions, engines, engine health, what was chosen\n\
                 - `prompts/`: prompt profiles\n- `skills/`: the skill library\n- `evals/`: eval cases and results\n\
                 - `workspaces/<name>/`: `workspace.json` (settings, agents), `transcript.md` (readable), `events.jsonl` (raw), \
                 `ledger.json`, `tasks.json`, `checklists.json`, `llm_calls.json`, `skills/`\n",
                env!("CARGO_PKG_VERSION"),
                if parts.is_empty() { "" } else { ", " },
                parts.join(", ")
            ),
        )?;
        z.json(
            "kodokuru.json",
            &json!({"kodokuru": env!("CARGO_PKG_VERSION"), "exported_at": now, "included": parts, "engines": engines, "health": health}),
        )?;
        if let Some(p) = profiles {
            for v in p {
                let name = v["name"].as_str().unwrap_or("profile");
                z.put(&format!("prompts/{name}.md"), &format!("<!-- source: {} -->\n{}", v["source"].as_str().unwrap_or(""), v["text"].as_str().unwrap_or("")))?;
            }
        }
        if let Some(list) = skills {
            for (s, src) in list {
                z.put(&format!("skills/{}/SKILL.md", s.name), &format!("<!-- source: {src:?} -->\n{}", s.to_markdown()))?;
            }
            z.dir(&home_root.join("skills"), "skills")?;
        }
        if admin && inc.contains("evals") {
            z.dir(&home_root.join("evals"), "evals")?;
        }
        let mut used = BTreeSet::new();
        for w in &spaces {
            let mut dir = format!("workspaces/{}", slug(&w.name()));
            let mut n = 2;
            while !used.insert(dir.clone()) {
                dir = format!("workspaces/{}-{n}", slug(&w.name()));
                n += 1;
            }
            if inc.contains("calls") {
                z.json(&format!("{dir}/llm_calls.json"), &diagnostic_calls(w, 100_000)?)?;
            }
            let mut workspace = json!({
                "id": w.id(), "manifest": {"settings": diagnostic_settings(w)}
            });
            if inc.contains("prompts") {
                let manifest = w.manifest();
                workspace["manifest"]["workspace_prompt"] = json!(manifest.workspace_prompt);
                workspace["manifest"]["settings"]["prompt_extra"] = json!(manifest.settings.prompt_extra);
            }
            let agents = if inc.contains("conversation") || inc.contains("ledger") {
                w.agents()?
            } else {
                Vec::new()
            };
            if inc.contains("conversation") {
                workspace["agents"] = json!(agents);
            }
            z.json(&format!("{dir}/workspace.json"), &workspace)?;
            if inc.contains("ledger") {
                z.json(&format!("{dir}/ledger.json"), &w.store().ledger()?)?;
                z.json(&format!("{dir}/tasks.json"), &w.store().tasks()?)?;
                let lists: Vec<Value> = agents
                    .iter()
                    .map(|a| json!({"agent": a.name, "items": w.store().checklist(&a.id).unwrap_or_default()}))
                    .collect();
                z.json(&format!("{dir}/checklists.json"), &lists)?;
            }
            if inc.contains("skills") {
                z.dir(&w.skills_dir(), &format!("{dir}/skills"))?;
            }
            if inc.contains("conversation") {
                let events = w.store().events_after(0, u32::MAX)?;
                let rewound = w.store().rewound_ranges()?;
                let names = agents.iter().map(|a| (a.id.clone(), a.name.clone())).collect();
                let mut t = format!("# {}\n\nExported {now}. Times are UTC.\n\n", w.name());
                let mut order: Vec<&AgentInfo> = agents.iter().filter(|a| a.is_main()).collect();
                order.extend(agents.iter().filter(|a| !a.is_main()));
                for a in order {
                    t.push_str(&transcript(&events, a, &names, &rewound, &inc));
                }
                z.put(&format!("{dir}/transcript.md"), &t)?;
                let mut lines = String::new();
                for e in &events {
                    if let Some(v) = raw_event(e, &inc) {
                        lines.push_str(&v.to_string());
                        lines.push('\n');
                    }
                }
                z.put(&format!("{dir}/events.jsonl"), &lines)?;
            }
        }
        z.z.finish()?;
        Ok(())
    })
    .await
    .map_err(anyhow::Error::from)??;

    let f = tokio::fs::File::from_std(tmp.reopen().map_err(anyhow::Error::from)?);
    let stream = tokio_util::io::ReaderStream::new(f).map(move |c| {
        let _keep = &tmp;
        c
    });
    let name = format!("kodokuru-export-{}.zip", now.format("%Y%m%d-%H%M"));
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}
