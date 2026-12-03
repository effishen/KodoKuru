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

fn text(t: &str) -> Value {
    json!({"choices": [{"message": {"content": t}, "finish_reason": "stop"}]})
}

fn next_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::SeqCst)
}

fn user_text(msgs: &[Value]) -> String {
    msgs.iter().filter(|m| m["role"] == "user").map(|m| m["content"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>().join("\n")
}

async fn handler(State(s): State<Script>, Json(body): Json<Value>) -> Json<Value> {
    let msgs = body["messages"].as_array().unwrap().clone();
    let last = msgs.last().unwrap()["content"].as_str().unwrap_or("").to_string();
    let system = msgs[0]["content"].as_str().unwrap_or("").to_string();
    let users = user_text(&msgs);
    if system.contains("You grade the output") {
        s.log.lock().unwrap().push(("judge".into(), body.clone()));
        return Json(text(r#"{"pass": true, "reason": "fixed correctly"}"#));
    }
    let key = if users.contains("Independently review") {
        "reviewer"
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
        s.spans.lock().unwrap().push((task.clone(), start, Instant::now()));
        return Json(text(&format!("Done: {task}")));
    }
    let mut turns = s.turns.lock().unwrap();
    Json(turns.get_mut(key).and_then(|q| q.pop_front()).unwrap_or_else(|| text("(script exhausted)")))
}

async fn setup(script: Script, max_concurrent: u32) -> (tempfile::TempDir, Arc<Runtime>) {
    let app = Router::new().route("/v1/chat/completions", post(handler)).with_state(script);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

    let d = tempfile::tempdir().unwrap();
    let home = Home::open(&d.path().join("home"), &d.path().join("cache")).unwrap();
    home.save_engines_raw(&format!(
        "default_chat = \"mock\"\n[[engine]]\nid = \"mock\"\nbase_url = \"http://{addr}/v1\"\nmodel = \"m\"\napi_key = \"secret:mock\"\nmax_concurrent = {max_concurrent}\n"
    ))
    .unwrap();
    let (mut v, _) = UnlockedVault::create(&home.vault_path(), "password123", KdfParams::TEST).unwrap();
    v.set("mock", "sk-test").unwrap();
    let rt = Runtime::new(home).unwrap();
    rt.unlock(v).await;
    (d, rt)
}

fn script(main: Vec<Value>, reviewer: Vec<Value>) -> Script {
    let s = Script::default();
    s.turns.lock().unwrap().insert("main".into(), VecDeque::from(main));
    s.turns.lock().unwrap().insert("reviewer".into(), VecDeque::from(reviewer));
    s
}

fn finals(ws: &kk_agent::Workspace, agent: &str) -> Vec<String> {
    ws.store()
        .agent_events(agent, 0)
        .unwrap()
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::Assistant { content, tool_calls, .. } if tool_calls.is_empty() => Some(content),
            _ => None,
        })
        .collect()
}

fn tool_names(body: &Value) -> Vec<String> {
    body["tools"].as_array().map(|a| a.iter().map(|t| t["function"]["name"].as_str().unwrap().to_string()).collect()).unwrap_or_default()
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

async fn wait_idle(ws: &kk_agent::Workspace, id: &str, finals_wanted: usize) {
    wait_for(|| finals(ws, id).len() >= finals_wanted && !ws.is_running(id)).await;
}

#[tokio::test]
async fn single_agent_checklist_nudge_and_files() {
    let s = script(
        vec![
            tool_call("update_checklist", json!({"items": [
                {"content": "write hello.txt", "status": "in_progress"},
                {"content": "verify it", "status": "pending"}]})),
            tool_call("write_file", json!({"path": "hello.txt", "content": "hi there"})),
            text("Done."),
            tool_calls(&[
                ("read_file", json!({"path": "hello.txt"})),
                ("update_checklist", json!({"items": [
                    {"content": "write hello.txt", "status": "completed"},
                    {"content": "verify it", "status": "completed"}]})),
            ]),
            text("hello.txt written and verified."),
        ],
        vec![],
    );
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Test", "general").await.unwrap();
    let main = ws.main_agent().unwrap();
    assert_eq!(main.name, "KodoKuru");
    ws.send_user_message("write hello.txt").unwrap();
    wait_idle(&ws, &main.id, 2).await;

    assert_eq!(std::fs::read_to_string(ws.files_dir().join("hello.txt")).unwrap(), "hi there");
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
    assert!(!names.contains(&"env_define".to_string()) && !names.contains(&"state_set".to_string()));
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
    let ws = rt.create_workspace("Skills", "general").await.unwrap();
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
    assert!(results[0].contains("Skill `environments` loaded") && results[0].contains("Proposing VMs"));
    assert!(results[1].contains("already loaded"));
    let log = s.log.lock().unwrap();
    assert!(!tool_names(&log[0].1).contains(&"env_define".to_string()));
    assert!(tool_names(&log[1].1).contains(&"env_define".to_string()), "loading the skill unlocks env tools");
    assert!(tool_names(&log[1].1).contains(&"propose_environments".to_string()));
    let usage = ws.store().skill_usage().unwrap();
    assert_eq!(usage[0].0, "environments");
}

#[tokio::test]
async fn delegations_run_in_parallel_and_return_results() {
    let s = script(
        vec![
            tool_calls(&[
                ("delegate", json!({"title": "A", "task": "summarise part A"})),
                ("delegate", json!({"title": "B", "task": "summarise part B"})),
            ]),
            text("Combined A and B."),
        ],
        vec![],
    );
    let (_d, rt) = setup(s.clone(), 2).await;
    let ws = rt.create_workspace("Parallel", "general").await.unwrap();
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
    assert_eq!(results.len(), 2);
    assert!(results[0].1.contains("Done: summarise part A"), "{results:?}");
    assert!(results[1].1.contains("Done: summarise part B"), "{results:?}");
    let helpers: Vec<AgentInfo> = ws.agents().unwrap().into_iter().filter(|a| !a.is_main()).collect();
    assert_eq!(helpers.len(), 2);
    assert!(helpers.iter().all(|h| h.parent.as_deref() == Some(main.id.as_str())));
    // The helpers overlapped in time.
    let spans = s.spans.lock().unwrap();
    assert_eq!(spans.len(), 2);
    let (a, b) = (&spans[0], &spans[1]);
    assert!(a.1 < b.2 && b.1 < a.2, "helpers did not run concurrently");
    // Helpers can't delegate further.
    let log = s.log.lock().unwrap();
    let helper_req = log.iter().find(|(k, _)| k == "helper").unwrap();
    assert!(!tool_names(&helper_req.1).contains(&"delegate".to_string()));
}

#[tokio::test]
async fn reviewer_failure_sends_agent_back_to_work() {
    let s = script(
        vec![
            tool_call("write_file", json!({"path": "add.py", "content": "def add(a, b): return a + b"})),
            text("Implemented add()."),
            tool_call("write_file", json!({"path": "test_add.py", "content": "from add import add\nassert add(2, 3) == 5"})),
            text("Implemented add() with a test."),
        ],
        vec![text("Checked add.py.\nVERDICT: FAIL\n- no tests were written"), text("Tests exist now.\nVERDICT: PASS")],
    );
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Reviewed", "general").await.unwrap();
    ws.update_manifest(|m| m.settings.verification = Verification::Reviewer).unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("write add() with tests").unwrap();
    wait_idle(&ws, &main.id, 2).await;

    assert_eq!(finals(&ws, &main.id).last().unwrap(), "Implemented add() with a test.");
    let events = ws.store().agent_events(&main.id, 0).unwrap();
    assert!(events.iter().any(|e| matches!(&e.kind,
        EventKind::Message { from: Sender::Harness, text, .. } if text.contains("no tests were written"))));
    let notices: Vec<(String, Option<String>)> = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Notice { level, text, link } if level == "review" => Some((text.clone(), link.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(notices.len(), 2);
    assert!(notices[0].0.contains("FAIL") && notices[1].0.contains("PASS"));
    assert!(notices.iter().all(|(_, l)| l.is_some()), "review notices link to the reviewer transcript");
    // The reviewer could look and run, but not write.
    let log = s.log.lock().unwrap();
    let review_req = log.iter().find(|(k, _)| k == "reviewer").unwrap();
    let names = tool_names(&review_req.1);
    assert!(names.contains(&"read_file".to_string()));
    assert!(!names.contains(&"write_file".to_string()) && !names.contains(&"edit_file".to_string()));
    // It got the review skill preloaded, and that counts as using the skill.
    assert!(review_req.1["messages"][0]["content"].as_str().unwrap().contains("## Skill: review"));
    let usage = ws.store().skill_usage().unwrap();
    assert!(usage.iter().any(|(s, n, _)| s == "review" && *n >= 2), "{usage:?}");
}

#[tokio::test]
async fn saving_a_skill_waits_for_approval() {
    let s = script(
        vec![
            tool_call("use_skill", json!({"name": "skill-authoring"})),
            tool_call("save_skill", json!({
                "name": "release-checklist",
                "description": "Use when preparing a release: version bump, changelog, tag.",
                "body": "1. Bump the version.\n2. Update CHANGELOG.md.\n3. Tag."})),
            text("Saved the release-checklist skill."),
        ],
        vec![],
    );
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Skillful", "general").await.unwrap();
    let main = ws.main_agent().unwrap();
    ws.send_user_message("make a release skill").unwrap();
    wait_for(|| !ws.pending_approvals().is_empty()).await;
    let ap = ws.pending_approvals()[0]["approval_id"].as_str().unwrap().to_string();
    assert!(ws.skills().unwrap().iter().all(|s| s.name != "release-checklist"));
    // This card is not editable: edited arguments are refused, the card stays.
    assert!(ws.resolve_approval(&ap, true, "", Some(json!({"name": "other"}))).is_err());
    ws.resolve_approval(&ap, true, "", None).unwrap();
    wait_idle(&ws, &main.id, 1).await;
    let saved = ws.skills().unwrap().into_iter().find(|s| s.name == "release-checklist").unwrap();
    assert!(saved.body.contains("CHANGELOG"));
}

#[tokio::test]
async fn resume_marks_interrupted_tool_calls() {
    let s = script(vec![text("Checked state; resuming is fine.")], vec![]);
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Resume", "general").await.unwrap();
    let main = ws.main_agent().unwrap();
    ws.emit(Some(&main.id), EventKind::Message { to: main.id.clone(), from: Sender::User, text: "go".into(), kind: MessageKind::Chat }).unwrap();
    ws.emit(Some(&main.id), EventKind::Assistant {
        content: String::new(), reasoning: None, engine: "mock".into(), usage: None,
        tool_calls: vec![ToolCall { id: "c9".into(), name: "write_file".into(), arguments: "{}".into() }],
    }).unwrap();
    ws.set_run_state(&main.id, RunState::Running);
    ws.resume().await;
    wait_idle(&ws, &main.id, 1).await;
    let log = s.log.lock().unwrap();
    let tool_msg = log[0].1["messages"].as_array().unwrap().iter().find(|m| m["role"] == "tool").unwrap().clone();
    assert!(tool_msg["content"].as_str().unwrap().contains("interrupted"));
}

#[tokio::test]
async fn locked_runtime_does_not_run() {
    let s = script(vec![text("hello")], vec![]);
    let (_d, rt) = setup(s.clone(), 1).await;
    let ws = rt.create_workspace("Locked", "general").await.unwrap();
    let main = ws.main_agent().unwrap();
    rt.lock().await;
    ws.send_user_message("hi").unwrap();
    wait_for(|| ws.store().run_state(&main.id).unwrap() == Some(RunState::Locked)).await;
    assert!(s.log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn eval_runner_measures_and_reports() {
    let s = script(
        vec![
            tool_call("edit_file", json!({"path": "calc.py", "old_string": "a - b", "new_string": "a + b"})),
            text("Fixed."),
            tool_call("edit_file", json!({"path": "calc.py", "old_string": "a - b", "new_string": "a + b"})),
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
    let opts = kk_core::eval::EvalOptions { cases: vec!["tiny".into(), "tiny-fail".into()], ..Default::default() };
    let progress = Arc::new(Mutex::new(0u32));
    let p2 = progress.clone();
    let report = kk_agent::evals::run_suite(rt.clone(), opts, tokio_util::sync::CancellationToken::new(), move |_| {
        *p2.lock().unwrap() += 1;
    })
    .await
    .unwrap();
    assert_eq!(report.status, "done");
    let tiny = report.cases.iter().find(|c| c.id == "tiny").unwrap();
    assert_eq!(tiny.runs.len(), 2);
    assert_eq!(tiny.pass_rate(), 1.0, "{:?}", tiny.runs);
    assert!(tiny.runs[0].llm_calls >= 2 && tiny.runs[0].tool_calls >= 1);
    assert!(tiny.runs[0].checks[1].detail.contains("fixed correctly"));
    let fail = report.cases.iter().find(|c| c.id == "tiny-fail").unwrap();
    assert_eq!(fail.pass_rate(), 0.0);
    assert!(fail.runs[0].checks[0].detail.contains("does not match"));
    assert!(*progress.lock().unwrap() >= 4);
    let saved = kk_agent::evals::list_reports(&rt).unwrap();
    assert_eq!(saved[0].id, report.id);
    // Eval workspaces don't show up among the user's workspaces.
    assert!(rt.workspaces().await.is_empty());
}

/// A stand-in for limactl: keeps instance state in a file under LIMA_HOME
/// and runs `shell` commands locally (except the local_dirs setup, which
/// would need root).
const FAKE_LIMACTL: &str = r#"#!/bin/bash
state="$LIMA_HOME/fake-state"
echo "$*" >> "$LIMA_HOME/calls.log"
case "$1" in
  list) if [ -f "$state" ]; then echo "{\"name\":\"$LIMA_INSTANCE\",\"status\":\"$(cat "$state")\"}"; fi ;;
  create) echo Stopped > "$state" ;;
  edit) ;;
  start) echo Running > "$state" ;;
  stop) echo Stopped > "$state" ;;
  delete) rm -f "$state" ;;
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

    let ws = rt.create_workspace("VMs", "software-dev").await.unwrap();
    assert!(ws.settings().vm_only, "workspaces are VM-only by default");
    assert!(ws.env_recipes().unwrap().is_empty(), "templates don't predefine VMs any more");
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
    ws.resolve_approval(&ap, true, "a bit more memory", Some(edited)).unwrap();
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
    assert!(results[0].contains("only inside its VMs") && results[0].contains("propose_environments"), "{}", results[0]);
    assert!(results[2].contains("The user edited the arguments") && results[2].contains("2GiB"), "{}", results[2]);
    assert!(results[2].contains("a bit more memory"));
    assert!(results[2].contains("`dev`: running") && results[2].contains("only inside these VMs"), "{}", results[2]);
    assert!(results[3].contains("inside-the-vm"), "command ran in the VM: {}", results[3]);

    // The recipe is the edited one; the workspace now uses it.
    let r = &ws.env_recipes().unwrap()[0];
    assert_eq!((r.name.as_str(), r.memory.as_str()), ("dev", "2GiB"));
    assert_eq!(ws.settings().default_environment.as_deref(), Some("dev"));
    let calls = std::fs::read_to_string(ws.root().join("envs/dev/lima/calls.log")).unwrap();
    assert!(calls.contains("create") && calls.contains("--memory=2"), "{calls}");
    assert!(calls.contains("/inputs"), "inputs mounted: {calls}");
    // local_dirs: a symlink into the VM's own disk.
    let link = std::fs::read_link(ws.files_dir().join("target")).unwrap();
    assert_eq!(link, std::path::PathBuf::from("/var/lib/kodokuru-local/target"));
    // Shutdown stops the VM so the folder can be copied.
    rt.shutdown().await;
    assert_eq!(std::fs::read_to_string(ws.root().join("envs/dev/lima/fake-state")).unwrap().trim(), "Stopped");
}

#[tokio::test]
async fn inputs_are_read_only_and_vm_budget_is_enforced() {
    let s = script(
        vec![
            tool_call("read_file", json!({"path": "/inputs/sample.bin.txt"})),
            tool_call("write_file", json!({"path": "/inputs/new.txt", "content": "x"})),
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
    let ws = rt.create_workspace("Inputs", "reverse-engineering").await.unwrap();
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
    assert!(results[4].contains("this machine has") && ws.pending_approvals().is_empty(), "{}", results[4]);
    assert!(ws.env_recipes().unwrap().is_empty());
}
