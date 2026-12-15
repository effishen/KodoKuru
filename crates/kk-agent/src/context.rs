//! Rebuilds an agent's chat history from the event log, and decides where to
//! cut when the history is compacted.

use anyhow::Result;
use kk_core::*;
use kk_llm::ChatMessage;
use kk_store::Store;
use std::collections::HashSet;

pub const INTERRUPTED: &str = "[KodoKuru] This tool call was interrupted (KodoKuru restarted or the run was stopped) before it finished. Its result is unknown: check the current state before repeating it.";

/// The agent's timeline after its latest compaction, plus that summary.
pub struct History {
    pub summary: Option<String>,
    pub events: Vec<Event>,
    /// Tool results with seq <= this are shown as references.
    pub elide_upto: i64,
    /// The user's own messages from the compacted part, kept verbatim
    /// (seq, text): requirements must never be lost to a summary.
    pub requests: Vec<(i64, String)>,
}

/// Tool results larger than this are elided by a context trim.
pub const ELIDE_OVER: usize = 1200;
/// Byte budget for the user requests carried past a compaction.
/// Older entries can be shortened or omitted. Originals stay in the log.
const REQUESTS_BYTES: usize = 24_000;

pub fn load(store: &Store, agent_id: &str) -> Result<History> {
    let all = store.agent_events(agent_id, 0)?;
    // Conversation rewinds hide (to_seq, rewind] from the agent; the events
    // stay in the log.
    let hidden = store.rewound_ranges()?;
    let all: Vec<Event> = all
        .into_iter()
        .filter(|e| !hidden.iter().any(|(a, b)| e.seq > *a && e.seq < *b))
        .collect();
    let mut summary = None;
    let mut cut = 0i64;
    let mut elide_upto = 0i64;
    for e in &all {
        match &e.kind {
            EventKind::Compaction {
                summary: s,
                upto_seq,
            } => {
                summary = Some(s.clone());
                cut = *upto_seq;
            }
            EventKind::ContextTrim { elide_upto: u } => elide_upto = elide_upto.max(*u),
            _ => {}
        }
    }
    let requests = all
        .iter()
        .filter(|e| e.seq <= cut)
        .filter_map(|e| match &e.kind {
            EventKind::Message {
                from: Sender::User,
                text,
                ..
            } => Some((e.seq, text.clone())),
            _ => None,
        })
        .collect();
    let events = all
        .into_iter()
        .filter(|e| e.seq > cut)
        .filter(|e| {
            matches!(
                e.kind,
                EventKind::Message { .. }
                    | EventKind::Assistant { .. }
                    | EventKind::ToolResult { .. }
            )
        })
        .collect();
    Ok(History {
        summary,
        events,
        elide_upto,
        requests,
    })
}

/// The stand-in for an elided tool result.
pub fn elided(seq: i64, name: &str, output: &str) -> String {
    let lines = output.lines().count();
    let head: String = output.chars().take(300).collect();
    format!(
        "[KodoKuru] Output of `{name}` ({} bytes, {lines} lines) moved out of the context to save space. \
         Read it with recall(ref={seq}) if you need it. It started with:\n{head}…",
        output.len()
    )
}

fn render_requests(requests: &[(i64, String)]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut used = 0usize;
    for (i, (seq, text)) in requests.iter().enumerate().rev() {
        let entry = if used + text.len() + 160 <= REQUESTS_BYTES {
            format!("[#{seq}] {}", text.trim())
        } else {
            let short: String = text.chars().take(400).collect();
            format!("[#{seq}] {}… (shortened here; recall(ref={seq}) for the full text)", short.trim())
        };
        if used + entry.len() + 128 > REQUESTS_BYTES {
            out.push(format!(
                "{} earlier requests omitted (first #{} to last #{seq}). Use recall(ref=number) to read an original.",
                i + 1, requests[0].0
            ));
            break;
        }
        used += entry.len() + 2;
        out.push(entry);
    }
    out.reverse();
    out.join("\n\n")
}

fn agent_label(agents: &[AgentInfo], id: &str) -> String {
    agents
        .iter()
        .find(|a| a.id == id)
        .map(|a| a.name.clone())
        .unwrap_or_else(|| id.to_string())
}

