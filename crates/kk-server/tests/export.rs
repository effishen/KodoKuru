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
