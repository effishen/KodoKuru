//! Approval and grant checks use the real vault and workspace event store.
//! No SSH daemon or network connection is required.
mod common;
use common::*;
use kk_agent::{
    remote,
    tools::{self, ToolCtx},
    workspace::RunCtl,
    Workspace,
};
use serde_json::json;
use std::{sync::Arc, time::Duration};

fn ctx(ws: Arc<Workspace>) -> ToolCtx {
    let ctl = RunCtl::detached();
    ToolCtx {
        agent: ws.main_agent().unwrap(),
        ws,
        cancel: ctl.cancel.clone(),
        ctl,
        call_id: "ssh-test".into(),
        read_only: false,
    }
}

#[tokio::test]
async fn ssh_rechecks_access_after_approval() {
    let (_dir, api, rt) = start().await;
    let root = api
        .post(
            None,
            "/setup",
            json!({"code":"123456","name":"Root","password":"root-password"}),
        )
        .await
        .2
        .unwrap();
    let admin = rt.users()[0].id.clone();
    assert_eq!(
        api.get(&root, "/remote").await.0,
        reqwest::StatusCode::FORBIDDEN
    ); // HTTP
    let mut targets = vec![];
    for name in ["Granted", "Unrelated"] {
        let (_, v, _) = api
            .post(
                Some(&root),
                "/workspaces",
                json!({"name":name,"template":"general"}),
            )
            .await;
        let w = rt.workspace(v["id"].as_str().unwrap()).await.unwrap();
        w.update_manifest(|m| m.settings.require_checklist = false)
            .unwrap();
        targets.push(w);
    }
    let w = &targets[0];
    let choices = remote::settings(&rt, &admin).await.unwrap();
    let choice = choices["choices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == w.id())
        .unwrap();
    let data = json!([{
        "id":"demo","revision":"initial","installation":rt.home.machine.machine_id,"admin":admin,
        "connection":{"name":"Test","host":"example.invalid","user":"demo","port":22,"host_key":"unused","private_key":"test-private-value"},
        "public_key":"test-public-value","fingerprint":"test-pin","history":[],
        "access":{"terminal":false,"commands":[],"grants":[]}
    }]);
    rt.with_vault(|v| {
        v.save_ssh_data(data.to_string())?;
        assert!(v.names().is_empty());
        assert!(v.get("@ssh/machines-v1").is_none());
        assert!(v.remove("@ssh/machines-v1").is_err());
        Ok(())
    })
    .await
    .unwrap();
    let access = json!({"terminal":false,"commands":[],"grants":[{
        "workspace":w.id(),"binding":choice["binding"],"level":"monitor"}]});
    remote::update(
        &rt,
        &admin,
        "initial",
        serde_json::from_value(access).unwrap(),
    )
    .await
    .unwrap();
    let inventory = remote::settings(&rt, &admin).await.unwrap();
    assert!(!inventory.to_string().contains("test-private-value"));
    let revision = inventory["machines"][0]["revision"].as_str().unwrap();
    let tool = tools::all()
        .into_iter()
        .find(|t| t.name() == "ssh_exec")
        .unwrap();
    assert!(!tool.available(&ctx(targets[1].clone())).await);
    let mut context = ctx(w.clone());
    context.read_only = true;
    assert!(!tool.available(&context).await);
    context.read_only = false;
    assert!(tool.available(&context).await);
    assert!(tool
        .run(&context, json!({"machine":"demo","command":"uptime; id"}))
        .await
        .is_err());
    assert!(w.pending_approvals().is_empty());
    let run = tokio::spawn(async move {
        tool.run(&context, json!({"machine":"demo","command":"uptime"}))
            .await
    });
    let id = tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            if let Some(request) = w.pending_approvals().first() {
                assert_eq!(request["tool"], "ssh_exec");
                break request["approval_id"].as_str().unwrap().to_owned();
            }
            if run.is_finished() {
                panic!("Command did not wait for approval");
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(w
        .resolve_approval(&id, true, "", Some(json!({"command":"other"})))
        .is_err());
    remote::update(&rt, &admin, revision, remote::Access::default())
        .await
        .unwrap();
    w.resolve_approval(&id, true, "", None).unwrap();
    let err = run.await.unwrap().unwrap_err().to_string();
    assert!(err.contains("SSH access changed"), "{err}");
    assert!(remote::remove(&rt, &admin, revision).await.is_err());
}
