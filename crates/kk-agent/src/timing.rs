//! "Time taken" summaries under a run's final reply, measured from the event
//! log (so they are exact, and don't depend on the model reading a clock).
//!
//! The total is the wall-clock time from the user's message to the final
//! reply, and it is split into **working** and **waiting**:
//! - Waiting is every stretch when nothing could progress: waiting for the
//!   user's approval, queued for a busy engine, waiting for an offline engine
//!   (or a usage limit), KodoKuru restarting (shut down, then waiting to be
//!   unlocked), or stopped/paused until the user continued. A main agent that
//!   is only waiting for its helpers takes their state.
//! - Working is split into phases: the agent's checklist items when it kept
//!   one (each from when it was started, or the previous one finished, to
//!   when it was completed), otherwise model time and tool time. Waits inside
//!   a phase are taken out of it, so the lines add up to the total.

use kk_core::*;
use std::collections::HashMap;

const MIN_PHASE_MS: u64 = 30_000;

/// What the run was doing at a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cat {
    Work,
    Approval,
    Queued,
    Engine,
    Restart,
    Stopped,
}

impl Cat {
    fn label(self) -> &'static str {
        match self {
            Cat::Work => "Working",
            Cat::Approval => "Waiting for your approval",
            Cat::Queued => "Queued for a busy engine",
            Cat::Engine => "Waiting for an engine (offline or at a usage limit)",
            Cat::Restart => "KodoKuru restarting (stopped, then waiting to be unlocked)",
            Cat::Stopped => "Stopped or paused until you continued",
        }
    }
}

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

    let tool_calls = events
        .iter()
        .filter(mine)
        .map(|e| match &e.kind {
            EventKind::Assistant { tool_calls, .. } => tool_calls.len(),
            _ => 0,
        })
        .sum::<usize>();
    let segs = segments(events, main_id, started, now);
    let waits: Vec<(Timestamp, Timestamp)> = segs
        .iter()
        .filter(|s| s.2 != Cat::Work)
        .map(|s| (s.0, s.1))
        .collect();
    let checklist = checklist_spans(events, main_id, started, now);
    if mode == TimeSummary::Long
        && total_ms < 120_000
        && checklist.as_ref().map_or(0, Vec::len) < 2
        && tool_calls < 8
    {
        return None;
    }

    // Waiting, by kind, in the order of the categories.
    let mut wait_lines = Vec::new();
    for c in [
        Cat::Approval,
        Cat::Queued,
        Cat::Engine,
        Cat::Restart,
        Cat::Stopped,
    ] {
        let t: u64 = segs.iter().filter(|s| s.2 == c).map(|s| ms(s.0, s.1)).sum();
        if t >= 1000 {
            wait_lines.push(TimePhase {
                label: c.label().into(),
                ms: t,
            });
        }
    }
    let waited_ms: u64 = segs
        .iter()
        .filter(|s| s.2 != Cat::Work)
        .map(|s| ms(s.0, s.1))
        .sum();
    let working_ms = total_ms.saturating_sub(waited_ms);

    // Working, by phase, with the waits taken out.
    let mut phases: Vec<TimePhase> = match checklist {
        Some(spans) if !spans.is_empty() => spans
            .into_iter()
            .map(|(label, a, b)| TimePhase {
                label,
                ms: ms(a, b).saturating_sub(overlap(&waits, a, b)),
            })
            .collect(),
        _ => kind_phases(events, main_id, now, &waits),
    };
    phases.retain(|p| p.ms > 0);
    let listed: u64 = phases.iter().map(|p| p.ms).sum();
    if working_ms > listed && working_ms - listed >= MIN_PHASE_MS {
        phases.push(TimePhase {
            label: "Other (planning, checks, KodoKuru)".into(),
            ms: working_ms - listed,
        });
    }
    Some(EventKind::TimeTaken {
        started,
        ended: now,
        total_ms,
        waited_ms,
        phases,
        waits: Some(wait_lines),
    })
}

fn ms(a: Timestamp, b: Timestamp) -> u64 {
    (b - a).num_milliseconds().max(0) as u64
}

