//! "Time taken" summaries under a run's final reply, measured from the event
//! log (so they are exact, and don't depend on the model reading a clock).
//!
//! Phases follow the agent's checklist when it kept one: each item runs from
//! when it was started (or the previous item finished) to when it was
//! completed. Without a checklist the run is split into model time, tool
//! time (helpers included) and time queued or waiting for engines. Time
//! spent waiting for the user's approval is reported separately and is not
//! counted as active.

use kk_core::*;

const MIN_PHASE_MS: u64 = 30_000;

/// The summary of the run whose events are `events` (everything after the
/// previous final reply, all agents), or None if the setting says to skip it.
pub fn summarize(
    events: &[Event],
    main_id: &str,
    mode: TimeSummary,
    now: Timestamp,
) -> Option<EventKind> {
    if mode == TimeSummary::Off {
        return None;
    }
    let mine = |e: &&Event| e.agent_id.as_deref() == Some(main_id);
    let started = events
        .iter()
        .filter(mine)
        .find(|e| {
            matches!(
                e.kind,
                EventKind::Message {
                    from: Sender::User,
                    ..
                }
            )
        })
        .or_else(|| events.first())?
        .ts;
    let total_ms = ms(started, now);
    let waited_ms = approval_wait(events, now);

    let tool_calls = events
        .iter()
        .filter(mine)
        .map(|e| match &e.kind {
            EventKind::Assistant { tool_calls, .. } => tool_calls.len(),
            _ => 0,
        })
        .sum::<usize>();
    let checklist = checklist_phases(events, main_id, started, now);
    if mode == TimeSummary::Long
        && total_ms < 120_000
        && checklist.as_ref().map_or(0, Vec::len) < 2
        && tool_calls < 8
    {
        return None;
    }
    let phases = match checklist {
        Some(p) if !p.is_empty() => p,
        _ => kind_phases(events, main_id, started, now),
    };
    Some(EventKind::TimeTaken {
        started,
        ended: now,
        total_ms,
        waited_ms,
        phases,
    })
}

fn ms(a: Timestamp, b: Timestamp) -> u64 {
    (b - a).num_milliseconds().max(0) as u64
}

/// Merge intervals and return their total length.
fn union_ms(mut spans: Vec<(Timestamp, Timestamp)>) -> u64 {
    spans.sort();
    let mut total = 0;
    let mut cur: Option<(Timestamp, Timestamp)> = None;
    for (a, b) in spans {
        match &mut cur {
            Some((_, end)) if a <= *end => *end = (*end).max(b),
            _ => {
                if let Some((s, e)) = cur {
                    total += ms(s, e);
                }
                cur = Some((a, b));
            }
        }
    }
    if let Some((s, e)) = cur {
        total += ms(s, e);
    }
    total
}

/// Time some approval was waiting for the user.
fn approval_wait(events: &[Event], now: Timestamp) -> u64 {
    let mut open = std::collections::HashMap::new();
    let mut spans = Vec::new();
    for e in events {
        match &e.kind {
            EventKind::ApprovalRequested { approval_id, .. } => {
                open.insert(approval_id.clone(), e.ts);
            }
            EventKind::ApprovalResolved { approval_id, .. } => {
                if let Some(a) = open.remove(approval_id) {
                    spans.push((a, e.ts));
                }
            }
            _ => {}
        }
    }
    spans.extend(open.into_values().map(|a| (a, now)));
    union_ms(spans)
}

