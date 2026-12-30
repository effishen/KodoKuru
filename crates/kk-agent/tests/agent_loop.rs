//! End-to-end tests of the agent loop against a scripted mock engine.

use axum::{extract::State, routing::post, Json, Router};
use kk_agent::Runtime;
use kk_core::*;
use kk_home::vault::{KdfParams, UnlockedVault};
use kk_home::Home;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
struct Script {
    /// key ("main", "reviewer") -> queued responses
    turns: Arc<Mutex<HashMap<String, VecDeque<Value>>>>,
    /// every request body received, with the key it was routed to
    log: Arc<Mutex<Vec<(String, Value)>>>,
    /// (helper task, start, end) for delegated helper requests
    spans: Arc<Mutex<Vec<(String, Instant, Instant)>>>,
}

fn tool_call(name: &str, args: Value) -> Value {
    tool_calls(&[(name, args)])
}

fn tool_calls(calls: &[(&str, Value)]) -> Value {
    let tc: Vec<Value> = calls
        .iter()
        .map(|(n, a)| json!({"id": format!("call_{}", next_id()), "type": "function", "function": {"name": n, "arguments": a.to_string()}}))
        .collect();
    json!({"choices": [{"message": {"content": "", "tool_calls": tc}, "finish_reason": "tool_calls"}]})
}

/// One round: write a one-step checklist (in progress), then make calls.
fn plan_then(calls: &[(&str, Value)]) -> Value {
    let mut all = vec![(
        "update_checklist",
        json!({"items": [{"content": "Do the work", "status": "in_progress"}]}),
    )];
    all.extend(calls.iter().cloned());
    tool_calls(&all)
}

/// Mark the one-step checklist completed.
fn done_checklist() -> Value {
    tool_call(
        "update_checklist",
        json!({"items": [{"content": "Do the work", "status": "completed"}]}),
    )
}

fn text(t: &str) -> Value {
    json!({"choices": [{"message": {"content": t}, "finish_reason": "stop"}]})
}

fn next_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::SeqCst)
}

