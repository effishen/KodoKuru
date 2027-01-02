//! The file explorer through the real HTTP API.

mod common;
use common::*;
use reqwest::{Method, StatusCode};
use serde_json::{json, Value};

async fn put_file(
    api: &Api,
    who: &Who,
    ws: &str,
    root: &str,
    path: &str,
    body: &[u8],
    extra: &str,
) -> (StatusCode, Value) {
    let res = api
        .http
        .put(format!(
            "{}/api/workspaces/{ws}/files/content?root={root}&path={}{extra}",
            api.base,
            urlencode(path)
        ))
        .header("X-KodoKuru", "1")
        .header("Cookie", format!("kk_session={}", who.0))
        .body(body.to_vec())
        .send()
        .await
        .unwrap();
    let s = res.status();
    (s, res.json().await.unwrap_or(Value::Null))
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

async fn list(api: &Api, who: &Who, ws: &str, root: &str, path: &str) -> Vec<String> {
    let (s, v) = api
        .get(
            who,
            &format!(
                "/workspaces/{ws}/files?root={root}&path={}",
                urlencode(path)
            ),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            format!(
                "{}{}",
                e["name"].as_str().unwrap(),
                if e["dir"] == true { "/" } else { "" }
            )
        })
        .collect()
}

async fn chat_workspace() -> (
    tempfile::TempDir,
    Api,
    Who,
    std::sync::Arc<kk_agent::Workspace>,
) {
    let (_d, api, rt) = start().await;
    let (_, _, root) = api
        .post(
            None,
            "/setup",
            json!({"code": "123456", "password": "root-password"}),
        )
        .await;
    let root = root.unwrap();
    let (_, v, _) = api
        .post(
            Some(&root),
            "/workspaces",
            json!({"name": "Files", "template": "general"}),
        )
        .await;
    let ws = v["id"].as_str().unwrap().to_string();
    let w = rt.workspace(&ws).await.unwrap();
    (_d, api, root, w)
}

