//! Settings → Evals: add, edit, override and remove eval cases.

mod common;
use common::*;
use reqwest::StatusCode;
use serde_json::json;

#[tokio::test]
async fn eval_cases_can_be_added_edited_overridden_and_removed() {
    let (_d, api, rt) = start().await;
    let (_, _, root) = api
        .post(
            None,
            "/setup",
            json!({"code": "123456", "password": "root-password"}),
        )
        .await;
    let root = root.unwrap();
    let ids = |v: &serde_json::Value| -> Vec<(String, String)> {
        v["cases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["case"]["id"].as_str().unwrap().to_string(),
                    c["source"].as_str().unwrap_or("").to_lowercase(),
                )
            })
            .collect()
    };

    // A new case.
    let text = "id = \"say-hello\"\nprompt = \"Say hello\"\nruns = 1\n[[checks]]\nkind = \"reply_contains\"\npattern = \"hello\"\n";
    let (s, v) = api
        .put(&root, "/evals/say-hello", json!({"toml": text}))
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, list) = api.get(&root, "/evals").await;
    assert!(ids(&list).iter().any(|(i, _)| i == "say-hello"));
    let (_, got) = api.get(&root, "/evals/say-hello").await;
    assert_eq!(got["toml"], text);
    assert_eq!(got["source"], "library");

    // Bad text, and an id that does not match: refused, nothing changes.
    let (s, _) = api
        .put(&root, "/evals/say-hello", json!({"toml": "id = "}))
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = api
        .put(
            &root,
            "/evals/say-hello",
            json!({"toml": text.replace("say-hello", "other")}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert_eq!(api.get(&root, "/evals/say-hello").await.1["toml"], text);

    // A built-in case: editing makes an override; deleting reverts it.
    let (_, b) = api.get(&root, "/evals/fix-bug").await;
    assert_eq!(b["source"], "builtin");
    let edited = b["toml"]
        .as_str()
        .unwrap()
        .replace("runs = ", "runs = 9\n# was: runs = ");
    let (s, v) = api
        .put(&root, "/evals/fix-bug", json!({"toml": edited}))
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        api.get(&root, "/evals/fix-bug").await.1["source"],
        "override"
    );
    assert!(rt.home.evals_dir().join("fix-bug.toml").exists());
    let (s, v, _) = api
        .call(Some(&root), reqwest::Method::DELETE, "/evals/fix-bug", None)
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["reverted_to_builtin"], true);
    assert_eq!(
        api.get(&root, "/evals/fix-bug").await.1["source"],
        "builtin"
    );
    // The built-in case itself cannot be deleted.
    assert_eq!(
        api.delete(&root, "/evals/fix-bug").await,
        StatusCode::BAD_REQUEST
    );

    // Remove the new case.
    assert_eq!(api.delete(&root, "/evals/say-hello").await, StatusCode::OK);
    let (_, list) = api.get(&root, "/evals").await;
    assert!(!ids(&list).iter().any(|(i, _)| i == "say-hello"));
    assert_eq!(
        api.get(&root, "/evals/say-hello").await.0,
        StatusCode::NOT_FOUND
    );
}