fn user_text(msgs: &[Value]) -> String {
    msgs.iter()
        .filter(|m| m["role"] == "user")
        .map(|m| m["content"].as_str().unwrap_or("").to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

async fn handler(State(s): State<Script>, Json(body): Json<Value>) -> Json<Value> {
    let msgs = body["messages"].as_array().unwrap().clone();
    let last = msgs.last().unwrap()["content"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let system = msgs[0]["content"].as_str().unwrap_or("").to_string();
    let users = user_text(&msgs);
    if system.contains("You grade the output") {
        s.log.lock().unwrap().push(("judge".into(), body.clone()));
        return Json(text(r#"{"pass": true, "reason": "fixed correctly"}"#));
    }
    let key = if users.contains("Independently review") {
        "reviewer"
    } else if system.contains("in the KodoKuru workspace \"Research\"") {
        // A second workspace in the same test (references).
        "research"
    } else if system.contains("You are **KodoKuru**") {
        "main"
    } else {
        "helper"
    };
    s.log.lock().unwrap().push((key.to_string(), body.clone()));
    if last.contains("KodoKuru completion check") {
        return Json(text(r#"{"status": "COMPLETE"}"#));
    }
    if key == "helper" {
        // Echo the delegated task after a delay, recording timing.
        let task = users.lines().nth(1).unwrap_or("").to_string();
        let start = Instant::now();
        tokio::time::sleep(Duration::from_millis(400)).await;
        s.spans
            .lock()
            .unwrap()
            .push((task.clone(), start, Instant::now()));
        return Json(text(&format!("Done: {task}")));
    }
    let mut turns = s.turns.lock().unwrap();
    let next = turns
        .get_mut(key)
        .and_then(|q| q.pop_front())
        .unwrap_or_else(|| text("(script exhausted)"));
    Json(dynamic(next, &msgs))
}

/// Scripted responses that depend on what the agent saw: `{"dynamic":
/// "read_saved"}` reads the /outputs file named in the last tool result;
/// `{"dynamic": "recall_req"}` recalls the first verbatim user request.
fn dynamic(v: Value, msgs: &[Value]) -> Value {
    match v["dynamic"].as_str() {
        Some("read_saved") => {
            let last_tool = msgs
                .iter()
                .rev()
                .find(|m| m["role"] == "tool")
                .and_then(|m| m["content"].as_str())
                .unwrap_or("");
            let i = last_tool
                .find("/outputs/")
                .expect("a saved output is mentioned");
            let path: String = last_tool[i..]
                .chars()
                .take_while(|c| !c.is_whitespace() && *c != ')')
                .collect();
            tool_call(
                "read_file",
                json!({"path": path, "offset": 1, "limit": 4000}),
            )
        }
        Some("recall_req") => {
            let first = msgs
                .iter()
                .find(|m| m["role"] == "user")
                .and_then(|m| m["content"].as_str())
                .unwrap_or("");
            let i = first
                .find("[#")
                .expect("verbatim requests carry references");
            let n: String = first[i + 2..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            tool_call("recall", json!({"ref": n.parse::<i64>().unwrap()}))
        }
        _ => v,
    }
}

/// A reply cut off by the output limit, with an unfinished tool call.
fn cut_call(name: &str, partial_args: &str) -> Value {
    json!({"choices": [{"message": {"content": "Writing it now.", "tool_calls": [{"id": format!("call_{}", next_id()), "type": "function", "function": {"name": name, "arguments": partial_args}}]}, "finish_reason": "length"}]})
}

fn cut_text(t: &str) -> Value {
    json!({"choices": [{"message": {"content": t}, "finish_reason": "length"}]})
}

fn results(ws: &kk_agent::Workspace, agent: &str) -> Vec<String> {
    ws.store()
        .agent_events(agent, 0)
        .unwrap()
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::ToolResult { output, .. } => Some(output),
            _ => None,
        })
        .collect()
}

async fn setup(script: Script, max_concurrent: u32) -> (tempfile::TempDir, Arc<Runtime>) {
    setup_cfg(script, &format!("max_concurrent = {max_concurrent}")).await
}

async fn setup_cfg(script: Script, engine_cfg: &str) -> (tempfile::TempDir, Arc<Runtime>) {
    let app = Router::new()
        .route("/v1/chat/completions", post(handler))
        .with_state(script);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

    let d = tempfile::tempdir().unwrap();
    let home = Home::open(&d.path().join("home"), &d.path().join("cache")).unwrap();
    home.save_engines_raw(&format!(
        "default_chat = \"mock\"\n[[engine]]\nid = \"mock\"\nbase_url = \"http://{addr}/v1\"\nmodel = \"m\"\napi_key = \"secret:mock\"\n{engine_cfg}\n"
    ))
    .unwrap();
    let (mut v, _) =
        UnlockedVault::create(&home.vault_path(), "admin", "password123", KdfParams::TEST).unwrap();
    v.set("mock", "sk-test").unwrap();
    let rt = Runtime::new(home).unwrap();
    rt.unlock(v).await;
    (d, rt)
}

fn script(main: Vec<Value>, reviewer: Vec<Value>) -> Script {
    let s = Script::default();
    s.turns
        .lock()
        .unwrap()
        .insert("main".into(), VecDeque::from(main));
    s.turns
        .lock()
        .unwrap()
        .insert("reviewer".into(), VecDeque::from(reviewer));
    s
}

fn finals(ws: &kk_agent::Workspace, agent: &str) -> Vec<String> {
    ws.store()
        .agent_events(agent, 0)
        .unwrap()
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::Assistant {
                content,
                tool_calls,
                cut_off: None,
                ..
            } if tool_calls.is_empty() => Some(content),
            _ => None,
        })
        .collect()
}

fn tool_names(body: &Value) -> Vec<String> {
    body["tools"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|t| t["function"]["name"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default()
}

async fn wait_for(mut f: impl FnMut() -> bool) {
    for _ in 0..300 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for condition");
}

/// For tests of other things: allow changes without a checklist.
fn no_checklist(ws: &kk_agent::Workspace) {
    ws.update_manifest(|m| m.settings.require_checklist = false)
        .unwrap();
}

async fn wait_idle(ws: &kk_agent::Workspace, id: &str, finals_wanted: usize) {
    wait_for(|| finals(ws, id).len() >= finals_wanted && !ws.is_running(id)).await;
}

/// Wait until the run is over, however it ended, and return its state.
async fn wait_settled(ws: &kk_agent::Workspace, id: &str) -> RunState {
    tokio::time::sleep(Duration::from_millis(200)).await;
    wait_for(|| !ws.is_running(id)).await;
    ws.store().run_state(id).unwrap().unwrap_or(RunState::Idle)
}

#[tokio::test]
async fn single_agent_checklist_nudge_and_files() {
    let s = script(
        vec![
            tool_call(
                "update_checklist",
                json!({"items": [
                {"content": "write hello.txt", "status": "in_progress"},
                {"content": "verify it", "status": "pending"}]}),
            ),
            tool_call(
                "write_file",
                json!({"path": "hello.txt", "content": "hi there"}),
            ),
            text("Done."),
            tool_calls(&[
                ("read_file", json!({"path": "hello.txt"})),
                (
                    "update_checklist",
                    json!({"items": [
                    {"content": "write hello.txt", "status": "completed"},
                    {"content": "verify it", "status": "completed"}]}),
                ),
            ]),
            text("hello.txt written and verified."),
        ],
        vec![],
    );
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Test", "general", "").await.unwrap();
    let main = ws.main_agent().unwrap();
    assert_eq!(main.name, "KodoKuru");
    ws.send_user_message("write hello.txt").unwrap();
    wait_idle(&ws, &main.id, 2).await;

    assert_eq!(
        std::fs::read_to_string(ws.files_dir().join("hello.txt")).unwrap(),
        "hi there"
    );
    let events = ws.store().agent_events(&main.id, 0).unwrap();
    assert!(events.iter().any(|e| matches!(&e.kind,
        EventKind::Message { from: Sender::Harness, text, .. } if text.contains("open item"))));
    assert!(events.iter().any(|e| matches!(&e.kind,
        EventKind::ToolResult { name, output, .. } if name == "read_file" && output.contains("1│ hi there"))));
    // The prompt lists skills but doesn't contain their bodies.
    let log = s.log.lock().unwrap();
    let system = log[0].1["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("`debugging`: Use when something fails"));
    assert!(!system.contains("Reproduce first"));
    // Base tools only: no env admin, state or media tools until a skill unlocks them.
    let names = tool_names(&log[0].1);
    assert!(names.contains(&"delegate".to_string()) && names.contains(&"use_skill".to_string()));
    assert!(
        !names.contains(&"env_define".to_string()) && !names.contains(&"state_set".to_string())
    );
}

#[tokio::test]
async fn skills_load_on_demand_and_unlock_tools() {
    let s = script(
        vec![
            tool_call("use_skill", json!({"name": "environments"})),
            tool_call("use_skill", json!({"name": "environments"})),
            text("Ready."),
        ],
        vec![],
    );
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Skills", "general", "").await.unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("set up a vm").unwrap();
    wait_idle(&ws, &main.id, 1).await;

    let results: Vec<String> = ws
        .store()
        .agent_events(&main.id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::ToolResult { output, .. } => Some(output),
            _ => None,
        })
        .collect();
    assert!(
        results[0].contains("Skill `environments` loaded") && results[0].contains("Proposing VMs")
    );
    assert!(results[1].contains("already loaded"));
    let log = s.log.lock().unwrap();
    assert!(!tool_names(&log[0].1).contains(&"env_define".to_string()));
    assert!(
        tool_names(&log[1].1).contains(&"env_define".to_string()),
        "loading the skill unlocks env tools"
    );
    assert!(tool_names(&log[1].1).contains(&"propose_environments".to_string()));
    let usage = ws.store().skill_usage().unwrap();
    assert_eq!(usage[0].0, "environments");
}

#[tokio::test]
async fn delegations_run_in_parallel_and_return_results() {
    let s = script(
        vec![
            tool_calls(&[
                (
                    "delegate",
                    json!({"title": "A", "task": "summarise part A", "read_only": true}),
                ),
                (
                    "delegate",
                    json!({"title": "B", "task": "summarise part B", "read_only": true}),
                ),
            ]),
            tool_calls(&[
                ("delegate", json!({"title": "C", "task": "change part C"})),
                ("delegate", json!({"title": "D", "task": "change part D"})),
            ]),
            text("Combined A and B."),
        ],
        vec![],
    );
    let (_d, rt) = setup(s.clone(), 2).await;
    let ws = rt
        .create_workspace("Parallel", "general", "")
        .await
        .unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("do both parts").unwrap();
    wait_idle(&ws, &main.id, 1).await;

    let results: Vec<(String, String)> = ws
        .store()
        .agent_events(&main.id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::ToolResult { name, output, .. } => Some((name, output)),
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 4);
    assert!(
        results[0].1.contains("Done: summarise part A"),
        "{results:?}"
    );
    assert!(
        results[1].1.contains("Done: summarise part B"),
        "{results:?}"
    );
    assert!(
        results.iter().all(|r| r.1.contains("changed no files")),
        "provenance is reported: {results:?}"
    );
    let helpers: Vec<AgentInfo> = ws
        .agents()
        .unwrap()
        .into_iter()
        .filter(|a| !a.is_main())
        .collect();
    assert_eq!(helpers.len(), 4);
    assert!(helpers
        .iter()
        .all(|h| h.parent.as_deref() == Some(main.id.as_str())));
    assert_eq!(
        helpers.iter().filter(|h| h.read_only).count(),
        2,
        "read-only helpers are enforced read-only"
    );
    // Read-only helpers overlapped in time; helpers that may write did not.
    let spans = s.spans.lock().unwrap();
    assert_eq!(spans.len(), 4);
    let find = |t: &str| spans.iter().find(|x| x.0.contains(t)).unwrap().clone();
    let (a, b, c, d) = (
        find("part A"),
        find("part B"),
        find("part C"),
        find("part D"),
    );
    assert!(
        a.1 < b.2 && b.1 < a.2,
        "read-only helpers did not run concurrently"
    );
    assert!(c.2 <= d.1 || d.2 <= c.1, "writing helpers overlapped");
    // Helpers can't delegate further.
    let log = s.log.lock().unwrap();
    let helper_req = log.iter().find(|(k, _)| k == "helper").unwrap();
    assert!(!tool_names(&helper_req.1).contains(&"delegate".to_string()));
}

#[tokio::test]
async fn reviewer_failure_sends_agent_back_to_work() {
    let s = script(
        vec![
            tool_call(
                "write_file",
                json!({"path": "add.py", "content": "def add(a, b): return a + b"}),
            ),
            text("Implemented add()."),
            tool_call(
                "write_file",
                json!({"path": "test_add.py", "content": "from add import add\nassert add(2, 3) == 5"}),
            ),
            text("Implemented add() with a test."),
        ],
        vec![
            text("Checked add.py.\nVERDICT: FAIL\n- no tests were written"),
            text("Tests exist now.\nVERDICT: PASS"),
        ],
    );
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt
        .create_workspace("Reviewed", "general", "")
        .await
        .unwrap();
    ws.update_manifest(|m| m.settings.verification = Verification::Reviewer)
        .unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("write add() with tests").unwrap();
    wait_idle(&ws, &main.id, 2).await;

    assert_eq!(
        finals(&ws, &main.id).last().unwrap(),
        "Implemented add() with a test."
    );
    let events = ws.store().agent_events(&main.id, 0).unwrap();
    assert!(events.iter().any(|e| matches!(&e.kind,
        EventKind::Message { from: Sender::Harness, text, .. } if text.contains("no tests were written"))));
    let notices: Vec<(String, Option<String>)> = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Notice { level, text, link } if level == "review" => {
                Some((text.clone(), link.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(notices.len(), 2);
    assert!(notices[0].0.contains("FAIL") && notices[1].0.contains("PASS"));
    assert!(
        notices.iter().all(|(_, l)| l.is_some()),
        "review notices link to the reviewer transcript"
    );
    // The reviewer could look and run, but not write.
    let log = s.log.lock().unwrap();
    let review_req = log.iter().find(|(k, _)| k == "reviewer").unwrap();
    let names = tool_names(&review_req.1);
    assert!(names.contains(&"read_file".to_string()));
    assert!(
        !names.contains(&"write_file".to_string()) && !names.contains(&"edit_file".to_string())
    );
    // It got the review skill preloaded, and that counts as using the skill.
    assert!(review_req.1["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("## Skill: review"));
    let usage = ws.store().skill_usage().unwrap();
    assert!(
        usage.iter().any(|(s, n, _)| s == "review" && *n >= 2),
        "{usage:?}"
    );
}

#[tokio::test]
async fn saving_a_skill_waits_for_approval() {
    let s = script(
        vec![
            tool_call("use_skill", json!({"name": "skill-authoring"})),
            tool_call(
                "save_skill",
                json!({
                "name": "release-checklist",
                "description": "Use when preparing a release: version bump, changelog, tag.",
                "body": "1. Bump the version.\n2. Update CHANGELOG.md.\n3. Tag."}),
            ),
            text("Saved the release-checklist skill."),
        ],
        vec![],
    );
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt
        .create_workspace("Skillful", "general", "")
        .await
        .unwrap();
    no_checklist(&ws);
    let main = ws.main_agent().unwrap();
    ws.send_user_message("make a release skill").unwrap();
    wait_for(|| !ws.pending_approvals().is_empty()).await;
    let ap = ws.pending_approvals()[0]["approval_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(ws
        .skills()
        .unwrap()
        .iter()
        .all(|s| s.name != "release-checklist"));
    // This card is not editable: edited arguments are refused, the card stays.
    assert!(ws
        .resolve_approval(&ap, true, "", Some(json!({"name": "other"})))
        .is_err());
    ws.resolve_approval(&ap, true, "", None).unwrap();
    wait_idle(&ws, &main.id, 1).await;
    let saved = ws
        .skills()
        .unwrap()
        .into_iter()
        .find(|s| s.name == "release-checklist")
        .unwrap();
    assert!(saved.body.contains("CHANGELOG"));
}

#[tokio::test]
async fn resume_marks_interrupted_tool_calls() {
    let s = script(vec![text("Checked state; resuming is fine.")], vec![]);
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Resume", "general", "").await.unwrap();
    let main = ws.main_agent().unwrap();
    ws.emit(
        Some(&main.id),
        EventKind::Message {
            to: main.id.clone(),
            from: Sender::User,
            text: "go".into(),
            kind: MessageKind::Chat,
        },
    )
    .unwrap();
    ws.emit(
        Some(&main.id),
        EventKind::Assistant {
            content: String::new(),
            reasoning: None,
            engine: "mock".into(),
            usage: None,
            finish_reason: None,
            cut_off: None,
            tool_calls: vec![ToolCall {
                id: "c9".into(),
                name: "write_file".into(),
                arguments: "{}".into(),
            }],
        },
    )
    .unwrap();
    ws.set_run_state(&main.id, RunState::Running);
    ws.resume().await;
    wait_idle(&ws, &main.id, 1).await;
    let log = s.log.lock().unwrap();
    let tool_msg = log[0].1["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool")
        .unwrap()
        .clone();
    assert!(tool_msg["content"]
        .as_str()
        .unwrap()
        .contains("interrupted"));
}

#[tokio::test]
async fn locked_runtime_does_not_run() {
    // As after a restart: the vault exists but nobody has logged in.
    let s = script(vec![text("hello")], vec![]);
    let (d, rt) = setup(s.clone(), 1).await;
    drop(rt);
    let home = Home::open(&d.path().join("home2"), &d.path().join("cache2")).unwrap();
    std::fs::copy(
        d.path().join("home").join("engines.toml"),
        home.root.join("engines.toml"),
    )
    .unwrap();
    UnlockedVault::create(&home.vault_path(), "admin", "password123", KdfParams::TEST).unwrap();
    let rt = Runtime::new(home).unwrap();
    assert!(rt.is_locked().await);
    let ws = rt.create_workspace("Locked", "general", "").await.unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("hi").unwrap();
    wait_for(|| ws.store().run_state(&main.id).unwrap() == Some(RunState::Locked)).await;
    assert!(s.log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn eval_runner_measures_and_reports() {
    let fix = json!({"path": "calc.py", "old_string": "a - b", "new_string": "a + b"});
    let s = script(
        vec![
            plan_then(&[("edit_file", fix.clone())]),
            done_checklist(),
            text("Fixed."),
            plan_then(&[("edit_file", fix)]),
            done_checklist(),
            text("Fixed again."),
            text("No idea."),
        ],
        vec![],
    );
    let (_d, rt) = setup(s.clone(), 1).await;
    let ev = rt.home.evals_dir();
    std::fs::write(
        ev.join("a-tiny.toml"),
        "id = \"tiny\"\nprompt = \"fix calc\"\nruns = 2\n[files]\n\"calc.py\" = \"def add(a, b): return a - b\"\n\
         [[checks]]\nkind = \"file_contains\"\npath = \"calc.py\"\npattern = \"a \\\\+ b\"\n\
         [[checks]]\nkind = \"judge\"\nrubric = \"add is fixed\"\nfiles = [\"calc.py\"]\n",
    )
    .unwrap();
    std::fs::write(
        ev.join("b-fail.toml"),
        "id = \"tiny-fail\"\nprompt = \"say xyz\"\nruns = 1\n[[checks]]\nkind = \"reply_contains\"\npattern = \"xyz\"\n",
    )
    .unwrap();
    std::fs::write(
        ev.join("c-vm.toml"),
        "id = \"tiny-vm\"\nprompt = \"build it\"\nruns = 1\n[vm]\nname = \"eval\"\nkind = \"lima\"\n\
         [[checks]]\nkind = \"command\"\ncommand = \"true\"\n",
    )
    .unwrap();
    let opts = kk_core::eval::EvalOptions {
        cases: vec!["tiny".into(), "tiny-fail".into(), "tiny-vm".into()],
        ..Default::default()
    };
    let progress = Arc::new(Mutex::new(0u32));
    let p2 = progress.clone();
    let report = kk_agent::evals::run_suite(
        rt.clone(),
        opts,
        tokio_util::sync::CancellationToken::new(),
        move |_| {
            *p2.lock().unwrap() += 1;
        },
    )
    .await
    .unwrap();
    assert_eq!(report.status, "done");
    let tiny = report.cases.iter().find(|c| c.id == "tiny").unwrap();
    assert_eq!(tiny.runs.len(), 2);
    assert_eq!(tiny.pass_rate(), Some(1.0), "{:?}", tiny.runs);
    // The mock server reports no token usage: unknown, not zero.
    assert_eq!(tiny.runs[0].prompt_tokens, None);
    assert!(
        report.limits.contains_key("mock"),
        "effective limits recorded for comparison"
    );
    assert!(tiny.runs[0].llm_calls >= 2 && tiny.runs[0].tool_calls >= 1);
    assert!(tiny.runs[0].checks[1].detail.contains("fixed correctly"));
    let fail = report.cases.iter().find(|c| c.id == "tiny-fail").unwrap();
    assert_eq!(fail.pass_rate(), Some(0.0));
    // No passing VM check here: the VM case is skipped, not failed.
    let vm = report.cases.iter().find(|c| c.id == "tiny-vm").unwrap();
    assert!(
        vm.runs[0]
            .skipped
            .as_deref()
            .unwrap_or("")
            .contains("VM check"),
        "{:?}",
        vm.runs
    );
    assert_eq!(vm.pass_rate(), None);
    assert!(fail.runs[0].checks[0].detail.contains("does not match"));
    assert!(*progress.lock().unwrap() >= 4);
    let saved = kk_agent::evals::list_reports(&rt).unwrap();
    assert_eq!(saved[0].id, report.id);
    // Eval workspaces don't show up among the user's workspaces.
    assert!(rt.workspaces().await.is_empty());
}

/// A stand-in for limactl. Like Lima, it keeps an instance folder in
/// LIMA_HOME with `lima.yaml`, and `ha.pid` and `qemu.pid` (live processes)
/// while the VM runs. It runs `shell` commands locally (except the
/// local_dirs setup, which would need root). It logs its calls in `_config`,
/// which is a link to the VM data in the workspace.
const FAKE_LIMACTL: &str = r#"#!/bin/bash
echo "$*" >> "$LIMA_HOME/_config/calls.log"
inst="$LIMA_HOME/$LIMA_INSTANCE"
halt() { for f in ha.pid qemu.pid; do [ -f "$inst/$f" ] && kill "$(cat "$inst/$f")" 2>/dev/null; rm -f "$inst/$f"; done; }
case "$1" in
  list) ;;
  create) mkdir -p "$inst" && echo "images: []" > "$inst/lima.yaml" ;;
  edit) ;;
  start) for f in ha.pid qemu.pid; do nohup sleep 600 >/dev/null 2>&1 & echo $! > "$inst/$f"; done ;;
  stop) halt ;;
  delete) halt; rm -rf "$inst" ;;
  shell)
    if [[ "$*" == *kodokuru-local* ]]; then exit 0; fi
    while [ "$1" != "--" ]; do shift; done; shift
    exec "$@" ;;
esac
"#;

#[tokio::test]
async fn proposed_vms_are_approved_edited_created_and_used() {
    let s = script(
        vec![
            tool_call("run_command", json!({"command": "echo too-early"})),
            tool_call("use_skill", json!({"name": "environments"})),
            tool_call(
                "propose_environments",
                json!({"environments": [{"name": "dev", "purpose": "Build and test the CLI.", "cpus": 1, "memory": "1GiB", "disk": "20GiB",
                        "provision": "apt-get install -y build-essential", "local_dirs": ["target"]}]}),
            ),
            tool_call("run_command", json!({"command": "echo inside-the-vm"})),
            text("VM ready and working."),
        ],
        vec![],
    );
    let (d, rt) = setup(s.clone(), 1).await;
    // Fake Lima in the managed location in the cache (PATH has none).
    let bin = kk_env::lima::managed_dir(&d.path().join("cache")).join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("limactl"), FAKE_LIMACTL).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(bin.join("limactl"), std::fs::Permissions::from_mode(0o755)).unwrap();

    let ws = rt
        .create_workspace("VMs", "software-dev", "")
        .await
        .unwrap();

    no_checklist(&ws);
    assert!(ws.settings().vm_only, "workspaces are VM-only by default");
    assert!(
        ws.env_recipes().unwrap().is_empty(),
        "templates don't predefine VMs any more"
    );
    let main = ws.main_agent().unwrap();
    ws.send_user_message("build a CLI").unwrap();

    // Wait for the proposal card, then approve it with a change.
    let mut ap = None;
    for _ in 0..100 {
        if let Some(a) = ws.pending_approvals().first() {
            ap = Some(a["approval_id"].as_str().unwrap().to_string());
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let ap = ap.expect("proposal waits for approval");
    let edited = json!({"environments": [{"name": "dev", "purpose": "Build and test the CLI.", "cpus": 1, "memory": "2GiB", "disk": "20GiB",
                        "provision": "apt-get install -y build-essential", "local_dirs": ["target"]}]});
    ws.resolve_approval(&ap, true, "a bit more memory", Some(edited))
        .unwrap();
    wait_idle(&ws, &main.id, 1).await;

    let results: Vec<String> = ws
        .store()
        .agent_events(&main.id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::ToolResult { output, .. } => Some(output),
            _ => None,
        })
        .collect();
    assert!(
        results[0].contains("only inside its VMs") && results[0].contains("propose_environments"),
        "{}",
        results[0]
    );
    assert!(
        results[2].contains("The user edited the arguments") && results[2].contains("2GiB"),
        "{}",
        results[2]
    );
    assert!(results[2].contains("a bit more memory"));
    assert!(
        results[2].contains("`dev`: running") && results[2].contains("only inside these VMs"),
        "{}",
        results[2]
    );
    assert!(
        results[3].contains("inside-the-vm"),
        "command ran in the VM: {}",
        results[3]
    );

    // The recipe is the edited one; the workspace now uses it.
    let r = &ws.env_recipes().unwrap()[0];
    assert_eq!((r.name.as_str(), r.memory.as_str()), ("dev", "2GiB"));
    assert_eq!(ws.settings().default_environment.as_deref(), Some("dev"));
    let calls = std::fs::read_to_string(ws.root().join("envs/dev/lima/_config/calls.log")).unwrap();
    assert!(
        calls.contains("create") && calls.contains("--memory=2"),
        "{calls}"
    );
    assert!(calls.contains("/inputs"), "inputs mounted: {calls}");
    // local_dirs: a symlink into the VM's own disk.
    let link = std::fs::read_link(ws.files_dir().join("target")).unwrap();
    assert_eq!(
        link,
        std::path::PathBuf::from("/var/lib/kodokuru-local/target")
    );
    // Shutdown stops the VM so the folder can be copied.
    rt.shutdown().await;
    let inst = std::fs::read_dir(ws.root().join("envs/dev/lima"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.join("lima.yaml").is_file())
        .expect("the instance folder is in the workspace");
    assert!(!inst.join("ha.pid").exists(), "VM stopped");
}

#[tokio::test]
async fn inputs_are_read_only_and_vm_budget_is_enforced() {
    let s = script(
        vec![
            tool_call("read_file", json!({"path": "/inputs/sample.bin.txt"})),
            tool_call(
                "write_file",
                json!({"path": "/inputs/new.txt", "content": "x"}),
            ),
            tool_call("list_files", json!({"path": "/inputs"})),
            tool_call("use_skill", json!({"name": "environments"})),
            tool_call(
                "propose_environments",
                json!({"environments": [{"name": "huge", "purpose": "Too big.", "cpus": 1, "memory": "4096GiB", "disk": "20GiB"}]}),
            ),
            text("Done."),
        ],
        vec![],
    );
    let (_d, rt) = setup(s, 1).await;
    let ws = rt
        .create_workspace("Inputs", "reverse-engineering", "")
        .await
        .unwrap();
    std::fs::write(ws.inputs_dir().join("sample.bin.txt"), "MAGIC 1234").unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("look at the sample").unwrap();
    wait_idle(&ws, &main.id, 1).await;
    let results: Vec<String> = ws
        .store()
        .agent_events(&main.id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::ToolResult { output, .. } => Some(output),
            _ => None,
        })
        .collect();
    assert!(results[0].contains("MAGIC 1234"), "{}", results[0]);
    assert!(results[1].contains("read-only"), "{}", results[1]);
    assert!(!ws.inputs_dir().join("new.txt").exists());
    assert!(results[2].contains("sample.bin.txt"), "{}", results[2]);
    assert!(
        results[4].contains("this machine has") && ws.pending_approvals().is_empty(),
        "{}",
        results[4]
    );
    assert!(ws.env_recipes().unwrap().is_empty());
}

// ------------------------------------------------ P0 regression tests

#[tokio::test]
async fn cut_off_replies_never_run_partial_tool_calls() {
    let s = script(
        vec![
            cut_call("write_file", "{\"path\": \"big.txt\", \"content\": \"abc"),
            tool_call(
                "write_file",
                json!({"path": "big.txt", "content": "complete"}),
            ),
            text("Done."),
        ],
        vec![],
    );
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Cut", "general", "").await.unwrap();
    no_checklist(&ws);
    ws.update_manifest(|m| m.settings.verification = Verification::Off)
        .unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("write big.txt").unwrap();
    wait_idle(&ws, &main.id, 1).await;
    // The unfinished call was recorded as dropped, not run.
    let ev = ws.store().agent_events(&main.id, 0).unwrap();
    let cut = ev.iter().find_map(|e| match &e.kind {
        EventKind::Assistant {
            cut_off: Some(c),
            tool_calls,
            ..
        } => Some((c.clone(), tool_calls.len())),
        _ => None,
    });
    let (c, ran) = cut.expect("cut-off recorded");
    assert_eq!(
        (c.reason.as_str(), c.dropped_calls.clone(), ran),
        ("length", vec!["write_file".to_string()], 0)
    );
    let r = results(&ws, &main.id);
    assert_eq!(r.len(), 1, "only the complete call ran: {r:?}");
    assert_eq!(
        std::fs::read_to_string(ws.files_dir().join("big.txt")).unwrap(),
        "complete"
    );
    // The model was told, and the run finished normally afterwards.
    let log = s.log.lock().unwrap();
    let second = user_text(log[1].1["messages"].as_array().unwrap());
    assert!(
        second.contains("cut off by the output limit") && second.contains("NOT run"),
        "{second}"
    );
    assert_eq!(finals(&ws, &main.id).last().unwrap(), "Done.");
}

#[tokio::test]
async fn repeated_cut_offs_pause_instead_of_finishing() {
    let s = script(
        vec![
            cut_text("The answer is"),
            cut_text(" still going"),
            text("never reached"),
        ],
        vec![],
    );
    let (_d, rt) = setup(s, 1).await;
    let ws = rt.create_workspace("Cut2", "general", "").await.unwrap();
    ws.update_manifest(|m| m.settings.max_continuations = 1)
        .unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("explain").unwrap();
    let st = wait_settled(&ws, &main.id).await;
    match st {
        RunState::Paused { reason } => assert!(reason.contains("cut off"), "{reason}"),
        other => panic!("expected paused, got {other:?}"),
    }
    assert!(finals(&ws, &main.id).iter().all(|f| f != "never reached"));
}

#[tokio::test]
async fn large_files_and_long_outputs_are_fully_reachable() {
    let s = script(
        vec![
            tool_call(
                "read_file",
                json!({"path": "huge.log", "offset": 60000, "limit": 3}),
            ),
            tool_call("search_text", json!({"pattern": "needle", "path": "."})),
            json!({"dynamic": "read_saved"}),
            text("Done."),
        ],
        vec![],
    );
    let (_d, rt) = setup(s, 1).await;
    let ws = rt.create_workspace("Big", "general", "").await.unwrap();
    ws.update_manifest(|m| {
        m.settings.verification = Verification::Off;
        m.settings.tool_output_limit = 4000;
    })
    .unwrap();
    // ~3.5 MiB: well past the old 2 MiB read limit.
    let mut big = String::new();
    for i in 1..=60010 {
        big.push_str(&format!("line {i:06} {}\n", "x".repeat(50)));
    }
    assert!(big.len() > 3 * 1024 * 1024);
    std::fs::write(ws.files_dir().join("huge.log"), &big).unwrap();
    let mut hay = String::new();
    for i in 0..400 {
        hay.push_str(&format!("needle number {i:03} in a haystack line\n"));
    }
    std::fs::write(ws.files_dir().join("hay.txt"), &hay).unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("look").unwrap();
    wait_idle(&ws, &main.id, 1).await;
    let r = results(&ws, &main.id);
    assert!(
        r[0].contains("60000│ line 060000") && r[0].contains("60002│"),
        "{}",
        &r[0]
    );
    assert!(
        r[0].contains("of 60010") && r[0].contains("next: offset=60003"),
        "{}",
        &r[0]
    );
    assert!(
        r[1].contains("/outputs/") && r[1].len() < 4600,
        "long result capped and saved: {} bytes",
        r[1].len()
    );
    // The saved copy has what the capped result left out.
    let omitted_hit = (0..400)
        .map(|i| format!("needle number {i:03}"))
        .find(|h| !r[1].contains(h.as_str()))
        .expect("something was omitted");
    assert!(r[2].contains(&omitted_hit), "saved output is complete");
}

#[tokio::test]
async fn compaction_keeps_requirements_and_originals() {
    let mut main = Vec::new();
    for i in 0..14 {
        main.push(tool_call(
            "write_file",
            json!({"path": format!("part{i}.txt"), "content": "y".repeat(3000)}),
        ));
    }
    main.push(json!({"dynamic": "recall_req"}));
    main.push(text("Done."));
    let s = script(main, vec![]);
    let (_d, rt) = setup_cfg(
        s.clone(),
        "context_window = 16384\nmax_output_tokens = 1024",
    )
    .await;
    let ws = rt.create_workspace("Compact", "general", "").await.unwrap();
    ws.update_manifest(|m| m.settings.verification = Verification::Off)
        .unwrap();
    let main_agent = ws.main_agent().unwrap();
    ws.send_user_message(
        "REQ-ALPHA: every part file must be exactly 3000 bytes of y. Do not use tabs.",
    )
    .unwrap();
    let st = wait_settled(&ws, &main_agent.id).await;
    if finals(&ws, &main_agent.id).is_empty() {
        for e in ws.store().agent_events(&main_agent.id, 0).unwrap() {
            match &e.kind {
                EventKind::Notice { text, .. } => eprintln!("NOTICE #{}: {text}", e.seq),
                EventKind::Compaction { upto_seq, .. } => {
                    eprintln!("COMPACTION #{} upto {upto_seq}", e.seq)
                }
                EventKind::ContextTrim { elide_upto } => {
                    eprintln!("TRIM #{} upto {elide_upto}", e.seq)
                }
                _ => {}
            }
        }
        panic!("run ended as {st:?}");
    }
    let ev = ws.store().agent_events(&main_agent.id, 0).unwrap();
    assert!(
        ev.iter()
            .any(|e| matches!(e.kind, EventKind::Compaction { .. })),
        "compaction happened"
    );
    let log = s.log.lock().unwrap();
    // The summariser got the transcript with references and the structured prompt.
    let summ = log
        .iter()
        .find(|(_, b)| {
            b["messages"][0]["content"]
                .as_str()
                .unwrap_or("")
                .contains("working memory")
        })
        .expect("summary call");
    let su = summ.1["messages"][1]["content"].as_str().unwrap();
    assert!(su.contains("[#") && su.contains("## Requirements and constraints"));
    assert_eq!(
        summ.1.get("temperature"),
        None,
        "no forced sampling for control calls"
    );
    // After compaction the request still has the user's words verbatim.
    let after = log.iter().rfind(|(k, _)| k == "main").unwrap();
    let first_user = after.1["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "user")
        .unwrap()["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        first_user.contains(
            "REQ-ALPHA: every part file must be exactly 3000 bytes of y. Do not use tabs."
        ),
        "{first_user}"
    );
    // And the original is recallable.
    let r = results(&ws, &main_agent.id);
    assert!(
        r.last().unwrap().contains("REQ-ALPHA") && r.last().unwrap().contains("(message)"),
        "{}",
        r.last().unwrap()
    );
    assert_eq!(finals(&ws, &main_agent.id).last().unwrap(), "Done.");
}

#[tokio::test]
async fn engine_settings_survive_the_agent_loop() {
    let s = script(vec![text("Hello.")], vec![]);
    let (_d, rt) = setup_cfg(
        s.clone(),
        "temperature = 0.6\nreasoning_effort = \"high\"\nmax_output_tokens = 3000\ncontext_window = 65536\n[engine.extra]\ntop_k = 20\nchat_template_kwargs = { enable_thinking = true }",
    )
    .await;
    let ws = rt
        .create_workspace("Fidelity", "general", "")
        .await
        .unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("hi").unwrap();
    wait_idle(&ws, &main.id, 1).await;
    let log = s.log.lock().unwrap();
    let body = &log.iter().find(|(k, _)| k == "main").unwrap().1;
    assert_eq!(body["model"], "m");
    assert!((body["temperature"].as_f64().unwrap() - 0.6).abs() < 1e-6);
    assert_eq!(body["reasoning_effort"], "high");
    assert_eq!(
        body["max_tokens"], 3000,
        "the configured output budget, not a harness cap"
    );
    assert_eq!(body["top_k"], 20);
    assert_eq!(body["chat_template_kwargs"]["enable_thinking"], true);
}

// ------------------------------------------------ P1 regression tests

async fn approve_next(ws: &kk_agent::Workspace, edited: Option<Value>) {
    for _ in 0..200 {
        if let Some(a) = ws.pending_approvals().first() {
            let id = a["approval_id"].as_str().unwrap().to_string();
            ws.resolve_approval(&id, true, "", edited).unwrap();
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no approval requested");
}

#[tokio::test]
async fn plan_first_blocks_changes_until_the_plan_is_approved() {
    let s = script(
        vec![
            tool_call(
                "write_file",
                json!({"path": "a.txt", "content": "too early"}),
            ),
            tool_call("read_file", json!({"path": "notes.txt"})),
            tool_call(
                "submit_plan",
                json!({"plan": "# Plan\n1. write a.txt\n2. verify"}),
            ),
            tool_call(
                "write_file",
                json!({"path": "a.txt", "content": "after approval"}),
            ),
            text("Done."),
            // Second request: blocked again until a new plan.
            tool_call("write_file", json!({"path": "b.txt", "content": "x"})),
            text("Need a plan first."),
        ],
        vec![],
    );
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Plan", "general", "").await.unwrap();
    no_checklist(&ws);
    ws.update_manifest(|m| {
        m.settings.approval_mode = ApprovalMode::PlanFirst;
        m.settings.verification = Verification::Off;
    })
    .unwrap();
    std::fs::write(ws.files_dir().join("notes.txt"), "context").unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("write a.txt").unwrap();
    // The user edits the plan on the card before approving.
    approve_next(
        &ws,
        Some(json!({"plan": "# Plan\n1. write a.txt\n2. verify\n3. edited by the user"})),
    )
    .await;
    wait_idle(&ws, &main.id, 1).await;
    let r = results(&ws, &main.id);
    assert!(
        r[0].contains("not allowed before the user approves your plan"),
        "{}",
        r[0]
    );
    assert!(
        r[1].contains("context"),
        "reading is allowed while planning"
    );
    assert!(
        r[2].contains("approved the plan") && r[2].contains("edited by the user"),
        "{}",
        r[2]
    );
    assert_eq!(
        std::fs::read_to_string(ws.files_dir().join("a.txt")).unwrap(),
        "after approval"
    );
    // The first request's system prompt explained the state; submit_plan was offered.
    let log = s.log.lock().unwrap().clone();
    let first = &log.iter().find(|(k, _)| k == "main").unwrap().1;
    assert!(first["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("## Plan first"));
    assert!(tool_names(first).contains(&"submit_plan".to_string()));

    ws.send_user_message("now write b.txt").unwrap();
    wait_idle(&ws, &main.id, 2).await;
    let r = results(&ws, &main.id);
    assert!(r
        .last()
        .unwrap()
        .contains("not allowed before the user approves your plan"));
    assert!(!ws.files_dir().join("b.txt").exists());
}

#[tokio::test]
async fn reviewers_are_read_only_by_construction() {
    let s = script(vec![], vec![]);
    let (_d, rt) = setup(s, 1).await;
    let ws = rt.create_workspace("RO", "general", "").await.unwrap();
    no_checklist(&ws);
    let main = ws.main_agent().unwrap();
    let reviewer = ws
        .create_helper_with(
            &main,
            "Independent review",
            Some("review".into()),
            None,
            true,
        )
        .unwrap();
    assert!(ws.restriction(&reviewer).unwrap().is_some());
    // Its own helpers inherit it.
    let sub = ws.create_helper(&reviewer, "sub", None, None).unwrap();
    assert!(sub.read_only && ws.restriction(&sub).unwrap().is_some());
    assert!(ws.restriction(&main).unwrap().is_none());
}

fn verifications(ws: &kk_agent::Workspace, agent: &str) -> Vec<(VerificationStatus, String)> {
    ws.store()
        .agent_events(agent, 0)
        .unwrap()
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::Verification { status, detail, .. } => Some((status, detail)),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn verification_never_fails_open() {
    // 1. Reviewer fails twice (the limit): reported as unresolved FAIL.
    let s = script(
        vec![
            tool_call("write_file", json!({"path": "a.txt", "content": "1"})),
            text("Done v1."),
            tool_call("write_file", json!({"path": "a.txt", "content": "2"})),
            text("Done v2."),
        ],
        vec![
            text("VERDICT: FAIL\n- a.txt is wrong"),
            text("VERDICT: FAIL\n- still wrong"),
        ],
    );
    let (_d, rt) = setup(s, 1).await;
    let ws = rt.create_workspace("V1", "general", "").await.unwrap();
    ws.update_manifest(|m| m.settings.verification = Verification::Reviewer)
        .unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("write a.txt").unwrap();
    wait_idle(&ws, &main.id, 2).await;
    let v = verifications(&ws, &main.id);
    assert_eq!(v.len(), 1, "{v:?}");
    assert_eq!(v[0].0, VerificationStatus::Fail);
    assert!(
        v[0].1.contains("not resolved") && v[0].1.contains("still wrong"),
        "{}",
        v[0].1
    );

    // 2. Unclear verdict: INCONCLUSIVE, not a pass.
    let s = script(
        vec![
            tool_call("write_file", json!({"path": "b.txt", "content": "1"})),
            text("Done."),
        ],
        vec![text("Looks reasonable overall.")],
    );
    let (_d2, rt) = setup(s, 1).await;
    let ws = rt.create_workspace("V2", "general", "").await.unwrap();
    ws.update_manifest(|m| m.settings.verification = Verification::Reviewer)
        .unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("write b.txt").unwrap();
    wait_idle(&ws, &main.id, 1).await;
    assert_eq!(
        verifications(&ws, &main.id)[0].0,
        VerificationStatus::Inconclusive
    );

    // 3. Reviewer cannot run (missing skill): UNAVAILABLE.
    let s = script(
        vec![
            tool_call("write_file", json!({"path": "c.txt", "content": "1"})),
            text("Done."),
        ],
        vec![],
    );
    let (_d3, rt) = setup(s, 1).await;
    let ws = rt.create_workspace("V3", "general", "").await.unwrap();
    ws.update_manifest(|m| {
        m.settings.verification = Verification::Reviewer;
        m.settings.reviewer_skill = "no-such-skill".into();
    })
    .unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("write c.txt").unwrap();
    wait_idle(&ws, &main.id, 1).await;
    let v = verifications(&ws, &main.id);
    assert_eq!(v[0].0, VerificationStatus::Unavailable);
    assert!(v[0].1.contains("no-such-skill"));

    // 4. Explicit PASS: the only verified outcome.
    let s = script(
        vec![
            tool_call("write_file", json!({"path": "d.txt", "content": "1"})),
            text("Done."),
        ],
        vec![text("Checked d.txt.\nVERDICT: PASS")],
    );
    let (_d4, rt) = setup(s, 1).await;
    let ws = rt.create_workspace("V4", "general", "").await.unwrap();
    ws.update_manifest(|m| m.settings.verification = Verification::Reviewer)
        .unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("write d.txt").unwrap();
    wait_idle(&ws, &main.id, 1).await;
    assert_eq!(verifications(&ws, &main.id)[0].0, VerificationStatus::Pass);
}

// ------------------------------------------------ P2 regression tests

#[tokio::test]
async fn rewind_restores_files_and_conversation_and_can_be_undone() {
    let s = script(
        vec![
            tool_call(
                "write_file",
                json!({"path": "app.txt", "content": "v2 (bad)"}),
            ),
            text("Changed it."),
            text("Fresh start."),
        ],
        vec![],
    );
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Rewind", "general", "").await.unwrap();
    no_checklist(&ws);
    ws.update_manifest(|m| m.settings.verification = Verification::Off)
        .unwrap();
    std::fs::write(ws.files_dir().join("app.txt"), "v1 (good)").unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("SECRET-WORD-ONE: change app.txt")
        .unwrap();
    wait_idle(&ws, &main.id, 1).await;
    assert_eq!(
        std::fs::read_to_string(ws.files_dir().join("app.txt")).unwrap(),
        "v2 (bad)"
    );
    // An automatic checkpoint was taken before the run.
    let cps = ws.checkpoints().list().unwrap();
    assert_eq!(cps.len(), 1);
    assert!(cps[0].auto && cps[0].label.contains("SECRET-WORD-ONE"));
    // Rewind files and conversation.
    let undo = ws.rewind(&cps[0].id, true).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(ws.files_dir().join("app.txt")).unwrap(),
        "v1 (good)"
    );
    ws.send_user_message("hello again").unwrap();
    wait_idle(&ws, &main.id, 2).await;
    let log = s.log.lock().unwrap().clone();
    let last = &log.iter().rfind(|(k, _)| k == "main").unwrap().1;
    let all = last["messages"].to_string();
    assert!(
        !all.contains("SECRET-WORD-ONE") && !all.contains("v2 (bad)"),
        "rewound conversation is hidden from the agent"
    );
    assert!(all.contains("hello again"));
    // The rewound events are still in the log.
    let ev = ws.store().agent_events(&main.id, 0).unwrap();
    assert!(ev.iter().any(
        |e| matches!(&e.kind, EventKind::Message { text, .. } if text.contains("SECRET-WORD-ONE"))
    ));
    // Undo: back to the state before the rewind.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    ws.rewind(&undo, false).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(ws.files_dir().join("app.txt")).unwrap(),
        "v2 (bad)"
    );
}

#[tokio::test]
async fn editing_a_message_rewinds_to_just_before_it() {
    let s = script(
        vec![
            tool_call("write_file", json!({"path": "app.txt", "content": "first"})),
            text("Wrote first."),
            tool_call(
                "write_file",
                json!({"path": "app.txt", "content": "second (unwanted)"}),
            ),
            text("Wrote second."),
            text("Understood the edit."),
        ],
        vec![],
    );
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Edit", "general", "").await.unwrap();
    no_checklist(&ws);
    ws.update_manifest(|m| m.settings.verification = Verification::Off)
        .unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("write first").unwrap();
    wait_idle(&ws, &main.id, 1).await;
    // Checkpoint times have one-second resolution.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let second = ws
        .send_user_message("SECRET-WORD-TWO: write second")
        .unwrap();
    wait_idle(&ws, &main.id, 2).await;
    assert_eq!(
        std::fs::read_to_string(ws.files_dir().join("app.txt")).unwrap(),
        "second (unwanted)"
    );
    // Only the user's own messages can be rewound to.
    let reply = ws
        .store()
        .agent_events(&main.id, 0)
        .unwrap()
        .into_iter()
        .rfind(|e| matches!(e.kind, EventKind::Assistant { .. }))
        .unwrap();
    assert!(ws.rewind_to_message(reply.seq).await.is_err());
    // Edit the second message: the files go back to after the first.
    assert!(ws.rewind_to_message(second.seq).await.unwrap());
    assert_eq!(
        std::fs::read_to_string(ws.files_dir().join("app.txt")).unwrap(),
        "first"
    );
    ws.send_user_message("an edited second request").unwrap();
    wait_idle(&ws, &main.id, 3).await;
    let log = s.log.lock().unwrap().clone();
    let last = &log.iter().rfind(|(k, _)| k == "main").unwrap().1;
    let all = last["messages"].to_string();
    assert!(
        !all.contains("SECRET-WORD-TWO") && !all.contains("second (unwanted)"),
        "the removed part is gone for the agent"
    );
    assert!(all.contains("write first") && all.contains("an edited second request"));
    // No undo point was made.
    assert!(!ws
        .checkpoints()
        .list()
        .unwrap()
        .iter()
        .any(|c| c.label.starts_with("Before rewinding")));
}

#[tokio::test]
async fn time_summary_follows_the_setting() {
    let s = script(vec![text("Quick answer."), text("Another one.")], vec![]);
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Timing", "general", "").await.unwrap();
    ws.update_manifest(|m| m.settings.verification = Verification::Off)
        .unwrap();
    let main = ws.main_agent().unwrap();
    let timed = |ws: &kk_agent::Workspace| {
        ws.store()
            .agent_events(&main.id, 0)
            .unwrap()
            .into_iter()
            .filter(|e| matches!(e.kind, EventKind::TimeTaken { .. }))
            .count()
    };
    // A short, simple run gets none by default.
    ws.send_user_message("hi").unwrap();
    wait_idle(&ws, &main.id, 1).await;
    assert_eq!(timed(&ws), 0);
    // "Always" adds one under the final reply.
    ws.update_manifest(|m| m.settings.time_summary = TimeSummary::Always)
        .unwrap();
    ws.send_user_message("again").unwrap();
    wait_idle(&ws, &main.id, 2).await;
    wait_for(|| timed(&ws) == 1).await;
    let ev = ws.store().agent_events(&main.id, 0).unwrap();
    let last = ev
        .iter()
        .rfind(|e| matches!(e.kind, EventKind::TimeTaken { .. }))
        .unwrap();
    let reply = ev
        .iter()
        .rfind(|e| matches!(e.kind, EventKind::Assistant { .. }))
        .unwrap();
    assert!(last.seq > reply.seq);
}

#[tokio::test]
async fn attach_file_puts_a_result_in_the_conversation() {
    let s = script(
        vec![
            tool_call(
                "write_file",
                json!({"path": "out/report.md", "content": "# Report"}),
            ),
            tool_call(
                "attach_file",
                json!({"path": "/workspace/out/report.md", "caption": "The report"}),
            ),
            tool_call("attach_file", json!({"path": "/inputs/x.txt"})),
            tool_call("attach_file", json!({"path": "nope.txt"})),
            text("Done, report attached."),
        ],
        vec![],
    );
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Attach", "general", "").await.unwrap();
    no_checklist(&ws);
    ws.update_manifest(|m| m.settings.verification = Verification::Off)
        .unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("write and attach a report").unwrap();
    wait_idle(&ws, &main.id, 1).await;
    // The first request has delivery guidance before any skill is loaded.
    let log = s.log.lock().unwrap().clone();
    let first = &log[0].1;
    let instructions = first["messages"][0]["content"].as_str().unwrap();
    assert!(instructions.contains("## Downloads"));
    assert!(instructions.contains("call `attach_file`"));
    assert!(instructions.contains("below it automatically"));
    assert!(tool_names(first).contains(&"attach_file".to_string()));
    let ev = ws.store().agent_events(&main.id, 0).unwrap();
    let att: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Attachment {
                root,
                path,
                caption,
                is_dir,
                size,
            } => Some((root.clone(), path.clone(), caption.clone(), *is_dir, *size)),
            _ => None,
        })
        .collect();
    assert_eq!(
        att,
        vec![(
            "files".to_string(),
            "out/report.md".to_string(),
            "The report".to_string(),
            false,
            8
        )]
    );
    let errors: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::ToolResult {
                name,
                output,
                is_error: true,
                ..
            } if name == "attach_file" => Some(output.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[0].contains("can't be attached") && errors[1].contains("no such file"));
}

#[tokio::test]
async fn the_workspace_thinking_level_reaches_the_model() {
    let s = script(vec![text("Thought hard.")], vec![]);
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Think", "general", "").await.unwrap();
    ws.update_manifest(|m| {
        m.settings.verification = Verification::Off;
        m.settings.thinking = Some("high".into());
    })
    .unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("think about it").unwrap();
    wait_idle(&ws, &main.id, 1).await;
    let call = ws
        .store()
        .agent_events(&main.id, 0)
        .unwrap()
        .into_iter()
        .find_map(|e| match e.kind {
            EventKind::LlmCall {
                reasoning_effort, ..
            } => Some(reasoning_effort),
            _ => None,
        })
        .unwrap();
    assert_eq!(call.as_deref(), Some("high"));
}

#[tokio::test]
async fn ledger_survives_compaction_and_reaches_reviewers() {
    let s = script(
        vec![
            tool_call(
                "ledger_record",
                json!({"kind": "requirement", "title": "Output must be UTF-8 without BOM", "detail": "Stated by the user."}),
            ),
            tool_call(
                "ledger_record",
                json!({"kind": "regression_test", "title": "CLI prints help", "command": "./cli --help", "expect": "exit 0, shows usage"}),
            ),
            tool_call("ledger_search", json!({"query": "utf-8"})),
            tool_call("write_file", json!({"path": "x.txt", "content": "ok"})),
            text("Done."),
        ],
        vec![text("Checked.\nVERDICT: PASS")],
    );
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Ledger", "general", "").await.unwrap();
    ws.update_manifest(|m| m.settings.verification = Verification::Reviewer)
        .unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("write x.txt; output must be utf-8")
        .unwrap();
    wait_idle(&ws, &main.id, 1).await;
    let l = ws.store().ledger().unwrap();
    assert_eq!(
        l.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        vec!["R1", "T1"]
    );
    let r = results(&ws, &main.id);
    assert!(r[2].contains("[R1]") && r[2].contains("UTF-8"), "{}", r[2]);
    let log = s.log.lock().unwrap().clone();
    // Later requests carry the ledger in the system prompt; the reviewer gets it with the test command.
    let last_main = &log.iter().rfind(|(k, _)| k == "main").unwrap().1;
    assert!(last_main["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("[R1] Requirement: Output must be UTF-8 without BOM"));
    let rev = &log.iter().find(|(k, _)| k == "reviewer").unwrap().1;
    let task = user_text(rev["messages"].as_array().unwrap());
    assert!(
        task.contains("[T1]") && task.contains("./cli --help"),
        "{task}"
    );
    assert!(tool_names(rev).contains(&"ledger_search".to_string()));
}

#[tokio::test]
async fn a_stuck_agent_is_warned_then_paused_but_progress_is_not_limited() {
    // The same call with the same result, again and again.
    let same = || tool_call("list_files", json!({"path": "/inputs"}));
    let s = script((0..8).map(|_| same()).collect(), vec![]);
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Stuck", "general", "").await.unwrap();
    assert_eq!(
        ws.manifest().settings.max_steps_per_run,
        0,
        "no limit by default"
    );
    let main = ws.main_agent().unwrap();
    ws.send_user_message("look").unwrap();
    match wait_settled(&ws, &main.id).await {
        RunState::Paused { reason } => {
            assert!(reason.contains("same tool calls 6 times"), "{reason}")
        }
        other => panic!("expected paused, got {other:?}"),
    }
    {
        let log = s.log.lock().unwrap();
        assert_eq!(log.len(), 6, "paused after the sixth round");
        let fourth = user_text(log[3].1["messages"].as_array().unwrap());
        assert!(fourth.contains("same tool calls 3 times"), "{fourth}");
    }

    // Different calls (progress) run on, with no step limit.
    let mut steps: Vec<Value> = (0..8)
        .map(|i| {
            tool_call(
                "write_file",
                json!({"path": "/workspace/n.txt", "content": format!("{i}")}),
            )
        })
        .collect();
    steps.push(text("Done."));
    let s = script(steps, vec![]);
    let (_d, rt) = setup(s, 1).await;
    let ws = rt.create_workspace("Busy", "general", "").await.unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("count").unwrap();
    wait_idle(&ws, &main.id, 1).await;
    assert_eq!(finals(&ws, &main.id).last().unwrap(), "Done.");
}

#[tokio::test]
async fn changes_need_a_checklist_step_in_progress() {
    let s = script(
        vec![
            // Reading is allowed without a checklist; writing is not.
            tool_calls(&[
                ("list_files", json!({"path": "/workspace"})),
                ("write_file", json!({"path": "a.txt", "content": "1"})),
            ]),
            plan_then(&[("write_file", json!({"path": "a.txt", "content": "2"}))]),
            done_checklist(),
            // All steps are completed: a new change needs a new step.
            tool_call("write_file", json!({"path": "b.txt", "content": "3"})),
            text("Done."),
        ],
        vec![],
    );
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("List", "general", "").await.unwrap();
    assert!(ws.settings().require_checklist, "on by default");
    let main = ws.main_agent().unwrap();
    ws.send_user_message("write it").unwrap();
    wait_idle(&ws, &main.id, 1).await;
    let results: Vec<(String, bool)> = ws
        .store()
        .agent_events(&main.id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::ToolResult {
                name,
                output,
                is_error,
                ..
            } if name == "write_file" => Some((output, is_error)),
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 3);
    assert!(
        results[0].1 && results[0].0.contains("update_checklist"),
        "{:?}",
        results[0]
    );
    assert!(!results[1].1, "{:?}", results[1]);
    assert!(
        results[2].1,
        "a completed checklist does not allow new changes"
    );
    assert_eq!(
        std::fs::read_to_string(ws.files_dir().join("a.txt")).unwrap(),
        "2"
    );
    assert!(!ws.files_dir().join("b.txt").exists());
}

#[tokio::test]
async fn a_workspace_reads_another_and_asks_its_agent() {
    let s = script(
        vec![
            // Dev: look at the research, try to change it, then ask.
            tool_calls(&[
                ("ref_info", json!({"name": "research"})),
                (
                    "read_file",
                    json!({"path": "/refs/research/files/notes/findings.md"}),
                ),
                ("ref_search", json!({"name": "research", "query": "0x40"})),
                ("list_files", json!({"path": "/refs"})),
                (
                    "write_file",
                    json!({"path": "/refs/research/files/x.txt", "content": "no"}),
                ),
            ]),
            tool_call(
                "ref_ask",
                json!({"name": "research", "question": "Is the offset 0x40 absolute?"}),
            ),
            text("I asked Research."),
            // Woken by the answer.
            text("The offset is absolute, so I use it as is."),
            // Second request from the user: there is new research.
            text("Noted."),
        ],
        vec![],
    );
    s.turns.lock().unwrap().insert(
        "research".into(),
        VecDeque::from(vec![
            plan_then(&[(
                "write_file",
                json!({"path": "notes/findings.md", "content": "The config block is at offset 0x40. Key: hunter22secret"}),
            )]),
            done_checklist(),
            text("Found it: the config block is at 0x40."),
            // The question from Dev.
            text("Yes: 0x40 is absolute, from the start of the image."),
            // More research later.
            text("Also: the checksum is CRC32."),
        ]),
    );
    let (_d, rt) = setup(s.clone(), 4).await;
    let research = rt
        .create_workspace("Research", "general", "")
        .await
        .unwrap();
    let dev = rt.create_workspace("Dev", "general", "").await.unwrap();
    let r_main = research.main_agent().unwrap();
    let d_main = dev.main_agent().unwrap();

    research.send_user_message("Find the config block").unwrap();
    wait_idle(&research, &r_main.id, 1).await;

    dev.update_manifest(|m| {
        m.references.push(WorkspaceRef {
            workspace: research.id().to_string(),
            name: "research".into(),
            role: "the RE researcher".into(),
            seen: 0,
        })
    })
    .unwrap();
    dev.refresh_refs().await;
    assert!(research
        .readers()
        .await
        .iter()
        .any(|(id, _)| id == dev.id()));

    dev.send_user_message("Build the parser").unwrap();
    // Dev's first reply, then Research answers, then Dev continues.
    wait_for(|| finals(&dev, &d_main.id).len() >= 2 && !dev.is_running(&d_main.id)).await;
    wait_for(|| finals(&research, &r_main.id).len() >= 2).await;

    let results: Vec<(String, String, bool)> = dev
        .store()
        .agent_events(&d_main.id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::ToolResult {
                name,
                output,
                is_error,
                ..
            } => Some((name, output, is_error)),
            _ => None,
        })
        .collect();
    let get = |n: &str| results.iter().find(|r| r.0 == n).unwrap();
    let info = &get("ref_info").1;
    assert!(
        info.contains("This is its work, not yours") && info.contains("the RE researcher"),
        "{info}"
    );
    assert!(
        info.contains("Found it: the config block is at 0x40"),
        "{info}"
    );
    let read = &get("read_file").1;
    assert!(
        read.contains("[From the referenced workspace \"Research\"")
            && read.contains("offset 0x40"),
        "{read}"
    );
    assert!(get("ref_search").1.contains("0x40"));
    assert!(get("list_files").1.contains("/refs/research/"));
    let w = get("write_file");
    assert!(w.2 && w.1.contains("read-only"), "{w:?}");
    assert!(!research.files_dir().join("x.txt").exists());
    assert!(!get("ref_ask").2, "{:?}", get("ref_ask"));

    // The prompt names the reference; the first run got the notice.
    {
        let log = s.log.lock().unwrap();
        let first_dev = log
            .iter()
            .find(|(k, b)| {
                k == "main"
                    && user_text(b["messages"].as_array().unwrap()).contains("Build the parser")
            })
            .unwrap();
        let sys = first_dev.1["messages"][0]["content"].as_str().unwrap();
        assert!(
            sys.contains("## Referenced workspaces") && sys.contains("`research`"),
            "{sys}"
        );
        let users = user_text(first_dev.1["messages"].as_array().unwrap());
        assert!(
            users.contains("You can now read the workspace \"Research\""),
            "{users}"
        );
        // Research saw the question, labelled.
        let q = log
            .iter()
            .find(|(k, b)| {
                k == "research"
                    && user_text(b["messages"].as_array().unwrap())
                        .contains("Is the offset 0x40 absolute?")
            })
            .unwrap();
        let qt = user_text(q.1["messages"].as_array().unwrap());
        assert!(
            qt.contains("[Question from the agent of the workspace \"Dev\""),
            "{qt}"
        );
        // The run that the answer started got no notice about its own question.
        let woke = log
            .iter()
            .find(|(k, b)| {
                k == "main" && user_text(b["messages"].as_array().unwrap()).contains("[Answer from")
            })
            .unwrap();
        let wt = user_text(woke.1["messages"].as_array().unwrap());
        assert!(!wt.contains("New in the workspace"), "{wt}");
    }
    // Dev got the answer as a message from Research, which woke it.
    let answer = dev
        .store()
        .agent_events(&d_main.id, 0)
        .unwrap()
        .into_iter()
        .find_map(|e| match e.kind {
            EventKind::Message {
                from:
                    Sender::Workspace {
                        name, answer: true, ..
                    },
                text,
                ..
            } => Some((name, text)),
            _ => None,
        })
        .expect("the answer arrived");
    assert_eq!(answer.0, "Research");
    assert!(
        answer.1.contains("0x40 is absolute") && answer.1.contains("> Is the offset"),
        "{}",
        answer.1
    );
    assert_eq!(
        finals(&dev, &d_main.id)[1],
        "The offset is absolute, so I use it as is."
    );

    // More research; Dev's next run gets a short notice of what is new.
    research.send_user_message("Check the checksum").unwrap();
    wait_for(|| finals(&research, &r_main.id).len() >= 3 && !research.is_running(&r_main.id)).await;
    dev.send_user_message("Anything new?").unwrap();
    wait_for(|| finals(&dev, &d_main.id).len() >= 3 && !dev.is_running(&d_main.id)).await;
    let log = s.log.lock().unwrap();
    let last_dev = log.iter().rev().find(|(k, _)| k == "main").unwrap();
    let users = user_text(last_dev.1["messages"].as_array().unwrap());
    assert!(
        users.contains("New in the workspace \"Research\""),
        "{users}"
    );
    assert!(
        users.contains("1 message from its user") && users.contains("the checksum is CRC32"),
        "{users}"
    );
    assert!(
        !users.contains("question from another workspace"),
        "{users}"
    );
}

#[tokio::test]
async fn reading_rules_and_no_questions_back() {
    let (_d, rt) = setup(script(vec![], vec![]), 1).await;
    let a = rt.create_workspace("A", "general", "").await.unwrap();
    let b = rt.create_workspace("B", "general", "").await.unwrap();
    // Admin-owned (no owner): may read any other workspace, never itself.
    assert!(b.may_read(&a) && !b.may_read(&b));

    // A question to B is in B's current request: B cannot ask back.
    let main = b.main_agent().unwrap();
    b.emit(
        Some(&main.id),
        EventKind::Message {
            to: main.id.clone(),
            from: Sender::Workspace {
                id: a.id().into(),
                name: "A".into(),
                answer: false,
            },
            text: "What is X?".into(),
            kind: MessageKind::Chat,
        },
    )
    .unwrap();
    let why = kk_agent::refs::ask_blocked(&b, &main.id).unwrap().unwrap();
    assert!(why.contains("no questions back"), "{why}");
    // An answer is not a question: it does not block.
    let main_a = a.main_agent().unwrap();
    a.emit(
        Some(&main_a.id),
        EventKind::Message {
            to: main_a.id.clone(),
            from: Sender::Workspace {
                id: b.id().into(),
                name: "B".into(),
                answer: true,
            },
            text: "X is 1.".into(),
            kind: MessageKind::Chat,
        },
    )
    .unwrap();
    assert!(kk_agent::refs::ask_blocked(&a, &main_a.id)
        .unwrap()
        .is_none());
}