/// Text of an incoming message as the model sees it.
pub fn render_message(
    _agents: &[AgentInfo],
    from: &Sender,
    text: &str,
    kind: &MessageKind,
) -> String {
    match (from, kind) {
        (_, MessageKind::Harness) | (Sender::Harness, _) => format!("[KodoKuru] {text}"),
        (_, MessageKind::Delegation) => format!("[Task delegated to you]\n{text}"),
        (Sender::Workspace { name, answer, .. }, _) => {
            crate::refs::render_message(name, *answer, text)
        }
        _ => text.to_string(),
    }
}

fn text_tool_call(c: &ToolCall) -> String {
    let args: serde_json::Value = serde_json::from_str(&c.arguments)
        .unwrap_or(serde_json::Value::String(c.arguments.clone()));
    format!(
        "<tool_call>\n{}\n</tool_call>",
        serde_json::json!({"name": c.name, "arguments": args})
    )
}

/// Convert events into chat messages (system prompt not included).
///
/// Guarantees backends' expectations: every assistant tool call gets a
/// result (synthesised as "interrupted" if missing), orphan results are
/// dropped, consecutive user messages are merged, and the first message is
/// from the user.
pub fn to_messages(
    h: &History,
    agents: &[AgentInfo],
    text_mode: bool,
    reasoning: ReasoningHistory,
) -> Vec<ChatMessage> {
    let mut out: Vec<ChatMessage> = Vec::new();
    if let Some(s) = &h.summary {
        let mut t = String::from(
            "[KodoKuru] The earlier part of this conversation was compacted. Its original messages and tool outputs are kept: \
             read any of them with recall(ref=<number>).\n\n",
        );
        if !h.requests.is_empty() {
            t.push_str("## Earlier user requests (long histories include excerpts)\n");
            t.push_str(&render_requests(&h.requests));
            t.push_str("\n\n");
        }
        t.push_str("## Summary of the work so far\n");
        t.push_str(s);
        out.push(ChatMessage::user(t));
    }
    // Reasoning goes back only for the assistant turns the engine's policy
    // asks for: `tool_loop` = turns after the last message from the user
    // (or the delegating agent), i.e. the current tool-calling loop.
    let loop_start = h
        .events
        .iter()
        .rposition(|e| matches!(&e.kind, EventKind::Message { from, kind, .. } if !matches!(from, Sender::Harness) && !matches!(kind, MessageKind::Harness)))
        .unwrap_or(0);
    let mut open_calls: Vec<ToolCall> = Vec::new();
    let mut answered: HashSet<String> = HashSet::new();
    // A user can type while a tool is running. Preserve the log order on
    // disk, but send the whole tool exchange before those messages.
    let mut queued = Vec::new();

    fn close_calls(
        out: &mut Vec<ChatMessage>,
        open: &mut Vec<ToolCall>,
        answered: &mut HashSet<String>,
        text_mode: bool,
    ) {
        for c in open.drain(..) {
            if !answered.contains(&c.id) {
                push_tool_result(out, &c.id, &c.name, INTERRUPTED, text_mode);
            }
        }
        answered.clear();
    }

    for (idx, e) in h.events.iter().enumerate() {
        match &e.kind {
            EventKind::Message {
                from, text, kind, ..
            } => {
                let message = render_message(agents, from, text, kind);
                if open_calls.is_empty() {
                    push_user(&mut out, message);
                } else {
                    queued.push(message);
                }
            }
            EventKind::Assistant {
                content,
                tool_calls,
                reasoning: r,
                ..
            } => {
                close_calls(&mut out, &mut open_calls, &mut answered, text_mode);
                for message in queued.drain(..) {
                    push_user(&mut out, message);
                }
                let keep_reasoning = match reasoning {
                    ReasoningHistory::None => false,
                    ReasoningHistory::ToolLoop => idx > loop_start,
                    ReasoningHistory::All => true,
                };
                if text_mode {
                    let mut c = content.clone();
                    for tc in tool_calls {
                        if !c.is_empty() {
                            c.push('\n');
                        }
                        c.push_str(&text_tool_call(tc));
                    }
                    out.push(ChatMessage::assistant(c, &[]));
                } else {
                    out.push(ChatMessage::assistant(content.clone(), tool_calls));
                }
                if keep_reasoning {
                    if let Some(last) = out.last_mut() {
                        last.reasoning = r.clone().filter(|r| !r.trim().is_empty());
                    }
                }
                open_calls = tool_calls.clone();
            }
            // Results for calls we know about, once each; orphans are dropped.
            EventKind::ToolResult {
                call_id,
                name,
                output,
                ..
            } if open_calls.iter().any(|c| &c.id == call_id)
                && answered.insert(call_id.clone()) =>
            {
                if e.seq <= h.elide_upto && output.len() > ELIDE_OVER {
                    push_tool_result(
                        &mut out,
                        call_id,
                        name,
                        &elided(e.seq, name, output),
                        text_mode,
                    );
                } else {
                    push_tool_result(&mut out, call_id, name, output, text_mode);
                }
            }
            _ => {}
        }
    }
    close_calls(&mut out, &mut open_calls, &mut answered, text_mode);
    for message in queued {
        push_user(&mut out, message);
    }
    if out.first().map(|m| m.role != "user").unwrap_or(false) {
        out.insert(0, ChatMessage::user("[KodoKuru] (continuing earlier work)"));
    }
    out
}