/// How much of [a, b) the (disjoint, sorted) spans cover.
fn overlap(spans: &[(Timestamp, Timestamp)], a: Timestamp, b: Timestamp) -> u64 {
    spans
        .iter()
        .map(|(s, e)| {
            if *e <= a || *s >= b {
                0
            } else {
                ms((*s).max(a), (*e).min(b))
            }
        })
        .sum()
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

/// The run as consecutive stretches of one kind each, from the agents' run
/// states (and shutdown markers) over time.
fn segments(
    events: &[Event],
    main_id: &str,
    started: Timestamp,
    now: Timestamp,
) -> Vec<(Timestamp, Timestamp, Cat)> {
    // Per agent: its state, and whether KodoKuru shut down under it.
    let mut state: HashMap<String, (RunState, bool)> = HashMap::new();
    state.insert(main_id.to_string(), (RunState::Running, false));
    let classify = |state: &HashMap<String, (RunState, bool)>| -> Cat {
        let busy = |s: &RunState| {
            matches!(
                s,
                RunState::Running | RunState::WaitingEngine { .. } | RunState::WaitingApproval
            )
        };
        let helpers_busy = state
            .iter()
            .any(|(id, (s, down))| id != main_id && !down && busy(s));
        let main_down = state.get(main_id).is_some_and(|(_, d)| *d);
        if main_down {
            return Cat::Restart;
        }
        let live: Vec<&RunState> = state
            .iter()
            .filter(|(id, (_, down))| !down && !(id.as_str() == main_id && helpers_busy))
            .map(|(_, (s, _))| s)
            .collect();
        if live.iter().any(|s| matches!(s, RunState::Running)) {
            Cat::Work
        } else if live.iter().any(|s| matches!(s, RunState::WaitingApproval)) {
            Cat::Approval
        } else if live
            .iter()
            .any(|s| matches!(s, RunState::WaitingEngine { queued: true, .. }))
        {
            Cat::Queued
        } else if live
            .iter()
            .any(|s| matches!(s, RunState::WaitingEngine { .. }))
        {
            Cat::Engine
        } else {
            match state.get(main_id).map(|(s, _)| s) {
                Some(RunState::Locked) => Cat::Restart,
                Some(RunState::Stopped | RunState::Paused { .. } | RunState::Error { .. }) => {
                    Cat::Stopped
                }
                _ => Cat::Work,
            }
        }
    };
    let mut out: Vec<(Timestamp, Timestamp, Cat)> = Vec::new();
    let mut at = started;
    let mut cur = classify(&state);
    for e in events.iter().filter(|e| e.ts >= started && e.ts <= now) {
        let Some(agent) = e.agent_id.as_deref() else {
            continue;
        };
        match &e.kind {
            EventKind::RunState { state: s } => {
                state.insert(agent.to_string(), (s.clone(), false));
            }
            EventKind::Shutdown {} => {
                if let Some(x) = state.get_mut(agent) {
                    x.1 = true;
                } else {
                    state.insert(agent.to_string(), (RunState::Running, true));
                }
            }
            _ => continue,
        }
        let next = classify(&state);
        if next != cur {
            if e.ts > at {
                out.push((at, e.ts, cur));
            }
            at = e.ts;
            cur = next;
        }
    }
    if now > at {
        out.push((at, now, cur));
    }
    out
}

/// The main agent's checklist items as (label, start, end), in the order
/// they finished, plus "Getting started" / "Final checks and reply" when
/// those took 30 s or more.
fn checklist_spans(
    events: &[Event],
    main_id: &str,
    started: Timestamp,
    now: Timestamp,
) -> Option<Vec<(String, Timestamp, Timestamp)>> {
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
    if let Some(f) = done.iter().filter_map(|(_, s, d)| s.or(*d)).min() {
        if ms(started, f) >= MIN_PHASE_MS {
            out.push(("Getting started".to_string(), started, f));
        }
    }
    for (label, s, d) in done {
        let start = match s {
            Some(s) if s >= prev || d.is_none() => s,
            _ => prev,
        };
        let end = d.unwrap_or(now);
        out.push((
            if d.is_some() {
                label
            } else {
                format!("{label} (not finished)")
            },
            start.min(end),
            end,
        ));
        prev = prev.max(end);
    }
    if ms(prev, now) >= MIN_PHASE_MS {
        out.push(("Final checks and reply".to_string(), prev, now));
    }
    Some(out)
}

/// Without a checklist: model time and tool time (waits taken out).
fn kind_phases(
    events: &[Event],
    main_id: &str,
    now: Timestamp,
    waits: &[(Timestamp, Timestamp)],
) -> Vec<TimePhase> {
    let mine: Vec<&Event> = events
        .iter()
        .filter(|e| e.agent_id.as_deref() == Some(main_id))
        .collect();
    let mut model = 0u64;
    let mut tools = Vec::new();
    for (i, e) in mine.iter().enumerate() {
        if let EventKind::Assistant {
            tool_calls, usage, ..
        } = &e.kind
        {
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
    }
    let tools_ms = union_ms(tools.clone())
        .saturating_sub(tools.iter().map(|(a, b)| overlap(waits, *a, *b)).sum());
    let mut out = vec![TimePhase {
        label: "Model (thinking and writing)".into(),
        ms: model,
    }];
    if tools_ms > 0 {
        out.push(TimePhase {
            label: "Tools and helpers".into(),
            ms: tools_ms,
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
    fn state(seq: i64, t: i64, agent: &str, s: RunState) -> Event {
        ev(seq, t, agent, EventKind::RunState { state: s })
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
    fn lines(v: &[TimePhase]) -> Vec<(&str, u64)> {
        v.iter().map(|p| (p.label.as_str(), p.ms / 1000)).collect()
    }
    fn queued() -> RunState {
        RunState::WaitingEngine {
            engine: "local".into(),
            reason: "busy".into(),
            queued: true,
        }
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
    fn waits_are_in_the_total_and_taken_out_of_the_phases() {
        use ChecklistStatus::*;
        let events = vec![
            user(1, 0),
            state(2, 1, "m", RunState::Running),
            list(
                3,
                60,
                &[("Build the API", InProgress), ("Write the UI", Pending)],
            ),
            state(4, 300, "m", RunState::WaitingApproval),
            state(5, 420, "m", RunState::Running),
            list(
                6,
                600,
                &[("Build the API", Completed), ("Write the UI", InProgress)],
            ),
            state(7, 650, "m", queued()),
            state(8, 710, "m", RunState::Running),
            list(
                9,
                900,
                &[("Build the API", Completed), ("Write the UI", Completed)],
            ),
        ];
        let Some(EventKind::TimeTaken {
            total_ms,
            waited_ms,
            phases,
            waits,
            ..
        }) = summarize(&events, "m", TimeSummary::Long, at(960))
        else {
            panic!()
        };
        assert_eq!(
            total_ms, 960_000,
            "the total is wall-clock time, waits included"
        );
        assert_eq!(waited_ms, 180_000);
        assert_eq!(
            lines(&waits.unwrap()),
            vec![
                ("Waiting for your approval", 120),
                ("Queued for a busy engine", 60)
            ]
        );
        assert_eq!(
            lines(&phases),
            vec![
                ("Getting started", 60),
                ("Build the API", 420),
                ("Write the UI", 240),
                ("Final checks and reply", 60)
            ]
        );
        let work: u64 = phases.iter().map(|p| p.ms).sum();
        assert_eq!(
            work + waited_ms,
            total_ms,
            "working and waiting add up to the total"
        );
    }

    #[test]
    fn helpers_waits_count_and_a_restart_is_waiting() {
        let call = ToolCall {
            id: "c1".into(),
            name: "delegate".into(),
            arguments: "{}".into(),
        };
        let mut a = ev(
            3,
            10,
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
                elapsed_ms: 10_000,
                ..Default::default()
            });
        }
        let events = vec![
            user(1, 0),
            state(2, 0, "m", RunState::Running),
            a,
            // The main agent waits for its helper, which is queued for 40 s.
            state(4, 10, "h", queued()),
            state(5, 50, "h", RunState::Running),
            // KodoKuru shuts down at 100 s, comes back and is unlocked at 400 s.
            ev(6, 100, "m", EventKind::Shutdown {}),
            ev(7, 100, "h", EventKind::Shutdown {}),
            state(8, 400, "h", RunState::Stopped),
            state(9, 400, "m", RunState::Running),
            ev(
                10,
                450,
                "m",
                EventKind::ToolResult {
                    call_id: "c1".into(),
                    name: "delegate".into(),
                    output: "".into(),
                    is_error: false,
                },
            ),
        ];
        let Some(EventKind::TimeTaken {
            total_ms,
            waited_ms,
            phases,
            waits,
            ..
        }) = summarize(&events, "m", TimeSummary::Always, at(460))
        else {
            panic!()
        };
        assert_eq!(total_ms, 460_000);
        assert_eq!(
            lines(&waits.unwrap()),
            vec![
                ("Queued for a busy engine", 40),
                (
                    "KodoKuru restarting (stopped, then waiting to be unlocked)",
                    300
                )
            ]
        );
        assert_eq!(waited_ms, 340_000);
        assert_eq!(
            lines(&phases),
            vec![
                ("Model (thinking and writing)", 10),
                ("Tools and helpers", 100)
            ]
        );
    }
}
