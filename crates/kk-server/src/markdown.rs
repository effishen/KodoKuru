//! Portable project updates. Read selected records from exactly one workspace.
use crate::api::{err, ws, R};
use crate::auth::Authed;
use crate::AppState;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use kk_agent::Workspace;
use kk_core::*;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Section {
    Checklist,
    Tasks,
    Verification,
    Deliveries,
    Requirements,
    Constraints,
    Decisions,
    Issues,
    Tests,
    Facts,
    Summary,
    Chat,
}

impl Section {
    fn heading(self) -> &'static str {
        match self {
            Self::Checklist => "Current checklist",
            Self::Tasks => "Task board",
            Self::Verification => "Latest verification",
            Self::Deliveries => "Deliveries",
            Self::Requirements => "Requirements",
            Self::Constraints => "Constraints",
            Self::Decisions => "Decisions",
            Self::Issues => "Known issues",
            Self::Tests => "Regression test definitions",
            Self::Facts => "Saved facts",
            Self::Summary => "Latest saved context summary",
            Self::Chat => "Conversation",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    sections: BTreeSet<Section>,
    // Absent means all visible messages.
    messages: Option<usize>,
}

pub async fn export(
    State(st): State<AppState>,
    a: Authed,
    Path(id): Path<String>,
    Json(selection): Json<Selection>,
) -> R<Response> {
    let w = ws(&st, &a, &id).await?;
    if w.is_standing() || selection.sections.is_empty() || selection.messages == Some(0) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Choose a workspace and at least one section.",
        ));
    }
    let mut secrets: Vec<_> = st
        .rt
        .secret_values()
        .await
        .into_iter()
        .map(|(_, value)| value)
        .filter(|v| !v.is_empty())
        .collect();
    if st.rt.is_locked().await {
        return Err(err(
            StatusCode::LOCKED,
            "Unlock KodoKuru to filter secrets from the export.",
        ));
    }
    secrets.sort_by_key(|v| std::cmp::Reverse(v.len()));
    let text = tokio::task::spawn_blocking(move || render(&w, selection, &Text(secrets)))
        .await
        .map_err(anyhow::Error::from)??;
    Ok((
        [
            (header::CONTENT_TYPE, "text/markdown; charset=utf-8"),
            (header::CACHE_CONTROL, "private, no-store"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"workspace-update.md\"",
            ),
        ],
        text,
    )
        .into_response())
}

// Remove known secret values before adding Markdown escapes or line prefixes.
// Do not expose vault key names in a file for a third party.
struct Text(Vec<String>);
impl Text {
    fn clean(&self, value: &str) -> String {
        let mut out = value.to_string();
        for secret in &self.0 {
            if out.contains(secret.as_str()) {
                out = out.replace(secret, "[redacted]");
            }
        }
        out
    }

    fn line(&self, value: &str) -> String {
        let mut out = String::new();
        for c in self.clean(value).chars() {
            if "\\\x60*_[]<>#|~".contains(c) {
                out.push('\\');
            }
            out.push(if c.is_control() { ' ' } else { c });
        }
        out
    }

    // An indented block preserves code, headings and fences as literal data.
    fn block(&self, value: &str) -> String {
        let safe = self.clean(value);
        if safe.trim().is_empty() {
            return String::new();
        }
        let mut out = String::from("\n\n");
        for line in safe.trim_end().replace('\r', "").lines() {
            out.push_str("    ");
            out.push_str(line);
            out.push('\n');
        }
        out.pop();
        out
    }
}

fn stamp(time: Timestamp) -> String {
    time.format("%Y-%m-%d %H:%M UTC").to_string()
}

