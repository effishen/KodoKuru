//! Workspace references through the real HTTP API: who may read what, the
//! workspace list, and the read-only `ref:` root of the file explorer.

mod common;
use common::*;
use reqwest::StatusCode;
use serde_json::{json, Value};

async fn new_ws(api: &Api, who: &Who, name: &str, refs: Value) -> String {
    let (s, v, _) = api
        .post(
            Some(who),
            "/workspaces",
            json!({"name": name, "template": "general", "references": refs}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["id"].as_str().unwrap().to_string()
}

fn find<'a>(list: &'a Value, id: &str) -> &'a Value {
    list["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == id)
        .unwrap()
}

#[tokio::test]
async fn references_are_checked_listed_and_read_only() {
    let (_d, api, rt) = start().await;
    let (_, _, root) = api
        .post(
            None,
            "/setup",
            json!({"code": "123456", "password": "root-password"}),
        )
        .await;
    let root = root.unwrap();
    let research = new_ws(&api, &root, "RE research", json!([])).await;
    let r = rt.workspace(&research).await.unwrap();
    std::fs::create_dir_all(r.files_dir().join("notes")).unwrap();
    std::fs::write(r.files_dir().join("notes/findings.md"), "offset 0x40").unwrap();

    // A reference at creation; the name comes from the workspace name.
    let dev = new_ws(
        &api,
        &root,
        "Dev",
        json!([{"workspace": research, "role": "the RE researcher"}]),
    )
    .await;
    let (_, list) = api.get(&root, "/workspaces").await;
    let d = find(&list, &dev);
    assert_eq!(d["references"][0]["name"], "re-research");
    assert_eq!(d["references"][0]["title"], "RE research");
    assert_eq!(d["references"][0]["available"], true);
    assert_eq!(find(&list, &research)["read_by"][0]["name"], "Dev");

    // Rename the target in place. Keep the mount alias and reject stale edits.
    let path = format!("/workspaces/{research}/name");
    let rename = |name: &str| json!({"previous":"RE research", "name":name});
    for bad in ["  ", "first\nsecond", &"a".repeat(121)] {
        assert_eq!(api.put(&root, &path, rename(bad)).await.0, StatusCode::BAD_REQUEST);
    }
    let before = r.manifest();
    let (s, v) = api.put(&root, &path, rename("  Notes 日本  ")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["name"], "Notes 日本");
    assert_eq!(api.put(&root, &path, rename("stale")).await.0, StatusCode::CONFLICT);
    let persisted: kk_core::WorkspaceManifest =
        kk_home::fsutil::read_toml(&r.root().join("workspace.toml")).unwrap();
    let mut expected = before;
    expected.name = "Notes 日本".into();
    assert_eq!(json!(persisted), json!(expected));
    let (_, list) = api.get(&root, "/workspaces").await;
    assert_eq!(find(&list, &research)["name"], "Notes 日本");
    assert_eq!(find(&list, &dev)["references"][0]["name"], "re-research");
    assert_eq!(find(&list, &dev)["references"][0]["title"], "Notes 日本");

    // The explorer reads the other workspace's files, but cannot change them.
    let (s, v) = api
        .get(
            &root,
            &format!("/workspaces/{dev}/files?root=ref:re-research&path=notes"),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["entries"][0]["name"], "findings.md");
    let (s, _, _) = api
        .post(
            Some(&root),
            &format!("/workspaces/{dev}/files/op"),
            json!({"root": "ref:re-research", "op": "delete", "path": "notes/findings.md"}),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert!(r.files_dir().join("notes/findings.md").exists());

    // Bad lists are refused.
    for (body, want) in [
        (json!([{"workspace": dev}]), StatusCode::BAD_REQUEST),
        (json!([{"workspace": "no-such-id"}]), StatusCode::NOT_FOUND),
        (
            json!([{"workspace": research, "name": "Bad Name"}]),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (s, v) = api
            .put(
                &root,
                &format!("/workspaces/{dev}/references"),
                json!({"references": body}),
            )
            .await;
        assert_eq!(s, want, "{v}");
    }

    // A member cannot read the admin's workspace, but can read their own.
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
    let mine = new_ws(&api, &bob, "Bob notes", json!([])).await;
    let bobs = new_ws(
        &api,
        &bob,
        "Bob dev",
        json!([{"workspace": mine, "name": "notes"}]),
    )
    .await;
    let (s, _) = api
        .put(
            &bob,
            &format!("/workspaces/{bobs}/references"),
            json!({"references": [{"workspace": research}]}),
        )
        .await;
    assert_eq!(
        s,
        StatusCode::NOT_FOUND,
        "bob cannot see the admin's workspace"
    );

    // Removing the reference removes the access.
    let (s, _) = api
        .put(
            &root,
            &format!("/workspaces/{dev}/references"),
            json!({"references": []}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = api
        .get(
            &root,
            &format!("/workspaces/{dev}/files?root=ref:re-research&path="),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn deleting_a_workspace_needs_its_name_and_removes_everything() {
    let (_d, api, rt) = start().await;
    let (_, _, root) = api
        .post(
            None,
            "/setup",
            json!({"code": "123456", "password": "root-password"}),
        )
        .await;
    let root = root.unwrap();
    let old = new_ws(&api, &root, "Old research", json!([])).await;
    let reader = new_ws(&api, &root, "Reader", json!([{"workspace": old}])).await;
    let folder = rt.workspace(&old).await.unwrap().root().to_path_buf();
    assert!(folder.exists());

    // The wrong name: nothing happens.
    let s = api
        .delete(&root, &format!("/workspaces/{old}?confirm=Old"))
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(folder.exists());

    // A member cannot delete the admin's workspace (cannot even see it).
    let (_, _, _) = api
        .post(
            Some(&root),
            "/users",
            json!({"name": "bob", "role": "member", "password": "bob-password"}),
        )
        .await;
    let (_, bob) = api.login("bob", "bob-password").await;
    let s = api
        .delete(
            &bob.unwrap(),
            &format!("/workspaces/{old}?confirm=Old%20research"),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let s = api
        .delete(&root, &format!("/workspaces/{old}?confirm=Old%20research"))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(!folder.exists(), "the folder is gone");
    assert!(rt.workspace(&old).await.is_none());
    let (_, list) = api.get(&root, "/workspaces").await;
    assert!(list["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .all(|w| w["id"] != old));
    assert_eq!(
        find(&list, &reader)["references"],
        json!([]),
        "readers stop reading it"
    );
}
