//! End to end with the real Claude Code CLI (`claude`), offline: Claude
//! Code runs in KodoKuru's sandbox against a fake Anthropic API (dummy API
//! key), with KodoKuru's MCP tools, permission gate and event recording.
//! A local OpenAI-compatible mock plays the helper engine Claude delegates
//! to. Skipped when `claude` or `bwrap` is not installed.

use axum::{extract::State, routing::post, Json, Router};
use kk_agent::Runtime;
use kk_core::*;
use kk_home::vault::{KdfParams, UnlockedVault};
use kk_home::Home;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn which(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<Value>>>);

fn last_user_text(body: &Value) -> String {
    let Some(m) = body["messages"]
        .as_array()
        .and_then(|m| m.iter().rev().find(|m| m["role"] == "user"))
    else {
        return String::new();
    };
    match &m["content"] {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .map(|b| match b["type"].as_str() {
                Some("text") => b["text"].as_str().unwrap_or("").to_string(),
                Some("tool_result") => match &b["content"] {
                    Value::String(s) => s.clone(),
                    Value::Array(a) => a
                        .iter()
                        .map(|x| x["text"].as_str().unwrap_or("").to_string())
                        .collect::<Vec<_>>()
                        .join("\n"),
                    _ => String::new(),
                },
                _ => String::new(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

enum Block {
    Text(&'static str),
    Tool(&'static str, Value),
}

/// The fake model: picks a reply from the last user turn.
fn script(last: &str) -> Vec<Block> {
    use Block::*;
    if last.contains("KodoKuru completion check") {
        vec![Text(r#"{"status": "COMPLETE"}"#)]
    } else if last.contains("File created successfully at: /workspace/new.txt") {
        vec![Text("Created new.txt after you approved the plan.")]
    } else if last.contains("The user approved the plan") {
        vec![Tool(
            "Write",
            json!({"file_path": "/workspace/new.txt", "content": "x"}),
        )]
    } else if last.contains("Helper says") {
        vec![Text(
            "Done: hello.txt is written, the decision is in the ledger, and the helper found 42.",
        )]
    } else if last.contains("Please create hello.txt") {
        vec![
            Text("On it."),
            Tool(
                "Write",
                json!({"file_path": "/workspace/hello.txt", "content": "hello from claude\n"}),
            ),
            Tool(
                "Write",
                json!({"file_path": "/inputs/sneaky.txt", "content": "no"}),
            ),
            Tool(
                "mcp__kodokuru__ledger_record",
                json!({"kind": "decision", "title": "Greeting lives in hello.txt"}),
            ),
            Tool(
                "mcp__kodokuru__update_checklist",
                json!({"items": [{"content": "write hello.txt", "status": "completed"}]}),
            ),
            Tool(
                "mcp__kodokuru__delegate",
                json!({"title": "Find the answer", "task": "What is the answer?", "read_only": true}),
            ),
        ]
    } else if last.contains("What did you do") {
        vec![Text("I wrote hello.txt earlier.")]
    } else if last.contains("Make another file") {
        vec![Tool(
            "Write",
            json!({"file_path": "/workspace/new.txt", "content": "x"}),
        )]
    } else if last.contains("not allowed") {
        vec![
            Text("Blocked; proposing a plan."),
            Tool(
                "mcp__kodokuru__submit_plan",
                json!({"plan": "1. Write new.txt"}),
            ),
        ]
    } else {
        vec![Text("ok")]
    }
}

fn sse(model: &str, blocks: Vec<Block>) -> String {
    let mut s = String::new();
    let mut ev = |name: &str, data: Value| s.push_str(&format!("event: {name}\ndata: {data}\n\n"));
    let usage = json!({"input_tokens": 1000, "output_tokens": 20, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0});
    ev(
        "message_start",
        json!({"type": "message_start", "message": {"id": format!("msg_{}", rand_id()), "type": "message", "role": "assistant", "model": model, "content": [], "stop_reason": null, "stop_sequence": null, "usage": usage}}),
    );
    let mut tool = false;
    for (i, b) in blocks.iter().enumerate() {
        match b {
            Block::Text(t) => {
                ev(
                    "content_block_start",
                    json!({"type": "content_block_start", "index": i, "content_block": {"type": "text", "text": ""}}),
                );
                ev(
                    "content_block_delta",
                    json!({"type": "content_block_delta", "index": i, "delta": {"type": "text_delta", "text": t}}),
                );
            }
            Block::Tool(name, input) => {
                tool = true;
                ev(
                    "content_block_start",
                    json!({"type": "content_block_start", "index": i, "content_block": {"type": "tool_use", "id": format!("toolu_{}", rand_id()), "name": name, "input": {}}}),
                );
                ev(
                    "content_block_delta",
                    json!({"type": "content_block_delta", "index": i, "delta": {"type": "input_json_delta", "partial_json": input.to_string()}}),
                );
            }
        }
        ev(
            "content_block_stop",
            json!({"type": "content_block_stop", "index": i}),
        );
    }
    ev(
        "message_delta",
        json!({"type": "message_delta", "delta": {"stop_reason": if tool { "tool_use" } else { "end_turn" }, "stop_sequence": null}, "usage": {"output_tokens": 20}}),
    );
    ev("message_stop", json!({"type": "message_stop"}));
    s
}

fn rand_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    N.fetch_add(1, Ordering::SeqCst)
}

async fn anthropic(State(log): State<Log>, Json(body): Json<Value>) -> axum::response::Response {
    log.0.lock().unwrap().push(body.clone());
    let blocks = script(&last_user_text(&body));
    axum::response::Response::builder()
        .header("content-type", "text/event-stream")
        .body(axum::body::Body::from(sse(
            body["model"].as_str().unwrap_or("m"),
            blocks,
        )))
        .unwrap()
}

async fn count_tokens() -> Json<Value> {
    Json(json!({"input_tokens": 1000}))
}

/// The local helper engine (OpenAI-compatible).
async fn openai(State(log): State<Log>, Json(body): Json<Value>) -> Json<Value> {
    log.0.lock().unwrap().push(body);
    Json(
        json!({"choices": [{"message": {"content": "Helper says: the answer is 42."}, "finish_reason": "stop"}]}),
    )
}

async fn wait_for(mut f: impl FnMut() -> bool, what: &str) {
    for _ in 0..1200 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for {what}");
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
                ..
            } if tool_calls.is_empty() => Some(content),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn claude_code_runs_in_the_sandbox_with_kodokuru_tools() {
    if !which("claude") || !which("bwrap") {
        eprintln!("skipped: needs the claude CLI and bubblewrap");
        return;
    }
    // The MCP bridge is this crate's binary.
    std::env::set_var("KODOKURU_BRIDGE", env!("CARGO_BIN_EXE_kodokuru"));
    let claude_log = Log::default();
    let helper_log = Log::default();
    let app = Router::new()
        .route("/v1/messages", post(anthropic))
        .route("/v1/messages/count_tokens", post(count_tokens))
        .with_state(claude_log.clone());
    let helper = Router::new()
        .route("/v1/chat/completions", post(openai))
        .with_state(helper_log.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let l2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = l2.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l2, helper).await.unwrap() });

    let d = tempfile::tempdir().unwrap();
    let home = Home::open(&d.path().join("home"), &d.path().join("cache")).unwrap();
    home.save_engines_raw(&format!(
        "default_chat = \"claude\"\n\
         [[engine]]\nid = \"claude\"\nbackend = \"claude_code\"\nbase_url = \"http://127.0.0.1:{}\"\nmodel = \"claude-test-model\"\napi_key = \"secret:anthropic\"\n\
         [[engine]]\nid = \"local\"\nbase_url = \"http://{addr2}/v1\"\nmodel = \"m\"\nnotes = \"local model\"\n",
        addr.port()
    ))
    .unwrap();
    let (mut v, _) =
        UnlockedVault::create(&home.vault_path(), "admin", "password123", KdfParams::TEST).unwrap();
    v.set("anthropic", "sk-ant-test-dummy").unwrap();
    let rt = Runtime::new(home).unwrap();
    rt.unlock(v).await;
    let ws = rt.create_workspace("E2E", "general", "").await.unwrap();
    // This test is about the sandbox and the tools, not the checklist rule.
    ws.update_manifest(|m| m.settings.require_checklist = false)
        .unwrap();
    ws.update_manifest(|m| {
        m.settings.verification = Verification::SelfCheck;
        m.settings.helper_engine = Some("local".into());
        m.settings.vm_only = false;
    })
    .unwrap();
    std::fs::write(ws.inputs_dir().join("data.txt"), "input").unwrap();
    let main = ws.main_agent().unwrap();

    // 1. A task: native file tools, KodoKuru tools over MCP, a delegated
    //    helper on the local engine, and the completion check.
    ws.send_user_message("Please create hello.txt").unwrap();
    wait_for(
        || !finals(&ws, &main.id).is_empty() && !ws.is_running(&main.id),
        "the first run",
    )
    .await;
    let events = ws.store().agent_events(&main.id, 0).unwrap();
    let dump = || {
        events
            .iter()
            .map(|e| format!("{:?}", e.kind))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(
        std::fs::read_to_string(ws.files_dir().join("hello.txt")).unwrap(),
        "hello from claude\n",
        "{}",
        dump()
    );
    assert!(
        !ws.inputs_dir().join("sneaky.txt").exists(),
        "/inputs stays read-only"
    );
    let results: Vec<(String, String, bool)> = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::ToolResult {
                name,
                output,
                is_error,
                ..
            } => Some((name.clone(), output.clone(), *is_error)),
            _ => None,
        })
        .collect();
    assert!(
        results
            .iter()
            .any(|(n, o, err)| n == "Write" && *err && o.contains("/inputs")),
        "{results:?}"
    );
    assert!(
        results
            .iter()
            .any(|(n, _, err)| n == "ledger_record" && !err),
        "{results:?}"
    );
    assert!(
        results
            .iter()
            .any(|(n, o, _)| n == "delegate" && o.contains("Helper says")),
        "{results:?}"
    );
    assert_eq!(ws.store().ledger().unwrap().len(), 1);
    assert!(
        !helper_log.0.lock().unwrap().is_empty(),
        "the helper ran on the local engine"
    );
    assert!(ws
        .store()
        .checklist(&main.id)
        .unwrap()
        .iter()
        .all(|i| i.status == ChecklistStatus::Completed));
    assert!(
        finals(&ws, &main.id)
            .last()
            .unwrap()
            .contains("helper found 42"),
        "{}",
        dump()
    );
    assert!(events.iter().any(|e| matches!(&e.kind, EventKind::Verification { status: VerificationStatus::Pass, method, .. } if method == "self_check")), "{}", dump());
    let sessions: Vec<String> = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::ExternalSession { session_id, .. } => Some(session_id.clone()),
            _ => None,
        })
        .collect();
    assert!(!sessions.is_empty());
    assert!(
        sessions.iter().all(|s| s == &sessions[0]),
        "one Claude Code session"
    );
    assert!(events.iter().any(|e| matches!(&e.kind, EventKind::LlmCall { outcome, prompt_tokens: Some(_), .. } if outcome == "complete")));
    // What Claude Code was told.
    let first = claude_log.0.lock().unwrap()[0].clone();
    let sys = first["system"].to_string();
    assert!(
        sys.contains("KodoKuru") && sys.contains("Never add AI attribution"),
        "system prompt has KodoKuru's part"
    );
    assert!(sys.contains("run_command"));
    let tools: Vec<String> = first["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect();
    assert!(!tools.iter().any(|t| t == "Bash"), "no shell: {tools:?}");

    // 2. A follow-up continues the same Claude Code session.
    let before = claude_log.0.lock().unwrap().len();
    ws.send_user_message("What did you do?").unwrap();
    wait_for(
        || finals(&ws, &main.id).iter().any(|f| f.contains("earlier")) && !ws.is_running(&main.id),
        "the follow-up",
    )
    .await;
    let req = claude_log.0.lock().unwrap()[before].clone();
    assert!(
        req["messages"]
            .to_string()
            .contains("Please create hello.txt"),
        "resumed with its history"
    );

    // 3. Plan first: Claude Code's own edits are refused until a plan is approved.
    ws.update_manifest(|m| m.settings.approval_mode = ApprovalMode::PlanFirst)
        .unwrap();
    ws.send_user_message("Make another file").unwrap();
    wait_for(
        || !ws.pending_approvals().is_empty(),
        "the plan approval card",
    )
    .await;
    assert!(!ws.files_dir().join("new.txt").exists());
    let denied = ws.store().agent_events(&main.id, 0).unwrap().into_iter().any(|e| matches!(&e.kind, EventKind::ToolResult { name, output, is_error: true, .. } if name == "Write" && output.contains("not allowed")));
    assert!(denied, "the permission gate refused the write");
    // Approving the plan lifts the block within the same Claude Code session.
    let id = ws.pending_approvals()[0]["approval_id"]
        .as_str()
        .unwrap()
        .to_string();
    ws.resolve_approval(&id, true, "", None).unwrap();
    wait_for(
        || {
            finals(&ws, &main.id)
                .iter()
                .any(|f| f.contains("after you approved"))
                && !ws.is_running(&main.id)
        },
        "the approved run",
    )
    .await;
    assert_eq!(
        std::fs::read_to_string(ws.files_dir().join("new.txt")).unwrap(),
        "x"
    );

    // The engine reports its sign-in (API key here) without account details.
    rt.check_health().await;
    let h = rt
        .health()
        .await
        .into_iter()
        .find(|h| h.id == "claude")
        .unwrap();
    assert_eq!(h.status, "online", "{:?}", h.detail);
    assert_eq!(h.claude.as_ref().unwrap()["method"], "api_key");
    eprintln!(
        "claude requests: {}, helper requests: {}, events: {}",
        claude_log.0.lock().unwrap().len(),
        helper_log.0.lock().unwrap().len(),
        ws.store().agent_events(&main.id, 0).unwrap().len()
    );
    for e in ws.store().agent_events(&main.id, 0).unwrap() {
        let s = format!("{:?}", e.kind);
        eprintln!("  #{} {}", e.seq, &s[..s.len().min(160)]);
    }
}
