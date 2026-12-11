//! Shared helpers: a real KodoKuru server on a random port, and a client.
#![allow(dead_code)]

use kk_agent::Runtime;
use kk_home::Home;
use kk_server::auth::Sessions;
use kk_server::{router, AppState};
use reqwest::StatusCode;
use serde_json::{json, Value};
use std::sync::Arc;

pub struct Api {
    pub base: String,
    pub http: reqwest::Client,
}

/// A logged-in browser: its session cookie.
#[derive(Clone)]
pub struct Who(pub String);

impl Api {
    pub async fn call(
        &self,
        who: Option<&Who>,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value, Option<Who>) {
        let mut r = self
            .http
            .request(method, format!("{}/api{}", self.base, path))
            .header("X-KodoKuru", "1");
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
            .find_map(|v| {
                v.strip_prefix("kk_session=")
                    .map(|r| r.split(';').next().unwrap_or("").to_string())
            })
            .filter(|t| !t.is_empty())
            .map(Who);
        let v = res.json::<Value>().await.unwrap_or(Value::Null);
        (status, v, cookie)
    }
    pub async fn get(&self, who: &Who, path: &str) -> (StatusCode, Value) {
        let (s, v, _) = self.call(Some(who), reqwest::Method::GET, path, None).await;
        (s, v)
    }
    pub async fn post(
        &self,
        who: Option<&Who>,
        path: &str,
        body: Value,
    ) -> (StatusCode, Value, Option<Who>) {
        self.call(who, reqwest::Method::POST, path, Some(body))
            .await
    }
    pub async fn put(&self, who: &Who, path: &str, body: Value) -> (StatusCode, Value) {
        let (s, v, _) = self
            .call(Some(who), reqwest::Method::PUT, path, Some(body))
            .await;
        (s, v)
    }
    pub async fn delete(&self, who: &Who, path: &str) -> StatusCode {
        self.call(Some(who), reqwest::Method::DELETE, path, None)
            .await
            .0
    }
    pub async fn login(&self, name: &str, pw: &str) -> (StatusCode, Option<Who>) {
        let (s, _, c) = self
            .post(None, "/login", json!({"name": name, "password": pw}))
            .await;
        (s, c)
    }
}

pub async fn start() -> (tempfile::TempDir, Api, Arc<Runtime>) {
    let d = tempfile::tempdir().unwrap();
    let (api, rt) = serve(&d).await;
    (d, api, rt)
}

/// A second server on the same home, as after a restart (locked).
pub async fn restart(d: &tempfile::TempDir) -> Api {
    serve(d).await.0
}

async fn serve(d: &tempfile::TempDir) -> (Api, Arc<Runtime>) {
    let home = Home::open(&d.path().join("home"), &d.path().join("cache")).unwrap();
    let rt = Runtime::new(home).unwrap();
    let state = AppState {
        rt: rt.clone(),
        sessions: Arc::new(Sessions::new(Some("123456".into()))),
        tls: false,
        evals: Default::default(),
    };
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, router(state)).await.unwrap() });
    (
        Api {
            base: format!("http://{addr}"),
            http: reqwest::Client::new(),
        },
        rt,
    )
}
