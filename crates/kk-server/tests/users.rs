//! Users and roles through the real HTTP API: who can see and do what.

use kk_agent::Runtime;
use kk_home::Home;
use kk_server::auth::Sessions;
use kk_server::{router, AppState};
use reqwest::StatusCode;
use serde_json::{json, Value};
use std::sync::Arc;

struct Api {
    base: String,
    http: reqwest::Client,
}

/// A logged-in browser: its session cookie.
#[derive(Clone)]
struct Who(String);

impl Api {
    async fn call(&self, who: Option<&Who>, method: reqwest::Method, path: &str, body: Option<Value>) -> (StatusCode, Value, Option<Who>) {
        let mut r = self.http.request(method, format!("{}/api{}", self.base, path)).header("X-KodoKuru", "1");
        if let Some(w) = who {
            r = r.header("Cookie", format!("kk_session={}", w.0));
        }
        if let Some(b) = body {
            r = r.json(&b);
        }
        let res = r.send().await.unwrap();
        let status = res.status();
        let cookie = res
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find_map(|v| v.strip_prefix("kk_session=").map(|r| r.split(';').next().unwrap_or("").to_string()))
            .filter(|t| !t.is_empty())
            .map(Who);
        let v = res.json::<Value>().await.unwrap_or(Value::Null);
        (status, v, cookie)
    }
    async fn get(&self, who: &Who, path: &str) -> (StatusCode, Value) {
        let (s, v, _) = self.call(Some(who), reqwest::Method::GET, path, None).await;
        (s, v)
    }
    async fn post(&self, who: Option<&Who>, path: &str, body: Value) -> (StatusCode, Value, Option<Who>) {
        self.call(who, reqwest::Method::POST, path, Some(body)).await
    }
    async fn put(&self, who: &Who, path: &str, body: Value) -> (StatusCode, Value) {
        let (s, v, _) = self.call(Some(who), reqwest::Method::PUT, path, Some(body)).await;
        (s, v)
    }
    async fn delete(&self, who: &Who, path: &str) -> StatusCode {
        self.call(Some(who), reqwest::Method::DELETE, path, None).await.0
    }
    async fn login(&self, name: &str, pw: &str) -> (StatusCode, Option<Who>) {
        let (s, _, c) = self.post(None, "/login", json!({"name": name, "password": pw})).await;
        (s, c)
    }
}

async fn start() -> (tempfile::TempDir, Api, Arc<Runtime>) {
    let d = tempfile::tempdir().unwrap();
    let home = Home::open(&d.path().join("home"), &d.path().join("cache")).unwrap();
    let rt = Runtime::new(home).unwrap();
    let state = AppState { rt: rt.clone(), sessions: Arc::new(Sessions::new(Some("123456".into()))), tls: false, evals: Default::default() };
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, router(state)).await.unwrap() });
    (d, Api { base: format!("http://{addr}"), http: reqwest::Client::new() }, rt)
}