fn render(w: &Workspace, selection: Selection, text: &Text) -> anyhow::Result<String> {
    use Section::*;
    let store = w.store();
    let agent = w.main_agent()?.id;
    let mut parts: BTreeMap<_, Vec<String>> = selection
        .sections
        .into_iter()
        .map(|part| (part, vec![]))
        .collect();
    let mut out = format!("# Project update — {}\n\nKodoKuru snapshot from {}. This file contains selected project records.\n\n",
        text.line(&w.name()), stamp(now()));

    if let Some(rows) = parts.get_mut(&Checklist) {
        for item in store.checklist(&agent)? {
            let mark = match item.status {
                ChecklistStatus::Pending => "[ ]",
                ChecklistStatus::InProgress => "[ ] **In progress**",
                ChecklistStatus::Completed => "[x]",
            };
            rows.push(format!("- {mark} {}", text.line(&item.content)));
        }
    }
    if let Some(rows) = parts.get_mut(&Tasks) {
        for task in store.tasks()? {
            let state = match task.status {
                TaskStatus::Todo => "To do",
                TaskStatus::InProgress => "In progress",
                TaskStatus::Review => "In review",
                TaskStatus::Done => "Done",
                TaskStatus::Blocked => "Blocked",
            };
            let mut row = format!(
                "### {} · {}\n\n**{state}** · {}{}",
                text.line(&task.id),
                text.line(&task.title),
                stamp(task.updated_at),
                text.block(&task.description)
            );
            if !task.acceptance.is_empty() {
                row.push_str(&format!(
                    "\n\n**Acceptance criteria**{}",
                    text.block(&task.acceptance)
                ));
            }
            for note in task.notes {
                row.push_str(&format!(
                    "\n\n**Note** · {}{}",
                    stamp(note.at),
                    text.block(&note.text)
                ));
            }
            rows.push(row);
        }
    }
    if let Some(rows) = parts.get_mut(&Facts) {
        for (key, value) in store.state("")? {
            let mut json = serde_json::to_string_pretty(&value)?;
            for secret in &text.0 {
                let encoded = serde_json::to_string(secret)?;
                json = json.replace(&encoded[1..encoded.len() - 1], "[redacted]");
            }
            rows.push(format!("**{}**{}", text.line(&key), text.block(&json)));
        }
    }
    if let Some(rows) = parts.get_mut(&Summary) {
        if let Some(Event {
            ts,
            kind: EventKind::Compaction { summary, upto_seq },
            ..
        }) = store.latest_summary(&agent)?
        {
            rows.push(format!(
                "Through event #{upto_seq} · {}{}",
                stamp(ts),
                text.block(&summary)
            ));
        }
    }
    if parts
        .keys()
        .any(|p| !matches!(p, Checklist | Tasks | Facts | Summary))
    {
        let limit = selection.messages.unwrap_or(usize::MAX);
        // The public history visitor skips rewound events and previous ledger revisions.
        store.visit_project_history(&agent, None, |event| {
            let seq = event.seq;
            match event.kind {
                EventKind::LedgerEntry { entry }
                    if matches!(entry.status.as_str(), "active" | "resolved") =>
                {
                    let section = match entry.kind {
                        LedgerKind::Requirement => Requirements,
                        LedgerKind::Constraint => Constraints,
                        LedgerKind::Decision => Decisions,
                        LedgerKind::Failure => Issues,
                        LedgerKind::RegressionTest => Tests,
                    };
                    let Some(rows) = parts.get_mut(&section) else {
                        return;
                    };
                    let mut row = format!(
                        "### {} · {}\n\n{} · {}{}",
                        text.line(&entry.id),
                        text.line(&entry.title),
                        text.line(&entry.status),
                        stamp(entry.updated),
                        text.block(&entry.detail)
                    );
                    if section == Tests {
                        for (label, field) in [
                            ("Command", entry.command),
                            ("Expected result", entry.expect),
                        ] {
                            if let Some(value) = field {
                                row.push_str(&format!("\n\n**{label}**{}", text.block(&value)));
                            }
                        }
                    }
                    rows.push(row);
                }
                EventKind::Verification {
                    status,
                    method,
                    detail,
                    ..
                } => {
                    let Some(rows) = parts.get_mut(&Verification) else {
                        return;
                    };
                    if !rows.is_empty() {
                        return;
                    }
                    let label = match status {
                        VerificationStatus::Pass => "Passed",
                        VerificationStatus::Fail => "Failed",
                        VerificationStatus::Inconclusive => "Inconclusive",
                        VerificationStatus::Unavailable => "Unavailable",
                        VerificationStatus::NotReviewed => "Not reviewed",
                        VerificationStatus::NeedsInput => "Needs input",
                    };
                    rows.push(format!(
                        "**{label}** · {} · {} · #{seq}{}",
                        text.line(&method),
                        stamp(event.ts),
                        text.block(&detail)
                    ));
                }
                EventKind::Attachment { path, caption, .. } => {
                    if let Some(rows) = parts.get_mut(&Deliveries) {
                        rows.push(format!(
                            "- {} · {} · {}",
                            text.line(&path),
                            text.line(&caption),
                            stamp(event.ts)
                        ));
                    }
                }
                kind => {
                    let Some(rows) = parts.get_mut(&Chat) else {
                        return;
                    };
                    if rows.len() >= limit {
                        return;
                    }
                    let (who, message) = match kind {
                        EventKind::Message {
                            from: Sender::User,
                            text,
                            ..
                        } => ("User", text),
                        EventKind::Assistant { content, .. } => ("Assistant", content),
                        _ => return,
                    };
                    rows.push(format!(
                        "**{who}** · {} · #{seq}{}",
                        stamp(event.ts),
                        text.block(&message)
                    ));
                }
            }
        })?;
    }
    for (section, mut rows) in parts {
        out.push_str(&format!("## {}\n\n", section.heading()));
        if section == Chat {
            if let Some(count) = selection.messages {
                out.push_str(&format!(
                    "Up to the latest {count} messages, in chronological order.\n\n"
                ));
            }
        }
        if rows.is_empty() {
            out.push_str("_No records._");
        } else {
            if matches!(section, Chat | Deliveries) {
                rows.reverse();
            }
            let sep = if matches!(section, Checklist | Deliveries) {
                "\n"
            } else {
                "\n\n"
            };
            out.push_str(&rows.join(sep));
        }
        out.push_str("\n\n");
    }
    Ok(out)
}
