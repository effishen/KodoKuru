//! Real HTTP requests with one shared engine slot.
mod common;
use axum::{routing::post, Json, Router};
use common::*;
use serde_json::json;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::time::Duration;

async fn login(api: &Api) -> Who {
    api.post(
        None,
        "/setup",
        json!({"code":"123456","name":"Root","password":"root-password"}),
    )
    .await
    .2
    .unwrap()
}

#[tokio::test]
async fn activity_counts_concurrent_requests_and_cancellation() {
    let (_dir, _api, rt) = start().await;
    let mut events = rt.live.subscribe();
    let first = rt.engine_activity("one");
    let second = rt.engine_activity("one");
    drop(first);
    drop(second);
    let counts = std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|event| match event.body {
            kk_agent::Live::EngineActivity { id, busy } if id == "one" => Some(busy),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(counts, [1, 2, 1, 0]);
}

#[tokio::test]
async fn wait_for_a_busy_model_and_send_the_question_once() {
    let (_dir, api, rt) = start().await;
    let root = login(&api).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let mock = Router::new().route("/v1/chat/completions", post(move || async move {
        count.fetch_add(1, Ordering::SeqCst);
        Json(json!({"choices":[{"message":{"role":"assistant","content":"Ready now."},"finish_reason":"stop"}]}))
    }));
    tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let (s, v, _) = api
        .post(
            Some(&root),
            "/engines/entry",
            json!({"engine":{
                "id":"shared","base_url":url,"model":"m","max_concurrent":1,"stream":false
            }}),
        )
        .await;
    assert!(s.is_success(), "{v}");
    let (s, v) = api
        .put(&root, "/kurucho/settings", json!({"engine":"shared"}))
        .await;
    assert!(s.is_success(), "{v}");
    let engine = rt.engine("shared").await.unwrap();
    let slot = rt.slot(&engine).acquire_owned().await.unwrap();
    let send = || {
        api.post(
            Some(&root),
            "/kurucho/chat",
            json!({"text":"notify me when its done"}),
        )
    };
    let mut activity = rt.live.subscribe();
    let request = send();
    tokio::pin!(request);
    let early = tokio::time::timeout(Duration::from_millis(350), &mut request).await;
    assert!(
        early.is_err(),
        "KuruCho replied while occupied: {:?}",
        early.ok().map(|o| o.1)
    );
    assert_eq!(
        api.get(&root, "/kurucho").await.1["pending"]["queued"],
        true
    );
    assert_eq!(send().await.0, reqwest::StatusCode::CONFLICT);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(!std::iter::from_fn(|| activity.try_recv().ok())
        .any(|event| matches!(event.body, kk_agent::Live::EngineActivity { .. })));
    let mut events = rt.live.subscribe();
    drop(slot);
    let (_, body, _) = tokio::time::timeout(Duration::from_secs(8), &mut request)
        .await
        .unwrap();
    assert_eq!(body["answer"], "Ready now.", "{body}");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let counts: Vec<_> = std::iter::from_fn(|| activity.try_recv().ok())
        .filter_map(|event| match event.body {
            kk_agent::Live::EngineActivity { id, busy } if id == "shared" => Some(busy),
            _ => None,
        })
        .collect();
    assert_eq!(counts, [1, 0]);
    let replies: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| matches!(event.body, kk_agent::Live::Reply { admin: Some(_), .. }))
        .collect();
    assert_eq!(replies.len(), 1);
    let event = serde_json::to_value(&replies[0]).unwrap();
    assert!(event.get("admin").is_none() && !event.to_string().contains("Ready now."));

    let slot = rt.slot(&engine).acquire_owned().await.unwrap();
    let second = send();
    tokio::pin!(second);
    assert!(
        tokio::time::timeout(Duration::from_millis(350), &mut second)
            .await
            .is_err()
    );
    assert!(api.delete(&root, "/kurucho/chat").await.is_success());
    drop(slot);
    let _ = tokio::time::timeout(Duration::from_secs(5), second)
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(api.get(&root, "/kurucho").await.1["chat"]
        .as_array()
        .unwrap()
        .is_empty());
}