#[tokio::test(flavor = "multi_thread")]
async fn admins_see_everything_members_only_their_own() {
    let (_d, api, _rt) = start().await;

    // Setup creates the first admin.
    let (s, v, root) = api.post(None, "/setup", json!({"code": "123456", "name": "Root", "password": "root-password"})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let root = root.expect("session cookie");
    let (_, st) = api.get(&root, "/state").await;
    assert_eq!(st["user"]["name"], "root");
    assert_eq!(st["user"]["role"], "admin");

    // Two engines; only one shared with members.
    for (id, shared) in [("local", true), ("private", false)] {
        let (s, v, _) = api
            .post(Some(&root), "/engines/entry", json!({"engine": {"id": id, "base_url": "http://127.0.0.1:9/v1", "model": "m", "shared": shared}}))
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }

    // A member.
    let (s, v, _) = api.post(Some(&root), "/users", json!({"name": "bob", "role": "member", "password": "bob-password"})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let bob_id = v["user"]["id"].as_str().unwrap().to_string();
    assert_eq!(api.login("bob", "wrong-password").await.0, StatusCode::UNAUTHORIZED);
    let (s, bob) = api.login("BOB", "bob-password").await;
    assert_eq!(s, StatusCode::OK);
    let bob = bob.unwrap();

    // Members can't reach admin business.
    for p in ["/secrets", "/users", "/evals", "/claude"] {
        assert_eq!(api.get(&bob, p).await.0, StatusCode::FORBIDDEN, "{p}");
    }
    assert_eq!(api.post(Some(&bob), "/lock", json!({})).await.0, StatusCode::FORBIDDEN);
    assert_eq!(api.post(Some(&bob), "/users", json!({"name": "eve", "role": "admin", "password": "eve-password"})).await.0, StatusCode::FORBIDDEN);
    assert_eq!(
        api.post(Some(&bob), "/engines/entry", json!({"engine": {"id": "x", "base_url": "http://x/v1"}})).await.0,
        StatusCode::FORBIDDEN
    );
    // Members see only shared engines, with no configuration.
    let (_, e) = api.get(&bob, "/engines").await;
    assert!(e["raw"].is_null());
    let ids: Vec<&str> = e["engines"]["engines"].as_array().unwrap().iter().map(|x| x["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec!["local"]);
    assert!(e["engines"]["engines"][0].get("base_url").is_none());

    // Workspaces.
    let (s, v, _) = api.post(Some(&root), "/workspaces", json!({"name": "Root work", "template": "general"})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let root_ws = v["id"].as_str().unwrap().to_string();
    let (s, _, _) = api.post(Some(&bob), "/workspaces", json!({"name": "Bob private", "template": "general", "engine": "private"})).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "members can't pick an engine that isn't shared");
    let (s, v, _) = api.post(Some(&bob), "/workspaces", json!({"name": "Bob work", "template": "general", "engine": "local"})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let bob_ws = v["id"].as_str().unwrap().to_string();

    let (_, l) = api.get(&bob, "/workspaces").await;
    let names: Vec<&str> = l["workspaces"].as_array().unwrap().iter().map(|w| w["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["Bob work"]);
    let (_, l) = api.get(&root, "/workspaces").await;
    assert_eq!(l["workspaces"].as_array().unwrap().len(), 2);
    let bobs = l["workspaces"].as_array().unwrap().iter().find(|w| w["id"] == bob_ws.as_str()).unwrap();
    assert_eq!(bobs["owner_name"], "bob");

    // Someone else's workspace doesn't exist for a member, for every kind of request.
    assert_eq!(api.get(&bob, &format!("/workspaces/{root_ws}")).await.0, StatusCode::NOT_FOUND);
    assert_eq!(api.get(&bob, &format!("/workspaces/{root_ws}/events")).await.0, StatusCode::NOT_FOUND);
    assert_eq!(api.get(&bob, &format!("/workspaces/{root_ws}/files")).await.0, StatusCode::NOT_FOUND);
    assert_eq!(api.post(Some(&bob), &format!("/workspaces/{root_ws}/messages"), json!({"text": "hi"})).await.0, StatusCode::NOT_FOUND);
    // Admins can open anyone's.
    assert_eq!(api.get(&root, &format!("/workspaces/{bob_ws}")).await.0, StatusCode::OK);

    // Settings: a member can't switch to an engine that isn't shared.
    let (_, w) = api.get(&bob, &format!("/workspaces/{bob_ws}")).await;
    let mut settings = w["manifest"]["settings"].clone();
    settings["default_engine"] = json!("private");
    assert_eq!(api.put(&bob, &format!("/workspaces/{bob_ws}/settings"), settings.clone()).await.0, StatusCode::FORBIDDEN);
    settings["default_engine"] = json!("local");
    settings["vm_only"] = json!(false);
    assert_eq!(api.put(&bob, &format!("/workspaces/{bob_ws}/settings"), settings).await.0, StatusCode::OK);

    // An admin gives a workspace to bob.
    assert_eq!(api.put(&bob, &format!("/workspaces/{root_ws}/owner"), json!({"owner": bob_id})).await.0, StatusCode::FORBIDDEN);
    assert_eq!(api.put(&root, &format!("/workspaces/{root_ws}/owner"), json!({"owner": bob_id})).await.0, StatusCode::OK);
    assert_eq!(api.get(&bob, &format!("/workspaces/{root_ws}")).await.0, StatusCode::OK);

    // Changing your own password; an admin resetting someone else's.
    assert_eq!(api.post(Some(&bob), "/password", json!({"current": "nope-nope", "new": "bob-password-2"})).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(api.post(Some(&bob), "/password", json!({"current": "bob-password", "new": "bob-password-2"})).await.0, StatusCode::OK);
    assert_eq!(api.login("bob", "bob-password-2").await.0, StatusCode::OK);
    assert_eq!(api.put(&root, &format!("/users/{bob_id}"), json!({"password": "reset-by-root"})).await.0, StatusCode::OK);
    assert_eq!(api.get(&bob, "/workspaces").await.0, StatusCode::UNAUTHORIZED, "a reset ends the user's sessions");
    assert!(api.login("bob", "reset-by-root").await.1.is_some());

    // Admins can't remove or demote themselves.
    let (_, me) = api.get(&root, "/state").await;
    let root_id = me["user"]["id"].as_str().unwrap().to_string();
    assert_eq!(api.delete(&root, &format!("/users/{root_id}")).await, StatusCode::BAD_REQUEST);
    assert_eq!(api.put(&root, &format!("/users/{root_id}"), json!({"role": "member"})).await.0, StatusCode::BAD_REQUEST);

    // Lock: members' passwords can't unlock.
    assert_eq!(api.post(Some(&root), "/lock", json!({})).await.0, StatusCode::OK);
    assert_eq!(api.login("bob", "reset-by-root").await.0, StatusCode::LOCKED);
    assert_eq!(api.login("bob", "wrong-password").await.0, StatusCode::UNAUTHORIZED);
    let (s, root) = api.login("root", "root-password").await;
    assert_eq!(s, StatusCode::OK);
    let root = root.unwrap();
    assert_eq!(api.login("bob", "reset-by-root").await.0, StatusCode::OK);

    // Removing a user ends their sessions; their workspaces stay with admins.
    let (_, bob) = api.login("bob", "reset-by-root").await;
    let bob = bob.unwrap();
    assert_eq!(api.delete(&root, &format!("/users/{bob_id}")).await, StatusCode::OK);
    assert_eq!(api.get(&bob, "/workspaces").await.0, StatusCode::UNAUTHORIZED);
    let (_, l) = api.get(&root, "/workspaces").await;
    assert_eq!(l["workspaces"].as_array().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn member_workspaces_are_confined() {
    let (_d, api, rt) = start().await;
    let (_, _, root) = api.post(None, "/setup", json!({"code": "123456", "password": "root-password"})).await;
    let root = root.unwrap();
    let (_, v, _) = api.post(Some(&root), "/users", json!({"name": "ann", "role": "member", "password": "ann-password"})).await;
    let ann = v["user"]["id"].as_str().unwrap().to_string();
    let (_, ann_s) = api.login("ann", "ann-password").await;
    let (_, v, _) = api.post(ann_s.as_ref(), "/workspaces", json!({"name": "Ann", "template": "general"})).await;
    let w = rt.workspace(v["id"].as_str().unwrap()).await.unwrap();
    assert_eq!(w.owner(), ann);
    // Stored settings may say otherwise, but host commands stay off.
    w.update_manifest(|m| m.settings.vm_only = false).unwrap();
    let s = w.settings();
    assert!(s.confined && s.vm_only);
    // An admin's workspace isn't confined.
    let (_, v, _) = api.post(Some(&root), "/workspaces", json!({"name": "Root", "template": "general"})).await;
    let w = rt.workspace(v["id"].as_str().unwrap()).await.unwrap();
    w.update_manifest(|m| m.settings.vm_only = false).unwrap();
    assert!(!w.settings().confined && !w.settings().vm_only);
}