fn push_user(out: &mut Vec<ChatMessage>, text: String) {
    if let Some(last) = out.last_mut() {
        if last.role == "user" {
            let c = last.content.get_or_insert_with(String::new);
            c.push_str("\n\n");
            c.push_str(&text);
            return;
        }
    }
    out.push(ChatMessage::user(text));
}

fn push_tool_result(
    out: &mut Vec<ChatMessage>,
    call_id: &str,
    name: &str,
    output: &str,
    text_mode: bool,
) {
    if text_mode {
        push_user(out, format!("[Tool result: {name}]\n{output}"));
    } else {
        out.push(ChatMessage::tool(call_id, output));
    }
}

/// True when the agent has input it has not answered yet, or tool calls
/// whose results never arrived.
pub fn has_unprocessed_input(store: &Store, agent_id: &str) -> Result<bool> {
    let h = load(store, agent_id)?;
    Ok(match h.events.last().map(|e| &e.kind) {
        Some(EventKind::Message { .. }) => true,
        Some(EventKind::Assistant { tool_calls, .. }) => !tool_calls.is_empty(),
        Some(EventKind::ToolResult { .. }) => true,
        _ => false,
    })
}

pub fn approx_tokens(messages: &[ChatMessage], system: &str, tools_chars: usize) -> usize {
    let chars: usize =
        messages.iter().map(|m| m.approx_chars()).sum::<usize>() + system.len() + tools_chars;
    // ~3.5 characters per token is a conservative average for mixed text/code.
    chars * 2 / 7 + 16
}

/// Choose where to compact: returns the index of the first event to keep.
/// The cut is placed at a turn boundary (an incoming message or the start of
/// an assistant turn), never between a tool call and its result, keeping
/// roughly `keep_chars` of the most recent history. Cutting inside one long
/// run is allowed: a single request followed by hundreds of tool calls must
/// still be compactable.
pub fn choose_cut(events: &[Event], keep_chars: usize) -> Option<usize> {
    let size = |e: &Event| -> usize {
        match &e.kind {
            EventKind::Message { text, .. } => text.len(),
            EventKind::Assistant {
                content,
                tool_calls,
                ..
            } => {
                content.len()
                    + tool_calls
                        .iter()
                        .map(|c| c.arguments.len() + 32)
                        .sum::<usize>()
            }
            EventKind::ToolResult { output, .. } => output.len(),
            _ => 0,
        }
    };
    let mut tail = 0usize;
    let mut best = None;
    let mut inside_tools = false;
    for i in (1..events.len()).rev() {
        tail += size(&events[i]);
        match &events[i].kind {
            EventKind::ToolResult { .. } => inside_tools = true,
            EventKind::Assistant { .. } => inside_tools = false,
            _ => {}
        }
        if !inside_tools && matches!(
            events[i].kind,
            EventKind::Message { .. } | EventKind::Assistant { .. }
        ) {
            if tail <= keep_chars || best.is_none() {
                best = Some(i);
            }
            if tail > keep_chars {
                break;
            }
        }
    }
    best
}