// Use a real pending approval. No shell command is executed in this test.
async fn card(w: Arc<kk_agent::Workspace>) -> tokio::task::JoinHandle<bool> {
    let target = w.clone();
    let task = tokio::spawn(async move {
        let call = kk_core::ToolCall {
            name: "run_command".into(),
            id: "test".into(),
            arguments: "{}".into(),
        };
        target
            .request_approval(
                &target.main_agent().unwrap().id,
                &call,
                "Check the workspace".into(),
                false,
                &kk_agent::workspace::RunCtl::detached(),
            )
            .await
            .unwrap()
            .approved
    });
    tokio::time::timeout(Duration::from_secs(3), async {
        while w.pending_approvals().is_empty() {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    task
}

#[tokio::test]
async fn only_a_confirmed_watch_approves_the_named_workspace() {
    let (_dir, api, rt) = start().await;
    let root = login(&api).await;
    let mut targets = vec![];
    for name in ["Processing", "Unrelated"] {
        let (_, v, _) = api
            .post(
                Some(&root),
                "/workspaces",
                json!({"name":name,"template":"general"}),
            )
            .await;
        targets.push(rt.workspace(v["id"].as_str().unwrap()).await.unwrap());
    }
    let target = targets[0].clone();
    let pending = card(target.clone()).await;
    let other = card(targets[1].clone()).await;
    for text in [
        "Don't approve everything in Processing",
        "Approve everything in Processing and Unrelated",
    ] {
        api.post(Some(&root), "/kurucho/chat", json!({"text":text}))
            .await;
        assert!(api.get(&root, "/kurucho").await.1["proposal"].is_null());
    }
    let text =
        "in Processing workspace, if tehre's any outstanding request, just approve everything";
    api.post(Some(&root), "/kurucho/chat", json!({"text":text}))
        .await;
    let (_, desk) = api.get(&root, "/kurucho").await;
    assert_eq!(desk["proposal"]["target"], target.id());
    assert!(!pending.is_finished());
    let id = desk["proposal"]["id"].as_str().unwrap();
    let body = json!({"id":id,"minutes":15});
    let (s, v, _) = api
        .post(Some(&root), "/kurucho/watches", body.clone())
        .await;
    assert!(s.is_success(), "{v}");
    assert!(tokio::time::timeout(Duration::from_secs(2), pending)
        .await
        .unwrap()
        .unwrap());
    assert!(!other.is_finished());
    assert!(!api
        .post(Some(&root), "/kurucho/watches", body)
        .await
        .0
        .is_success());
    let later = card(target.clone()).await;
    api.post(Some(&root), "/kurucho", json!({})).await;
    assert!(tokio::time::timeout(Duration::from_secs(15), later)
        .await
        .unwrap()
        .unwrap());
    assert_eq!(
        api.get(&root, "/kurucho").await.1["watches"][0]["approved"],
        2
    );
    assert!(api
        .delete(&root, &format!("/kurucho/watches/{id}"))
        .await
        .is_success());
    assert_eq!(api.get(&root, "/kurucho").await.1["watches"], json!([]));
    other.abort();
}

#[tokio::test]
async fn completion_watch_cannot_transfer_to_the_next_task() {
    async fn wait_for(check: impl Fn() -> bool) {
        tokio::time::timeout(Duration::from_secs(8), async {
            while !check() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    let (_dir, api, rt) = start().await;
    let root = login(&api).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let mock = Router::new().route("/v1/chat/completions", post(move || async move {
        let n = calls.fetch_add(1, Ordering::SeqCst);
        if n == 2 {
            return Json(json!({"choices":[{"message":{"content":"Complete."},"finish_reason":"stop"}]}));
        }
        let call = json!({"id":format!("plan-{n}"),"type":"function","function":{
            "name":"submit_plan","arguments":json!({"plan":format!("Review {n}")}).to_string()
        }});
        Json(json!({"choices":[{"message":{"content":"","tool_calls":[call]},"finish_reason":"tool_calls"}]}))
    }));
    tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let (s, v, _) = api
        .post(
            Some(&root),
            "/engines/entry",
            json!({"engine":{
                "id":"planner","base_url":url,"model":"m","max_concurrent":1,"stream":false
            }}),
        )
        .await;
    assert!(s.is_success(), "{v}");
    let (_, v, _) = api
        .post(
            Some(&root),
            "/workspaces",
            json!({"name":"Processing","template":"general","engine":"planner"}),
        )
        .await;
    let w = rt.workspace(v["id"].as_str().unwrap()).await.unwrap();
    w.update_manifest(|m| {
        m.settings.require_checklist = false;
        m.settings.approval_mode = kk_core::ApprovalMode::PlanFirst;
        m.settings.verification = kk_core::Verification::Off;
    })
    .unwrap();
    let main = w.main_agent().unwrap().id;
    let ask = || {
        api.post(
            Some(&root),
            "/kurucho/chat",
            json!({"text":"Approve everything in Processing until completion only"}),
        )
    };
    let check = || api.post(Some(&root), "/kurucho", json!({}));
    ask().await;
    assert!(api.get(&root, "/kurucho").await.1["proposal"].is_null());
    w.send_user_message("Review the first task").unwrap();
    wait_for(|| !w.pending_approvals().is_empty()).await;
    let first = w.current_task().unwrap();
    api.post(
        Some(&root),
        "/kurucho/chat",
        json!({"text":"Approve everything in Processing until completion, only reads"}),
    )
    .await;
    assert!(api.get(&root, "/kurucho").await.1["proposal"].is_null());
    ask().await;
    let proposal = &api.get(&root, "/kurucho").await.1["proposal"];
    assert_eq!(proposal["until_completion"], true, "{proposal}");
    let id = &proposal["id"];
    assert!(!api
        .post(
            Some(&root),
            "/kurucho/watches",
            json!({"id":id,"minutes":15})
        )
        .await
        .0
        .is_success());
    let (s, v, _) = api
        .post(
            Some(&root),
            "/kurucho/watches",
            json!({"id":id,"until_completion":true}),
        )
        .await;
    assert!(s.is_success(), "{v}");
    wait_for(|| !w.pending_approvals().is_empty()).await;
    assert_eq!(w.current_task(), Some(first));
    check().await;
    wait_for(|| !w.is_running(&main)).await;
    assert!(w.current_task().is_none());
    // Start the next task before KuruCho can poll for an idle workspace.
    w.send_user_message("Review the second task").unwrap();
    wait_for(|| !w.pending_approvals().is_empty()).await;
    assert_ne!(w.current_task(), Some(first));
    let card = w.pending_approvals()[0]["approval_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(w.approve_for_task(&card, first, "").is_err());
    check().await;
    assert_eq!(api.get(&root, "/kurucho").await.1["watches"], json!([]));
    assert_eq!(w.pending_approvals()[0]["approval_id"], card);
    api.post(
        Some(&root),
        "/kurucho/chat",
        json!({"text":"Approve everything in Processing"}),
    )
    .await;
    let proposal = &api.get(&root, "/kurucho").await.1["proposal"];
    assert_eq!(proposal["can_finish"], true);
    w.stop(&main);
    wait_for(|| !w.is_running(&main)).await;
    w.send_user_message("Review the third task").unwrap();
    wait_for(|| !w.pending_approvals().is_empty()).await;
    assert!(!api
        .post(
            Some(&root),
            "/kurucho/watches",
            json!({"id":proposal["id"],"until_completion":true})
        )
        .await
        .0
        .is_success());
    assert_eq!(w.pending_approvals().len(), 1);
    w.stop(&main);
}

#[tokio::test]
async fn a_stale_watch_cannot_resolve_a_pending_card() {
    for field in ["until", "instance"] {
        let (_dir, api, rt) = start().await;
        let root = login(&api).await;
        let (_, v, _) = api
            .post(
                Some(&root),
                "/workspaces",
                json!({"name":"Processing","template":"general"}),
            )
            .await;
        let target = rt.workspace(v["id"].as_str().unwrap()).await.unwrap();
        api.post(
            Some(&root),
            "/kurucho/chat",
            json!({"text":"Approve everything in Processing"}),
        )
        .await;
        let (_, desk) = api.get(&root, "/kurucho").await;
        let req = json!({"id":desk["proposal"]["id"],"minutes":15});
        assert!(api
            .post(Some(&root), "/kurucho/watches", req)
            .await
            .0
            .is_success());
        let pending = card(target.clone()).await;
        // Simulate the expiry time or a new server before the next check.
        {
            let conn = rusqlite::Connection::open(rt.home.root.join("kurucho.db")).unwrap();
            let data: String = conn
                .query_row("SELECT data FROM desks", [], |row| row.get(0))
                .unwrap();
            let mut data: serde_json::Value = serde_json::from_str(&data).unwrap();
            let watch = &mut data["watches"][0];
            watch[field] = if field == "until" {
                json!(1)
            } else {
                json!(watch[field].as_u64().unwrap() ^ 1)
            };
            conn.execute("UPDATE desks SET data=?1", [data.to_string()])
                .unwrap();
        }
        assert!(api
            .post(Some(&root), "/kurucho", json!({}))
            .await
            .0
            .is_success());
        let (_, desk) = api.get(&root, "/kurucho").await;
        assert_eq!(desk["watches"], json!([]));
        assert_eq!(target.pending_approvals().len(), 1);
        assert!(!pending.is_finished());
        pending.abort();
    }
}