/// Phases from the main agent's checklist, in the order they finished.
fn checklist_phases(
    events: &[Event],
    main_id: &str,
    started: Timestamp,
    now: Timestamp,
) -> Option<Vec<TimePhase>> {
    // Per item: when it was first in progress, when it was completed.
    let mut items: Vec<(String, Option<Timestamp>, Option<Timestamp>)> = Vec::new();
    for e in events
        .iter()
        .filter(|e| e.agent_id.as_deref() == Some(main_id))
    {
        let EventKind::Checklist { items: list } = &e.kind else {
            continue;
        };
        for it in list {
            let i = match items.iter().position(|(c, ..)| *c == it.content) {
                Some(i) => i,
                None => {
                    items.push((it.content.clone(), None, None));
                    items.len() - 1
                }
            };
            let entry = &mut items[i];
            match it.status {
                ChecklistStatus::InProgress if entry.1.is_none() => entry.1 = Some(e.ts),
                ChecklistStatus::Completed if entry.2.is_none() => entry.2 = Some(e.ts),
                _ => {}
            }
        }
    }
    if items.is_empty() {
        return None;
    }
    let mut done: Vec<_> = items
        .into_iter()
        .filter(|(_, s, d)| s.is_some() || d.is_some())
        .collect();
    done.sort_by_key(|(_, s, d)| d.or(*s));
    let mut out = Vec::new();
    let mut prev = started;
    let first_start = done.iter().filter_map(|(_, s, d)| s.or(*d)).min();
    if let Some(f) = first_start {
        if ms(started, f) >= MIN_PHASE_MS {
            out.push(TimePhase {
                label: "Getting started".into(),
                ms: ms(started, f),
            });
        }
    }
    for (label, s, d) in done {
        let start = match s {
            Some(s) if s >= prev || d.is_none() => s,
            _ => prev,
        };
        let end = d.unwrap_or(now);
        out.push(TimePhase {
            label: if d.is_some() {
                label
            } else {
                format!("{label} (not finished)")
            },
            ms: ms(start.min(end), end),
        });
        prev = prev.max(end);
    }
    if ms(prev, now) >= MIN_PHASE_MS {
        out.push(TimePhase {
            label: "Final checks and reply".into(),
            ms: ms(prev, now),
        });
    }
    Some(out)
}