#[tokio::test]
async fn chat_reaches_earlier_requests_across_a_long_tool_group() {
    use kk_core::{EventKind, MessageKind, Sender, ToolCall};

    let (_d, api, root, w) = chat_workspace().await;
    let main = w.main_agent().unwrap().id;
    let emit = |event| w.emit(Some(&main), event).unwrap().seq;
    let ask = |text: &str| {
        emit(EventKind::Message {
            to: main.clone(),
            from: Sender::User,
            kind: MessageKind::Chat,
            text: text.into(),
        })
    };
    let reply = |text: &str, tool_calls| {
        emit(EventKind::Assistant {
            content: text.into(),
            reasoning: None,
            tool_calls,
            usage: None,
            engine: "demo".into(),
            finish_reason: None,
            cut_off: None,
        })
    };
    for _ in 0..10 {
        ask("Question");
        reply("Earlier answer", vec![]);
    }
    let request = ask("Run the checks");
    let output = "line of output\n".repeat(600);
    let arguments = json!({"command": "echo test", "data": "large input".repeat(1100)}).to_string();
    for i in 0..215 {
        let id = format!("call-{i}");
        reply(
            if i < 42 { "Checking" } else { "" },
            vec![ToolCall {
                id: id.clone(),
                name: "run_command".into(),
                arguments: arguments.clone(),
            }],
        );
        emit(EventKind::ToolResult {
            call_id: id,
            name: "run_command".into(),
            output: output.clone(),
            is_error: i == 0,
        });
    }
    let end = reply("Final answer", vec![]);
    let url = format!("/workspaces/{}/events", w.id());
    let (_, page) = api
        .get(&root, &format!("{url}?latest=true&chat=true"))
        .await;
    let events = page["events"].as_array().unwrap();
    assert!(events.iter().any(|e| e["content"] == "Earlier answer"));
    assert_eq!(events.last().unwrap()["seq"], end);
    assert_eq!(page["requests"], 8);
    let first = events.iter().find(|e| e["seq"] == request + 1).unwrap();
    assert_eq!(first["deferred"], true);
    let preview: Value =
        serde_json::from_str(first["tool_calls"][0]["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(preview["command"], "echo test");
    assert!(preview["data"].as_str().unwrap().ends_with('…'));
    let (_, raw) = api
        .get(&root, &format!("{url}?after={request}&limit=1"))
        .await;
    assert_eq!(raw["events"][0]["tool_calls"][0]["arguments"], arguments);
    assert_eq!(
        events.iter().filter(|e| e["type"] == "tool_result").count(),
        215
    );
    assert_eq!(
        events.iter().filter(|e| e["content"] == "Checking").count(),
        42
    );
    let result = events.iter().find(|e| e["call_id"] == "call-0").unwrap();
    assert_eq!(result["deferred"], true);
    assert_eq!(result["is_error"], true);
    assert!(!page.to_string().contains("line of output"));
    let start = page["before"].as_i64().unwrap();
    assert!(start < request);
    assert_eq!(events[0]["seq"], start);
    assert_eq!(events[0]["from"]["kind"], "user");
    let (_, earlier) = api
        .get(&root, &format!("{url}?before={start}&chat=true"))
        .await;
    assert_eq!(
        earlier["events"].as_array().unwrap().last().unwrap()["seq"],
        start - 1
    );
    let seq = result["seq"].as_i64().unwrap();
    let (_, full) = api
        .get(&root, &format!("{url}?after={}&limit=1", seq - 1))
        .await;
    assert_eq!(full["events"][0]["seq"], seq);
    assert_eq!(full["events"][0]["output"], output);
}

#[tokio::test]
async fn downloads_follow_their_reply_across_history_pages() {
    use kk_core::{EventKind, MessageKind, Sender};

    let (_d, api, root, w) = chat_workspace().await;
    let ws = w.id();
    let main = w.main_agent().unwrap().id;
    let emit = |event| w.emit(Some(&main), event).unwrap().seq;
    let ask = || {
        emit(EventKind::Message {
            to: main.clone(),
            from: Sender::User,
            kind: MessageKind::Chat,
            text: "Send the finished files".into(),
        })
    };
    let file = |path: &str| {
        emit(EventKind::Attachment {
            root: "files".into(),
            path: path.into(),
            caption: "Ready".into(),
            size: 9,
            is_dir: false,
        })
    };
    let answer = || {
        emit(EventKind::Assistant {
            content: "Summary".into(),
            reasoning: None,
            tool_calls: vec![],
            usage: None,
            engine: "demo".into(),
            finish_reason: None,
            cut_off: None,
        })
    };
    let latest = format!("/workspaces/{ws}/events?latest=true&limit=1");
    ask();
    file("previous.txt");
    answer();
    let start = ask();
    let (_, new) = api.get(&root, &latest).await;
    assert_eq!(new["attachments"], json!([]));
    let first = file("report.md");
    let second = file("build.zip");
    let reply = answer();
    let (_, page) = api.get(&root, &latest).await;
    assert_eq!(page["events"].as_array().unwrap().len(), 1);
    assert_eq!(page["events"][0]["seq"], reply);
    assert_eq!(page["before"], reply);
    assert_eq!(page["attachments"].as_array().unwrap().len(), 2);
    assert_eq!(page["attachments"][0]["seq"], first);
    assert_eq!(page["attachments"][1]["seq"], second);
    let older = format!("/workspaces/{ws}/events?before={reply}&limit=1");
    let (_, page) = api.get(&root, &older).await;
    assert_eq!(page["before"], second);
    assert_eq!(page["attachments"].as_array().unwrap().len(), 1);
    assert_eq!(page["attachments"][0]["seq"], first);
    emit(EventKind::Rewind {
        checkpoint: "before".into(),
        to_seq: start,
        conversation: true,
        undo: "after".into(),
    });
    answer();
    let (_, page) = api.get(&root, &latest).await;
    assert_eq!(page["attachments"], json!([]));
}

#[tokio::test]
async fn a_draft_checks_the_original_upload_before_sending_or_removing_it() {
    let (_dir, api, rt) = start().await;
    let (_, _, root) = api
        .post(
            None,
            "/setup",
            json!({"code":"123456", "password":"root-password"}),
        )
        .await;
    let root = root.unwrap();
    let (_, v, _) = api
        .post(
            Some(&root),
            "/workspaces",
            json!({"name":"Drafts", "template":"general"}),
        )
        .await;
    let id = v["id"].as_str().unwrap();
    let w = rt.workspace(id).await.unwrap();
    let path = "data/notes.txt";
    let (status, upload) = put_file(&api, &root, id, "inputs", path, b"abc", "").await;
    assert_eq!(status, StatusCode::OK);
    let version = json!({"size":upload["size"], "mtime":upload["mtime"]});
    let messages = format!("/workspaces/{id}/messages");
    let ops = format!("/workspaces/{id}/files/op");
    let before = w.store().last_seq().unwrap();
    let message = |expected: &Value| {
        json!({"text":"Check /inputs/data/notes.txt", "attachments":[
            {"path":path, "size":expected["size"], "mtime":expected["mtime"]}
        ]})
    };
    let remove =
        |expected: &Value| json!({"op":"delete", "root":"inputs", "path":path, "expect":expected});
    for stale in [
        json!({"size":3,"mtime":upload["mtime"].as_i64().unwrap() - 1}),
        json!({"size":4,"mtime":upload["mtime"]}),
    ] {
        for (url, body) in [(&messages, message(&stale)), (&ops, remove(&stale))] {
            let (code, result, _) = api.post(Some(&root), url, body).await;
            assert_eq!(code, StatusCode::CONFLICT, "{result}");
        }
    }
    let (code, _, _) = api.post(Some(&root), &ops, remove(&version)).await;
    assert_eq!(code, StatusCode::OK);
    let (code, _, _) = api.post(Some(&root), &messages, message(&version)).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(w.store().last_seq().unwrap(), before);

    let (_, new) = put_file(&api, &root, id, "inputs", path, b"replacement", "").await;
    let (code, _, _) = api.post(Some(&root), &ops, remove(&version)).await;
    assert_eq!(code, StatusCode::CONFLICT);
    let (code, result, _) = api.post(Some(&root), &messages, message(&new)).await;
    assert_eq!(code, StatusCode::OK, "{result}");
    assert!(w.store().last_seq().unwrap() > before);
}

#[tokio::test(flavor = "multi_thread")]
async fn upload_edit_rename_delete_download() {
    let (_d, api, _rt) = start().await;
    let (_, _, root) = api
        .post(
            None,
            "/setup",
            json!({"code": "123456", "password": "root-password"}),
        )
        .await;
    let root = root.unwrap();
    let (_, v, _) = api
        .post(
            Some(&root),
            "/workspaces",
            json!({"name": "Files", "template": "general"}),
        )
        .await;
    let ws = v["id"].as_str().unwrap().to_string();

    // Upload into a folder that doesn't exist yet (a dropped folder).
    let (s, v) = put_file(&api, &root, &ws, "files", "data/notes 1.txt", b"hello", "").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        list(&api, &root, &ws, "files", "data").await,
        vec!["notes 1.txt"]
    );
    // No silent overwrite.
    assert_eq!(
        put_file(&api, &root, &ws, "files", "data/notes 1.txt", b"x", "")
            .await
            .0,
        StatusCode::CONFLICT
    );

    // Open and save with a stale timestamp: refused, so the agent's edit isn't lost.
    let (_, f) = api
        .get(
            &root,
            &format!(
                "/workspaces/{ws}/files?path={}",
                urlencode("data/notes 1.txt")
            ),
        )
        .await;
    assert_eq!(f["content"], "hello");
    let mtime = f["mtime"].as_i64().unwrap();
    assert_eq!(
        put_file(
            &api,
            &root,
            &ws,
            "files",
            "data/notes 1.txt",
            b"edited",
            &format!("&overwrite=true&expect_mtime={}", mtime - 5000)
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let (s, v) = put_file(
        &api,
        &root,
        &ws,
        "files",
        "data/notes 1.txt",
        b"edited",
        &format!("&overwrite=true&expect_mtime={mtime}"),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // Binary files aren't sent as text.
    put_file(
        &api,
        &root,
        &ws,
        "files",
        "data/blob.bin",
        &[0, 1, 2, 255],
        "",
    )
    .await;
    let (_, f) = api
        .get(&root, &format!("/workspaces/{ws}/files?path=data/blob.bin"))
        .await;
    assert_eq!(f["binary"], true);
    assert!(f["content"].is_null());

    // New folder, rename (move), delete.
    let op_path = format!("/workspaces/{ws}/files/op");
    let op = |body: Value| api.post(Some(&root), &op_path, body);
    assert_eq!(
        op(json!({"op": "mkdir", "path": "out"})).await.0,
        StatusCode::OK
    );
    assert_eq!(
        op(json!({"op": "mkdir", "path": "out"})).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        op(json!({"op": "rename", "path": "data/notes 1.txt", "to": "out/notes.txt"}))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        list(&api, &root, &ws, "files", "out").await,
        vec!["notes.txt"]
    );
    assert_eq!(
        op(json!({"op": "rename", "path": "out", "to": "out/inner"}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        op(json!({"op": "delete", "path": "data"})).await.0,
        StatusCode::OK
    );
    assert!(!list(&api, &root, &ws, "files", "")
        .await
        .contains(&"data/".to_string()));

    // The top folder itself and paths outside it are refused.
    assert_eq!(
        op(json!({"op": "delete", "path": ""})).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        op(json!({"op": "delete", "path": "../workspace.toml"}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        op(json!({"op": "rename", "path": "out", "to": "../../escaped"}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        put_file(&api, &root, &ws, "files", "../x.txt", b"no", "")
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        put_file(&api, &root, &ws, "files", "/etc/x", b"no", "")
            .await
            .0,
        StatusCode::BAD_REQUEST
    );

    // The inputs root.
    assert_eq!(
        put_file(&api, &root, &ws, "inputs", "firmware.bin", &[7; 1000], "")
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        list(&api, &root, &ws, "inputs", "").await,
        vec!["firmware.bin"]
    );

    // A folder downloads as a zip.
    put_file(&api, &root, &ws, "files", "out/sub/deep.txt", b"deep", "").await;
    let res = api
        .http
        .request(
            Method::GET,
            format!("{}/api/workspaces/{ws}/download?path=out", api.base),
        )
        .header("Cookie", format!("kk_session={}", root.0))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(res.headers()["content-disposition"]
        .to_str()
        .unwrap()
        .contains("out.zip"));
    let bytes = res.bytes().await.unwrap();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut names: Vec<String> = (0..z.len())
        .map(|i| z.by_index(i).unwrap().name().to_string())
        .collect();
    names.sort();
    assert_eq!(names, vec!["notes.txt", "sub/", "sub/deep.txt"]);
    // HTML never renders on KodoKuru's origin.
    put_file(
        &api,
        &root,
        &ws,
        "files",
        "page.html",
        b"<script>alert(1)</script>",
        "",
    )
    .await;
    let res = api
        .http
        .get(format!(
            "{}/api/workspaces/{ws}/download?path=page.html",
            api.base
        ))
        .header("Cookie", format!("kk_session={}", root.0))
        .send()
        .await
        .unwrap();
    assert_eq!(res.headers()["content-type"], "application/octet-stream");
    assert!(res.headers()["content-disposition"]
        .to_str()
        .unwrap()
        .starts_with("attachment"));

    // Members can't touch someone else's files.
    let (_, _, _) = api
        .post(
            Some(&root),
            "/users",
            json!({"name": "bob", "role": "member", "password": "bob-password"}),
        )
        .await;
    let (_, bob) = api.login("bob", "bob-password").await;
    let bob = bob.unwrap();
    assert_eq!(
        put_file(&api, &bob, &ws, "files", "x.txt", b"x", "")
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        api.post(
            Some(&bob),
            &format!("/workspaces/{ws}/files/op"),
            json!({"op": "delete", "path": "out"})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
}
