//! Settings → Export through the real HTTP API.

mod common;
use common::*;
use reqwest::StatusCode;
use serde_json::json;
use std::io::Read;

async fn export(api: &Api, who: &Who, q: &str) -> (StatusCode, Vec<(String, String)>) {
    let res = api
        .http
        .get(format!("{}/api/export?{q}", api.base))
        .header("Cookie", format!("kk_session={}", who.0))
        .send()
        .await
        .unwrap();
    let s = res.status();
    let bytes = res.bytes().await.unwrap();
    if s != StatusCode::OK {
        return (s, vec![]);
    }
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut out = Vec::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let mut t = String::new();
        f.read_to_string(&mut t).unwrap();
        out.push((f.name().to_string(), t));
    }
    (s, out)
}

async fn markdown(api: &Api, who: &Who, id: &str, options: serde_json::Value) -> reqwest::Response {
    api.http
        .post(format!("{}/api/workspaces/{id}/export/markdown", api.base))
        .header("Cookie", format!("kk_session={}", who.0))
        .header("X-KodoKuru", "1")
        .json(&options)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn markdown_is_scoped_selective_and_portable() {
    use kk_core::{
        ChecklistItem, ChecklistStatus, EventKind, MessageKind, Sender, VerificationStatus,
    };
    let (_dir, api, rt) = start().await;
    let root = api
        .post(
            None,
            "/setup",
            json!({"code":"123456","password":"root-password"}),
        )
        .await
        .2
        .unwrap();
    assert!(api
        .put(&root, "/secrets/local", json!({"value":"redact-me-123"}))
        .await
        .0
        .is_success());
    api.post(
        Some(&root),
        "/users",
        json!({"name":"bob","role":"member","password":"bob-password"}),
    )
    .await;
    let bob = api.login("bob", "bob-password").await.1.unwrap();
    let make = |name: &str| {
        api.post(
            Some(&bob),
            "/workspaces",
            json!({"name":name,"template":"general"}),
        )
    };
    let source = make("Original").await.1;
    let other = source["id"].as_str().unwrap();
    let w = rt.workspace(other).await.unwrap();
    w.emit(
        None,
        EventKind::StateSet {
            key: "project".into(),
            value: json!("private neighboring record"),
        },
    )
    .unwrap();
    let project = make("Plan 日本").await.1;
    let id = project["id"].as_str().unwrap();
    let w = rt.workspace(id).await.unwrap();
    let main = w.main_agent().unwrap().id;
    assert!(api
        .put(
            &bob,
            &format!("/workspaces/{id}/references"),
            json!({"references":[{"workspace":other}]})
        )
        .await
        .0
        .is_success());
    std::fs::write(w.files_dir().join("release.md"), "unrequested file body").unwrap();
    let emit = |event| w.emit(Some(&main), event).unwrap().seq;
    let message = |value: &str| {
        emit(EventKind::Message {
            to: main.clone(),
            from: Sender::User,
            kind: MessageKind::Chat,
            text: value.into(),
        })
    };
    let first = message("Earlier question");
    message("Withdrawn text");
    emit(EventKind::Compaction {
        summary: "Withdrawn summary".into(),
        upto_seq: first,
    });
    emit(EventKind::Rewind {
        checkpoint: "c".into(),
        to_seq: first,
        conversation: true,
        undo: "u".into(),
    });
    assert!(w.store().latest_summary(&main).unwrap().is_none());
    emit(EventKind::Compaction {
        summary: "Saved project summary".into(),
        upto_seq: first,
    });
    emit(EventKind::StateSet {
        key: "project.version".into(),
        value: json!({"v":"V2","example":"redact-me-123"}),
    });
    emit(EventKind::Checklist {
        items: vec![ChecklistItem {
            content: "Publish changes".into(),
            status: ChecklistStatus::InProgress,
        }],
    });
    emit(EventKind::Message {
        to: main.clone(),
        from: Sender::Harness,
        kind: MessageKind::Harness,
        text: "internal reminder".into(),
    });
    emit(EventKind::ToolResult {
        call_id: "1".into(),
        name: "read_file".into(),
        output: "raw tool output".into(),
        is_error: false,
    });
    message("Current question\n## Fake heading");
    emit(EventKind::Assistant {
        content: "Current answer redact-me-123".into(),
        reasoning: Some("private reasoning".into()),
        tool_calls: vec![],
        usage: None,
        engine: "demo".into(),
        finish_reason: None,
        cut_off: None,
    });
    emit(EventKind::Verification {
        status: VerificationStatus::NeedsInput,
        method: "self_check".into(),
        detail: "Select a platform".into(),
        link: None,
    });
    emit(EventKind::Attachment {
        root: "files".into(),
        path: "release.md".into(),
        caption: "Release notes".into(),
        is_dir: false,
        size: 10,
    });
    let ledger = format!("/workspaces/{id}/ledger");
    for title in ["Old outcome", "Current outcome"] {
        let mut item = json!({"kind":"decision","title":title,"detail":"Limit release to Linux"});
        if title == "Current outcome" {
            item["id"] = json!("D1");
        }
        assert!(api.post(Some(&bob), &ledger, item).await.0.is_success());
    }
    let seq = w.store().last_seq().unwrap();
    let only = json!({"sections":["decisions"]});
    let res = markdown(&api, &bob, id, only.clone()).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers()["content-type"],
        "text/markdown; charset=utf-8"
    );
    assert!(res.headers()["content-disposition"]
        .to_str()
        .unwrap()
        .contains(".md"));
    assert!(res.headers()["cache-control"]
        .to_str()
        .unwrap()
        .contains("no-store"));
    let text = res.text().await.unwrap();
    assert!(
        text.contains("Plan 日本")
            && text.contains("Current outcome")
            && text.contains("Limit release to Linux")
    );
    assert_eq!(text.matches("\n## ").count(), 1);
    for excluded in [
        "Old outcome",
        "Publish changes",
        "Current answer",
        "Saved project summary",
        "project.version",
        "Select a platform",
    ] {
        assert!(!text.contains(excluded), "{excluded}");
    }
    let parts = json!({"sections":["facts","summary","chat","checklist","verification","deliveries"],"messages":2});
    let body = markdown(&api, &root, id, parts).await.text().await.unwrap();
    for expected in [
        "project.version",
        "V2",
        "Saved project summary",
        "In progress",
        "Publish changes",
        "Needs input",
        "Select a platform",
        "release.md",
        "Current answer [redacted]",
        "Current question\n    ## Fake heading",
    ] {
        assert!(body.contains(expected), "{expected} missing in {body}");
    }
    for excluded in [
        "Earlier question",
        "Withdrawn",
        "redact-me-123",
        "private neighboring record",
        "private reasoning",
        "internal reminder",
        "raw tool output",
        "unrequested file body",
        "Current outcome",
    ] {
        assert!(!body.contains(excluded), "{excluded}");
    }
    assert!(body.find("Current question").unwrap() < body.find("Current answer").unwrap());
    let all = markdown(&api, &bob, id, json!({"sections":["chat"]}))
        .await
        .text()
        .await
        .unwrap();
    assert!(all.contains("Earlier question") && !all.contains("Withdrawn text"));
    assert_eq!(w.store().last_seq().unwrap(), seq);

    for invalid in [
        json!({"sections":[]}),
        json!({"sections":["thinking"]}),
        json!({"sections":["decisions"],"ws":"all"}),
    ] {
        assert!(markdown(&api, &bob, id, invalid)
            .await
            .status()
            .is_client_error());
    }
    let private = api
        .post(
            Some(&root),
            "/workspaces",
            json!({"name":"Admin","template":"general"}),
        )
        .await
        .1;
    let private = private["id"].as_str().unwrap();
    assert_eq!(
        markdown(&api, &bob, private, only).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn export_has_what_was_chosen_and_never_files_or_secrets() {
    let (_d, api, rt) = start().await;
    let (_, _, root) = api
        .post(
            None,
            "/setup",
            json!({"code": "123456", "password": "root-password"}),
        )
        .await;
    let root = root.unwrap();
    let (s, _) = api
        .put(
            &root,
            "/secrets/github_token",
            json!({"value": "ghp_SECRETVALUE42"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (_, v, _) = api
        .post(
            Some(&root),
            "/workspaces",
            json!({"name": "Review me", "template": "general"}),
        )
        .await;
    let ws = v["id"].as_str().unwrap().to_string();
    let w = rt.workspace(&ws).await.unwrap();
    std::fs::write(w.files_dir().join("private.txt"), "FILE-CONTENT-MARKER").unwrap();
    // The user pasted a secret into the chat by mistake.
    w.send_user_message("please use ghp_SECRETVALUE42 to push")
        .unwrap();

    // Everything for review.
    let (s, files) = export(
        &api,
        &root,
        "ws=all&inc=calls,conversation,thinking,tool_results,prompts,skills,ledger,evals",
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    for want in [
        "README.md",
        "kodokuru.json",
        "prompts/engineering.md",
        "workspaces/Review-me/transcript.md",
        "workspaces/Review-me/events.jsonl",
        "workspaces/Review-me/ledger.json",
    ] {
        assert!(names.contains(&want), "{want} missing from {names:?}");
    }
    assert!(names.iter().any(|n| n.starts_with("skills/")));
    let all: String = files.iter().map(|(_, t)| t.as_str()).collect();
    assert!(
        !all.contains("FILE-CONTENT-MARKER"),
        "workspace files are never exported"
    );
    assert!(
        !all.contains("ghp_SECRETVALUE42"),
        "secret values are scrubbed"
    );
    let t = &files
        .iter()
        .find(|(n, _)| n.ends_with("transcript.md"))
        .unwrap()
        .1;
    assert!(
        t.contains("please use «secret:github_token» to push"),
        "{t}"
    );

    // Diagnostics only: no conversation.
    let (_, files) = export(&api, &root, &format!("ws={ws}&inc=calls")).await;
    let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    assert!(names.contains(&"workspaces/Review-me/llm_calls.json"));
    assert!(
        !names
            .iter()
            .any(|n| n.ends_with("transcript.md") || n.starts_with("prompts/")),
        "{names:?}"
    );

    // A member exports only their own workspaces, and no admin material.
    let (s, _, _) = api
        .post(
            Some(&root),
            "/users",
            json!({"name": "bob", "role": "member", "password": "bob-password"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (_, bob) = api.login("bob", "bob-password").await;
    let bob = bob.unwrap();
    let (_, v, _) = api
        .post(
            Some(&bob),
            "/workspaces",
            json!({"name": "Bob's", "template": "general"}),
        )
        .await;
    assert!(v["id"].is_string());
    let (s, files) = export(&api, &bob, "ws=all&inc=conversation,prompts,skills,evals").await;
    assert_eq!(s, StatusCode::OK);
    let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    assert!(
        names.iter().any(|n| n.starts_with("workspaces/Bob-s/")),
        "{names:?}"
    );
    assert!(
        !names.iter().any(|n| n.contains("Review-me")
            || n.starts_with("prompts/")
            || n.starts_with("skills/")
            || n.starts_with("evals/")),
        "{names:?}"
    );
}