/// Without a checklist: model, tools (and helpers), and engine waits.
fn kind_phases(
    events: &[Event],
    main_id: &str,
    started: Timestamp,
    now: Timestamp,
) -> Vec<TimePhase> {
    let mine: Vec<&Event> = events
        .iter()
        .filter(|e| e.agent_id.as_deref() == Some(main_id))
        .collect();
    let mut model = 0u64;
    let mut tools = Vec::new();
    let mut waits = Vec::new();
    let mut waiting_since: Option<Timestamp> = None;
    for (i, e) in mine.iter().enumerate() {
        match &e.kind {
            EventKind::Assistant {
                tool_calls, usage, ..
            } => {
                model += usage.as_ref().map_or(0, |u| u.elapsed_ms);
                if !tool_calls.is_empty() {
                    let ids: Vec<&str> = tool_calls.iter().map(|c| c.id.as_str()).collect();
                    let end = mine[i + 1..]
                        .iter()
                        .filter(|r| matches!(&r.kind, EventKind::ToolResult { call_id, .. } if ids.contains(&call_id.as_str())))
                        .map(|r| r.ts)
                        .max()
                        .unwrap_or(now);
                    tools.push((e.ts, end));
                }
            }
            EventKind::RunState { state } => {
                let waiting = matches!(state, RunState::WaitingEngine { .. });
                match (waiting, waiting_since) {
                    (true, None) => waiting_since = Some(e.ts),
                    (false, Some(s)) => {
                        waits.push((s, e.ts));
                        waiting_since = None;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    if let Some(s) = waiting_since {
        waits.push((s, now));
    }
    let _ = started;
    let mut out = vec![TimePhase {
        label: "Model (thinking and writing)".into(),
        ms: model,
    }];
    let tools = union_ms(tools);
    if tools > 0 {
        out.push(TimePhase {
            label: "Tools and helpers".into(),
            ms: tools,
        });
    }
    let waits = union_ms(waits);
    if waits > 0 {
        out.push(TimePhase {
            label: "Queued or waiting for engines".into(),
            ms: waits,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone, Utc};

    fn at(s: i64) -> Timestamp {
        Utc.with_ymd_and_hms(2026, 12, 12, 10, 0, 0).unwrap() + Duration::seconds(s)
    }
    fn ev(seq: i64, t: i64, agent: &str, kind: EventKind) -> Event {
        Event {
            seq,
            ts: at(t),
            agent_id: Some(agent.into()),
            visibility: Visibility::Public,
            kind,
        }
    }
    fn user(seq: i64, t: i64) -> Event {
        ev(
            seq,
            t,
            "m",
            EventKind::Message {
                to: "m".into(),
                from: Sender::User,
                text: "do it".into(),
                kind: MessageKind::Chat,
            },
        )
    }
    fn list(seq: i64, t: i64, items: &[(&str, ChecklistStatus)]) -> Event {
        ev(
            seq,
            t,
            "m",
            EventKind::Checklist {
                items: items
                    .iter()
                    .map(|(c, s)| ChecklistItem {
                        content: c.to_string(),
                        status: *s,
                    })
                    .collect(),
            },
        )
    }

    #[test]
    fn short_runs_are_skipped_unless_always() {
        let events = vec![user(1, 0)];
        assert!(summarize(&events, "m", TimeSummary::Long, at(30)).is_none());
        assert!(summarize(&events, "m", TimeSummary::Off, at(3000)).is_none());
        let Some(EventKind::TimeTaken { total_ms, .. }) =
            summarize(&events, "m", TimeSummary::Always, at(30))
        else {
            panic!()
        };
        assert_eq!(total_ms, 30_000);
    }

    #[test]
    fn phases_follow_the_checklist_and_approvals_are_waiting() {
        use ChecklistStatus::*;
        let events = vec![
            user(1, 0),
            list(
                2,
                60,
                &[("Build the API", InProgress), ("Write the UI", Pending)],
            ),
            ev(
                3,
                300,
                "m",
                EventKind::ApprovalRequested {
                    approval_id: "a1".into(),
                    call_id: "c".into(),
                    tool: "t".into(),
                    summary: "".into(),
                    arguments: "{}".into(),
                },
            ),
            ev(
                4,
                420,
                "m",
                EventKind::ApprovalResolved {
                    approval_id: "a1".into(),
                    approved: true,
                    note: "".into(),
                    arguments: None,
                },
            ),
            list(
                5,
                600,
                &[("Build the API", Completed), ("Write the UI", InProgress)],
            ),
            list(
                6,
                900,
                &[("Build the API", Completed), ("Write the UI", Completed)],
            ),
        ];
        let Some(EventKind::TimeTaken {
            total_ms,
            waited_ms,
            phases,
            ..
        }) = summarize(&events, "m", TimeSummary::Long, at(960))
        else {
            panic!()
        };
        assert_eq!(total_ms, 960_000);
        assert_eq!(waited_ms, 120_000);
        let got: Vec<(&str, u64)> = phases
            .iter()
            .map(|p| (p.label.as_str(), p.ms / 1000))
            .collect();
        assert_eq!(
            got,
            vec![
                ("Getting started", 60),
                ("Build the API", 540),
                ("Write the UI", 300),
                ("Final checks and reply", 60)
            ]
        );
    }

    #[test]
    fn without_a_checklist_it_splits_model_tools_and_waits() {
        let call = ToolCall {
            id: "c1".into(),
            name: "run_command".into(),
            arguments: "{}".into(),
        };
        let mut events = vec![user(1, 0)];
        events.push(ev(
            2,
            10,
            "m",
            EventKind::RunState {
                state: RunState::WaitingEngine {
                    engine: "local".into(),
                    reason: "busy".into(),
                    queued: true,
                },
            },
        ));
        events.push(ev(
            3,
            70,
            "m",
            EventKind::RunState {
                state: RunState::Running,
            },
        ));
        let mut a = ev(
            4,
            100,
            "m",
            EventKind::Assistant {
                content: "".into(),
                reasoning: None,
                tool_calls: vec![call],
                usage: None,
                engine: "local".into(),
                finish_reason: None,
                cut_off: None,
            },
        );
        if let EventKind::Assistant { usage, .. } = &mut a.kind {
            *usage = Some(Usage {
                elapsed_ms: 25_000,
                ..Default::default()
            });
        }
        events.push(a);
        events.push(ev(
            5,
            190,
            "m",
            EventKind::ToolResult {
                call_id: "c1".into(),
                name: "run_command".into(),
                output: "".into(),
                is_error: false,
            },
        ));
        let Some(EventKind::TimeTaken { phases, .. }) =
            summarize(&events, "m", TimeSummary::Always, at(200))
        else {
            panic!()
        };
        let got: Vec<(&str, u64)> = phases
            .iter()
            .map(|p| (p.label.as_str(), p.ms / 1000))
            .collect();
        assert_eq!(
            got,
            vec![
                ("Model (thinking and writing)", 25),
                ("Tools and helpers", 90),
                ("Queued or waiting for engines", 60)
            ]
        );
    }
}