/// Render events as plain text for summaries. Each entry carries its
/// `#seq` so the summary can point at originals for `recall`.
pub fn render_plain(events: &[Event], agents: &[AgentInfo], max_tool_chars: usize) -> String {
    let mut s = String::new();
    for e in events {
        s.push_str(&format!("[#{}] ", e.seq));
        match &e.kind {
            EventKind::Message {
                from, text, kind, ..
            } => {
                let who = match (from, kind) {
                    (_, MessageKind::Delegation) => "Delegated task".to_string(),
                    (Sender::User, _) => "User".to_string(),
                    (Sender::Harness, _) | (_, MessageKind::Harness) => "KodoKuru".to_string(),
                    (Sender::Agent { id }, _) => agent_label(agents, id),
                    (Sender::Workspace { name, answer, .. }, _) => format!(
                        "{} the workspace \"{name}\"",
                        if *answer {
                            "Answer from"
                        } else {
                            "Question from"
                        }
                    ),
                };
                s.push_str(&format!("### {who}\n{text}\n\n"));
            }
            EventKind::Assistant {
                content,
                tool_calls,
                ..
            } => {
                if !content.trim().is_empty() {
                    s.push_str(&format!("### Assistant\n{}\n\n", content.trim()));
                }
                for c in tool_calls {
                    s.push_str(&format!(
                        "→ {}({})\n",
                        c.name,
                        kk_llm::truncate(&c.arguments, 400)
                    ));
                }
            }
            EventKind::ToolResult {
                name,
                output,
                is_error,
                ..
            } => {
                let tag = if *is_error { "error" } else { "result" };
                let shown = if output.len() > max_tool_chars {
                    format!(
                        "{} [… {} more bytes; full output via recall(ref={})]",
                        kk_llm::truncate(output, max_tool_chars),
                        output.len() - max_tool_chars,
                        e.seq
                    )
                } else {
                    output.clone()
                };
                s.push_str(&format!("← {name} {tag}: {shown}\n\n"));
            }
            _ => {}
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(seq: i64, kind: EventKind) -> Event {
        Event {
            seq,
            ts: now(),
            agent_id: Some("a".into()),
            visibility: Visibility::Public,
            kind,
        }
    }
    fn msg(seq: i64, t: &str) -> Event {
        ev(
            seq,
            EventKind::Message {
                to: "a".into(),
                from: Sender::User,
                text: t.into(),
                kind: MessageKind::Chat,
            },
        )
    }
    fn asst(seq: i64, calls: Vec<ToolCall>) -> Event {
        ev(
            seq,
            EventKind::Assistant {
                content: "ok".into(),
                reasoning: Some(format!("why {seq}")),
                tool_calls: calls,
                usage: None,
                engine: "e".into(),
                finish_reason: None,
                cut_off: None,
            },
        )
    }
    fn call(id: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: "read_file".into(),
            arguments: "{}".into(),
        }
    }

    #[test]
    fn interrupted_calls_get_results_and_users_merge() {
        let h = History {
            summary: None,
            elide_upto: 0,
            requests: vec![],
            events: vec![
                msg(1, "hi"),
                msg(2, "also"),
                asst(3, vec![call("c1"), call("c2")]),
                ev(
                    4,
                    EventKind::ToolResult {
                        call_id: "c1".into(),
                        name: "read_file".into(),
                        output: "x".into(),
                        is_error: false,
                    },
                ),
                ev(
                    5,
                    EventKind::ToolResult {
                        call_id: "zz".into(),
                        name: "orphan".into(),
                        output: "x".into(),
                        is_error: false,
                    },
                ),
            ],
        };
        let m = to_messages(&h, &[], false, ReasoningHistory::None);
        assert!(m.iter().all(|m| m.reasoning.is_none()));
        let roles: Vec<&str> = m.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["user", "assistant", "tool", "tool"]);
        assert_eq!(m[0].content.as_deref(), Some("hi\n\nalso"));
        assert_eq!(m[3].content.as_deref(), Some(INTERRUPTED));
    }

    #[test]
    fn text_mode_has_no_tool_role() {
        let h = History {
            summary: Some("earlier".into()),
            elide_upto: 0,
            requests: vec![(1, "build X with tests".into())],
            events: vec![
                asst(3, vec![call("c1")]),
                ev(
                    4,
                    EventKind::ToolResult {
                        call_id: "c1".into(),
                        name: "read_file".into(),
                        output: "x".into(),
                        is_error: false,
                    },
                ),
            ],
        };
        let m = to_messages(&h, &[], true, ReasoningHistory::None);
        assert!(m.iter().all(|m| m.role != "tool"));
        assert_eq!(m[0].role, "user");
        assert!(
            m[0].content
                .as_ref()
                .unwrap()
                .contains("[#1] build X with tests"),
            "requests survive compaction verbatim"
        );
        assert!(m[1].content.as_ref().unwrap().contains("<tool_call>"));
    }

    #[test]
    fn cut_lands_on_message() {
        let big = "x".repeat(1000);
        let events = vec![
            msg(1, &big),
            asst(2, vec![]),
            msg(3, &big),
            asst(4, vec![]),
            msg(5, "small"),
            asst(6, vec![]),
        ];
        let i = choose_cut(&events, 1500).unwrap();
        assert!(matches!(
            events[i].kind,
            EventKind::Message { .. } | EventKind::Assistant { .. }
        ));
        // Keeps as much recent history as fits 1500 chars: everything after the first message.
        assert_eq!(i, 1);
        // One long run: a single request, then tool turns. Still cuttable,
        // and never between a call and its result.
        let mut run = vec![msg(1, "do it")];
        for k in 0..10 {
            let id = format!("c{k}");
            run.push(asst(2 + 2 * k, vec![call(&id)]));
            run.push(ev(
                3 + 2 * k,
                EventKind::ToolResult {
                    call_id: id,
                    name: "read_file".into(),
                    output: big.clone(),
                    is_error: false,
                },
            ));
        }
        let i = choose_cut(&run, 3000).unwrap();
        assert!(i > 1 && matches!(run[i].kind, EventKind::Assistant { .. }));
    }

    #[test]
    fn reasoning_history_policies() {
        let h = History {
            summary: None,
            elide_upto: 0,
            requests: vec![],
            events: vec![
                msg(1, "first task"),
                asst(2, vec![]),
                msg(3, "second task"),
                asst(4, vec![call("c1")]),
                ev(
                    5,
                    EventKind::ToolResult {
                        call_id: "c1".into(),
                        name: "read_file".into(),
                        output: "x".into(),
                        is_error: false,
                    },
                ),
                asst(6, vec![]),
            ],
        };
        let r = |p| {
            to_messages(&h, &[], false, p)
                .iter()
                .filter_map(|m| m.reasoning.clone())
                .collect::<Vec<_>>()
        };
        assert!(r(ReasoningHistory::None).is_empty());
        assert_eq!(
            r(ReasoningHistory::ToolLoop),
            vec!["why 4", "why 6"],
            "only the current tool loop"
        );
        assert_eq!(r(ReasoningHistory::All), vec!["why 2", "why 4", "why 6"]);
    }

    #[test]
    fn trimmed_results_become_references() {
        let big = "line\n".repeat(1000);
        let h = History {
            summary: None,
            elide_upto: 3,
            requests: vec![],
            events: vec![
                msg(1, "go"),
                asst(2, vec![call("c1")]),
                ev(
                    3,
                    EventKind::ToolResult {
                        call_id: "c1".into(),
                        name: "read_file".into(),
                        output: big.clone(),
                        is_error: false,
                    },
                ),
                asst(4, vec![call("c2")]),
                ev(
                    5,
                    EventKind::ToolResult {
                        call_id: "c2".into(),
                        name: "read_file".into(),
                        output: big.clone(),
                        is_error: false,
                    },
                ),
            ],
        };
        let m = to_messages(&h, &[], false, ReasoningHistory::None);
        let tools: Vec<&str> = m
            .iter()
            .filter(|m| m.role == "tool")
            .map(|m| m.content.as_deref().unwrap())
            .collect();
        assert!(tools[0].contains("recall(ref=3)") && tools[0].len() < 800);
        assert_eq!(tools[1], big, "newer results stay");
    }
}
